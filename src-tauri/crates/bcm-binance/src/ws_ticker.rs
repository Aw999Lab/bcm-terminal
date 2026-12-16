use crate::ensure_rustls_provider;
use crate::futures_api::{parse_depth_levels, parse_f64_val, parse_i64_val};
use bcm_anomaly::{AggTradeSample, LiquidationOrderTick};
use bcm_core::{
    compute_futures_notional_usdt, FuturesMarkPriceUpdate, KlineBar, OrderBookSnapshot, ProxyMode,
    PublicTradeTick, TickerTick,
};
use futures_util::{SinkExt, StreamExt};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, RwLock as StdRwLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::JoinHandle;
use std::sync::OnceLock;
use tokio_tungstenite::{tungstenite::Message, Connector, MaybeTlsStream, WebSocketStream};
use tokio_util::sync::CancellationToken;

pub const DEFAULT_FSTREAM_WS_URLS: &[&str] = &[
    "wss://fstream.binance.com/market/ws/!miniTicker@arr",
    "wss://fstream.binance.info/market/ws/!miniTicker@arr",
    "wss://fstream-auth.binance.com/market/ws/!miniTicker@arr",
];

pub const DEFAULT_ANOMALY_WS_URLS: &[&str] = &[
    "wss://fstream.binance.com/market/stream?streams=!forceOrder@arr/btcusdt@aggTrade/ethusdt@aggTrade/solusdt@aggTrade/bnbusdt@aggTrade/dogeusdt@aggTrade",
    "wss://fstream.binance.info/market/stream?streams=!forceOrder@arr/btcusdt@aggTrade/ethusdt@aggTrade/solusdt@aggTrade/bnbusdt@aggTrade/dogeusdt@aggTrade",
    "wss://fstream-auth.binance.com/market/stream?streams=!forceOrder@arr/btcusdt@aggTrade/ethusdt@aggTrade/solusdt@aggTrade/bnbusdt@aggTrade/dogeusdt@aggTrade",
];

pub const DEFAULT_FSTREAM_WS_BASES: &[&str] = &[
    "wss://fstream.binance.com",
    "wss://fstream.binance.info",
    "wss://fstream-auth.binance.com",
];

const DEFAULT_WS_IDLE_ROTATE: Duration = Duration::from_secs(20);
const WS_FALLBACK_PREFER_TTL_SECS: u64 = 300;
const WS_PROXY_PHASE_TIMEOUT: Duration = Duration::from_secs(3);
const WS_SYSTEM_PROXY_CACHE_TTL: Duration = Duration::from_secs(3);
const SHORT_WS_SESSION_THRESHOLD: Duration = Duration::from_secs(5);
const HEALTHY_WS_RECONNECT_MIN_DELAY_MS: u64 = 250;
static WS_PREFER_FALLBACK_PROXY: AtomicBool = AtomicBool::new(false);
static WS_JITTER_STATE: AtomicU64 = AtomicU64::new(0);
static WS_FALLBACK_PROXY_SIG: StdRwLock<Option<String>> = StdRwLock::new(None);
static WS_FALLBACK_SET_EPOCH_SECS: AtomicU64 = AtomicU64::new(0);
static WS_PROXY_RESET_EPOCH: AtomicU64 = AtomicU64::new(1);
static WS_RESOLVED_PROXY_CACHE: StdRwLock<
    Option<(Instant, u64, crate::endpoints::ResolvedSystemProxy)>,
> = StdRwLock::new(None);

#[derive(Debug)]
struct WsProxyStickyState {
    prefer_fallback: AtomicBool,
    consecutive_proxy_failures: AtomicU32,
    set_epoch_secs: AtomicU64,
    proxy_sig: StdRwLock<Option<String>>,
    observed_reset_epoch: AtomicU64,
}

impl WsProxyStickyState {
    fn new() -> Self {
        Self {
            prefer_fallback: AtomicBool::new(false),
            consecutive_proxy_failures: AtomicU32::new(0),
            set_epoch_secs: AtomicU64::new(0),
            proxy_sig: StdRwLock::new(None),
            observed_reset_epoch: AtomicU64::new(WS_PROXY_RESET_EPOCH.load(Ordering::Acquire)),
        }
    }

    fn reset(&self) {
        self.prefer_fallback.store(false, Ordering::Release);
        self.consecutive_proxy_failures.store(0, Ordering::Release);
        self.set_epoch_secs.store(0, Ordering::Release);
        if let Ok(mut g) = self.proxy_sig.write() {
            *g = None;
        }
    }

    fn sync_with_global_reset(&self) {
        let cur_epoch = WS_PROXY_RESET_EPOCH.load(Ordering::Acquire);
        let prev = self.observed_reset_epoch.load(Ordering::Acquire);
        if prev != cur_epoch {
            self.reset();
            self.observed_reset_epoch.store(cur_epoch, Ordering::Release);
        }
    }

    fn is_preferring_for(&self, cur_sig: &Option<String>) -> bool {
        self.sync_with_global_reset();
        if !self.prefer_fallback.load(Ordering::Acquire) {
            return false;
        }
        let sig_matches = self
            .proxy_sig
            .read()
            .map(|g| &*g == cur_sig)
            .unwrap_or(false);
        let set_at = self.set_epoch_secs.load(Ordering::Acquire);
        let fresh = set_at > 0
            && now_epoch_secs().saturating_sub(set_at) < WS_FALLBACK_PREFER_TTL_SECS;
        if sig_matches && fresh {
            true
        } else {
            self.reset();
            false
        }
    }

    fn record_proxy_failure(&self) {
        let fails = self
            .consecutive_proxy_failures
            .fetch_add(1, Ordering::AcqRel)
            + 1;
        if fails >= 2 {
            self.reset();
        }
    }

    fn clear_proxy_failure_streak(&self) {
        self.consecutive_proxy_failures.store(0, Ordering::Release);
    }

    fn record_proxy_success(&self, cur_sig: Option<String>) {
        self.observed_reset_epoch.store(
            WS_PROXY_RESET_EPOCH.load(Ordering::Acquire),
            Ordering::Release,
        );
        self.prefer_fallback.store(true, Ordering::Release);
        self.consecutive_proxy_failures.store(0, Ordering::Release);
        self.set_epoch_secs
            .store(now_epoch_secs(), Ordering::Release);
        if let Ok(mut g) = self.proxy_sig.write() {
            *g = cur_sig;
        }
    }
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn jittered_ws_backoff_duration(backoff_ms: u64) -> Duration {
    let seed = WS_JITTER_STATE.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x517c_c1b7_2722_0a95);
    let mut z = seed ^ nanos.rotate_left(13);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z ^= z >> 31;
    let max_extra = (backoff_ms / 4).max(40);
    let extra = z % (max_extra + 1);
    Duration::from_millis(backoff_ms.saturating_add(extra))
}

fn configure_ws_tcp_stream(tcp: &TcpStream) {
    let _ = tcp.set_nodelay(true);
    let keepalive = socket2::TcpKeepalive::new()
        .with_time(Duration::from_secs(20))
        .with_interval(Duration::from_secs(5));
    let _ = socket2::SockRef::from(tcp).set_tcp_keepalive(&keepalive);
}

/// Clears cached OS system proxy resolution in `ws_ticker` without discarding sticky fallback state.
pub(crate) fn reset_ws_resolved_proxy_cache() {
    WS_PROXY_RESET_EPOCH.fetch_add(1, Ordering::SeqCst);
    if let Ok(mut cache) = WS_RESOLVED_PROXY_CACHE.write() {
        *cache = None;
    }
}

/// Clears the sticky WS fallback-proxy preference (e.g. when proxy settings or OS proxy change).
pub fn reset_ws_prefer_fallback_proxy() {
    reset_ws_resolved_proxy_cache();
    WS_PREFER_FALLBACK_PROXY.store(false, Ordering::Relaxed);
    WS_FALLBACK_SET_EPOCH_SECS.store(0, Ordering::Relaxed);
    let mut guard = WS_FALLBACK_PROXY_SIG
        .write()
        .unwrap_or_else(|p| p.into_inner());
    *guard = None;
}

/// Live connection status and reconnect telemetry for the active per-symbol futures WS streams.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FuturesWsStatus {
    pub symbol: String,
    pub interval: String,
    pub connected: bool,
    pub reconnecting: bool,
    pub using_proxy: bool,
    pub active_endpoint: String,
    pub last_error: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub connected_at_ms: Option<i64>,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub last_frame_at_ms: Option<i64>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub reconnect_count: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub dropped_frames: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub resync_seq: u64,
}

/// Connection and packet-reception telemetry for the full-market anomaly & liquidation WS stream.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct AnomalyWsStatus {
    pub connected: bool,
    pub active_endpoint: String,
    pub using_proxy: bool,
    pub last_error: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub connected_at_ms: Option<i64>,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub last_frame_at_ms: Option<i64>,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub last_liq_at_ms: Option<i64>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub total_frames: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub total_liq_events: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub dropped_events: u64,
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn sanitize_ws_endpoint_label(raw_url: &str) -> String {
    let Ok(parsed) = url::Url::parse(raw_url.trim()) else {
        return "ws-endpoint".to_string();
    };
    let host = parsed.host_str().unwrap_or("ws-endpoint");
    let first_seg = parsed
        .path_segments()
        .and_then(|mut segs| segs.find(|s| !s.is_empty()))
        .unwrap_or("");
    if first_seg.is_empty() {
        host.to_string()
    } else {
        format!("{host}/{first_seg}")
    }
}

pub fn sanitize_ws_error_with_context(raw_err: &str, stream_label: &str) -> String {
    let lower = raw_err.to_ascii_lowercase();
    if lower.contains("redacted") {
        "代理凭据已加密保护或解密失败，请在「免梯网络」重新保存代理".to_string()
    } else if lower.contains("invalid android system")
        || lower.contains("unsupported proxy scheme")
        || lower.contains("invalid proxy url")
        || lower.contains("invalid system proxy")
        || lower.contains("invalid windows registry proxy")
        || lower.contains("proxy url is empty")
        || lower.contains("proxy url missing host")
        || lower.contains("missing port")
        || lower.contains("missing explicit port")
    {
        "代理地址配置无效，请在「免梯网络」检查代理设置".to_string()
    } else if lower.contains("pac-only") {
        "直连超时且系统仅配置 PAC 代理（暂不支持 PAC 脚本解析，请改用静态系统代理或自定义代理）".to_string()
    } else if lower.contains("only http_proxy is set") {
        "直连超时且仅配置 HTTP_PROXY（未设 HTTPS_PROXY/ALL_PROXY，WSS 无法走代理）".to_string()
    } else if lower.contains("no fallback proxy") {
        "直连超时且未检测到可用系统代理".to_string()
    } else if lower.contains("proxy") && lower.contains("timed out") {
        "代理连接超时，正在切换节点重试".to_string()
    } else if lower.contains("proxy") {
        "代理通道握手失败，正在自动重试".to_string()
    } else if lower.contains("timed out") {
        "行情节点连接超时，正在切换备用节点".to_string()
    } else if lower.contains("handshake") || lower.contains("302") || lower.contains("403") {
        "节点握手受限，正在切换备用节点".to_string()
    } else {
        format!("{stream_label}连接中断，正在自动重连")
    }
}

pub fn sanitize_ws_error(raw_err: &str) -> String {
    sanitize_ws_error_with_context(raw_err, "强平实时流")
}

#[derive(Debug, Clone, PartialEq)]
pub enum FuturesWsEvent {
    Kline {
        symbol: String,
        interval: String,
        bar: KlineBar,
    },
    Depth(OrderBookSnapshot),
    Trade(PublicTradeTick),
    MarkPrice(FuturesMarkPriceUpdate),
}

pub fn build_futures_market_ws_urls(symbol: &str, interval: &str) -> Vec<String> {
    let sym_lower = symbol.trim().to_ascii_lowercase();
    let int_trim = interval.trim();
    DEFAULT_FSTREAM_WS_BASES
        .iter()
        .map(|base| {
            format!(
                "{base}/market/stream?streams={sym_lower}@kline_{int_trim}/{sym_lower}@aggTrade/{sym_lower}@trade/{sym_lower}@markPrice@1s"
            )
        })
        .collect()
}

pub fn build_futures_public_ws_urls(symbol: &str) -> Vec<String> {
    let sym_lower = symbol.trim().to_ascii_lowercase();
    DEFAULT_FSTREAM_WS_BASES
        .iter()
        .map(|base| format!("{base}/public/stream?streams={sym_lower}@depth20@100ms"))
        .collect()
}

pub fn parse_futures_market_ws_frame(raw: &str) -> Option<FuturesWsEvent> {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(raw) else {
        return None;
    };
    let stream_name = root.get("stream").and_then(|v| v.as_str()).unwrap_or("");
    let data = root.get("data").unwrap_or(&root);
    let event_type = data.get("e").and_then(|v| v.as_str()).unwrap_or("");

    match event_type {
        "kline" => {
            let k = data.get("k")?;
            let symbol = k
                .get("s")
                .or_else(|| data.get("s"))
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty())?;
            let interval = k
                .get("i")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_string();
            let open_time_ms = parse_i64_val(k.get("t"))?;
            let close_time_ms = parse_i64_val(k.get("T")).unwrap_or(open_time_ms);
            let open = parse_f64_val(k.get("o")).filter(|&v| v > 0.0)?;
            let high = parse_f64_val(k.get("h")).filter(|&v| v > 0.0)?;
            let low = parse_f64_val(k.get("l")).filter(|&v| v > 0.0)?;
            let close = parse_f64_val(k.get("c")).filter(|&v| v > 0.0)?;
            let volume = parse_f64_val(k.get("v")).unwrap_or(0.0);
            let quote_volume = parse_f64_val(k.get("q")).unwrap_or(0.0);
            let is_closed = k.get("x").and_then(|v| v.as_bool()).unwrap_or(false);
            Some(FuturesWsEvent::Kline {
                symbol,
                interval,
                bar: KlineBar {
                    open_time_ms,
                    open,
                    high,
                    low,
                    close,
                    volume,
                    close_time_ms,
                    quote_volume,
                    is_closed,
                },
            })
        }
        "depthUpdate" | "" if data.get("b").is_some() || data.get("bids").is_some() => {
            let symbol = data
                .get("s")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    stream_name
                        .split('@')
                        .next()
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_ascii_uppercase())
                })?;
            let asks = parse_depth_levels(
                data.get("a")
                    .or_else(|| data.get("asks"))
                    .and_then(|v| v.as_array()),
                20,
            );
            let bids = parse_depth_levels(
                data.get("b")
                    .or_else(|| data.get("bids"))
                    .and_then(|v| v.as_array()),
                20,
            );
            if asks.is_empty() && bids.is_empty() {
                return None;
            }
            let updated_at_ms = parse_i64_val(data.get("T"))
                .or_else(|| parse_i64_val(data.get("E")))
                .unwrap_or(0);
            Some(FuturesWsEvent::Depth(OrderBookSnapshot {
                symbol,
                asks,
                bids,
                updated_at_ms,
            }))
        }
        "aggTrade" | "trade" => {
            let symbol = data
                .get("s")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty())?;
            let price = parse_f64_val(data.get("p")).filter(|&v| v > 0.0)?;
            let qty = parse_f64_val(data.get("q")).filter(|&v| v > 0.0)?;
            let id = parse_i64_val(data.get("a"))
                .or_else(|| parse_i64_val(data.get("t")))
                .unwrap_or(0);
            let is_buyer_maker = data.get("m").and_then(|v| v.as_bool()).unwrap_or(false);
            let timestamp_ms = parse_i64_val(data.get("T"))
                .or_else(|| parse_i64_val(data.get("E")))
                .unwrap_or(0);
            Some(FuturesWsEvent::Trade(PublicTradeTick {
                id,
                symbol,
                price,
                qty,
                is_buyer_maker,
                timestamp_ms,
            }))
        }
        "markPriceUpdate" => {
            let symbol = data
                .get("s")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty())?;
            let mark_price = parse_f64_val(data.get("p")).filter(|&v| v > 0.0)?;
            let index_price = parse_f64_val(data.get("i"))
                .filter(|&v| v > 0.0)
                .unwrap_or(mark_price);
            let funding_rate_pct = parse_f64_val(data.get("r"))
                .map(|v| v * 100.0)
                .filter(|v| v.is_finite());
            let next_funding_time_ms = parse_i64_val(data.get("T")).unwrap_or(0);
            let event_time_ms = parse_i64_val(data.get("E")).unwrap_or(0);
            Some(FuturesWsEvent::MarkPrice(FuturesMarkPriceUpdate {
                symbol,
                mark_price,
                index_price,
                funding_rate_pct,
                next_funding_time_ms,
                event_time_ms,
            }))
        }
        _ => None,
    }
}

async fn send_ws_pong<S, E>(
    ws_stream: &mut S,
    payload: tokio_tungstenite::tungstenite::Bytes,
    write_timeout: Duration,
) -> bool
where
    S: futures_util::Sink<Message, Error = E> + Unpin,
{
    matches!(
        tokio::time::timeout(write_timeout, ws_stream.send(Message::Pong(payload))).await,
        Ok(Ok(()))
    )
}

async fn send_ws_ping<S, E>(ws_stream: &mut S, write_timeout: Duration) -> bool
where
    S: futures_util::Sink<Message, Error = E> + Unpin,
{
    matches!(
        tokio::time::timeout(
            write_timeout,
            ws_stream.send(Message::Ping(Default::default()))
        )
        .await,
        Ok(Ok(()))
    )
}

pub fn spawn_futures_market_ws_stream(
    ws_urls: Vec<String>,
    proxy_mode: ProxyMode,
    tx: mpsc::Sender<FuturesWsEvent>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    spawn_futures_market_ws_stream_with_idle_and_status(
        ws_urls,
        proxy_mode,
        DEFAULT_WS_IDLE_ROTATE,
        tx,
        None,
        cancel,
    )
}

pub fn spawn_futures_market_ws_stream_with_status(
    ws_urls: Vec<String>,
    proxy_mode: ProxyMode,
    tx: mpsc::Sender<FuturesWsEvent>,
    status_tx: Option<watch::Sender<FuturesWsStatus>>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    spawn_futures_market_ws_stream_with_idle_and_status(
        ws_urls,
        proxy_mode,
        DEFAULT_WS_IDLE_ROTATE,
        tx,
        status_tx,
        cancel,
    )
}

fn update_futures_status_if_active(
    status_tx: Option<&watch::Sender<FuturesWsStatus>>,
    cancel: &CancellationToken,
    f: impl FnOnce(&mut FuturesWsStatus),
) {
    if cancel.is_cancelled() {
        return;
    }
    if let Some(tx) = status_tx {
        tx.send_modify(f);
    }
}

fn forward_futures_ws_event(
    ev: FuturesWsEvent,
    tx: &mpsc::Sender<FuturesWsEvent>,
    status_tx: Option<&watch::Sender<FuturesWsStatus>>,
    cancel: &CancellationToken,
    last_drop_log: &mut Option<Instant>,
    last_resync_bump: &mut Option<Instant>,
) -> bool {
    let needs_resync = matches!(ev, FuturesWsEvent::Kline { .. } | FuturesWsEvent::Depth(_));
    match tx.try_send(ev) {
        Ok(()) => true,
        Err(mpsc::error::TrySendError::Full(_)) => {
            let log_due = last_drop_log.is_none_or(|t| t.elapsed() >= Duration::from_secs(5));
            if log_due {
                *last_drop_log = Some(Instant::now());
                eprintln!(
                    "[bcm-binance] futures market WS channel full, dropping frame (needs_resync={needs_resync})"
                );
            }
            let resync_due = needs_resync
                && last_resync_bump.is_none_or(|t| t.elapsed() >= Duration::from_secs(1));
            if resync_due {
                *last_resync_bump = Some(Instant::now());
            }
            // Only wake status watchers at most once per second (or on resync trigger) to avoid
            // saturating the status channel / IPC during a burst of dropped frames.
            if resync_due || log_due {
                update_futures_status_if_active(status_tx, cancel, |st| {
                    st.dropped_frames = st.dropped_frames.saturating_add(1);
                    if resync_due {
                        st.resync_seq = st.resync_seq.saturating_add(1);
                    }
                });
            } else if let Some(tx_st) = status_tx {
                if !cancel.is_cancelled() {
                    tx_st.send_modify(|st| {
                        st.dropped_frames = st.dropped_frames.saturating_add(1);
                    });
                }
            }
            true
        }
        Err(mpsc::error::TrySendError::Closed(_)) => false,
    }
}

pub fn spawn_futures_market_ws_stream_with_idle_and_status(
    ws_urls: Vec<String>,
    proxy_mode: ProxyMode,
    idle_rotate: Duration,
    tx: mpsc::Sender<FuturesWsEvent>,
    status_tx: Option<watch::Sender<FuturesWsStatus>>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    ensure_rustls_provider();
    tokio::spawn(async move {
        if ws_urls.is_empty() {
            return;
        }
        let mut idx = 0usize;
        let mut backoff_ms = 500u64;
        let idle_rotate = idle_rotate.max(Duration::from_millis(50));
        let ping_interval = (idle_rotate / 2).max(Duration::from_millis(25));
        let pong_timeout = (ping_interval / 2)
            .max(Duration::from_millis(25))
            .min(Duration::from_secs(5));
        let ping_write_timeout = Duration::from_secs(2).min(idle_rotate);
        let mut had_disconnected = false;
        let sticky_proxy = WsProxyStickyState::new();
        let mut last_drop_log: Option<Instant> = None;
        let mut last_resync_bump: Option<Instant> = None;

        while !cancel.is_cancelled() {
            let target_url = &ws_urls[idx % ws_urls.len()];
            let endpoint_label = sanitize_ws_endpoint_label(target_url);
            idx = idx.wrapping_add(1);

            let connect_res = tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                res = connect_ws_with_optional_proxy_state(target_url, &proxy_mode, &sticky_proxy) => res,
            };

            match connect_res {
                Ok((mut ws_stream, via_proxy)) => {
                    if cancel.is_cancelled() {
                        break;
                    }
                    let conn_ms = now_epoch_ms();
                    let connected_at_instant = tokio::time::Instant::now();
                    let mut received_any_frame = false;
                    let mut received_valid_pong = false;
                    let mut pong_deadline: Option<tokio::time::Instant> = None;
                    update_futures_status_if_active(status_tx.as_ref(), &cancel, |st| {
                        st.connected = true;
                        st.reconnecting = false;
                        st.using_proxy = via_proxy;
                        st.active_endpoint = endpoint_label.clone();
                        st.last_error = None;
                        st.connected_at_ms = Some(conn_ms);
                        if had_disconnected {
                            st.reconnect_count = st.reconnect_count.saturating_add(1);
                        }
                    });
                    let idle_sleep = tokio::time::sleep(idle_rotate);
                    let ping_sleep = tokio::time::sleep(ping_interval);
                    tokio::pin!(idle_sleep);
                    tokio::pin!(ping_sleep);
                    loop {
                        let next_msg = tokio::select! {
                            biased;
                            _ = cancel.cancelled() => return,
                            _ = &mut idle_sleep => {
                                had_disconnected = true;
                                update_futures_status_if_active(status_tx.as_ref(), &cancel, |st| {
                                    st.connected = false;
                                    st.reconnecting = true;
                                    st.last_error = Some("当前节点长时间无数据响应，正在切换备用节点".to_string());
                                });
                                break;
                            }
                            _ = async {
                                match pong_deadline {
                                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                                    None => std::future::pending::<()>().await,
                                }
                            } => {
                                had_disconnected = true;
                                update_futures_status_if_active(status_tx.as_ref(), &cancel, |st| {
                                    st.connected = false;
                                    st.reconnecting = true;
                                    st.last_error = Some("节点心跳 Pong 响应超时，正在自动重连".to_string());
                                });
                                break;
                            }
                            _ = &mut ping_sleep => {
                                let ping_ok = tokio::select! {
                                    biased;
                                    _ = cancel.cancelled() => return,
                                    ok = send_ws_ping(&mut ws_stream, ping_write_timeout) => ok,
                                };
                                if !ping_ok {
                                    had_disconnected = true;
                                    update_futures_status_if_active(status_tx.as_ref(), &cancel, |st| {
                                        st.connected = false;
                                        st.reconnecting = true;
                                        st.last_error = Some("心跳发送失败，正在自动重连".to_string());
                                    });
                                    break;
                                }
                                let now = tokio::time::Instant::now();
                                if pong_deadline.is_none() {
                                    pong_deadline = Some(now + pong_timeout);
                                }
                                ping_sleep.as_mut().reset(now + ping_interval);
                                continue;
                            }
                            msg = ws_stream.next() => msg,
                        };
                        match next_msg {
                            Some(Ok(Message::Text(txt))) => {
                                if let Some(ev) = parse_futures_market_ws_frame(&txt) {
                                    received_any_frame = true;
                                    pong_deadline = None;
                                    let now = tokio::time::Instant::now();
                                    idle_sleep.as_mut().reset(now + idle_rotate);
                                    ping_sleep.as_mut().reset(now + ping_interval);
                                    let now_ms = now_epoch_ms();
                                    update_futures_status_if_active(status_tx.as_ref(), &cancel, |st| {
                                        st.last_frame_at_ms = Some(now_ms);
                                    });
                                    if !forward_futures_ws_event(
                                        ev,
                                        &tx,
                                        status_tx.as_ref(),
                                        &cancel,
                                        &mut last_drop_log,
                                        &mut last_resync_bump,
                                    ) {
                                        return;
                                    }
                                }
                            }
                            Some(Ok(Message::Binary(bin))) => {
                                if let Ok(txt) = std::str::from_utf8(&bin) {
                                    if let Some(ev) = parse_futures_market_ws_frame(txt) {
                                        received_any_frame = true;
                                        pong_deadline = None;
                                        let now = tokio::time::Instant::now();
                                        idle_sleep.as_mut().reset(now + idle_rotate);
                                        ping_sleep.as_mut().reset(now + ping_interval);
                                        let now_ms = now_epoch_ms();
                                        update_futures_status_if_active(status_tx.as_ref(), &cancel, |st| {
                                            st.last_frame_at_ms = Some(now_ms);
                                        });
                                        if !forward_futures_ws_event(
                                            ev,
                                            &tx,
                                            status_tx.as_ref(),
                                            &cancel,
                                            &mut last_drop_log,
                                            &mut last_resync_bump,
                                        ) {
                                            return;
                                        }
                                    }
                                }
                            }
                            Some(Ok(Message::Ping(payload))) => {
                                pong_deadline = None;
                                let now = tokio::time::Instant::now();
                                ping_sleep.as_mut().reset(now + ping_interval);
                                let ok = tokio::select! {
                                    biased;
                                    _ = cancel.cancelled() => return,
                                    res = send_ws_pong(&mut ws_stream, payload, ping_write_timeout) => res,
                                };
                                if !ok {
                                    had_disconnected = true;
                                    update_futures_status_if_active(status_tx.as_ref(), &cancel, |st| {
                                        st.connected = false;
                                        st.reconnecting = true;
                                    });
                                    break;
                                }
                            }
                            Some(Ok(Message::Pong(_))) => {
                                // Control-plane pong proves socket liveness, not business data flow on 1s/100ms feeds.
                                received_valid_pong = true;
                                pong_deadline = None;
                                let now = tokio::time::Instant::now();
                                ping_sleep.as_mut().reset(now + ping_interval);
                            }
                            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => {
                                had_disconnected = true;
                                update_futures_status_if_active(status_tx.as_ref(), &cancel, |st| {
                                    st.connected = false;
                                    st.reconnecting = true;
                                });
                                break;
                            }
                            _ => {}
                        }
                    }
                    let session_elapsed = connected_at_instant.elapsed();
                    let cooldown = if (received_any_frame || received_valid_pong)
                        && session_elapsed >= SHORT_WS_SESSION_THRESHOLD
                    {
                        backoff_ms = 500;
                        jittered_ws_backoff_duration(HEALTHY_WS_RECONNECT_MIN_DELAY_MS)
                    } else {
                        let d = jittered_ws_backoff_duration(backoff_ms);
                        backoff_ms = (backoff_ms * 2).min(10_000);
                        d
                    };
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => break,
                        _ = tokio::time::sleep(cooldown) => {}
                    }
                }
                Err(err) => {
                    had_disconnected = true;
                    update_futures_status_if_active(status_tx.as_ref(), &cancel, |st| {
                        st.connected = false;
                        st.reconnecting = true;
                        st.last_error = Some(sanitize_ws_error_with_context(&err, "合约行情流"));
                    });
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => break,
                        _ = tokio::time::sleep(jittered_ws_backoff_duration(backoff_ms)) => {}
                    }
                    backoff_ms = (backoff_ms * 2).min(10_000);
                }
            }
        }
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum AnomalyWsEvent {
    Liquidation(LiquidationOrderTick),
    WhaleAggTrade(AggTradeSample),
}

pub fn parse_anomaly_ws_frame(raw: &str, min_whale_usdt: f64) -> Option<AnomalyWsEvent> {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(raw) else {
        return None;
    };
    let data = root.get("data").unwrap_or(&root);
    let event_type = data.get("e").and_then(|v| v.as_str())?;

    match event_type {
        "forceOrder" => {
            let ord = data.get("o")?;
            let symbol = ord
                .get("s")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_ascii_uppercase();
            let side = ord
                .get("S")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_ascii_uppercase();
            let status = ord
                .get("X")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .map(str::to_ascii_uppercase);
            if matches!(
                status.as_deref(),
                Some("NEW" | "CANCELED" | "CANCELLED" | "EXPIRED" | "REJECTED" | "EXPIRED_IN_MATCH")
            ) {
                return None;
            }
            // Prefer last filled qty ("l"); fall back to accumulated filled qty ("z"),
            // and allow "q" only when synthetic/legacy FILLED fixtures omit both "l" and "z".
            let has_l = !matches!(ord.get("l"), None | Some(serde_json::Value::Null));
            let has_z = !matches!(ord.get("z"), None | Some(serde_json::Value::Null));
            let qty = if has_l {
                parse_f64_val(ord.get("l")).filter(|&q| q > 0.0)?
            } else if has_z {
                parse_f64_val(ord.get("z")).filter(|&q| q > 0.0)?
            } else if status.as_deref() == Some("FILLED") {
                parse_f64_val(ord.get("q")).filter(|&q| q > 0.0)?
            } else {
                return None;
            };
            let price = parse_f64_val(ord.get("ap"))
                .filter(|&p| p > 0.0)
                .or_else(|| parse_f64_val(ord.get("p")).filter(|&p| p > 0.0))?;
            let timestamp_ms = parse_i64_val(ord.get("T"))
                .or_else(|| parse_i64_val(data.get("E")))
                .unwrap_or(0);
            let notional_usdt = compute_futures_notional_usdt(&symbol, price, qty);
            if !notional_usdt.is_finite() || notional_usdt <= 0.0 {
                return None;
            }
            Some(AnomalyWsEvent::Liquidation(LiquidationOrderTick {
                symbol,
                side,
                price,
                qty,
                notional_usdt,
                timestamp_ms,
            }))
        }
        "aggTrade" => {
            let symbol = data
                .get("s")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_ascii_uppercase();
            let price = parse_f64_val(data.get("p")).filter(|&p| p > 0.0)?;
            let qty = parse_f64_val(data.get("q")).filter(|&q| q > 0.0)?;
            let notional = compute_futures_notional_usdt(&symbol, price, qty);
            if !notional.is_finite() || notional < min_whale_usdt.max(1.0) {
                return None;
            }
            let is_buyer_maker = data.get("m").and_then(|v| v.as_bool()).unwrap_or(false);
            let timestamp_ms = parse_i64_val(data.get("T"))
                .or_else(|| parse_i64_val(data.get("E")))
                .unwrap_or(0);
            Some(AnomalyWsEvent::WhaleAggTrade(AggTradeSample {
                symbol,
                price,
                qty,
                is_buyer_maker,
                timestamp_ms,
            }))
        }
        _ => None,
    }
}

pub fn spawn_anomaly_ws_stream(
    ws_urls: Vec<String>,
    proxy_mode: ProxyMode,
    min_whale_usdt: f64,
    tx: mpsc::Sender<AnomalyWsEvent>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    spawn_anomaly_ws_stream_with_idle_timeout_and_status(
        ws_urls,
        proxy_mode,
        min_whale_usdt,
        DEFAULT_WS_IDLE_ROTATE,
        tx,
        None,
        cancel,
    )
}

pub fn spawn_anomaly_ws_stream_with_status(
    ws_urls: Vec<String>,
    proxy_mode: ProxyMode,
    min_whale_usdt: f64,
    tx: mpsc::Sender<AnomalyWsEvent>,
    status_tx: watch::Sender<AnomalyWsStatus>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    spawn_anomaly_ws_stream_with_idle_timeout_and_status(
        ws_urls,
        proxy_mode,
        min_whale_usdt,
        DEFAULT_WS_IDLE_ROTATE,
        tx,
        Some(status_tx),
        cancel,
    )
}

pub fn spawn_anomaly_ws_stream_with_idle_timeout(
    ws_urls: Vec<String>,
    proxy_mode: ProxyMode,
    min_whale_usdt: f64,
    idle_rotate: Duration,
    tx: mpsc::Sender<AnomalyWsEvent>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    spawn_anomaly_ws_stream_with_idle_timeout_and_status(
        ws_urls,
        proxy_mode,
        min_whale_usdt,
        idle_rotate,
        tx,
        None,
        cancel,
    )
}

fn update_status_if_active(
    status_tx: Option<&watch::Sender<AnomalyWsStatus>>,
    cancel: &CancellationToken,
    f: impl FnOnce(&mut AnomalyWsStatus),
) {
    if cancel.is_cancelled() {
        return;
    }
    if let Some(tx) = status_tx {
        tx.send_modify(f);
    }
}

enum AnomalyPayloadOutcome {
    Closed,
    ParsedEvent,
    IgnoredFrame,
}

async fn process_anomaly_payload(
    raw: &str,
    min_whale_usdt: f64,
    tx: &mpsc::Sender<AnomalyWsEvent>,
    status_tx: Option<&watch::Sender<AnomalyWsStatus>>,
    cancel: &CancellationToken,
) -> AnomalyPayloadOutcome {
    let parsed = parse_anomaly_ws_frame(raw, min_whale_usdt);
    let is_valid_event = parsed.is_some();
    let is_liq = matches!(parsed, Some(AnomalyWsEvent::Liquidation(_)));
    let now_ms = now_epoch_ms();
    update_status_if_active(status_tx, cancel, |st| {
        st.total_frames = st.total_frames.saturating_add(1);
        st.last_frame_at_ms = Some(now_ms);
    });
    if let Some(ev) = parsed {
        match tx.try_send(ev) {
            Ok(()) => {
                if is_liq {
                    update_status_if_active(status_tx, cancel, |st| {
                        st.total_liq_events = st.total_liq_events.saturating_add(1);
                        st.last_liq_at_ms = Some(now_ms);
                    });
                }
            }
            Err(mpsc::error::TrySendError::Full(_)) => {
                eprintln!("[bcm-binance] anomaly WS channel full, dropping parsed event");
                update_status_if_active(status_tx, cancel, |st| {
                    st.dropped_events = st.dropped_events.saturating_add(1);
                });
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                update_status_if_active(status_tx, cancel, |st| {
                    st.connected = false;
                    st.last_error = Some("强平实时流接收通道已关闭".to_string());
                });
                return AnomalyPayloadOutcome::Closed;
            }
        }
    }
    if is_valid_event {
        AnomalyPayloadOutcome::ParsedEvent
    } else {
        AnomalyPayloadOutcome::IgnoredFrame
    }
}

pub fn spawn_anomaly_ws_stream_with_idle_timeout_and_status(
    ws_urls: Vec<String>,
    proxy_mode: ProxyMode,
    min_whale_usdt: f64,
    idle_rotate: Duration,
    tx: mpsc::Sender<AnomalyWsEvent>,
    status_tx: Option<watch::Sender<AnomalyWsStatus>>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    ensure_rustls_provider();
    tokio::spawn(async move {
        if ws_urls.is_empty() {
            update_status_if_active(status_tx.as_ref(), &cancel, |st| {
                st.connected = false;
                st.last_error = Some("未配置强平实时流节点".to_string());
            });
            return;
        }
        let mut idx = 0usize;
        let mut backoff_ms = 500u64;
        let idle_rotate = idle_rotate.max(Duration::from_millis(50));
        let ping_interval = (idle_rotate / 2).max(Duration::from_millis(25));
        let pong_timeout = (ping_interval / 2)
            .max(Duration::from_millis(25))
            .min(Duration::from_secs(5));
        let ping_write_timeout = Duration::from_secs(2).min(idle_rotate);
        let sticky_proxy = WsProxyStickyState::new();

        while !cancel.is_cancelled() {
            let target_url = &ws_urls[idx % ws_urls.len()];
            let endpoint_label = sanitize_ws_endpoint_label(target_url);
            idx = idx.wrapping_add(1);

            let connect_res = tokio::select! {
                _ = cancel.cancelled() => break,
                res = connect_ws_with_optional_proxy_state(target_url, &proxy_mode, &sticky_proxy) => res,
            };

            match connect_res {
                Ok((mut ws_stream, via_proxy)) => {
                    if cancel.is_cancelled() {
                        break;
                    }
                    let conn_ms = now_epoch_ms();
                    let connected_at_instant = tokio::time::Instant::now();
                    let mut received_any_frame = false;
                    let mut received_valid_pong = false;
                    let mut pong_deadline: Option<tokio::time::Instant> = None;
                    update_status_if_active(status_tx.as_ref(), &cancel, |st| {
                        st.connected = true;
                        st.active_endpoint = endpoint_label.clone();
                        st.using_proxy = via_proxy;
                        st.last_error = None;
                        st.connected_at_ms = Some(conn_ms);
                    });
                    let idle_sleep = tokio::time::sleep(idle_rotate);
                    let ping_sleep = tokio::time::sleep(ping_interval);
                    tokio::pin!(idle_sleep);
                    tokio::pin!(ping_sleep);
                    loop {
                        let next_msg = tokio::select! {
                            biased;
                            _ = cancel.cancelled() => return,
                            _ = &mut idle_sleep => {
                                update_status_if_active(status_tx.as_ref(), &cancel, |st| {
                                    st.connected = false;
                                    st.last_error = Some("当前节点长时间无数据响应，正在自动切换备用节点".to_string());
                                });
                                break;
                            }
                            _ = async {
                                match pong_deadline {
                                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                                    None => std::future::pending::<()>().await,
                                }
                            } => {
                                update_status_if_active(status_tx.as_ref(), &cancel, |st| {
                                    st.connected = false;
                                    st.last_error = Some("节点心跳 Pong 响应超时，正在自动重连".to_string());
                                });
                                break;
                            }
                            _ = &mut ping_sleep => {
                                let ping_res = tokio::select! {
                                    biased;
                                    _ = cancel.cancelled() => return,
                                    res = tokio::time::timeout(
                                        ping_write_timeout,
                                        ws_stream.send(Message::Ping(Default::default())),
                                    ) => res,
                                };
                                if !matches!(ping_res, Ok(Ok(()))) {
                                    update_status_if_active(status_tx.as_ref(), &cancel, |st| {
                                        st.connected = false;
                                        st.last_error = Some("心跳发送失败，正在自动重连".to_string());
                                    });
                                    break;
                                }
                                let now = tokio::time::Instant::now();
                                if pong_deadline.is_none() {
                                    pong_deadline = Some(now + pong_timeout);
                                }
                                ping_sleep.as_mut().reset(now + ping_interval);
                                continue;
                            }
                            msg = ws_stream.next() => msg,
                        };
                        match next_msg {
                            Some(Ok(Message::Text(txt))) => {
                                match process_anomaly_payload(
                                    &txt,
                                    min_whale_usdt,
                                    &tx,
                                    status_tx.as_ref(),
                                    &cancel,
                                )
                                .await
                                {
                                    AnomalyPayloadOutcome::Closed => return,
                                    AnomalyPayloadOutcome::ParsedEvent => {
                                        received_any_frame = true;
                                        pong_deadline = None;
                                        let now = tokio::time::Instant::now();
                                        idle_sleep.as_mut().reset(now + idle_rotate);
                                        ping_sleep.as_mut().reset(now + ping_interval);
                                    }
                                    AnomalyPayloadOutcome::IgnoredFrame => {
                                        // Only advance idle/ping keepalive if JSON parses as a real Binance stream object.
                                        if serde_json::from_str::<serde_json::Value>(&txt)
                                            .ok()
                                            .and_then(|v| v.get("data").or(Some(&v)).and_then(|d| d.get("e")).and_then(|e| e.as_str()).map(|_| ()))
                                            .is_some()
                                        {
                                            pong_deadline = None;
                                            let now = tokio::time::Instant::now();
                                            idle_sleep.as_mut().reset(now + idle_rotate);
                                            ping_sleep.as_mut().reset(now + ping_interval);
                                        }
                                    }
                                }
                            }
                            Some(Ok(Message::Binary(bin))) => {
                                if let Ok(txt) = std::str::from_utf8(&bin) {
                                    match process_anomaly_payload(
                                        txt,
                                        min_whale_usdt,
                                        &tx,
                                        status_tx.as_ref(),
                                        &cancel,
                                    )
                                    .await
                                    {
                                        AnomalyPayloadOutcome::Closed => return,
                                        AnomalyPayloadOutcome::ParsedEvent => {
                                            received_any_frame = true;
                                            pong_deadline = None;
                                            let now = tokio::time::Instant::now();
                                            idle_sleep.as_mut().reset(now + idle_rotate);
                                            ping_sleep.as_mut().reset(now + ping_interval);
                                        }
                                        AnomalyPayloadOutcome::IgnoredFrame => {
                                            if serde_json::from_str::<serde_json::Value>(txt)
                                                .ok()
                                                .and_then(|v| v.get("data").or(Some(&v)).and_then(|d| d.get("e")).and_then(|e| e.as_str()).map(|_| ()))
                                                .is_some()
                                            {
                                                pong_deadline = None;
                                                let now = tokio::time::Instant::now();
                                                idle_sleep.as_mut().reset(now + idle_rotate);
                                                ping_sleep.as_mut().reset(now + ping_interval);
                                            }
                                        }
                                    }
                                }
                            }
                            Some(Ok(Message::Ping(payload))) => {
                                pong_deadline = None;
                                let now = tokio::time::Instant::now();
                                idle_sleep.as_mut().reset(now + idle_rotate);
                                ping_sleep.as_mut().reset(now + ping_interval);
                                let pong_ok = tokio::select! {
                                    biased;
                                    _ = cancel.cancelled() => return,
                                    ok = send_ws_pong(&mut ws_stream, payload, ping_write_timeout) => ok,
                                };
                                if !pong_ok {
                                    update_status_if_active(status_tx.as_ref(), &cancel, |st| {
                                        st.connected = false;
                                        st.last_error = Some("节点心跳响应超时，正在自动重连".to_string());
                                    });
                                    break;
                                }
                            }
                            Some(Ok(Message::Pong(_))) => {
                                received_valid_pong = true;
                                pong_deadline = None;
                                let now = tokio::time::Instant::now();
                                idle_sleep.as_mut().reset(now + idle_rotate);
                                ping_sleep.as_mut().reset(now + ping_interval);
                            }
                            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => {
                                update_status_if_active(status_tx.as_ref(), &cancel, |st| {
                                    st.connected = false;
                                    st.last_error = Some("强平实时流连接断开，正在切换节点重连".to_string());
                                });
                                break;
                            }
                            _ => {}
                        }
                    }
                    let session_elapsed = connected_at_instant.elapsed();
                    let cooldown = if (received_any_frame || received_valid_pong)
                        && session_elapsed >= SHORT_WS_SESSION_THRESHOLD
                    {
                        backoff_ms = 500;
                        jittered_ws_backoff_duration(HEALTHY_WS_RECONNECT_MIN_DELAY_MS)
                    } else {
                        let d = jittered_ws_backoff_duration(backoff_ms);
                        backoff_ms = (backoff_ms * 2).min(10_000);
                        d
                    };
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => break,
                        _ = tokio::time::sleep(cooldown) => {}
                    }
                }
                Err(err) => {
                    let clean_err = sanitize_ws_error_with_context(&err, "强平实时流");
                    update_status_if_active(status_tx.as_ref(), &cancel, |st| {
                        st.connected = false;
                        st.active_endpoint = endpoint_label;
                        st.last_error = Some(clean_err);
                    });
                    tokio::select! {
                        _ = cancel.cancelled() => break,
                        _ = tokio::time::sleep(jittered_ws_backoff_duration(backoff_ms)) => {}
                    }
                    backoff_ms = (backoff_ms * 2).min(10_000);
                }
            }
        }
    })
}

pub fn parse_mini_ticker_frame(raw_json: &str) -> Vec<TickerTick> {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(raw_json) else {
        return Vec::new();
    };

    let arr = if let Some(items) = root.as_array() {
        items
    } else if let Some(items) = root.get("data").and_then(|d| d.as_array()) {
        items
    } else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(symbol) = item
            .get("s")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_uppercase)
        else {
            continue;
        };
        let Some(last_price) = parse_f64_val(item.get("c")).filter(|&v| v > 0.0) else {
            continue;
        };
        let Some(open_price) = parse_f64_val(item.get("o")).filter(|&v| v >= 0.0) else {
            continue;
        };
        let Some(high_price) = parse_f64_val(item.get("h")).filter(|&v| v >= 0.0) else {
            continue;
        };
        let Some(low_price) = parse_f64_val(item.get("l")).filter(|&v| v >= 0.0) else {
            continue;
        };
        let Some(quote_volume) = parse_f64_val(item.get("q")).filter(|&v| v >= 0.0) else {
            continue;
        };
        let event_time_ms = parse_i64_val(item.get("E")).unwrap_or(0);

        out.push(TickerTick {
            symbol,
            last_price,
            open_price,
            high_price,
            low_price,
            quote_volume,
            event_time_ms,
        });
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ProxyScheme {
    Http,
    Https,
    Socks5,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProxySpec {
    scheme: ProxyScheme,
    host: String,
    port: u16,
    username: Option<zeroize::Zeroizing<String>>,
    password: Option<zeroize::Zeroizing<String>>,
}

enum WsUnderlyingStream {
    Tcp(TcpStream),
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl AsyncRead for WsUnderlyingStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(s) => Pin::new(s).poll_read(cx, buf),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for WsUnderlyingStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Self::Tcp(s) => Pin::new(s).poll_write(cx, buf),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(s) => Pin::new(s).poll_flush(cx),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(s) => Pin::new(s).poll_shutdown(cx),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

fn percent_decode_str(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(val) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(val);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn format_host_port(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn parse_proxy_url_spec(proxy_url: &str) -> Result<ProxySpec, String> {
    let trimmed = proxy_url.trim();
    if trimmed.is_empty() {
        return Err("proxy url is empty".to_string());
    }
    if bcm_core::url_has_redacted_userinfo(trimmed) {
        return Err("proxy credentials are redacted".to_string());
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| "invalid proxy url".to_string())?;
    let has_userinfo = !parsed.username().is_empty() || parsed.password().is_some();
    bcm_core::validate_proxy_url_security(parsed.scheme(), parsed.host_str(), has_userinfo)?;
    let scheme = match parsed.scheme().to_ascii_lowercase().as_str() {
        "http" => ProxyScheme::Http,
        "https" => ProxyScheme::Https,
        "socks5" | "socks5h" => ProxyScheme::Socks5,
        other => return Err(format!("unsupported proxy scheme: {other}")),
    };
    let host = parsed
        .host_str()
        .map(|h| h.trim_start_matches('[').trim_end_matches(']').to_string())
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "proxy url missing host".to_string())?;
    if !crate::endpoints::has_explicit_valid_proxy_port(trimmed) {
        return Err("proxy url missing explicit port".to_string());
    }
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| "proxy url missing explicit port".to_string())?;
    let (username, password) = if !parsed.username().is_empty() || parsed.password().is_some() {
        (
            Some(zeroize::Zeroizing::new(percent_decode_str(parsed.username()))),
            Some(zeroize::Zeroizing::new(
                percent_decode_str(parsed.password().unwrap_or("")),
            )),
        )
    } else {
        (None, None)
    };
    Ok(ProxySpec {
        scheme,
        host,
        port,
        username,
        password,
    })
}

fn parse_ws_target_host_port(ws_url: &str) -> Option<(String, u16)> {
    let parsed = url::Url::parse(ws_url.trim()).ok()?;
    let default_port = match parsed.scheme().to_ascii_lowercase().as_str() {
        "wss" => 443u16,
        "ws" => 80u16,
        _ => return None,
    };
    let host = parsed
        .host_str()
        .map(|h| h.trim_start_matches('[').trim_end_matches(']').to_string())
        .filter(|h| !h.is_empty())?;
    let port = parsed.port().unwrap_or(default_port);
    Some((host, port))
}

async fn read_http_connect_head<S: AsyncRead + Unpin>(stream: &mut S) -> Result<String, String> {
    let mut buf = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    while buf.len() < 4096 {
        let n = stream
            .read(&mut byte)
            .await
            .map_err(|e| format!("proxy read failed: {e}"))?;
        if n == 0 {
            break;
        }
        buf.push(byte[0]);
        if buf.ends_with(b"\r\n\r\n") {
            return Ok(String::from_utf8_lossy(&buf).into_owned());
        }
    }
    Err(format!(
        "proxy CONNECT response headers incomplete or too large: {}",
        String::from_utf8_lossy(&buf)
    ))
}

fn is_http_connect_200(head: &str) -> bool {
    let status_line = head.lines().next().unwrap_or("").trim();
    let mut parts = status_line.split_whitespace();
    let Some(version) = parts.next() else {
        return false;
    };
    let Some(code) = parts.next() else {
        return false;
    };
    (version.eq_ignore_ascii_case("HTTP/1.1") || version.eq_ignore_ascii_case("HTTP/1.0"))
        && code == "200"
}

fn build_ws_root_cert_store<I>(extra_certs: I) -> rustls::RootCertStore
where
    I: IntoIterator<Item = rustls_pki_types::CertificateDer<'static>>,
{
    let mut root_store = rustls::RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let _ = root_store.add_parsable_certificates(extra_certs);
    root_store
}

fn shared_ws_tls_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            ensure_rustls_provider();
            let native = rustls_native_certs::load_native_certs();
            let root_store = build_ws_root_cert_store(native.certs);
            // `ring` compiles purely with MSVC/NDK without requiring external CMake/NASM on Windows/Android.
            #[allow(deprecated)]
            let provider = rustls::crypto::CryptoProvider::get_default()
                .cloned()
                .unwrap_or_else(|| Arc::new(rustls::crypto::ring::default_provider()));
            Arc::new(
                rustls::ClientConfig::builder_with_provider(provider)
                    .with_safe_default_protocol_versions()
                    .expect("ring provider supports safe default TLS protocol versions")
                    .with_root_certificates(root_store)
                    .with_no_client_auth(),
            )
        })
        .clone()
}

async fn connect_ws_via_http_or_https_proxy(
    target_url: &str,
    proxy: &ProxySpec,
) -> Result<WebSocketStream<MaybeTlsStream<WsUnderlyingStream>>, String> {
    let (dst_host, dst_port) = parse_ws_target_host_port(target_url)
        .ok_or_else(|| format!("invalid ws target url: {target_url}"))?;
    let tcp = tokio::time::timeout(
        WS_PROXY_PHASE_TIMEOUT,
        TcpStream::connect((proxy.host.as_str(), proxy.port)),
    )
    .await
    .map_err(|_| "proxy tcp connect timed out".to_string())?
    .map_err(|e| format!("proxy connect failed: {e}"))?;
    configure_ws_tcp_stream(&tcp);

    let mut stream = if proxy.scheme == ProxyScheme::Https {
        let connector = tokio_rustls::TlsConnector::from(shared_ws_tls_config());
        let server_name = rustls_pki_types::ServerName::try_from(proxy.host.clone())
            .map_err(|e| format!("invalid https proxy host: {e}"))?;
        let tls = tokio::time::timeout(WS_PROXY_PHASE_TIMEOUT, connector.connect(server_name, tcp))
            .await
            .map_err(|_| "https proxy TLS handshake timed out".to_string())?
            .map_err(|e| format!("https proxy TLS handshake failed: {e}"))?;
        WsUnderlyingStream::Tls(Box::new(tls))
    } else {
        WsUnderlyingStream::Tcp(tcp)
    };

    let dst_authority = format_host_port(&dst_host, dst_port);
    let mut connect_req = zeroize::Zeroizing::new(format!(
        "CONNECT {dst_authority} HTTP/1.1\r\nHost: {dst_authority}\r\nConnection: keep-alive\r\n"
    ));
    if proxy.username.is_some() || proxy.password.is_some() {
        let creds = zeroize::Zeroizing::new(format!(
            "{}:{}",
            proxy.username.as_deref().map(String::as_str).unwrap_or(""),
            proxy.password.as_deref().map(String::as_str).unwrap_or("")
        ));
        let token = zeroize::Zeroizing::new(encode_base64(creds.as_bytes()));
        connect_req.push_str("Proxy-Authorization: Basic ");
        connect_req.push_str(&token);
        connect_req.push_str("\r\n");
    }
    connect_req.push_str("\r\n");

    tokio::time::timeout(WS_PROXY_PHASE_TIMEOUT, async {
        stream
            .write_all(connect_req.as_bytes())
            .await
            .map_err(|e| format!("proxy write failed: {e}"))?;
        stream
            .flush()
            .await
            .map_err(|e| format!("proxy flush failed: {e}"))
    })
    .await
    .map_err(|_| "proxy CONNECT write timed out".to_string())??;

    let head = tokio::time::timeout(WS_PROXY_PHASE_TIMEOUT, read_http_connect_head(&mut stream))
        .await
        .map_err(|_| "proxy CONNECT response timed out".to_string())??;
    if !is_http_connect_200(&head) {
        return Err(format!("proxy CONNECT rejected: {head}"));
    }

    let (ws, _) = tokio::time::timeout(
        WS_PROXY_PHASE_TIMEOUT,
        tokio_tungstenite::client_async_tls_with_config(
            target_url,
            stream,
            None,
            Some(Connector::Rustls(shared_ws_tls_config())),
        ),
    )
    .await
    .map_err(|_| "ws handshake over proxy timed out".to_string())?
    .map_err(|e| format!("ws handshake over proxy failed: {e}"))?;
    Ok(ws)
}

async fn connect_ws_via_socks5_proxy(
    target_url: &str,
    proxy: &ProxySpec,
) -> Result<WebSocketStream<MaybeTlsStream<WsUnderlyingStream>>, String> {
    let (dst_host, dst_port) = parse_ws_target_host_port(target_url)
        .ok_or_else(|| format!("invalid ws target url: {target_url}"))?;
    let mut tcp = tokio::time::timeout(
        WS_PROXY_PHASE_TIMEOUT,
        TcpStream::connect((proxy.host.as_str(), proxy.port)),
    )
    .await
    .map_err(|_| "socks5 proxy tcp connect timed out".to_string())?
    .map_err(|e| format!("socks5 proxy connect failed: {e}"))?;
    configure_ws_tcp_stream(&tcp);

    let has_creds = proxy.username.is_some() || proxy.password.is_some();
    let greeting_bytes: &[u8] = if has_creds {
        &[0x05, 0x02, 0x00, 0x02]
    } else {
        &[0x05, 0x01, 0x00]
    };
    tokio::time::timeout(WS_PROXY_PHASE_TIMEOUT, tcp.write_all(greeting_bytes))
        .await
        .map_err(|_| "socks5 greeting write timed out".to_string())?
        .map_err(|e| format!("socks5 greeting write failed: {e}"))?;

    let mut greeting_resp = [0u8; 2];
    tokio::time::timeout(WS_PROXY_PHASE_TIMEOUT, tcp.read_exact(&mut greeting_resp))
        .await
        .map_err(|_| "socks5 greeting read timed out".to_string())?
        .map_err(|e| format!("socks5 greeting read failed: {e}"))?;
    if greeting_resp[0] != 0x05 {
        return Err(format!("invalid socks5 greeting version: {}", greeting_resp[0]));
    }
    match greeting_resp[1] {
        0x00 => {}
        0x02 => {
            if !has_creds {
                return Err("socks5 proxy requested auth without credentials".to_string());
            }
            let u_bytes = proxy
                .username
                .as_deref()
                .map(String::as_str)
                .unwrap_or("")
                .as_bytes();
            let p_bytes = proxy
                .password
                .as_deref()
                .map(String::as_str)
                .unwrap_or("")
                .as_bytes();
            if u_bytes.len() > 255 || p_bytes.len() > 255 {
                return Err("socks5 credentials exceed 255 bytes".to_string());
            }
            let mut auth_req =
                zeroize::Zeroizing::new(Vec::with_capacity(3 + u_bytes.len() + p_bytes.len()));
            auth_req.push(0x01);
            auth_req.push(u_bytes.len() as u8);
            auth_req.extend_from_slice(u_bytes);
            auth_req.push(p_bytes.len() as u8);
            auth_req.extend_from_slice(p_bytes);
            tokio::time::timeout(WS_PROXY_PHASE_TIMEOUT, tcp.write_all(&auth_req))
                .await
                .map_err(|_| "socks5 auth write timed out".to_string())?
                .map_err(|e| format!("socks5 auth write failed: {e}"))?;

            let mut auth_resp = [0u8; 2];
            tokio::time::timeout(WS_PROXY_PHASE_TIMEOUT, tcp.read_exact(&mut auth_resp))
                .await
                .map_err(|_| "socks5 auth read timed out".to_string())?
                .map_err(|e| format!("socks5 auth read failed: {e}"))?;
            if auth_resp[0] != 0x01 || auth_resp[1] != 0x00 {
                return Err(format!("socks5 authentication failed: status={}", auth_resp[1]));
            }
        }
        other => return Err(format!("socks5 auth method rejected: {other:#x}")),
    }

    let mut req = Vec::with_capacity(7 + dst_host.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00]);
    if let Ok(v4) = dst_host.parse::<std::net::Ipv4Addr>() {
        req.push(0x01);
        req.extend_from_slice(&v4.octets());
    } else if let Ok(v6) = dst_host.parse::<std::net::Ipv6Addr>() {
        req.push(0x04);
        req.extend_from_slice(&v6.octets());
    } else {
        let host_bytes = dst_host.as_bytes();
        if host_bytes.len() > 255 {
            return Err("target hostname exceeds 255 bytes for socks5".to_string());
        }
        req.push(0x03);
        req.push(host_bytes.len() as u8);
        req.extend_from_slice(host_bytes);
    }
    req.extend_from_slice(&dst_port.to_be_bytes());
    tokio::time::timeout(WS_PROXY_PHASE_TIMEOUT, tcp.write_all(&req))
        .await
        .map_err(|_| "socks5 CONNECT write timed out".to_string())?
        .map_err(|e| format!("socks5 CONNECT write failed: {e}"))?;

    let mut rep_hdr = [0u8; 4];
    tokio::time::timeout(WS_PROXY_PHASE_TIMEOUT, tcp.read_exact(&mut rep_hdr))
        .await
        .map_err(|_| "socks5 CONNECT read timed out".to_string())?
        .map_err(|e| format!("socks5 CONNECT read failed: {e}"))?;
    if rep_hdr[0] != 0x05 || rep_hdr[1] != 0x00 {
        return Err(format!(
            "socks5 CONNECT failed: ver={}, rep={:#x}",
            rep_hdr[0], rep_hdr[1]
        ));
    }
    match rep_hdr[3] {
        0x01 => {
            let mut skip = [0u8; 6];
            tokio::time::timeout(WS_PROXY_PHASE_TIMEOUT, tcp.read_exact(&mut skip))
                .await
                .map_err(|_| "socks5 bound ipv4 read timed out".to_string())?
                .map_err(|e| format!("socks5 bound ipv4 read failed: {e}"))?;
        }
        0x04 => {
            let mut skip = [0u8; 18];
            tokio::time::timeout(WS_PROXY_PHASE_TIMEOUT, tcp.read_exact(&mut skip))
                .await
                .map_err(|_| "socks5 bound ipv6 read timed out".to_string())?
                .map_err(|e| format!("socks5 bound ipv6 read failed: {e}"))?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            tokio::time::timeout(WS_PROXY_PHASE_TIMEOUT, tcp.read_exact(&mut len))
                .await
                .map_err(|_| "socks5 bound domain len timed out".to_string())?
                .map_err(|e| format!("socks5 bound domain len failed: {e}"))?;
            let mut skip = vec![0u8; len[0] as usize + 2];
            tokio::time::timeout(WS_PROXY_PHASE_TIMEOUT, tcp.read_exact(&mut skip))
                .await
                .map_err(|_| "socks5 bound domain read timed out".to_string())?
                .map_err(|e| format!("socks5 bound domain read failed: {e}"))?;
        }
        other => return Err(format!("socks5 unknown reply atyp: {other:#x}")),
    }

    let (ws, _) = tokio::time::timeout(
        WS_PROXY_PHASE_TIMEOUT,
        tokio_tungstenite::client_async_tls_with_config(
            target_url,
            WsUnderlyingStream::Tcp(tcp),
            None,
            Some(Connector::Rustls(shared_ws_tls_config())),
        ),
    )
    .await
    .map_err(|_| "ws handshake over socks5 proxy timed out".to_string())?
    .map_err(|e| format!("ws handshake over socks5 proxy failed: {e}"))?;
    Ok(ws)
}

async fn connect_ws_via_proxy(
    target_url: &str,
    proxy: &ProxySpec,
) -> Result<WebSocketStream<MaybeTlsStream<WsUnderlyingStream>>, String> {
    match proxy.scheme {
        ProxyScheme::Http | ProxyScheme::Https => {
            connect_ws_via_http_or_https_proxy(target_url, proxy).await
        }
        ProxyScheme::Socks5 => connect_ws_via_socks5_proxy(target_url, proxy).await,
    }
}

async fn connect_ws_direct(
    target_url: &str,
) -> Result<WebSocketStream<MaybeTlsStream<WsUnderlyingStream>>, String> {
    let (dst_host, dst_port) = parse_ws_target_host_port(target_url)
        .ok_or_else(|| format!("invalid ws target url: {target_url}"))?;
    let tcp = TcpStream::connect((dst_host.as_str(), dst_port))
        .await
        .map_err(|e| format!("ws direct tcp connect failed: {e}"))?;
    configure_ws_tcp_stream(&tcp);
    let (ws, _) = tokio_tungstenite::client_async_tls_with_config(
        target_url,
        WsUnderlyingStream::Tcp(tcp),
        None,
        Some(Connector::Rustls(shared_ws_tls_config())),
    )
    .await
    .map_err(|e| format!("ws direct handshake failed: {e}"))?;
    Ok(ws)
}

fn parse_windows_registry_proxy_spec(raw: &str) -> Option<ProxySpec> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(spec) = parse_proxy_url_spec(trimmed) {
        return Some(spec);
    }
    if trimmed.contains('=') {
        let mut https_val: Option<&str> = None;
        let mut http_val: Option<&str> = None;
        let mut socks_val: Option<&str> = None;
        for part in trimmed.split(';') {
            let part = part.trim();
            let Some((key, val)) = part.split_once('=') else {
                continue;
            };
            let val = val.trim();
            if val.is_empty() {
                continue;
            }
            match key.trim().to_ascii_lowercase().as_str() {
                "https" => https_val = Some(val),
                "http" => http_val = Some(val),
                "socks" | "socks5" => socks_val = Some(val),
                _ => {}
            }
        }
        https_val
            .and_then(|v| parse_bare_or_url_proxy_spec(v, ProxyScheme::Http))
            .or_else(|| http_val.and_then(|v| parse_bare_or_url_proxy_spec(v, ProxyScheme::Http)))
            .or_else(|| socks_val.and_then(|v| parse_bare_or_url_proxy_spec(v, ProxyScheme::Socks5)))
    } else {
        parse_bare_or_url_proxy_spec(trimmed, ProxyScheme::Http)
    }
}

pub fn parse_windows_registry_proxy_server(raw: &str) -> Option<(String, u16)> {
    parse_windows_registry_proxy_spec(raw).map(|spec| (spec.host, spec.port))
}

fn parse_bare_or_url_proxy_spec(val: &str, default_scheme: ProxyScheme) -> Option<ProxySpec> {
    let v = val.trim();
    if v.is_empty() {
        return None;
    }
    if v.contains("://") {
        parse_proxy_url_spec(v).ok()
    } else {
        let prefix = match default_scheme {
            ProxyScheme::Http => "http://",
            ProxyScheme::Https => "https://",
            ProxyScheme::Socks5 => "socks5://",
        };
        parse_proxy_url_spec(&format!("{prefix}{v}")).ok()
    }
}

#[cfg(test)]
fn resolve_system_proxy_spec_with_all<FEnv, FReg, FMac>(
    get_env: FEnv,
    get_reg: FReg,
    get_mac: FMac,
) -> Result<Option<ProxySpec>, String>
where
    FEnv: Fn(&str) -> Option<String>,
    FReg: Fn() -> Option<String>,
    FMac: Fn() -> Option<ProxySpec>,
{
    for key in [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        if let Some(val) = get_env(key) {
            if val.trim().is_empty() {
                continue;
            }
            return parse_bare_or_url_proxy_spec(&val, ProxyScheme::Http)
                .map(Some)
                .ok_or_else(|| format!("invalid system proxy env {key}"));
        }
    }
    if let Some(raw) = get_reg() {
        if !raw.trim().is_empty() {
            return parse_windows_registry_proxy_spec(&raw)
                .map(Some)
                .ok_or_else(|| "invalid windows registry proxy setting".to_string());
        }
    }
    Ok(get_mac())
}

#[cfg(test)]
fn resolve_system_proxy_spec_with<FEnv, FReg>(
    get_env: FEnv,
    get_reg: FReg,
) -> Result<Option<ProxySpec>, String>
where
    FEnv: Fn(&str) -> Option<String>,
    FReg: Fn() -> Option<String>,
{
    resolve_system_proxy_spec_with_all(get_env, get_reg, || None)
}

#[cfg(test)]
fn format_proxy_host_port(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

#[cfg(test)]
fn macos_scutil_proxy_spec_from(mac: Option<crate::endpoints::MacosScutilProxy>) -> Option<ProxySpec> {
    let mac = mac?;
    if let Some((host, port)) = mac.https {
        return parse_bare_or_url_proxy_spec(
            &format_proxy_host_port(&host, port),
            ProxyScheme::Http,
        );
    }
    if let Some((host, port)) = mac.http {
        return parse_bare_or_url_proxy_spec(
            &format_proxy_host_port(&host, port),
            ProxyScheme::Http,
        );
    }
    if let Some((host, port)) = mac.socks {
        return parse_bare_or_url_proxy_spec(
            &format_proxy_host_port(&host, port),
            ProxyScheme::Socks5,
        );
    }
    None
}

fn system_proxy_spec_from_resolved(
    resolved: &crate::endpoints::ResolvedSystemProxy,
    target_url: &str,
) -> Result<Option<ProxySpec>, String> {
    if let Some(ref err) = resolved.invalid_error {
        return Err(err.clone());
    }
    if resolved.should_bypass_url(target_url) {
        return Ok(None);
    }
    let lower_target = target_url.trim().to_ascii_lowercase();
    let candidate = if lower_target.starts_with("wss://") || lower_target.starts_with("https://") {
        resolved
            .https_proxy
            .as_deref()
            .or(resolved.all_proxy.as_deref())
    } else if lower_target.starts_with("ws://") || lower_target.starts_with("http://") {
        resolved
            .http_proxy
            .as_deref()
            .or(resolved.all_proxy.as_deref())
    } else {
        resolved
            .https_proxy
            .as_deref()
            .or(resolved.http_proxy.as_deref())
            .or(resolved.all_proxy.as_deref())
    };
    if let Some(candidate) = candidate {
        return parse_proxy_url_spec(candidate).map(Some);
    }
    Ok(None)
}

fn system_proxy_missing_reason(
    resolved: &crate::endpoints::ResolvedSystemProxy,
    target_url: &str,
) -> Option<String> {
    if resolved.is_pac_only() {
        Some("direct ws connect failed and system proxy is PAC-only".to_string())
    } else if resolved.has_http_only_proxy()
        && (target_url.trim().to_ascii_lowercase().starts_with("wss://")
            || target_url.trim().to_ascii_lowercase().starts_with("https://"))
    {
        Some(
            "direct ws connect failed and only HTTP_PROXY is set without HTTPS_PROXY/ALL_PROXY"
                .to_string(),
        )
    } else {
        None
    }
}

async fn connect_ws_system_proxy_with_spec_and_reason(
    target_url: &str,
    timeout_dur: Duration,
    spec_res: Result<Option<ProxySpec>, String>,
    missing_reason: Option<String>,
) -> Result<(WebSocketStream<MaybeTlsStream<WsUnderlyingStream>>, bool), String> {
    if let Some(proxy) = spec_res? {
        let ws = tokio::time::timeout(timeout_dur, connect_ws_via_proxy(target_url, &proxy))
            .await
            .map_err(|_| "ws system proxy connect timed out".to_string())??;
        return Ok((ws, true));
    }
    match tokio::time::timeout(timeout_dur, connect_ws_direct(target_url)).await {
        Ok(Ok(ws)) => Ok((ws, false)),
        Ok(Err(err)) => Err(missing_reason.unwrap_or(err)),
        Err(_) => Err(missing_reason.unwrap_or_else(|| "ws connect timed out".to_string())),
    }
}

#[cfg(test)]
async fn connect_ws_system_proxy_with_spec(
    target_url: &str,
    timeout_dur: Duration,
    spec_res: Result<Option<ProxySpec>, String>,
) -> Result<(WebSocketStream<MaybeTlsStream<WsUnderlyingStream>>, bool), String> {
    connect_ws_system_proxy_with_spec_and_reason(target_url, timeout_dur, spec_res, None).await
}

async fn cached_resolve_system_proxy_async() -> crate::endpoints::ResolvedSystemProxy {
    let cur_epoch = WS_PROXY_RESET_EPOCH.load(Ordering::Acquire);
    if let Ok(guard) = WS_RESOLVED_PROXY_CACHE.read() {
        if let Some((at, cached_epoch, ref resolved)) = *guard {
            if cached_epoch == cur_epoch && at.elapsed() < WS_SYSTEM_PROXY_CACHE_TTL {
                return resolved.clone();
            }
        }
    }
    let resolved = tokio::task::spawn_blocking(crate::endpoints::resolve_system_proxy)
        .await
        .unwrap_or_default();
    if let Ok(mut guard) = WS_RESOLVED_PROXY_CACHE.write() {
        *guard = Some((Instant::now(), cur_epoch, resolved.clone()));
    }
    resolved
}

async fn connect_ws_direct_first_with_sticky_state(
    target_url: &str,
    direct_timeout: Duration,
    proxy_timeout: Duration,
    cur_sig: Option<String>,
    cur_proxy: Option<ProxySpec>,
    sticky: &WsProxyStickyState,
    no_proxy_reason: Option<String>,
) -> Result<(WebSocketStream<MaybeTlsStream<WsUnderlyingStream>>, bool), String> {
    let mut tried_proxy_first = false;
    if cur_proxy.is_none() {
        sticky.reset();
    } else if sticky.is_preferring_for(&cur_sig) {
        if let Some(ref proxy) = cur_proxy {
            tried_proxy_first = true;
            if let Ok(Ok(ws)) =
                tokio::time::timeout(proxy_timeout, connect_ws_via_proxy(target_url, proxy)).await
            {
                sticky.clear_proxy_failure_streak();
                return Ok((ws, true));
            }
            sticky.record_proxy_failure();
        }
    }
    if let Ok(Ok(ws)) = tokio::time::timeout(direct_timeout, connect_ws_direct(target_url)).await {
        sticky.reset();
        return Ok((ws, false));
    }
    if tried_proxy_first {
        return Err("ws fallback proxy connect failed and direct connect failed".into());
    }
    if let Some(proxy) = cur_proxy {
        let res = tokio::time::timeout(proxy_timeout, connect_ws_via_proxy(target_url, &proxy))
            .await
            .map_err(|_| "ws fallback proxy connect timed out".to_string())?;
        if let Ok(ws) = res {
            sticky.record_proxy_success(cur_sig);
            return Ok((ws, true));
        }
        return res.map(|ws| (ws, true));
    }
    Err(no_proxy_reason
        .unwrap_or_else(|| "direct ws connect failed and no fallback proxy configured".into()))
}

#[cfg(test)]
async fn connect_ws_direct_first_with_proxy_state(
    target_url: &str,
    direct_timeout: Duration,
    proxy_timeout: Duration,
    cur_sig: Option<String>,
    cur_proxy: Option<ProxySpec>,
) -> Result<(WebSocketStream<MaybeTlsStream<WsUnderlyingStream>>, bool), String> {
    let mut tried_proxy_first = false;
    if cur_proxy.is_none() {
        reset_ws_prefer_fallback_proxy();
    } else if WS_PREFER_FALLBACK_PROXY.load(Ordering::Relaxed) {
        let sig_matches = WS_FALLBACK_PROXY_SIG
            .read()
            .map(|g| *g == cur_sig)
            .unwrap_or(false);
        let set_at = WS_FALLBACK_SET_EPOCH_SECS.load(Ordering::Relaxed);
        let fresh = set_at > 0
            && now_epoch_secs().saturating_sub(set_at) < WS_FALLBACK_PREFER_TTL_SECS;
        if sig_matches && fresh {
            if let Some(ref proxy) = cur_proxy {
                tried_proxy_first = true;
                if let Ok(Ok(ws)) =
                    tokio::time::timeout(proxy_timeout, connect_ws_via_proxy(target_url, proxy))
                        .await
                {
                    return Ok((ws, true));
                }
            }
        }
        reset_ws_prefer_fallback_proxy();
    }
    if let Ok(Ok(ws)) = tokio::time::timeout(direct_timeout, connect_ws_direct(target_url)).await {
        reset_ws_prefer_fallback_proxy();
        return Ok((ws, false));
    }
    if tried_proxy_first {
        return Err("ws fallback proxy connect failed and direct connect failed".into());
    }
    if let Some(proxy) = cur_proxy {
        let res = tokio::time::timeout(proxy_timeout, connect_ws_via_proxy(target_url, &proxy))
            .await
            .map_err(|_| "ws fallback proxy connect timed out".to_string())?;
        if let Ok(ws) = res {
            WS_PREFER_FALLBACK_PROXY.store(true, Ordering::Relaxed);
            WS_FALLBACK_SET_EPOCH_SECS.store(now_epoch_secs(), Ordering::Relaxed);
            if let Ok(mut guard) = WS_FALLBACK_PROXY_SIG.write() {
                *guard = cur_sig;
            }
            return Ok((ws, true));
        }
        return res.map(|ws| (ws, true));
    }
    Err("direct ws connect failed and no fallback proxy configured".into())
}

async fn connect_ws_with_optional_proxy_state(
    target_url: &str,
    proxy_mode: &ProxyMode,
    sticky: &WsProxyStickyState,
) -> Result<(WebSocketStream<MaybeTlsStream<WsUnderlyingStream>>, bool), String> {
    let timeout_dur = Duration::from_secs(5);

    match proxy_mode {
        ProxyMode::CustomProxy { url } => {
            let proxy = parse_proxy_url_spec(url)?;
            let ws = tokio::time::timeout(timeout_dur, connect_ws_via_proxy(target_url, &proxy))
                .await
                .map_err(|_| "ws proxy connect timed out".to_string())??;
            Ok((ws, true))
        }
        ProxyMode::SystemProxy => {
            let resolved = cached_resolve_system_proxy_async().await;
            let spec_res = system_proxy_spec_from_resolved(&resolved, target_url);
            let missing_reason = system_proxy_missing_reason(&resolved, target_url);
            connect_ws_system_proxy_with_spec_and_reason(
                target_url,
                timeout_dur,
                spec_res,
                missing_reason,
            )
            .await
        }
        ProxyMode::DirectFirstAuto => {
            let resolved = cached_resolve_system_proxy_async().await;
            let (cur_proxy, no_proxy_reason) =
                match system_proxy_spec_from_resolved(&resolved, target_url) {
                    Ok(Some(spec)) => (Some(spec), None),
                    Ok(None) => (None, system_proxy_missing_reason(&resolved, target_url)),
                    Err(err) => (None, Some(err)),
                };
            connect_ws_direct_first_with_sticky_state(
                target_url,
                Duration::from_secs(3),
                timeout_dur,
                resolved.signature,
                cur_proxy,
                sticky,
                no_proxy_reason,
            )
            .await
        }
    }
}

pub fn spawn_mini_ticker_stream(
    ws_urls: Vec<String>,
    tx: broadcast::Sender<Vec<TickerTick>>,
    shutdown: CancellationToken,
) -> JoinHandle<()> {
    spawn_mini_ticker_stream_with_proxy(ws_urls, ProxyMode::DirectFirstAuto, tx, shutdown)
}

pub fn spawn_mini_ticker_stream_with_proxy(
    ws_urls: Vec<String>,
    proxy_mode: ProxyMode,
    tx: broadcast::Sender<Vec<TickerTick>>,
    shutdown: CancellationToken,
) -> JoinHandle<()> {
    spawn_mini_ticker_stream_with_idle_timeout(
        ws_urls,
        proxy_mode,
        DEFAULT_WS_IDLE_ROTATE,
        tx,
        shutdown,
    )
}

pub fn spawn_mini_ticker_stream_with_idle_timeout(
    ws_urls: Vec<String>,
    proxy_mode: ProxyMode,
    idle_rotate: Duration,
    tx: broadcast::Sender<Vec<TickerTick>>,
    shutdown: CancellationToken,
) -> JoinHandle<()> {
    ensure_rustls_provider();
    tokio::spawn(async move {
        if ws_urls.is_empty() {
            return;
        }
        let mut idx = 0usize;
        let mut backoff_ms = 500u64;
        let idle_rotate = idle_rotate.max(Duration::from_millis(50));
        let ping_interval = (idle_rotate / 2).max(Duration::from_millis(25));
        let pong_timeout = (ping_interval / 2)
            .max(Duration::from_millis(25))
            .min(Duration::from_secs(5));
        let ping_write_timeout = Duration::from_secs(2).min(idle_rotate);
        let sticky_proxy = WsProxyStickyState::new();

        while !shutdown.is_cancelled() {
            let target_url = &ws_urls[idx % ws_urls.len()];
            idx = idx.wrapping_add(1);

            let connect_res = tokio::select! {
                biased;
                _ = shutdown.cancelled() => break,
                res = connect_ws_with_optional_proxy_state(target_url, &proxy_mode, &sticky_proxy) => res,
            };

            match connect_res {
                Ok((mut ws_stream, _via_proxy)) => {
                    let connected_at_instant = tokio::time::Instant::now();
                    let mut received_any_frame = false;
                    let mut received_valid_pong = false;
                    let mut pong_deadline: Option<tokio::time::Instant> = None;
                    let idle_sleep = tokio::time::sleep(idle_rotate);
                    let ping_sleep = tokio::time::sleep(ping_interval);
                    tokio::pin!(idle_sleep);
                    tokio::pin!(ping_sleep);
                    loop {
                        let next_msg = tokio::select! {
                            biased;
                            _ = shutdown.cancelled() => return,
                            _ = &mut idle_sleep => break,
                            _ = async {
                                match pong_deadline {
                                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                                    None => std::future::pending::<()>().await,
                                }
                            } => break,
                            _ = &mut ping_sleep => {
                                let ping_ok = tokio::select! {
                                    biased;
                                    _ = shutdown.cancelled() => return,
                                    ok = send_ws_ping(&mut ws_stream, ping_write_timeout) => ok,
                                };
                                if !ping_ok {
                                    break;
                                }
                                let now = tokio::time::Instant::now();
                                if pong_deadline.is_none() {
                                    pong_deadline = Some(now + pong_timeout);
                                }
                                ping_sleep.as_mut().reset(now + ping_interval);
                                continue;
                            }
                            msg = ws_stream.next() => msg,
                        };
                        match next_msg {
                            Some(Ok(Message::Text(txt))) => {
                                let ticks = parse_mini_ticker_frame(&txt);
                                if !ticks.is_empty() {
                                    received_any_frame = true;
                                    pong_deadline = None;
                                    let now = tokio::time::Instant::now();
                                    idle_sleep.as_mut().reset(now + idle_rotate);
                                    ping_sleep.as_mut().reset(now + ping_interval);
                                    let _ = tx.send(ticks);
                                }
                            }
                            Some(Ok(Message::Binary(bin))) => {
                                if let Ok(txt) = std::str::from_utf8(&bin) {
                                    let ticks = parse_mini_ticker_frame(txt);
                                    if !ticks.is_empty() {
                                        received_any_frame = true;
                                        pong_deadline = None;
                                        let now = tokio::time::Instant::now();
                                        idle_sleep.as_mut().reset(now + idle_rotate);
                                        ping_sleep.as_mut().reset(now + ping_interval);
                                        let _ = tx.send(ticks);
                                    }
                                }
                            }
                            Some(Ok(Message::Ping(payload))) => {
                                pong_deadline = None;
                                let now = tokio::time::Instant::now();
                                ping_sleep.as_mut().reset(now + ping_interval);
                                let ok = tokio::select! {
                                    biased;
                                    _ = shutdown.cancelled() => return,
                                    res = send_ws_pong(&mut ws_stream, payload, ping_write_timeout) => res,
                                };
                                if !ok {
                                    break;
                                }
                            }
                            Some(Ok(Message::Pong(_))) => {
                                // Control-plane pong proves socket liveness, not 1s !miniTicker@arr data flow.
                                received_valid_pong = true;
                                pong_deadline = None;
                                let now = tokio::time::Instant::now();
                                ping_sleep.as_mut().reset(now + ping_interval);
                            }
                            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                            _ => {}
                        }
                    }
                    let session_elapsed = connected_at_instant.elapsed();
                    let cooldown = if (received_any_frame || received_valid_pong)
                        && session_elapsed >= SHORT_WS_SESSION_THRESHOLD
                    {
                        backoff_ms = 500;
                        jittered_ws_backoff_duration(HEALTHY_WS_RECONNECT_MIN_DELAY_MS)
                    } else {
                        let d = jittered_ws_backoff_duration(backoff_ms);
                        backoff_ms = (backoff_ms * 2).min(10_000);
                        d
                    };
                    tokio::select! {
                        biased;
                        _ = shutdown.cancelled() => break,
                        _ = tokio::time::sleep(cooldown) => {}
                    }
                }
                Err(_) => {
                    tokio::select! {
                        biased;
                        _ = shutdown.cancelled() => break,
                        _ = tokio::time::sleep(jittered_ws_backoff_duration(backoff_ms)) => {}
                    }
                    backoff_ms = (backoff_ms * 2).min(10_000);
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn test_parse_and_stream_force_order_and_whale_agg_trade_frames() {
        let force_frame = r#"{"stream":"!forceOrder@arr","data":{"e":"forceOrder","E":1796454000000,"o":{"s":"BTCUSDT","S":"SELL","o":"LIMIT","q":"3.0","p":"45000.0","ap":"44980.0","X":"FILLED","T":1796454000005}}}"#;
        let parsed_liq = parse_anomaly_ws_frame(force_frame, 250_000.0).expect("liq frame");
        match parsed_liq {
            AnomalyWsEvent::Liquidation(l) => {
                assert_eq!(l.symbol, "BTCUSDT");
                assert_eq!(l.side, "SELL");
                assert!((l.notional_usdt - 3.0 * 44_980.0).abs() < 1e-3);
            }
            _ => panic!("expected Liquidation"),
        }

        // Small $4,500 aggTrade below min_whale_usdt must return None
        let small_agg = r#"{"stream":"btcusdt@aggTrade","data":{"e":"aggTrade","E":1796454001000,"s":"BTCUSDT","p":"45000.0","q":"0.1","T":1796454001000,"m":false}}"#;
        assert!(parse_anomaly_ws_frame(small_agg, 250_000.0).is_none());

        // Whale $675k aggTrade must parse & stream over WS
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ws");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let whale_frame = r#"{"stream":"btcusdt@aggTrade","data":{"e":"aggTrade","E":1796454002000,"s":"BTCUSDT","p":"45000.0","q":"15.0","T":1796454002000,"m":false}}"#;
                let _ = ws.send(Message::Text(whale_frame.into())).await;
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        });

        let (tx, mut rx) = mpsc::channel(8);
        let cancel = CancellationToken::new();
        let handle = spawn_anomaly_ws_stream(
            vec![format!("ws://{addr}/stream")],
            ProxyMode::DirectFirstAuto,
            250_000.0,
            tx,
            cancel.clone(),
        );

        let ev = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("ws recv timeout")
            .expect("channel msg");
        match ev {
            AnomalyWsEvent::WhaleAggTrade(w) => {
                assert_eq!(w.symbol, "BTCUSDT");
                assert!(!w.is_buyer_maker);
            }
            _ => panic!("expected WhaleAggTrade"),
        }
        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    #[test]
    fn test_parse_windows_registry_proxy_server_and_ws_mirrors() {
        assert_eq!(
            parse_windows_registry_proxy_server("127.0.0.1:7897"),
            Some(("127.0.0.1".to_string(), 7897))
        );
        assert_eq!(
            parse_windows_registry_proxy_server("http=127.0.0.1:7890;https=127.0.0.1:7897;socks=127.0.0.1:7891"),
            Some(("127.0.0.1".to_string(), 7897))
        );
        assert_eq!(
            parse_windows_registry_proxy_server("http://127.0.0.1:10809"),
            Some(("127.0.0.1".to_string(), 10809))
        );
        assert_eq!(parse_windows_registry_proxy_server(""), None);

        assert!(DEFAULT_FSTREAM_WS_URLS
            .iter()
            .any(|u| u.contains("fstream.binance.info")));
        assert!(DEFAULT_ANOMALY_WS_URLS
            .iter()
            .any(|u| u.contains("fstream.binance.info")));
    }

    #[test]
    fn test_parse_futures_market_ws_frames_kline_depth_and_trade_plus_info_mirror() {
        let urls = build_futures_market_ws_urls("BTCUSDT", "15m");
        assert!(urls.iter().any(|u| u.contains("fstream.binance.info/market/stream?streams=btcusdt@kline_15m/btcusdt@aggTrade/btcusdt@trade/btcusdt@markPrice@1s")));
        let public_urls = build_futures_public_ws_urls("BTCUSDT");
        assert!(public_urls.iter().any(|u| u.contains("fstream.binance.info/public/stream?streams=btcusdt@depth20@100ms")));

        let kline_raw = r#"{"stream":"btcusdt@kline_15m","data":{"e":"kline","E":1796454000000,"s":"BTCUSDT","k":{"t":1796453700000,"T":1796454599999,"s":"BTCUSDT","i":"15m","o":"96100.0","c":"96420.5","h":"96500.0","l":"96050.0","v":"125.4","x":false,"q":"12050000.0"}}}"#;
        match parse_futures_market_ws_frame(kline_raw).expect("kline frame") {
            FuturesWsEvent::Kline { symbol, interval, bar } => {
                assert_eq!(symbol, "BTCUSDT");
                assert_eq!(interval, "15m");
                assert!((bar.close - 96420.5).abs() < 1e-6);
                assert!(!bar.is_closed);
            }
            _ => panic!("expected Kline"),
        }

        let depth_raw = r#"{"stream":"btcusdt@depth20@100ms","data":{"e":"depthUpdate","E":1796454000500,"s":"BTCUSDT","b":[["96420.0","1.5"],["96419.5","2.5"]],"a":[["96420.5","2.0"],["96421.0","3.0"]]}}"#;
        match parse_futures_market_ws_frame(depth_raw).expect("depth frame") {
            FuturesWsEvent::Depth(ob) => {
                assert_eq!(ob.symbol, "BTCUSDT");
                assert_eq!(ob.bids.len(), 2);
                assert!((ob.bids[1].total - 4.0).abs() < 1e-6);
                assert_eq!(ob.asks.len(), 2);
                assert!((ob.asks[1].total - 5.0).abs() < 1e-6);
            }
            _ => panic!("expected Depth"),
        }

        let trade_raw = r#"{"stream":"btcusdt@aggTrade","data":{"e":"aggTrade","E":1796454001000,"a":556677,"s":"BTCUSDT","p":"96420.5","q":"0.42","T":1796454001000,"m":false}}"#;
        match parse_futures_market_ws_frame(trade_raw).expect("trade frame") {
            FuturesWsEvent::Trade(tr) => {
                assert_eq!(tr.id, 556677);
                assert_eq!(tr.symbol, "BTCUSDT");
                assert!((tr.qty - 0.42).abs() < 1e-6);
                assert!(!tr.is_buyer_maker);
            }
            _ => panic!("expected Trade"),
        }
    }

    #[test]
    fn test_futures_market_ws_subscribes_and_parses_raw_trade_stream_events() {
        let urls = build_futures_market_ws_urls("BTCUSDT", "15m");
        assert!(
            urls.iter().all(|u| u.contains("btcusdt@trade")),
            "all futures WS URLs must include raw @trade stream, got: {urls:?}"
        );

        let raw_trade = r#"{"stream":"btcusdt@trade","data":{"e":"trade","E":1796554202058,"T":1796554202058,"s":"BTCUSDT","t":8455656031,"p":"44821.70","q":"0.191","X":"MARKET","m":true,"st":1}}"#;
        match parse_futures_market_ws_frame(raw_trade).expect("raw trade frame must parse") {
            FuturesWsEvent::Trade(tr) => {
                assert_eq!(tr.id, 8455656031);
                assert_eq!(tr.symbol, "BTCUSDT");
                assert!((tr.price - 44821.70).abs() < 1e-6);
                assert!((tr.qty - 0.191).abs() < 1e-6);
                assert!(tr.is_buyer_maker);
            }
            other => panic!("expected Trade, got {other:?}"),
        }
    }

    #[test]
    fn test_futures_market_ws_subscribes_and_parses_mark_price_stream() {
        let urls = build_futures_market_ws_urls("BTCUSDT", "15m");
        assert!(
            urls.iter().all(|u| u.contains("btcusdt@markPrice@1s")),
            "all futures WS URLs must include @markPrice@1s stream, got: {urls:?}"
        );

        let mark_raw = r#"{"stream":"btcusdt@markPrice@1s","data":{"e":"markPriceUpdate","E":1796554202000,"s":"BTCUSDT","p":"47560.53000000","i":"47558.10000000","P":"47559.00000000","r":"0.00001900","T":1796568000000}}"#;
        match parse_futures_market_ws_frame(mark_raw).expect("markPriceUpdate frame must parse") {
            FuturesWsEvent::MarkPrice(mp) => {
                assert_eq!(mp.symbol, "BTCUSDT");
                assert!((mp.mark_price - 47560.53).abs() < 1e-6);
                assert!((mp.index_price - 47558.10).abs() < 1e-6);
                assert!((mp.funding_rate_pct.expect("funding rate") - 0.0019).abs() < 1e-9);
                assert_eq!(mp.next_funding_time_ms, 1796568000000);
                assert_eq!(mp.event_time_ms, 1796554202000);
            }
            other => panic!("expected MarkPrice, got {other:?}"),
        }

        let delivery_mark = r#"{"stream":"btcusdt@markPrice@1s","data":{"e":"markPriceUpdate","E":1796554203000,"s":"BTCUSDT","p":"47561.00","i":"47559.00","r":"","T":0}}"#;
        match parse_futures_market_ws_frame(delivery_mark).expect("empty funding rate markPriceUpdate") {
            FuturesWsEvent::MarkPrice(mp) => {
                assert!((mp.mark_price - 47561.0).abs() < 1e-6);
                assert!(mp.funding_rate_pct.is_none());
            }
            other => panic!("expected MarkPrice, got {other:?}"),
        }

        let zero_mark = r#"{"stream":"btcusdt@markPrice@1s","data":{"e":"markPriceUpdate","E":1796554203000,"s":"BTCUSDT","p":"0","i":"0","r":"0.0001","T":0}}"#;
        assert!(parse_futures_market_ws_frame(zero_mark).is_none());
    }

    #[tokio::test]
    async fn test_mini_ticker_stream_rotates_away_from_silent_ws_mirror() {
        let silent_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind silent");
        let silent_addr = silent_listener.local_addr().expect("silent addr");
        tokio::spawn(async move {
            if let Ok((stream, _)) = silent_listener.accept().await {
                let _ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                // Intentionally hold connection open with zero market frames (simulates silent Binance edge).
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });

        let active_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind active");
        let active_addr = active_listener.local_addr().expect("active addr");
        tokio::spawn(async move {
            if let Ok((stream, _)) = active_listener.accept().await {
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let payload = r#"[{"s":"BTCUSDT","c":"44850.5","o":"44000.0","h":"45100.0","l":"43500.0","q":"123456789.0","E":1796554300000}]"#;
                let _ = ws.send(Message::Text(payload.into())).await;
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        });

        let (tx, mut rx) = broadcast::channel(8);
        let cancel = CancellationToken::new();
        let handle = spawn_mini_ticker_stream_with_idle_timeout(
            vec![
                format!("ws://{silent_addr}/ws/!miniTicker@arr"),
                format!("ws://{active_addr}/ws/!miniTicker@arr"),
            ],
            ProxyMode::DirectFirstAuto,
            Duration::from_millis(150),
            tx,
            cancel.clone(),
        );

        let batch = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("rotation timeout")
            .expect("tick batch");
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].symbol, "BTCUSDT");
        assert!((batch[0].last_price - 44850.5).abs() < 1e-6);

        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    #[tokio::test]
    async fn test_custom_proxy_socks5_routes_ws_through_proxy_and_never_direct() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Arc;

        let target_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind target");
        let target_addr = target_listener.local_addr().expect("target addr");
        tokio::spawn(async move {
            if let Ok((stream, _)) = target_listener.accept().await {
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let payload = r#"[{"s":"BTCUSDT","c":"45100.0","o":"44000.0","h":"45200.0","l":"43800.0","q":"999999.0","E":1796554300001}]"#;
                let _ = ws.send(Message::Text(payload.into())).await;
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        });

        let socks_hits = Arc::new(AtomicUsize::new(0));
        let socks_hits_srv = Arc::clone(&socks_hits);
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind socks5");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        tokio::spawn(async move {
            if let Ok((mut client, _)) = proxy_listener.accept().await {
                socks_hits_srv.fetch_add(1, Ordering::SeqCst);
                let mut hdr = [0u8; 2];
                client.read_exact(&mut hdr).await.unwrap();
                let mut methods = vec![0u8; hdr[1] as usize];
                client.read_exact(&mut methods).await.unwrap();
                client.write_all(&[0x05, 0x00]).await.unwrap();

                let mut req = [0u8; 4];
                client.read_exact(&mut req).await.unwrap();
                let dst_host = match req[3] {
                    0x01 => {
                        let mut ip = [0u8; 4];
                        client.read_exact(&mut ip).await.unwrap();
                        std::net::Ipv4Addr::from(ip).to_string()
                    }
                    0x03 => {
                        let mut len = [0u8; 1];
                        client.read_exact(&mut len).await.unwrap();
                        let mut dom = vec![0u8; len[0] as usize];
                        client.read_exact(&mut dom).await.unwrap();
                        String::from_utf8_lossy(&dom).to_string()
                    }
                    other => panic!("unexpected atyp {other}"),
                };
                let mut port_buf = [0u8; 2];
                client.read_exact(&mut port_buf).await.unwrap();
                let dst_port = u16::from_be_bytes(port_buf);
                let mut upstream = TcpStream::connect((dst_host.as_str(), dst_port))
                    .await
                    .unwrap();
                client
                    .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                    .await
                    .unwrap();
                let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
            }
        });

        let (tx, mut rx) = broadcast::channel(8);
        let cancel = CancellationToken::new();
        let handle = spawn_mini_ticker_stream_with_proxy(
            vec![format!("ws://{target_addr}/ws/!miniTicker@arr")],
            ProxyMode::CustomProxy {
                url: format!("socks5://{proxy_addr}"),
            },
            tx,
            cancel.clone(),
        );

        let batch = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("ws via socks5 timeout")
            .expect("batch");
        assert_eq!(batch[0].symbol, "BTCUSDT");
        assert_eq!(
            socks_hits.load(Ordering::SeqCst),
            1,
            "CustomProxy(socks5://) must route through SOCKS5 and never bypass direct"
        );

        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    #[tokio::test]
    async fn test_custom_proxy_socks5h_with_credentials_authenticates_rfc1929() {
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;

        let target_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind target");
        let target_addr = target_listener.local_addr().expect("target addr");
        tokio::spawn(async move {
            if let Ok((stream, _)) = target_listener.accept().await {
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let payload = r#"[{"s":"ETHUSDT","c":"3100.0","o":"3000.0","h":"3150.0","l":"2950.0","q":"555555.0","E":1796554300002}]"#;
                let _ = ws.send(Message::Text(payload.into())).await;
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        });

        let authed = Arc::new(AtomicBool::new(false));
        let remote_dns_used = Arc::new(AtomicBool::new(false));
        let authed_srv = Arc::clone(&authed);
        let remote_dns_srv = Arc::clone(&remote_dns_used);
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind socks5h");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        tokio::spawn(async move {
            if let Ok((mut client, _)) = proxy_listener.accept().await {
                let mut hdr = [0u8; 2];
                client.read_exact(&mut hdr).await.unwrap();
                let mut methods = vec![0u8; hdr[1] as usize];
                client.read_exact(&mut methods).await.unwrap();
                assert!(methods.contains(&0x02), "client must offer RFC 1929 user/pass auth");
                client.write_all(&[0x05, 0x02]).await.unwrap();

                let mut auth_hdr = [0u8; 2];
                client.read_exact(&mut auth_hdr).await.unwrap();
                let mut user = vec![0u8; auth_hdr[1] as usize];
                client.read_exact(&mut user).await.unwrap();
                let mut plen = [0u8; 1];
                client.read_exact(&mut plen).await.unwrap();
                let mut pass = vec![0u8; plen[0] as usize];
                client.read_exact(&mut pass).await.unwrap();
                if user == b"bcm_user" && pass == b"p@ss:1" {
                    authed_srv.store(true, Ordering::SeqCst);
                    client.write_all(&[0x01, 0x00]).await.unwrap();
                } else {
                    client.write_all(&[0x01, 0x01]).await.unwrap();
                    return;
                }

                let mut req = [0u8; 4];
                client.read_exact(&mut req).await.unwrap();
                if req[3] == 0x03 {
                    let mut len = [0u8; 1];
                    client.read_exact(&mut len).await.unwrap();
                    let mut dom = vec![0u8; len[0] as usize];
                    client.read_exact(&mut dom).await.unwrap();
                    if dom == b"binance-test.local" {
                        remote_dns_srv.store(true, Ordering::SeqCst);
                    }
                }
                let mut port_buf = [0u8; 2];
                client.read_exact(&mut port_buf).await.unwrap();

                let mut upstream = TcpStream::connect(target_addr).await.unwrap();
                client
                    .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                    .await
                    .unwrap();
                let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
            }
        });

        let (tx, mut rx) = broadcast::channel(8);
        let cancel = CancellationToken::new();
        let handle = spawn_mini_ticker_stream_with_proxy(
            vec!["ws://binance-test.local:443/ws/!miniTicker@arr".to_string()],
            ProxyMode::CustomProxy {
                url: format!("socks5h://bcm_user:p%40ss%3A1@{proxy_addr}"),
            },
            tx,
            cancel.clone(),
        );

        let batch = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("ws via socks5h timeout")
            .expect("batch");
        assert_eq!(batch[0].symbol, "ETHUSDT");
        assert!(authed.load(Ordering::SeqCst));
        assert!(remote_dns_used.load(Ordering::SeqCst));

        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    #[tokio::test]
    async fn test_custom_proxy_unsupported_scheme_fails_without_direct_fallback() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Arc;

        let direct_hits = Arc::new(AtomicUsize::new(0));
        let direct_hits_srv = Arc::clone(&direct_hits);
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind direct");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                direct_hits_srv.fetch_add(1, Ordering::SeqCst);
                if let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await {
                    let payload = r#"[{"s":"BTCUSDT","c":"45000.0","o":"44000.0","h":"45100.0","l":"43500.0","q":"1000.0","E":1796554300003}]"#;
                    let _ = ws.send(Message::Text(payload.into())).await;
                }
            }
        });

        let (tx, mut rx) = broadcast::channel(8);
        let cancel = CancellationToken::new();
        let handle = spawn_mini_ticker_stream_with_proxy(
            vec![format!("ws://{addr}/ws/!miniTicker@arr")],
            ProxyMode::CustomProxy {
                url: "ftp://127.0.0.1:19999".to_string(),
            },
            tx,
            cancel.clone(),
        );

        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(
            rx.try_recv().is_err(),
            "unsupported proxy scheme must error instead of connecting directly"
        );
        assert_eq!(
            direct_hits.load(Ordering::SeqCst),
            0,
            "must never fall back to direct connection on unsupported CustomProxy"
        );

        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    #[tokio::test]
    async fn test_http_proxy_sends_proxy_authorization_basic_header() {
        use std::sync::{Arc, Mutex};

        let target_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind target");
        let target_addr = target_listener.local_addr().expect("target addr");
        tokio::spawn(async move {
            if let Ok((stream, _)) = target_listener.accept().await {
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let payload = r#"[{"s":"SOLUSDT","c":"180.5","o":"170.0","h":"185.0","l":"168.0","q":"444444.0","E":1796554300004}]"#;
                let _ = ws.send(Message::Text(payload.into())).await;
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        });

        let seen_auth = Arc::new(Mutex::new(String::new()));
        let seen_auth_srv = Arc::clone(&seen_auth);
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind http proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        tokio::spawn(async move {
            if let Ok((mut client, _)) = proxy_listener.accept().await {
                let mut buf = [0u8; 2048];
                let n = client.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                *seen_auth_srv.lock().unwrap() = req.clone();
                if req.contains("Proxy-Authorization: Basic dXNlcjE6cEBzcw==")
                {
                    client
                        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                        .await
                        .unwrap();
                    let mut upstream = TcpStream::connect(target_addr).await.unwrap();
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                } else {
                    client
                        .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
                        .await
                        .unwrap();
                }
            }
        });

        let (tx, mut rx) = broadcast::channel(8);
        let cancel = CancellationToken::new();
        let handle = spawn_mini_ticker_stream_with_proxy(
            vec![format!("ws://{target_addr}/ws/!miniTicker@arr")],
            ProxyMode::CustomProxy {
                url: format!("http://user1:p%40ss@{proxy_addr}"),
            },
            tx,
            cancel.clone(),
        );

        let batch = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("http proxy auth timeout")
            .expect("batch");
        assert_eq!(batch[0].symbol, "SOLUSDT");
        assert!(
            seen_auth
                .lock()
                .unwrap()
                .contains("Proxy-Authorization: Basic dXNlcjE6cEBzcw=="),
            "expected Proxy-Authorization Basic header, got: {}",
            *seen_auth.lock().unwrap()
        );

        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    #[tokio::test]
    async fn test_https_proxy_initiates_tls_handshake_instead_of_plaintext_connect() {
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind https proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let (first_byte_tx, first_byte_rx) = tokio::sync::oneshot::channel::<u8>();
        tokio::spawn(async move {
            if let Ok((mut client, _)) = proxy_listener.accept().await {
                let mut b = [0u8; 1];
                if client.read_exact(&mut b).await.is_ok() {
                    let _ = first_byte_tx.send(b[0]);
                }
            }
        });

        let (tx, _rx) = broadcast::channel(8);
        let cancel = CancellationToken::new();
        let handle = spawn_mini_ticker_stream_with_proxy(
            vec!["ws://127.0.0.1:1/ws/!miniTicker@arr".to_string()],
            ProxyMode::CustomProxy {
                url: format!("https://{proxy_addr}"),
            },
            tx,
            cancel.clone(),
        );

        let first_byte = tokio::time::timeout(Duration::from_secs(3), first_byte_rx)
            .await
            .expect("https proxy accept timeout")
            .expect("first byte");
        assert_eq!(
            first_byte, 0x16,
            "https:// proxy must initiate TLS ClientHello (0x16), not plaintext CONNECT"
        );

        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    #[test]
    fn test_parse_windows_registry_proxy_server_supports_socks_and_priority() {
        assert_eq!(
            parse_windows_registry_proxy_server("socks=127.0.0.1:7891"),
            Some(("127.0.0.1".to_string(), 7891))
        );
        assert_eq!(
            parse_windows_registry_proxy_server("socks=socks5://user:pass@127.0.0.1:1080"),
            Some(("127.0.0.1".to_string(), 1080))
        );
        assert_eq!(
            parse_windows_registry_proxy_server("http=127.0.0.1:7890;socks=127.0.0.1:7891"),
            Some(("127.0.0.1".to_string(), 7890))
        );
        assert_eq!(
            parse_windows_registry_proxy_server("https=;http=127.0.0.1:7890"),
            Some(("127.0.0.1".to_string(), 7890))
        );
        assert_eq!(
            parse_windows_registry_proxy_spec("socks=127.0.0.1:7891"),
            Some(ProxySpec {
                scheme: ProxyScheme::Socks5,
                host: "127.0.0.1".to_string(),
                port: 7891,
                username: None,
                password: None,
            })
        );
        assert_eq!(
            parse_windows_registry_proxy_spec("http=127.0.0.1:7890;socks=127.0.0.1:7891")
                .map(|s| s.scheme),
            Some(ProxyScheme::Http)
        );
        assert_eq!(
            parse_windows_registry_proxy_server("https=://bad;http=127.0.0.1:7890"),
            Some(("127.0.0.1".to_string(), 7890))
        );
        assert_eq!(
            parse_windows_registry_proxy_spec("http://user:p=1@127.0.0.1:7890"),
            Some(ProxySpec {
                scheme: ProxyScheme::Http,
                host: "127.0.0.1".to_string(),
                port: 7890,
                username: Some(zeroize::Zeroizing::new("user".to_string())),
                password: Some(zeroize::Zeroizing::new("p=1".to_string())),
            })
        );
        assert!(is_http_connect_200("HTTP/1.1 200 Connection Established\r\n\r\n"));
        assert!(!is_http_connect_200("HTTP/1.1 2000 Weird\r\n\r\n"));
        assert!(!is_http_connect_200("HTTP/1.1 407 Auth Required\r\n\r\n"));
    }

    #[tokio::test]
    async fn test_anomaly_ws_stream_rotates_away_from_silent_mirror_on_idle_timeout() {
        let silent_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind silent");
        let silent_addr = silent_listener.local_addr().expect("silent addr");
        tokio::spawn(async move {
            if let Ok((stream, _)) = silent_listener.accept().await {
                let _ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });

        let active_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind active");
        let active_addr = active_listener.local_addr().expect("active addr");
        tokio::spawn(async move {
            if let Ok((stream, _)) = active_listener.accept().await {
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let whale_frame = r#"{"stream":"btcusdt@aggTrade","data":{"e":"aggTrade","E":1796454002000,"s":"BTCUSDT","p":"45000.0","q":"15.0","T":1796454002000,"m":false}}"#;
                let _ = ws.send(Message::Text(whale_frame.into())).await;
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        });

        let (tx, mut rx) = mpsc::channel(8);
        let cancel = CancellationToken::new();
        let handle = spawn_anomaly_ws_stream_with_idle_timeout(
            vec![
                format!("ws://{silent_addr}/stream"),
                format!("ws://{active_addr}/stream"),
            ],
            ProxyMode::DirectFirstAuto,
            250_000.0,
            Duration::from_millis(150),
            tx,
            cancel.clone(),
        );

        let ev = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("anomaly ws silent rotation timeout")
            .expect("anomaly event");
        match ev {
            AnomalyWsEvent::WhaleAggTrade(w) => assert_eq!(w.symbol, "BTCUSDT"),
            other => panic!("expected WhaleAggTrade, got {other:?}"),
        }

        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    #[tokio::test]
    async fn test_anomaly_ws_stream_stays_connected_on_pong_when_market_is_quiet() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Arc;

        let conn_count = Arc::new(AtomicUsize::new(0));
        let conn_count_srv = Arc::clone(&conn_count);
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind quiet");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let idx = conn_count_srv.fetch_add(1, Ordering::SeqCst);
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                if idx == 0 {
                    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
                    loop {
                        tokio::select! {
                            _ = tokio::time::sleep_until(deadline) => break,
                            msg = ws.next() => {
                                match msg {
                                    Some(Ok(Message::Ping(p))) => {
                                        let _ = ws.send(Message::Pong(p)).await;
                                    }
                                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                                    _ => {}
                                }
                            }
                        }
                    }
                    let whale_frame = r#"{"stream":"ethusdt@aggTrade","data":{"e":"aggTrade","E":1796454003000,"s":"ETHUSDT","p":"3000.0","q":"100.0","T":1796454003000,"m":false}}"#;
                    let _ = ws.send(Message::Text(whale_frame.into())).await;
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        });

        let (tx, mut rx) = mpsc::channel(8);
        let cancel = CancellationToken::new();
        let handle = spawn_anomaly_ws_stream_with_idle_timeout(
            vec![format!("ws://{addr}/stream")],
            ProxyMode::DirectFirstAuto,
            250_000.0,
            Duration::from_millis(300),
            tx,
            cancel.clone(),
        );

        let ev = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("quiet ws with pong timeout")
            .expect("anomaly event");
        match ev {
            AnomalyWsEvent::WhaleAggTrade(w) => assert_eq!(w.symbol, "ETHUSDT"),
            other => panic!("expected WhaleAggTrade, got {other:?}"),
        }
        assert_eq!(
            conn_count.load(Ordering::SeqCst),
            1,
            "healthy quiet anomaly WS answering Ping/Pong must stay connected without rotating"
        );

        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    #[test]
    fn test_default_ws_urls_use_binance_2026_market_and_public_routes() {
        assert!(DEFAULT_FSTREAM_WS_URLS
            .iter()
            .all(|u| u.contains("/market/ws/!miniTicker@arr")));
        assert!(DEFAULT_ANOMALY_WS_URLS
            .iter()
            .all(|u| u.contains("/market/stream?streams=!forceOrder@arr")));
        let market = build_futures_market_ws_urls("ETHUSDT", "5m");
        assert!(market
            .iter()
            .all(|u| u.contains("/market/stream?streams=ethusdt@kline_5m/")
                && !u.contains("depth20@100ms")));
        let public = build_futures_public_ws_urls("ETHUSDT");
        assert!(public
            .iter()
            .all(|u| u.contains("/public/stream?streams=ethusdt@depth20@100ms")));
    }

    #[tokio::test]
    async fn test_anomaly_ws_status_tracks_connection_frames_liquidations_and_sanitizes_errors() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ws");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let small_agg = r#"{"stream":"btcusdt@aggTrade","data":{"e":"aggTrade","E":1796454001000,"s":"BTCUSDT","p":"45000.0","q":"0.01","T":1796454001000,"m":false}}"#;
                let force_frame = r#"{"stream":"!forceOrder@arr","data":{"e":"forceOrder","E":1796454002000,"o":{"s":"ETHUSDT","S":"SELL","o":"LIMIT","q":"12.0","p":"3000.0","ap":"2995.0","X":"FILLED","T":1796454002005}}}"#;
                let _ = ws.send(Message::Text(small_agg.into())).await;
                let _ = ws.send(Message::Text(force_frame.into())).await;
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        });

        let (tx, mut rx) = mpsc::channel(8);
        let (status_tx, status_rx) = watch::channel(AnomalyWsStatus::default());
        let cancel = CancellationToken::new();
        let handle = spawn_anomaly_ws_stream_with_status(
            vec![format!("ws://{addr}/market/stream?streams=!forceOrder@arr")],
            ProxyMode::DirectFirstAuto,
            250_000.0,
            tx,
            status_tx,
            cancel.clone(),
        );

        let ev = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("recv timeout")
            .expect("liq event");
        assert!(matches!(ev, AnomalyWsEvent::Liquidation(ref l) if l.symbol == "ETHUSDT"));

        let st = status_rx.borrow().clone();
        assert!(st.connected);
        assert_eq!(st.active_endpoint, "127.0.0.1/market");
        assert!(!st.using_proxy);
        assert!(st.total_frames >= 2, "must count aggTrade + forceOrder frames, got {}", st.total_frames);
        assert_eq!(st.total_liq_events, 1);
        assert!(st.last_frame_at_ms.is_some());
        assert!(st.last_liq_at_ms.is_some());
        assert!(st.last_error.is_none());

        let sanitized_proxy_err = sanitize_ws_error("ws proxy connect failed: http://user:secret@127.0.0.1:7897 timed out");
        assert!(!sanitized_proxy_err.contains("secret"));
        assert!(!sanitized_proxy_err.contains("7897"));

        // Cancelled task must never overwrite shared status_tx after cancellation
        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    #[tokio::test]
    async fn test_cancelled_anomaly_ws_task_never_overwrites_new_stream_status() {
        let (tx, _rx) = mpsc::channel(8);
        let (status_tx, status_rx) = watch::channel(AnomalyWsStatus::default());
        let old_cancel = CancellationToken::new();

        // Bind and close immediately so accept returns, or point to an unreachable port
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ws");
        let addr = listener.local_addr().expect("addr");
        drop(listener);

        let old_handle = spawn_anomaly_ws_stream_with_idle_timeout_and_status(
            vec![format!("ws://{addr}/market/stream")],
            ProxyMode::DirectFirstAuto,
            250_000.0,
            Duration::from_millis(200),
            tx,
            Some(status_tx.clone()),
            old_cancel.clone(),
        );
        old_cancel.cancel();
        status_tx.send_modify(|st| {
            st.connected = true;
            st.active_endpoint = "fstream.binance.com/market".to_string();
            st.last_error = None;
        });
        let _ = tokio::time::timeout(Duration::from_secs(2), old_handle).await;

        let st = status_rx.borrow().clone();
        assert!(st.connected, "cancelled old WS task must not overwrite new stream connected=true");
        assert!(st.last_error.is_none(), "cancelled old WS task must not overwrite last_error");
    }

    #[tokio::test]
    #[ignore = "hits live Binance endpoints; run manually for real surface verification"]
    async fn test_live_binance_futures_mark_price_ws_and_open_interest() {
        use crate::{DerivativesClient, EndpointPool, DEFAULT_FAPI_ENDPOINTS};

        let fapi_urls: Vec<String> = DEFAULT_FAPI_ENDPOINTS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let pool = Arc::new(
            EndpointPool::new(fapi_urls, ProxyMode::DirectFirstAuto, Duration::from_secs(6))
                .unwrap(),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);
        let ov = client
            .fetch_derivatives_overview("BTCUSDT", "5m", &[], &[], None)
            .await
            .expect("live BTCUSDT derivatives overview");
        println!(
            "LIVE_VERIFY REST BTCUSDT mark_price={:.2} index={:.2} funding_pct={:.4}% oi_usdt={:.0}",
            ov.mark_price, ov.index_price, ov.funding_rate_pct, ov.current_oi_usdt
        );
        assert!(ov.mark_price > 0.0);
        assert!(ov.current_oi_usdt > 0.0);

        // Verify WS combined stream connects cleanly with @markPrice@1s included
        let urls = build_futures_market_ws_urls("BTCUSDT", "15m");
        assert!(urls.iter().all(|u| u.contains("btcusdt@markPrice@1s")));
        let (tx, mut rx) = mpsc::channel::<FuturesWsEvent>(64);
        let cancel = CancellationToken::new();
        let handle = spawn_futures_market_ws_stream(
            urls,
            ProxyMode::DirectFirstAuto,
            tx,
            cancel.clone(),
        );
        let ev = tokio::time::timeout(Duration::from_secs(6), rx.recv())
            .await
            .expect("live futures WS event timeout")
            .expect("live futures WS event");
        println!("LIVE_VERIFY WS first event: {ev:?}");
        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    #[tokio::test]
    async fn test_immediate_close_without_frames_triggers_reconnect_backoff() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ws");
        let addr = listener.local_addr().expect("addr");
        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_srv = accepts.clone();
        let srv_cancel = CancellationToken::new();
        let srv_cancel_bg = srv_cancel.clone();

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = srv_cancel_bg.cancelled() => break,
                    res = listener.accept() => {
                        if let Ok((stream, _)) = res {
                            accepts_srv.fetch_add(1, Ordering::SeqCst);
                            tokio::spawn(async move {
                                if let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await {
                                    let _ = ws.close(None).await;
                                }
                            });
                        }
                    }
                }
            }
        });

        let (tx, _rx) = broadcast::channel(8);
        let cancel = CancellationToken::new();
        let handle = spawn_mini_ticker_stream_with_idle_timeout(
            vec![format!("ws://{addr}/ws")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(30),
            tx,
            cancel.clone(),
        );

        tokio::time::sleep(Duration::from_millis(700)).await;
        cancel.cancel();
        srv_cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;

        let total_accepts = accepts.load(Ordering::SeqCst);
        assert!(
            (1..=4).contains(&total_accepts),
            "rapid-disconnect backoff must throttle reconnects (got {total_accepts} accepts in 700ms)"
        );
    }

    #[test]
    fn test_coin_m_force_order_uses_contract_face_value_instead_of_price_times_qty() {
        // BTCUSD_PERP: 1 contract = $100 USD -> 235 contracts = $23,500 (not 235 * 49,767.4 = $11.695M)
        let btc_coin_m = r#"{"stream":"!forceOrder@arr","data":{"e":"forceOrder","E":1796454000000,"o":{"s":"BTCUSD_PERP","S":"SELL","o":"LIMIT","q":"235.0","p":"49767.4","ap":"49767.4","X":"FILLED","T":1796454000005}}}"#;
        let parsed_btc = parse_anomaly_ws_frame(btc_coin_m, 250_000.0).expect("btcusd_perp frame");
        match parsed_btc {
            AnomalyWsEvent::Liquidation(l) => {
                assert_eq!(l.symbol, "BTCUSD_PERP");
                assert!(
                    (l.notional_usdt - 23_500.0).abs() < 1e-6,
                    "BTCUSD_PERP 235 contracts must equal $23,500, got {}",
                    l.notional_usdt
                );
            }
            _ => panic!("expected Liquidation"),
        }

        // ETHUSD_PERP: 1 contract = $10 USD -> 319 contracts = $3,190 (not 319 * 1,484.84 = $473.66K)
        let eth_coin_m = r#"{"stream":"!forceOrder@arr","data":{"e":"forceOrder","E":1796454000000,"o":{"s":"ethusd_perp","S":"BUY","o":"LIMIT","q":"319.0","p":"1484.84","ap":"1484.84","X":"FILLED","T":1796454000010}}}"#;
        let parsed_eth = parse_anomaly_ws_frame(eth_coin_m, 250_000.0).expect("ethusd_perp frame");
        match parsed_eth {
            AnomalyWsEvent::Liquidation(l) => {
                assert_eq!(l.symbol, "ETHUSD_PERP");
                assert!(
                    (l.notional_usdt - 3_190.0).abs() < 1e-6,
                    "ETHUSD_PERP 319 contracts must equal $3,190, got {}",
                    l.notional_usdt
                );
            }
            _ => panic!("expected Liquidation"),
        }

        // Coin-M quarterly delivery contract SOLUSD_260327: 1 contract = $10 USD -> 20 contracts = $200
        let sol_delivery = r#"{"stream":"!forceOrder@arr","data":{"e":"forceOrder","E":1796454000000,"o":{"s":"SOLUSD_260327","S":"SELL","o":"LIMIT","q":"20","p":"61.078","ap":"61.078","X":"FILLED","T":1796454000020}}}"#;
        let parsed_sol = parse_anomaly_ws_frame(sol_delivery, 250_000.0).expect("solusd delivery frame");
        match parsed_sol {
            AnomalyWsEvent::Liquidation(l) => {
                assert_eq!(l.symbol, "SOLUSD_260327");
                assert!(
                    (l.notional_usdt - 200.0).abs() < 1e-6,
                    "SOLUSD_260327 20 contracts must equal $200, got {}",
                    l.notional_usdt
                );
            }
            _ => panic!("expected Liquidation"),
        }

        // USD-M contracts still use price * qty
        let eth_usdt = r#"{"stream":"!forceOrder@arr","data":{"e":"forceOrder","E":1796454000000,"o":{"s":"ETHUSDT","S":"SELL","o":"LIMIT","q":"10","p":"3000.0","ap":"3000.0","X":"FILLED","T":1796454000030}}}"#;
        let parsed_usdm = parse_anomaly_ws_frame(eth_usdt, 250_000.0).expect("ethusdt frame");
        match parsed_usdm {
            AnomalyWsEvent::Liquidation(l) => {
                assert!((l.notional_usdt - 30_000.0).abs() < 1e-6);
            }
            _ => panic!("expected Liquidation"),
        }
    }

    #[test]
    fn test_force_order_uses_last_filled_qty_filters_unfilled_and_parses_string_ts() {
        // Partial fill #1: original q=100, last filled l=2, accumulated z=2 -> must use l=2 ($180k, not $9M)
        let partial_1 = r#"{"stream":"!forceOrder@arr","data":{"e":"forceOrder","E":"1796454000000","o":{"s":"btcusdt","S":"sell","o":"LIMIT","q":"100.0","l":"2.0","z":"2.0","p":"90000.0","ap":"90000.0","X":"PARTIALLY_FILLED","T":"1796454000005"}}}"#;
        let ev1 = parse_anomaly_ws_frame(partial_1, 250_000.0).expect("partial 1");
        match ev1 {
            AnomalyWsEvent::Liquidation(l) => {
                assert_eq!(l.symbol, "BTCUSDT");
                assert_eq!(l.side, "SELL");
                assert!((l.qty - 2.0).abs() < 1e-9);
                assert!((l.notional_usdt - 180_000.0).abs() < 1e-6);
                assert_eq!(l.timestamp_ms, 1_796_454_000_005);
            }
            _ => panic!("expected Liquidation"),
        }

        // Partial fill #2: original q=100, last filled l=3, accumulated z=5 -> must use l=3 ($270k)
        let partial_2 = r#"{"stream":"!forceOrder@arr","data":{"e":"forceOrder","E":1796454001000,"o":{"s":"BTCUSDT","S":"SELL","o":"LIMIT","q":"100.0","l":"3.0","z":"5.0","p":"90000.0","ap":"90000.0","X":"PARTIALLY_FILLED","T":1796454001005}}}"#;
        let ev2 = parse_anomaly_ws_frame(partial_2, 250_000.0).expect("partial 2");
        match ev2 {
            AnomalyWsEvent::Liquidation(l) => {
                assert!((l.qty - 3.0).abs() < 1e-9);
                assert!((l.notional_usdt - 270_000.0).abs() < 1e-6);
            }
            _ => panic!("expected Liquidation"),
        }

        // Unfilled NEW / EXPIRED (l=0) must be ignored
        let unfilled_new = r#"{"stream":"!forceOrder@arr","data":{"e":"forceOrder","E":1796454002000,"o":{"s":"BTCUSDT","S":"SELL","o":"LIMIT","q":"100.0","l":"0","z":"0","p":"90000.0","ap":"0","X":"NEW","T":1796454002005}}}"#;
        assert!(parse_anomaly_ws_frame(unfilled_new, 250_000.0).is_none());

        let expired_zero_fill = r#"{"stream":"!forceOrder@arr","data":{"e":"forceOrder","E":1796454003000,"o":{"s":"BTCUSDT","S":"SELL","o":"LIMIT","q":"100.0","l":"0","z":"5.0","p":"90000.0","ap":"90000.0","X":"EXPIRED","T":1796454003005}}}"#;
        assert!(parse_anomaly_ws_frame(expired_zero_fill, 250_000.0).is_none());

        // NEW without l must also be ignored
        let new_no_l = r#"{"stream":"!forceOrder@arr","data":{"e":"forceOrder","E":1796454003500,"o":{"s":"BTCUSDT","S":"SELL","o":"LIMIT","q":"100.0","p":"90000.0","ap":"90000.0","X":"NEW","T":1796454003505}}}"#;
        assert!(parse_anomaly_ws_frame(new_no_l, 250_000.0).is_none());

        // Fallback to z when l is omitted or null on valid PARTIALLY_FILLED/FILLED status
        let only_z = r#"{"stream":"!forceOrder@arr","data":{"e":"forceOrder","E":1796454004000,"o":{"s":"BTCUSDT","S":"SELL","o":"LIMIT","q":"100.0","l":null,"z":"4.0","p":"90000.0","ap":"90000.0","X":"PARTIALLY_FILLED","T":1796454004005}}}"#;
        let ev_z = parse_anomaly_ws_frame(only_z, 250_000.0).expect("only_z");
        match ev_z {
            AnomalyWsEvent::Liquidation(l) => assert!((l.qty - 4.0).abs() < 1e-9),
            _ => panic!("expected Liquidation"),
        }

        // aggTrade string timestamp T/E must also parse
        let agg_str_ts = r#"{"stream":"btcusdt@aggTrade","data":{"e":"aggTrade","E":"1796454005000","s":"btcusdt","p":"90000.0","q":"5.0","T":"1796454005005","m":false}}"#;
        match parse_anomaly_ws_frame(agg_str_ts, 250_000.0).expect("aggTrade string ts") {
            AnomalyWsEvent::WhaleAggTrade(w) => {
                assert_eq!(w.symbol, "BTCUSDT");
                assert_eq!(w.timestamp_ms, 1_796_454_005_005);
            }
            _ => panic!("expected WhaleAggTrade"),
        }
    }

    #[test]
    fn test_parse_mini_ticker_frame_filters_invalid_prices_uppercases_and_parses_string_e() {
        let raw = r#"[
            {"e":"24hrMiniTicker","E":"1700000001000","s":"btcusdt","c":"95000.5","o":"94000.0","h":"96000.0","l":"93000.0","q":"1000000.0"},
            {"e":"24hrMiniTicker","E":1700000001001,"s":"ZEROUSDT","c":"0","o":"10.0","h":"10.0","l":"10.0","q":"100.0"},
            {"e":"24hrMiniTicker","E":1700000001002,"s":"NEGUSDT","c":"-5.0","o":"10.0","h":"10.0","l":"10.0","q":"100.0"},
            {"e":"24hrMiniTicker","E":1700000001003,"s":"NEGVOLUSDT","c":"10.0","o":"10.0","h":"10.0","l":"10.0","q":"-1.0"},
            {"e":"24hrMiniTicker","E":1700000001004,"s":"NEGOPENUSDT","c":"10.0","o":"-1.0","h":"10.0","l":"10.0","q":"10.0"}
        ]"#;
        let ticks = parse_mini_ticker_frame(raw);
        assert_eq!(ticks.len(), 1, "only valid positive tick should pass, got {:?}", ticks);
        assert_eq!(ticks[0].symbol, "BTCUSDT");
        assert_eq!(ticks[0].event_time_ms, 1_700_000_001_000);
    }

    #[tokio::test]
    async fn test_futures_ws_sends_active_ping_and_emits_reconnect_status() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ws");
        let addr = listener.local_addr().expect("addr");
        let ping_seen = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let ping_seen_srv = std::sync::Arc::clone(&ping_seen);

        let srv_handle = tokio::spawn(async move {
            // Connection #1: observe active client Ping, then close to trigger reconnect.
            if let Ok((stream, _)) = listener.accept().await {
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
                while tokio::time::Instant::now() < deadline {
                    match tokio::time::timeout(Duration::from_millis(300), ws.next()).await {
                        Ok(Some(Ok(Message::Ping(payload)))) => {
                            ping_seen_srv.store(true, std::sync::atomic::Ordering::SeqCst);
                            let _ = ws.send(Message::Pong(payload)).await;
                            let _ = ws.close(None).await;
                            break;
                        }
                        Ok(Some(Ok(_))) => {}
                        _ => break,
                    }
                }
            }
            // Connection #2: emit a markPriceUpdate frame so reconnect_count & last_frame_at_ms update.
            if let Ok((stream, _)) = listener.accept().await {
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let frame = r#"{"stream":"btcusdt@markPrice@1s","data":{"e":"markPriceUpdate","E":1700000005000,"s":"BTCUSDT","p":"95100.5","r":"0.0001","T":1700003600000}}"#;
                let _ = ws.send(Message::Text(frame.into())).await;
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        });

        let (tx, mut rx) = mpsc::channel(8);
        let (status_tx, mut status_rx) = watch::channel(FuturesWsStatus::default());
        let cancel = CancellationToken::new();
        let handle = spawn_futures_market_ws_stream_with_idle_and_status(
            vec![format!("ws://{addr}/stream")],
            ProxyMode::DirectFirstAuto,
            Duration::from_millis(80),
            tx,
            Some(status_tx),
            cancel.clone(),
        );

        let ev = tokio::time::timeout(Duration::from_secs(4), rx.recv())
            .await
            .expect("futures ws recv timeout")
            .expect("futures ws event");
        match ev {
            FuturesWsEvent::MarkPrice(mp) => {
                assert_eq!(mp.symbol, "BTCUSDT");
                assert!((mp.mark_price - 95_100.5).abs() < 1e-6);
            }
            other => panic!("expected MarkPrice event, got {other:?}"),
        }

        // Wait briefly for status updates to flush after reconnect & frame receipt.
        let _ = tokio::time::timeout(Duration::from_millis(500), status_rx.changed()).await;
        let st = status_rx.borrow().clone();
        assert!(
            ping_seen.load(std::sync::atomic::Ordering::SeqCst),
            "expected WS stream to proactively send Ping before idle rotate"
        );
        assert!(st.connected);
        assert!(!st.reconnecting);
        assert!(
            st.reconnect_count >= 1,
            "expected reconnect_count >= 1 after first drop, got {:?}",
            st
        );
        assert!(st.last_frame_at_ms.is_some());

        cancel.cancel();
        let _ = handle.await;
        let _ = srv_handle.await;
    }

    #[test]
    fn test_reset_ws_prefer_fallback_proxy_clears_sticky_flag() {
        WS_PREFER_FALLBACK_PROXY.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Ok(mut guard) = WS_FALLBACK_PROXY_SIG.write() {
            *guard = Some("http://127.0.0.1:7890".to_string());
        }
        reset_ws_prefer_fallback_proxy();
        assert!(!WS_PREFER_FALLBACK_PROXY.load(std::sync::atomic::Ordering::SeqCst));
        assert!(WS_FALLBACK_PROXY_SIG.read().unwrap().is_none());
    }

    #[test]
    fn test_parse_proxy_url_spec_accepts_socks5h_and_rejects_bare_socks() {
        let ok = parse_proxy_url_spec("socks5h://alice:pw@127.0.0.1:1080")
            .expect("socks5h must be accepted");
        assert_eq!(ok.scheme, ProxyScheme::Socks5);
        assert!(
            parse_proxy_url_spec("socks://127.0.0.1:1080").is_err(),
            "ambiguous bare socks:// must be rejected consistently across crates"
        );
    }

    #[tokio::test]
    async fn test_system_proxy_invalid_spec_fails_closed_without_direct_ws_fallback() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Arc;

        let direct_hits = Arc::new(AtomicUsize::new(0));
        let direct_hits_srv = Arc::clone(&direct_hits);
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind direct");
        let addr = listener.local_addr().expect("addr");
        let srv = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                direct_hits_srv.fetch_add(1, Ordering::SeqCst);
                let _ = tokio_tungstenite::accept_async(stream).await;
            }
        });

        let bad_env_res = resolve_system_proxy_spec_with(
            |k| (k == "HTTPS_PROXY").then(|| "socks://127.0.0.1:1080".to_string()),
            || None,
        );
        assert!(bad_env_res.is_err(), "invalid env proxy must return Err");

        let bad_reg_res =
            resolve_system_proxy_spec_with(|_| None, || Some("http=127.0.0.1:bad_port".to_string()));
        assert!(bad_reg_res.is_err(), "invalid registry proxy must return Err");

        let err = match connect_ws_system_proxy_with_spec(
            &format!("ws://{addr}/ws/!miniTicker@arr"),
            Duration::from_secs(2),
            bad_env_res,
        )
        .await
        {
            Ok(_) => panic!("invalid SystemProxy spec must fail closed"),
            Err(e) => e,
        };
        assert!(err.contains("invalid system proxy"), "got: {err}");
        assert_eq!(
            direct_hits.load(Ordering::SeqCst),
            0,
            "invalid SystemProxy spec must never fall back to direct WS"
        );

        srv.abort();
    }

    #[test]
    fn test_macos_scutil_proxy_spec_prefers_https_then_http_then_socks() {
        use crate::endpoints::parse_macos_scutil_proxy_output;

        let all_three = parse_macos_scutil_proxy_output(
            "<dictionary> {\n  HTTPEnable : 1\n  HTTPProxy : 127.0.0.1\n  HTTPPort : 7890\n  HTTPSEnable : 1\n  HTTPSProxy : 127.0.0.1\n  HTTPSPort : 7891\n  SOCKSEnable : 1\n  SOCKSProxy : 127.0.0.1\n  SOCKSPort : 7892\n}",
        );
        let spec_https = macos_scutil_proxy_spec_from(all_three).expect("https spec");
        assert_eq!(spec_https.scheme, ProxyScheme::Http);
        assert_eq!(spec_https.port, 7891);

        let socks_only = parse_macos_scutil_proxy_output(
            "<dictionary> {\n  HTTPEnable : 0\n  HTTPSEnable : 0\n  SOCKSEnable : 1\n  SOCKSProxy : 127.0.0.1\n  SOCKSPort : 1080\n}",
        );
        let spec_socks = macos_scutil_proxy_spec_from(socks_only).expect("socks spec");
        assert_eq!(spec_socks.scheme, ProxyScheme::Socks5);
        assert_eq!(spec_socks.port, 1080);

        let ipv6_http = parse_macos_scutil_proxy_output(
            "<dictionary> {\n  HTTPEnable : 1\n  HTTPProxy : ::1\n  HTTPPort : 7890\n}",
        );
        let spec_v6 = macos_scutil_proxy_spec_from(ipv6_http).expect("ipv6 http spec");
        assert_eq!(spec_v6.host, "::1");
        assert_eq!(spec_v6.port, 7890);

        assert!(macos_scutil_proxy_spec_from(None).is_none());
    }

    #[tokio::test]
    async fn test_ws_hot_loop_does_not_deadlock_ping_pong_when_channel_full() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ws");
        let addr = listener.local_addr().expect("addr");
        let pong_received = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let pong_srv = std::sync::Arc::clone(&pong_received);

        let srv = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let frame = r#"{"stream":"btcusdt@markPrice@1s","data":{"e":"markPriceUpdate","E":1700000005000,"s":"BTCUSDT","p":"95100.5","r":"0.0001","T":1700003600000}}"#;
                // Send 5 frames to saturate capacity=1 channel (no receiver draining)
                for _ in 0..5 {
                    let _ = ws.send(Message::Text(frame.into())).await;
                }
                let _ = ws.send(Message::Ping(vec![7, 8, 9].into())).await;
                let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
                while tokio::time::Instant::now() < deadline {
                    match tokio::time::timeout(Duration::from_millis(200), ws.next()).await {
                        Ok(Some(Ok(Message::Pong(p)))) if p.as_ref() == [7, 8, 9] => {
                            pong_srv.store(true, std::sync::atomic::Ordering::SeqCst);
                            break;
                        }
                        Ok(Some(Ok(_))) => {}
                        _ => break,
                    }
                }
            }
        });

        let (tx, _rx) = mpsc::channel(1); // intentionally un-drained!
        let cancel = CancellationToken::new();
        let handle = spawn_futures_market_ws_stream_with_idle_and_status(
            vec![format!("ws://{addr}/stream")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(10),
            tx,
            None,
            cancel.clone(),
        );

        let _ = srv.await;
        assert!(
            pong_received.load(std::sync::atomic::Ordering::SeqCst),
            "WS read loop must respond to Ping even when downstream mpsc channel is full"
        );
        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    #[tokio::test]
    async fn test_mini_ticker_and_futures_ws_rotate_when_server_only_sends_pong() {
        let silent_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind silent");
        let silent_addr = silent_listener.local_addr().expect("silent addr");
        tokio::spawn(async move {
            if let Ok((stream, _)) = silent_listener.accept().await {
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                while let Some(Ok(msg)) = ws.next().await {
                    if let Message::Ping(p) = msg {
                        let _ = ws.send(Message::Pong(p)).await;
                    }
                }
            }
        });

        let active_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind active");
        let active_addr = active_listener.local_addr().expect("active addr");
        tokio::spawn(async move {
            if let Ok((stream, _)) = active_listener.accept().await {
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let payload = r#"[{"s":"BTCUSDT","c":"44850.5","o":"44000.0","h":"45100.0","l":"43500.0","q":"123456789.0","E":1796554300000}]"#;
                let _ = ws.send(Message::Text(payload.into())).await;
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        });

        let (tx, mut rx) = broadcast::channel(8);
        let cancel = CancellationToken::new();
        let handle = spawn_mini_ticker_stream_with_idle_timeout(
            vec![
                format!("ws://{silent_addr}/ws/!miniTicker@arr"),
                format!("ws://{active_addr}/ws/!miniTicker@arr"),
            ],
            ProxyMode::DirectFirstAuto,
            Duration::from_millis(120),
            tx,
            cancel.clone(),
        );

        let batch = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("must rotate away from pong-only silent miniTicker mirror")
            .expect("tick batch");
        assert_eq!(batch[0].symbol, "BTCUSDT");

        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    #[tokio::test]
    async fn test_direct_first_ws_connect_does_not_hit_proxy_twice_on_same_url() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Arc;

        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let proxy_hits_srv = Arc::clone(&proxy_hits);
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                proxy_hits_srv.fetch_add(1, Ordering::SeqCst);
                let _ = s.shutdown().await;
            }
        });

        let dead_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind dead");
        let dead_addr = dead_listener.local_addr().expect("dead addr");
        drop(dead_listener);

        let proxy_url = format!("http://{proxy_addr}");
        let proxy_spec = parse_proxy_url_spec(&proxy_url).expect("proxy spec");
        WS_PREFER_FALLBACK_PROXY.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = WS_FALLBACK_PROXY_SIG.write() {
            *guard = Some(proxy_url.clone());
        }
        WS_FALLBACK_SET_EPOCH_SECS.store(now_epoch_secs(), Ordering::SeqCst);

        let res = connect_ws_direct_first_with_proxy_state(
            &format!("ws://{dead_addr}/ws"),
            Duration::from_millis(400),
            Duration::from_millis(400),
            Some(proxy_url),
            Some(proxy_spec),
        )
        .await;
        assert!(res.is_err());
        assert_eq!(
            proxy_hits.load(Ordering::SeqCst),
            1,
            "failed proxy-first attempt must NOT retry proxy a second time on the same target_url"
        );
    }

    #[test]
    fn test_build_ws_root_cert_store_preserves_webpki_and_adds_native_custom_ca() {
        const TEST_CA_DER: &[u8] = &[
            0x30, 0x82, 0x01, 0x8d, 0x30, 0x82, 0x01, 0x33, 0xa0, 0x03, 0x02, 0x01, 0x02, 0x02,
            0x14, 0x55, 0x89, 0x9f, 0x96, 0x77, 0xd1, 0xe3, 0x48, 0x42, 0x93, 0x4b, 0xdb, 0x10,
            0x5e, 0x92, 0x93, 0x10, 0x78, 0x18, 0xec, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48,
            0xce, 0x3d, 0x04, 0x03, 0x02, 0x30, 0x1c, 0x31, 0x1a, 0x30, 0x18, 0x06, 0x03, 0x55,
            0x04, 0x03, 0x0c, 0x11, 0x42, 0x43, 0x4d, 0x2d, 0x54, 0x65, 0x73, 0x74, 0x2d, 0x50,
            0x72, 0x6f, 0x78, 0x79, 0x2d, 0x43, 0x41, 0x30, 0x1e, 0x17, 0x0d, 0x32, 0x36, 0x31,
            0x32, 0x31, 0x31, 0x30, 0x31, 0x30, 0x36, 0x32, 0x31, 0x5a, 0x17, 0x0d, 0x33, 0x36,
            0x31, 0x32, 0x30, 0x38, 0x30, 0x31, 0x30, 0x36, 0x32, 0x31, 0x5a, 0x30, 0x1c, 0x31,
            0x1a, 0x30, 0x18, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x11, 0x42, 0x43, 0x4d, 0x2d,
            0x54, 0x65, 0x73, 0x74, 0x2d, 0x50, 0x72, 0x6f, 0x78, 0x79, 0x2d, 0x43, 0x41, 0x30,
            0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08,
            0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00, 0x04, 0xf5, 0x83,
            0x3a, 0x1c, 0xf3, 0x0e, 0x1a, 0xba, 0x06, 0xb9, 0x04, 0x1b, 0x7b, 0x72, 0x43, 0x16,
            0x82, 0x87, 0xaa, 0xde, 0x88, 0x4f, 0x25, 0x38, 0x0c, 0x2e, 0x10, 0x96, 0x96, 0xa4,
            0x11, 0xe0, 0xe2, 0x1a, 0x30, 0x72, 0xda, 0x67, 0x47, 0xee, 0x06, 0x5d, 0x9c, 0xad,
            0xea, 0x6a, 0xf2, 0xfc, 0xd3, 0x17, 0xb5, 0xe4, 0xb0, 0xd4, 0x66, 0xe4, 0xd5, 0x29,
            0xa1, 0xd4, 0x0f, 0x1b, 0x99, 0x94, 0xa3, 0x53, 0x30, 0x51, 0x30, 0x1d, 0x06, 0x03,
            0x55, 0x1d, 0x0e, 0x04, 0x16, 0x04, 0x14, 0x5c, 0x61, 0x9d, 0x0d, 0x61, 0xf4, 0xd6,
            0xd6, 0x08, 0xce, 0x2e, 0xe2, 0x5e, 0xdd, 0x27, 0xd2, 0x19, 0x8b, 0x7c, 0x6e, 0x30,
            0x1f, 0x06, 0x03, 0x55, 0x1d, 0x23, 0x04, 0x18, 0x30, 0x16, 0x80, 0x14, 0x5c, 0x61,
            0x9d, 0x0d, 0x61, 0xf4, 0xd6, 0xd6, 0x08, 0xce, 0x2e, 0xe2, 0x5e, 0xdd, 0x27, 0xd2,
            0x19, 0x8b, 0x7c, 0x6e, 0x30, 0x0f, 0x06, 0x03, 0x55, 0x1d, 0x13, 0x01, 0x01, 0xff,
            0x04, 0x05, 0x30, 0x03, 0x01, 0x01, 0xff, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48,
            0xce, 0x3d, 0x04, 0x03, 0x02, 0x03, 0x48, 0x00, 0x30, 0x45, 0x02, 0x21, 0x00, 0xeb,
            0x21, 0x31, 0x4a, 0xfc, 0x53, 0x5b, 0x7b, 0xa7, 0x4b, 0x2d, 0x39, 0xe8, 0xa4, 0xf5,
            0x8f, 0x9f, 0x77, 0x2a, 0xed, 0xc3, 0x39, 0x74, 0xd2, 0xce, 0x94, 0x1e, 0xd6, 0x2b,
            0x97, 0x07, 0x14, 0x02, 0x20, 0x26, 0x37, 0xd7, 0x06, 0x6b, 0xde, 0x44, 0xfb, 0x68,
            0x7a, 0xa1, 0x09, 0x10, 0xfe, 0xcc, 0x7b, 0x27, 0xdb, 0xbc, 0xb6, 0x6e, 0x2c, 0xf8,
            0xac, 0x6f, 0xb6, 0xe3, 0x2c, 0x1c, 0xed, 0x47, 0xe8,
        ];
        ensure_rustls_provider();
        let baseline = build_ws_root_cert_store(std::iter::empty());
        let with_custom = build_ws_root_cert_store(std::iter::once(
            rustls_pki_types::CertificateDer::from(TEST_CA_DER.to_vec()),
        ));
        assert_eq!(with_custom.len(), baseline.len() + 1);
        let _cfg = shared_ws_tls_config();
    }

    #[tokio::test]
    async fn test_ws_system_proxy_honors_bypass_list_and_routes_non_bypassed() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Arc;

        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let proxy_hits_srv = Arc::clone(&proxy_hits);
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let proxy_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                proxy_hits_srv.fetch_add(1, Ordering::SeqCst);
                let _ = s.shutdown().await;
            }
        });

        let direct_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind direct");
        let direct_addr = direct_listener.local_addr().expect("direct addr");
        let direct_srv = tokio::spawn(async move {
            if let Ok((stream, _)) = direct_listener.accept().await {
                let _ = tokio_tungstenite::accept_async(stream).await;
            }
        });

        let resolved = crate::endpoints::ResolvedSystemProxy {
            https_proxy: Some(format!("http://{proxy_addr}")),
            bypass_rules: vec!["127.0.0.1".into(), "*.local".into()],
            signature: Some(format!("http={proxy_addr}")),
            ..crate::endpoints::ResolvedSystemProxy::default()
        };

        // 1) Bypassed host connects direct without touching proxy
        let bypassed_url = format!("ws://{direct_addr}/ws");
        let spec_res = system_proxy_spec_from_resolved(&resolved, &bypassed_url);
        assert!(spec_res.as_ref().unwrap().is_none());
        let (_ws, via_proxy) =
            connect_ws_system_proxy_with_spec(&bypassed_url, Duration::from_secs(2), spec_res)
                .await
                .expect("bypassed ws should connect direct");
        assert!(!via_proxy);
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 0);

        // 2) Non-bypassed Binance host resolves to proxy spec and attempts proxy connection
        let non_bypassed = "wss://fstream.binance.com/market/ws/!miniTicker@arr";
        let remote_spec = system_proxy_spec_from_resolved(&resolved, non_bypassed);
        assert!(remote_spec.as_ref().unwrap().is_some());
        let _ = connect_ws_system_proxy_with_spec(non_bypassed, Duration::from_secs(2), remote_spec)
            .await;
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 1);

        proxy_srv.abort();
        direct_srv.abort();
    }

    #[tokio::test]
    async fn test_issue_574_ws_no_0ms_tight_loop_and_futures_error_context_and_pong_timeout() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Arc;

        // 1) Server sends 1 valid frame and immediately closes: must NOT spin 0ms reconnect storm
        let storm_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind storm");
        let storm_addr = storm_listener.local_addr().expect("storm addr");
        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_srv = Arc::clone(&accepts);
        let storm_srv = tokio::spawn(async move {
            while let Ok((stream, _)) = storm_listener.accept().await {
                accepts_srv.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    if let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await {
                        let frame = r#"{"stream":"btcusdt@markPrice@1s","data":{"e":"markPriceUpdate","E":1700000005000,"s":"BTCUSDT","p":"95100.5","r":"0.0001","T":1700003600000}}"#;
                        let _ = ws.send(Message::Text(frame.into())).await;
                        let _ = ws.close(None).await;
                    }
                });
            }
        });

        let (tx1, _rx1) = mpsc::channel(16);
        let cancel1 = CancellationToken::new();
        let h1 = spawn_futures_market_ws_stream_with_idle_and_status(
            vec![format!("ws://{storm_addr}/stream")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(10),
            tx1,
            None,
            cancel1.clone(),
        );
        tokio::time::sleep(Duration::from_millis(350)).await;
        cancel1.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), h1).await;
        storm_srv.abort();
        let count = accepts.load(Ordering::SeqCst);
        assert!(
            count <= 2,
            "quick disconnect after 1 frame must apply backoff instead of 0ms tight loop, got {count} accepts"
        );

        // 2) Futures WS error on dead port must NOT misattribute to 强平实时流
        let dead_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind dead");
        let dead_addr = dead_listener.local_addr().expect("dead addr");
        drop(dead_listener);
        let (tx2, _rx2) = mpsc::channel(8);
        let (st_tx2, mut st_rx2) = watch::channel(FuturesWsStatus::default());
        let cancel2 = CancellationToken::new();
        let h2 = spawn_futures_market_ws_stream_with_idle_and_status(
            vec![format!("ws://{dead_addr}/stream")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(10),
            tx2,
            Some(st_tx2),
            cancel2.clone(),
        );
        let _ = tokio::time::timeout(Duration::from_secs(2), st_rx2.changed()).await;
        let err_msg = st_rx2.borrow().last_error.clone().unwrap_or_default();
        cancel2.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), h2).await;
        assert!(
            !err_msg.contains("强平实时流"),
            "futures WS error must not say 强平实时流, got: {err_msg}"
        );

        // 3) Silent peer ignoring Ping (half-open TCP not polling/replying) must disconnect on Pong timeout BEFORE idle_rotate
        let silent_pong_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind silent");
        let silent_pong_addr = silent_pong_listener.local_addr().expect("silent addr");
        let silent_srv = tokio::spawn(async move {
            if let Ok((stream, _)) = silent_pong_listener.accept().await {
                if let Ok(_ws) = tokio_tungstenite::accept_async(stream).await {
                    // Hold socket open without draining or sending Pong (simulates half-open blackhole)
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        });
        let (tx3, _rx3) = mpsc::channel(8);
        let (st_tx3, mut st_rx3) = watch::channel(FuturesWsStatus::default());
        let cancel3 = CancellationToken::new();
        let h3 = spawn_futures_market_ws_stream_with_idle_and_status(
            vec![format!("ws://{silent_pong_addr}/stream")],
            ProxyMode::DirectFirstAuto,
            Duration::from_millis(1_200),
            tx3,
            Some(st_tx3),
            cancel3.clone(),
        );
        let started = tokio::time::Instant::now();
        let mut saw_pong_timeout = false;
        while started.elapsed() < Duration::from_millis(1_150) {
            if tokio::time::timeout(Duration::from_millis(150), st_rx3.changed())
                .await
                .is_ok()
            {
                let st = st_rx3.borrow().clone();
                if st
                    .last_error
                    .as_deref()
                    .is_some_and(|e| e.contains("Pong"))
                {
                    saw_pong_timeout = true;
                    break;
                }
            }
        }
        cancel3.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), h3).await;
        silent_srv.abort();
        assert!(
            saw_pong_timeout,
            "silent peer ignoring Ping must trigger Pong timeout before 1200ms idle_rotate"
        );

        // 4) Anomaly stream invalid JSON frame must NOT trigger 0ms tight loop or reset backoff
        let bad_anom_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind bad anom");
        let bad_anom_addr = bad_anom_listener.local_addr().expect("bad anom addr");
        let anom_accepts = Arc::new(AtomicUsize::new(0));
        let anom_accepts_srv = Arc::clone(&anom_accepts);
        let bad_anom_srv = tokio::spawn(async move {
            while let Ok((stream, _)) = bad_anom_listener.accept().await {
                anom_accepts_srv.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    if let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await {
                        let _ = ws.send(Message::Text(r#"{"code":-1,"msg":"bad"}"#.into())).await;
                        let _ = ws.close(None).await;
                    }
                });
            }
        });
        let (ax, _arx) = mpsc::channel(8);
        let acancel = CancellationToken::new();
        let ah = spawn_anomaly_ws_stream_with_idle_timeout_and_status(
            vec![format!("ws://{bad_anom_addr}/market/stream")],
            ProxyMode::DirectFirstAuto,
            250_000.0,
            Duration::from_secs(10),
            ax,
            None,
            acancel.clone(),
        );
        tokio::time::sleep(Duration::from_millis(350)).await;
        acancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), ah).await;
        bad_anom_srv.abort();
        let anom_count = anom_accepts.load(Ordering::SeqCst);
        assert!(
            anom_count <= 2,
            "anomaly stream invalid frame must not spin 0ms tight loop, got {anom_count} accepts"
        );

        // 5) Proxy config errors preserve readability instead of generic handshake failure
        let cfg_err = sanitize_ws_error("unsupported proxy scheme: socks");
        assert!(cfg_err.contains("配置无效"), "got: {cfg_err}");

        // 6) Per-stream sticky proxy isolation & 2-failure threshold + global reset epoch
        let s1 = WsProxyStickyState::new();
        let s2 = WsProxyStickyState::new();
        let sig = Some("http://127.0.0.1:7890".to_string());
        s1.record_proxy_success(sig.clone());
        s2.record_proxy_success(sig.clone());
        // Single failure on s1 does NOT wipe s1 immediately or touch s2
        s1.record_proxy_failure();
        assert!(s1.is_preferring_for(&sig));
        assert!(s2.is_preferring_for(&sig));
        // Second failure clears s1 only, s2 stays isolated
        s1.record_proxy_failure();
        assert!(!s1.is_preferring_for(&sig));
        assert!(s2.is_preferring_for(&sig));
        // Global reset clears s2 via epoch
        reset_ws_prefer_fallback_proxy();
        assert!(!s2.is_preferring_for(&sig));
    }

    #[test]
    fn test_issue_627_ws_custom_proxy_port_and_http_only_proxy() {
        assert!(
            parse_proxy_url_spec("http://127.0.0.1").is_err(),
            "ws_ticker parse_proxy_url_spec must require explicit port just like endpoints.rs"
        );
        let p80 = parse_proxy_url_spec("http://127.0.0.1:80").expect("explicit :80 must succeed");
        assert_eq!(p80.port, 80);
        let p443 = parse_proxy_url_spec("https://127.0.0.1:443").expect("explicit :443 must succeed");
        assert_eq!(p443.port, 443);
        let http_only = crate::endpoints::ResolvedSystemProxy {
            http_proxy: Some("http://127.0.0.1:7890".to_string()),
            signature: Some("http=http://127.0.0.1:7890".to_string()),
            ..crate::endpoints::ResolvedSystemProxy::default()
        };
        let wss_spec =
            system_proxy_spec_from_resolved(&http_only, "wss://fstream.binance.com/ws/!forceOrder@arr")
                .expect("http-only resolved must not error");
        assert!(
            wss_spec.is_none(),
            "HTTP_PROXY alone must NOT route wss:// when HTTPS_PROXY/ALL_PROXY is unset (align with reqwest)"
        );
        let ws_spec = system_proxy_spec_from_resolved(&http_only, "ws://127.0.0.1:9000/ws")
            .expect("ws:// should resolve http_proxy");
        assert!(ws_spec.is_some());
    }

    #[tokio::test]
    async fn test_issue_636_ws_anomaly_total_liq_not_inflated_when_channel_full() {
        let (tx, _rx) = mpsc::channel::<AnomalyWsEvent>(1);
        let (status_tx, status_rx) = watch::channel(AnomalyWsStatus::default());
        let cancel = CancellationToken::new();
        let frame = r#"{"stream":"!forceOrder@arr","data":{"e":"forceOrder","E":1700000001000,"o":{"s":"BTCUSDT","S":"SELL","X":"FILLED","l":"1.5","ap":"50000","T":1700000001000}}}"#;

        let out1 = process_anomaly_payload(frame, 100_000.0, &tx, Some(&status_tx), &cancel).await;
        assert!(matches!(out1, AnomalyPayloadOutcome::ParsedEvent));
        let out2 = process_anomaly_payload(frame, 100_000.0, &tx, Some(&status_tx), &cancel).await;
        assert!(matches!(out2, AnomalyPayloadOutcome::ParsedEvent));

        let st = status_rx.borrow().clone();
        assert_eq!(
            st.total_liq_events, 1,
            "total_liq_events must only count events actually enqueued, not dropped events"
        );
        assert_eq!(
            st.dropped_events, 1,
            "dropped_events must record exact full-channel drops"
        );
    }

    #[tokio::test]
    async fn test_issue_627_and_636_ws_direct_first_invalid_error_and_futures_dropped_frames() {
        // 1) DirectFirstAuto surfaces invalid_error instead of swallowing it as "no fallback proxy"
        let dead_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind dead");
        let dead_addr = dead_listener.local_addr().expect("dead addr");
        drop(dead_listener);

        let invalid_resolved = crate::endpoints::ResolvedSystemProxy {
            invalid_error: Some("invalid system proxy env HTTPS_PROXY".into()),
            ..crate::endpoints::ResolvedSystemProxy::default()
        };
        let no_proxy_reason = system_proxy_spec_from_resolved(
            &invalid_resolved,
            &format!("ws://{dead_addr}/ws"),
        )
        .err();
        let sticky = WsProxyStickyState::new();
        let err = match connect_ws_direct_first_with_sticky_state(
            &format!("ws://{dead_addr}/ws"),
            Duration::from_millis(200),
            Duration::from_millis(200),
            None,
            None,
            &sticky,
            no_proxy_reason,
        )
        .await
        {
            Err(e) => e,
            Ok(_) => panic!("must fail when direct dead and proxy invalid"),
        };
        assert!(
            err.contains("invalid system proxy"),
            "DirectFirstAuto must preserve invalid_error when direct fails, got: {err}"
        );
        let ui_msg = sanitize_ws_error(&err);
        assert!(ui_msg.contains("配置无效"), "got: {ui_msg}");

        // 2) forward_futures_ws_event records dropped_frames & resync_seq on full channel
        let (tx, _rx) = mpsc::channel::<FuturesWsEvent>(1);
        let (st_tx, st_rx) = watch::channel(FuturesWsStatus::default());
        let cancel = CancellationToken::new();
        let mut last_log = None;
        let mut last_resync = None;
        let depth_ev = FuturesWsEvent::Depth(bcm_core::OrderBookSnapshot {
            symbol: "BTCUSDT".into(),
            bids: Vec::new(),
            asks: Vec::new(),
            updated_at_ms: 1,
        });
        assert!(forward_futures_ws_event(
            depth_ev.clone(),
            &tx,
            Some(&st_tx),
            &cancel,
            &mut last_log,
            &mut last_resync
        ));
        assert!(forward_futures_ws_event(
            depth_ev.clone(),
            &tx,
            Some(&st_tx),
            &cancel,
            &mut last_log,
            &mut last_resync
        ));
        // Second drop within 1s debounces resync_seq at 1 instead of bursting REST backfills
        assert!(forward_futures_ws_event(
            depth_ev,
            &tx,
            Some(&st_tx),
            &cancel,
            &mut last_log,
            &mut last_resync
        ));
        let st = st_rx.borrow().clone();
        assert_eq!(st.dropped_frames, 2);
        assert_eq!(st.resync_seq, 1);
    }
}
