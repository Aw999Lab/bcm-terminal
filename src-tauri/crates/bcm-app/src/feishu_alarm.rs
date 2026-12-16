use crate::commands::{load_channel_secrets_with_errors_from_storage, AppCoreState};
use bcm_core::{sanitize_error_for_ui, AlertCategory, AlertEvent, ProxyMode};
use bcm_notify::{
    channels::validate_channel_credentials, ChannelKind, FeishuAlarmCardContext, NotifyError,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

#[cfg(feature = "ts-export")]
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FeishuAlarmStatus {
    pub active: bool,
    pub alarm_id: String,
    pub title: String,
    pub summary: String,
    pub symbol: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub ring_count: u32,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub interval_secs: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub merged_count: u32,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub started_at_ms: i64,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub last_sent_at_ms: Option<i64>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone)]
struct StopServerInfo {
    port: u16,
    lan_ip: Option<String>,
    token: String,
}

struct FeishuAlarmInternal {
    status: FeishuAlarmStatus,
    alarm_gen: u64,
    allow_when_toggle_off: bool,
    latest_event: Option<AlertEvent>,
    stop_notify: Arc<Notify>,
    wake_notify: Arc<Notify>,
    server: Option<StopServerInfo>,
}

impl Default for FeishuAlarmInternal {
    fn default() -> Self {
        Self {
            status: FeishuAlarmStatus::default(),
            alarm_gen: 0,
            allow_when_toggle_off: false,
            latest_event: None,
            stop_notify: Arc::new(Notify::new()),
            wake_notify: Arc::new(Notify::new()),
            server: None,
        }
    }
}

pub struct FeishuAlarmController {
    inner: Mutex<FeishuAlarmInternal>,
    server_start_lock: tokio::sync::Mutex<()>,
}

impl Default for FeishuAlarmController {
    fn default() -> Self {
        Self::new()
    }
}

fn current_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn generate_random_hex_token() -> String {
    use ring::rand::{SecureRandom, SystemRandom};
    let rng = SystemRandom::new();
    let mut bytes = [0u8; 16];
    if rng.fill(&mut bytes).is_ok() {
        return bytes.iter().map(|b| format!("{b:02x}")).collect();
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:016x}{:016x}", std::process::id() as u64, nanos as u64)
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let max_len = ab.len().max(bb.len());
    let mut diff = ab.len() ^ bb.len();
    for i in 0..max_len {
        let x = *ab.get(i).unwrap_or(&0);
        let y = *bb.get(i).unwrap_or(&0);
        diff |= usize::from(x ^ y);
    }
    diff == 0 && !ab.is_empty()
}

pub fn detect_local_lan_ipv4() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    // UDP connect only queries OS routing table; zero network packets are sent.
    sock.connect("192.0.2.1:80").ok()?;
    let addr = sock.local_addr().ok()?;
    match addr.ip() {
        IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_unspecified() && !v4.is_link_local() => {
            Some(v4.to_string())
        }
        _ => None,
    }
}

pub fn build_feishu_stop_urls(
    port: u16,
    lan_ip: Option<&str>,
    token: &str,
    alarm_id: &str,
) -> (String, Option<String>) {
    let desktop_url = format!("http://127.0.0.1:{port}/stop?token={token}&alarm_id={alarm_id}");
    let lan_url = lan_ip
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|ip| format!("http://{ip}:{port}/stop?token={token}&alarm_id={alarm_id}"));
    (desktop_url, lan_url)
}

pub fn emit_feishu_alarm_state(app: Option<&AppHandle>, status: &FeishuAlarmStatus) {
    if let Some(handle) = app {
        let _ = handle.emit("feishu-alarm-state", status);
    }
}

impl FeishuAlarmController {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(FeishuAlarmInternal::default()),
            server_start_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub fn is_qualifying_event(ev: &AlertEvent) -> bool {
        ev.category == AlertCategory::TraderAction
            || (ev.category == AlertCategory::MarketAnomaly
                && ev.cooldown_key.starts_with("trader-pos:"))
    }

    pub fn status(&self) -> FeishuAlarmStatus {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .status
            .clone()
    }

    pub fn is_active(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .status
            .active
    }

    pub fn is_manual_test(&self) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.status.active && guard.allow_when_toggle_off
    }

    pub fn stop(&self, app_opt: Option<&AppHandle>) -> FeishuAlarmStatus {
        let status = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.alarm_gen = guard.alarm_gen.wrapping_add(1);
            guard.allow_when_toggle_off = false;
            guard.status.active = false;
            guard.latest_event = None;
            guard.stop_notify.notify_waiters();
            guard.status.clone()
        };
        emit_feishu_alarm_state(app_opt, &status);
        status
    }

    pub fn stop_with_error(&self, app_opt: Option<&AppHandle>, err: String) -> FeishuAlarmStatus {
        let status = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.alarm_gen = guard.alarm_gen.wrapping_add(1);
            guard.allow_when_toggle_off = false;
            guard.status.active = false;
            guard.status.last_error = Some(err);
            guard.latest_event = None;
            guard.stop_notify.notify_waiters();
            guard.status.clone()
        };
        emit_feishu_alarm_state(app_opt, &status);
        status
    }

    async fn ensure_stop_server(
        &self,
        state: &Arc<AppCoreState>,
        bind_loopback_only: bool,
    ) -> Result<StopServerInfo, String> {
        {
            let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(ref info) = guard.server {
                return Ok(info.clone());
            }
        }
        let _start_guard = self.server_start_lock.lock().await;
        {
            let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(ref info) = guard.server {
                return Ok(info.clone());
            }
        }

        let (listener, bound_lan) = if bind_loopback_only {
            let l = TcpListener::bind("127.0.0.1:0")
                .await
                .map_err(|e| format!("启动本地停止服务失败: {e}"))?;
            (l, None)
        } else {
            match TcpListener::bind("0.0.0.0:0").await {
                Ok(l) => (l, detect_local_lan_ipv4()),
                Err(_) => {
                    let l = TcpListener::bind("127.0.0.1:0")
                        .await
                        .map_err(|e| format!("启动本地停止服务失败: {e}"))?;
                    (l, None)
                }
            }
        };
        let port = listener
            .local_addr()
            .map_err(|e| format!("读取本地停止服务端口失败: {e}"))?
            .port();
        let token = generate_random_hex_token();
        let info = StopServerInfo {
            port,
            lan_ip: bound_lan,
            token: token.clone(),
        };

        {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.server = Some(info.clone());
        }

        let state_srv = Arc::clone(state);
        let shutdown = state.shutdown.clone();
        tauri::async_runtime::spawn(async move {
            run_stop_http_server(listener, state_srv, token, shutdown).await;
        });

        Ok(info)
    }

    pub async fn start_or_update(
        &self,
        state: &Arc<AppCoreState>,
        event: AlertEvent,
        interval_secs: u64,
        sandbox_mock_delivery: bool,
    ) -> Result<FeishuAlarmStatus, String> {
        self.start_or_update_with_mode(state, event, interval_secs, sandbox_mock_delivery, false)
            .await
    }

    pub async fn start_or_update_with_mode(
        &self,
        state: &Arc<AppCoreState>,
        event: AlertEvent,
        interval_secs: u64,
        sandbox_mock_delivery: bool,
        allow_when_toggle_off: bool,
    ) -> Result<FeishuAlarmStatus, String> {
        if !sandbox_mock_delivery {
            let storage = state.active_storage();
            let validation_res = tokio::task::spawn_blocking(move || -> Result<(), String> {
                let (secrets, decrypt_errors) =
                    load_channel_secrets_with_errors_from_storage(&storage)?;
                if decrypt_errors.iter().any(|(k, _)| k == "feishu_webhook") {
                    return Err("已保存的飞书 Webhook 无法解密，请重新保存".into());
                }
                validate_channel_credentials(ChannelKind::FeishuWebhook, &secrets)
                    .map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| format!("校验飞书配置任务异常: {e}"))?;
            validation_res?;
        }

        let clamped_interval = interval_secs.clamp(5, 300);
        let server_info = self
            .ensure_stop_server(state, sandbox_mock_delivery)
            .await?;

        let now_ms = current_epoch_ms();
        let (should_spawn, alarm_gen, status_snapshot, stop_notify, wake_notify) = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if guard.status.active {
                guard.latest_event = Some(event.clone());
                guard.allow_when_toggle_off |= allow_when_toggle_off;
                guard.status.title = event.title.clone();
                guard.status.summary = event.summary.clone();
                guard.status.symbol = event.symbol.clone();
                guard.status.interval_secs = clamped_interval;
                guard.status.merged_count = guard.status.merged_count.saturating_add(1);
                guard.wake_notify.notify_waiters();
                (
                    false,
                    guard.alarm_gen,
                    guard.status.clone(),
                    Arc::clone(&guard.stop_notify),
                    Arc::clone(&guard.wake_notify),
                )
            } else {
                guard.alarm_gen = guard.alarm_gen.wrapping_add(1);
                let next_gen = guard.alarm_gen;
                let stop_n = Arc::new(Notify::new());
                let wake_n = Arc::new(Notify::new());
                guard.stop_notify = Arc::clone(&stop_n);
                guard.wake_notify = Arc::clone(&wake_n);
                guard.allow_when_toggle_off = allow_when_toggle_off;
                guard.latest_event = Some(event.clone());
                guard.status = FeishuAlarmStatus {
                    active: true,
                    alarm_id: format!("alarm-{now_ms}-{next_gen}"),
                    title: event.title.clone(),
                    summary: event.summary.clone(),
                    symbol: event.symbol.clone(),
                    ring_count: 0,
                    interval_secs: clamped_interval,
                    merged_count: 1,
                    started_at_ms: now_ms,
                    last_sent_at_ms: None,
                    last_error: None,
                };
                (true, next_gen, guard.status.clone(), stop_n, wake_n)
            }
        };

        let app_handle = state.main_app_handle_clone();
        emit_feishu_alarm_state(app_handle.as_ref(), &status_snapshot);

        if should_spawn {
            let state_loop = Arc::clone(state);
            tauri::async_runtime::spawn(async move {
                run_feishu_alarm_loop(
                    state_loop,
                    alarm_gen,
                    server_info,
                    stop_notify,
                    wake_notify,
                    sandbox_mock_delivery,
                    allow_when_toggle_off,
                )
                .await;
            });
        }

        Ok(status_snapshot)
    }
}

async fn run_feishu_alarm_loop(
    state: Arc<AppCoreState>,
    expected_gen: u64,
    server_info: StopServerInfo,
    stop_notify: Arc<Notify>,
    wake_notify: Arc<Notify>,
    sandbox_mock_delivery: bool,
    allow_when_toggle_off: bool,
) {
    loop {
        if state.shutdown.is_cancelled() {
            break;
        }
        let settings = match state.get_settings_sync() {
            Ok(s) => s,
            Err(_) => break,
        };
        if !sandbox_mock_delivery
            && !allow_when_toggle_off
            && (!settings.feishu_enabled || !settings.is_feishu_continuous_alarm_enabled())
        {
            state.stop_feishu_alarm_inner(state.main_app_handle_clone().as_ref());
            break;
        }
        let interval_secs = settings.effective_feishu_alarm_interval_secs();

        let (ring_count, merged_count, alarm_id, event_opt) = {
            let mut guard = state
                .feishu_alarm
                .inner
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !guard.status.active || guard.alarm_gen != expected_gen {
                break;
            }
            guard.status.ring_count = guard.status.ring_count.saturating_add(1);
            guard.status.interval_secs = interval_secs;
            guard.status.last_sent_at_ms = Some(current_epoch_ms());
            (
                guard.status.ring_count,
                guard.status.merged_count,
                guard.status.alarm_id.clone(),
                guard.latest_event.clone(),
            )
        };
        let Some(event) = event_opt else {
            break;
        };

        let app_handle = state.main_app_handle_clone();
        emit_feishu_alarm_state(app_handle.as_ref(), &state.feishu_alarm.status());

        if !sandbox_mock_delivery {
            let notify_bus = state.notify_bus.clone();
            let storage = state.active_storage();
            let proxy_for_sync = settings.proxy_mode.clone();
            let secrets_res = tokio::task::spawn_blocking(move || {
                let sig = if matches!(proxy_for_sync, ProxyMode::CustomProxy { .. }) {
                    None
                } else {
                    bcm_binance::current_system_proxy_signature()
                };
                notify_bus.sync_proxy(&proxy_for_sync, sig);
                load_channel_secrets_with_errors_from_storage(&storage)
            })
            .await;

            let send_outcome = match secrets_res {
                Ok(Ok((secrets, decrypt_errors))) => {
                    if decrypt_errors.iter().any(|(k, _)| k == "feishu_webhook") {
                        Err(NotifyError::InvalidConfig(
                            "已保存的飞书 Webhook 无法解密，请重新保存".into(),
                        ))
                    } else if let Err(err) =
                        validate_channel_credentials(ChannelKind::FeishuWebhook, &secrets)
                    {
                        Err(err)
                    } else {
                        let (desktop_stop_url, lan_stop_url) = build_feishu_stop_urls(
                            server_info.port,
                            server_info.lan_ip.as_deref(),
                            &server_info.token,
                            &alarm_id,
                        );
                        let ctx = FeishuAlarmCardContext {
                            ring_count,
                            interval_secs,
                            desktop_stop_url,
                            lan_stop_url,
                            merged_count,
                        };
                        state
                            .notify_bus
                            .send_feishu_alarm_card(&event, &ctx, &secrets)
                            .await
                    }
                }
                Ok(Err(err)) => Err(NotifyError::InvalidConfig(err)),
                Err(err) => Err(NotifyError::HttpFailed(format!(
                    "读取飞书密钥任务异常: {err}"
                ))),
            };

            let should_abort = match send_outcome {
                Ok(()) => {
                    let mut guard = state
                        .feishu_alarm
                        .inner
                        .lock()
                        .unwrap_or_else(|p| p.into_inner());
                    if guard.alarm_gen == expected_gen {
                        guard.status.last_error = None;
                    }
                    false
                }
                Err(NotifyError::InvalidConfig(msg)) => {
                    let safe = sanitize_error_for_ui(&msg);
                    state.stop_feishu_alarm_with_error(
                        state.main_app_handle_clone().as_ref(),
                        safe,
                    );
                    true
                }
                Err(err) => {
                    let safe = sanitize_error_for_ui(&err.to_string());
                    let mut guard = state
                        .feishu_alarm
                        .inner
                        .lock()
                        .unwrap_or_else(|p| p.into_inner());
                    if guard.alarm_gen == expected_gen {
                        guard.status.last_error = Some(safe);
                    }
                    false
                }
            };
            if !should_abort {
                emit_feishu_alarm_state(
                    state.main_app_handle_clone().as_ref(),
                    &state.feishu_alarm.status(),
                );
            } else {
                break;
            }
        }

        tokio::select! {
            _ = state.shutdown.cancelled() => break,
            _ = stop_notify.notified() => break,
            _ = wake_notify.notified() => continue,
            _ = tokio::time::sleep(Duration::from_secs(interval_secs)) => continue,
        }
    }
}

async fn run_stop_http_server(
    listener: TcpListener,
    state: Arc<AppCoreState>,
    expected_token: String,
    shutdown: CancellationToken,
) {
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => break,
            accept_res = listener.accept() => {
                let (socket, _) = match accept_res {
                    Ok(pair) => pair,
                    Err(err) => {
                        eprintln!("[bcm-app] feishu stop server accept error: {err}");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                };
                let st = Arc::clone(&state);
                let tok = expected_token.clone();
                tokio::spawn(async move {
                    let _ = handle_stop_http_connection(socket, &st, &tok).await;
                });
            }
        }
    }
}

fn parse_query_params(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        let key = k.trim().to_string();
        let val = v.trim().to_string();
        if !key.is_empty() {
            map.insert(key, val);
        }
    }
    map
}

fn html_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub async fn handle_stop_http_connection(
    mut socket: TcpStream,
    state: &AppCoreState,
    expected_token: &str,
) -> Result<(), std::io::Error> {
    let mut buf = [0u8; 4096];
    let read_res = tokio::time::timeout(Duration::from_secs(5), socket.read(&mut buf)).await;
    let n = match read_res {
        Ok(Ok(n)) if n > 0 => n,
        _ => return Ok(()),
    };
    let req_str = String::from_utf8_lossy(&buf[..n]);
    let mut lines = req_str.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");

    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let (status_line, content_type, body) = if !matches!(method, "GET" | "POST") {
        (
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            "不支持的请求方法".to_string(),
        )
    } else if path != "/stop" {
        (
            "404 Not Found",
            "text/plain; charset=utf-8",
            "未找到对应操作路径".to_string(),
        )
    } else {
        let params = parse_query_params(query);
        let supplied = params.get("token").map(String::as_str).unwrap_or("");
        if !constant_time_eq(supplied, expected_token) {
            (
                "403 Forbidden",
                "text/plain; charset=utf-8",
                "停止凭证无效或已过期".to_string(),
            )
        } else {
            let prev = state.feishu_alarm.status();
            let req_alarm_id = params
                .get("alarm_id")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty());
            let is_stale_alarm_link = prev.active
                && req_alarm_id.is_some_and(|id| !prev.alarm_id.is_empty() && prev.alarm_id != id);
            if is_stale_alarm_link {
                let html = "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"/><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"/><title>BCM Terminal · 历史闹钟链接</title></head><body style=\"margin:0;background:#181a20;color:#eaecef;font-family:-apple-system,BlinkMacSystemFont,'PingFang SC',sans-serif;display:flex;align-items:center;justify-content:center;min-height:100vh;padding:20px;\"><div style=\"max-width:420px;width:100%;background:#202630;border:1px solid #333b47;border-left:4px solid #f0b90b;border-radius:10px;padding:20px;\"><h2 style=\"margin:0 0 8px;font-size:18px;color:#f0b90b;\">该历史闹钟已结束</h2><p style=\"color:#b7bdc6;font-size:13px;margin:0;\">当前有新的强提醒闹钟正在响铃，如需停止请点击最新飞书卡片内的停止按钮或在客户端手动停止。</p></div></body></html>".to_string();
                ("200 OK", "text/html; charset=utf-8", html)
            } else {
                let was_active = prev.active;
                state.stop_feishu_alarm_from_external();
                let title_line = if was_active {
                    format!(
                        "已手动停止飞书持续闹钟（共响铃 {} 次）",
                        prev.ring_count
                    )
                } else {
                    "当前飞书闹钟已处于停止状态".to_string()
                };
                let detail_line = if was_active && !prev.title.is_empty() {
                    format!("<p style=\"color:#b7bdc6;margin:8px 0 0;\">{}</p>", html_escape(&prev.title))
                } else {
                    String::new()
                };
                let html = format!(
                    "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"/><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"/><title>BCM Terminal · 闹钟已停止</title></head><body style=\"margin:0;background:#181a20;color:#eaecef;font-family:-apple-system,BlinkMacSystemFont,'PingFang SC',sans-serif;display:flex;align-items:center;justify-content:center;min-height:100vh;padding:20px;\"><div style=\"max-width:420px;width:100%;background:#202630;border:1px solid #333b47;border-left:4px solid #0ecb81;border-radius:10px;padding:20px;\"><h2 style=\"margin:0 0 8px;font-size:18px;color:#0ecb81;\">{}</h2>{detail_line}<p style=\"color:#96a0ad;font-size:13px;margin:14px 0 0;\">桌面端悬浮窗与主界面横幅已同步熄灭，可关闭此页面。</p></div></body></html>",
                    html_escape(&title_line)
                );
                ("200 OK", "text/html; charset=utf-8", html)
            }
        }
    };

    let resp = format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = socket.write_all(resp.as_bytes()).await;
    let _ = socket.shutdown().await;
    Ok(())
}

/// Helper used by tests to verify secret loading path without duplicating storage reads.
pub fn feishu_webhook_configured(storage: &bcm_storage::Storage) -> bool {
    storage
        .get_secret("feishu_webhook")
        .ok()
        .flatten()
        .map(|s: Zeroizing<String>| !s.trim().is_empty())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bcm_core::AlertSeverity;

    #[tokio::test]
    async fn test_issue_660_alarm_rejects_missing_webhook_and_ignores_stale_alarm_id_stop() {
        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));
        let mut settings = state.get_settings_sync().expect("settings");
        settings.feishu_enabled = true;
        settings.feishu_continuous_alarm_enabled = Some(true);
        state.save_settings_sync(settings).expect("save settings");

        let ev = AlertEvent {
            id: "ev-no-hook".into(),
            category: AlertCategory::TraderAction,
            severity: AlertSeverity::Important,
            cooldown_key: "trader:p1:BTCUSDT:Long:entry".into(),
            title: "[鎏渊] BTCUSDT 新开多 1.0000".into(),
            summary: "开仓均价 95,000.00".into(),
            symbol: Some("BTCUSDT".into()),
            timestamp_ms: 1_000,
        };

        // Without configured feishu_webhook, will_trigger_feishu_alarm is false and start_or_update fails cleanly
        assert!(!state.will_trigger_feishu_alarm(&ev));
        assert!(state
            .feishu_alarm
            .start_or_update(&state, ev.clone(), 15, false)
            .await
            .is_err());
        assert!(!state.feishu_alarm.is_active());

        // With sandbox_mock_delivery=true, verify stale alarm_id in /stop does NOT cancel newer alarm
        let st1 = state
            .feishu_alarm
            .start_or_update(&state, ev.clone(), 15, true)
            .await
            .expect("start alarm 1");
        let server_info = state
            .feishu_alarm
            .inner
            .lock()
            .unwrap()
            .server
            .clone()
            .expect("server info");
        state.stop_feishu_alarm_inner(None);
        let st2 = state
            .feishu_alarm
            .start_or_update(&state, ev, 15, true)
            .await
            .expect("start alarm 2");
        assert_ne!(st1.alarm_id, st2.alarm_id);

        let mut sock = TcpStream::connect(("127.0.0.1", server_info.port))
            .await
            .expect("connect");
        let stale_req = format!(
            "GET /stop?token={}&alarm_id={} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            server_info.token, st1.alarm_id
        );
        sock.write_all(stale_req.as_bytes()).await.unwrap();
        let mut resp = String::new();
        sock.read_to_string(&mut resp).await.unwrap();
        assert!(resp.contains("该历史闹钟已结束"));
        assert!(
            state.feishu_alarm.is_active(),
            "stale alarm_id link must NOT stop newer active alarm"
        );

        let mut sock2 = TcpStream::connect(("127.0.0.1", server_info.port))
            .await
            .expect("connect 2");
        let curr_req = format!(
            "GET /stop?token={}&alarm_id={} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            server_info.token, st2.alarm_id
        );
        sock2.write_all(curr_req.as_bytes()).await.unwrap();
        let mut resp2 = String::new();
        sock2.read_to_string(&mut resp2).await.unwrap();
        assert!(resp2.contains("已手动停止飞书持续闹钟"));
        assert!(!state.feishu_alarm.is_active());

        state.shutdown.cancel();
    }
}
