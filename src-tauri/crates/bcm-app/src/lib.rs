pub mod anomaly_worker;
pub mod commands;
pub mod copy_poller;
pub mod feishu_alarm;
pub mod sandbox_bridge;
pub mod square_poller;
pub mod strategy_worker;

use bcm_binance::{LobbyQuery, SquareFeedQuery, SquareFeedTab};
use commands::AppCoreState;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{Emitter, Manager, RunEvent};
#[cfg(desktop)]
use tauri::WindowEvent;
use tokio::sync::broadcast::error::RecvError;

const PRIORITY_SYMBOLS: &[&str] = &[
    "BTCUSDT", "ETHUSDT", "SOLUSDT", "BNBUSDT", "DOGEUSDT", "XRPUSDT", "SUIUSDT", "ADAUSDT",
    "LINKUSDT", "AVAXUSDT",
];

#[cfg(any(test, target_os = "macos"))]
pub(crate) fn shutdown_and_checkpoint_storage(
    shutdown: &tokio_util::sync::CancellationToken,
    storage: &bcm_storage::Storage,
    drain_window: Duration,
) -> Result<(), bcm_storage::StorageError> {
    shutdown.cancel();
    if !drain_window.is_zero() {
        std::thread::sleep(drain_window);
    }
    storage.wal_checkpoint_truncate()
}

pub(crate) fn shutdown_and_checkpoint_storage_bounded(
    shutdown: &tokio_util::sync::CancellationToken,
    storage: Arc<bcm_storage::Storage>,
    drain_window: Duration,
    timeout: Duration,
) -> Result<(), String> {
    shutdown.cancel();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        if !drain_window.is_zero() {
            std::thread::sleep(drain_window);
        }
        let res = storage
            .wal_checkpoint_truncate()
            .map_err(|e| e.to_string());
        let _ = tx.send(res);
    });
    match rx.recv_timeout(timeout) {
        Ok(res) => res,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(format!(
            "退出 WAL 检查点超时（>{}ms），已放行退出避免主线程卡死",
            timeout.as_millis()
        )),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            Err("退出 WAL 检查点后台线程意外中断".to_string())
        }
    }
}

async fn run_wal_maintenance_once(st: &AppCoreState) {
    let storage = st.active_storage();
    match tokio::task::spawn_blocking(move || {
        if let Err(err) = storage.reclaim_freelist_if_needed(64, 512) {
            eprintln!("[bcm-app] periodic freelist reclaim failed: {err}");
        }
        storage.wal_checkpoint_truncate()
    })
    .await
    {
        Ok(Ok(_)) => {}
        Ok(Err(err)) => {
            eprintln!("[bcm-app] periodic WAL checkpoint failed: {err}");
        }
        Err(join_err) => {
            eprintln!("[bcm-app] periodic WAL checkpoint task panicked: {join_err}");
        }
    }
}

pub(crate) async fn run_wal_maintenance_loop(
    st: Arc<AppCoreState>,
    initial_delay: Duration,
    period: Duration,
) {
    if !initial_delay.is_zero() {
        tokio::select! {
            _ = st.shutdown.cancelled() => return,
            _ = tokio::time::sleep(initial_delay) => {}
        }
    }
    if st.shutdown.is_cancelled() {
        return;
    }
    run_wal_maintenance_once(&st).await;

    let mut ticker = tokio::time::interval(period);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ticker.tick().await;
    loop {
        tokio::select! {
            _ = st.shutdown.cancelled() => break,
            _ = ticker.tick() => {
                run_wal_maintenance_once(&st).await;
            }
        }
    }
}

pub(crate) fn worker_restart_backoff(panic_count: u32) -> Duration {
    let shift = panic_count.saturating_sub(1).min(4);
    let secs = (1u64 << shift).min(30);
    Duration::from_secs(secs)
}

pub(crate) fn panic_payload_summary(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unexpected worker panic".to_string()
    }
}

pub(crate) fn spawn_supervised_worker<F, Fut>(
    worker_name: &'static str,
    app: Option<tauri::AppHandle>,
    state: Arc<AppCoreState>,
    mut make_future: F,
) -> tauri::async_runtime::JoinHandle<()>
where
    F: FnMut() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    use futures_util::FutureExt;

    tauri::async_runtime::spawn(async move {
        let mut panic_count: u32 = 0;
        loop {
            if state.shutdown.is_cancelled() {
                break;
            }
            let fut = make_future();
            match std::panic::AssertUnwindSafe(fut).catch_unwind().await {
                Ok(()) => break,
                Err(payload) => {
                    panic_count = panic_count.saturating_add(1);
                    let reason = panic_payload_summary(&*payload);
                    eprintln!(
                        "[bcm-app] supervised worker '{worker_name}' panicked (#{panic_count}): {reason}"
                    );
                    bcm_storage::log_event(
                        bcm_storage::LogLevel::Error,
                        worker_name,
                        &format!("supervised worker panicked (#{panic_count}): {reason}"),
                    );
                    state.record_worker_panic(worker_name, panic_count, &reason, app.as_ref());
                    if state.shutdown.is_cancelled() {
                        break;
                    }
                    let backoff = worker_restart_backoff(panic_count);
                    tokio::select! {
                        _ = state.shutdown.cancelled() => break,
                        _ = tokio::time::sleep(backoff) => {}
                    }
                }
            }
        }
    })
}

pub fn should_hide_on_window_close(label: &str) -> bool {
    label == "main"
}

pub(crate) fn is_command_allowed_for_window(window_label: &str, command: &str) -> bool {
    match window_label {
        "alert-overlay" => matches!(
            command,
            "get_overlay_theme"
                | "get_overlay_pending_alerts"
                | "dismiss_alert_overlay"
                | "get_feishu_alarm_status"
                | "stop_feishu_alarm"
        ),
        "main" => true,
        _ => false,
    }
}

fn invoke_with_window_acl<R: tauri::Runtime>(
    inner: impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static {
    move |invoke| {
        let label = invoke.message.webview().label().to_string();
        let cmd = invoke.message.command().to_string();
        if !is_command_allowed_for_window(&label, &cmd) {
            invoke
                .resolver
                .reject(format!("权限不足：窗口 '{label}' 无权调用命令 '{cmd}'"));
            return true;
        }
        inner(invoke)
    }
}

pub fn should_hide_window_on_close(
    label: &str,
    sandbox_mode: bool,
    tray_available: bool,
) -> bool {
    should_hide_window_on_close_with_exit_env(label, sandbox_mode, tray_available, false)
}

pub fn should_hide_window_on_close_with_exit_env(
    label: &str,
    sandbox_mode: bool,
    tray_available: bool,
    exit_on_close_override: bool,
) -> bool {
    if sandbox_mode {
        return false;
    }
    match label {
        "alert-overlay" => true,
        "main" => tray_available && !exit_on_close_override,
        _ => false,
    }
}

pub fn should_exit_app_on_window_close(
    label: &str,
    sandbox_mode: bool,
    tray_available: bool,
) -> bool {
    should_exit_app_on_window_close_with_exit_env(label, sandbox_mode, tray_available, false)
}

pub fn should_exit_app_on_window_close_with_exit_env(
    label: &str,
    sandbox_mode: bool,
    tray_available: bool,
    exit_on_close_override: bool,
) -> bool {
    label == "main"
        && !should_hide_window_on_close_with_exit_env(
            label,
            sandbox_mode,
            tray_available,
            exit_on_close_override,
        )
}

pub fn format_webview_startup_error_zh(err: &str) -> String {
    let safe_err = bcm_core::sanitize_error_for_ui(err);
    let lower = err.to_ascii_lowercase();
    if err.contains("沙盒") || lower.contains("bcm-profile.lock") {
        format!("沙盒实例启动失败：{safe_err}")
    } else if err.contains("已在运行中")
        || err.contains("互斥锁")
        || lower.contains("bcm-instance.lock")
    {
        format!("实例启动失败：{safe_err}")
    } else if lower.contains("0x800700aa")
        || lower.contains("ebwebview")
        || lower.contains("user data")
    {
        format!(
            "客户端界面启动失败：WebView2 数据目录（%LOCALAPPDATA%\\com.bcm.terminal\\EBWebView）正被其他进程占用或锁定。\n\n请先关闭残留的 binance-copy-monitor / msedgewebview2 进程后重试。\n\n技术详情：{safe_err}"
        )
    } else if lower.contains("webview2") || lower.contains("0x80070002") {
        format!(
            "客户端界面启动失败：未检测到可用的 Microsoft Edge WebView2 运行时。\n\n请安装或修复 Microsoft Edge WebView2 Runtime 后重新打开客户端。\n\n技术详情：{safe_err}"
        )
    } else if lower.contains("setup hook")
        || lower.contains("sqlite")
        || err.contains("数据目录")
        || err.contains("内存兜底")
        || err.contains("数据库")
    {
        format!(
            "客户端初始化失败：本地数据或运行状态准备异常，请检查数据目录权限或关闭残留进程后重试。\n\n技术详情：{safe_err}"
        )
    } else if lower.contains("in use") {
        format!(
            "客户端界面启动失败：WebView2 数据目录（%LOCALAPPDATA%\\com.bcm.terminal\\EBWebView）正被其他进程占用或锁定。\n\n请先关闭残留的 binance-copy-monitor / msedgewebview2 进程后重试。\n\n技术详情：{safe_err}"
        )
    } else if lower.contains("edge") || lower.contains("runtime") {
        format!(
            "客户端界面启动失败：未检测到可用的 Microsoft Edge WebView2 运行时。\n\n请安装或修复 Microsoft Edge WebView2 Runtime 后重新打开客户端。\n\n技术详情：{safe_err}"
        )
    } else {
        format!(
            "客户端界面初始化失败，无法创建应用窗口。\n\n请检查显卡驱动或 WebView2 运行环境后重试。\n\n技术详情：{safe_err}"
        )
    }
}

#[derive(Debug)]
pub(crate) struct SandboxPreflight {
    pub data_dir: PathBuf,
    pub lock_file: std::fs::File,
    #[cfg_attr(not(desktop), allow(dead_code))]
    pub webview_data_dir: Option<PathBuf>,
}

#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
pub(crate) fn sandbox_webview_profile_identifier(profile: &str) -> [u8; 16] {
    fn mix64(mut x: u64) -> u64 {
        x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^ (x >> 31)
    }
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    for &b in b"bcm-wkwebview-profile:".iter().chain(profile.as_bytes()) {
        h1 ^= u64::from(b);
        h1 = h1.wrapping_mul(0x0100_0000_01b3);
        h2 = mix64(h2 ^ u64::from(b));
    }
    h1 = mix64(h1);
    h2 = mix64(h2 ^ h1);
    let mut uuid = [0u8; 16];
    uuid[..8].copy_from_slice(&h1.to_be_bytes());
    uuid[8..].copy_from_slice(&h2.to_be_bytes());
    uuid[6] = (uuid[6] & 0x0f) | 0x40;
    uuid[8] = (uuid[8] & 0x3f) | 0x80;
    uuid
}

pub(crate) fn resolve_sandbox_webview_data_dir(
    data_dir: &Path,
    os: TargetOsKind,
    existing_webview2_env: Option<&str>,
) -> Option<PathBuf> {
    match os {
        TargetOsKind::Windows => {
            if existing_webview2_env.is_some_and(|v| !v.trim().is_empty()) {
                return None;
            }
            Some(data_dir.join("ebwebview"))
        }
        // Linux WebKitGTK honors `WebviewWindowBuilder::data_directory`, whereas macOS WKWebView
        // ignores `data_directory` and isolates storage via `profile_identifier` (`WKWebsiteDataStore`).
        TargetOsKind::Unix => Some(data_dir.join("webview")),
        TargetOsKind::MacOs => None,
    }
}

pub(crate) fn prepare_sandbox_preflight_with<FEnv, FWrite>(
    profile: Option<&str>,
    os: TargetOsKind,
    env_get: FEnv,
    check_writable: FWrite,
) -> Result<Option<SandboxPreflight>, String>
where
    FEnv: Fn(&str) -> Option<String>,
    FWrite: Fn(&Path) -> Result<(), String>,
{
    let Some(clean_profile) = parse_runtime_profile_env(profile)? else {
        return Ok(None);
    };
    let resolution = resolve_persistent_base_data_dir_with(
        Err("early sandbox preflight".to_string()),
        Some(&clean_profile),
        os,
        &env_get,
        check_writable,
    );
    let Some(base_dir) = resolution.base_dir else {
        return Err(
            "沙盒实例无法解析可用的持久化数据目录，已阻止启动以避免共用正式版 WebView 数据目录"
                .to_string(),
        );
    };
    let data_dir = profile_data_dir(&base_dir, Some(&clean_profile));
    let lock_file = try_acquire_profile_lock(&data_dir)?;
    let existing_wv_env = env_get("WEBVIEW2_USER_DATA_FOLDER");
    let webview_data_dir =
        resolve_sandbox_webview_data_dir(&data_dir, os, existing_wv_env.as_deref());
    if let Some(ref wv_dir) = webview_data_dir {
        let dir_label = if os == TargetOsKind::Windows {
            "WebView2"
        } else {
            "WebView"
        };
        std::fs::create_dir_all(wv_dir)
            .map_err(|e| format!("创建沙盒 {dir_label} 目录失败: {e}"))?;
    }
    Ok(Some(SandboxPreflight {
        data_dir,
        lock_file,
        webview_data_dir,
    }))
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn should_restore_on_macos_reopen(
    has_visible_windows: bool,
    main_visible: bool,
    main_minimized: bool,
) -> bool {
    !has_visible_windows || !main_visible || main_minimized
}

fn try_acquire_data_dir_lock(
    data_dir: &Path,
    lock_filename: &str,
    dir_err_label: &str,
    conflict_msg: &str,
    max_wait: Duration,
) -> Result<(PathBuf, std::fs::File), String> {
    std::fs::create_dir_all(data_dir)
        .map_err(|e| format!("创建{dir_err_label}失败: {e}"))?;
    let lock_path = data_dir.join(lock_filename);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("打开互斥锁文件失败: {e}"))?;
    let deadline = Instant::now() + max_wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok((lock_path, file)),
            Err(std::fs::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return Err(conflict_msg.to_string());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(format!("获取互斥锁失败: {e}"));
            }
        }
    }
}

pub(crate) fn try_acquire_profile_lock(data_dir: &Path) -> Result<std::fs::File, String> {
    let (_, file) = try_acquire_data_dir_lock(
        data_dir,
        "bcm-profile.lock",
        "沙盒数据目录",
        "同配置沙盒实例已在运行中，为防止多开踩踏同一个本地数据库，已阻止本次启动",
        Duration::ZERO,
    )?;
    Ok(file)
}

pub(crate) fn try_acquire_instance_lock(
    data_dir: &Path,
    max_wait: Duration,
) -> Result<(PathBuf, std::fs::File), String> {
    try_acquire_data_dir_lock(
        data_dir,
        "bcm-instance.lock",
        "应用数据目录",
        "BCM Terminal 实例已在运行中，为防止多开踩踏同一个本地数据库，已阻止本次启动",
        max_wait,
    )
}

#[cfg(desktop)]
pub(crate) fn restore_desktop_main_window<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

#[cfg(all(desktop, windows, not(test)))]
fn show_startup_error_dialog_windows(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    let mut title_w: Vec<u16> = "BCM Terminal 启动失败".encode_utf16().collect();
    title_w.push(0);
    let mut body_w: Vec<u16> = message.encode_utf16().collect();
    body_w.push(0);
    // SAFETY: Null-terminated UTF-16 buffers valid for the synchronous MessageBoxW call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            body_w.as_ptr(),
            title_w.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn handle_webview_build_failure(err: &str, is_sandbox: bool) {
    let msg = format_webview_startup_error_zh(err);
    eprintln!("[bcm-app] {msg}");
    if !is_sandbox {
        #[cfg(all(desktop, windows, not(test)))]
        show_startup_error_dialog_windows(&msg);
    }
}

pub fn parse_runtime_profile_env(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(raw_val) = raw else {
        return Ok(None);
    };
    let trimmed = raw_val.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() <= 32
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        Ok(Some(trimmed.to_string()))
    } else {
        Err(
            "非法的 BCM_PROFILE 沙盒名称（仅允许 1-32 位小写字母、数字或连字符 '-'），已拒绝启动以防误入正式版数据目录"
                .to_string(),
        )
    }
}

pub fn runtime_profile_from(raw: Option<&str>) -> Option<String> {
    parse_runtime_profile_env(raw).ok().flatten()
}

pub fn profile_data_dir(base: &Path, profile: Option<&str>) -> PathBuf {
    match runtime_profile_from(profile) {
        Some(p) => base.join("profiles").join(p),
        None => base.to_path_buf(),
    }
}

pub const APP_DATA_DIR_ID: &str = "com.bcm.terminal";
pub const FALLBACK_HOME_DIR_NAME: &str = ".bcm-terminal";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetOsKind {
    Windows,
    MacOs,
    Unix,
}

impl TargetOsKind {
    pub const fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Unix
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataDirResolutionKind {
    Primary,
    PersistentFallback,
    MemoryOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataDirResolution {
    pub base_dir: Option<PathBuf>,
    pub kind: DataDirResolutionKind,
    pub warning: Option<String>,
}

fn sanitize_dir_error_summary(raw_err: &str) -> &'static str {
    let lower = raw_err.to_ascii_lowercase();
    if lower.contains("empty") || raw_err.contains("空") {
        "系统返回空应用数据路径"
    } else if lower.contains("temp") || raw_err.contains("临时") {
        "系统应用数据目录位于临时目录"
    } else if lower.contains("permission denied")
        || lower.contains("access is denied")
        || lower.contains("read-only")
        || raw_err.contains("拒绝访问")
        || raw_err.contains("不可写")
    {
        "目录无写入权限"
    } else if lower.contains("not a directory")
        || lower.contains("file exists")
        || raw_err.contains("创建目录失败")
    {
        "目标路径被非目录文件占用或无法创建"
    } else {
        "系统应用数据目录解析或读写失败"
    }
}

fn normalize_path_for_prefix_cmp(path: &Path, os: TargetOsKind) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let trimmed = raw.trim_end_matches('/');
    if matches!(os, TargetOsKind::Windows | TargetOsKind::MacOs) {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_string()
    }
}

fn is_inside_temp_env(
    candidate: &Path,
    os: TargetOsKind,
    env_get: &dyn Fn(&str) -> Option<String>,
) -> bool {
    let cand_norm = normalize_path_for_prefix_cmp(candidate, os);
    for key in ["TEMP", "TMP", "TMPDIR"] {
        let Some(raw) = env_get(key) else {
            continue;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let temp_path = Path::new(trimmed);
        // Ignore bare filesystem/drive roots like "C:\\" or "/" so invalid env vars cannot reject all disks.
        if temp_path.parent().is_none() {
            continue;
        }
        let temp_norm = normalize_path_for_prefix_cmp(temp_path, os);
        if temp_norm.is_empty() {
            continue;
        }
        if cand_norm == temp_norm
            || (cand_norm.starts_with(&temp_norm)
                && cand_norm.as_bytes().get(temp_norm.len()) == Some(&b'/'))
        {
            return true;
        }
    }
    false
}

const STALE_DIR_PROBE_MAX_AGE: Duration = Duration::from_secs(60);

fn cleanup_stale_dir_probe_files(dir: &Path, max_age: Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with(".bcm-dir-probe-") {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let is_stale = meta
            .modified()
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= max_age);
        if is_stale {
            let _ = std::fs::remove_file(&path);
        }
    }
}

pub fn ensure_persistent_dir_writable(dir: &Path) -> Result<(), String> {
    use std::io::Write;
    static PROBE_SEQ: AtomicU64 = AtomicU64::new(0);
    std::fs::create_dir_all(dir).map_err(|e| format!("创建目录失败: {e}"))?;
    cleanup_stale_dir_probe_files(dir, STALE_DIR_PROBE_MAX_AGE);
    let seq = PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
    let probe_path = dir.join(format!(".bcm-dir-probe-{}-{seq}", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&probe_path)
        .map_err(|e| format!("目录不可写: {e}"))?;
    let write_res = file.write_all(b"ok").and_then(|_| file.flush());
    drop(file);
    let _ = std::fs::remove_file(&probe_path);
    write_res.map_err(|e| format!("目录写入探测失败: {e}"))
}

fn persistent_fallback_candidates(
    os: TargetOsKind,
    env_get: &dyn Fn(&str) -> Option<String>,
) -> Vec<(&'static str, PathBuf)> {
    let specs: &[(&str, &[&str], &str)] = match os {
        TargetOsKind::Windows => &[
            ("APPDATA", &[APP_DATA_DIR_ID], "%APPDATA%\\com.bcm.terminal"),
            (
                "LOCALAPPDATA",
                &[APP_DATA_DIR_ID],
                "%LOCALAPPDATA%\\com.bcm.terminal",
            ),
            (
                "USERPROFILE",
                &[FALLBACK_HOME_DIR_NAME],
                "%USERPROFILE%\\.bcm-terminal",
            ),
        ],
        TargetOsKind::MacOs => &[
            (
                "HOME",
                &["Library", "Application Support", APP_DATA_DIR_ID],
                "$HOME/Library/Application Support/com.bcm.terminal",
            ),
            ("HOME", &[FALLBACK_HOME_DIR_NAME], "$HOME/.bcm-terminal"),
        ],
        TargetOsKind::Unix => &[
            (
                "XDG_DATA_HOME",
                &[APP_DATA_DIR_ID],
                "$XDG_DATA_HOME/com.bcm.terminal",
            ),
            (
                "HOME",
                &[".local", "share", APP_DATA_DIR_ID],
                "$HOME/.local/share/com.bcm.terminal",
            ),
            ("HOME", &[FALLBACK_HOME_DIR_NAME], "$HOME/.bcm-terminal"),
        ],
    };

    let mut out: Vec<(&'static str, PathBuf)> = Vec::new();
    for (env_key, segments, label) in specs {
        let Some(raw) = env_get(env_key) else {
            continue;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let base = Path::new(trimmed);
        if !base.is_absolute() {
            continue;
        }
        let mut candidate = base.to_path_buf();
        for seg in *segments {
            candidate.push(seg);
        }
        if is_inside_temp_env(&candidate, os, env_get) {
            continue;
        }
        if out.iter().any(|(_, existing)| existing == &candidate) {
            continue;
        }
        out.push((*label, candidate));
    }
    out
}

pub fn resolve_persistent_base_data_dir_with<FEnv, FWrite>(
    primary: Result<PathBuf, String>,
    profile: Option<&str>,
    os: TargetOsKind,
    env_get: FEnv,
    check_writable: FWrite,
) -> DataDirResolution
where
    FEnv: Fn(&str) -> Option<String>,
    FWrite: Fn(&Path) -> Result<(), String>,
{
    let mut primary_skip_dir: Option<PathBuf> = None;
    let primary_reason: &'static str = match primary {
        Ok(path) if path.as_os_str().is_empty() => "系统返回空应用数据路径",
        Ok(path) if is_inside_temp_env(&path, os, &env_get) => {
            primary_skip_dir = Some(path);
            "系统应用数据目录位于临时目录"
        }
        Ok(path) => {
            let target_dir = profile_data_dir(&path, profile);
            match check_writable(&target_dir) {
                Ok(()) => {
                    return DataDirResolution {
                        base_dir: Some(path),
                        kind: DataDirResolutionKind::Primary,
                        warning: None,
                    };
                }
                Err(err) => {
                    primary_skip_dir = Some(path);
                    sanitize_dir_error_summary(&err)
                }
            }
        }
        Err(err) => sanitize_dir_error_summary(&err),
    };

    let candidates = persistent_fallback_candidates(os, &env_get);
    let mut last_probe_reason: Option<(&'static str, &'static str)> = None;
    for (label, base_candidate) in candidates {
        if primary_skip_dir
            .as_ref()
            .is_some_and(|skip| skip == &base_candidate)
        {
            continue;
        }
        let target_dir = profile_data_dir(&base_candidate, profile);
        match check_writable(&target_dir) {
            Ok(()) => {
                return DataDirResolution {
                    base_dir: Some(base_candidate),
                    kind: DataDirResolutionKind::PersistentFallback,
                    warning: Some(format!(
                        "系统应用数据目录不可用（{primary_reason}），已改用备用持久化目录（{label}）；请检查系统目录权限，避免设置与监控记录分散。"
                    )),
                };
            }
            Err(err) => {
                last_probe_reason = Some((label, sanitize_dir_error_summary(&err)));
            }
        }
    }

    let detail = last_probe_reason
        .map(|(label, reason)| format!("（最后探测 {label} 失败：{reason}）"))
        .unwrap_or_default();
    DataDirResolution {
        base_dir: None,
        kind: DataDirResolutionKind::MemoryOnly,
        warning: Some(format!(
            "系统应用数据目录不可用（{primary_reason}）且无可用备用持久化目录（已禁止回退到系统临时目录）{detail}；当前处于仅内存保护模式，本次会话的设置与持仓不会保存，请修复目录权限后重启。"
        )),
    }
}

pub fn initialize_app_core_state_for_startup<FEnv, FWrite>(
    primary: Result<PathBuf, String>,
    profile: Option<String>,
    os: TargetOsKind,
    env_get: FEnv,
    check_writable: FWrite,
) -> Result<(AppCoreState, DataDirResolution), String>
where
    FEnv: Fn(&str) -> Option<String>,
    FWrite: Fn(&Path) -> Result<(), String>,
{
    initialize_app_core_state_for_startup_with_lock(
        primary,
        profile,
        os,
        env_get,
        check_writable,
        None,
    )
}

fn paths_refer_to_same_dir(a: &Path, b: &Path, os: TargetOsKind) -> bool {
    if a == b || normalize_path_for_prefix_cmp(a, os) == normalize_path_for_prefix_cmp(b, os) {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => {
            ca == cb || normalize_path_for_prefix_cmp(&ca, os) == normalize_path_for_prefix_cmp(&cb, os)
        }
        _ => false,
    }
}

pub(crate) fn initialize_app_core_state_for_startup_with_lock<FEnv, FWrite>(
    primary: Result<PathBuf, String>,
    profile: Option<String>,
    os: TargetOsKind,
    env_get: FEnv,
    check_writable: FWrite,
    preacquired_profile_lock: Option<(PathBuf, std::fs::File)>,
) -> Result<(AppCoreState, DataDirResolution), String>
where
    FEnv: Fn(&str) -> Option<String>,
    FWrite: Fn(&Path) -> Result<(), String>,
{
    let smoke_override_dir = if profile.is_none() {
        env_get("BCM_SMOKE_DATA_DIR")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    } else {
        None
    };

    let resolution = if let Some(ref smoke_dir) = smoke_override_dir {
        match check_writable(smoke_dir) {
            Ok(()) => DataDirResolution {
                base_dir: Some(smoke_dir.clone()),
                kind: DataDirResolutionKind::Primary,
                warning: None,
            },
            Err(_) => resolve_persistent_base_data_dir_with(
                primary,
                profile.as_deref(),
                os,
                env_get,
                check_writable,
            ),
        }
    } else {
        resolve_persistent_base_data_dir_with(
            primary,
            profile.as_deref(),
            os,
            env_get,
            check_writable,
        )
    };

    let state = match &resolution.base_dir {
        Some(base_data_dir) => {
            let data_dir = profile_data_dir(base_data_dir, profile.as_deref());
            let _ = bcm_storage::init_rolling_logger(&data_dir.join("logs"));
            let (lock_path, profile_lock) = if profile.is_some() {
                let path = data_dir.join("bcm-profile.lock");
                let file = match preacquired_profile_lock {
                    Some((locked_dir, file)) if paths_refer_to_same_dir(&locked_dir, &data_dir, os) => {
                        file
                    }
                    Some((_, file)) => {
                        drop(file);
                        try_acquire_profile_lock(&data_dir)?
                    }
                    None => try_acquire_profile_lock(&data_dir)?,
                };
                (path, file)
            } else {
                drop(preacquired_profile_lock);
                try_acquire_instance_lock(&data_dir, Duration::from_millis(2000))?
            };
            let db_path = data_dir.join("bcm_v2.sqlite3");
            let state = match AppCoreState::open_at(&db_path) {
                Ok(s) => {
                    bcm_storage::log_event(
                        bcm_storage::LogLevel::Info,
                        "startup",
                        &format!(
                            "initialized AppCoreState (sandbox={})",
                            profile.is_some()
                        ),
                    );
                    if let Some(warn) = &resolution.warning {
                        eprintln!("[bcm-app] {warn}");
                        bcm_storage::log_event(bcm_storage::LogLevel::Warn, "startup", warn);
                        s.record_startup_warning(warn.clone());
                    }
                    s
                }
                Err(err) => {
                    let safe_err = bcm_core::sanitize_error_for_ui(&err);
                    eprintln!(
                        "[bcm-app] failed to initialize persistent SQLite database ({safe_err}); entering read-only degraded in-memory mode"
                    );
                    bcm_storage::log_event(
                        bcm_storage::LogLevel::Error,
                        "startup",
                        &format!(
                            "failed to initialize persistent SQLite database ({safe_err}); entering read-only degraded in-memory mode"
                        ),
                    );
                    let fallback = AppCoreState::new_in_memory().map_err(|mem_err| {
                        format!(
                            "初始化内存兜底状态失败: {}",
                            bcm_core::sanitize_error_for_ui(&mem_err)
                        )
                    })?;
                    if let Some(warn) = &resolution.warning {
                        fallback.record_startup_warning(warn.clone());
                    }
                    fallback.mark_db_degraded(&db_path, &err);
                    fallback
                }
            };
            state.set_instance_lock_path(lock_path);
            state.set_profile_lock_file(profile_lock);
            state
        }
        None => {
            let fallback = AppCoreState::new_in_memory().map_err(|mem_err| {
                format!(
                    "初始化内存兜底状态失败: {}",
                    bcm_core::sanitize_error_for_ui(&mem_err)
                )
            })?;
            let warn = resolution.warning.clone().unwrap_or_else(|| {
                "系统应用数据目录不可用（已禁止回退到系统临时目录），当前处于仅内存保护模式；本次会话的设置与持仓不会保存。".to_string()
            });
            eprintln!("[bcm-app] {warn}");
            fallback.mark_ephemeral_memory_only(warn);
            fallback
        }
    };

    state.set_runtime_profile(profile);
    Ok((state, resolution))
}

#[cfg(desktop)]
pub(crate) fn ensure_desktop_tray<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    shutdown: tokio_util::sync::CancellationToken,
) -> bool {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    if app.tray_by_id("main-tray").is_some() {
        return true;
    }
    let Ok(show_item) = MenuItem::with_id(app, "show_main", "显示主界面", true, None::<&str>) else {
        return false;
    };
    let Ok(quit_item) = MenuItem::with_id(app, "quit_app", "退出程序", true, None::<&str>) else {
        return false;
    };
    let Ok(menu) = Menu::with_items(app, &[&show_item, &quit_item]) else {
        return false;
    };

    let mut builder = TrayIconBuilder::with_id("main-tray")
        .menu(&menu)
        .tooltip("BCM Terminal")
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                restore_desktop_main_window(tray.app_handle());
            }
        })
        .on_menu_event(move |app_handle, event| match event.id.as_ref() {
            "show_main" => {
                restore_desktop_main_window(app_handle);
            }
            "quit_app" => {
                shutdown.cancel();
                app_handle.exit(0);
            }
            _ => {}
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    match builder.build(app) {
        Ok(_) => true,
        Err(err) => {
            eprintln!("[bcm-app] failed to build desktop tray icon: {err}");
            false
        }
    }
}

#[cfg(desktop)]
fn setup_desktop_tray(app: &tauri::App, shutdown: tokio_util::sync::CancellationToken) -> bool {
    ensure_desktop_tray(app.handle(), shutdown)
}

#[cfg(desktop)]
pub(crate) fn build_desktop_alert_overlay_window(
    app: &tauri::AppHandle,
) -> Option<tauri::WebviewWindow> {
    if let Some(existing) = app.get_webview_window("alert-overlay") {
        return Some(existing);
    }
    match tauri::WebviewWindowBuilder::new(
        app,
        "alert-overlay",
        tauri::WebviewUrl::App("index.html#alert-overlay".into()),
    )
    .title("BCM Terminal 信号弹窗")
    .inner_size(
        commands::ALERT_OVERLAY_LOGICAL_WIDTH,
        commands::ALERT_OVERLAY_LOGICAL_HEIGHT,
    )
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .visible(false)
    .resizable(false)
    .focused(false)
    .build()
    {
        Ok(win) => Some(win),
        Err(err) => {
            eprintln!("[bcm-app] failed to build alert-overlay window: {err}");
            None
        }
    }
}

#[cfg(desktop)]
fn setup_desktop_alert_overlay(app: &tauri::App) {
    let _ = build_desktop_alert_overlay_window(app.handle());
}

#[cfg(desktop)]
fn wait_for_relaunch_handoff_if_needed() {
    if let Ok(lock_path) = std::env::var("BCM_RELAUNCH_WAIT_LOCK") {
        std::env::remove_var("BCM_RELAUNCH_WAIT_LOCK");
        std::env::remove_var("BCM_RELAUNCH_WAIT_MS");
        let path = PathBuf::from(lock_path);
        if let Ok(file) = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)
        {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                match file.try_lock() {
                    Ok(()) => {
                        drop(file);
                        std::thread::sleep(Duration::from_millis(50));
                        break;
                    }
                    Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    Err(_) => break,
                }
            }
        }
        return;
    }
    if let Ok(raw_ms) = std::env::var("BCM_RELAUNCH_WAIT_MS") {
        std::env::remove_var("BCM_RELAUNCH_WAIT_MS");
        if let Ok(ms) = raw_ms.trim().parse::<u64>() {
            std::thread::sleep(Duration::from_millis(ms.min(3000)));
        }
    }
}

#[cfg(desktop)]
fn spawn_relaunch_after_exit(lock_path: Option<PathBuf>) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut cmd = std::process::Command::new(exe);
    if let Some(path) = lock_path {
        cmd.env("BCM_RELAUNCH_WAIT_LOCK", path);
    } else {
        cmd.env("BCM_RELAUNCH_WAIT_MS", "950");
    }
    if let Err(err) = cmd.spawn() {
        eprintln!("[bcm-app] failed to respawn app after exit-window launch: {err}");
    }
}

#[cfg(target_os = "android")]
fn stop_android_foreground_service_on_exit(app_handle: &tauri::AppHandle) {
    let handle = app_handle.clone();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        use tauri_plugin_bcm_android::BcmAndroidExt;
        tauri::async_runtime::block_on(async {
            let _ = tokio::time::timeout(
                Duration::from_millis(200),
                handle.bcm_android().set_foreground_service(false),
            )
            .await;
        });
        let _ = tx.send(());
    });
    let _ = rx.recv_timeout(Duration::from_millis(250));
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    bcm_storage::install_panic_hook();
    #[cfg(desktop)]
    wait_for_relaunch_handoff_if_needed();

    let active_profile = match parse_runtime_profile_env(std::env::var("BCM_PROFILE").ok().as_deref()) {
        Ok(p) => p,
        Err(err) => {
            handle_webview_build_failure(&err, true);
            std::process::exit(1);
        }
    };
    #[cfg(desktop)]
    let is_sandbox = active_profile.is_some();

    let (preacquired_lock, preacquired_webview_dir) = if active_profile.is_some() {
        match prepare_sandbox_preflight_with(
            active_profile.as_deref(),
            TargetOsKind::current(),
            |key| std::env::var(key).ok(),
            ensure_persistent_dir_writable,
        ) {
            Ok(Some(preflight)) => {
                #[cfg(windows)]
                if let Some(ref wv_dir) = preflight.webview_data_dir {
                    std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", wv_dir);
                }
                (
                    Arc::new(std::sync::Mutex::new(Some((
                        preflight.data_dir,
                        preflight.lock_file,
                    )))),
                    preflight.webview_data_dir,
                )
            }
            Ok(None) => (Arc::new(std::sync::Mutex::new(None)), None),
            Err(err) => {
                handle_webview_build_failure(&err, true);
                std::process::exit(1);
            }
        }
    } else {
        (Arc::new(std::sync::Mutex::new(None)), None)
    };

    #[cfg(desktop)]
    let builder = if !is_sandbox {
        tauri::Builder::default().plugin(tauri_plugin_single_instance::init(
            |app, _argv, _cwd| {
                if let Some(state) = app.try_state::<Arc<AppCoreState>>() {
                    if state.shutdown.is_cancelled() {
                        if state.try_claim_relaunch_on_shutdown() {
                            spawn_relaunch_after_exit(state.instance_lock_path());
                        }
                        return;
                    }
                }
                restore_desktop_main_window(app);
            },
        ))
    } else {
        tauri::Builder::default()
    };
    #[cfg(not(desktop))]
    let builder = tauri::Builder::default();

    let builder = builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_bcm_android::init());
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let builder = if !is_sandbox {
        builder.plugin(tauri_plugin_updater::Builder::new().build())
    } else {
        builder
    };

    let setup_profile = active_profile.clone();
    let setup_lock = preacquired_lock.clone();
    let smoke_exit_on_close = std::env::var("BCM_SMOKE_EXIT_ON_CLOSE")
        .is_ok_and(|v| v.trim() == "1");
    #[cfg(all(desktop, not(windows), not(target_os = "macos")))]
    let setup_webview_dir = preacquired_webview_dir.clone();
    #[cfg(any(not(desktop), windows, target_os = "macos"))]
    let _ = preacquired_webview_dir;
    let app_build = builder
        .on_window_event(move |window, event| {
            #[cfg(not(desktop))]
            let _ = (window, event, smoke_exit_on_close);
            #[cfg(desktop)]
            if let WindowEvent::CloseRequested { api, .. } = event {
                let state_opt = window.app_handle().try_state::<Arc<AppCoreState>>();
                let sandbox_mode = state_opt
                    .as_ref()
                    .map(|s| s.is_sandbox())
                    .unwrap_or(is_sandbox);
                let tray_available = state_opt
                    .as_ref()
                    .map(|s| s.is_tray_available())
                    .unwrap_or(false);
                if should_hide_window_on_close_with_exit_env(
                    window.label(),
                    sandbox_mode,
                    tray_available,
                    smoke_exit_on_close,
                ) {
                    api.prevent_close();
                    if window.label() == "alert-overlay" {
                        if let Some(st) = &state_opt {
                            if st.feishu_alarm.is_active() {
                                let _ = st.stop_feishu_alarm_inner(Some(window.app_handle()));
                            }
                        }
                    }
                    let _ = window.hide();
                } else if should_exit_app_on_window_close_with_exit_env(
                    window.label(),
                    sandbox_mode,
                    tray_available,
                    smoke_exit_on_close,
                ) {
                    if let Some(st) = &state_opt {
                        st.shutdown.cancel();
                    }
                    if let Some(overlay) = window.app_handle().get_webview_window("alert-overlay") {
                        let _ = overlay.destroy();
                    }
                    window.app_handle().exit(0);
                }
            }
        })
        .setup(move |app| {
            #[cfg(target_os = "android")]
            {
                struct AppAndroidKeystoreBridge(tauri::AppHandle);
                impl bcm_storage::AndroidKeystoreBridge for AppAndroidKeystoreBridge {
                    fn wrap_key(&self, alias: &str, plain_key: &[u8; 32]) -> Result<Vec<u8>, String> {
                        use tauri_plugin_bcm_android::BcmAndroidExt;
                        self.0.bcm_android().wrap_master_key(alias, plain_key)
                    }

                    fn unwrap_key(
                        &self,
                        alias: &str,
                        wrapped_blob: &[u8],
                    ) -> Result<zeroize::Zeroizing<[u8; 32]>, String> {
                        use tauri_plugin_bcm_android::BcmAndroidExt;
                        self.0.bcm_android().unwrap_master_key(alias, wrapped_blob)
                    }
                }
                bcm_storage::register_android_keystore_bridge(Arc::new(
                    AppAndroidKeystoreBridge(app.handle().clone()),
                ));
                use tauri_plugin_bcm_android::BcmAndroidExt;
                if let Ok(info) = app.bcm_android().get_system_proxy_sync() {
                    commands::AppCoreState::apply_android_system_proxy_info(info);
                }
            }
            let preacquired = setup_lock.lock().ok().and_then(|mut g| g.take());
            let (state, _resolution) = initialize_app_core_state_for_startup_with_lock(
                app.path().app_data_dir().map_err(|e| e.to_string()),
                setup_profile.clone(),
                TargetOsKind::current(),
                |key| std::env::var(key).ok(),
                ensure_persistent_dir_writable,
                preacquired,
            )
            .map_err(|err| {
                eprintln!("[bcm-app] {}", bcm_core::sanitize_error_for_ui(&err));
                std::io::Error::other(err)
            })?;
            let state = Arc::new(state);
            state.set_main_app_handle(app.handle().clone());
            app.manage(state.clone());

            let deferred_windows: Vec<_> = app
                .config()
                .app
                .windows
                .iter()
                .filter(|w| !w.create)
                .cloned()
                .collect();
            for window_config in deferred_windows {
                #[cfg_attr(not(desktop), allow(unused_mut))]
                let mut wb = tauri::WebviewWindowBuilder::from_config(app.handle(), &window_config)?;
                #[cfg(target_os = "macos")]
                if window_config.label == "main" {
                    if let Some(ref prof) = setup_profile {
                        wb = wb.profile_identifier(sandbox_webview_profile_identifier(prof));
                    }
                }
                #[cfg(all(desktop, not(windows), not(target_os = "macos")))]
                if window_config.label == "main" {
                    if let Some(ref wv_dir) = setup_webview_dir {
                        wb = wb.data_directory(wv_dir.clone());
                    }
                }
                #[cfg(desktop)]
                if window_config.label == "main" && setup_profile.is_some() {
                    wb = wb
                        .title("BCM Terminal [试用分身]")
                        .skip_taskbar(true)
                        .always_on_bottom(true);
                }
                wb.build()?;
            }

            #[cfg(desktop)]
            if setup_profile.is_some() {
                let sb_dir = state.sandbox_data_dir();
                crate::sandbox_bridge::maybe_start_sandbox_bridge(
                    app.handle().clone(),
                    state.clone(),
                    sb_dir.as_deref(),
                );
            }

            #[cfg(desktop)]
            if setup_profile.is_none() {
                let tray_ok = setup_desktop_tray(app, state.shutdown.clone());
                state.set_tray_available(tray_ok);
                if tray_ok {
                    setup_desktop_alert_overlay(app);
                }
            }

            let initial_proxy = state
                .get_settings_sync()
                .map(|s| s.proxy_mode)
                .unwrap_or_default();
            state.set_futures_app_handle(app.handle().clone());
            state.restart_ws_stream(initial_proxy);

            #[cfg(target_os = "android")]
            {
                let bg_keepalive = state
                    .get_settings_sync()
                    .is_ok_and(|s| s.android_bg_keepalive_enabled.unwrap_or(false));
                if bg_keepalive && !state.is_sandbox() {
                    let app_for_android = app.handle().clone();
                    tauri::async_runtime::spawn(async move {
                        use tauri::Emitter;
                        use tauri_plugin_bcm_android::BcmAndroidExt;
                        if let Ok(st) = app_for_android
                            .bcm_android()
                            .set_foreground_service(true)
                            .await
                        {
                            let _ = app_for_android.emit("mobile-monitoring-status", &st);
                        }
                    });
                }

                let app_for_events = app.handle().clone();
                let state_for_events = state.clone();
                spawn_supervised_worker(
                    "android-native-events",
                    Some(app.handle().clone()),
                    state.clone(),
                    move || {
                        let app_handle = app_for_events.clone();
                        let st = state_for_events.clone();
                        async move {
                            use tauri_plugin_bcm_android::BcmAndroidExt;
                            loop {
                                let res = tokio::select! {
                                    _ = st.shutdown.cancelled() => break,
                                    r = app_handle.bcm_android().await_native_events() => r,
                                };
                                match res {
                                    Ok(events) if !events.is_empty() => {
                                        st.handle_android_native_events(Some(&app_handle), events)
                                            .await;
                                    }
                                    Ok(_) => {}
                                    Err(err) => {
                                        eprintln!("[bcm-app] android await_native_events error: {err}");
                                        tokio::select! {
                                            _ = st.shutdown.cancelled() => break,
                                            _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                                        }
                                    }
                                }
                            }
                        }
                    },
                );
            }

            let state_probe = state.clone();
            tauri::async_runtime::spawn(async move {
                if state_probe.shutdown.is_cancelled() {
                    return;
                }
                let pool = state_probe.endpoint_pool.read().await.clone();
                let bapi = state_probe.bapi_pool.read().await.clone();
                let state_fapi = state_probe.clone();
                let fapi_warm = async move {
                    let _ = pool.probe_all("/fapi/v1/time").await;
                    if state_fapi.shutdown.is_cancelled() {
                        return;
                    }
                    let client = state_fapi.futures_client().await;
                    if state_fapi.shutdown.is_cancelled() {
                        return;
                    }
                    if let Ok(ticks) = client.fetch_24hr_tickers().await {
                        let _ = state_fapi.ticker_tx.send(ticks);
                    }
                };
                let state_bapi = state_probe.clone();
                let bapi_warm = async move {
                    let _ = bapi
                        .probe_all("/bapi/futures/v1/public/future/common/get-funding-info")
                        .await;
                    if state_bapi.shutdown.is_cancelled() {
                        return;
                    }
                    let warm_square_query = SquareFeedQuery {
                        tab: SquareFeedTab::Discover,
                        page_index: 1,
                        page_size: 12,
                        coin: None,
                    };
                    let warm_copy_lobby_query = LobbyQuery {
                        page_number: 1,
                        page_size: 20,
                        time_range: "30D".into(),
                        data_type: "PNL".into(),
                        nickname: String::new(),
                        hide_full: false,
                    };
                    let _ = tokio::join!(
                        state_bapi.get_or_fetch_square_feed(
                            &warm_square_query,
                            AppCoreState::SQUARE_FEED_CACHE_TTL_MS,
                        ),
                        state_bapi.get_or_fetch_copy_lobby(
                            &warm_copy_lobby_query,
                            AppCoreState::COPY_LOBBY_CACHE_TTL_MS,
                        )
                    );
                };
                tokio::select! {
                    _ = state_probe.shutdown.cancelled() => {}
                    _ = async { tokio::join!(fapi_warm, bapi_warm); } => {}
                }
            });

            let state_proxy_watch = state.clone();
            spawn_supervised_worker(
                "system-proxy-watcher",
                Some(app.handle().clone()),
                state.clone(),
                move || {
                    let st = state_proxy_watch.clone();
                    async move {
                        loop {
                            tokio::select! {
                                _ = st.shutdown.cancelled() => break,
                                _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                            }
                            st.sync_system_proxy_if_changed().await;
                        }
                    }
                },
            );

            let state_rest_ticker = state.clone();
            spawn_supervised_worker(
                "rest-ticker-fallback",
                Some(app.handle().clone()),
                state.clone(),
                move || {
                    let st = state_rest_ticker.clone();
                    async move {
                        let mut consecutive_errs: u32 = 0;
                        let mut observed_epoch = st.network_epoch();
                        loop {
                            let backoff_wait = if consecutive_errs > 0 {
                                let exp_secs = (6u64 << consecutive_errs.min(3)).min(30);
                                Duration::from_secs(exp_secs)
                            } else {
                                Duration::from_secs(5)
                            };
                            let epoch_changed = st
                                .sleep_until_timeout_or_network_epoch(backoff_wait, observed_epoch)
                                .await;
                            if st.shutdown.is_cancelled() {
                                break;
                            }
                            if epoch_changed || st.network_epoch() != observed_epoch {
                                observed_epoch = st.network_epoch();
                                consecutive_errs = 0;
                            }
                            let now_ms = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .map(|d| d.as_millis() as i64)
                                .unwrap_or(0);
                            let last_ws = st
                                .last_ws_mini_ticker_ms
                                .load(Ordering::Relaxed);
                            if last_ws == 0 || now_ms.saturating_sub(last_ws) >= 5_000 {
                                let poll_epoch = st.network_epoch();
                                let client = st.futures_client().await;
                                match client.fetch_24hr_tickers().await {
                                    Ok(ticks) => {
                                        consecutive_errs = 0;
                                        let _ = st.ticker_tx.send(ticks);
                                    }
                                    Err(err) => {
                                        if st.network_epoch() != poll_epoch {
                                            observed_epoch = st.network_epoch();
                                            consecutive_errs = 0;
                                            continue;
                                        }
                                        consecutive_errs = consecutive_errs.saturating_add(1);
                                        let rl_backoff =
                                            anomaly_worker::rate_limit_backoff_duration(&err);
                                        if !rl_backoff.is_zero() {
                                            let rl_epoch_changed = st
                                                .sleep_until_timeout_or_network_epoch(
                                                    rl_backoff,
                                                    poll_epoch,
                                                )
                                                .await;
                                            if st.shutdown.is_cancelled() {
                                                break;
                                            }
                                            if rl_epoch_changed || st.network_epoch() != poll_epoch
                                            {
                                                observed_epoch = st.network_epoch();
                                                consecutive_errs = 0;
                                            }
                                        }
                                    }
                                }
                            } else {
                                consecutive_errs = 0;
                            }
                        }
                    }
                },
            );

            copy_poller::spawn_copy_monitor_poller(app.handle().clone(), state.clone());
            anomaly_worker::spawn_anomaly_monitor(app.handle().clone(), state.clone());
            square_poller::spawn_square_monitor_poller(app.handle().clone(), state.clone());
            strategy_worker::spawn_strategy_worker(app.handle().clone(), state.clone());
            strategy_worker::spawn_meme_radar_worker(app.handle().clone(), state.clone());

            #[cfg(all(desktop, unix))]
            {
                let app_for_sigterm = app.handle().clone();
                let st_for_sigterm = state.clone();
                spawn_supervised_worker(
                    "sigterm-exit",
                    Some(app.handle().clone()),
                    state.clone(),
                    move || {
                        let app_handle = app_for_sigterm.clone();
                        let st = st_for_sigterm.clone();
                        async move {
                            if let Ok(mut sigterm) = tokio::signal::unix::signal(
                                tokio::signal::unix::SignalKind::terminate(),
                            ) {
                                tokio::select! {
                                    _ = st.shutdown.cancelled() => {}
                                    _ = sigterm.recv() => {
                                        st.shutdown.cancel();
                                        app_handle.exit(0);
                                    }
                                }
                            }
                        }
                    },
                );
            }

            let state_maint = state.clone();
            spawn_supervised_worker(
                "sqlite-wal-maintenance",
                Some(app.handle().clone()),
                state.clone(),
                move || {
                    let st = state_maint.clone();
                    async move {
                        run_wal_maintenance_loop(
                            st,
                            Duration::from_secs(5),
                            Duration::from_secs(600),
                        )
                        .await;
                    }
                },
            );

            let app_handle = app.handle().clone();
            let state_ticks = state.clone();
            spawn_supervised_worker(
                "ticker-batch-emitter",
                Some(app.handle().clone()),
                state.clone(),
                move || {
                    let mut rx = state_ticks.ticker_tx.subscribe();
                    let handle = app_handle.clone();
                    let st = state_ticks.clone();
                    async move {
                        let mut last_emit = Instant::now() - Duration::from_secs(1);
                        loop {
                            tokio::select! {
                                _ = st.shutdown.cancelled() => break,
                                res = rx.recv() => {
                                    let (batch, was_lagged) = match res {
                                        Ok(b) => (b, false),
                                        Err(RecvError::Lagged(skipped)) => {
                                            eprintln!("[bcm-app] main ticker_tx lagged by {skipped} batches, syncing latest snapshot");
                                            (Vec::new(), true)
                                        }
                                        Err(RecvError::Closed) => break,
                                    };
                                    let is_multi_symbol = was_lagged || batch.len() > 1;
                                    if !batch.is_empty() {
                                        st.record_ticker_batch(batch).await;
                                    }
                                    if is_multi_symbol || last_emit.elapsed() >= Duration::from_millis(250) {
                                        last_emit = Instant::now();
                                        let active_sym = st
                                            .active_futures_sub
                                            .lock()
                                            .map(|g| g.0.clone())
                                            .unwrap_or_else(|p| p.into_inner().0.clone());
                                        let map = st.latest_ticks.read().await;
                                        let mut emit_subset: Vec<_> = PRIORITY_SYMBOLS
                                            .iter()
                                            .filter_map(|sym| map.get(*sym).cloned())
                                            .collect();
                                        if !PRIORITY_SYMBOLS.contains(&active_sym.as_str()) {
                                            if let Some(active_tick) = map.get(&active_sym).cloned() {
                                                emit_subset.push(active_tick);
                                            }
                                        }
                                        drop(map);
                                        if !emit_subset.is_empty() {
                                            let _ = handle.emit("ticker-batch", &emit_subset);
                                        }
                                    }
                                }
                            }
                        }
                    }
                },
            );

            Ok(())
        })
        .invoke_handler(invoke_with_window_acl(tauri::generate_handler![
            commands::get_settings,
            commands::get_overlay_theme,
            commands::get_overlay_pending_alerts,
            commands::save_settings,
            commands::save_secret,
            commands::save_secrets_batch,
            commands::get_secret_status,
            commands::test_channel,
            commands::test_coinglass_api_key,
            commands::probe_endpoints,
            commands::get_endpoint_health,
            commands::list_alerts,
            commands::get_initial_ticks,
            commands::trigger_demo_alert,
            commands::dismiss_alert_overlay,
            commands::get_feishu_alarm_status,
            commands::stop_feishu_alarm,
            commands::test_feishu_alarm,
            commands::query_copy_lobby,
            commands::get_cached_copy_lobby,
            commands::get_trader_snapshot,
            commands::get_cached_trader_snapshots,
            commands::list_watched_traders,
            commands::upsert_watched_trader,
            commands::remove_watched_trader,
            commands::get_derivatives_overview,
            commands::list_elf_anomalies,
            commands::get_anomaly_rule_config,
            commands::get_anomaly_ws_status,
            commands::save_anomaly_rule_config,
            commands::list_price_alert_rules,
            commands::upsert_price_alert_rule,
            commands::delete_price_alert_rule,
            commands::get_futures_market_snapshot,
            commands::get_futures_ws_status,
            commands::subscribe_futures_market,
            commands::query_square_feed,
            commands::get_square_comments,
            commands::fetch_trusted_media_image,
            commands::list_watched_square_creators,
            commands::upsert_watched_square_creator,
            commands::remove_watched_square_creator,
            commands::list_square_bookmarks,
            commands::toggle_square_bookmark,
            commands::list_cached_square_posts,
            commands::get_personal_account_snapshot,
            commands::compare_personal_with_trader,
            commands::check_app_update,
            commands::install_app_update,
            commands::get_runtime_profile,
            commands::retry_open_persistent_db,
            commands::reset_corrupt_settings_and_unlock,
            commands::reset_corrupt_anomaly_config_and_unlock,
            commands::get_strategy_state,
            commands::save_strategy_config,
            commands::run_strategy_backtest,
            commands::compare_strategy_presets,
            commands::reset_paper_portfolio,
            commands::trigger_strategy_kill_switch,
            commands::test_testnet_connection,
            commands::get_meme_radar_state,
            commands::save_meme_sniper_config,
            commands::scan_golden_dogs_now,
            commands::paper_snipe_golden_dog,
            commands::close_paper_meme_position,
            commands::reset_paper_meme_portfolio,
            commands::open_external_url,
            commands::get_mobile_monitoring_status,
            commands::request_mobile_notification_permission,
            commands::set_mobile_background_service,
            commands::open_mobile_battery_optimization_settings,
            commands::open_mobile_notification_settings,
            commands::export_config_backup,
            commands::preview_config_backup,
            commands::import_config_backup,
            commands::export_diagnostic_report,
            commands::export_trade_review,
            commands::sandbox_bridge_reply,
        ]))
        .build(tauri::generate_context!());

    let app = match app_build {
        Ok(app) => app,
        Err(err) => {
            let is_sandbox = active_profile.is_some();
            handle_webview_build_failure(&err.to_string(), is_sandbox);
            std::process::exit(1);
        }
    };

    app.run(|app_handle, event| {
        #[cfg(target_os = "macos")]
        if let RunEvent::Reopen {
            has_visible_windows,
            ..
        } = event
        {
            let (main_visible, main_minimized) = app_handle
                .get_webview_window("main")
                .map(|w| {
                    (
                        w.is_visible().unwrap_or(false),
                        w.is_minimized().unwrap_or(false),
                    )
                })
                .unwrap_or((false, false));
            if should_restore_on_macos_reopen(has_visible_windows, main_visible, main_minimized) {
                restore_desktop_main_window(app_handle);
            }
        }
        #[cfg(target_os = "android")]
        if matches!(event, RunEvent::Resumed) {
            if let Some(state) = app_handle.try_state::<Arc<AppCoreState>>() {
                let st = state.inner().clone();
                let handle = app_handle.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = st.handle_android_resume(Some(&handle)).await;
                });
            }
        }
        if matches!(event, RunEvent::ExitRequested { .. }) {
            if let Some(state) = app_handle.try_state::<Arc<AppCoreState>>() {
                state.shutdown.cancel();
            }
        }
        if matches!(event, RunEvent::Exit) {
            #[cfg(target_os = "android")]
            stop_android_foreground_service_on_exit(app_handle);
            #[cfg(desktop)]
            app_handle.cleanup_before_exit();
            if let Some(state) = app_handle.try_state::<Arc<AppCoreState>>() {
                if !state.exit_checkpoint_completed.swap(true, Ordering::SeqCst) {
                    if let Err(err) = shutdown_and_checkpoint_storage_bounded(
                        &state.shutdown,
                        state.active_storage(),
                        Duration::from_millis(60),
                        Duration::from_millis(800),
                    ) {
                        eprintln!("[bcm-app] exit WAL checkpoint warning: {err}");
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{profile_data_dir, runtime_profile_from};
    use std::path::Path;

    #[test]
    fn test_runtime_profile_validation_and_data_dir_isolation() {
        assert_eq!(runtime_profile_from(Some("dogfood")), Some("dogfood".to_string()));
        assert_eq!(runtime_profile_from(Some("ai-user-1")), Some("ai-user-1".to_string()));
        assert_eq!(runtime_profile_from(None), None);
        assert_eq!(runtime_profile_from(Some("")), None);
        assert_eq!(runtime_profile_from(Some("../escape")), None);
        assert_eq!(runtime_profile_from(Some("DogFood")), None);
        let too_long = "a".repeat(33);
        assert_eq!(runtime_profile_from(Some(&too_long)), None);

        let base = Path::new("app_data_base");
        assert_eq!(profile_data_dir(base, None), base);
        assert_eq!(
            profile_data_dir(base, Some("dogfood")),
            base.join("profiles").join("dogfood")
        );
        assert_eq!(profile_data_dir(base, Some("../bad")), base);
    }

    #[test]
    fn test_webview_startup_error_formatting_and_window_close_policy() {
        let lock_msg = super::format_webview_startup_error_zh("HRESULT(0x800700AA) EBWebView in use");
        assert!(lock_msg.contains("0x800700AA") || lock_msg.contains("占用"));

        let missing_msg = super::format_webview_startup_error_zh("WebView2 runtime not found");
        assert!(missing_msg.contains("WebView2"));

        assert!(super::should_hide_window_on_close("main", false, true));
        assert!(
            !super::should_hide_window_on_close("main", false, false),
            "when tray creation failed, closing main must exit instead of hiding forever"
        );
        assert!(
            super::should_hide_window_on_close("alert-overlay", false, false),
            "closing alert-overlay via Alt+F4 must hide instead of destroying window"
        );
        assert!(!super::should_hide_window_on_close("main", true, true));
    }

    #[test]
    fn test_try_acquire_profile_lock_blocks_concurrent_same_profile() {
        let dir = tempfile::tempdir().expect("tempdir");
        let lock1 = super::try_acquire_profile_lock(dir.path()).expect("first lock");
        let err = super::try_acquire_profile_lock(dir.path())
            .expect_err("second lock on same profile dir must fail cleanly");
        assert!(err.contains("已在运行中"), "unexpected lock error: {err}");
        drop(lock1);
        let _lock2 = super::try_acquire_profile_lock(dir.path())
            .expect("lock must succeed after first holder drops");
    }

    #[test]
    fn test_app_data_dir_failure_uses_controlled_persistent_fallback_and_warns() {
        let dir = tempfile::tempdir().expect("tempdir");
        let blocked_file = dir.path().join("blocked_as_file");
        std::fs::write(&blocked_file, b"not a directory").expect("create blocking file");
        let fallback_local = dir.path().join("persistent_local");
        let temp_trap = dir.path().join("system_temp");
        std::fs::create_dir_all(&temp_trap).expect("create temp trap");

        let env_map = std::collections::HashMap::from([
            ("TEMP", temp_trap.to_string_lossy().to_string()),
            ("TMP", temp_trap.to_string_lossy().to_string()),
            ("APPDATA", blocked_file.to_string_lossy().to_string()),
            (
                "LOCALAPPDATA",
                fallback_local.to_string_lossy().to_string(),
            ),
        ]);

        let (state, res) = super::initialize_app_core_state_for_startup(
            Err(format!("permission denied at {}", blocked_file.display())),
            None,
            super::TargetOsKind::Windows,
            |k| env_map.get(k).cloned(),
            super::ensure_persistent_dir_writable,
        )
        .expect("startup state must initialize");

        assert_eq!(res.kind, super::DataDirResolutionKind::PersistentFallback);
        assert_eq!(
            res.base_dir.as_deref(),
            Some(fallback_local.join("com.bcm.terminal").as_path())
        );
        assert!(fallback_local
            .join("com.bcm.terminal")
            .join("bcm_v2.sqlite3")
            .exists());
        assert!(!state.db_degraded.load(std::sync::atomic::Ordering::SeqCst));
        let warnings = state
            .get_runtime_profile_info()
            .startup_warnings
            .expect("persistent fallback must populate startup_warnings");
        let joined = warnings.join(" ");
        assert!(joined.contains("备用持久化目录"));
        assert!(
            !joined.contains(&blocked_file.to_string_lossy().to_string()),
            "startup warning must not leak raw local paths: {joined}"
        );
    }

    #[test]
    fn test_primary_dir_in_temp_or_unwritable_falls_back_to_persistent_dir() {
        let dir = tempfile::tempdir().expect("tempdir");
        let temp_trap = dir.path().join("system_temp");
        std::fs::create_dir_all(&temp_trap).expect("create temp trap");
        let primary_in_temp = temp_trap.join("com.bcm.terminal");
        let blocked_primary = dir.path().join("blocked_primary");
        std::fs::write(&blocked_primary, b"file").expect("create blocking file");
        let fallback_home = dir.path().join("home_dir");

        let env_map = std::collections::HashMap::from([
            ("TEMP", temp_trap.to_string_lossy().to_string()),
            ("USERPROFILE", fallback_home.to_string_lossy().to_string()),
        ]);

        let res_temp = super::resolve_persistent_base_data_dir_with(
            Ok(primary_in_temp),
            None,
            super::TargetOsKind::Windows,
            |k| env_map.get(k).cloned(),
            super::ensure_persistent_dir_writable,
        );
        assert_eq!(
            res_temp.kind,
            super::DataDirResolutionKind::PersistentFallback
        );
        assert_eq!(
            res_temp.base_dir.as_deref(),
            Some(fallback_home.join(".bcm-terminal").as_path())
        );

        let res_unwritable = super::resolve_persistent_base_data_dir_with(
            Ok(blocked_primary),
            None,
            super::TargetOsKind::Windows,
            |k| env_map.get(k).cloned(),
            super::ensure_persistent_dir_writable,
        );
        assert_eq!(
            res_unwritable.kind,
            super::DataDirResolutionKind::PersistentFallback
        );
        assert_eq!(
            res_unwritable.base_dir.as_deref(),
            Some(fallback_home.join(".bcm-terminal").as_path())
        );
    }

    #[test]
    fn test_app_data_dir_and_fallbacks_unavailable_locks_memory_mode_without_temp() {
        let dir = tempfile::tempdir().expect("tempdir");
        let temp_trap = dir.path().join("system_temp");
        std::fs::create_dir_all(&temp_trap).expect("create temp trap");
        let env_map = std::collections::HashMap::from([
            ("TEMP", temp_trap.to_string_lossy().to_string()),
            (
                "APPDATA",
                temp_trap.join("spoofed").to_string_lossy().to_string(),
            ),
        ]);

        let (state, res) = super::initialize_app_core_state_for_startup(
            Err("app_data_dir failed".to_string()),
            Some("dogfood".to_string()),
            super::TargetOsKind::Windows,
            |k| env_map.get(k).cloned(),
            super::ensure_persistent_dir_writable,
        )
        .expect("memory fallback must initialize");

        assert_eq!(res.kind, super::DataDirResolutionKind::MemoryOnly);
        assert!(res.base_dir.is_none());
        assert!(state.db_degraded.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!temp_trap.join("com.bcm.terminal").exists());
        assert!(!temp_trap.join("spoofed").exists());
        let info = state.get_runtime_profile_info();
        assert!(info.db_degraded);
        let warnings = info
            .startup_warnings
            .expect("memory-only fallback must populate startup_warnings");
        assert!(warnings.iter().any(|w| w.contains("仅内存保护模式")));
        let save_err = state
            .save_settings_sync(Default::default())
            .expect_err("ephemeral memory mode must reject persistent writes");
        assert!(save_err.contains("仅内存保护模式"));
    }

    #[test]
    fn test_primary_dir_open_failure_locks_db_degraded_and_warns_without_path_leak() {
        let dir = tempfile::tempdir().expect("tempdir");
        let primary_dir = dir.path().join("primary_appdata");
        std::fs::create_dir_all(&primary_dir).expect("create primary");
        // Make bcm_v2.sqlite3 an existing directory so SQLite open_at fails while dir is writable.
        std::fs::create_dir_all(primary_dir.join("bcm_v2.sqlite3")).expect("block sqlite file");

        let (state, res) = super::initialize_app_core_state_for_startup(
            Ok(primary_dir.clone()),
            None,
            super::TargetOsKind::Windows,
            |_| None,
            super::ensure_persistent_dir_writable,
        )
        .expect("open failure must degrade safely to locked memory mode");

        assert_eq!(res.kind, super::DataDirResolutionKind::Primary);
        assert!(state.db_degraded.load(std::sync::atomic::Ordering::SeqCst));
        let info = state.get_runtime_profile_info();
        assert!(info.db_degraded);
        let warnings = info
            .startup_warnings
            .expect("db open failure must populate startup_warnings");
        let joined = warnings.join(" ");
        assert!(joined.contains("只读保护态"));
        assert!(
            !joined.contains(&primary_dir.to_string_lossy().to_string()),
            "startup warning must not leak raw local filesystem paths: {joined}"
        );
    }

    #[test]
    fn test_cross_platform_persistent_fallback_chains_macos_and_unix() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mac_home = dir.path().join("mac_home");
        let unix_xdg = dir.path().join("xdg_data");
        let mac_env =
            std::collections::HashMap::from([("HOME", mac_home.to_string_lossy().to_string())]);
        let unix_env = std::collections::HashMap::from([
            ("XDG_DATA_HOME", unix_xdg.to_string_lossy().to_string()),
            (
                "HOME",
                dir.path().join("unix_home").to_string_lossy().to_string(),
            ),
        ]);

        let mac_res = super::resolve_persistent_base_data_dir_with(
            Err("no app data".to_string()),
            None,
            super::TargetOsKind::MacOs,
            |k| mac_env.get(k).cloned(),
            super::ensure_persistent_dir_writable,
        );
        assert_eq!(
            mac_res.kind,
            super::DataDirResolutionKind::PersistentFallback
        );
        assert_eq!(
            mac_res.base_dir.as_deref(),
            Some(
                mac_home
                    .join("Library")
                    .join("Application Support")
                    .join("com.bcm.terminal")
                    .as_path()
            )
        );

        let unix_res = super::resolve_persistent_base_data_dir_with(
            Err("no app data".to_string()),
            None,
            super::TargetOsKind::Unix,
            |k| unix_env.get(k).cloned(),
            super::ensure_persistent_dir_writable,
        );
        assert_eq!(
            unix_res.kind,
            super::DataDirResolutionKind::PersistentFallback
        );
        assert_eq!(
            unix_res.base_dir.as_deref(),
            Some(unix_xdg.join("com.bcm.terminal").as_path())
        );
    }

    #[test]
    fn test_no_production_rust_calls_std_env_temp_dir() {
        let crates_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("crates dir");
        let mut stack = vec![crates_dir.to_path_buf()];
        let mut rs_files = Vec::new();
        while let Some(dir) = stack.pop() {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                        rs_files.push(path);
                    }
                }
            }
        }
        let forbidden = concat!("std::env::", "temp_dir(");
        let mut offenders = Vec::new();
        for file in rs_files {
            let content = std::fs::read_to_string(&file).expect("read rs");
            let mut pending_cfg_test = false;
            let mut in_cfg_test = false;
            let mut brace_depth: i32 = 0;
            for (idx, line) in content.lines().enumerate() {
                let trimmed = line.trim();
                if trimmed.contains("#[cfg(test)]") {
                    pending_cfg_test = true;
                } else if pending_cfg_test {
                    let opens = trimmed.matches('{').count() as i32;
                    let closes = trimmed.matches('}').count() as i32;
                    if opens > 0 {
                        in_cfg_test = true;
                        brace_depth = opens - closes;
                        if brace_depth <= 0 {
                            in_cfg_test = false;
                            brace_depth = 0;
                        }
                        pending_cfg_test = false;
                    } else if trimmed.ends_with(';') {
                        // External test module declaration like `#[cfg(test)] mod tests;`
                        pending_cfg_test = false;
                    }
                } else if in_cfg_test {
                    brace_depth += trimmed.matches('{').count() as i32;
                    brace_depth -= trimmed.matches('}').count() as i32;
                    if brace_depth <= 0 {
                        in_cfg_test = false;
                        brace_depth = 0;
                    }
                }
                if !in_cfg_test && !trimmed.starts_with("//") && line.contains(forbidden) {
                    offenders.push(format!("{}:{}", file.display(), idx + 1));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "Production Rust code must never call {forbidden}: {offenders:?}"
        );
    }

    #[test]
    fn test_window_command_isolation_restricts_alert_overlay_to_readonly_theme_and_dismiss() {
        assert!(super::is_command_allowed_for_window(
            "alert-overlay",
            "get_overlay_theme"
        ));
        assert!(super::is_command_allowed_for_window(
            "alert-overlay",
            "get_overlay_pending_alerts"
        ));
        assert!(super::is_command_allowed_for_window(
            "alert-overlay",
            "dismiss_alert_overlay"
        ));
        assert!(super::is_command_allowed_for_window(
            "alert-overlay",
            "get_feishu_alarm_status"
        ));
        assert!(super::is_command_allowed_for_window(
            "alert-overlay",
            "stop_feishu_alarm"
        ));

        for forbidden_cmd in [
            "get_settings",
            "save_settings",
            "save_secret",
            "save_secrets_batch",
            "get_secret_status",
            "save_strategy_config",
            "open_external_url",
            "test_testnet_connection",
            "fetch_trusted_media_image",
        ] {
            assert!(
                !super::is_command_allowed_for_window("alert-overlay", forbidden_cmd),
                "alert-overlay must be denied {forbidden_cmd}"
            );
            assert!(
                super::is_command_allowed_for_window("main", forbidden_cmd),
                "main window must remain allowed for {forbidden_cmd}"
            );
        }

        assert!(!super::is_command_allowed_for_window("unknown", "get_overlay_theme"));
    }

    #[test]
    fn test_shutdown_and_checkpoint_storage_drains_reader_before_truncate() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("exit_drain.sqlite3");
        let wal_path = dir.path().join("exit_drain.sqlite3-wal");
        let cipher = bcm_storage::platform_cipher_for_db(&db_path).expect("cipher");
        let storage = bcm_storage::Storage::open(&db_path, cipher).expect("open storage");

        storage
            .save_trader_snapshot_json("init", r#"{"portfolio_id":"init"}"#)
            .expect("seed snapshot");

        let shutdown = tokio_util::sync::CancellationToken::new();
        let reader_shutdown = shutdown.clone();
        let db_path_reader = db_path.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let reader_handle = std::thread::spawn(move || {
            let conn = rusqlite::Connection::open(&db_path_reader).expect("open reader");
            conn.execute_batch("BEGIN; SELECT COUNT(*) FROM trader_snapshots;")
                .expect("start read snapshot");
            ready_tx.send(()).expect("signal reader ready");
            while !reader_shutdown.is_cancelled() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            // Simulate a brief in-flight teardown before dropping the read snapshot.
            std::thread::sleep(std::time::Duration::from_millis(20));
            let _ = conn.execute_batch("COMMIT;");
        });

        ready_rx.recv().expect("wait for reader snapshot");
        let pad = "z".repeat(4096);
        for i in 0..4 {
            storage
                .save_trader_snapshot_json(
                    &format!("post-{i}"),
                    &format!(r#"{{"portfolio_id":"post-{i}","pad":"{pad}"}}"#),
                )
                .expect("write WAL rows");
        }
        assert!(
            std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0) > 0,
            "WAL must be non-empty before shutdown checkpoint"
        );

        super::shutdown_and_checkpoint_storage(
            &shutdown,
            &storage,
            std::time::Duration::from_millis(60),
        )
            .expect("shutdown_and_checkpoint_storage must drain reader and truncate WAL");
        reader_handle.join().expect("reader thread joined");

        assert!(shutdown.is_cancelled(), "shutdown token must be cancelled");
        assert_eq!(
            std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0),
            0,
            "WAL file must be truncated to 0 bytes after exit drain"
        );
    }

    #[test]
    fn test_sandbox_preflight_acquires_lock_before_window_and_isolates_webview_dir() {
        let dir = tempfile::tempdir().expect("tempdir");
        let appdata = dir.path().join("roaming");
        let env_map = std::collections::HashMap::from([(
            "APPDATA",
            appdata.to_string_lossy().to_string(),
        )]);

        let preflight = super::prepare_sandbox_preflight_with(
            Some("dogfood"),
            super::TargetOsKind::Windows,
            |k| env_map.get(k).cloned(),
            super::ensure_persistent_dir_writable,
        )
        .expect("preflight ok")
        .expect("sandbox preflight some");

        let expected_data_dir = appdata
            .join("com.bcm.terminal")
            .join("profiles")
            .join("dogfood");
        assert_eq!(preflight.data_dir, expected_data_dir);
        assert_eq!(
            preflight.webview_data_dir.as_deref(),
            Some(expected_data_dir.join("ebwebview").as_path())
        );
        assert!(
            expected_data_dir.join("ebwebview").is_dir(),
            "sandbox ebwebview directory must be created before window build"
        );

        // Concurrent launch with the same BCM_PROFILE must fail immediately at preflight
        let dup_err = super::prepare_sandbox_preflight_with(
            Some("dogfood"),
            super::TargetOsKind::Windows,
            |k| env_map.get(k).cloned(),
            super::ensure_persistent_dir_writable,
        )
        .expect_err("second sandbox instance must fail preflight lock");
        assert!(dup_err.contains("已在运行中"), "unexpected err: {dup_err}");

        // Setup hook must reuse pre-acquired lock even if path casing/symlink differs
        let alt_case_base = appdata.join("COM.BCM.TERMINAL");
        let (state, _res) = super::initialize_app_core_state_for_startup_with_lock(
            Ok(alt_case_base),
            Some("dogfood".to_string()),
            super::TargetOsKind::Windows,
            |k| env_map.get(k).cloned(),
            super::ensure_persistent_dir_writable,
            Some((preflight.data_dir.clone(), preflight.lock_file)),
        )
        .expect("setup must reuse preacquired sandbox lock even when path case differs");
        assert!(state.is_sandbox());

        // Different directory handoff must drop the old lock before re-acquiring
        let other_dir = dir.path().join("other_dir");
        let other_lock = super::try_acquire_profile_lock(&expected_data_dir);
        assert!(other_lock.is_err(), "preacquired lock must still be held by AppCoreState");
        drop(state);
        let handoff_lock = super::try_acquire_profile_lock(&expected_data_dir).expect("lock released");
        let (state2, _res2) = super::initialize_app_core_state_for_startup_with_lock(
            Ok(other_dir),
            Some("dogfood".to_string()),
            super::TargetOsKind::Windows,
            |k| env_map.get(k).cloned(),
            super::ensure_persistent_dir_writable,
            Some((expected_data_dir.clone(), handoff_lock)),
        )
        .expect("mismatch dir handoff must drop old lock cleanly");
        assert!(state2.is_sandbox());

        // Explicit WEBVIEW2_USER_DATA_FOLDER override (e.g. launch-smoke.ps1) must be preserved on Windows
        assert_eq!(
            super::resolve_sandbox_webview_data_dir(
                &expected_data_dir,
                super::TargetOsKind::Windows,
                Some("C:\\custom\\webview2"),
            ),
            None
        );
    }

    #[test]
    fn test_startup_error_formatting_separates_sandbox_lock_and_db_errors_from_webview2() {
        let sandbox_msg = super::format_webview_startup_error_zh(
            "同配置沙盒实例已在运行中，为防止多开踩踏同一个本地数据库，已阻止本次启动",
        );
        assert!(sandbox_msg.contains("沙盒实例启动失败"));
        assert!(!sandbox_msg.contains("显卡驱动"));

        let setup_db_msg = super::format_webview_startup_error_zh(
            "error encountered during setup hook: 初始化内存兜底状态失败: sqlite busy",
        );
        assert!(setup_db_msg.contains("本地数据或运行状态准备异常"));
        assert!(!setup_db_msg.contains("显卡驱动"));

        let setup_runtime_msg = super::format_webview_startup_error_zh(
            "error encountered during setup hook: async runtime not ready in use",
        );
        assert!(setup_runtime_msg.contains("本地数据或运行状态准备异常"));
        assert!(!setup_runtime_msg.contains("WebView2"));

        let gpu_msg = super::format_webview_startup_error_zh("DirectComposition create failed");
        assert!(gpu_msg.contains("显卡驱动"));
    }

    #[test]
    fn test_macos_reopen_restores_hidden_or_minimized_main_window() {
        assert!(super::should_restore_on_macos_reopen(false, false, false));
        assert!(
            super::should_restore_on_macos_reopen(true, false, false),
            "when alert-overlay is visible while main is hidden, Dock click must still restore main"
        );
        assert!(super::should_restore_on_macos_reopen(true, true, true));
        assert!(!super::should_restore_on_macos_reopen(true, true, false));
    }

    #[test]
    fn test_shutdown_and_checkpoint_storage_bounded_does_not_block_on_stuck_reader() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("exit_bounded.sqlite3");
        let cipher = bcm_storage::platform_cipher_for_db(&db_path).expect("cipher");
        let storage = std::sync::Arc::new(
            bcm_storage::Storage::open(&db_path, cipher).expect("open storage"),
        );
        let pad = "x".repeat(4096);
        for i in 0..4 {
            storage
                .save_trader_snapshot_json(
                    &format!("b-{i}"),
                    &format!(r#"{{"portfolio_id":"b-{i}","pad":"{pad}"}}"#),
                )
                .expect("seed WAL");
        }

        // Hold an active WAL read snapshot that ignores shutdown so checkpoint hits busy contention
        let reader_conn = rusqlite::Connection::open(&db_path).expect("reader conn");
        reader_conn
            .execute_batch("BEGIN; SELECT COUNT(*) FROM trader_snapshots;")
            .expect("hold read snapshot");

        let shutdown = tokio_util::sync::CancellationToken::new();
        let started = std::time::Instant::now();
        let res = super::shutdown_and_checkpoint_storage_bounded(
            &shutdown,
            storage.clone(),
            std::time::Duration::from_millis(10),
            std::time::Duration::from_millis(120),
        );
        let elapsed = started.elapsed();

        assert!(shutdown.is_cancelled(), "shutdown token must be cancelled");
        assert!(res.is_err(), "stuck WAL reader should hit bounded timeout");
        assert!(
            elapsed < std::time::Duration::from_millis(700),
            "bounded shutdown checkpoint must return promptly without blocking main thread: {elapsed:?}"
        );

        let _ = reader_conn.execute_batch("COMMIT;");
    }

    #[tokio::test]
    async fn test_spawn_supervised_worker_restarts_after_panic_and_records_warning() {
        let state = std::sync::Arc::new(
            super::AppCoreState::new_in_memory().expect("in-memory state"),
        );
        let attempts = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let done_tx_slot = std::sync::Arc::new(std::sync::Mutex::new(Some(done_tx)));

        let attempts_worker = attempts.clone();
        let state_worker = state.clone();
        let handle = super::spawn_supervised_worker(
            "test-worker",
            None,
            state.clone(),
            move || {
                let attempts_inner = attempts_worker.clone();
                let st = state_worker.clone();
                let tx_slot = done_tx_slot.clone();
                async move {
                    let n = attempts_inner.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                    if n == 1 {
                        panic!("simulated worker crash");
                    }
                    if let Some(tx) = tx_slot.lock().expect("lock").take() {
                        let _ = tx.send(());
                    }
                    st.shutdown.cancelled().await;
                }
            },
        );

        tokio::time::timeout(std::time::Duration::from_secs(5), done_rx)
            .await
            .expect("worker must restart within 5s after panic")
            .expect("oneshot ok");

        assert_eq!(
            attempts.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "worker must run again after panic"
        );
        assert_eq!(state.worker_panic_count(), 1);
        let warnings = state
            .get_runtime_profile_info()
            .startup_warnings
            .expect("panic recovery must record startup warning");
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("test-worker") && w.contains("已自动重启")),
            "unexpected warnings: {warnings:?}"
        );

        state.shutdown.cancel();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), handle)
            .await
            .expect("supervised worker must stop cleanly on shutdown");
    }

    #[test]
    fn test_issue_541_webview_startup_error_sanitizes_paths_and_credentials() {
        let win_dir = "Users";
        let unix_dir = "home";
        let eb_raw = format!(
            r#"HRESULT(0x800700AA) EBWebView in use at C:\{win_dir}\alice\AppData\Local\com.bcm.terminal\EBWebView via http://bob:pw123@127.0.0.1:7890"#
        );
        let eb_msg = super::format_webview_startup_error_zh(&eb_raw);
        assert!(eb_msg.contains("WebView2 数据目录"));
        assert!(
            !eb_msg.contains("alice") && !eb_msg.contains("bob") && !eb_msg.contains("pw123") && !eb_msg.contains(win_dir),
            "webview startup error must sanitize local paths and credentials: {eb_msg}"
        );
        assert!(eb_msg.contains("http://***@127.0.0.1:7890"), "got: {eb_msg}");

        let sqlite_raw = format!("setup hook sqlite error at /{unix_dir}/alice/.local/share/bcm/data.sqlite3");
        let sqlite_msg = super::format_webview_startup_error_zh(&sqlite_raw);
        assert!(sqlite_msg.contains("本地数据或运行状态准备异常"));
        assert!(
            !sqlite_msg.contains("alice") && !sqlite_msg.contains(unix_dir),
            "sqlite startup error must sanitize unix home path: {sqlite_msg}"
        );

        let sandbox_raw = format!("沙盒互斥锁打开失败 /{unix_dir}/alice/bcm-profile.lock");
        let sandbox_msg = super::format_webview_startup_error_zh(&sandbox_raw);
        assert!(sandbox_msg.contains("沙盒实例启动失败"));
        assert!(
            !sandbox_msg.contains("alice") && !sandbox_msg.contains(unix_dir),
            "sandbox startup error must sanitize unix home path: {sandbox_msg}"
        );
    }

    #[test]
    fn test_issue_579_no_tray_exit_policy_invalid_profile_reject_and_instance_lock() {
        // 1. When tray fails, closing main must exit instead of leaving a hidden alert-overlay zombie
        assert!(super::should_exit_app_on_window_close("main", false, false));
        assert!(super::should_exit_app_on_window_close("main", true, true));
        assert!(!super::should_exit_app_on_window_close("main", false, true));
        assert!(!super::should_exit_app_on_window_close(
            "alert-overlay",
            false,
            false
        ));

        // 2. Non-empty invalid BCM_PROFILE must fail closed (never silently fall back to production)
        assert_eq!(super::parse_runtime_profile_env(None), Ok(None));
        assert_eq!(super::parse_runtime_profile_env(Some("   ")), Ok(None));
        assert_eq!(
            super::parse_runtime_profile_env(Some("dogfood")),
            Ok(Some("dogfood".to_string()))
        );
        for bad in ["DogFood", "../escape", "bad_name", &"a".repeat(33)] {
            let err = super::parse_runtime_profile_env(Some(bad))
                .expect_err("invalid non-empty BCM_PROFILE must be rejected");
            assert!(err.contains("BCM_PROFILE"));
        }

        // 3. Sandbox preflight must fail closed when no writable persistent dir is available
        let dir = tempfile::tempdir().expect("tempdir");
        let temp_trap = dir.path().join("sys_temp");
        std::fs::create_dir_all(&temp_trap).expect("temp trap");
        let env_map = std::collections::HashMap::from([(
            "TEMP",
            temp_trap.to_string_lossy().to_string(),
        )]);
        let preflight_err = super::prepare_sandbox_preflight_with(
            Some("dogfood"),
            super::TargetOsKind::Windows,
            |k| env_map.get(k).cloned(),
            super::ensure_persistent_dir_writable,
        )
        .expect_err("sandbox preflight must fail instead of falling back to production EBWebView");
        assert!(preflight_err.contains("WebView"));

        // 4. Default (non-sandbox) startup must acquire bcm-instance.lock to block concurrent DB access
        let prod_dir = dir.path().join("prod_data");
        let (state1, _) = super::initialize_app_core_state_for_startup(
            Ok(prod_dir.clone()),
            None,
            super::TargetOsKind::Unix,
            |_| None,
            super::ensure_persistent_dir_writable,
        )
        .expect("primary production instance acquires bcm-instance.lock");
        assert!(prod_dir.join("bcm-instance.lock").exists());
        assert_eq!(
            state1.instance_lock_path().as_deref(),
            Some(prod_dir.join("bcm-instance.lock").as_path())
        );

        let err2 = super::try_acquire_instance_lock(&prod_dir, std::time::Duration::ZERO)
            .expect_err("concurrent production instance must be blocked by bcm-instance.lock");
        assert!(err2.contains("已在运行中"));
        let err_fmt = super::format_webview_startup_error_zh(&err2);
        assert!(err_fmt.starts_with("实例启动失败："));

        // 5. Relaunch claim during shutdown triggers at most once and stays false while active
        assert!(!state1.try_claim_relaunch_on_shutdown());
        state1.shutdown.cancel();
        assert!(state1.try_claim_relaunch_on_shutdown());
        assert!(!state1.try_claim_relaunch_on_shutdown());

        drop(state1);
        let (_lock_path, _lock2) =
            super::try_acquire_instance_lock(&prod_dir, std::time::Duration::ZERO)
                .expect("instance lock must be released once state drops");
    }

    #[test]
    fn test_ensure_persistent_dir_writable_cleans_stale_dir_probes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let stale_probe = dir.path().join(".bcm-dir-probe-99999-0");
        let fresh_probe = dir.path().join(".bcm-dir-probe-88888-0");
        std::fs::write(&stale_probe, b"ok").expect("write stale probe");
        let f = std::fs::OpenOptions::new()
            .write(true)
            .open(&stale_probe)
            .expect("open stale probe");
        f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(120))
            .expect("backdate stale probe");
        drop(f);
        std::fs::write(&fresh_probe, b"ok").expect("write fresh probe");

        super::ensure_persistent_dir_writable(dir.path()).expect("writable");
        assert!(
            !stale_probe.exists(),
            "stale .bcm-dir-probe-* left by killed process must be swept on startup"
        );
        assert!(
            fresh_probe.exists(),
            "fresh .bcm-dir-probe-* (<60s) must be preserved"
        );
    }

    #[test]
    fn test_non_windows_sandbox_isolates_webview_without_ebwebview() {
        // 1. Linux (Unix) creates `webview/` without `ebwebview/`
        {
            let dir = tempfile::tempdir().expect("tempdir");
            let home = dir.path().join("home");
            let env_map = std::collections::HashMap::from([(
                "HOME",
                home.to_string_lossy().to_string(),
            )]);
            let preflight = super::prepare_sandbox_preflight_with(
                Some("dogfood"),
                super::TargetOsKind::Unix,
                |k| env_map.get(k).cloned(),
                super::ensure_persistent_dir_writable,
            )
            .expect("preflight ok")
            .expect("sandbox preflight");
            assert!(
                !preflight.data_dir.join("ebwebview").exists(),
                "Linux sandbox must NOT create empty ebwebview/ directory"
            );
            assert_eq!(
                preflight.webview_data_dir.as_deref(),
                Some(preflight.data_dir.join("webview").as_path())
            );
            assert!(preflight.data_dir.join("webview").is_dir());
        }

        // 2. macOS avoids creating unused ebwebview/ or webview/ dirs and isolates WKWebView via deterministic UUID
        {
            let dir = tempfile::tempdir().expect("tempdir");
            let home = dir.path().join("home");
            let env_map = std::collections::HashMap::from([(
                "HOME",
                home.to_string_lossy().to_string(),
            )]);
            let preflight = super::prepare_sandbox_preflight_with(
                Some("dogfood"),
                super::TargetOsKind::MacOs,
                |k| env_map.get(k).cloned(),
                super::ensure_persistent_dir_writable,
            )
            .expect("preflight ok")
            .expect("sandbox preflight");
            assert!(!preflight.data_dir.join("ebwebview").exists());
            assert!(!preflight.data_dir.join("webview").exists());
            assert_eq!(preflight.webview_data_dir, None);

            let id_a = super::sandbox_webview_profile_identifier("dogfood");
            let id_a_again = super::sandbox_webview_profile_identifier("dogfood");
            let id_b = super::sandbox_webview_profile_identifier("dogfood-smoke-9334");
            assert_eq!(id_a, id_a_again);
            assert_ne!(id_a, id_b);
            assert_eq!(id_a[6] >> 4, 4, "RFC 4122 version nibble must be 4");
            assert_eq!(id_a[8] >> 6, 2, "RFC 4122 variant bits must be 10");
        }

        // 3. Deferred window setup hook errors wrapping WebView2 faults must preserve WebView2 error classification
        let wrapped_lock = super::format_webview_startup_error_zh(
            "error encountered during setup hook: HRESULT(0x800700AA) EBWebView in use",
        );
        assert!(wrapped_lock.contains("0x800700AA") || wrapped_lock.contains("占用"));
        let wrapped_missing = super::format_webview_startup_error_zh(
            "error encountered during setup hook: WebView2 runtime not found (0x80070002)",
        );
        assert!(wrapped_missing.contains("WebView2"));

        // 4. Smoke exit-on-close override allows graceful Exit WAL checkpoint even with tray active
        assert!(super::should_hide_window_on_close_with_exit_env("main", false, true, false));
        assert!(!super::should_hide_window_on_close_with_exit_env("main", false, true, true));
        assert!(super::should_exit_app_on_window_close_with_exit_env("main", false, true, true));
    }

    #[tokio::test]
    async fn test_wal_maintenance_loop_checkpoints_short_session_and_smoke_data_dir_isolates() {
        let dir = tempfile::tempdir().expect("tempdir");
        let smoke_root = dir.path().join("sys_temp").join("smoke_isolated");
        let temp_env = dir.path().join("sys_temp").to_string_lossy().to_string();
        let prod_dir = dir.path().join("prod_untouched");
        let env_map = std::collections::HashMap::from([
            ("TEMP", temp_env),
            ("BCM_SMOKE_DATA_DIR", smoke_root.to_string_lossy().to_string()),
        ]);

        let (state, resolution) = super::initialize_app_core_state_for_startup(
            Ok(prod_dir.clone()),
            None,
            super::TargetOsKind::Unix,
            |k| env_map.get(k).cloned(),
            super::ensure_persistent_dir_writable,
        )
        .expect("smoke isolated startup must succeed even inside TEMP");
        assert_eq!(resolution.base_dir.as_deref(), Some(smoke_root.as_path()));
        assert!(!prod_dir.exists(), "prod_dir must remain untouched during smoke");

        let state = std::sync::Arc::new(state);
        state
            .save_settings_sync(Default::default())
            .expect("write WAL row");
        let wal_path = smoke_root.join("bcm_v2.sqlite3-wal");
        assert!(
            wal_path.exists() && std::fs::metadata(&wal_path).expect("wal meta").len() > 0,
            "expected non-empty WAL before maintenance checkpoint"
        );

        let st_bg = state.clone();
        let task = tokio::spawn(async move {
            super::run_wal_maintenance_loop(
                st_bg,
                std::time::Duration::from_millis(20),
                std::time::Duration::from_secs(600),
            )
            .await;
        });
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        state.shutdown.cancel();
        task.await.expect("maintenance task");

        let wal_len_after = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
        assert_eq!(
            wal_len_after, 0,
            "short-session WAL maintenance must truncate WAL after initial delay"
        );
    }
}
