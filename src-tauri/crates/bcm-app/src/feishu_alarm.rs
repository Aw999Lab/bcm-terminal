use crate::commands::AppCoreState;
use bcm_core::AlertEvent;
use bcm_notify::channels::build_feishu_continuous_alarm_card;
use serde::{Deserialize, Serialize};
use std::collections::hash_map::RandomState;
use std::collections::VecDeque;
use std::hash::{BuildHasher, Hasher};
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};
#[cfg(desktop)]
use tauri::Manager;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Notify;
#[cfg(feature = "ts-export")]
use ts_rs::TS;

const MAX_UNACKED_ALARM_EVENTS: usize = 8;
const MAX_ALARM_DURATION_SECS: i64 = 6 * 3600;
const ERROR_RETRY_BACKOFF_SECS: u64 = 45;
const PREFERRED_ACK_PORT: u16 = 18799;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FeishuAlarmStateSnapshot {
    pub active: bool,
    pub ring_count: u32,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub interval_secs: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub started_at_ms: i64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub event_count: usize,
    pub latest_title: String,
    pub latest_summary: String,
    #[cfg_attr(feature = "ts-export", ts(type = "string | null"))]
    pub latest_symbol: Option<String>,
}

struct NextAlarmRing {
    session_id: u64,
    ring_count: u32,
    interval_secs: u64,
    events: Vec<AlertEvent>,
    pc_url: Option<String>,
    lan_url: Option<String>,
}

struct FeishuAlarmInner {
    active: bool,
    session_id: u64,
    ring_count: u32,
    interval_secs: u64,
    started_at_ms: i64,
    events: VecDeque<AlertEvent>,
    ack_port: Option<u16>,
    lan_ip: Option<String>,
    ack_token: String,
}

pub struct FeishuAlarmController {
    inner: StdMutex<FeishuAlarmInner>,
    wakeup: Notify,
    config_wakeup: Notify,
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn generate_ack_token() -> String {
    let mut parts = [0u64; 2];
    let now_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id() as u64;
    for (idx, slot) in parts.iter_mut().enumerate() {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(now_ns);
        h.write_u64(pid);
        h.write_usize(idx);
        *slot = h.finish();
    }
    format!("{:016x}{:016x}", parts[0], parts[1])
}

fn detect_lan_ipv4() -> Option<String> {
    let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // Non-routed UDP connect only asks OS routing table for preferred outbound interface; sends 0 bytes.
    if sock.connect((Ipv4Addr::new(192, 168, 1, 1), 80)).is_err()
        && sock.connect((Ipv4Addr::new(10, 0, 0, 1), 80)).is_err()
        && sock.connect((Ipv4Addr::new(172, 16, 0, 1), 80)).is_err()
    {
        return None;
    }
    let IpAddr::V4(v4) = sock.local_addr().ok()?.ip() else {
        return None;
    };
    if v4.is_loopback() || v4.is_unspecified() || v4.is_link_local() {
        return None;
    }
    Some(v4.to_string())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn snapshot_from_inner(inner: &FeishuAlarmInner) -> FeishuAlarmStateSnapshot {
    let latest = inner.events.back();
    FeishuAlarmStateSnapshot {
        active: inner.active,
        ring_count: inner.ring_count,
        interval_secs: inner.interval_secs,
        started_at_ms: inner.started_at_ms,
        event_count: inner.events.len(),
        latest_title: latest.map(|e| e.title.clone()).unwrap_or_default(),
        latest_summary: latest.map(|e| e.summary.clone()).unwrap_or_default(),
        latest_symbol: latest.and_then(|e| e.symbol.clone()),
    }
}

fn emit_alarm_state(app: Option<&AppHandle>, snap: &FeishuAlarmStateSnapshot) {
    if let Some(app_handle) = app {
        let _ = app_handle.emit("feishu-alarm-state", snap);
    }
}

impl Default for FeishuAlarmController {
    fn default() -> Self {
        Self::new()
    }
}

impl FeishuAlarmController {
    pub fn new() -> Self {
        Self {
            inner: StdMutex::new(FeishuAlarmInner {
                active: false,
                session_id: 0,
                ring_count: 0,
                interval_secs: 15,
                started_at_ms: 0,
                events: VecDeque::with_capacity(MAX_UNACKED_ALARM_EVENTS),
                ack_port: None,
                lan_ip: None,
                ack_token: generate_ack_token(),
            }),
            wakeup: Notify::new(),
            config_wakeup: Notify::new(),
        }
    }

    pub fn notify_config_changed(&self) {
        self.config_wakeup.notify_waiters();
    }

    pub fn is_active(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .active
    }

    pub fn snapshot(&self) -> FeishuAlarmStateSnapshot {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        snapshot_from_inner(&guard)
    }

    pub fn set_ack_endpoint(&self, port: u16, lan_ip: Option<String>) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.ack_port = Some(port);
        guard.lan_ip = lan_ip;
    }

    pub fn ack_urls(&self) -> (Option<String>, Option<String>) {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let Some(port) = guard.ack_port else {
            return (None, None);
        };
        let pc = format!("http://127.0.0.1:{port}/ack-alarm?token={}", guard.ack_token);
        let lan = guard
            .lan_ip
            .as_deref()
            .map(|ip| format!("http://{ip}:{port}/ack-alarm?token={}", guard.ack_token));
        (Some(pc), lan)
    }

    pub fn verify_ack_token(&self, candidate: &str) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        constant_time_eq(guard.ack_token.as_bytes(), candidate.trim().as_bytes())
    }

    pub fn trigger_or_append(
        &self,
        app: Option<&AppHandle>,
        event: AlertEvent,
        interval_secs: u64,
    ) -> FeishuAlarmStateSnapshot {
        let snap = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let clamped = interval_secs.clamp(10, 120);
            guard.interval_secs = clamped;
            let was_active = guard.active;
            if !was_active {
                guard.active = true;
                guard.session_id = guard.session_id.wrapping_add(1);
                guard.ring_count = 0;
                guard.started_at_ms = now_epoch_ms();
                guard.events.clear();
                guard.ack_token = generate_ack_token();
                if guard.ack_port.is_some() {
                    guard.lan_ip = detect_lan_ipv4();
                }
            }
            if !guard.events.iter().any(|e| e.id == event.id) {
                if guard.events.len() >= MAX_UNACKED_ALARM_EVENTS {
                    guard.events.pop_front();
                }
                guard.events.push_back(event);
            }
            snapshot_from_inner(&guard)
        };
        emit_alarm_state(app, &snap);
        self.wakeup.notify_one();
        snap
    }

    pub fn stop_alarm(&self, app: Option<&AppHandle>) -> FeishuAlarmStateSnapshot {
        let snap = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.active = false;
            guard.session_id = guard.session_id.wrapping_add(1);
            guard.ring_count = 0;
            guard.started_at_ms = 0;
            guard.events.clear();
            snapshot_from_inner(&guard)
        };
        emit_alarm_state(app, &snap);
        self.wakeup.notify_one();
        snap
    }

    fn prepare_next_ring(&self) -> (Option<NextAlarmRing>, bool) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if !guard.active || guard.events.is_empty() {
            return (None, false);
        }
        let elapsed_secs = now_epoch_ms()
            .saturating_sub(guard.started_at_ms)
            .max(0)
            / 1_000;
        if elapsed_secs >= MAX_ALARM_DURATION_SECS {
            guard.active = false;
            guard.session_id = guard.session_id.wrapping_add(1);
            guard.ring_count = 0;
            guard.events.clear();
            return (None, true);
        }
        let display_ring_count = guard.ring_count.saturating_add(1);
        let pc_url = guard
            .ack_port
            .map(|p| format!("http://127.0.0.1:{p}/ack-alarm?token={}", guard.ack_token));
        let lan_url = match (guard.ack_port, guard.lan_ip.as_deref()) {
            (Some(p), Some(ip)) => {
                Some(format!("http://{ip}:{p}/ack-alarm?token={}", guard.ack_token))
            }
            _ => None,
        };
        (
            Some(NextAlarmRing {
                session_id: guard.session_id,
                ring_count: display_ring_count,
                interval_secs: guard.interval_secs.clamp(10, 120),
                events: guard.events.iter().cloned().collect(),
                pc_url,
                lan_url,
            }),
            false,
        )
    }

    fn confirm_ring_sent(&self, expected_session_id: u64) -> Option<FeishuAlarmStateSnapshot> {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if !guard.active || guard.session_id != expected_session_id {
            return None;
        }
        guard.ring_count = guard.ring_count.saturating_add(1);
        Some(snapshot_from_inner(&guard))
    }

    fn current_session_and_interval(&self) -> Option<(u64, u64)> {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.active {
            Some((guard.session_id, guard.interval_secs.clamp(10, 120)))
        } else {
            None
        }
    }
}

pub fn spawn_feishu_alarm_worker(app: AppHandle, state: Arc<AppCoreState>) {
    if state.is_sandbox() {
        return;
    }
    let app_w = app.clone();
    let state_w = state.clone();
    crate::spawn_supervised_worker(
        "feishu-continuous-alarm",
        Some(app),
        state,
        move || {
            let app = app_w.clone();
            let state = state_w.clone();
            async move {
                run_feishu_alarm_loop(Some(app), state, None).await;
            }
        },
    );
}

pub(crate) async fn run_feishu_alarm_loop(
    app: Option<AppHandle>,
    state: Arc<AppCoreState>,
    interval_override: Option<Duration>,
) {
    loop {
        if state.shutdown.is_cancelled() {
            break;
        }
        let (next_ring, timed_out) = state.feishu_alarm.prepare_next_ring();
        if timed_out {
            emit_alarm_state(app.as_ref(), &state.feishu_alarm.snapshot());
        }
        let Some(NextAlarmRing {
            session_id,
            ring_count,
            interval_secs,
            events,
            pc_url,
            lan_url,
        }) = next_ring
        else {
            tokio::select! {
                _ = state.shutdown.cancelled() => break,
                _ = state.feishu_alarm.wakeup.notified() => continue,
            }
        };

        let settings = match state.get_settings_sync() {
            Ok(s) => s,
            Err(_) => {
                state.feishu_alarm.stop_alarm(app.as_ref());
                continue;
            }
        };
        if !settings.feishu_enabled || !settings.is_feishu_continuous_alarm_enabled() {
            state.feishu_alarm.stop_alarm(app.as_ref());
            continue;
        }

        let storage = state.active_storage();
        let notify_bus = state.notify_bus.clone();
        let proxy_mode = settings.proxy_mode.clone();
        let secrets = match tokio::task::spawn_blocking(move || {
            let sig = if matches!(proxy_mode, bcm_core::ProxyMode::CustomProxy { .. }) {
                None
            } else {
                bcm_binance::current_system_proxy_signature()
            };
            notify_bus.sync_proxy(&proxy_mode, sig);
            crate::commands::load_channel_secrets_with_errors_from_storage(&storage)
        })
        .await
        {
            Ok(Ok((s, _))) => s,
            _ => {
                state.feishu_alarm.stop_alarm(app.as_ref());
                continue;
            }
        };
        if secrets
            .feishu_webhook_url
            .as_deref()
            .map(|s| s.trim().is_empty())
            .unwrap_or(true)
        {
            state.feishu_alarm.stop_alarm(app.as_ref());
            continue;
        }

        let card = build_feishu_continuous_alarm_card(
            ring_count,
            interval_secs,
            &events,
            pc_url.as_deref(),
            lan_url.as_deref(),
        );
        let send_res = state.notify_bus.send_feishu_alarm_card(&secrets, &card).await;
        match &send_res {
            Ok(()) => {
                if let Some(snap) = state.feishu_alarm.confirm_ring_sent(session_id) {
                    emit_alarm_state(app.as_ref(), &snap);
                }
            }
            Err(err) => {
                eprintln!("[bcm-app] feishu continuous alarm send failed: {err}");
            }
        }

        let sleep_dur = if let Some(ov) = interval_override {
            ov
        } else if send_res.is_err() {
            Duration::from_secs(ERROR_RETRY_BACKOFF_SECS)
        } else {
            Duration::from_secs(settings.effective_feishu_alarm_interval_secs())
        };

        // Wait for next ring, or wake early if user stopped the alarm or app is shutting down.
        let deadline = tokio::time::Instant::now() + sleep_dur;
        loop {
            let still_same_session = state
                .feishu_alarm
                .current_session_and_interval()
                .is_some_and(|(sid, _)| sid == session_id);
            if !still_same_session {
                break;
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            tokio::select! {
                _ = state.shutdown.cancelled() => return,
                _ = tokio::time::sleep(remaining) => break,
                _ = state.feishu_alarm.wakeup.notified() => {
                    // If stopped, loop breaks immediately; if new event appended in same session, keep remaining timer
                    // so burst triggers don't flood Feishu faster than interval_secs.
                }
            }
        }
    }
}

fn parse_ack_token_from_http_request(req_text: &str) -> Option<String> {
    let first_line = req_text.lines().next()?;
    let mut parts = first_line.split_whitespace();
    let method = parts.next()?;
    let target = parts.next()?;
    if !method.eq_ignore_ascii_case("GET") && !method.eq_ignore_ascii_case("POST") {
        return None;
    }
    let (path, query) = target.split_once('?')?;
    if path != "/ack-alarm" {
        return None;
    }
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "token" && !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

async fn read_ack_http_request(stream: &mut tokio::net::TcpStream) -> Option<String> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let res = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                break;
            }
            let take = n.min(4096usize.saturating_sub(buf.len()));
            buf.extend_from_slice(&chunk[..take]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n")
                || buf.windows(2).any(|w| w == b"\n\n")
                || buf.len() >= 4096
            {
                break;
            }
        }
        if buf.is_empty() {
            None
        } else {
            Some(String::from_utf8_lossy(&buf).into_owned())
        }
    })
    .await;
    res.ok().flatten()
}

async fn handle_ack_connection(
    mut stream: tokio::net::TcpStream,
    app: Option<AppHandle>,
    state: Arc<AppCoreState>,
) {
    let Some(req_text) = read_ack_http_request(&mut stream).await else {
        return;
    };
    let ok = parse_ack_token_from_http_request(&req_text)
        .is_some_and(|tok| state.feishu_alarm.verify_ack_token(&tok));

    let (status_line, body) = if ok {
        state.feishu_alarm.stop_alarm(app.as_ref());
        let _ = state.clear_overlay_alerts_and_bump();
        if let Some(ref app_handle) = app {
            let _ = app_handle.emit_to("alert-overlay", "alert-overlay-sync", Vec::<AlertEvent>::new());
            #[cfg(desktop)]
            if let Some(overlay) = app_handle.get_webview_window("alert-overlay") {
                let _ = overlay.hide();
            }
        }
        (
            "HTTP/1.1 200 OK",
            "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>飞书闹钟已停止</title><style>body{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#181A20;color:#EAECEF;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif}.card{background:#1E2329;border:1px solid #2B3139;border-radius:12px;padding:28px 32px;text-align:center;max-width:360px}h2{margin:0 0 10px;color:#2EBD85;font-size:20px}p{margin:0;color:#B7BDC6;font-size:14px;line-height:1.6}</style></head><body><div class=\"card\"><h2>飞书强提醒闹钟已停止</h2><p>已确认收到告警，系统不会再继续响铃。<br>现在可以关闭此页面。</p></div></body></html>",
        )
    } else {
        (
            "HTTP/1.1 403 Forbidden",
            "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><title>无效请求</title></head><body>无效或已过期的停止凭证。</body></html>",
        )
    };

    let resp = format!(
        "{status_line}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}",
        body.len()
    );
    let _ = tokio::time::timeout(Duration::from_secs(3), stream.write_all(resp.as_bytes())).await;
    let _ = stream.shutdown().await;
}

fn should_bind_ack_server(state: &AppCoreState) -> bool {
    if state.is_sandbox() {
        return false;
    }
    if state.feishu_alarm.is_active() {
        return true;
    }
    let Ok(settings) = state.get_settings_sync() else {
        return false;
    };
    settings.feishu_enabled
        && settings.is_feishu_continuous_alarm_enabled()
        && state
            .feishu_webhook_configured
            .load(std::sync::atomic::Ordering::Relaxed)
}

pub fn spawn_feishu_alarm_ack_server(app: AppHandle, state: Arc<AppCoreState>) {
    if state.is_sandbox() {
        return;
    }
    let app_s = app.clone();
    let state_s = state.clone();
    crate::spawn_supervised_worker(
        "feishu-alarm-ack-server",
        Some(app),
        state,
        move || {
            let app = app_s.clone();
            let state = state_s.clone();
            async move {
                while !should_bind_ack_server(&state) {
                    tokio::select! {
                        _ = state.shutdown.cancelled() => return,
                        _ = state.feishu_alarm.config_wakeup.notified() => {}
                        _ = state.feishu_alarm.wakeup.notified() => {}
                    }
                }
                let listener = match TcpListener::bind((Ipv4Addr::UNSPECIFIED, PREFERRED_ACK_PORT)).await {
                    Ok(l) => l,
                    Err(_) => match TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await {
                        Ok(l) => l,
                        Err(err) => {
                            eprintln!("[bcm-app] feishu alarm ack server bind failed: {err}");
                            return;
                        }
                    },
                };
                if let Ok(addr) = listener.local_addr() {
                    let lan_ip = detect_lan_ipv4();
                    state.feishu_alarm.set_ack_endpoint(addr.port(), lan_ip);
                }
                let conn_sem = Arc::new(tokio::sync::Semaphore::new(16));
                loop {
                    tokio::select! {
                        _ = state.shutdown.cancelled() => break,
                        res = listener.accept() => {
                            if let Ok((stream, _peer)) = res {
                                let Ok(permit) = conn_sem.clone().try_acquire_owned() else {
                                    drop(stream);
                                    continue;
                                };
                                let app_c = app.clone();
                                let st_c = state.clone();
                                tokio::spawn(async move {
                                    let _permit = permit;
                                    handle_ack_connection(stream, Some(app_c), st_c).await;
                                });
                            }
                        }
                    }
                }
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use bcm_core::{AlertCategory, AlertSeverity};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn test_feishu_continuous_alarm_rings_until_manual_stop_and_http_ack_stops_it() {
        // 1. Mock Feishu webhook server counting incoming alarm cards
        let webhook_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind webhook");
        let webhook_port = webhook_listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let last_body = Arc::new(StdMutex::new(String::new()));
        let hits_bg = hits.clone();
        let body_bg = last_body.clone();
        let webhook_srv = tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = webhook_listener.accept().await else {
                    break;
                };
                let hits_c = hits_bg.clone();
                let body_c = body_bg.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 8192];
                    if let Ok(n) = s.read(&mut buf).await {
                        let req = String::from_utf8_lossy(&buf[..n]).to_string();
                        *body_c.lock().unwrap() = req;
                        hits_c.fetch_add(1, Ordering::SeqCst);
                        let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 10\r\nConnection: close\r\n\r\n{\"code\":0}";
                        let _ = s.write_all(resp.as_bytes()).await;
                    }
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory state"));
        let mut settings = state.get_settings_sync().expect("settings");
        settings.feishu_enabled = true;
        settings.feishu_continuous_alarm_enabled = Some(true);
        settings.feishu_alarm_interval_secs = Some(10);
        state.save_settings_sync(settings).expect("save settings");
        state
            .save_secret_sync(
                "feishu_webhook",
                &format!("http://127.0.0.1:{webhook_port}/open-apis/bot/v2/hook/test"),
            )
            .expect("save webhook");

        // 2. Start ack HTTP listener on loopback
        let ack_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ack");
        let ack_port = ack_listener.local_addr().unwrap().port();
        state.feishu_alarm.set_ack_endpoint(ack_port, None);
        let st_ack = state.clone();
        let ack_srv = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = ack_listener.accept().await else {
                    break;
                };
                let st_c = st_ack.clone();
                tokio::spawn(async move {
                    handle_ack_connection(stream, None, st_c).await;
                });
            }
        });

        // 3. Start alarm loop with fast 40ms test interval
        let st_loop = state.clone();
        let loop_task = tokio::spawn(async move {
            run_feishu_alarm_loop(None, st_loop, Some(Duration::from_millis(40))).await;
        });

        let ev = AlertEvent {
            id: "test-alarm-1".into(),
            category: AlertCategory::TraderAction,
            severity: AlertSeverity::CriticalPhone,
            cooldown_key: "trader:p1:BTCUSDT:Short:entry".into(),
            title: "[鎏渊] BTCUSDT 新开空 5.0000".into(),
            summary: "开仓均价 50000 · 标记价 49900".into(),
            symbol: Some("BTCUSDT".into()),
            timestamp_ms: 1_700_000_000_000,
        };
        state.feishu_alarm.trigger_or_append(None, ev, 10);

        tokio::time::sleep(Duration::from_millis(160)).await;
        let count_before_ack = hits.load(Ordering::SeqCst);
        assert!(
            count_before_ack >= 2,
            "alarm must ring repeatedly before manual stop, got {count_before_ack}"
        );
        let body_txt = last_body.lock().unwrap().clone();
        assert!(body_txt.contains("闹钟连响"), "body={body_txt}");
        assert!(body_txt.contains("/ack-alarm?token="), "body={body_txt}");

        // 4. Wrong token must return 403 and NOT stop the alarm
        let mut bad_conn = tokio::net::TcpStream::connect(("127.0.0.1", ack_port))
            .await
            .expect("connect bad");
        bad_conn
            .write_all(b"GET /ack-alarm?token=wrongtoken HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .unwrap();
        let mut bad_resp = String::new();
        bad_conn.read_to_string(&mut bad_resp).await.unwrap();
        assert!(bad_resp.contains("403 Forbidden"), "bad_resp={bad_resp}");
        assert!(state.feishu_alarm.is_active(), "wrong token must not stop alarm");

        // 5. Valid token stops alarm immediately
        let (pc_url, _) = state.feishu_alarm.ack_urls();
        let pc_url = pc_url.expect("pc url");
        let path_q = pc_url.split("127.0.0.1:").nth(1).unwrap().split_once('/').unwrap().1;
        let mut ok_conn = tokio::net::TcpStream::connect(("127.0.0.1", ack_port))
            .await
            .expect("connect ok");
        ok_conn
            .write_all(format!("GET /{path_q} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut ok_resp = String::new();
        ok_conn.read_to_string(&mut ok_resp).await.unwrap();
        assert!(ok_resp.contains("200 OK"), "ok_resp={ok_resp}");
        assert!(!state.feishu_alarm.is_active(), "valid token must stop alarm");

        let count_after_ack = hits.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(
            hits.load(Ordering::SeqCst),
            count_after_ack,
            "no further alarm rings may fire after manual stop"
        );

        state.shutdown.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), loop_task).await;
        ack_srv.abort();
        webhook_srv.abort();
    }

    #[tokio::test]
    async fn test_feishu_alarm_rotates_token_between_sessions_and_handles_fragmented_http_ack() {
        let controller = FeishuAlarmController::new();
        controller.set_ack_endpoint(18799, None);
        let ev1 = AlertEvent {
            id: "ev-1".into(),
            category: AlertCategory::TraderAction,
            severity: AlertSeverity::CriticalPhone,
            cooldown_key: "k1".into(),
            title: "t1".into(),
            summary: "s1".into(),
            symbol: Some("BTCUSDT".into()),
            timestamp_ms: 1_000,
        };
        controller.trigger_or_append(None, ev1, 15);
        let (first_pc_url, _) = controller.ack_urls();
        let first_token = first_pc_url
            .unwrap()
            .split("token=")
            .nth(1)
            .unwrap()
            .to_string();
        assert!(controller.verify_ack_token(&first_token));

        controller.stop_alarm(None);
        let mut ev2 = AlertEvent {
            id: "ev-2".into(),
            category: AlertCategory::TraderAction,
            severity: AlertSeverity::CriticalPhone,
            cooldown_key: "k2".into(),
            title: "t2".into(),
            summary: "s2".into(),
            symbol: Some("ETHUSDT".into()),
            timestamp_ms: 2_000,
        };
        controller.trigger_or_append(None, ev2.clone(), 15);
        let (second_pc_url, _) = controller.ack_urls();
        let second_token = second_pc_url
            .unwrap()
            .split("token=")
            .nth(1)
            .unwrap()
            .to_string();
        assert_ne!(
            first_token, second_token,
            "new alarm session must rotate ack token"
        );
        assert!(
            !controller.verify_ack_token(&first_token),
            "prior session ack token must be rejected"
        );

        // Fragmented TCP HTTP request across two writes must still stop alarm cleanly
        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory state"));
        ev2.id = "ev-frag".into();
        state.feishu_alarm.trigger_or_append(None, ev2, 15);
        let ack_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ack");
        let ack_port = ack_listener.local_addr().unwrap().port();
        state.feishu_alarm.set_ack_endpoint(ack_port, None);
        let st_c = state.clone();
        let srv = tokio::spawn(async move {
            if let Ok((stream, _)) = ack_listener.accept().await {
                handle_ack_connection(stream, None, st_c).await;
            }
        });
        let (pc_url, _) = state.feishu_alarm.ack_urls();
        let path_q = pc_url
            .unwrap()
            .split("127.0.0.1:")
            .nth(1)
            .unwrap()
            .split_once('/')
            .unwrap()
            .1
            .to_string();
        let req = format!("GET /{path_q} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        let mid = req.len() / 2;
        let mut conn = tokio::net::TcpStream::connect(("127.0.0.1", ack_port))
            .await
            .expect("connect");
        conn.write_all(&req.as_bytes()[..mid]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        conn.write_all(&req.as_bytes()[mid..]).await.unwrap();
        let mut resp = String::new();
        conn.read_to_string(&mut resp).await.unwrap();
        assert!(resp.contains("200 OK"), "resp={resp}");
        assert!(!state.feishu_alarm.is_active());
        let _ = srv.await;
    }
}
