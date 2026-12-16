pub mod channels;
pub mod cooldown;

use bcm_binance::ProxyHttpClients;
use bcm_core::{AlertCategory, AlertEvent, AlertSeverity, AppSettings, ProxyMode, VoicePhoneProvider};
use channels::{send_channel_payload, send_feishu_alarm_payload, validate_channel_credentials};
pub use channels::{build_feishu_alarm_card_payload, FeishuAlarmCardContext};
use chrono::Timelike;
use cooldown::CooldownGuard;
use futures_util::future::{join, join_all};
use serde::{Deserialize, Serialize};
use std::sync::{Mutex as StdMutex, Once, RwLock as StdRwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use thiserror::Error;
#[cfg(feature = "ts-export")]
use ts_rs::TS;

static RUSTLS_INIT: Once = Once::new();

fn ensure_rustls_provider() {
    RUSTLS_INIT.call_once(|| {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NotifyError {
    #[error("通知配置无效：{0}")]
    InvalidConfig(String),
    #[error("语音电话防轰炸冷却中（剩余 {remaining_secs} 秒）")]
    CooldownActive { remaining_secs: u64 },
    #[error("通知通道投递失败：{0}")]
    HttpFailed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum ChannelKind {
    FeishuWebhook,
    WechatPushPlus,
    WechatWxPusher,
    VoicePhonePushPlus,
    VoicePhoneMiaotixing,
    NtfyPush,
}

impl ChannelKind {
    /// Returns the human-readable Simplified Chinese display name for this channel.
    pub fn label_zh(&self) -> &'static str {
        match self {
            Self::FeishuWebhook => "飞书卡片",
            Self::WechatPushPlus => "PushPlus 微信",
            Self::WechatWxPusher => "WxPusher 微信",
            Self::VoicePhonePushPlus => "PushPlus 语音电话",
            Self::VoicePhoneMiaotixing => "喵提醒语音电话",
            Self::NtfyPush => "ntfy 安卓免费强提醒",
        }
    }
}

use zeroize::Zeroizing;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelSecrets {
    pub feishu_webhook_url: Option<Zeroizing<String>>,
    pub pushplus_token: Option<Zeroizing<String>>,
    pub wxpusher_app_token: Option<Zeroizing<String>>,
    pub wxpusher_uid: Option<Zeroizing<String>>,
    pub miaotixing_id: Option<Zeroizing<String>>,
    pub ntfy_topic_url: Option<Zeroizing<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotifyEndpointOverrides {
    pub pushplus_wechat_url: String,
    pub pushplus_voice_url: String,
    pub wxpusher_url: String,
    pub miaotixing_url: String,
}

impl Default for NotifyEndpointOverrides {
    fn default() -> Self {
        Self {
            pushplus_wechat_url: "https://www.pushplus.plus/send".into(),
            pushplus_voice_url: "https://www.pushplus.plus/send".into(),
            wxpusher_url: "https://wxpusher.zjiecode.com/api/send/message".into(),
            miaotixing_url: "https://miaotixing.com/trigger".into(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct DispatchOutcome {
    pub delivered: Vec<ChannelKind>,
    pub skipped_cooldown: Vec<ChannelKind>,
    pub errors: Vec<(ChannelKind, String)>,
}

#[derive(Default)]
struct TextBurstLimiter {
    window_start: Option<Instant>,
    window_seq: u64,
    sent_in_window: u32,
    suppressed_count: usize,
    suppressed_symbols: Vec<String>,
    last_title: Option<String>,
}

impl TextBurstLimiter {
    fn take_summary_note(&mut self) -> Option<String> {
        if self.suppressed_count == 0 {
            return None;
        }
        let count = self.suppressed_count;
        self.suppressed_count = 0;
        let syms = std::mem::take(&mut self.suppressed_symbols);
        let latest = self.last_title.take();
        let sym_part = if syms.is_empty() {
            String::new()
        } else {
            format!(" · 涉及 {}", syms.join(", "))
        };
        let latest_part = latest
            .map(|t| format!(" · 最新：{t}"))
            .unwrap_or_default();
        Some(format!(
            "（高频聚合：前冷却窗共合并 {count} 条市场异动{sym_part}{latest_part}）"
        ))
    }

    fn check_or_buffer(
        &mut self,
        event: &AlertEvent,
        window_secs: u64,
        now: Instant,
    ) -> Result<Option<String>, ()> {
        if event.category != AlertCategory::MarketAnomaly
            || event.is_high_priority_user_alert()
            || event.cooldown_key.starts_with("agg:")
        {
            return Ok(None);
        }
        if window_secs == 0 {
            return Ok(self.take_summary_note());
        }
        let dur = Duration::from_secs(window_secs);
        let expired = self
            .window_start
            .is_none_or(|start| now.saturating_duration_since(start) >= dur);
        if expired {
            self.window_start = Some(now);
            self.window_seq = self.window_seq.wrapping_add(1);
            self.sent_in_window = 1;
            return Ok(self.take_summary_note());
        }
        if self.sent_in_window < 2 {
            self.sent_in_window += 1;
            return Ok(self.take_summary_note());
        }
        self.suppressed_count += 1;
        if let Some(sym) = event
            .symbol
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if self.suppressed_symbols.len() < 8 && !self.suppressed_symbols.iter().any(|s| s == sym)
            {
                self.suppressed_symbols.push(sym.to_string());
            }
        }
        self.last_title = Some(event.title.clone());
        Err(())
    }

    fn take_pending_summary_event(&mut self, now_ms: i64) -> Option<AlertEvent> {
        if self.suppressed_count == 0 {
            return None;
        }
        let count = self.suppressed_count;
        self.suppressed_count = 0;
        let syms = std::mem::take(&mut self.suppressed_symbols);
        let latest = self.last_title.take();
        let sym_text = if syms.is_empty() {
            "多币种".to_string()
        } else {
            syms.join(", ")
        };
        let latest_part = latest
            .map(|t| format!(" · 最新：{t}"))
            .unwrap_or_default();
        Some(AlertEvent {
            id: format!("agg-text-{now_ms}-{count}"),
            category: AlertCategory::MarketAnomaly,
            severity: AlertSeverity::Important,
            cooldown_key: format!("agg:text:{now_ms}"),
            title: format!("[高频异动聚合] 极端行情已合并 {count} 条通知"),
            summary: format!("涉及标的：{sym_text}{latest_part}"),
            symbol: syms.into_iter().next(),
            timestamp_ms: now_ms,
        })
    }
}

fn current_local_minute_of_day() -> u16 {
    let now = chrono::Local::now();
    u16::try_from(now.hour() * 60 + now.minute()).unwrap_or(0)
}

pub struct NotificationBus {
    http: StdRwLock<Result<ProxyHttpClients, String>>,
    // `None` = fixed client supplied by test constructor; `Some((mode, sig))` = managed dynamically via `sync_proxy`.
    dynamic_proxy_state: StdRwLock<Option<(ProxyMode, Option<String>)>>,
    endpoints: NotifyEndpointOverrides,
    phone_cooldown: CooldownGuard,
    text_burst: StdMutex<TextBurstLimiter>,
}

fn build_notify_http_clients_with_explicit(
    timeout: Duration,
    proxy_mode: &ProxyMode,
    sys_sig: Option<String>,
    explicit_proxy_url: bool,
) -> Result<ProxyHttpClients, String> {
    ensure_rustls_provider();
    ProxyHttpClients::build_with_sys_sig(proxy_mode, sys_sig, timeout, None, explicit_proxy_url)
        .map_err(|err| match proxy_mode {
            ProxyMode::CustomProxy { .. } => {
                format!("自定义代理配置无效，已阻止通知直连外发：{err}")
            }
            ProxyMode::SystemProxy => {
                format!("系统代理配置无效，已阻止通知直连外发：{err}")
            }
            ProxyMode::DirectFirstAuto => {
                format!("初始化通知网络客户端失败：{err}")
            }
        })
}

fn build_notify_http_clients(
    timeout: Duration,
    proxy_mode: &ProxyMode,
    sys_sig: Option<String>,
) -> Result<ProxyHttpClients, String> {
    build_notify_http_clients_with_explicit(timeout, proxy_mode, sys_sig, false)
}

impl NotificationBus {
    pub fn new_with_endpoints(http: reqwest::Client, endpoints: NotifyEndpointOverrides) -> Self {
        ensure_rustls_provider();
        Self {
            http: StdRwLock::new(Ok(ProxyHttpClients::from_fixed_client(http))),
            dynamic_proxy_state: StdRwLock::new(None),
            endpoints,
            phone_cooldown: CooldownGuard::new(),
            text_burst: StdMutex::new(TextBurstLimiter::default()),
        }
    }

    pub fn new_default() -> Self {
        Self::new_default_with_proxy_sig(None)
    }

    pub fn new_default_with_proxy_sig(initial_sig: Option<String>) -> Self {
        Self::new_with_proxy(ProxyMode::DirectFirstAuto, initial_sig)
    }

    pub fn new_with_proxy(proxy_mode: ProxyMode, initial_sig: Option<String>) -> Self {
        let sig = if matches!(proxy_mode, ProxyMode::CustomProxy { .. }) {
            None
        } else {
            initial_sig
        };
        let http = build_notify_http_clients(Duration::from_secs(10), &proxy_mode, sig.clone());
        Self {
            http: StdRwLock::new(http),
            dynamic_proxy_state: StdRwLock::new(Some((proxy_mode, sig))),
            endpoints: NotifyEndpointOverrides::default(),
            phone_cooldown: CooldownGuard::new(),
            text_burst: StdMutex::new(TextBurstLimiter::default()),
        }
    }

    pub fn new_with_endpoints_no_proxy(endpoints: NotifyEndpointOverrides) -> Self {
        ensure_rustls_provider();
        let http = bcm_binance::new_reqwest_client_builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .connect_timeout(Duration::from_secs(3))
            .no_proxy()
            .build()
            .map(ProxyHttpClients::from_fixed_client)
            .map_err(|e| {
                let redacted = bcm_core::redact_url_userinfo(&e.to_string());
                format!("初始化直连通知客户端失败：{redacted}")
            });
        Self {
            http: StdRwLock::new(http),
            dynamic_proxy_state: StdRwLock::new(None),
            endpoints,
            phone_cooldown: CooldownGuard::new(),
            text_burst: StdMutex::new(TextBurstLimiter::default()),
        }
    }

    fn http_clients(&self) -> Result<ProxyHttpClients, NotifyError> {
        self.http
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .map_err(NotifyError::HttpFailed)
    }

    /// Rebuilds the internal `ProxyHttpClients` when `ProxyMode` or OS/env system proxy changes.
    pub fn sync_proxy(&self, proxy_mode: &ProxyMode, latest_sig: Option<String>) -> bool {
        let effective_sig = if matches!(proxy_mode, ProxyMode::CustomProxy { .. }) {
            None
        } else {
            latest_sig
        };
        {
            let guard = self
                .dynamic_proxy_state
                .read()
                .unwrap_or_else(|p| p.into_inner());
            let Some((cur_mode, cur_sig)) = guard.as_ref() else {
                return false;
            };
            if cur_mode == proxy_mode && *cur_sig == effective_sig {
                return false;
            }
        }
        let next_client =
            build_notify_http_clients(Duration::from_secs(10), proxy_mode, effective_sig.clone());
        let mut state_guard = self
            .dynamic_proxy_state
            .write()
            .unwrap_or_else(|p| p.into_inner());
        let Some((cur_mode, cur_sig)) = state_guard.as_mut() else {
            return false;
        };
        if cur_mode == proxy_mode && *cur_sig == effective_sig {
            return false;
        }
        *cur_mode = proxy_mode.clone();
        *cur_sig = effective_sig;
        *self.http.write().unwrap_or_else(|p| p.into_inner()) = next_client;
        true
    }

    /// Rebuilds the internal `ProxyHttpClients` when the OS/env system proxy changes at runtime.
    pub fn sync_system_proxy(&self, latest_sig: Option<String>) -> bool {
        let cur_mode = {
            let guard = self
                .dynamic_proxy_state
                .read()
                .unwrap_or_else(|p| p.into_inner());
            let Some((mode, _)) = guard.as_ref() else {
                return false;
            };
            mode.clone()
        };
        self.sync_proxy(&cur_mode, latest_sig)
    }

    #[cfg(test)]
    pub(crate) fn dynamic_proxy_signature(&self) -> Option<Option<String>> {
        self.dynamic_proxy_state
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|(_, sig)| sig.clone())
    }

    #[cfg(test)]
    pub(crate) fn active_proxy_mode(&self) -> Option<ProxyMode> {
        self.dynamic_proxy_state
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|(mode, _)| mode.clone())
    }

    pub fn has_pending_text_summary(&self) -> bool {
        self.text_burst
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .suppressed_count
            > 0
    }

    pub fn take_pending_text_summary_event(&self, now_ms: i64) -> Option<AlertEvent> {
        self.text_burst
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take_pending_summary_event(now_ms)
    }

    /// Returns `Ok(Some(summary))` once the active burst window's `cooldown_secs` has elapsed,
    /// `Ok(None)` if nothing is buffered, or `Err(remaining)` if the current window is still active.
    pub fn take_pending_text_summary_event_if_due(
        &self,
        now_ms: i64,
        cooldown_secs: u64,
    ) -> Result<Option<AlertEvent>, Duration> {
        let mut guard = self.text_burst.lock().unwrap_or_else(|p| p.into_inner());
        if guard.suppressed_count == 0 {
            return Ok(None);
        }
        if cooldown_secs > 0 {
            if let Some(start) = guard.window_start {
                let dur = Duration::from_secs(cooldown_secs);
                let elapsed = Instant::now().saturating_duration_since(start);
                if elapsed < dur {
                    return Err(dur - elapsed);
                }
            }
        }
        Ok(guard.take_pending_summary_event(now_ms))
    }

    pub fn is_event_muted_by_dnd(&self, event: &AlertEvent, settings: &AppSettings) -> bool {
        settings.is_in_dnd_at(current_local_minute_of_day())
            && event.category != AlertCategory::SystemTest
            && !(settings.is_dnd_allow_priority() && event.is_high_priority_user_alert())
    }

    pub async fn dispatch(
        &self,
        event: &AlertEvent,
        settings: &AppSettings,
        secrets: &ChannelSecrets,
    ) -> DispatchOutcome {
        self.dispatch_at(event, settings, secrets, current_local_minute_of_day())
            .await
    }

    pub async fn dispatch_at(
        &self,
        event: &AlertEvent,
        settings: &AppSettings,
        secrets: &ChannelSecrets,
        local_minute_of_day: u16,
    ) -> DispatchOutcome {
        let mut outcome = DispatchOutcome::default();

        let mut msg_channels = Vec::new();
        if settings.feishu_enabled {
            msg_channels.push(ChannelKind::FeishuWebhook);
        }
        if settings.wechat_pushplus_enabled {
            msg_channels.push(ChannelKind::WechatPushPlus);
        }
        if settings.wxpusher_enabled {
            msg_channels.push(ChannelKind::WechatWxPusher);
        }
        if settings.ntfy_enabled.unwrap_or(false) {
            msg_channels.push(ChannelKind::NtfyPush);
        }

        let phone_kind_opt = if settings.voice_phone_enabled
            && event.severity == AlertSeverity::CriticalPhone
        {
            Some(match settings.voice_phone_provider {
                VoicePhoneProvider::PushPlusVoice => ChannelKind::VoicePhonePushPlus,
                VoicePhoneProvider::Miaotixing => ChannelKind::VoicePhoneMiaotixing,
            })
        } else {
            None
        };

        let dnd_muted = settings.is_in_dnd_at(local_minute_of_day)
            && event.category != AlertCategory::SystemTest
            && !(settings.is_dnd_allow_priority() && event.is_high_priority_user_alert());
        if dnd_muted {
            outcome.skipped_cooldown.extend(msg_channels);
            if let Some(pk) = phone_kind_opt {
                outcome.skipped_cooldown.push(pk);
            }
            return outcome;
        }

        let (text_suppressed, text_event) = if msg_channels.is_empty() {
            (false, event.clone())
        } else {
            let text_cd_secs = settings.effective_text_cooldown_secs();
            let gate = self
                .text_burst
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .check_or_buffer(event, text_cd_secs, Instant::now());
            match gate {
                Ok(Some(note)) => {
                    let mut enriched = event.clone();
                    if enriched.summary.trim().is_empty() {
                        enriched.summary = note;
                    } else {
                        enriched.summary = format!("{}\n{note}", enriched.summary);
                    }
                    (false, enriched)
                }
                Ok(None) => (false, event.clone()),
                Err(()) => (true, event.clone()),
            }
        };
        if text_suppressed {
            outcome.skipped_cooldown.extend(msg_channels.iter().copied());
        }

        let http_res = self.http_clients();
        let text_fut = async {
            if text_suppressed || msg_channels.is_empty() {
                return Vec::new();
            }
            match &http_res {
                Ok(http) => {
                    let text_ev_ref = &text_event;
                    let futs = msg_channels.iter().map(|&kind| async move {
                        let res =
                            send_channel_payload(http, &self.endpoints, kind, text_ev_ref, secrets)
                                .await;
                        (kind, res)
                    });
                    join_all(futs).await
                }
                Err(err) => msg_channels
                    .iter()
                    .map(|&kind| (kind, Err(err.clone())))
                    .collect(),
            }
        };

        let phone_fut = async {
            let phone_kind = phone_kind_opt?;

            if let Err(err) = validate_channel_credentials(phone_kind, secrets) {
                return Some((phone_kind, Err(err)));
            }
            let http = match &http_res {
                Ok(c) => c,
                Err(err) => {
                    return Some((phone_kind, Err(err.clone())));
                }
            };

            let cooldown_key = if event.cooldown_key.trim().is_empty() {
                "global:phone".to_string()
            } else {
                format!("phone:{}", event.cooldown_key.trim())
            };
            let cooldown_dur = Duration::from_secs(settings.phone_cooldown_secs);

            match self.phone_cooldown.try_acquire(&cooldown_key, cooldown_dur) {
                Ok(()) => {
                    let global_storm_key = if !event.is_high_priority_user_alert()
                        && settings.effective_global_phone_cooldown_secs() > 0
                    {
                        let g_key = "global:phone:anomaly";
                        let g_dur =
                            Duration::from_secs(settings.effective_global_phone_cooldown_secs());
                        if let Err(remaining) = self.phone_cooldown.try_acquire(g_key, g_dur) {
                            self.phone_cooldown.release(&cooldown_key);
                            return Some((
                                phone_kind,
                                Err(NotifyError::CooldownActive {
                                    remaining_secs: remaining,
                                }),
                            ));
                        }
                        Some(g_key)
                    } else {
                        None
                    };
                    match send_channel_payload(
                        http,
                        &self.endpoints,
                        phone_kind,
                        event,
                        secrets,
                    )
                    .await
                    {
                        Ok(()) => Some((phone_kind, Ok(()))),
                        Err(err) => {
                            self.phone_cooldown.release(&cooldown_key);
                            if let Some(g_key) = global_storm_key {
                                self.phone_cooldown.release(g_key);
                            }
                            Some((phone_kind, Err(err)))
                        }
                    }
                }
                Err(_remaining) => {
                    Some((phone_kind, Err(NotifyError::CooldownActive { remaining_secs: _remaining })))
                }
            }
        };

        let (text_results, phone_result) = join(text_fut, phone_fut).await;
        for (kind, res) in text_results {
            match res {
                Ok(()) => outcome.delivered.push(kind),
                Err(err) => outcome.errors.push((kind, err.to_string())),
            }
        }
        if let Some((phone_kind, res)) = phone_result {
            match res {
                Ok(()) => outcome.delivered.push(phone_kind),
                Err(NotifyError::CooldownActive { .. }) => outcome.skipped_cooldown.push(phone_kind),
                Err(err) => outcome.errors.push((phone_kind, err.to_string())),
            }
        }

        outcome
    }

    pub async fn send_test(
        &self,
        kind: ChannelKind,
        secrets: &ChannelSecrets,
    ) -> Result<(), NotifyError> {
        validate_channel_credentials(kind, secrets)?;
        let http = self.http_clients()?;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let test_event = AlertEvent {
            id: format!("test-{now_ms}"),
            category: AlertCategory::SystemTest,
            severity: AlertSeverity::CriticalPhone,
            cooldown_key: format!("manual-test-{now_ms}"),
            title: "币安增强终端 · 通道连通测试".into(),
            summary: "如果您收到此消息或语音来电，说明通知与紧急叫醒通道已配置成功。".into(),
            symbol: Some("BTCUSDT".into()),
            timestamp_ms: now_ms,
        };
        send_channel_payload(&http, &self.endpoints, kind, &test_event, secrets).await
    }

    /// Sends a single ring of the Feishu continuous alarm card directly, bypassing
    /// `TextBurstLimiter` so repeating 15s alarm rings are never suppressed until manually stopped.
    pub async fn send_feishu_alarm_card(
        &self,
        event: &AlertEvent,
        ctx: &FeishuAlarmCardContext,
        secrets: &ChannelSecrets,
    ) -> Result<(), NotifyError> {
        let http = self.http_clients()?;
        send_feishu_alarm_payload(&http, event, ctx, secrets).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bcm_core::{
        AlertCategory, AlertEvent, AlertSeverity, AppSettings, ProxyMode, VoicePhoneProvider,
    };
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    };
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_capture_server(
        status_line: &'static str,
        resp_body: &'static str,
        delay: Duration,
    ) -> (String, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let bodies = Arc::new(Mutex::new(Vec::new()));

        let hits_clone = hits.clone();
        let bodies_clone = bodies.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let h = hits_clone.clone();
                let b = bodies_clone.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    if let Some((_, body_part)) = raw.split_once("\r\n\r\n") {
                        b.lock().unwrap().push(body_part.to_string());
                    }
                    h.fetch_add(1, Ordering::SeqCst);
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                    let resp = format!(
                        "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });

        (format!("http://{addr}"), hits, bodies)
    }

    fn sample_event(severity: AlertSeverity, key: &str) -> AlertEvent {
        AlertEvent {
            id: "ev-notify-1".into(),
            category: AlertCategory::MarketAnomaly,
            severity,
            cooldown_key: key.into(),
            title: "ETHUSDT 1m 急速跳水 -3.8%".into(),
            summary: "短时主力主动砸盘 4,200 万 USDT".into(),
            symbol: Some("ETHUSDT".into()),
            timestamp_ms: 1_700_000_000_000,
        }
    }

    fn test_no_proxy_client() -> reqwest::Client {
        ensure_rustls_provider();
        bcm_binance::new_reqwest_client_builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn test_feishu_and_pushplus_wechat_payload_format() {
        let (feishu_url, feishu_hits, feishu_bodies) =
            spawn_capture_server("200 OK", r#"{"code":0,"msg":"success"}"#, Duration::ZERO).await;
        let (pp_url, pp_hits, pp_bodies) =
            spawn_capture_server("200 OK", r#"{"code":200,"msg":"ok"}"#, Duration::ZERO).await;
        let (voice_url, voice_hits, _) =
            spawn_capture_server("200 OK", r#"{"code":200,"msg":"ok"}"#, Duration::ZERO).await;

        let bus = NotificationBus::new_with_endpoints(
            test_no_proxy_client(),
            NotifyEndpointOverrides {
                pushplus_wechat_url: format!("{pp_url}/send"),
                pushplus_voice_url: format!("{voice_url}/voice"),
                wxpusher_url: "http://127.0.0.1:9/unused".into(),
                miaotixing_url: "http://127.0.0.1:9/unused".into(),
            },
        );

        let settings = AppSettings {
            feishu_enabled: true,
            wechat_pushplus_enabled: true,
            voice_phone_enabled: true,
            voice_phone_provider: VoicePhoneProvider::PushPlusVoice,
            ..AppSettings::default()
        };
        let secrets = ChannelSecrets {
            feishu_webhook_url: Some(Zeroizing::new(format!("{feishu_url}/hook"))),
            pushplus_token: Some(Zeroizing::new("pp_tok_123456".into())),
            ..ChannelSecrets::default()
        };

        let outcome = bus
            .dispatch(
                &sample_event(AlertSeverity::Important, "ETHUSDT:dip"),
                &settings,
                &secrets,
            )
            .await;

        assert!(outcome.errors.is_empty(), "errors: {:?}", outcome.errors);
        assert_eq!(feishu_hits.load(Ordering::SeqCst), 1);
        assert_eq!(pp_hits.load(Ordering::SeqCst), 1);
        assert_eq!(
            voice_hits.load(Ordering::SeqCst),
            0,
            "Important (non-CriticalPhone) must NOT dial voice phone"
        );

        let feishu_json: serde_json::Value =
            serde_json::from_str(&feishu_bodies.lock().unwrap()[0]).expect("feishu json");
        assert_eq!(feishu_json["msg_type"], "interactive");

        let pp_json: serde_json::Value =
            serde_json::from_str(&pp_bodies.lock().unwrap()[0]).expect("pp json");
        assert_eq!(pp_json["token"], "pp_tok_123456");
        assert_eq!(pp_json["template"], "markdown");
        assert_eq!(pp_json["channel"], "wechat");
    }

    #[tokio::test]
    async fn test_concurrent_triggers_only_dial_once_within_cooldown() {
        let (voice_url, voice_hits, _) = spawn_capture_server(
            "200 OK",
            r#"{"code":200,"msg":"dialed"}"#,
            Duration::from_millis(60),
        )
        .await;

        let bus = NotificationBus::new_with_endpoints(
            test_no_proxy_client(),
            NotifyEndpointOverrides {
                pushplus_wechat_url: "http://127.0.0.1:9/unused".into(),
                pushplus_voice_url: format!("{voice_url}/voice"),
                wxpusher_url: "http://127.0.0.1:9/unused".into(),
                miaotixing_url: "http://127.0.0.1:9/unused".into(),
            },
        );

        let settings = AppSettings {
            voice_phone_enabled: true,
            voice_phone_provider: VoicePhoneProvider::PushPlusVoice,
            phone_cooldown_secs: 300,
            ..AppSettings::default()
        };
        let secrets = ChannelSecrets {
            pushplus_token: Some(Zeroizing::new("pp_voice_token_888".into())),
            ..ChannelSecrets::default()
        };

        let ev1 = sample_event(AlertSeverity::CriticalPhone, "ETHUSDT:plunge");
        let ev2 = sample_event(AlertSeverity::CriticalPhone, "ETHUSDT:plunge");

        let (r1, r2) = tokio::join!(
            bus.dispatch(&ev1, &settings, &secrets),
            bus.dispatch(&ev2, &settings, &secrets),
        );

        assert_eq!(
            voice_hits.load(Ordering::SeqCst),
            1,
            "Exactly one voice phone call must fire during concurrent burst"
        );
        let total_delivered = r1.delivered.len() + r2.delivered.len();
        let total_skipped = r1.skipped_cooldown.len() + r2.skipped_cooldown.len();
        assert_eq!(total_delivered, 1);
        assert_eq!(total_skipped, 1);
        assert!(
            r1.skipped_cooldown
                .contains(&ChannelKind::VoicePhonePushPlus)
                || r2
                    .skipped_cooldown
                    .contains(&ChannelKind::VoicePhonePushPlus)
        );
    }

    #[tokio::test]
    async fn test_failed_phone_transport_releases_cooldown_claim() {
        let (fail_url, fail_hits, _) = spawn_capture_server(
            "500 Internal Server Error",
            r#"{"code":500,"msg":"gateway error"}"#,
            Duration::ZERO,
        )
        .await;

        let bus = NotificationBus::new_with_endpoints(
            test_no_proxy_client(),
            NotifyEndpointOverrides {
                pushplus_wechat_url: "http://127.0.0.1:9/unused".into(),
                pushplus_voice_url: format!("{fail_url}/voice"),
                wxpusher_url: "http://127.0.0.1:9/unused".into(),
                miaotixing_url: "http://127.0.0.1:9/unused".into(),
            },
        );

        let settings = AppSettings {
            voice_phone_enabled: true,
            voice_phone_provider: VoicePhoneProvider::PushPlusVoice,
            phone_cooldown_secs: 300,
            ..AppSettings::default()
        };
        let secrets = ChannelSecrets {
            pushplus_token: Some(Zeroizing::new("pp_voice_token_888".into())),
            ..ChannelSecrets::default()
        };

        let ev = sample_event(AlertSeverity::CriticalPhone, "BTCUSDT:liq");
        let first = bus.dispatch(&ev, &settings, &secrets).await;
        assert_eq!(first.errors.len(), 1);
        assert!(first.skipped_cooldown.is_empty());

        let second = bus.dispatch(&ev, &settings, &secrets).await;
        assert_eq!(
            fail_hits.load(Ordering::SeqCst),
            2,
            "Failed transport must release cooldown claim so retry is not muted for 5 minutes"
        );
        assert!(second.skipped_cooldown.is_empty());
    }

    #[tokio::test]
    async fn test_blank_credentials_fail_validation_without_consuming_cooldown() {
        let (voice_url, voice_hits, _) =
            spawn_capture_server("200 OK", r#"{"code":200,"msg":"ok"}"#, Duration::ZERO).await;

        let bus = NotificationBus::new_with_endpoints(
            test_no_proxy_client(),
            NotifyEndpointOverrides {
                pushplus_wechat_url: "http://127.0.0.1:9/unused".into(),
                pushplus_voice_url: format!("{voice_url}/voice"),
                wxpusher_url: "http://127.0.0.1:9/unused".into(),
                miaotixing_url: "http://127.0.0.1:9/unused".into(),
            },
        );

        let err = bus
            .send_test(
                ChannelKind::VoicePhonePushPlus,
                &ChannelSecrets {
                    pushplus_token: Some(Zeroizing::new("   ".into())),
                    ..ChannelSecrets::default()
                },
            )
            .await
            .expect_err("blank token must fail validation");

        assert!(matches!(err, NotifyError::InvalidConfig(_)));
        assert_eq!(voice_hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn test_miaotixing_form_encoding_pushplus_voice_title_and_strict_code_check() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind miao");
        let miao_addr = listener.local_addr().expect("addr");
        let captured_raw = Arc::new(Mutex::new(String::new()));
        let captured_clone = captured_raw.clone();
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                *captured_clone.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).to_string();
                let body = r#"{"code":0,"msg":"ok"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });

        let (pp_voice_url, _, pp_voice_bodies) =
            spawn_capture_server("200 OK", r#"{"code":200,"msg":"ok"}"#, Duration::ZERO).await;
        let (bad_code_url, _, _) =
            spawn_capture_server("200 OK", r#"{"unexpected":"missing_code"}"#, Duration::ZERO)
                .await;

        let bus = NotificationBus::new_with_endpoints(
            test_no_proxy_client(),
            NotifyEndpointOverrides {
                pushplus_wechat_url: format!("{bad_code_url}/wechat"),
                pushplus_voice_url: format!("{pp_voice_url}/voice"),
                wxpusher_url: "http://127.0.0.1:9/unused".into(),
                miaotixing_url: format!("http://{miao_addr}/trigger"),
            },
        );

        let secrets = ChannelSecrets {
            pushplus_token: Some(Zeroizing::new("pp_tok_voice".into())),
            miaotixing_id: Some(Zeroizing::new("mtx_8888".into())),
            ..ChannelSecrets::default()
        };

        // 1. Miaotixing must use application/x-www-form-urlencoded
        bus.send_test(ChannelKind::VoicePhoneMiaotixing, &secrets)
            .await
            .expect("miaotixing test");
        let raw_req = captured_raw.lock().unwrap().to_lowercase();
        assert!(
            raw_req.contains("content-type: application/x-www-form-urlencoded"),
            "Miaotixing requires form-urlencoded, got: {raw_req}"
        );
        assert!(raw_req.contains("id=mtx_8888"));

        // 2. PushPlus Voice must include summary details inside `title` (spoken by TTS)
        let ev = sample_event(AlertSeverity::CriticalPhone, "BTCUSDT:voice-title");
        let pp_settings = AppSettings {
            voice_phone_enabled: true,
            voice_phone_provider: VoicePhoneProvider::PushPlusVoice,
            ..AppSettings::default()
        };
        let out = bus.dispatch(&ev, &pp_settings, &secrets).await;
        assert!(out.errors.is_empty());
        let voice_json: serde_json::Value =
            serde_json::from_str(&pp_voice_bodies.lock().unwrap()[0]).expect("voice json");
        let spoken_title = voice_json["title"].as_str().unwrap_or("");
        assert!(
            spoken_title.contains("4,200"),
            "PushPlus voice title must include event summary so pickup TTS reads details, got: {spoken_title}"
        );

        // 3. Missing provider status code in 200 JSON must fail instead of false-positive Ok
        let missing_code_err = bus
            .send_test(ChannelKind::WechatPushPlus, &secrets)
            .await
            .expect_err("200 JSON without code field must fail");
        assert!(matches!(missing_code_err, NotifyError::HttpFailed(_)));
    }

    #[tokio::test]
    async fn test_feishu_webhook_validation_and_http_error_strips_secret_url() {
        // Non-loopback plaintext http:// and malformed URLs must be rejected
        assert!(validate_channel_credentials(
            ChannelKind::FeishuWebhook,
            &ChannelSecrets {
                feishu_webhook_url: Some(Zeroizing::new(
                    "http://open.feishu.cn/open-apis/bot/v2/hook/sec123".into(),
                )),
                ..ChannelSecrets::default()
            }
        )
        .is_err());
        assert!(validate_channel_credentials(
            ChannelKind::FeishuWebhook,
            &ChannelSecrets {
                feishu_webhook_url: Some(Zeroizing::new("ftp://127.0.0.1/hook".into())),
                ..ChannelSecrets::default()
            }
        )
        .is_err());
        assert!(validate_channel_credentials(
            ChannelKind::FeishuWebhook,
            &ChannelSecrets {
                feishu_webhook_url: Some(Zeroizing::new(
                    "https://open.feishu.cn/open-apis/bot/v2/hook/sec123".into(),
                )),
                ..ChannelSecrets::default()
            }
        )
        .is_ok());

        // Broken HTTP transport must NOT leak the full webhook URL or secret token
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                drop(socket);
            }
        });

        let bus = NotificationBus::new_with_endpoints_no_proxy(NotifyEndpointOverrides::default());
        let err = bus
            .send_test(
                ChannelKind::FeishuWebhook,
                &ChannelSecrets {
                    feishu_webhook_url: Some(Zeroizing::new(format!(
                        "http://{addr}/open-apis/bot/v2/hook/feishu_secret_tok_999"
                    ))),
                    ..ChannelSecrets::default()
                },
            )
            .await
            .expect_err("dropped socket must return HttpFailed");
        let msg = err.to_string();
        assert!(
            !msg.contains("feishu_secret_tok_999") && !msg.contains("/open-apis/bot/v2/hook"),
            "notification error must strip secret webhook URL, got: {msg}"
        );
    }

    #[tokio::test]
    async fn test_notify_errors_are_localized_zh_for_blank_config_and_empty_body() {
        assert_eq!(ChannelKind::FeishuWebhook.label_zh(), "飞书卡片");
        assert_eq!(ChannelKind::WechatPushPlus.label_zh(), "PushPlus 微信");
        assert_eq!(ChannelKind::WechatWxPusher.label_zh(), "WxPusher 微信");
        assert_eq!(ChannelKind::VoicePhonePushPlus.label_zh(), "PushPlus 语音电话");
        assert_eq!(ChannelKind::VoicePhoneMiaotixing.label_zh(), "喵提醒语音电话");
        assert_eq!(ChannelKind::NtfyPush.label_zh(), "ntfy 安卓免费强提醒");

        let (empty_url, _, _) = spawn_capture_server("200 OK", "", Duration::ZERO).await;
        let bus = NotificationBus::new_with_endpoints_no_proxy(NotifyEndpointOverrides {
            pushplus_wechat_url: format!("{empty_url}/wechat"),
            ..NotifyEndpointOverrides::default()
        });

        let blank_err = bus
            .send_test(ChannelKind::FeishuWebhook, &ChannelSecrets::default())
            .await
            .expect_err("blank feishu webhook must fail")
            .to_string();
        assert!(
            blank_err.contains("飞书 Webhook 地址") && blank_err.contains("不能为空"),
            "got: {blank_err}"
        );

        let empty_err = bus
            .send_test(
                ChannelKind::WechatPushPlus,
                &ChannelSecrets {
                    pushplus_token: Some(Zeroizing::new("pp_tok".into())),
                    ..ChannelSecrets::default()
                },
            )
            .await
            .expect_err("empty body must fail")
            .to_string();
        assert!(
            empty_err.contains("空响应") && !empty_err.contains("empty response body"),
            "got: {empty_err}"
        );
    }

    #[test]
    fn test_notification_bus_sync_system_proxy_rebuilds_only_dynamic_clients() {
        let fixed = NotificationBus::new_with_endpoints_no_proxy(NotifyEndpointOverrides::default());
        assert_eq!(fixed.dynamic_proxy_signature(), None);
        assert!(!fixed.sync_system_proxy(Some("http://127.0.0.1:7890".into())));

        let dynamic = NotificationBus::new_default_with_proxy_sig(None);
        assert_eq!(dynamic.dynamic_proxy_signature(), Some(None));
        assert!(!dynamic.sync_system_proxy(None));
        assert!(dynamic.sync_system_proxy(Some("http://127.0.0.1:7890".into())));
        assert_eq!(
            dynamic.dynamic_proxy_signature(),
            Some(Some("http://127.0.0.1:7890".into()))
        );
        assert!(!dynamic.sync_system_proxy(Some("http://127.0.0.1:7890".into())));
        assert!(dynamic.sync_system_proxy(None));
        assert_eq!(dynamic.dynamic_proxy_signature(), Some(None));
    }

    #[tokio::test]
    async fn test_notification_bus_sync_proxy_routes_custom_proxy_and_switches_mode() {
        let (proxy_url, proxy_hits, _) =
            spawn_capture_server("200 OK", r#"{"code":0,"msg":"ok"}"#, Duration::ZERO).await;
        let (direct_url, direct_hits, _) =
            spawn_capture_server("200 OK", r#"{"code":0,"msg":"ok"}"#, Duration::ZERO).await;

        let endpoints = NotifyEndpointOverrides {
            pushplus_wechat_url: format!("{direct_url}/send"),
            pushplus_voice_url: format!("{direct_url}/voice"),
            wxpusher_url: format!("{direct_url}/wx"),
            miaotixing_url: format!("{direct_url}/miao"),
        };
        let mut bus = NotificationBus::new_with_proxy(
            ProxyMode::CustomProxy {
                url: proxy_url.clone(),
            },
            Some("http://127.0.0.1:9999".into()),
        );
        bus.endpoints = endpoints;
        assert_eq!(
            bus.active_proxy_mode(),
            Some(ProxyMode::CustomProxy { url: proxy_url })
        );
        assert_eq!(bus.dynamic_proxy_signature(), Some(None));

        let secrets = ChannelSecrets {
            feishu_webhook_url: Some(format!("{direct_url}/hook").into()),
            ..ChannelSecrets::default()
        };

        let res1 = bus.send_test(ChannelKind::FeishuWebhook, &secrets).await;
        assert!(res1.is_ok(), "custom proxy notify failed: {res1:?}");
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 1);
        assert_eq!(direct_hits.load(Ordering::SeqCst), 0);

        // Switching to DirectFirstAuto rebuilds client pool and hits direct target directly.
        assert!(bus.sync_proxy(&ProxyMode::DirectFirstAuto, None));
        assert_eq!(bus.active_proxy_mode(), Some(ProxyMode::DirectFirstAuto));

        let res2 = bus.send_test(ChannelKind::FeishuWebhook, &secrets).await;
        assert!(res2.is_ok(), "direct notify failed: {res2:?}");
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 1);
        assert_eq!(direct_hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn test_ntfy_push_validates_topic_and_dispatches_urgent_utf8_json_payload() {
        let (ntfy_url, hits, bodies) = spawn_capture_server("200 OK", r#"{"id":"ok1"}"#, Duration::ZERO).await;
        let bus = NotificationBus::new_with_endpoints_no_proxy(NotifyEndpointOverrides::default());

        let invalid_err = bus
            .send_test(
                ChannelKind::NtfyPush,
                &ChannelSecrets {
                    ntfy_topic_url: Some(Zeroizing::new("http://evil.example.com/my-topic".into())),
                    ..ChannelSecrets::default()
                },
            )
            .await
            .expect_err("non-https remote ntfy URL must fail")
            .to_string();
        assert!(invalid_err.contains("HTTPS") || invalid_err.contains("https"), "got: {invalid_err}");

        let settings = AppSettings {
            ntfy_enabled: Some(true),
            ..AppSettings::default()
        };
        let secrets = ChannelSecrets {
            ntfy_topic_url: Some(Zeroizing::new(format!("{ntfy_url}/bcm-android-test"))),
            ..ChannelSecrets::default()
        };

        let mut ev = sample_event(AlertSeverity::CriticalPhone, "BTCUSDT:urgent");
        ev.title = "比特币突破预警".into();
        ev.summary = "价格已站上关键位，安卓端立即强响铃".into();
        let out = bus.dispatch(&ev, &settings, &secrets).await;
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        assert_eq!(out.delivered, vec![ChannelKind::NtfyPush]);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        let payload: serde_json::Value =
            serde_json::from_str(&bodies.lock().unwrap()[0]).expect("ntfy json payload");
        assert_eq!(payload["topic"], "bcm-android-test");
        assert_eq!(payload["title"], "比特币突破预警");
        assert_eq!(payload["priority"], 5);
        assert_eq!(payload["tags"], serde_json::json!(["rotating_light", "bell"]));

        let mut info_ev = sample_event(AlertSeverity::Important, "ETHUSDT:move");
        info_ev.title = "以太坊异动".into();
        let out2 = bus.dispatch(&info_ev, &settings, &secrets).await;
        assert!(out2.errors.is_empty(), "errors: {:?}", out2.errors);
        let payload2: serde_json::Value =
            serde_json::from_str(&bodies.lock().unwrap()[1]).expect("ntfy json payload 2");
        assert_eq!(payload2["priority"], 4);
    }

    #[tokio::test]
    async fn test_invalid_custom_proxy_fails_closed_without_no_proxy_bypass_and_disables_redirects() {
        let (target_url, target_hits, _) =
            spawn_capture_server("200 OK", r#"{"code":0,"msg":"ok"}"#, Duration::ZERO).await;

        let bus_bad_proxy = NotificationBus::new_with_proxy(
            ProxyMode::CustomProxy {
                url: "socks://127.0.0.1:1080".into(),
            },
            None,
        );
        let secrets = ChannelSecrets {
            feishu_webhook_url: Some(format!("{target_url}/hook").into()),
            ..ChannelSecrets::default()
        };
        let err = bus_bad_proxy
            .send_test(ChannelKind::FeishuWebhook, &secrets)
            .await
            .expect_err("invalid CustomProxy must fail closed");
        assert!(err.to_string().contains("自定义代理配置无效"), "got: {err}");

        let settings = AppSettings {
            feishu_enabled: true,
            ..AppSettings::default()
        };
        let out = bus_bad_proxy
            .dispatch(&sample_event(AlertSeverity::Important, "BTCUSDT:test"), &settings, &secrets)
            .await;
        assert!(out.delivered.is_empty());
        assert_eq!(out.errors.len(), 1);
        assert_eq!(
            target_hits.load(Ordering::SeqCst),
            0,
            "invalid CustomProxy must never bypass directly onto target"
        );

        // Verify no-proxy notify client does not follow 302 redirects
        let redir_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind redir");
        let redir_addr = redir_listener.local_addr().expect("redir addr");
        let target_url_for_redir = target_url.clone();
        let redir_srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = redir_listener.accept().await {
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: {target_url_for_redir}/hook\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        let bus_no_proxy =
            NotificationBus::new_with_endpoints_no_proxy(NotifyEndpointOverrides::default());
        let redir_err = bus_no_proxy
            .send_test(
                ChannelKind::FeishuWebhook,
                &ChannelSecrets {
                    feishu_webhook_url: Some(format!("http://{redir_addr}/hook").into()),
                    ..ChannelSecrets::default()
                },
            )
            .await
            .expect_err("302 redirect on webhook must fail rather than follow");
        assert!(redir_err.to_string().contains("302"), "got: {redir_err}");
        assert_eq!(
            target_hits.load(Ordering::SeqCst),
            0,
            "notification client must not follow HTTP redirects"
        );
        redir_srv.abort();
    }

    #[tokio::test]
    async fn test_system_proxy_build_failure_fails_closed_without_no_proxy_fallback() {
        let (target_url, target_hits, _) =
            spawn_capture_server("200 OK", r#"{"code":0,"msg":"ok"}"#, Duration::ZERO).await;

        let bad_sys_clients = build_notify_http_clients_with_explicit(
            Duration::from_secs(5),
            &ProxyMode::SystemProxy,
            Some("socks://127.0.0.1:1080".into()),
            true,
        );
        let err_msg = match bad_sys_clients {
            Ok(_) => panic!("SystemProxy client build failure must fail closed without falling back to no_proxy"),
            Err(e) => e,
        };
        assert!(err_msg.contains("系统代理"), "got: {err_msg}");

        let bus = NotificationBus {
            http: StdRwLock::new(Err(err_msg.clone())),
            dynamic_proxy_state: StdRwLock::new(Some((
                ProxyMode::SystemProxy,
                Some("socks://127.0.0.1:1080".into()),
            ))),
            endpoints: NotifyEndpointOverrides::default(),
            phone_cooldown: CooldownGuard::new(),
            text_burst: StdMutex::new(TextBurstLimiter::default()),
        };
        let secrets = ChannelSecrets {
            feishu_webhook_url: Some(format!("{target_url}/hook").into()),
            ..ChannelSecrets::default()
        };
        let send_err = bus
            .send_test(ChannelKind::FeishuWebhook, &secrets)
            .await
            .expect_err("failed SystemProxy must not send directly");
        assert!(send_err.to_string().contains("系统代理"), "got: {send_err}");
        assert_eq!(
            target_hits.load(Ordering::SeqCst),
            0,
            "failed SystemProxy must never silently bypass via no_proxy"
        );

        // Switching a previously healthy DirectFirstAuto bus onto an invalid CustomProxy must also fail closed.
        let healthy_bus = NotificationBus::new_with_proxy(ProxyMode::DirectFirstAuto, None);
        assert!(healthy_bus.sync_proxy(
            &ProxyMode::CustomProxy {
                url: "socks://127.0.0.1:1080".into(),
            },
            None,
        ));
        let switched_err = healthy_bus
            .send_test(ChannelKind::FeishuWebhook, &secrets)
            .await
            .expect_err("switching to invalid CustomProxy must fail closed");
        assert!(
            switched_err.to_string().contains("自定义代理配置无效"),
            "got: {switched_err}"
        );
        assert_eq!(
            target_hits.load(Ordering::SeqCst),
            0,
            "switching to invalid CustomProxy must not send directly"
        );
    }

    #[tokio::test]
    async fn test_dispatch_runs_critical_phone_concurrently_without_waiting_for_slow_text_channel() {
        let (feishu_url, feishu_hits, _) = spawn_capture_server(
            "200 OK",
            r#"{"code":0,"msg":"ok"}"#,
            Duration::from_millis(350),
        )
        .await;
        let (voice_url, voice_hits, _) = spawn_capture_server(
            "200 OK",
            r#"{"code":200,"msg":"ok"}"#,
            Duration::ZERO,
        )
        .await;

        let bus = NotificationBus::new_with_endpoints(
            test_no_proxy_client(),
            NotifyEndpointOverrides {
                pushplus_wechat_url: "http://127.0.0.1:9/unused".into(),
                pushplus_voice_url: format!("{voice_url}/voice"),
                wxpusher_url: "http://127.0.0.1:9/unused".into(),
                miaotixing_url: "http://127.0.0.1:9/unused".into(),
            },
        );
        let settings = AppSettings {
            feishu_enabled: true,
            voice_phone_enabled: true,
            voice_phone_provider: VoicePhoneProvider::PushPlusVoice,
            ..AppSettings::default()
        };
        let secrets = ChannelSecrets {
            feishu_webhook_url: Some(Zeroizing::new(format!("{feishu_url}/hook"))),
            pushplus_token: Some(Zeroizing::new("pp_tok_conc".into())),
            ..ChannelSecrets::default()
        };

        let ev = sample_event(AlertSeverity::CriticalPhone, "BTCUSDT:conc");
        let dispatch_fut = bus.dispatch(&ev, &settings, &secrets);
        tokio::pin!(dispatch_fut);

        // Poll until 180ms (well before Feishu's 350ms delay completes) — Voice phone MUST already be dialed!
        let mut saw_voice_early = false;
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_millis(220) {
            tokio::select! {
                _ = &mut dispatch_fut => break,
                _ = tokio::time::sleep(Duration::from_millis(15)) => {
                    if voice_hits.load(Ordering::SeqCst) == 1 && feishu_hits.load(Ordering::SeqCst) == 1 {
                        // Voice response should already be done while Feishu is still sleeping
                        saw_voice_early = true;
                        break;
                    }
                }
            }
        }
        assert!(
            saw_voice_early,
            "CriticalPhone must dispatch concurrently with slow text channels instead of waiting 350ms serially"
        );
        let outcome = dispatch_fut.await;
        assert!(outcome.delivered.contains(&ChannelKind::FeishuWebhook));
        assert!(outcome.delivered.contains(&ChannelKind::VoicePhonePushPlus));
    }

    #[tokio::test]
    async fn test_notify_post_does_not_retry_fallback_on_read_timeout() {
        let (slow_url, slow_hits, _) = spawn_capture_server(
            "200 OK",
            r#"{"code":200,"msg":"ok"}"#,
            Duration::from_millis(450),
        )
        .await;

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("addr");
        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let proxy_hits_c = proxy_hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                proxy_hits_c.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let _ = s
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 23\r\nConnection: close\r\n\r\n{\"code\":200,\"msg\":\"ok\"}")
                    .await;
            }
        });

        let http = ProxyHttpClients::build_with_sys_sig(
            &ProxyMode::DirectFirstAuto,
            Some(format!("http://{proxy_addr}")),
            Duration::from_millis(180),
            None,
            true,
        )
        .expect("clients");
        let endpoints = NotifyEndpointOverrides {
            pushplus_voice_url: format!("{slow_url}/voice"),
            ..NotifyEndpointOverrides::default()
        };
        let secrets = ChannelSecrets {
            pushplus_token: Some(Zeroizing::new("pp_tok_timeout".into())),
            ..ChannelSecrets::default()
        };
        let ev = sample_event(AlertSeverity::CriticalPhone, "BTCUSDT:timeout");
        let res = crate::channels::send_channel_payload(
            &http,
            &endpoints,
            ChannelKind::VoicePhonePushPlus,
            &ev,
            &secrets,
        )
        .await;
        assert!(res.is_err(), "read timeout must fail");
        assert_eq!(slow_hits.load(Ordering::SeqCst), 1);
        assert_eq!(
            proxy_hits.load(Ordering::SeqCst),
            0,
            "voice POST must NEVER retry via fallback after read timeout"
        );
    }

    #[tokio::test]
    async fn test_issue_600_global_phone_storm_and_text_burst_coalescing() {
        let (feishu_url, feishu_hits, feishu_bodies) =
            spawn_capture_server("200 OK", r#"{"code":0,"msg":"ok"}"#, Duration::ZERO).await;
        let (voice_url, voice_hits, _) =
            spawn_capture_server("200 OK", r#"{"code":200,"msg":"ok"}"#, Duration::ZERO).await;

        let bus = NotificationBus::new_with_endpoints(
            test_no_proxy_client(),
            NotifyEndpointOverrides {
                pushplus_wechat_url: "http://127.0.0.1:9/unused".into(),
                pushplus_voice_url: format!("{voice_url}/voice"),
                wxpusher_url: "http://127.0.0.1:9/unused".into(),
                miaotixing_url: "http://127.0.0.1:9/unused".into(),
            },
        );

        let settings = AppSettings {
            feishu_enabled: true,
            voice_phone_enabled: true,
            voice_phone_provider: VoicePhoneProvider::PushPlusVoice,
            phone_cooldown_secs: 300,
            global_phone_cooldown_secs: Some(60),
            text_cooldown_secs: Some(30),
            ..AppSettings::default()
        };
        let secrets = ChannelSecrets {
            feishu_webhook_url: Some(Zeroizing::new(format!("{feishu_url}/hook"))),
            pushplus_token: Some(Zeroizing::new("pp_tok_storm".into())),
            ..ChannelSecrets::default()
        };

        // 1) Multi-symbol MarketAnomaly flash crash: 5 distinct symbols trigger CriticalPhone
        //    -> global phone storm lock must allow at most 1 voice dial;
        //    -> text burst coalescing must deliver first 2 immediately and coalesce remaining 3.
        for sym in ["BTCUSDT", "ETHUSDT", "SOLUSDT", "BNBUSDT", "DOGEUSDT"] {
            let mut ev = sample_event(AlertSeverity::CriticalPhone, &format!("elf:{sym}:rapid_move"));
            ev.symbol = Some(sym.into());
            ev.title = format!("{sym} 1m 急速跳水 -4.5%");
            let _ = bus.dispatch(&ev, &settings, &secrets).await;
        }
        assert_eq!(
            voice_hits.load(Ordering::SeqCst),
            1,
            "5 concurrent MarketAnomaly symbols must trigger at most 1 global voice call"
        );
        assert_eq!(
            feishu_hits.load(Ordering::SeqCst),
            2,
            "5 rapid MarketAnomaly text alerts must allow 2 immediate and coalesce the rest"
        );

        // 2) User-configured PriceTargetHit (prule:) & TraderAction must bypass MarketAnomaly storm locks
        let price_rule_ev = AlertEvent {
            id: "ev-prule-1".into(),
            category: AlertCategory::MarketAnomaly,
            severity: AlertSeverity::CriticalPhone,
            cooldown_key: "prule:r1:1000".into(),
            title: "[点位预警] BTCUSDT 跌破 80000".into(),
            summary: "用户到价预警触发".into(),
            symbol: Some("BTCUSDT".into()),
            timestamp_ms: 1_700_000_000_500,
        };
        let prule_out = bus.dispatch(&price_rule_ev, &settings, &secrets).await;
        assert!(
            prule_out.delivered.contains(&ChannelKind::VoicePhonePushPlus),
            "PriceTargetHit must not be muted by MarketAnomaly global storm lock"
        );
        assert!(
            prule_out.delivered.contains(&ChannelKind::FeishuWebhook),
            "PriceTargetHit text alert must not be muted by MarketAnomaly text burst lock"
        );
        assert_eq!(voice_hits.load(Ordering::SeqCst), 2);
        assert_eq!(feishu_hits.load(Ordering::SeqCst), 3);

        // SquarePost & agg:* summaries must NOT be swallowed by MarketAnomaly TextBurstLimiter
        let mut sq_ev = sample_event(AlertSeverity::Important, "sq:creator1:post1");
        sq_ev.category = AlertCategory::SquarePost;
        let sq_out = bus.dispatch(&sq_ev, &settings, &secrets).await;
        assert!(
            sq_out.delivered.contains(&ChannelKind::FeishuWebhook),
            "SquarePost must not be throttled by MarketAnomaly TextBurstLimiter"
        );
        let agg_ev = AlertEvent {
            id: "agg-overflow-test".into(),
            category: AlertCategory::MarketAnomaly,
            severity: AlertSeverity::Important,
            cooldown_key: "agg:overflow:1000".into(),
            title: "[告警队列拥堵聚合] 极端行情已合并 5 条异动通知".into(),
            summary: "涉及标的：SOLUSDT".into(),
            symbol: Some("SOLUSDT".into()),
            timestamp_ms: 1_700_000_000_900,
        };
        let agg_out = bus.dispatch(&agg_ev, &settings, &secrets).await;
        assert!(
            agg_out.delivered.contains(&ChannelKind::FeishuWebhook),
            "agg:overflow summary must bypass TextBurstLimiter instead of being swallowed"
        );

        // 3) While window is still active (< 30s), take_pending_text_summary_event_if_due returns Err(remaining)
        assert!(bus.has_pending_text_summary());
        assert!(
            bus.take_pending_text_summary_event_if_due(1_700_000_001_000, 30)
                .is_err(),
            "active window must report remaining wait instead of flushing prematurely"
        );
        // Trailing text burst summary drains cleanly once due / flushed
        let summary_ev = bus
            .take_pending_text_summary_event(1_700_000_030_000)
            .expect("coalesced summary event must be produced for 3 suppressed alerts");
        assert!(summary_ev.title.contains("3 条"));
        assert!(summary_ev.summary.contains("SOLUSDT"));
        assert!(!bus.has_pending_text_summary());

        // 4) DND quiet hours (23:00-07:00) suppress MarketAnomaly at 02:00, allow SystemTest, and allow priority only when configured
        let dnd_settings = AppSettings {
            dnd_enabled: Some(true),
            dnd_start_minute: Some(23 * 60),
            dnd_end_minute: Some(7 * 60),
            dnd_allow_priority: Some(false),
            text_cooldown_secs: Some(0),
            ..settings.clone()
        };
        let night_anomaly = sample_event(AlertSeverity::CriticalPhone, "elf:XRPUSDT:rapid_move");
        let night_out = bus
            .dispatch_at(&night_anomaly, &dnd_settings, &secrets, 2 * 60)
            .await;
        assert!(night_out.delivered.is_empty());
        assert!(night_out.skipped_cooldown.contains(&ChannelKind::FeishuWebhook));
        assert!(night_out
            .skipped_cooldown
            .contains(&ChannelKind::VoicePhonePushPlus));

        let mut sys_test = sample_event(AlertSeverity::Important, "manual-test");
        sys_test.category = AlertCategory::SystemTest;
        let sys_out = bus
            .dispatch_at(&sys_test, &dnd_settings, &secrets, 2 * 60)
            .await;
        assert!(sys_out.delivered.contains(&ChannelKind::FeishuWebhook));

        let dnd_priority_settings = AppSettings {
            dnd_allow_priority: Some(true),
            ..dnd_settings.clone()
        };
        let mut trader_ev = sample_event(AlertSeverity::Important, "trader:t1:open");
        trader_ev.category = AlertCategory::TraderAction;
        let trader_out = bus
            .dispatch_at(&trader_ev, &dnd_priority_settings, &secrets, 2 * 60)
            .await;
        assert!(trader_out.delivered.contains(&ChannelKind::FeishuWebhook));

        // Daytime (12:00) outside DND delivers normally
        let day_out = bus
            .dispatch_at(
                &sample_event(AlertSeverity::Important, "elf:ADAUSDT:rapid_move"),
                &dnd_settings,
                &secrets,
                12 * 60,
            )
            .await;
        assert!(day_out.delivered.contains(&ChannelKind::FeishuWebhook));
        let _ = feishu_bodies;
    }

    #[tokio::test]
    async fn test_issue_660_send_feishu_alarm_card_bypasses_text_burst_limiter() {
        let (feishu_url, feishu_hits, feishu_bodies) =
            spawn_capture_server("200 OK", r#"{"code":0,"msg":"success"}"#, Duration::ZERO).await;
        let bus = NotificationBus::new_with_endpoints_no_proxy(NotifyEndpointOverrides::default());
        let secrets = ChannelSecrets {
            feishu_webhook_url: Some(Zeroizing::new(format!(
                "{feishu_url}/open-apis/bot/v2/hook/test"
            ))),
            ..ChannelSecrets::default()
        };
        let ev = sample_event(AlertSeverity::Important, "trader:p1:BTCUSDT:Long:entry");
        for ring in 1..=4 {
            let ctx = FeishuAlarmCardContext {
                ring_count: ring,
                interval_secs: 15,
                desktop_stop_url: "http://127.0.0.1:9999/stop?token=abc".into(),
                lan_stop_url: None,
                merged_count: 1,
            };
            bus.send_feishu_alarm_card(&ev, &ctx, &secrets)
                .await
                .expect("alarm card ring must succeed without throttling");
        }
        assert_eq!(feishu_hits.load(Ordering::SeqCst), 4);
        let bodies = feishu_bodies.lock().unwrap();
        assert_eq!(bodies.len(), 4);
        assert!(bodies[3].contains("<at id=all></at>"));
        assert!(bodies[3].contains("第 4 次"));
    }
}
