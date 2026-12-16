use bcm_binance::endpoints::{
    apply_backoff_jitter, jitter_duration_ms, parse_binance_ban_until_secs,
    parse_retry_after_header_secs,
};
use bcm_binance::futures_api::FuturesServerClock;
use bcm_binance::personal_api::sign_hmac_sha256_hex;
use bcm_binance::{ProxyHttpClients, SharedProxyHttpClient};
use bcm_core::{
    decimals_from_step, default_symbol_trade_spec, effective_precision, quantize_to_step,
    PositionSideLabel, ProxyMode, SymbolTradeSpec,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, OnceLock, RwLock as StdRwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
#[cfg(feature = "ts-export")]
use ts_rs::TS;

pub const BINANCE_FUTURES_TESTNET_URL: &str = "https://testnet.binancefuture.com";

static TESTNET_HTTP_POOL: SharedProxyHttpClient = SharedProxyHttpClient::new();

const TESTNET_CLOCK_REFRESH_MS: i64 = 300_000;
const TESTNET_CLOCK_RETRY_COOLDOWN_MS: i64 = 15_000;
const MAX_TESTNET_INLINE_RETRY_SECS: u64 = 10;
const MAX_TESTNET_TOTAL_INLINE_WAIT_SECS: u64 = 10;

#[derive(Default)]
struct SharedTestnetTimeState {
    clock: FuturesServerClock,
    ban_until: StdRwLock<Option<Instant>>,
    rate_limit_until: StdRwLock<Option<Instant>>,
}

impl SharedTestnetTimeState {
    fn active_ban_until(&self) -> Option<Instant> {
        let now = Instant::now();
        self.ban_until
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .filter(|until| *until > now)
    }

    fn set_ban_cooldown(&self, secs: u64) {
        let clamped = secs.clamp(5, 300);
        let candidate = Instant::now() + Duration::from_secs(clamped);
        let mut guard = self.ban_until.write().unwrap_or_else(|p| p.into_inner());
        match *guard {
            Some(existing) if existing >= candidate => {}
            _ => *guard = Some(candidate),
        }
    }

    fn active_rate_limit_until(&self) -> Option<Instant> {
        let now = Instant::now();
        self.rate_limit_until
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .filter(|until| *until > now)
    }

    fn set_rate_limit_gate(&self, duration: Duration) {
        let candidate = Instant::now() + duration;
        let mut guard = self
            .rate_limit_until
            .write()
            .unwrap_or_else(|p| p.into_inner());
        match *guard {
            Some(existing) if existing >= candidate => {}
            _ => *guard = Some(candidate),
        }
    }
}

type PositionModeCache = StdRwLock<HashMap<(String, u64), Arc<AtomicU8>>>;

static SHARED_TESTNET_TIME_MAP: OnceLock<StdRwLock<HashMap<String, Arc<SharedTestnetTimeState>>>> =
    OnceLock::new();
static SHARED_TESTNET_POS_MODE_MAP: OnceLock<PositionModeCache> = OnceLock::new();

fn api_key_fingerprint(api_key: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in api_key.trim().as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn shared_time_state(base_url: &str) -> Arc<SharedTestnetTimeState> {
    let map = SHARED_TESTNET_TIME_MAP.get_or_init(|| StdRwLock::new(HashMap::new()));
    if let Ok(guard) = map.read() {
        if let Some(existing) = guard.get(base_url) {
            return existing.clone();
        }
    }
    let mut guard = map.write().unwrap_or_else(|p| p.into_inner());
    if guard.len() >= 64 && !guard.contains_key(base_url) {
        guard.clear();
    }
    guard
        .entry(base_url.to_string())
        .or_insert_with(|| Arc::new(SharedTestnetTimeState::default()))
        .clone()
}

fn shared_position_mode(base_url: &str, api_key: &str) -> Arc<AtomicU8> {
    let key = (base_url.to_string(), api_key_fingerprint(api_key));
    let map = SHARED_TESTNET_POS_MODE_MAP.get_or_init(|| StdRwLock::new(HashMap::new()));
    if let Ok(guard) = map.read() {
        if let Some(existing) = guard.get(&key) {
            return existing.clone();
        }
    }
    let mut guard = map.write().unwrap_or_else(|p| p.into_inner());
    if guard.len() >= 64 && !guard.contains_key(&key) {
        guard.clear();
    }
    guard
        .entry(key)
        .or_insert_with(|| Arc::new(AtomicU8::new(0)))
        .clone()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct TestnetPosition {
    pub symbol: String,
    pub side: PositionSideLabel,
    pub qty: f64,
    pub entry_price: f64,
    pub mark_price: f64,
    pub unrealized_pnl_usdt: f64,
    pub leverage: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
#[serde(default)]
pub struct TestnetOrderReceipt {
    pub symbol: String,
    pub client_order_id: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub entry_order_id: i64,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub stop_order_id: Option<i64>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub tp_order_id: Option<i64>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(type = "string | null"))]
    pub tp_error: Option<String>,
    pub executed_qty: f64,
    pub avg_price: f64,
}

impl Default for TestnetOrderReceipt {
    fn default() -> Self {
        Self {
            symbol: String::new(),
            client_order_id: String::new(),
            entry_order_id: 0,
            stop_order_id: None,
            tp_order_id: None,
            tp_error: None,
            executed_qty: 0.0,
            avg_price: 0.0,
        }
    }
}

/// Structured failure variants for Testnet order/stop workflows so callers know whether
/// Testnet remains flat, holds its prior protected position, or has an unprotected exposure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestnetOrderError {
    InvalidInput(String),
    EntryRejected(String),
    StopRejectedCompensated {
        entry_order_id: i64,
        stop_error: String,
        close_order_id: Option<i64>,
        close_avg_price: Option<String>,
    },
    StopRejectedCompensationFailed {
        entry_order_id: i64,
        stop_error: String,
        close_error: String,
    },
    PartialReduceIncomplete {
        last_order_id: i64,
        executed_qty: String,
        avg_price: Option<String>,
        cause: String,
    },
}

impl TestnetOrderError {
    pub fn partial_reduce_fill(&self) -> Option<(f64, f64)> {
        if let Self::PartialReduceIncomplete {
            executed_qty,
            avg_price,
            ..
        } = self
        {
            let qty = executed_qty.parse::<f64>().ok().filter(|q| q.is_finite() && *q > 0.0)?;
            let px = avg_price
                .as_deref()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|p| p.is_finite() && *p > 0.0)
                .unwrap_or(0.0);
            Some((qty, px))
        } else {
            None
        }
    }
}

impl fmt::Display for TestnetOrderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg) => write!(f, "{msg}"),
            Self::EntryRejected(err) => write!(f, "Testnet 市价开仓失败: {err}"),
            Self::StopRejectedCompensated {
                entry_order_id,
                stop_error,
                close_order_id,
                ..
            } => {
                let close_label = close_order_id
                    .map(|id| format!("，平仓单号 {id}"))
                    .unwrap_or_default();
                write!(
                    f,
                    "Testnet 保护止损单(STOP_MARKET)失败 ({stop_error})，已立即对该标的补偿平仓（开仓单号 {entry_order_id}{close_label}）"
                )
            }
            Self::StopRejectedCompensationFailed {
                entry_order_id,
                stop_error,
                close_error,
            } => write!(
                f,
                "Testnet 保护止损单(STOP_MARKET)失败 ({stop_error}) 且补偿平仓失败 ({close_error})，请立即人工检查裸奔持仓（开仓单号 {entry_order_id}）"
            ),
            Self::PartialReduceIncomplete {
                executed_qty,
                avg_price,
                cause,
                ..
            } => {
                let px_label = avg_price
                    .as_deref()
                    .map(|p| format!("，均价 {p}"))
                    .unwrap_or_default();
                write!(
                    f,
                    "Testnet 分片减仓部分成交后中断（已成交 qty={executed_qty}{px_label}）: {cause}"
                )
            }
        }
    }
}

impl std::error::Error for TestnetOrderError {}

/// Signed Testnet market order + STOP_MARKET (+ optional TAKE_PROFIT_MARKET) protective order payload.
pub struct TestnetOrderRequest<'a> {
    pub symbol: &'a str,
    pub side: PositionSideLabel,
    pub qty: f64,
    pub stop_price: f64,
    pub take_profit_price: Option<f64>,
    pub client_order_id: &'a str,
    pub spec: Option<&'a SymbolTradeSpec>,
    pub reference_price: Option<f64>,
}

struct PreparedOrderParams<'a> {
    sym_upper: String,
    side: PositionSideLabel,
    spec: SymbolTradeSpec,
    qty_str: String,
    quantized_qty: f64,
    stop_price_str: String,
    tp_price_str: Option<String>,
    order_side: &'static str,
    stop_side: &'static str,
    client_order_id: String,
    authoritative_spec: Option<&'a SymbolTradeSpec>,
}

#[derive(Debug, Clone)]
enum SignedRequestError {
    TransportUncertain(String),
    HttpServerOrUncertain(String),
    DuplicateClientOrderId(String),
    RateLimited(String),
    Rejected(String),
}

impl SignedRequestError {
    fn may_have_landed_on_entry(&self) -> bool {
        matches!(
            self,
            Self::TransportUncertain(_)
                | Self::HttpServerOrUncertain(_)
                | Self::DuplicateClientOrderId(_)
        )
    }

    fn may_have_landed_on_follow_up(&self) -> bool {
        matches!(
            self,
            Self::TransportUncertain(_) | Self::DuplicateClientOrderId(_)
        )
    }

    fn into_message(self) -> String {
        match self {
            Self::TransportUncertain(m)
            | Self::HttpServerOrUncertain(m)
            | Self::DuplicateClientOrderId(m)
            | Self::RateLimited(m)
            | Self::Rejected(m) => m,
        }
    }
}

impl PreparedOrderParams<'_> {
    fn position_side_str(&self) -> &'static str {
        match self.side {
            PositionSideLabel::Long => "LONG",
            PositionSideLabel::Short => "SHORT",
        }
    }
}

#[derive(Clone, Copy)]
enum MarketOrderKind {
    Entry,
    PyramidAdd,
    ReduceOnly,
}

impl MarketOrderKind {
    fn order_side(self, prep: &PreparedOrderParams<'_>) -> &'static str {
        match self {
            Self::Entry | Self::PyramidAdd => prep.order_side,
            Self::ReduceOnly => prep.stop_side,
        }
    }

    fn is_reduce_only(self) -> bool {
        matches!(self, Self::ReduceOnly)
    }

    fn label_zh(self) -> &'static str {
        match self {
            Self::Entry => "市价开仓",
            Self::PyramidAdd => "市价加码",
            Self::ReduceOnly => "减半平仓",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TestnetBalanceInfo {
    pub wallet_balance: f64,
    pub available_balance: f64,
    pub cross_un_pnl: Option<f64>,
}

/// Strictly isolated executor targeting ONLY `testnet.binancefuture.com` (or localhost test mocks).
pub struct TestnetExecutor {
    base_url: String,
    clients: ProxyHttpClients,
    is_loopback: bool,
    shared_time: Arc<SharedTestnetTimeState>,
}

impl TestnetExecutor {
    fn parse_and_validate_base_url(custom_base_url: Option<&str>) -> Result<(String, bool), String> {
        let base = custom_base_url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(BINANCE_FUTURES_TESTNET_URL)
            .trim_end_matches('/')
            .to_string();

        let parsed = reqwest::Url::parse(&base)
            .map_err(|_| "Testnet URL 格式无效，请核对地址后重试".to_string())?;
        let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
        let is_loopback = host == "127.0.0.1" || host == "localhost";
        let allowed = host == "testnet.binancefuture.com" || is_loopback;
        if !allowed {
            return Err(format!(
                "安全拦截：TestnetExecutor 拒绝连接非测试网域名 ({host})，实盘资金已被硬隔离"
            ));
        }
        bcm_core::validate_https_or_loopback_parts(
            parsed.scheme(),
            parsed.host_str(),
            !parsed.username().is_empty() || parsed.password().is_some(),
            "Testnet URL",
        )?;
        Ok((base, is_loopback))
    }

    fn from_clients(base_url: String, is_loopback: bool, clients: ProxyHttpClients) -> Self {
        let shared_time = shared_time_state(&base_url);
        Self {
            base_url,
            clients,
            is_loopback,
            shared_time,
        }
    }

    pub fn new(custom_base_url: Option<&str>) -> Result<Self, String> {
        Self::new_with_proxy(custom_base_url, &ProxyMode::DirectFirstAuto)
    }

    pub fn new_with_proxy(
        custom_base_url: Option<&str>,
        proxy_mode: &ProxyMode,
    ) -> Result<Self, String> {
        let (base, is_loopback) = Self::parse_and_validate_base_url(custom_base_url)?;
        let clients = TESTNET_HTTP_POOL
            .get_or_build(proxy_mode, Duration::from_secs(10), None)
            .map_err(|_| "Testnet HTTP 客户端初始化失败，请检查代理配置".to_string())?;
        Ok(Self::from_clients(base, is_loopback, clients))
    }

    pub async fn new_async(custom_base_url: Option<&str>) -> Result<Self, String> {
        Self::new_with_proxy_async(custom_base_url, &ProxyMode::DirectFirstAuto).await
    }

    pub async fn new_with_proxy_async(
        custom_base_url: Option<&str>,
        proxy_mode: &ProxyMode,
    ) -> Result<Self, String> {
        let (base, is_loopback) = Self::parse_and_validate_base_url(custom_base_url)?;
        let clients = TESTNET_HTTP_POOL
            .get_or_build_async(proxy_mode, Duration::from_secs(10), None)
            .await
            .map_err(|_| "Testnet HTTP 客户端初始化失败，请检查代理配置".to_string())?;
        Ok(Self::from_clients(base, is_loopback, clients))
    }

    pub fn proxy_mode(&self) -> &ProxyMode {
        self.clients.proxy_mode()
    }

    async fn sync_server_time(&self) -> Result<(), String> {
        let url = format!("{}/fapi/v1/time", self.base_url);
        let t0 = FuturesServerClock::local_now_ms();
        let resp = match self
            .clients
            .send_request_with_fallback(&url, |c| c.get(&url).timeout(Duration::from_secs(3)))
            .await
        {
            Ok(r) => r,
            Err(e) => {
                self.shared_time.clock.record_failure();
                return Err(format!(
                    "Testnet 校时请求失败: {}",
                    bcm_core::sanitize_error_for_ui(&e.without_url().to_string())
                ));
            }
        };
        if !resp.status().is_success() {
            self.shared_time.clock.record_failure();
            return Err(format!("Testnet 校时 HTTP {}", resp.status()));
        }
        let json: Value = match bcm_binance::read_response_json_limited(
            resp,
            bcm_binance::MAX_ONCHAIN_RESPONSE_BYTES,
        )
        .await
        {
            Ok(v) => v,
            Err(e) => {
                self.shared_time.clock.record_failure();
                return Err(format!(
                    "Testnet 校时响应解析失败: {}",
                    bcm_core::sanitize_error_for_ui(&e)
                ));
            }
        };
        let t1 = FuturesServerClock::local_now_ms();
        if let Some(srv_ms) = json.get("serverTime").and_then(|v| v.as_i64()) {
            let mid = t0.saturating_add(t1.saturating_sub(t0) / 2);
            self.shared_time
                .clock
                .record_success(srv_ms.saturating_sub(mid));
        } else {
            self.shared_time.clock.record_failure();
        }
        Ok(())
    }

    async fn wait_rate_limit_gates(
        &self,
        total_inline_wait: &mut Duration,
    ) -> Result<(), SignedRequestError> {
        if let Some(until) = self.shared_time.active_ban_until() {
            let rem_secs = until
                .saturating_duration_since(Instant::now())
                .as_secs()
                .max(1);
            return Err(SignedRequestError::RateLimited(format!(
                "Testnet HTTP 418: 测试网出口冷却中（剩余 {rem_secs} 秒），请稍后再试"
            )));
        }
        let max_total = Duration::from_secs(MAX_TESTNET_TOTAL_INLINE_WAIT_SECS);
        loop {
            if let Some(until) = self.shared_time.active_ban_until() {
                let rem_secs = until
                    .saturating_duration_since(Instant::now())
                    .as_secs()
                    .max(1);
                return Err(SignedRequestError::RateLimited(format!(
                    "Testnet HTTP 418: 测试网出口冷却中（剩余 {rem_secs} 秒），请稍后再试"
                )));
            }
            let Some(until) = self.shared_time.active_rate_limit_until() else {
                return Ok(());
            };
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(());
            }
            let remaining_budget = max_total.saturating_sub(*total_inline_wait);
            if remaining > Duration::from_secs(MAX_TESTNET_INLINE_RETRY_SECS)
                || remaining.saturating_add(Duration::from_millis(120)) > remaining_budget
            {
                let rem_secs = remaining.as_secs().max(1);
                return Err(SignedRequestError::RateLimited(format!(
                    "Testnet HTTP 429: 限流冷却剩余 {rem_secs} 秒，请稍后再试"
                )));
            }
            let max_jitter = remaining_budget
                .saturating_sub(remaining)
                .as_millis()
                .min(900) as u64;
            let wait = remaining.saturating_add(jitter_duration_ms(
                120.min(max_jitter),
                max_jitter.max(120),
            ));
            tokio::time::sleep(wait).await;
            *total_inline_wait = total_inline_wait.saturating_add(wait);
        }
    }

    async fn signed_request(
        &self,
        method: reqwest::Method,
        path: &str,
        params: &[(&str, String)],
        api_key: &str,
        api_secret: &str,
    ) -> Result<Value, String> {
        self.signed_request_classified(method, path, params, api_key, api_secret)
            .await
            .map_err(SignedRequestError::into_message)
    }

    async fn signed_request_classified(
        &self,
        method: reqwest::Method,
        path: &str,
        params: &[(&str, String)],
        api_key: &str,
        api_secret: &str,
    ) -> Result<Value, SignedRequestError> {
        let key = api_key.trim();
        let secret = api_secret.trim();
        if key.is_empty() || secret.is_empty() {
            return Err(SignedRequestError::Rejected(
                "请先配置 Binance Futures Testnet API Key 与 Secret".into(),
            ));
        }
        let is_idempotent = matches!(method, reqwest::Method::GET | reqwest::Method::HEAD);
        let max_429_retries = if is_idempotent { 2usize } else { 1usize };
        let max_total_wait = Duration::from_secs(MAX_TESTNET_TOTAL_INLINE_WAIT_SECS);
        let mut total_inline_wait = Duration::ZERO;
        let mut retry_429_count = 0usize;
        let mut resynced_1021 = false;

        self.wait_rate_limit_gates(&mut total_inline_wait).await?;
        if !self.is_loopback
            && self
                .shared_time
                .clock
                .needs_refresh(TESTNET_CLOCK_REFRESH_MS, TESTNET_CLOCK_RETRY_COOLDOWN_MS)
        {
            if let Err(sync_err) = self.sync_server_time().await {
                eprintln!("[bcm-strategy] testnet sync_server_time failed: {sync_err}");
            }
        }

        loop {
            self.wait_rate_limit_gates(&mut total_inline_wait).await?;

            let build_signed_url = || {
                let now_ms = self.shared_time.clock.server_now_ms();
                let mut query_parts: Vec<String> = params
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect();
                query_parts.push("recvWindow=5000".into());
                query_parts.push(format!("timestamp={now_ms}"));
                let query = query_parts.join("&");
                let sig = sign_hmac_sha256_hex(secret, &query);
                format!("{}{path}?{query}&signature={sig}", self.base_url)
            };
            let url = build_signed_url();

            let resp = if is_idempotent {
                self.clients
                    .send_request_with_fallback(&url, |c| {
                        let fresh_url = build_signed_url();
                        c.request(method.clone(), &fresh_url)
                            .header("X-MBX-APIKEY", key)
                    })
                    .await
            } else {
                self.clients
                    .send_non_idempotent_with_connect_fallback(&url, |c| {
                        let fresh_url = build_signed_url();
                        c.request(method.clone(), &fresh_url)
                            .header("X-MBX-APIKEY", key)
                    })
                    .await
            }
            .map_err(|e| {
                SignedRequestError::TransportUncertain(format!(
                    "Testnet 请求失败: {}",
                    bcm_core::sanitize_error_for_ui(&e.without_url().to_string())
                ))
            })?;

            let status = resp.status();
            let now_unix_secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let parsed_retry_after = parse_retry_after_header_secs(resp.headers(), now_unix_secs);
            let body_text = bcm_binance::read_response_text_limited(
                resp,
                bcm_binance::MAX_ONCHAIN_RESPONSE_BYTES,
            )
            .await
            .map_err(|err| {
                SignedRequestError::TransportUncertain(format!(
                    "Testnet 响应读取失败（HTTP {status}）: {}",
                    bcm_core::sanitize_error_for_ui(&err)
                ))
            })?;

            if status.as_u16() == 418 {
                let cooldown_secs = parsed_retry_after.unwrap_or(60).clamp(5, 300);
                self.shared_time.set_ban_cooldown(cooldown_secs);
                return Err(SignedRequestError::RateLimited(format!(
                    "Testnet HTTP 418: 测试网接口临时限流封禁（冷却 {cooldown_secs} 秒），请稍后再试"
                )));
            }
            if status.as_u16() == 429 {
                let wait_secs = parsed_retry_after.unwrap_or(2).clamp(1, 60);
                self.shared_time
                    .set_rate_limit_gate(Duration::from_secs(wait_secs));
                let jittered_delay = apply_backoff_jitter(Duration::from_secs(wait_secs));
                let remaining_budget = max_total_wait.saturating_sub(total_inline_wait);
                if retry_429_count < max_429_retries
                    && wait_secs <= MAX_TESTNET_INLINE_RETRY_SECS
                    && jittered_delay <= remaining_budget
                {
                    retry_429_count += 1;
                    tokio::time::sleep(jittered_delay).await;
                    total_inline_wait = total_inline_wait.saturating_add(jittered_delay);
                    continue;
                }
                return Err(SignedRequestError::RateLimited(format!(
                    "Testnet HTTP 429: 请求过于频繁（建议等待 {wait_secs} 秒），已触发限流退避"
                )));
            }

            let parsed_json = serde_json::from_str::<Value>(&body_text);
            if !status.is_success() {
                if let Ok(ref body) = parsed_json {
                    let code = body.get("code").and_then(|v| v.as_i64());
                    if code == Some(-1021) && !resynced_1021 {
                        resynced_1021 = true;
                        if let Err(sync_err) = self.sync_server_time().await {
                            return Err(SignedRequestError::Rejected(format!(
                                "Testnet 时间戳偏移 (-1021) 且校时失败: {}",
                                bcm_core::sanitize_error_for_ui(&sync_err)
                            )));
                        }
                        continue;
                    }
                    if code == Some(-1003) {
                        let raw_msg = body
                            .get("msg")
                            .and_then(|v| v.as_str())
                            .unwrap_or("too many requests");
                        let msg = bcm_core::sanitize_error_for_ui(raw_msg);
                        let now_ms = now_unix_secs.saturating_mul(1000);
                        let parsed_ban = parse_binance_ban_until_secs(raw_msg, now_ms)
                            .or(parsed_retry_after);
                        if raw_msg.to_ascii_lowercase().contains("banned") {
                            let cooldown_secs = parsed_ban.unwrap_or(60).clamp(5, 300);
                            self.shared_time.set_ban_cooldown(cooldown_secs);
                            return Err(SignedRequestError::RateLimited(format!(
                                "Testnet HTTP {status} (code=-1003，冷却 {cooldown_secs} 秒): {msg}"
                            )));
                        }
                        let wait_secs = parsed_ban.unwrap_or(2).clamp(1, 60);
                        self.shared_time
                            .set_rate_limit_gate(Duration::from_secs(wait_secs));
                        return Err(SignedRequestError::RateLimited(format!(
                            "Testnet HTTP {status} (code=-1003): {msg}"
                        )));
                    }
                    if matches!(code, Some(-4061) | Some(-1106)) {
                        shared_position_mode(&self.base_url, key).store(0, Ordering::Release);
                    }
                    let msg = bcm_core::sanitize_error_for_ui(
                        body.get("msg")
                            .and_then(|v| v.as_str())
                            .unwrap_or("unknown error"),
                    );
                    let formatted = match code {
                        Some(c) => format!("Testnet HTTP {status} (code={c}): {msg}"),
                        None => format!("Testnet HTTP {status}: {msg}"),
                    };
                    if code == Some(-4116) {
                        return Err(SignedRequestError::DuplicateClientOrderId(formatted));
                    }
                    if status.is_server_error() {
                        return Err(SignedRequestError::HttpServerOrUncertain(formatted));
                    }
                    return Err(SignedRequestError::Rejected(formatted));
                }
                let formatted = format!(
                    "Testnet HTTP {status}: 上游返回非 JSON 异常响应，请稍后重试"
                );
                if status.is_server_error() {
                    return Err(SignedRequestError::TransportUncertain(formatted));
                }
                return Err(SignedRequestError::Rejected(formatted));
            }

            return parsed_json.map_err(|_| {
                SignedRequestError::HttpServerOrUncertain(format!(
                    "Testnet 返回体格式异常（HTTP {status}），请稍后重试"
                ))
            });
        }
    }

    async fn reconcile_order_by_client_id(
        &self,
        api_key: &str,
        api_secret: &str,
        symbol: &str,
        client_order_id: &str,
    ) -> Result<Option<Value>, String> {
        let mut last_err = String::new();
        for attempt in 0..2 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(120)).await;
            }
            match self
                .signed_request_classified(
                    reqwest::Method::GET,
                    "/fapi/v1/order",
                    &[
                        ("symbol", symbol.to_string()),
                        ("origClientOrderId", client_order_id.to_string()),
                    ],
                    api_key,
                    api_secret,
                )
                .await
            {
                Ok(val) => return Ok(Some(val)),
                Err(SignedRequestError::Rejected(msg)) if msg.contains("code=-2013") => {
                    return Ok(None);
                }
                Err(err) => {
                    last_err = err.into_message();
                }
            }
        }
        Err(last_err)
    }

    async fn submit_order_with_reconcile(
        &self,
        api_key: &str,
        api_secret: &str,
        symbol: &str,
        client_order_id: &str,
        params: &[(&str, String)],
        reconcile_on_http_5xx_json: bool,
    ) -> Result<Value, String> {
        match self
            .signed_request_classified(
                reqwest::Method::POST,
                "/fapi/v1/order",
                params,
                api_key,
                api_secret,
            )
            .await
        {
            Ok(val) => Ok(val),
            Err(err)
                if (reconcile_on_http_5xx_json && err.may_have_landed_on_entry())
                    || (!reconcile_on_http_5xx_json && err.may_have_landed_on_follow_up()) =>
            {
                let err_msg = err.into_message();
                match self
                    .reconcile_order_by_client_id(api_key, api_secret, symbol, client_order_id)
                    .await
                {
                    Ok(Some(found)) => Ok(found),
                    Ok(None) => Err(err_msg),
                    Err(q_err) => Err(format!(
                        "{err_msg} (origClientOrderId={client_order_id} 查单对账失败: {q_err})"
                    )),
                }
            }
            Err(err) => Err(err.into_message()),
        }
    }

    async fn fetch_is_hedge_mode(
        &self,
        api_key: &str,
        api_secret: &str,
    ) -> Result<bool, TestnetOrderError> {
        let mode_slot = shared_position_mode(&self.base_url, api_key);
        match mode_slot.load(Ordering::Acquire) {
            1 => return Ok(false),
            2 => return Ok(true),
            _ => {}
        }
        match self
            .signed_request(
                reqwest::Method::GET,
                "/fapi/v1/positionSide/dual",
                &[],
                api_key,
                api_secret,
            )
            .await
        {
            Ok(val) => {
                let is_hedge = val
                    .get("dualSidePosition")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                mode_slot.store(if is_hedge { 2 } else { 1 }, Ordering::Release);
                Ok(is_hedge)
            }
            Err(err) => Err(TestnetOrderError::EntryRejected(format!(
                "查询 Testnet 持仓模式 (/fapi/v1/positionSide/dual) 失败: {err}"
            ))),
        }
    }

    pub async fn set_leverage(
        &self,
        api_key: &str,
        api_secret: &str,
        symbol: &str,
        leverage: u32,
    ) -> Result<u32, String> {
        let sym_upper = symbol.trim().to_ascii_uppercase();
        if sym_upper.is_empty() {
            return Err("交易对不能为空".into());
        }
        let lev = leverage.clamp(1, 20);
        let resp = self
            .signed_request(
                reqwest::Method::POST,
                "/fapi/v1/leverage",
                &[("symbol", sym_upper), ("leverage", lev.to_string())],
                api_key,
                api_secret,
            )
            .await?;
        let confirmed = resp
            .get("leverage")
            .and_then(parse_num)
            .filter(|v| v.is_finite() && *v >= 1.0)
            .map(|v| v.round().clamp(1.0, 125.0) as u32)
            .unwrap_or(lev);
        Ok(confirmed)
    }

    pub async fn fetch_usdt_balance_info(
        &self,
        api_key: &str,
        api_secret: &str,
    ) -> Result<TestnetBalanceInfo, String> {
        let rows = self
            .signed_request(reqwest::Method::GET, "/fapi/v2/balance", &[], api_key, api_secret)
            .await?;
        let arr = rows
            .as_array()
            .ok_or_else(|| "Testnet /fapi/v2/balance 返回非数组".to_string())?;
        for item in arr {
            if item.get("asset").and_then(|v| v.as_str()) == Some("USDT") {
                let wallet = item
                    .get("balance")
                    .or_else(|| item.get("crossWalletBalance"))
                    .or_else(|| item.get("availableBalance"))
                    .and_then(parse_num)
                    .unwrap_or(0.0);
                let avail = item
                    .get("availableBalance")
                    .or_else(|| item.get("balance"))
                    .and_then(parse_num)
                    .unwrap_or(0.0);
                let cross_un_pnl = item.get("crossUnPnl").and_then(parse_num);
                return Ok(TestnetBalanceInfo {
                    wallet_balance: wallet,
                    available_balance: avail,
                    cross_un_pnl,
                });
            }
        }
        Ok(TestnetBalanceInfo {
            wallet_balance: 0.0,
            available_balance: 0.0,
            cross_un_pnl: None,
        })
    }

    pub async fn fetch_usdt_balance(&self, api_key: &str, api_secret: &str) -> Result<f64, String> {
        Ok(self.fetch_usdt_balance_info(api_key, api_secret).await?.available_balance)
    }

    pub async fn fetch_open_positions(
        &self,
        api_key: &str,
        api_secret: &str,
    ) -> Result<Vec<TestnetPosition>, String> {
        let rows = self
            .signed_request(
                reqwest::Method::GET,
                "/fapi/v2/positionRisk",
                &[],
                api_key,
                api_secret,
            )
            .await?;
        let arr = rows
            .as_array()
            .ok_or_else(|| "Testnet /fapi/v2/positionRisk 返回非数组".to_string())?;
        let mut saw_hedge_side = false;
        let mut saw_both_side = false;
        let mut out = Vec::new();
        for row in arr {
            let amt = row.get("positionAmt").and_then(parse_num).unwrap_or(0.0);
            if !amt.is_finite() || amt.abs() <= 1e-9 {
                continue;
            }
            let sym = row
                .get("symbol")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_uppercase();
            if sym.is_empty() {
                continue;
            }
            let raw_pos_side = row
                .get("positionSide")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_uppercase();
            let side = match raw_pos_side.as_str() {
                "LONG" => {
                    saw_hedge_side = true;
                    PositionSideLabel::Long
                }
                "SHORT" => {
                    saw_hedge_side = true;
                    PositionSideLabel::Short
                }
                "BOTH" => {
                    saw_both_side = true;
                    if amt >= 0.0 {
                        PositionSideLabel::Long
                    } else {
                        PositionSideLabel::Short
                    }
                }
                _ => {
                    if amt >= 0.0 {
                        PositionSideLabel::Long
                    } else {
                        PositionSideLabel::Short
                    }
                }
            };
            let leverage = row
                .get("leverage")
                .and_then(parse_num)
                .filter(|v| v.is_finite() && *v >= 1.0)
                .map(|v| v.round().clamp(1.0, 125.0) as u32)
                .unwrap_or(1);
            out.push(TestnetPosition {
                symbol: sym,
                side,
                qty: amt.abs(),
                entry_price: row.get("entryPrice").and_then(parse_num).unwrap_or(0.0),
                mark_price: row.get("markPrice").and_then(parse_num).unwrap_or(0.0),
                unrealized_pnl_usdt: row.get("unRealizedProfit").and_then(parse_num).unwrap_or(0.0),
                leverage,
            });
        }
        if saw_hedge_side {
            shared_position_mode(&self.base_url, api_key).store(2, Ordering::Release);
        } else if saw_both_side {
            shared_position_mode(&self.base_url, api_key).store(1, Ordering::Release);
        }
        Ok(out)
    }

    fn prepare_order_params<'a>(
        req: &'a TestnetOrderRequest<'a>,
    ) -> Result<PreparedOrderParams<'a>, TestnetOrderError> {
        Self::prepare_order_params_for_kind(req, true, true)
    }

    fn prepare_order_params_for_kind<'a>(
        req: &'a TestnetOrderRequest<'a>,
        enforce_min_notional: bool,
        enforce_market_max_qty: bool,
    ) -> Result<PreparedOrderParams<'a>, TestnetOrderError> {
        let sym_upper = req.symbol.trim().to_ascii_uppercase();
        if sym_upper.is_empty() {
            return Err(TestnetOrderError::InvalidInput("交易对不能为空".into()));
        }
        if !req.qty.is_finite()
            || req.qty <= 0.0
            || !req.stop_price.is_finite()
            || req.stop_price <= 0.0
        {
            return Err(TestnetOrderError::InvalidInput(
                "Testnet 下单数量与止损价必须为正数".into(),
            ));
        }

        let spec = req
            .spec
            .cloned()
            .unwrap_or_else(|| default_symbol_trade_spec(&sym_upper));

        let eff_step = spec.effective_market_step_size();
        let eff_min_qty = spec.effective_market_min_qty();
        let eff_max_qty = spec.effective_market_max_qty();

        let qty_prec = effective_precision(eff_step, spec.quantity_precision);
        let quantized_qty = quantize_to_step(req.qty, eff_step, qty_prec);
        if !quantized_qty.is_finite() || quantized_qty <= 0.0 || quantized_qty < eff_min_qty {
            return Err(TestnetOrderError::InvalidInput(format!(
                "{sym_upper} 规整后下单量 ({quantized_qty}) 低于最小限制 ({eff_min_qty})"
            )));
        }
        if enforce_market_max_qty {
            if let Some(max_q) = eff_max_qty {
                if quantized_qty > max_q {
                    return Err(TestnetOrderError::InvalidInput(format!(
                        "{sym_upper} 规整后下单量 ({quantized_qty}) 超过市价最大限制 ({max_q})"
                    )));
                }
            }
        }
        if enforce_min_notional && spec.min_notional > 0.0 {
            if let Some(ref_px) = req.reference_price {
                if !ref_px.is_finite() || ref_px <= 0.0 {
                    return Err(TestnetOrderError::InvalidInput(format!(
                        "{sym_upper} 参考成交价无效 ({ref_px})"
                    )));
                }
                let notional = quantized_qty * ref_px;
                if !notional.is_finite() || notional < spec.min_notional {
                    return Err(TestnetOrderError::InvalidInput(format!(
                        "{sym_upper} 规整后名义价值 ({notional:.2}U) 低于最小门槛 ({:.2}U)",
                        spec.min_notional
                    )));
                }
            }
        }
        let fmt_prec = if spec
            .market_step_size
            .is_some_and(|m| m.is_finite() && m > spec.step_size)
        {
            decimals_from_step(eff_step)
        } else {
            qty_prec
        };
        let qty_str = format_with_precision(quantized_qty, fmt_prec);

        let quantized_stop = quantize_stop_price(req.stop_price, req.side, &spec);
        if !quantized_stop.is_finite() || quantized_stop <= 0.0 {
            return Err(TestnetOrderError::InvalidInput(format!(
                "{sym_upper} 规整后止损价无效 ({quantized_stop})"
            )));
        }
        let price_prec = effective_precision(spec.tick_size, spec.price_precision);
        let stop_price_str = format_with_precision(quantized_stop, price_prec);

        let tp_price_str = match req.take_profit_price {
            Some(tp) if tp.is_finite() && tp > 0.0 => {
                let valid_dir = match req.side {
                    PositionSideLabel::Long => tp > quantized_stop,
                    PositionSideLabel::Short => tp < quantized_stop,
                };
                if valid_dir {
                    let q_tp = quantize_tp_price(tp, req.side, &spec);
                    if q_tp.is_finite() && q_tp > 0.0 {
                        Some(format_with_precision(q_tp, price_prec))
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            _ => None,
        };

        let order_side = match req.side {
            PositionSideLabel::Long => "BUY",
            PositionSideLabel::Short => "SELL",
        };
        let stop_side = match req.side {
            PositionSideLabel::Long => "SELL",
            PositionSideLabel::Short => "BUY",
        };

        Ok(PreparedOrderParams {
            sym_upper,
            side: req.side,
            spec,
            qty_str,
            quantized_qty,
            stop_price_str,
            tp_price_str,
            order_side,
            stop_side,
            client_order_id: sanitize_client_order_id(req.client_order_id),
            authoritative_spec: req.spec,
        })
    }

    async fn submit_market_order(
        &self,
        api_key: &str,
        api_secret: &str,
        prep: &PreparedOrderParams<'_>,
        kind: MarketOrderKind,
        client_order_id: &str,
    ) -> Result<(i64, f64, f64), TestnetOrderError> {
        self.submit_market_order_slice(
            api_key,
            api_secret,
            prep,
            kind,
            &prep.qty_str,
            prep.quantized_qty,
            client_order_id,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn submit_market_order_slice(
        &self,
        api_key: &str,
        api_secret: &str,
        prep: &PreparedOrderParams<'_>,
        kind: MarketOrderKind,
        qty_str: &str,
        slice_qty: f64,
        client_order_id: &str,
    ) -> Result<(i64, f64, f64), TestnetOrderError> {
        let is_hedge = self.fetch_is_hedge_mode(api_key, api_secret).await?;
        let safe_cid = sanitize_client_order_id(client_order_id);
        let mut params = vec![
            ("symbol", prep.sym_upper.clone()),
            ("side", kind.order_side(prep).into()),
            ("type", "MARKET".into()),
            ("quantity", qty_str.to_string()),
            ("newOrderRespType", "RESULT".into()),
            ("newClientOrderId", safe_cid.clone()),
        ];
        if is_hedge {
            params.push(("positionSide", prep.position_side_str().into()));
        } else if kind.is_reduce_only() {
            params.push(("reduceOnly", "true".into()));
        }
        let mut entry = self
            .submit_order_with_reconcile(
                api_key,
                api_secret,
                &prep.sym_upper,
                &safe_cid,
                &params,
                true,
            )
            .await
            .map_err(TestnetOrderError::EntryRejected)?;

        let mut status_str = entry
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_uppercase();
        if matches!(status_str.as_str(), "EXPIRED" | "CANCELED" | "REJECTED") {
            return Err(TestnetOrderError::EntryRejected(format!(
                "{} {}未成交 (status={status_str})",
                prep.sym_upper,
                kind.label_zh()
            )));
        }

        let entry_order_id = entry.get("orderId").and_then(|v| v.as_i64()).unwrap_or(0);
        let mut exec_qty_opt = entry
            .get("executedQty")
            .and_then(parse_num)
            .filter(|&q| q.is_finite() && q >= 0.0);

        let needs_poll = matches!(status_str.as_str(), "NEW" | "PARTIALLY_FILLED")
            || exec_qty_opt.is_some_and(|q| q <= 0.0)
            || (exec_qty_opt.is_none() && status_str != "FILLED");
        if needs_poll && entry_order_id > 0 {
            for _ in 0..2 {
                tokio::time::sleep(Duration::from_millis(120)).await;
                let Ok(queried) = self
                    .signed_request(
                        reqwest::Method::GET,
                        "/fapi/v1/order",
                        &[
                            ("symbol", prep.sym_upper.clone()),
                            ("orderId", entry_order_id.to_string()),
                        ],
                        api_key,
                        api_secret,
                    )
                    .await
                else {
                    continue;
                };
                entry = queried;
                status_str = entry
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&status_str)
                    .to_ascii_uppercase();
                exec_qty_opt = entry
                    .get("executedQty")
                    .and_then(parse_num)
                    .filter(|&q| q.is_finite() && q >= 0.0);
                if status_str == "FILLED"
                    || matches!(status_str.as_str(), "EXPIRED" | "CANCELED" | "REJECTED")
                {
                    break;
                }
            }
            if matches!(status_str.as_str(), "NEW" | "PARTIALLY_FILLED") {
                if let Err(cancel_err) = self
                    .signed_request(
                        reqwest::Method::DELETE,
                        "/fapi/v1/order",
                        &[
                            ("symbol", prep.sym_upper.clone()),
                            ("orderId", entry_order_id.to_string()),
                        ],
                        api_key,
                        api_secret,
                    )
                    .await
                {
                    eprintln!(
                        "[bcm-strategy] testnet market order cancel fallback failed (symbol={}, orderId={}, status={}): {cancel_err}",
                        prep.sym_upper, entry_order_id, status_str
                    );
                    if exec_qty_opt.is_none_or(|q| q <= 0.0) {
                        return Err(TestnetOrderError::EntryRejected(format!(
                            "{} {}未成交且兜底撤单失败 (status={status_str}, orderId={entry_order_id}): {cancel_err}",
                            prep.sym_upper,
                            kind.label_zh()
                        )));
                    }
                }
            }
        }

        let executed_qty = match exec_qty_opt {
            Some(q) if q > 0.0 => q,
            None if status_str == "FILLED" => slice_qty,
            _ => {
                return Err(TestnetOrderError::EntryRejected(format!(
                    "{} {}未成交 (status={status_str}, executedQty=0)",
                    prep.sym_upper,
                    kind.label_zh()
                )));
            }
        };
        let avg_price = entry.get("avgPrice").and_then(parse_num).unwrap_or(0.0);
        Ok((entry_order_id, executed_qty, avg_price))
    }

    async fn cancel_symbol_open_orders_for_side(
        &self,
        api_key: &str,
        api_secret: &str,
        symbol: &str,
        side: Option<PositionSideLabel>,
        is_hedge: bool,
    ) -> Result<(), String> {
        let sym_upper = symbol.trim().to_ascii_uppercase();
        if sym_upper.is_empty() {
            return Ok(());
        }
        let Some(target_side) = side.filter(|_| is_hedge) else {
            self.signed_request(
                reqwest::Method::DELETE,
                "/fapi/v1/allOpenOrders",
                &[("symbol", sym_upper)],
                api_key,
                api_secret,
            )
            .await?;
            return Ok(());
        };
        let expected_pos_side = match target_side {
            PositionSideLabel::Long => "LONG",
            PositionSideLabel::Short => "SHORT",
        };
        let open_val = self
            .signed_request(
                reqwest::Method::GET,
                "/fapi/v1/openOrders",
                &[("symbol", sym_upper.clone())],
                api_key,
                api_secret,
            )
            .await?;
        let rows = open_val
            .as_array()
            .ok_or_else(|| "Testnet /fapi/v1/openOrders 返回非数组".to_string())?;
        for row in rows {
            let pos_side = row
                .get("positionSide")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_uppercase();
            if !pos_side.is_empty() && pos_side != "BOTH" && pos_side != expected_pos_side {
                continue;
            }
            let Some(order_id) = row.get("orderId").and_then(|v| v.as_i64()).filter(|&id| id > 0) else {
                continue;
            };
            self.signed_request(
                reqwest::Method::DELETE,
                "/fapi/v1/order",
                &[
                    ("symbol", sym_upper.clone()),
                    ("orderId", order_id.to_string()),
                ],
                api_key,
                api_secret,
            )
            .await?;
        }
        Ok(())
    }

    async fn replace_symbol_stop_or_compensate(
        &self,
        api_key: &str,
        api_secret: &str,
        prep: &PreparedOrderParams<'_>,
        entry_order_id: i64,
        fallback_close_qty: f64,
    ) -> Result<(i64, Option<i64>, Option<String>), TestnetOrderError> {
        let cancel_res = match self.fetch_is_hedge_mode(api_key, api_secret).await {
            Ok(is_hedge) => self
                .cancel_symbol_open_orders_for_side(
                    api_key,
                    api_secret,
                    &prep.sym_upper,
                    Some(prep.side),
                    is_hedge,
                )
                .await
                .map_err(|e| format!("撤销旧止损挂单失败: {e}")),
            Err(err) => Err(err.to_string()),
        };

        let stop_res = match cancel_res {
            Ok(_) => self.submit_protective_stop(api_key, api_secret, prep).await,
            Err(cancel_err) => Err(cancel_err),
        };

        match stop_res {
            Ok(id) => {
                let (tp_id, tp_error) = self
                    .submit_optional_take_profit_order(api_key, api_secret, prep)
                    .await;
                Ok((id, tp_id, tp_error))
            }
            Err(stop_error) => {
                let mut specs = HashMap::new();
                if let Some(s) = prep.authoritative_spec {
                    specs.insert(prep.sym_upper.clone(), s.clone());
                } else {
                    specs.insert(prep.sym_upper.clone(), prep.spec.clone());
                }
                let target = [(prep.sym_upper.clone(), Some(prep.side))];
                match self
                    .close_positions_with_fills_internal(
                        api_key,
                        api_secret,
                        Some(&target),
                        &[],
                        &specs,
                        "平仓",
                    )
                    .await
                {
                    Ok((actions, fills)) if !actions.is_empty() => {
                        let first_fill = fills.first();
                        let close_order_id = first_fill.and_then(|f| f.last_order_id);
                        let close_avg_price = first_fill
                            .filter(|f| f.avg_price.is_finite() && f.avg_price > 0.0)
                            .map(|f| f.avg_price.to_string());
                        Err(TestnetOrderError::StopRejectedCompensated {
                            entry_order_id,
                            stop_error,
                            close_order_id,
                            close_avg_price,
                        })
                    }
                    Ok(_) => Err(self
                        .compensate_single_symbol_close(
                            api_key,
                            api_secret,
                            prep,
                            entry_order_id,
                            fallback_close_qty,
                            format!("{stop_error}; positionRisk empty fallback"),
                        )
                        .await),
                    Err(close_err) => Err(self
                        .compensate_single_symbol_close(
                            api_key,
                            api_secret,
                            prep,
                            entry_order_id,
                            fallback_close_qty,
                            format!("{stop_error}; close_symbols: {}", close_err.message),
                        )
                        .await),
                }
            }
        }
    }

    async fn submit_protective_stop(
        &self,
        api_key: &str,
        api_secret: &str,
        prep: &PreparedOrderParams<'_>,
    ) -> Result<i64, String> {
        let is_hedge = self
            .fetch_is_hedge_mode(api_key, api_secret)
            .await
            .map_err(|e| e.to_string())?;
        let stop_cid = derive_child_client_order_id(&prep.client_order_id, "sl");
        let mut params = vec![
            ("symbol", prep.sym_upper.clone()),
            ("side", prep.stop_side.into()),
            ("type", "STOP_MARKET".into()),
            ("stopPrice", prep.stop_price_str.clone()),
            ("closePosition", "true".into()),
            ("workingType", "MARK_PRICE".into()),
            ("newClientOrderId", stop_cid.clone()),
        ];
        if is_hedge {
            params.push(("positionSide", prep.position_side_str().into()));
        }
        let stop_resp = self
            .submit_order_with_reconcile(
                api_key,
                api_secret,
                &prep.sym_upper,
                &stop_cid,
                &params,
                false,
            )
            .await?;

        let status_str = stop_resp
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_uppercase();
        if matches!(status_str.as_str(), "EXPIRED" | "CANCELED" | "REJECTED") {
            return Err(format!(
                "STOP_MARKET 挂单失效 (status={status_str})"
            ));
        }
        stop_resp
            .get("orderId")
            .and_then(|o| o.as_i64())
            .filter(|&id| id > 0)
            .ok_or_else(|| {
                if status_str.is_empty() {
                    "STOP_MARKET 响应缺少有效 orderId".to_string()
                } else {
                    format!("STOP_MARKET 响应缺少有效 orderId (status={status_str})")
                }
            })
    }

    async fn submit_optional_take_profit_order(
        &self,
        api_key: &str,
        api_secret: &str,
        prep: &PreparedOrderParams<'_>,
    ) -> (Option<i64>, Option<String>) {
        if prep.tp_price_str.is_none() {
            return (None, None);
        }
        match self.submit_take_profit_order(api_key, api_secret, prep).await {
            Ok(id) => (Some(id), None),
            Err(err) => {
                eprintln!(
                    "[bcm-strategy] testnet take-profit order failed (symbol={}): {err}",
                    prep.sym_upper
                );
                (None, Some(err))
            }
        }
    }

    async fn submit_take_profit_order(
        &self,
        api_key: &str,
        api_secret: &str,
        prep: &PreparedOrderParams<'_>,
    ) -> Result<i64, String> {
        let Some(ref tp_str) = prep.tp_price_str else {
            return Err("未配置止盈触发价".into());
        };
        let is_hedge = self
            .fetch_is_hedge_mode(api_key, api_secret)
            .await
            .map_err(|e| e.to_string())?;
        let tp_cid = derive_child_client_order_id(&prep.client_order_id, "tp");
        let mut params = vec![
            ("symbol", prep.sym_upper.clone()),
            ("side", prep.stop_side.into()),
            ("type", "TAKE_PROFIT_MARKET".into()),
            ("stopPrice", tp_str.clone()),
            ("closePosition", "true".into()),
            ("workingType", "MARK_PRICE".into()),
            ("newClientOrderId", tp_cid.clone()),
        ];
        if is_hedge {
            params.push(("positionSide", prep.position_side_str().into()));
        }
        let tp_resp = self
            .submit_order_with_reconcile(
                api_key,
                api_secret,
                &prep.sym_upper,
                &tp_cid,
                &params,
                false,
            )
            .await?;

        let status_str = tp_resp
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_uppercase();
        if matches!(status_str.as_str(), "EXPIRED" | "CANCELED" | "REJECTED") {
            return Err(format!(
                "TAKE_PROFIT_MARKET 挂单失效 (status={status_str})"
            ));
        }
        tp_resp
            .get("orderId")
            .and_then(|o| o.as_i64())
            .filter(|&id| id > 0)
            .ok_or_else(|| {
                if status_str.is_empty() {
                    "TAKE_PROFIT_MARKET 响应缺少有效 orderId".to_string()
                } else {
                    format!("TAKE_PROFIT_MARKET 响应缺少有效 orderId (status={status_str})")
                }
            })
    }

    async fn compensate_single_symbol_close(
        &self,
        api_key: &str,
        api_secret: &str,
        prep: &PreparedOrderParams<'_>,
        entry_order_id: i64,
        close_qty: f64,
        stop_error: String,
    ) -> TestnetOrderError {
        let is_hedge = match self.fetch_is_hedge_mode(api_key, api_secret).await {
            Ok(v) => v,
            Err(err) => {
                return TestnetOrderError::StopRejectedCompensationFailed {
                    entry_order_id,
                    stop_error,
                    close_error: err.to_string(),
                };
            }
        };
        let chunks = split_market_close_chunks(close_qty, prep.authoritative_spec);
        let multi = chunks.len() > 1;
        let mut last_close_order_id: Option<i64> = None;
        let mut total_notional = 0.0_f64;
        let mut total_qty = 0.0_f64;

        for (cidx, (chunk_qty, close_qty_str)) in chunks.into_iter().enumerate() {
            let cmp_cid = if multi {
                derive_child_client_order_id(&prep.client_order_id, &format!("cmp{cidx}"))
            } else {
                derive_child_client_order_id(&prep.client_order_id, "cmp")
            };
            let mut params = vec![
                ("symbol", prep.sym_upper.clone()),
                ("side", prep.stop_side.into()),
                ("type", "MARKET".into()),
                ("quantity", close_qty_str),
                ("newClientOrderId", cmp_cid.clone()),
            ];
            if is_hedge {
                params.push(("positionSide", prep.position_side_str().into()));
            } else {
                params.push(("reduceOnly", "true".into()));
            }
            match self
                .submit_order_with_reconcile(
                    api_key,
                    api_secret,
                    &prep.sym_upper,
                    &cmp_cid,
                    &params,
                    false,
                )
                .await
            {
                Ok(close_val) => {
                    let status_str = close_val
                        .get("status")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_ascii_uppercase();
                    if matches!(status_str.as_str(), "EXPIRED" | "CANCELED" | "REJECTED") {
                        return TestnetOrderError::StopRejectedCompensationFailed {
                            entry_order_id,
                            stop_error,
                            close_error: format!("补偿平仓单未成交 (status={status_str})"),
                        };
                    }
                    if let Some(id) = close_val.get("orderId").and_then(|o| o.as_i64()).filter(|&id| id > 0) {
                        last_close_order_id = Some(id);
                    }
                    let exec_q = close_val
                        .get("executedQty")
                        .and_then(parse_num)
                        .filter(|&q| q.is_finite() && q > 0.0)
                        .unwrap_or(chunk_qty);
                    if let Some(px) = close_val
                        .get("avgPrice")
                        .and_then(parse_num)
                        .filter(|&p| p.is_finite() && p > 0.0)
                    {
                        total_notional += exec_q * px;
                        total_qty += exec_q;
                    }
                }
                Err(close_error) => {
                    return TestnetOrderError::StopRejectedCompensationFailed {
                        entry_order_id,
                        stop_error,
                        close_error,
                    };
                }
            }
        }
        let close_avg_price = if total_qty > 0.0 && total_notional > 0.0 {
            Some((total_notional / total_qty).to_string())
        } else {
            None
        };
        TestnetOrderError::StopRejectedCompensated {
            entry_order_id,
            stop_error,
            close_order_id: last_close_order_id,
            close_avg_price,
        }
    }

    pub async fn place_market_order_with_stop(
        &self,
        api_key: &str,
        api_secret: &str,
        req: &TestnetOrderRequest<'_>,
    ) -> Result<TestnetOrderReceipt, TestnetOrderError> {
        let prep = Self::prepare_order_params(req)?;
        let (entry_order_id, executed_qty, avg_price) = self
            .submit_market_order(
                api_key,
                api_secret,
                &prep,
                MarketOrderKind::Entry,
                req.client_order_id,
            )
            .await?;

        // Clear any lingering closePosition=true STOP_MARKET/TAKE_PROFIT_MARKET orders from a prior
        // external close so Binance does not reject new protective stops with -4130.
        let pre_clear_err = match self.fetch_is_hedge_mode(api_key, api_secret).await {
            Ok(is_hedge) => match self
                .cancel_symbol_open_orders_for_side(
                    api_key,
                    api_secret,
                    &prep.sym_upper,
                    Some(prep.side),
                    is_hedge,
                )
                .await
            {
                Ok(_) => None,
                Err(clear_err) => {
                    eprintln!(
                        "[bcm-strategy] testnet pre-stop openOrders cleanup failed (symbol={}): {clear_err}",
                        prep.sym_upper
                    );
                    Some(clear_err)
                }
            },
            Err(err) => Some(err.to_string()),
        };

        let stop_order_id = match self.submit_protective_stop(api_key, api_secret, &prep).await {
            Ok(id) => id,
            Err(stop_error) => {
                let enriched_stop_error = match pre_clear_err {
                    Some(ref clear_err) => {
                        format!("{stop_error} (前置清理残留挂单失败: {clear_err})")
                    }
                    None => stop_error,
                };
                return Err(self
                    .compensate_single_symbol_close(
                        api_key,
                        api_secret,
                        &prep,
                        entry_order_id,
                        executed_qty,
                        enriched_stop_error,
                    )
                    .await);
            }
        };
        let (tp_order_id, tp_error) = self
            .submit_optional_take_profit_order(api_key, api_secret, &prep)
            .await;

        Ok(TestnetOrderReceipt {
            symbol: prep.sym_upper,
            client_order_id: sanitize_client_order_id(req.client_order_id),
            entry_order_id,
            stop_order_id: Some(stop_order_id),
            tp_order_id,
            tp_error,
            executed_qty,
            avg_price,
        })
    }

    /// Executes a pyramid add-on (`req.qty` = delta quantity) and ratchets the symbol's `STOP_MARKET`
    /// to `req.stop_price`. If stop replacement fails, flattens the symbol's full Testnet exposure.
    pub async fn place_pyramid_add_with_stop(
        &self,
        api_key: &str,
        api_secret: &str,
        req: &TestnetOrderRequest<'_>,
        prior_qty: f64,
    ) -> Result<TestnetOrderReceipt, TestnetOrderError> {
        let prep = Self::prepare_order_params(req)?;
        let (entry_order_id, executed_add_qty, avg_price) = self
            .submit_market_order(
                api_key,
                api_secret,
                &prep,
                MarketOrderKind::PyramidAdd,
                req.client_order_id,
            )
            .await?;

        let total_qty = (prior_qty.max(0.0) + executed_add_qty).max(executed_add_qty);
        let (stop_order_id, tp_order_id, tp_error) = self
            .replace_symbol_stop_or_compensate(api_key, api_secret, &prep, entry_order_id, total_qty)
            .await?;

        Ok(TestnetOrderReceipt {
            symbol: prep.sym_upper,
            client_order_id: sanitize_client_order_id(req.client_order_id),
            entry_order_id,
            stop_order_id: Some(stop_order_id),
            tp_order_id,
            tp_error,
            executed_qty: executed_add_qty,
            avg_price,
        })
    }

    /// Reduces an open position (`req.qty` = delta quantity to close) via `reduceOnly=true` (or Hedge `positionSide`)
    /// market order and replaces the symbol's `STOP_MARKET` at `req.stop_price`.
    pub async fn reduce_position_with_stop(
        &self,
        api_key: &str,
        api_secret: &str,
        req: &TestnetOrderRequest<'_>,
        remaining_qty: f64,
    ) -> Result<TestnetOrderReceipt, TestnetOrderError> {
        let prep = Self::prepare_order_params_for_kind(req, false, false)?;
        let chunks = split_market_close_chunks(prep.quantized_qty, Some(&prep.spec));
        let (reduce_order_id, executed_reduce_qty, avg_price) = if chunks.len() <= 1 {
            self.submit_market_order(
                api_key,
                api_secret,
                &prep,
                MarketOrderKind::ReduceOnly,
                req.client_order_id,
            )
            .await?
        } else {
            let mut last_id = 0_i64;
            let mut total_qty = 0.0_f64;
            let mut total_notional = 0.0_f64;
            for (cidx, (slice_qty, slice_qty_str)) in chunks.into_iter().enumerate() {
                let cid = derive_child_client_order_id(req.client_order_id, &format!("r{cidx}"));
                let slice_res = self
                    .submit_market_order_slice(
                        api_key,
                        api_secret,
                        &prep,
                        MarketOrderKind::ReduceOnly,
                        &slice_qty_str,
                        slice_qty,
                        &cid,
                    )
                    .await;
                let (oid, eqty, apx) = match slice_res {
                    Ok(res) => res,
                    Err(err) => {
                        if total_qty > 0.0 {
                            let avg_price = (total_notional > 0.0)
                                .then(|| (total_notional / total_qty).to_string());
                            return Err(TestnetOrderError::PartialReduceIncomplete {
                                last_order_id: last_id,
                                executed_qty: total_qty.to_string(),
                                avg_price,
                                cause: err.to_string(),
                            });
                        }
                        return Err(err);
                    }
                };
                if oid > 0 {
                    last_id = oid;
                }
                total_qty += eqty;
                if apx.is_finite() && apx > 0.0 {
                    total_notional += eqty * apx;
                }
            }
            let weighted_px = if total_qty > 0.0 && total_notional > 0.0 {
                total_notional / total_qty
            } else {
                0.0
            };
            (last_id, total_qty, weighted_px)
        };

        let (stop_order_id, tp_order_id, tp_error) = self
            .replace_symbol_stop_or_compensate(
                api_key,
                api_secret,
                &prep,
                reduce_order_id,
                remaining_qty.max(0.0),
            )
            .await?;

        Ok(TestnetOrderReceipt {
            symbol: prep.sym_upper,
            client_order_id: sanitize_client_order_id(req.client_order_id),
            entry_order_id: reduce_order_id,
            stop_order_id: Some(stop_order_id),
            tp_order_id,
            tp_error,
            executed_qty: executed_reduce_qty,
            avg_price,
        })
    }

    /// Cancels and re-places the protective `STOP_MARKET` (and optional `TAKE_PROFIT_MARKET`)
    /// at `req.stop_price` when position size is unchanged.
    pub async fn replace_protective_stop(
        &self,
        api_key: &str,
        api_secret: &str,
        req: &TestnetOrderRequest<'_>,
    ) -> Result<TestnetOrderReceipt, TestnetOrderError> {
        let prep = Self::prepare_order_params_for_kind(req, false, false)?;
        let (stop_id, tp_order_id, tp_error) = self
            .replace_symbol_stop_or_compensate(api_key, api_secret, &prep, 0, prep.quantized_qty)
            .await?;
        Ok(TestnetOrderReceipt {
            symbol: prep.sym_upper,
            client_order_id: sanitize_client_order_id(req.client_order_id),
            entry_order_id: 0,
            stop_order_id: Some(stop_id),
            tp_order_id,
            tp_error,
            executed_qty: 0.0,
            avg_price: 0.0,
        })
    }

    /// Cancels only open `TAKE_PROFIT_MARKET` conditional orders for `symbol`,
    /// preserving any existing protective `STOP_MARKET` order untouched.
    pub async fn cancel_take_profit_orders(
        &self,
        api_key: &str,
        api_secret: &str,
        symbol: &str,
    ) -> Result<usize, String> {
        let sym_upper = symbol.trim().to_ascii_uppercase();
        if sym_upper.is_empty() {
            return Ok(0);
        }
        let open_val = self
            .signed_request(
                reqwest::Method::GET,
                "/fapi/v1/openOrders",
                &[("symbol", sym_upper.clone())],
                api_key,
                api_secret,
            )
            .await?;
        let rows = open_val
            .as_array()
            .ok_or_else(|| "Testnet /fapi/v1/openOrders 返回非数组".to_string())?;
        let mut cancelled = 0_usize;
        for row in rows {
            let order_type = row
                .get("type")
                .or_else(|| row.get("origType"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_uppercase();
            if order_type != "TAKE_PROFIT_MARKET" {
                continue;
            }
            let Some(order_id) = row.get("orderId").and_then(|v| v.as_i64()).filter(|&id| id > 0) else {
                continue;
            };
            self.signed_request(
                reqwest::Method::DELETE,
                "/fapi/v1/order",
                &[
                    ("symbol", sym_upper.clone()),
                    ("orderId", order_id.to_string()),
                ],
                api_key,
                api_secret,
            )
            .await?;
            cancelled += 1;
        }
        Ok(cancelled)
    }

    /// Queries `/fapi/v1/openOrders` for an active protective `STOP_MARKET` order on `symbol`
    /// matching `side` (or `BOTH`/empty) and returns its trigger `stopPrice`.
    pub async fn fetch_protective_stop_price(
        &self,
        api_key: &str,
        api_secret: &str,
        symbol: &str,
        side: PositionSideLabel,
    ) -> Result<Option<f64>, String> {
        let sym_upper = symbol.trim().to_ascii_uppercase();
        if sym_upper.is_empty() {
            return Ok(None);
        }
        let open_val = self
            .signed_request(
                reqwest::Method::GET,
                "/fapi/v1/openOrders",
                &[("symbol", sym_upper)],
                api_key,
                api_secret,
            )
            .await?;
        let Some(rows) = open_val.as_array() else {
            return Ok(None);
        };
        let expected_pos_side = match side {
            PositionSideLabel::Long => "LONG",
            PositionSideLabel::Short => "SHORT",
        };
        let expected_close_side = match side {
            PositionSideLabel::Long => "SELL",
            PositionSideLabel::Short => "BUY",
        };
        let mut best: Option<f64> = None;
        for row in rows {
            let order_type = row
                .get("type")
                .or_else(|| row.get("origType"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_uppercase();
            if order_type != "STOP_MARKET" {
                continue;
            }
            let pos_side_str = row
                .get("positionSide")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_uppercase();
            if !pos_side_str.is_empty()
                && pos_side_str != "BOTH"
                && pos_side_str != expected_pos_side
            {
                continue;
            }
            let row_side = row
                .get("side")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_uppercase();
            if !row_side.is_empty() && row_side != expected_close_side {
                continue;
            }
            let Some(stop_px) = row
                .get("stopPrice")
                .and_then(parse_num)
                .filter(|&p| p.is_finite() && p > 0.0)
            else {
                continue;
            };
            best = Some(match (best, side) {
                (None, _) => stop_px,
                (Some(prev), PositionSideLabel::Long) => prev.max(stop_px),
                (Some(prev), PositionSideLabel::Short) => prev.min(stop_px),
            });
        }
        Ok(best)
    }

    /// Queries `/fapi/v1/userTrades` for recent closing fills matching `closed_side`
    /// to obtain the authoritative volume-weighted average exit price after exchange SL/TP/liquidation.
    pub async fn fetch_recent_close_fill_price(
        &self,
        api_key: &str,
        api_secret: &str,
        symbol: &str,
        closed_side: PositionSideLabel,
        opened_at_ms: i64,
    ) -> Result<Option<f64>, String> {
        let sym_upper = symbol.trim().to_ascii_uppercase();
        if sym_upper.is_empty() {
            return Ok(None);
        }
        // Query most recent 500 trades without startTime so Binance returns latest fills
        // rather than truncating at the oldest 50 fills on long-lived/active symbols.
        let params = vec![("symbol", sym_upper), ("limit", "500".to_string())];
        let val = self
            .signed_request(
                reqwest::Method::GET,
                "/fapi/v1/userTrades",
                &params,
                api_key,
                api_secret,
            )
            .await?;
        let Some(rows) = val.as_array() else {
            return Ok(None);
        };
        let expected_close_side = match closed_side {
            PositionSideLabel::Long => "SELL",
            PositionSideLabel::Short => "BUY",
        };
        let expected_pos_side = match closed_side {
            PositionSideLabel::Long => "LONG",
            PositionSideLabel::Short => "SHORT",
        };

        #[derive(Clone, Copy)]
        struct FillRow {
            order_id: i64,
            time: i64,
            id: i64,
            price: f64,
            qty: f64,
        }

        let mut candidates = Vec::new();
        for row in rows {
            let side_str = row
                .get("side")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_uppercase();
            if side_str != expected_close_side {
                continue;
            }
            let pos_side_str = row
                .get("positionSide")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_uppercase();
            if !pos_side_str.is_empty()
                && pos_side_str != "BOTH"
                && pos_side_str != expected_pos_side
            {
                continue;
            }
            let time = row.get("time").and_then(|v| v.as_i64()).unwrap_or(0);
            if opened_at_ms > 0 && time > 0 && time < opened_at_ms.saturating_sub(5_000) {
                continue;
            }
            let Some(price) = row.get("price").and_then(parse_num).filter(|&p| p.is_finite() && p > 0.0) else {
                continue;
            };
            let Some(qty) = row.get("qty").and_then(parse_num).filter(|&q| q.is_finite() && q > 0.0) else {
                continue;
            };
            let order_id = row.get("orderId").and_then(|v| v.as_i64()).unwrap_or(0);
            let id = row.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            candidates.push(FillRow {
                order_id,
                time,
                id,
                price,
                qty,
            });
        }
        if candidates.is_empty() {
            return Ok(None);
        }
        // Prefer fills at/after opened_at_ms so a prior trade inside the 5s clock-skew margin
        // cannot shadow the current position's close; yet never let an earlier 2R partial fill
        // shadow a subsequent breakeven close (realizedPnl == 0).
        let after_open: Vec<FillRow> = candidates
            .iter()
            .copied()
            .filter(|c| opened_at_ms <= 0 || c.time <= 0 || c.time >= opened_at_ms)
            .collect();
        let pool = if after_open.is_empty() {
            candidates
        } else {
            after_open
        };
        let Some(latest) = pool
            .iter()
            .copied()
            .max_by_key(|c| (c.time, c.id))
        else {
            return Ok(None);
        };
        let (sum_notional, sum_qty) = if latest.order_id > 0 {
            pool.iter()
                .filter(|c| c.order_id == latest.order_id)
                .fold((0.0_f64, 0.0_f64), |(n, q), c| (n + c.price * c.qty, q + c.qty))
        } else {
            (latest.price * latest.qty, latest.qty)
        };
        if sum_qty > 0.0 && sum_notional.is_finite() {
            Ok(Some(sum_notional / sum_qty))
        } else {
            Ok(None)
        }
    }

    /// Cancels open orders and closes active Testnet positions strictly for `symbols`.
    /// Never touches positions or open orders belonging to other symbols.
    pub async fn close_symbols(
        &self,
        api_key: &str,
        api_secret: &str,
        symbols: &[String],
        specs: &HashMap<String, SymbolTradeSpec>,
    ) -> Result<Vec<String>, String> {
        self.close_symbols_detailed(api_key, api_secret, symbols, specs)
            .await
            .map_err(|err| err.message)
    }

    /// Cancels open orders and closes active Testnet positions strictly for `(symbol, Option<PositionSideLabel>)`,
    /// returning both log lines and weighted actual execution fills.
    pub async fn close_symbol_side_with_fills(
        &self,
        api_key: &str,
        api_secret: &str,
        symbol: &str,
        side: Option<PositionSideLabel>,
        specs: &HashMap<String, SymbolTradeSpec>,
    ) -> Result<(Vec<String>, Vec<ClosedSymbolFill>), CloseSymbolsError> {
        let sym = symbol.trim().to_ascii_uppercase();
        if sym.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }
        let targets = [(sym, side)];
        self.close_positions_with_fills_internal(
            api_key,
            api_secret,
            Some(&targets),
            &[],
            specs,
            "平仓",
        )
        .await
    }

    /// Cancels open orders and closes active Testnet positions strictly for `symbols`,
    /// preserving partial `actions` and exact `failed_symbols` on partial or full errors.
    pub async fn close_symbols_detailed(
        &self,
        api_key: &str,
        api_secret: &str,
        symbols: &[String],
        specs: &HashMap<String, SymbolTradeSpec>,
    ) -> Result<Vec<String>, CloseSymbolsError> {
        if symbols.is_empty() {
            return Ok(Vec::new());
        }
        let targets: Vec<(String, Option<PositionSideLabel>)> =
            symbols.iter().map(|s| (s.clone(), None)).collect();
        self.close_positions_with_fills_internal(
            api_key,
            api_secret,
            Some(&targets),
            &[],
            specs,
            "平仓",
        )
        .await
        .map(|(actions, _)| actions)
    }

    /// Emergency Kill Switch: cancels open orders and market-closes ALL active Testnet positions.
    pub async fn emergency_close_all(
        &self,
        api_key: &str,
        api_secret: &str,
        symbols: &[String],
        specs: &HashMap<String, SymbolTradeSpec>,
    ) -> Result<Vec<String>, String> {
        self.close_positions_with_fills_internal(api_key, api_secret, None, symbols, specs, "强平")
            .await
            .map(|(actions, _)| actions)
            .map_err(|err| err.message)
    }

    async fn close_positions_with_fills_internal(
        &self,
        api_key: &str,
        api_secret: &str,
        target_positions: Option<&[(String, Option<PositionSideLabel>)]>,
        extra_cancel_symbols: &[String],
        specs: &HashMap<String, SymbolTradeSpec>,
        action_verb: &str,
    ) -> Result<(Vec<String>, Vec<ClosedSymbolFill>), CloseSymbolsError> {
        let mut seen_target: HashSet<(String, Option<PositionSideLabel>)> = HashSet::new();
        let mut normalized_targets: Vec<(String, Option<PositionSideLabel>)> = Vec::new();
        let mut normalized_target_syms: Vec<String> = Vec::new();
        let mut seen_target_sym = HashSet::new();
        if let Some(targets) = target_positions {
            for (raw, side) in targets {
                let sym = raw.trim().to_ascii_uppercase();
                if sym.is_empty() {
                    continue;
                }
                if seen_target.insert((sym.clone(), *side)) {
                    normalized_targets.push((sym.clone(), *side));
                }
                if seen_target_sym.insert(sym.clone()) {
                    normalized_target_syms.push(sym);
                }
            }
            if normalized_targets.is_empty() {
                return Ok((Vec::new(), Vec::new()));
            }
        }

        let mut actions = Vec::new();
        let mut fills = Vec::new();
        let mut errors = Vec::new();
        let mut failed_set = HashSet::new();
        let mut pre_cancelled_syms = HashSet::new();

        // During full emergency Kill Switch (`target_positions.is_none()`), cancel any resting
        // or just-submitted open orders on known symbols BEFORE querying open positions so a
        // pending order cannot fill right after `/fapi/v2/positionRisk` returns.
        if target_positions.is_none() {
            for raw in extra_cancel_symbols {
                let sym = raw.trim().to_ascii_uppercase();
                if sym.is_empty() || !pre_cancelled_syms.insert(sym.clone()) {
                    continue;
                }
                if let Err(err) = self
                    .cancel_symbol_open_orders_for_side(api_key, api_secret, &sym, None, false)
                    .await
                {
                    errors.push(format!("撤销 {sym} 挂单失败: {err}"));
                    failed_set.insert(sym);
                }
            }
        }

        let positions = self
            .fetch_open_positions(api_key, api_secret)
            .await
            .map_err(|err| {
                let mut failed_symbols = Vec::from_iter(failed_set.iter().cloned());
                for sym in &normalized_target_syms {
                    if !failed_symbols.contains(sym) {
                        failed_symbols.push(sym.clone());
                    }
                }
                let message = if errors.is_empty() {
                    err
                } else {
                    format!("{}; {err}", errors.join("; "))
                };
                CloseSymbolsError {
                    actions: Vec::new(),
                    failed_symbols,
                    message,
                }
            })?;

        let positions_to_close: Vec<TestnetPosition> = if target_positions.is_some() {
            positions
                .into_iter()
                .filter(|p| {
                    normalized_targets
                        .iter()
                        .any(|(sym, side)| sym == &p.symbol && side.is_none_or(|s| s == p.side))
                })
                .collect()
        } else {
            positions
        };

        let mut seen_cancel = HashSet::new();
        let mut cancel_set = Vec::new();
        let cancel_source: Vec<String> = if target_positions.is_some() {
            normalized_target_syms.clone()
        } else {
            positions_to_close
                .iter()
                .map(|p| p.symbol.clone())
                .filter(|s| !pre_cancelled_syms.contains(&s.trim().to_ascii_uppercase()))
                .collect()
        };
        for raw in cancel_source {
            let sym = raw.trim().to_ascii_uppercase();
            if !sym.is_empty() && seen_cancel.insert(sym.clone()) {
                cancel_set.push(sym);
            }
        }

        let needs_hedge_check = !positions_to_close.is_empty()
            || target_positions.is_some_and(|targets| targets.iter().any(|(_, s)| s.is_some()));
        let is_hedge = if !needs_hedge_check {
            false
        } else {
            match self.fetch_is_hedge_mode(api_key, api_secret).await {
                Ok(v) => v,
                Err(err) => {
                    let mut failed_symbols = Vec::from_iter(failed_set.iter().cloned());
                    for sym in &cancel_set {
                        if !failed_symbols.contains(sym) {
                            failed_symbols.push(sym.clone());
                        }
                    }
                    for pos in &positions_to_close {
                        if !failed_symbols.contains(&pos.symbol) {
                            failed_symbols.push(pos.symbol.clone());
                        }
                    }
                    let msg = if errors.is_empty() {
                        err.to_string()
                    } else {
                        format!("{}; {err}", errors.join("; "))
                    };
                    return Err(CloseSymbolsError {
                        actions,
                        failed_symbols,
                        message: msg,
                    });
                }
            }
        };

        for sym in &cancel_set {
            let side_for_cancel = if is_hedge {
                let mut sides = normalized_targets
                    .iter()
                    .filter(|(t_sym, _)| t_sym == sym)
                    .map(|(_, s)| *s);
                match sides.next() {
                    Some(Some(first_side)) if sides.all(|s| s == Some(first_side)) => {
                        Some(first_side)
                    }
                    _ => None,
                }
            } else {
                None
            };
            if let Err(err) = self
                .cancel_symbol_open_orders_for_side(
                    api_key,
                    api_secret,
                    sym,
                    side_for_cancel,
                    is_hedge,
                )
                .await
            {
                errors.push(format!("撤销 {sym} 挂单失败: {err}"));
                failed_set.insert(sym.clone());
            }
        }
        let close_nonce_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        for (idx, pos) in positions_to_close.into_iter().enumerate() {
            let close_side = match pos.side {
                PositionSideLabel::Long => "SELL",
                PositionSideLabel::Short => "BUY",
            };
            let side_tag = match pos.side {
                PositionSideLabel::Long => "l",
                PositionSideLabel::Short => "s",
            };
            let base_close_cid = derive_child_client_order_id(
                &format!("bcm_cls_{}_{}_{}", pos.symbol.to_lowercase(), side_tag, close_nonce_ms),
                &idx.to_string(),
            );
            let chunks = split_market_close_chunks(pos.qty, specs.get(&pos.symbol));
            let multi = chunks.len() > 1;
            let mut closed_slices = Vec::with_capacity(chunks.len());
            let mut symbol_failed = false;
            let mut total_exec_qty = 0.0_f64;
            let mut total_notional = 0.0_f64;
            let mut priced_qty = 0.0_f64;
            let mut last_order_id: Option<i64> = None;

            for (cidx, (chunk_qty, qty_str)) in chunks.into_iter().enumerate() {
                let close_cid = if multi {
                    derive_child_client_order_id(&base_close_cid, &format!("c{cidx}"))
                } else {
                    base_close_cid.clone()
                };
                let mut close_params = vec![
                    ("symbol", pos.symbol.clone()),
                    ("side", close_side.into()),
                    ("type", "MARKET".into()),
                    ("quantity", qty_str.clone()),
                    ("newClientOrderId", close_cid.clone()),
                ];
                if is_hedge {
                    let pside = match pos.side {
                        PositionSideLabel::Long => "LONG",
                        PositionSideLabel::Short => "SHORT",
                    };
                    close_params.push(("positionSide", pside.into()));
                } else {
                    close_params.push(("reduceOnly", "true".into()));
                }

                match self
                    .submit_order_with_reconcile(
                        api_key,
                        api_secret,
                        &pos.symbol,
                        &close_cid,
                        &close_params,
                        false,
                    )
                    .await
                {
                    Ok(close_val) => {
                        let status_str = close_val
                            .get("status")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_ascii_uppercase();
                        if matches!(status_str.as_str(), "EXPIRED" | "CANCELED" | "REJECTED") {
                            errors.push(format!(
                                "{action_verb} {} (qty={qty_str}) 未成交 (status={status_str})",
                                pos.symbol
                            ));
                            failed_set.insert(pos.symbol.clone());
                            symbol_failed = true;
                            break;
                        }
                        if let Some(id) = close_val
                            .get("orderId")
                            .and_then(|o| o.as_i64())
                            .filter(|&id| id > 0)
                        {
                            last_order_id = Some(id);
                        }
                        let exec_q = close_val
                            .get("executedQty")
                            .and_then(parse_num)
                            .filter(|&q| q.is_finite() && q > 0.0)
                            .unwrap_or(chunk_qty);
                        total_exec_qty += exec_q;
                        if let Some(px) = close_val
                            .get("avgPrice")
                            .and_then(parse_num)
                            .filter(|&p| p.is_finite() && p > 0.0)
                        {
                            total_notional += exec_q * px;
                            priced_qty += exec_q;
                        }
                        closed_slices.push(qty_str);
                    }
                    Err(err) => {
                        errors.push(format!(
                            "{action_verb} {} (qty={qty_str}) 失败: {err}",
                            pos.symbol
                        ));
                        failed_set.insert(pos.symbol.clone());
                        symbol_failed = true;
                        break;
                    }
                }
            }

            if !symbol_failed && !closed_slices.is_empty() {
                let qty_summary = closed_slices.join("+");
                let avg_price = if priced_qty > 0.0 && total_notional > 0.0 {
                    total_notional / priced_qty
                } else {
                    0.0
                };
                fills.push(ClosedSymbolFill {
                    symbol: pos.symbol.clone(),
                    side: pos.side,
                    executed_qty: total_exec_qty,
                    avg_price,
                    last_order_id,
                });
                actions.push(format!(
                    "Testnet 已市价{action_verb} {} qty={qty_summary}",
                    pos.symbol
                ));
            }
        }

        if errors.is_empty() {
            Ok((actions, fills))
        } else {
            let mut failed_symbols = Vec::new();
            for sym in &cancel_set {
                if failed_set.remove(sym) {
                    failed_symbols.push(sym.clone());
                }
            }
            let mut remaining: Vec<String> = failed_set.into_iter().collect();
            remaining.sort();
            failed_symbols.extend(remaining);
            let done_summary = if actions.is_empty() {
                "无".to_string()
            } else {
                actions.join("; ")
            };
            Err(CloseSymbolsError {
                actions,
                failed_symbols,
                message: format!("{} (已执行: {done_summary})", errors.join("; ")),
            })
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClosedSymbolFill {
    pub symbol: String,
    pub side: PositionSideLabel,
    pub executed_qty: f64,
    pub avg_price: f64,
    pub last_order_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseSymbolsError {
    pub actions: Vec<String>,
    pub failed_symbols: Vec<String>,
    pub message: String,
}

/// Clamps `newClientOrderId` to Binance Futures' 36-char ASCII limit while preserving uniqueness suffix.
pub fn sanitize_client_order_id(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':' | '/'))
        .collect();
    if clean.is_empty() {
        return "bcm_ord".to_string();
    }
    if clean.len() <= 36 {
        return clean;
    }
    if let Some((head, tail)) = clean.rsplit_once('_') {
        if tail.len() < 34 {
            let max_head = 35 - tail.len();
            let head_trim: String = head.chars().take(max_head).collect();
            return format!("{head_trim}_{tail}");
        }
    }
    clean.chars().take(36).collect()
}

fn derive_child_client_order_id(base_cid: &str, suffix: &str) -> String {
    let base = sanitize_client_order_id(base_cid);
    let clean_suffix: String = suffix
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect();
    if clean_suffix.is_empty() {
        return base;
    }
    if base.len() + 1 + clean_suffix.len() <= 36 {
        return format!("{base}_{clean_suffix}");
    }
    let avail = 35 - clean_suffix.len();
    let head_len = 8.min(avail / 3);
    let tail_len = avail.saturating_sub(head_len);
    let tail_start = base.len().saturating_sub(tail_len);
    format!("{}{}_{clean_suffix}", &base[..head_len], &base[tail_start..])
}

fn quantize_directional_price(
    price: f64,
    side: PositionSideLabel,
    spec: &SymbolTradeSpec,
) -> f64 {
    if !price.is_finite() || price <= 0.0 {
        return 0.0;
    }
    let prec = effective_precision(spec.tick_size, spec.price_precision);
    let factor = 10_f64.powi(prec as i32);
    if !spec.tick_size.is_finite() || spec.tick_size <= 0.0 {
        return match side {
            PositionSideLabel::Long => (price * factor).floor() / factor,
            PositionSideLabel::Short => (price * factor).ceil() / factor,
        };
    }
    let ratio = price / spec.tick_size;
    if !ratio.is_finite() {
        return 0.0;
    }
    let tol = (ratio * 1e-13).clamp(1e-12, 0.25);
    let mut steps = match side {
        PositionSideLabel::Long => (ratio + tol).floor(),
        PositionSideLabel::Short => (ratio - tol).ceil(),
    };
    let round_steps = |s: f64| -> f64 {
        let q = s * spec.tick_size;
        if !q.is_finite() {
            return 0.0;
        }
        let scaled = q * factor;
        if scaled.is_finite() {
            scaled.round() / factor
        } else {
            q
        }
    };
    let mut res = round_steps(steps);
    match side {
        PositionSideLabel::Long if res > price && steps > 0.0 => {
            steps -= 1.0;
            res = round_steps(steps);
        }
        PositionSideLabel::Short if res < price => {
            steps += 1.0;
            res = round_steps(steps);
        }
        _ => {}
    }
    res
}

fn quantize_tp_price(tp_price: f64, side: PositionSideLabel, spec: &SymbolTradeSpec) -> f64 {
    quantize_directional_price(tp_price, side, spec)
}

fn format_with_precision(val: f64, precision: u32) -> String {
    if !val.is_finite() {
        return "0".to_string();
    }
    format!("{val:.prec$}", prec = precision.min(10) as usize)
}

fn format_raw_trimmed(val: f64) -> String {
    if !val.is_finite() {
        return "0".to_string();
    }
    let s = format!("{val:.8}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn split_market_close_chunks(
    raw_qty: f64,
    known_spec: Option<&SymbolTradeSpec>,
) -> Vec<(f64, String)> {
    if !raw_qty.is_finite() || raw_qty <= 0.0 {
        return Vec::new();
    }
    let Some(spec) = known_spec else {
        return vec![(raw_qty, format_raw_trimmed(raw_qty))];
    };
    let eff_step = spec.effective_market_step_size();
    let prec = effective_precision(eff_step, spec.quantity_precision);
    let fmt_prec = if spec
        .market_step_size
        .is_some_and(|m| m.is_finite() && m > spec.step_size)
    {
        decimals_from_step(eff_step)
    } else {
        prec
    };
    let q = quantize_to_step(raw_qty, eff_step, prec);
    let total = if q > 0.0 { q } else { raw_qty };
    let format_single = || {
        if q > 0.0 {
            vec![(total, format_with_precision(total, fmt_prec))]
        } else {
            vec![(raw_qty, format_raw_trimmed(raw_qty))]
        }
    };
    let Some(max_q) = spec.effective_market_max_qty() else {
        return format_single();
    };
    let chunk_cap = quantize_to_step(max_q, eff_step, prec);
    if !chunk_cap.is_finite() || chunk_cap <= 0.0 || total <= chunk_cap + 1e-12 {
        return format_single();
    }
    let eff_min_qty = spec.effective_market_min_qty().max(eff_step);
    let factor = 10_f64.powi(prec.min(10) as i32);
    let mut rem = total;
    let mut out = Vec::new();
    for _ in 0..64 {
        if rem <= chunk_cap + 1e-12 {
            if rem > 0.0 {
                out.push((rem, format_with_precision(rem, fmt_prec)));
            }
            break;
        }
        let mut slice = chunk_cap;
        let next_rem = ((rem - slice) * factor).round() / factor;
        if next_rem > 0.0 && next_rem < eff_min_qty && chunk_cap > eff_min_qty {
            let adjusted = quantize_to_step((rem - eff_min_qty).min(chunk_cap), eff_step, prec);
            if adjusted >= eff_min_qty && adjusted <= chunk_cap {
                slice = adjusted;
            }
        }
        out.push((slice, format_with_precision(slice, fmt_prec)));
        rem = ((rem - slice).max(0.0) * factor).round() / factor;
        if rem <= 1e-12 {
            break;
        }
    }
    if out.is_empty() {
        out.push((raw_qty, format_raw_trimmed(raw_qty)));
    }
    out
}

fn quantize_stop_price(stop_price: f64, side: PositionSideLabel, spec: &SymbolTradeSpec) -> f64 {
    quantize_directional_price(stop_price, side, spec)
}

fn parse_num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64().filter(|x| x.is_finite()),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn test_executor_rejects_production_mainnet_host() {
        let err = TestnetExecutor::new(Some("https://fapi.binance.com"))
            .err()
            .expect("must refuse fapi.binance.com");
        assert!(err.contains("非测试网域名"));
        assert!(TestnetExecutor::new(None).is_ok());
    }

    #[tokio::test]
    async fn test_testnet_executor_signs_orders_with_stop_loss_and_emergency_close_all() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let body = if line.contains("/fapi/v2/balance") {
                        r#"[{"asset":"USDT","balance":"5000.0","availableBalance":"4800.0"}]"#.to_string()
                    } else if line.contains("/fapi/v2/positionRisk") {
                        r#"[{"symbol":"BTCUSDT","positionAmt":"0.05","entryPrice":"47000","markPrice":"47200","unRealizedProfit":"10.0","leverage":"5"}]"#.to_string()
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        r#"{"code":200,"msg":"success"}"#.to_string()
                    } else {
                        r#"{"orderId":1001,"status":"FILLED","executedQty":"0.05","avgPrice":"47000"}"#.to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("mock exec");
        let bal = exec.fetch_usdt_balance("tn_key", "tn_sec").await.expect("bal");
        assert!((bal - 4800.0).abs() < 1e-6);

        let receipt = exec
            .place_market_order_with_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.05,
                    stop_price: 46_000.0,
                    take_profit_price: None,
                    client_order_id: "bcm_auto_1",
                    spec: None,
                    reference_price: None,
                },
            )
            .await
            .expect("order");
        assert_eq!(receipt.entry_order_id, 1001);
        assert_eq!(receipt.stop_order_id, Some(1001));

        let closed = exec
            .emergency_close_all("tn_key", "tn_sec", &["BTCUSDT".into()], &HashMap::new())
            .await
            .expect("emergency close");
        assert_eq!(closed.len(), 1);

        let recorded = requests.lock().unwrap();
        assert!(recorded.iter().any(|l| {
            l.contains("quantity=0.050")
                && l.contains("type=MARKET")
                && l.contains("newOrderRespType=RESULT")
        }));
        assert!(recorded.iter().any(|l| {
            l.contains("type=STOP_MARKET")
                && l.contains("closePosition=true")
                && l.contains("stopPrice=46000.0")
        }));
        assert!(recorded.iter().any(|l| l.contains("signature=")));
        assert!(recorded.iter().any(|l| l.contains("DELETE /fapi/v1/allOpenOrders")));
        assert!(recorded.iter().any(|l| l.contains("reduceOnly=true")));
    }

    #[tokio::test]
    async fn test_place_market_order_quantizes_by_symbol_trade_spec_and_rejects_below_min_qty() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line);
                    let body = r#"{"orderId":1501,"status":"FILLED","executedQty":"12","avgPrice":"0.25"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let doge_spec = SymbolTradeSpec {
            symbol: "DOGEUSDT".into(),
            base_asset: "DOGE".into(),
            quote_asset: "USDT".into(),
            tick_size: 0.0001,
            step_size: 1.0,
            min_qty: 5.0,
            min_notional: 5.0,
            price_precision: 4,
            quantity_precision: 0,
            ..Default::default()
        };

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("mock exec");

        // Rejects below min_qty BEFORE hitting network
        let err = exec
            .place_market_order_with_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "DOGEUSDT",
                    side: PositionSideLabel::Short,
                    qty: 4.9,
                    stop_price: 0.27123,
                    take_profit_price: None,
                    client_order_id: "bcm_min_reject",
                    spec: Some(&doge_spec),
                    reference_price: None,
                },
            )
            .await
            .expect_err("must reject below min_qty");
        assert!(matches!(err, TestnetOrderError::InvalidInput(_)));
        assert!(requests.lock().unwrap().is_empty());

        // Short stop_price rounds UP to tick_size, qty floors to integer step_size
        let receipt = exec
            .place_market_order_with_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "DOGEUSDT",
                    side: PositionSideLabel::Short,
                    qty: 12.78,
                    stop_price: 0.27123,
                    take_profit_price: None,
                    client_order_id: "bcm_doge_1",
                    spec: Some(&doge_spec),
                    reference_price: None,
                },
            )
            .await
            .expect("quantized order");
        assert_eq!(receipt.stop_order_id, Some(1501));

        let recorded = requests.lock().unwrap();
        assert!(recorded.iter().any(|l| l.contains("quantity=12&")));
        assert!(recorded.iter().any(|l| l.contains("stopPrice=0.2713&")));
    }

    #[tokio::test]
    async fn test_stop_market_failure_must_compensate_and_return_err() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let (status, body) = if line.contains("type=STOP_MARKET") {
                        ("400 Bad Request", r#"{"code":-1111,"msg":"Precision is over the maximum defined for this asset."}"#.to_string())
                    } else if line.contains("reduceOnly=true") {
                        ("200 OK", r#"{"orderId":2002,"executedQty":"10","avgPrice":"0.25"}"#.to_string())
                    } else {
                        ("200 OK", r#"{"orderId":2001,"status":"FILLED","executedQty":"10","avgPrice":"0.25"}"#.to_string())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("mock exec");
        let res = exec
            .place_market_order_with_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "DOGEUSDT",
                    side: PositionSideLabel::Long,
                    qty: 10.0,
                    stop_price: 0.23,
                    take_profit_price: None,
                    client_order_id: "bcm_red_1",
                    spec: None,
                    reference_price: None,
                },
            )
            .await;
        assert!(
            matches!(
                res,
                Err(TestnetOrderError::StopRejectedCompensated {
                    entry_order_id: 2001,
                    close_order_id: Some(2002),
                    ..
                })
            ),
            "STOP_MARKET failure must compensate and return StopRejectedCompensated: {res:?}"
        );
        let recorded = requests.lock().unwrap();
        assert!(
            recorded.iter().any(|l| l.contains("symbol=DOGEUSDT") && l.contains("side=SELL") && l.contains("reduceOnly=true") && l.contains("quantity=10&")),
            "must send compensating reduceOnly close for DOGEUSDT with quantized qty: {recorded:?}"
        );
    }

    #[tokio::test]
    async fn test_stop_market_and_compensation_close_both_fail_returns_critical_err() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();

                    let (status, body) = if line.contains("type=STOP_MARKET") {
                        ("400 Bad Request", r#"{"code":-2021,"msg":"Order would immediately trigger."}"#.to_string())
                    } else if line.contains("reduceOnly=true") {
                        ("503 Service Unavailable", r#"{"code":-1001,"msg":"close failed"}"#.to_string())
                    } else {
                        ("200 OK", r#"{"orderId":2101,"status":"FILLED","executedQty":"0.05","avgPrice":"47000"}"#.to_string())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("mock exec");
        let res = exec
            .place_market_order_with_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.05,
                    stop_price: 46_000.0,
                    take_profit_price: None,
                    client_order_id: "bcm_naked_1",
                    spec: None,
                    reference_price: None,
                },
            )
            .await;
        assert!(
            matches!(res, Err(TestnetOrderError::StopRejectedCompensationFailed { entry_order_id: 2101, .. })),
            "must report StopRejectedCompensationFailed when both stop and close fail: {res:?}"
        );
    }

    #[tokio::test]
    async fn test_close_symbols_only_touches_target_symbols_and_preserves_other_positions_and_precision() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let body = if line.contains("/fapi/v2/positionRisk") {
                        // MUUSDT is not in default_symbol_trade_spec (fallback step_size=0.1); positionAmt=1.25 must NOT truncate to 1.2
                        r#"[
                            {"symbol":"MUUSDT","positionAmt":"1.25","entryPrice":"100","markPrice":"101","unRealizedProfit":"1.25","leverage":"5"},
                            {"symbol":"ETHUSDT","positionAmt":"1.25","entryPrice":"2500","markPrice":"2520","unRealizedProfit":"25.0","leverage":"5"},
                            {"symbol":"SOLUSDT","positionAmt":"-5.0","entryPrice":"150","markPrice":"148","unRealizedProfit":"10.0","leverage":"5"}
                        ]"#.to_string()
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        r#"{"code":200,"msg":"success"}"#.to_string()
                    } else {
                        r#"{"orderId":3101,"executedQty":"1.25","avgPrice":"101"}"#.to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("mock exec");
        let closed = exec
            .close_symbols("tn_key", "tn_sec", &["MUUSDT".into()], &HashMap::new())
            .await
            .expect("close single symbol");
        assert_eq!(closed.len(), 1);
        assert!(closed[0].contains("MUUSDT") && closed[0].contains("1.25"));

        let recorded = requests.lock().unwrap();
        assert!(recorded.iter().any(|l| l.contains("DELETE /fapi/v1/allOpenOrders") && l.contains("symbol=MUUSDT")));
        assert!(recorded.iter().any(|l| {
            l.contains("POST /fapi/v1/order")
                && l.contains("symbol=MUUSDT")
                && l.contains("quantity=1.25&")
                && l.contains("reduceOnly=true")
        }));
        assert!(
            !recorded.iter().any(|l| l.contains("ETHUSDT") || l.contains("SOLUSDT")),
            "close_symbols must NEVER cancel or close unrelated positions: {recorded:?}"
        );
    }

    #[tokio::test]
    async fn test_emergency_close_all_surfaces_cancel_order_errors_and_attempts_all_positions() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let (status, body) = if line.contains("/fapi/v2/positionRisk") {
                        ("200 OK", r#"[
                            {"symbol":"BTCUSDT","positionAmt":"0.05","entryPrice":"47000","markPrice":"47200","unRealizedProfit":"10.0","leverage":"5"},
                            {"symbol":"ETHUSDT","positionAmt":"1.0","entryPrice":"2500","markPrice":"2520","unRealizedProfit":"20.0","leverage":"5"}
                        ]"#.to_string())
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") && line.contains("symbol=BTCUSDT") {
                        ("500 Internal Server Error", r#"{"code":-1000,"msg":"cancel failed"}"#.to_string())
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        ("200 OK", r#"{"code":200,"msg":"success"}"#.to_string())
                    } else {
                        ("200 OK", r#"{"orderId":3001,"executedQty":"0.05","avgPrice":"47200"}"#.to_string())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("mock exec");
        let res = exec
            .emergency_close_all("tn_key", "tn_sec", &["BTCUSDT".into()], &HashMap::new())
            .await;
        let err = res.expect_err("cancel open orders failure must be surfaced");
        assert!(err.contains("撤销 BTCUSDT 挂单失败"), "unexpected err: {err}");

        let recorded = requests.lock().unwrap();
        assert!(recorded.iter().any(|l| l.contains("POST /fapi/v1/order") && l.contains("symbol=BTCUSDT")));
        assert!(recorded.iter().any(|l| l.contains("POST /fapi/v1/order") && l.contains("symbol=ETHUSDT")));
    }

    #[tokio::test]
    async fn test_pyramid_add_updates_stop_and_compensates_full_exposure_if_new_stop_fails() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let (status, body) = if line.contains("type=STOP_MARKET") {
                        ("400 Bad Request", r#"{"code":-2021,"msg":"stop immediately trigger"}"#.to_string())
                    } else if line.contains("/fapi/v2/positionRisk") {
                        ("200 OK", r#"[{"symbol":"BTCUSDT","positionAmt":"0.08","entryPrice":"50500","markPrice":"51000","unRealizedProfit":"40.0","leverage":"5"}]"#.to_string())
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        ("200 OK", r#"{"code":200,"msg":"success"}"#.to_string())
                    } else {
                        ("200 OK", r#"{"orderId":4001,"status":"FILLED","executedQty":"0.03","avgPrice":"51000"}"#.to_string())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("mock exec");
        let err = exec
            .place_pyramid_add_with_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.03,
                    stop_price: 50_000.0,
                    take_profit_price: None,
                    client_order_id: "bcm_pyr_1",
                    spec: None,
                    reference_price: None,
                },
                0.05,
            )
            .await
            .expect_err("failed new stop after add must flatten full position");
        assert!(matches!(err, TestnetOrderError::StopRejectedCompensated { .. }));

        let recorded = requests.lock().unwrap();
        assert!(recorded.iter().any(|l| l.contains("POST /fapi/v1/order") && l.contains("quantity=0.080") && l.contains("reduceOnly=true")));
    }

    #[tokio::test]
    async fn test_testnet_http_error_strips_signed_query_and_requires_https_remote() {
        assert!(
            TestnetExecutor::new(Some("http://testnet.binancefuture.com")).is_err(),
            "remote testnet URL must enforce https://"
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                drop(socket);
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("mock exec");
        let err = exec
            .fetch_usdt_balance("tn_key_abc", "tn_secret_xyz")
            .await
            .expect_err("dropped socket must return transport error");
        assert!(
            !err.contains("signature=") && !err.contains("timestamp=") && !err.contains(&addr.to_string()),
            "Testnet error must strip signed URL and signature query, got: {err}"
        );
    }

    #[tokio::test]
    async fn test_reduce_position_with_stop_sends_reduce_only_and_updates_stop() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let body = if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        r#"{"code":200,"msg":"success"}"#
                    } else if line.contains("type=STOP_MARKET") {
                        r#"{"orderId":8002}"#
                    } else {
                        r#"{"orderId":8001,"status":"FILLED","executedQty":"0.025","avgPrice":"52000"}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("mock exec");
        let receipt = exec
            .reduce_position_with_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.025,
                    stop_price: 50_000.0,
                    take_profit_price: None,
                    client_order_id: "bcm_2r_btcusdt_1",
                    spec: None,
                    reference_price: None,
                },
                0.025,
            )
            .await
            .expect("2R partial reduce + breakeven stop must succeed");
        assert_eq!(receipt.entry_order_id, 8001);
        assert_eq!(receipt.stop_order_id, Some(8002));

        let recorded = requests.lock().unwrap();
        assert!(recorded.iter().any(|l| {
            l.contains("POST /fapi/v1/order")
                && l.contains("side=SELL")
                && l.contains("reduceOnly=true")
                && l.contains("quantity=0.025")
        }));
        assert!(recorded.iter().any(|l| l.contains("DELETE /fapi/v1/allOpenOrders")));
        assert!(recorded.iter().any(|l| {
            l.contains("type=STOP_MARKET")
                && l.contains("side=SELL")
                && l.contains("stopPrice=50000.0")
        }));
    }

    #[tokio::test]
    async fn test_set_leverage_signs_and_posts_to_fapi_v1_leverage() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let (status, body) = if line.contains("symbol=BADUSDT") {
                        ("400 Bad Request", r#"{"code":-4028,"msg":"Leverage 7 is not valid"}"#)
                    } else {
                        ("200 OK", r#"{"leverage":7,"maxNotionalValue":"1000000","symbol":"BTCUSDT"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let confirmed = exec
            .set_leverage("tn_key", "tn_sec", "btcusdt", 7)
            .await
            .expect("set_leverage");
        assert_eq!(confirmed, 7);

        let err = exec
            .set_leverage("tn_key", "tn_sec", "BADUSDT", 7)
            .await
            .expect_err("HTTP 400 must fail");
        assert!(err.contains("Leverage 7 is not valid"));

        let recorded = requests.lock().unwrap();
        assert!(recorded.iter().any(|l| {
            l.starts_with("POST /fapi/v1/leverage?")
                && l.contains("symbol=BTCUSDT")
                && l.contains("leverage=7")
                && l.contains("signature=")
        }));
    }

    #[tokio::test]
    async fn test_parse_num_and_fetch_open_positions_reject_nan_and_infinity() {
        assert_eq!(parse_num(&serde_json::json!("NaN")), None);
        assert_eq!(parse_num(&serde_json::json!("Infinity")), None);
        assert_eq!(parse_num(&serde_json::json!("-Infinity")), None);
        assert_eq!(parse_num(&serde_json::json!("0.25")), Some(0.25));

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let body = if line.contains("/fapi/v2/positionRisk") {
                        r#"[{"symbol":"BTCUSDT","positionAmt":"NaN","entryPrice":"50000","markPrice":"50000","unRealizedProfit":"NaN","leverage":"5"},{"symbol":"ETHUSDT","positionAmt":"-Infinity","entryPrice":"2500","markPrice":"2500","unRealizedProfit":"0","leverage":"5"}]"#
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        r#"{"code":200,"msg":"success"}"#
                    } else {
                        r#"{"orderId":1}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let positions = exec
            .fetch_open_positions("tn_key", "tn_sec")
            .await
            .expect("fetch_open_positions");
        assert!(
            positions.is_empty(),
            "NaN/Infinity positionAmt must be rejected instead of emitted: {positions:?}"
        );
    }

    #[tokio::test]
    async fn test_testnet_executor_respects_custom_proxy_mode() {
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let proxy_reqs = Arc::new(Mutex::new(Vec::<String>::new()));
        let reqs_bg = proxy_reqs.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                let log = reqs_bg.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    log.lock().unwrap().push(raw.lines().next().unwrap_or("").to_string());
                    let body = r#"[{"asset":"USDT","balance":"2500.0","availableBalance":"2400.0"}]"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let dead_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind dead");
        let dead_addr = dead_listener.local_addr().expect("dead addr");
        drop(dead_listener);

        let exec = TestnetExecutor::new_with_proxy(
            Some(&format!("http://{dead_addr}")),
            &ProxyMode::CustomProxy {
                url: format!("http://{proxy_addr}"),
            },
        )
        .expect("exec with custom proxy");
        let bal = exec
            .fetch_usdt_balance("tn_key", "tn_sec")
            .await
            .expect("balance via custom proxy");
        assert!((bal - 2400.0).abs() < 1e-6);
        assert_eq!(proxy_reqs.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn test_testnet_unfilled_new_order_rejected_and_client_order_id_clamped() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let body = if line.contains("POST /fapi/v1/order")
                        || line.contains("GET /fapi/v1/order")
                    {
                        r#"{"orderId":9901,"status":"NEW","executedQty":"0","avgPrice":"0"}"#
                    } else {
                        r#"{"orderId":9901,"status":"CANCELED"}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let long_cid = "bcm_pyr_1000shibpepebonkusdt_1700000000123";
        assert!(long_cid.len() > 36);
        let res = exec
            .place_market_order_with_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.05,
                    stop_price: 49_000.0,
                    take_profit_price: None,
                    client_order_id: long_cid,
                    spec: None,
                    reference_price: None,
                },
            )
            .await;
        assert!(
            matches!(res, Err(TestnetOrderError::EntryRejected(_))),
            "NEW + executedQty=0 must NOT fabricate 100% fill: {res:?}"
        );
        let recorded = requests.lock().unwrap();
        let order_req = recorded
            .iter()
            .find(|l| l.starts_with("POST /fapi/v1/order?"))
            .expect("order request");
        let cid_val = order_req
            .split('&')
            .find_map(|kv| kv.strip_prefix("newClientOrderId="))
            .and_then(|s| s.split_whitespace().next())
            .unwrap_or("");
        assert!(
            cid_val.len() <= 36,
            "newClientOrderId must be <= 36 chars, got len={} ({cid_val})",
            cid_val.len()
        );
    }

    #[tokio::test]
    async fn test_testnet_hedge_mode_take_profit_market_1021_retry_and_empty_pos_fallback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();
        let saw_1021 = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let saw_1021_clone = saw_1021.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                let flag = saw_1021_clone.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let (status, body) = if line.contains("/fapi/v1/time") {
                        let srv_ms = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_millis() as i64)
                            .unwrap_or(0);
                        ("200 OK", format!(r#"{{"serverTime":{srv_ms}}}"#))
                    } else if line.contains("/fapi/v1/positionSide/dual") {
                        if !flag.swap(true, Ordering::SeqCst) {
                            ("400 Bad Request", r#"{"code":-1021,"msg":"Timestamp for this request is outside of the recvWindow."}"#.to_string())
                        } else {
                            ("200 OK", r#"{"dualSidePosition":true}"#.to_string())
                        }
                    } else if line.contains("/fapi/v2/positionRisk") {
                        // Return empty positionRisk to exercise fallback_close_qty compensation
                        ("200 OK", "[]".to_string())
                    } else if line.contains("/fapi/v1/openOrders") {
                        ("200 OK", "[]".to_string())
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        ("200 OK", r#"{"code":200,"msg":"success"}"#.to_string())
                    } else if line.contains("type=STOP_MARKET") && line.contains("stopPrice=50500") {
                        ("400 Bad Request", r#"{"code":-2021,"msg":"immediately trigger"}"#.to_string())
                    } else if line.contains("type=TAKE_PROFIT_MARKET") {
                        ("200 OK", r#"{"orderId":7103}"#.to_string())
                    } else if line.contains("type=STOP_MARKET") {
                        ("200 OK", r#"{"orderId":7102}"#.to_string())
                    } else {
                        ("200 OK", r#"{"orderId":7101,"status":"FILLED","executedQty":"0.05","avgPrice":"50000"}"#.to_string())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        // 1. Entry with TAKE_PROFIT_MARKET in Hedge Mode after -1021 time sync retry
        let receipt = exec
            .place_market_order_with_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.05,
                    stop_price: 49_000.0,
                    take_profit_price: Some(52_000.0),
                    client_order_id: "bcm_hedge_1",
                    spec: None,
                    reference_price: None,
                },
            )
            .await
            .expect("hedge mode entry + stop + TP must succeed");
        assert_eq!(receipt.stop_order_id, Some(7102));
        assert_eq!(receipt.tp_order_id, Some(7103));

        // 2. Replace stop fails while positionRisk lags empty -> must fall back to compensate_single_symbol_close
        let comp_err = exec
            .replace_protective_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.05,
                    stop_price: 50_500.0,
                    take_profit_price: None,
                    client_order_id: "bcm_hedge_sl",
                    spec: None,
                    reference_price: None,
                },
            )
            .await
            .expect_err("failed stop replace must compensate");
        assert!(matches!(
            comp_err,
            TestnetOrderError::StopRejectedCompensated {
                close_order_id: Some(7101),
                ..
            }
        ));

        let recorded = requests.lock().unwrap();
        assert!(recorded.iter().any(|l| l.contains("/fapi/v1/time")));
        assert!(recorded.iter().any(|l| l.contains("type=TAKE_PROFIT_MARKET") && l.contains("positionSide=LONG")));
        assert!(
            recorded.iter().filter(|l| l.contains("POST /fapi/v1/order")).all(|l| l.contains("positionSide=LONG") && !l.contains("reduceOnly=")),
            "Hedge Mode orders must send positionSide=LONG and never reduceOnly=true: {recorded:?}"
        );
    }

    #[test]
    fn test_quantize_stop_and_tp_price_scale_tolerance_288() {
        let btc = default_symbol_trade_spec("BTCUSDT");
        let long_stop = quantize_stop_price(96420.2, PositionSideLabel::Long, &btc);
        assert!(
            (long_stop - 96420.2).abs() < 1e-9,
            "96420.2 on 0.1 tick must not slip down 1 tick, got {long_stop}"
        );
        let short_stop = quantize_stop_price(96420.3, PositionSideLabel::Short, &btc);
        assert!(
            (short_stop - 96420.3).abs() < 1e-9,
            "96420.3 on 0.1 tick must not slip up 1 tick, got {short_stop}"
        );
    }

    #[tokio::test]
    async fn test_testnet_executor_shares_position_mode_across_rebuilds() {
        use std::sync::atomic::AtomicUsize;
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let dual_calls = Arc::new(AtomicUsize::new(0));
        let dual_calls_srv = dual_calls.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let dual_cnt = dual_calls_srv.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("");
                    let body = if line.contains("/fapi/v1/positionSide/dual") {
                        dual_cnt.fetch_add(1, Ordering::SeqCst);
                        r#"{"dualSidePosition":true}"#.to_string()
                    } else if line.contains("/fapi/v1/openOrders") {
                        "[]".to_string()
                    } else if line.contains("type=STOP_MARKET") {
                        r#"{"orderId":8202}"#.to_string()
                    } else {
                        r#"{"orderId":8201,"status":"FILLED","executedQty":"0.05","avgPrice":"50000"}"#.to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let base = format!("http://{addr}");
        let req = TestnetOrderRequest {
            symbol: "BTCUSDT",
            side: PositionSideLabel::Long,
            qty: 0.05,
            stop_price: 49_000.0,
            take_profit_price: None,
            client_order_id: "bcm_cache_1",
            spec: None,
            reference_price: None,
        };
        let exec1 = TestnetExecutor::new(Some(&base)).expect("exec1");
        exec1
            .place_market_order_with_stop("tn_shared_key", "tn_sec", &req)
            .await
            .expect("first order");
        drop(exec1);

        let exec2 = TestnetExecutor::new(Some(&base)).expect("exec2");
        exec2
            .place_market_order_with_stop("tn_shared_key", "tn_sec", &req)
            .await
            .expect("second order");

        assert_eq!(
            dual_calls.load(Ordering::SeqCst),
            1,
            "rebuilding TestnetExecutor for same (base_url, api_key) must reuse cached position_mode"
        );
    }

    #[tokio::test]
    async fn test_submit_market_order_unfilled_cancel_failure_reports_cancel_error() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("");
                    let (status, body) = if line.contains("DELETE /fapi/v1/order") {
                        ("500 Internal Server Error", r#"{"code":-1000,"msg":"cancel failed"}"#)
                    } else if line.contains("/fapi/v1/positionSide/dual") {
                        ("200 OK", r#"{"dualSidePosition":false}"#)
                    } else {
                        ("200 OK", r#"{"orderId":9101,"status":"NEW","executedQty":"0","avgPrice":"0"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let err = exec
            .place_market_order_with_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.05,
                    stop_price: 49_000.0,
                    take_profit_price: None,
                    client_order_id: "bcm_cancel_fail_1",
                    spec: None,
                    reference_price: None,
                },
            )
            .await
            .expect_err("unfilled order with failed cancel must return EntryRejected");
        match err {
            TestnetOrderError::EntryRejected(msg) => {
                assert!(
                    msg.contains("兜底撤单失败"),
                    "expected cancel failure detail in EntryRejected, got: {msg}"
                );
            }
            other => panic!("unexpected error variant: {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_place_market_order_with_stop_pre_clear_failure_surfaces_in_stop_error() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("");
                    let (status, body) = if line.contains("/fapi/v1/positionSide/dual") {
                        ("200 OK", r#"{"dualSidePosition":false}"#)
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        ("500 Internal Server Error", r#"{"code":-1000,"msg":"cleanup timeout"}"#)
                    } else if line.contains("type=STOP_MARKET") {
                        ("400 Bad Request", r#"{"code":-4130,"msg":"Reach max stop order limit"}"#)
                    } else {
                        ("200 OK", r#"{"orderId":9201,"status":"FILLED","executedQty":"0.05","avgPrice":"50000"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let err = exec
            .place_market_order_with_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.05,
                    stop_price: 49_000.0,
                    take_profit_price: None,
                    client_order_id: "bcm_clear_fail_1",
                    spec: None,
                    reference_price: None,
                },
            )
            .await
            .expect_err("stop rejection after pre-clear failure must compensate");
        match err {
            TestnetOrderError::StopRejectedCompensated { stop_error, .. } => {
                assert!(
                    stop_error.contains("前置清理"),
                    "expected pre-clear failure context in stop_error, got: {stop_error}"
                );
            }
            other => panic!("unexpected error variant: {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_take_profit_rejection_surfaces_tp_error_distinct_from_unconfigured() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("");
                    let (status, body) = if line.contains("/fapi/v1/positionSide/dual") {
                        ("200 OK", r#"{"dualSidePosition":false}"#)
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        ("200 OK", r#"{"code":200,"msg":"success"}"#)
                    } else if line.contains("type=TAKE_PROFIT_MARKET") {
                        ("400 Bad Request", r#"{"code":-2021,"msg":"Order would immediately trigger"}"#)
                    } else if line.contains("type=STOP_MARKET") {
                        ("200 OK", r#"{"orderId":9402}"#)
                    } else {
                        ("200 OK", r#"{"orderId":9401,"status":"FILLED","executedQty":"0.05","avgPrice":"50000"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        // Unconfigured TP -> tp_order_id == None && tp_error == None
        let no_tp = exec
            .place_market_order_with_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.05,
                    stop_price: 49_000.0,
                    take_profit_price: None,
                    client_order_id: "bcm_no_tp",
                    spec: None,
                    reference_price: None,
                },
            )
            .await
            .expect("entry without TP succeeds");
        assert_eq!(no_tp.tp_order_id, None);
        assert_eq!(no_tp.tp_error, None);

        // Configured TP rejected -> tp_order_id == None && tp_error == Some(...)
        let rejected_tp = exec
            .place_market_order_with_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.05,
                    stop_price: 49_000.0,
                    take_profit_price: Some(52_000.0),
                    client_order_id: "bcm_tp_rej",
                    spec: None,
                    reference_price: None,
                },
            )
            .await
            .expect("entry with protective stop succeeds even when TP is rejected");
        assert_eq!(rejected_tp.stop_order_id, Some(9402));
        assert_eq!(rejected_tp.tp_order_id, None);
        assert!(
            rejected_tp
                .tp_error
                .as_deref()
                .is_some_and(|e| e.contains("-2021")),
            "rejected TP must populate tp_error, got: {:?}",
            rejected_tp.tp_error
        );
    }

    #[tokio::test]
    async fn test_testnet_post_order_no_retry_on_read_timeout_and_reconciles_orig_client_order_id() {
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
        use std::sync::Mutex;

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let proxy_hits_c = proxy_hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                proxy_hits_c.fetch_add(1, AtomicOrdering::SeqCst);
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let _ = s
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                    .await;
            }
        });

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let rec_c = recorded.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let rec = rec_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    rec.lock().unwrap().push(line.clone());

                    if line.contains("POST /fapi/v1/order") && line.contains("type=MARKET") {
                        // Simulate read timeout after server accepted & filled the entry order
                        tokio::time::sleep(Duration::from_millis(380)).await;
                        let body = r#"{"orderId":88001,"status":"FILLED","executedQty":"0.05","avgPrice":"50000"}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = s.write_all(resp.as_bytes()).await;
                        return;
                    }
                    let (status, body) = if line.contains("/fapi/v1/positionSide/dual") {
                        ("200 OK", r#"{"dualSidePosition":false}"#)
                    } else if line.contains("GET /fapi/v1/order") && line.contains("origClientOrderId=bcm_reconcile_1") {
                        ("200 OK", r#"{"orderId":88001,"status":"FILLED","executedQty":"0.05","avgPrice":"50000"}"#)
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        ("200 OK", r#"{"code":200,"msg":"success"}"#)
                    } else if line.contains("type=STOP_MARKET") {
                        ("200 OK", r#"{"orderId":88002}"#)
                    } else if line.contains("type=TAKE_PROFIT_MARKET") {
                        ("200 OK", r#"{"orderId":88003}"#)
                    } else {
                        ("400 Bad Request", r#"{"code":-2013,"msg":"Order does not exist."}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let clients = ProxyHttpClients::build_with_sys_sig(
            &ProxyMode::DirectFirstAuto,
            Some(format!("http://{proxy_addr}")),
            Duration::from_millis(160),
            None,
            true,
        )
        .expect("clients");
        let exec = TestnetExecutor::from_clients(format!("http://{addr}"), true, clients);
        let receipt = exec
            .place_market_order_with_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.05,
                    stop_price: 49_000.0,
                    take_profit_price: Some(52_000.0),
                    client_order_id: "bcm_reconcile_1",
                    spec: None,
                    reference_price: None,
                },
            )
            .await
            .expect("read timeout on accepted entry must reconcile via origClientOrderId and succeed");

        assert_eq!(receipt.entry_order_id, 88001);
        assert_eq!(receipt.stop_order_id, Some(88002));
        assert_eq!(receipt.tp_order_id, Some(88003));
        assert_eq!(
            proxy_hits.load(AtomicOrdering::SeqCst),
            0,
            "POST /fapi/v1/order read timeout must NEVER fall back to proxy"
        );
        let reqs = recorded.lock().unwrap();
        assert!(reqs.iter().any(|l| l.contains("GET /fapi/v1/order") && l.contains("origClientOrderId=bcm_reconcile_1")));
        assert!(reqs.iter().any(|l| l.contains("type=STOP_MARKET") && l.contains("newClientOrderId=")));
        assert!(reqs.iter().any(|l| l.contains("type=TAKE_PROFIT_MARKET") && l.contains("newClientOrderId=")));
    }

    #[tokio::test]
    async fn test_testnet_duplicate_client_order_id_4116_reconciles_existing_order() {
        use std::sync::Mutex;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let rec_c = recorded.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let rec = rec_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    rec.lock().unwrap().push(line.clone());

                    let (status, body) = if line.contains("/fapi/v1/positionSide/dual") {
                        ("200 OK", r#"{"dualSidePosition":false}"#)
                    } else if line.contains("POST /fapi/v1/order") && line.contains("type=MARKET") {
                        ("400 Bad Request", r#"{"code":-4116,"msg":"ClientOrderId is duplicated."}"#)
                    } else if line.contains("GET /fapi/v1/order") && line.contains("origClientOrderId=bcm_dup_4116") {
                        ("200 OK", r#"{"orderId":88101,"status":"FILLED","executedQty":"0.05","avgPrice":"50100"}"#)
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        ("200 OK", r#"{"code":200,"msg":"success"}"#)
                    } else if line.contains("type=STOP_MARKET") {
                        ("200 OK", r#"{"orderId":88102}"#)
                    } else {
                        ("400 Bad Request", r#"{"code":-2013,"msg":"Order does not exist."}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let receipt = exec
            .place_market_order_with_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.05,
                    stop_price: 49_000.0,
                    take_profit_price: None,
                    client_order_id: "bcm_dup_4116",
                    spec: None,
                    reference_price: None,
                },
            )
            .await
            .expect("-4116 duplicate clientOrderId must reconcile existing order");
        assert_eq!(receipt.entry_order_id, 88101);
        assert_eq!(receipt.stop_order_id, Some(88102));
    }

    #[tokio::test]
    async fn test_issue_484_485_min_notional_cancel_tp_only_and_user_trades_close_fill() {
        let btc_spec = default_symbol_trade_spec("BTCUSDT");
        // 1) prepare_order_params must reject orders below min_notional when reference_price is provided
        let too_small = TestnetOrderRequest {
            symbol: "BTCUSDT",
            side: PositionSideLabel::Long,
            qty: 0.001,
            stop_price: 39_000.0,
            take_profit_price: None,
            client_order_id: "bcm_notional_rej",
            spec: Some(&btc_spec),
            reference_price: Some(40_000.0), // 0.001 * 40_000 = 40 < 50 min_notional
        };
        let err = TestnetExecutor::prepare_order_params(&too_small);
        assert!(matches!(err, Err(TestnetOrderError::InvalidInput(_))));

        // 2) cancel_take_profit_orders cancels only TAKE_PROFIT_MARKET and leaves STOP_MARKET untouched;
        //    fetch_recent_close_fill_price computes VWAP from /fapi/v1/userTrades closing fills.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let body = if line.contains("GET /fapi/v1/openOrders") {
                        r#"[
                            {"orderId":301,"type":"STOP_MARKET","origType":"STOP_MARKET"},
                            {"orderId":302,"type":"TAKE_PROFIT_MARKET","origType":"TAKE_PROFIT_MARKET"}
                        ]"#
                    } else if line.contains("DELETE /fapi/v1/order") {
                        r#"{"orderId":302,"status":"CANCELED"}"#
                    } else if line.contains("GET /fapi/v1/userTrades") {
                        if line.contains("symbol=ETHUSDT") {
                            // 2R partial at 3200 (realizedPnl>0) followed by exact breakeven close at 3000 (realizedPnl=0)
                            r#"[
                                {"id":10,"orderId":9101,"side":"BUY","positionSide":"BOTH","price":"3000.0","qty":"1.0","realizedPnl":"0","time":10000},
                                {"id":11,"orderId":9102,"side":"SELL","positionSide":"BOTH","price":"3200.0","qty":"0.5","realizedPnl":"100.0","time":20000},
                                {"id":12,"orderId":9103,"side":"SELL","positionSide":"BOTH","price":"3000.0","qty":"0.5","realizedPnl":"0","time":30000}
                            ]"#
                        } else {
                            r#"[
                                {"id":1,"orderId":9001,"side":"BUY","positionSide":"BOTH","price":"50000.0","qty":"0.04","realizedPnl":"0","time":10000},
                                {"id":2,"orderId":9002,"side":"SELL","positionSide":"BOTH","price":"51200.0","qty":"0.01","realizedPnl":"12.0","time":20000},
                                {"id":3,"orderId":9002,"side":"SELL","positionSide":"BOTH","price":"51400.0","qty":"0.03","realizedPnl":"42.0","time":20001}
                            ]"#
                        }
                    } else {
                        "{}"
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let cancelled = exec
            .cancel_take_profit_orders("tn_key", "tn_sec", "BTCUSDT")
            .await
            .expect("cancel tp orders");
        assert_eq!(cancelled, 1);

        let vwap = exec
            .fetch_recent_close_fill_price("tn_key", "tn_sec", "BTCUSDT", PositionSideLabel::Long, 10_000)
            .await
            .expect("userTrades")
            .expect("vwap");
        assert!(
            (vwap - 51_350.0).abs() < 1e-6,
            "VWAP of 0.01@51200 + 0.03@51400 must be 51350.0, got {vwap}"
        );

        let be_vwap = exec
            .fetch_recent_close_fill_price("tn_key", "tn_sec", "ETHUSDT", PositionSideLabel::Long, 10_000)
            .await
            .expect("eth userTrades")
            .expect("be vwap");
        assert!(
            (be_vwap - 3_000.0).abs() < 1e-6,
            "subsequent realizedPnl=0 breakeven close (3000) must NOT be shadowed by earlier 2R partial (3200), got {be_vwap}"
        );

        let recorded = requests.lock().unwrap();
        assert!(recorded.iter().any(|l| l.contains("DELETE /fapi/v1/order") && l.contains("orderId=302")));
        assert!(!recorded.iter().any(|l| l.contains("DELETE /fapi/v1/order") && l.contains("orderId=301")));
    }

    #[tokio::test]
    async fn test_issue_541_testnet_errors_omit_raw_response_bodies_and_json() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let win_dir = "Users";
        let raw_html_secret = format!(
            r#"<html>upstream proxy error via https://bob:pw123@proxy.example.com:8443 at C:\{win_dir}\alice\tn.log</html>"#
        );
        let raw_html_for_srv = raw_html_secret.clone();
        let allow_stop_ok = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let allow_stop_srv = allow_stop_ok.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let html_body = raw_html_for_srv.clone();
                let stop_ok = allow_stop_srv.load(std::sync::atomic::Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();

                    let (status, ctype, body) = if line.contains("GET /fapi/v2/balance") {
                        ("502 Bad Gateway", "text/html", html_body)
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        ("200 OK", "application/json", r#"{"code":200,"msg":"success"}"#.to_string())
                    } else if line.contains("type=STOP_MARKET") {
                        if stop_ok {
                            ("200 OK", "application/json", r#"{"orderId":9502}"#.to_string())
                        } else {
                            (
                                "200 OK",
                                "application/json",
                                format!(r#"{{"status":"NEW","secretPath":"C:\\{win_dir}\\alice\\stop.json"}}"#),
                            )
                        }
                    } else if line.contains("type=TAKE_PROFIT_MARKET") {
                        (
                            "200 OK",
                            "application/json",
                            format!(r#"{{"status":"NEW","secretPath":"C:\\{win_dir}\\alice\\tp.json"}}"#),
                        )
                    } else if line.contains("GET /fapi/v2/positionRisk") {
                        ("200 OK", "application/json", "[]".to_string())
                    } else {
                        (
                            "200 OK",
                            "application/json",
                            r#"{"orderId":9501,"status":"FILLED","executedQty":"0.05","avgPrice":"50000"}"#.to_string(),
                        )
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let bal_err = exec
            .fetch_usdt_balance("tn_key", "tn_sec")
            .await
            .expect_err("502 HTML must fail");
        assert!(
            !bal_err.contains("alice") && !bal_err.contains("pw123") && !bal_err.contains("<html>"),
            "non-JSON HTTP error must not leak raw body snippet: {bal_err}"
        );

        let stop_res = exec
            .place_market_order_with_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.05,
                    stop_price: 48_000.0,
                    take_profit_price: Some(55_000.0),
                    client_order_id: "bcm_541_stop",
                    spec: None,
                    reference_price: Some(50_000.0),
                },
            )
            .await;
        match stop_res {
            Err(TestnetOrderError::StopRejectedCompensated { stop_error, .. })
            | Err(TestnetOrderError::StopRejectedCompensationFailed { stop_error, .. }) => {
                assert!(
                    !stop_error.contains("alice") && !stop_error.contains("secretPath") && !stop_error.contains('{'),
                    "missing STOP_MARKET orderId must not dump raw JSON: {stop_error}"
                );
            }
            other => panic!("expected StopRejected* when STOP_MARKET lacks orderId, got {other:?}"),
        }

        allow_stop_ok.store(true, std::sync::atomic::Ordering::SeqCst);
        let receipt = exec
            .place_market_order_with_stop(
                "tn_key",
                "tn_sec",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.05,
                    stop_price: 48_000.0,
                    take_profit_price: Some(55_000.0),
                    client_order_id: "bcm_541_tp",
                    spec: None,
                    reference_price: Some(50_000.0),
                },
            )
            .await
            .expect("entry + stop succeed even when TP lacks orderId");
        let tp_err = receipt.tp_error.expect("missing TP orderId must populate tp_error");
        assert!(
            !tp_err.contains("alice") && !tp_err.contains("secretPath") && !tp_err.contains('{'),
            "missing TAKE_PROFIT_MARKET orderId must not dump raw JSON: {tp_err}"
        );
    }

    #[test]
    fn test_testnet_order_error_display_avoids_rust_debug_or_english_ids() {
        let compensated = TestnetOrderError::StopRejectedCompensated {
            entry_order_id: 1001,
            stop_error: "trigger price invalid".into(),
            close_order_id: Some(1002),
            close_avg_price: None,
        };
        let msg = compensated.to_string();
        assert!(!msg.contains("Some("), "must not expose Rust Debug Some(): {msg}");
        assert!(!msg.contains("entryId="), "must not expose English entryId=: {msg}");
        assert!(!msg.contains("closeId="), "must not expose English closeId=: {msg}");
        assert!(msg.contains("1001") && msg.contains("1002"), "{msg}");

        let compensated_none = TestnetOrderError::StopRejectedCompensated {
            entry_order_id: 2001,
            stop_error: "stop rejected".into(),
            close_order_id: None,
            close_avg_price: None,
        };
        let msg_none = compensated_none.to_string();
        assert!(!msg_none.contains("None"), "must not expose Rust Debug None: {msg_none}");
        assert!(msg_none.contains("2001"), "{msg_none}");

        let failed = TestnetOrderError::StopRejectedCompensationFailed {
            entry_order_id: 3001,
            stop_error: "stop err".into(),
            close_error: "close err".into(),
        };
        let msg_failed = failed.to_string();
        assert!(!msg_failed.contains("entryId="), "{msg_failed}");
        assert!(msg_failed.contains("3001"), "{msg_failed}");
    }

    #[test]
    fn test_issue_556_testnet_enforces_market_lot_size_limits() {
        let btc_spec = default_symbol_trade_spec("BTCUSDT");
        // BTCUSDT: LOT_SIZE.maxQty=1000, MARKET_LOT_SIZE.maxQty=120
        let oversized = TestnetOrderRequest {
            symbol: "BTCUSDT",
            side: PositionSideLabel::Long,
            qty: 150.0,
            stop_price: 49_000.0,
            take_profit_price: None,
            client_order_id: "bcm_556_max",
            spec: Some(&btc_spec),
            reference_price: Some(50_000.0),
        };
        let err = TestnetExecutor::prepare_order_params(&oversized)
            .err()
            .expect("order qty > MARKET_LOT_SIZE.maxQty=120 must be rejected");
        assert!(
            matches!(err, TestnetOrderError::InvalidInput(ref m) if m.contains("超过市价最大限制")),
            "unexpected err: {err:?}"
        );

        // Coarser MARKET_LOT_SIZE stepSize & minQty
        let strict_mkt = SymbolTradeSpec {
            symbol: "ETHUSDT".into(),
            base_asset: "ETH".into(),
            quote_asset: "USDT".into(),
            tick_size: 0.01,
            step_size: 0.001,
            min_qty: 0.001,
            max_qty: Some(10_000.0),
            market_step_size: Some(0.1),
            market_min_qty: Some(0.5),
            market_max_qty: Some(100.0),
            min_notional: 20.0,
            price_precision: 2,
            quantity_precision: 3,
        };
        let below_mkt_min = TestnetOrderRequest {
            symbol: "ETHUSDT",
            side: PositionSideLabel::Long,
            qty: 0.25,
            stop_price: 1_950.0,
            take_profit_price: None,
            client_order_id: "bcm_556_min",
            spec: Some(&strict_mkt),
            reference_price: Some(2_000.0),
        };
        let err_min = TestnetExecutor::prepare_order_params(&below_mkt_min)
            .err()
            .expect("order qty < MARKET_LOT_SIZE.minQty=0.5 must be rejected");
        assert!(
            matches!(err_min, TestnetOrderError::InvalidInput(ref m) if m.contains("低于最小限制")),
            "unexpected err: {err_min:?}"
        );

        let valid_mkt = TestnetOrderRequest {
            symbol: "ETHUSDT",
            side: PositionSideLabel::Long,
            qty: 1.25,
            stop_price: 1_950.0,
            take_profit_price: None,
            client_order_id: "bcm_556_step",
            spec: Some(&strict_mkt),
            reference_price: Some(2_000.0),
        };
        let prep = TestnetExecutor::prepare_order_params(&valid_mkt).expect("valid market order");
        assert!((prep.quantized_qty - 1.2).abs() < 1e-9);
        assert_eq!(prep.qty_str, "1.2");

        // Stop replacement (closePosition=true) must NOT reject accumulated position > market_max_qty
        let large_pos_stop = TestnetOrderRequest {
            symbol: "BTCUSDT",
            side: PositionSideLabel::Long,
            qty: 150.0,
            stop_price: 49_000.0,
            take_profit_price: None,
            client_order_id: "bcm_556_sl_only",
            spec: Some(&btc_spec),
            reference_price: None,
        };
        assert!(
            TestnetExecutor::prepare_order_params_for_kind(&large_pos_stop, false, false).is_ok(),
            "closePosition=true stop replacement must not fail on market_max_qty"
        );

        // Chunking helper must split > MARKET_LOT_SIZE.maxQty into compliant slices without sub-min dust
        let chunks = split_market_close_chunks(250.0, Some(&btc_spec));
        assert_eq!(
            chunks.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(),
            vec!["120.000", "120.000", "10.000"]
        );
        let dust_chunks = split_market_close_chunks(120.5, Some(&strict_mkt));
        assert_eq!(
            dust_chunks.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(),
            vec!["100.0", "20.5"]
        );
        let tight_min_spec = SymbolTradeSpec {
            market_step_size: Some(0.5),
            market_min_qty: Some(1.0),
            market_max_qty: Some(120.0),
            ..strict_mkt.clone()
        };
        let dust_adjusted = split_market_close_chunks(120.5, Some(&tight_min_spec));
        assert_eq!(
            dust_adjusted.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(),
            vec!["119.5", "1.0"]
        );
    }

    #[tokio::test]
    async fn test_issue_556_emergency_close_and_reduce_split_orders_exceeding_market_max_qty() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    let req_body = raw.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
                    log.lock().unwrap().push(format!("{line} | {req_body}"));
                    let body = if line.contains("/fapi/v1/positionSide/dual") {
                        r#"{"dualSidePosition":false}"#.to_string()
                    } else if line.contains("/fapi/v2/positionRisk") {
                        r#"[{"symbol":"BTCUSDT","positionAmt":"250.000","entryPrice":"50000","markPrice":"50000","unRealizedProfit":"0","leverage":"10"}]"#.to_string()
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        r#"{"code":200,"msg":"success"}"#.to_string()
                    } else {
                        r#"{"orderId":7771,"status":"FILLED","executedQty":"120.000","avgPrice":"50000.0"}"#.to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("mock exec");
        let btc_spec = default_symbol_trade_spec("BTCUSDT");
        let mut specs = HashMap::new();
        specs.insert("BTCUSDT".to_string(), btc_spec.clone());

        let actions = exec
            .emergency_close_all("k", "s", &["BTCUSDT".into()], &specs)
            .await
            .expect("chunked emergency close must succeed");
        assert!(
            actions[0].contains("120.000+120.000+10.000"),
            "expected chunked close summary, got {actions:?}"
        );

        requests.lock().unwrap().clear();
        let reduce_req = TestnetOrderRequest {
            symbol: "BTCUSDT",
            side: PositionSideLabel::Long,
            qty: 130.0,
            stop_price: 50_000.0,
            take_profit_price: None,
            client_order_id: "bcm_556_red",
            spec: Some(&btc_spec),
            reference_price: None,
        };
        let red_receipt = exec
            .reduce_position_with_stop("k", "s", &reduce_req, 120.0)
            .await
            .expect("chunked 2R reduce must succeed");
        assert!(red_receipt.executed_qty > 0.0);
        let recorded = requests.lock().unwrap();
        let market_posts: Vec<&String> = recorded
            .iter()
            .filter(|r| r.contains("POST /fapi/v1/order") && r.contains("type=MARKET"))
            .collect();
        assert_eq!(market_posts.len(), 2, "130 BTC reduce must split into 2 MARKET slices (120 + 10): {market_posts:?}");
    }

    #[test]
    fn test_shared_testnet_time_map_bounded_at_64() {
        for idx in 0..80 {
            let _ = shared_time_state(&format!("https://testnet-{idx}.example.com"));
        }
        let map = SHARED_TESTNET_TIME_MAP
            .get()
            .expect("SHARED_TESTNET_TIME_MAP initialized")
            .read()
            .expect("read lock");
        assert!(
            map.len() <= 64,
            "SHARED_TESTNET_TIME_MAP must stay bounded at <= 64 entries, got {}",
            map.len()
        );
    }

    #[tokio::test]
    async fn test_issue_575_testnet_418_arms_shared_cooldown_and_429_respects_long_retry_after() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_bg = hits.clone();
        let mode = Arc::new(AtomicU8::new(0)); // 0 => 418, 1 => 429 long
        let mode_bg = mode.clone();

        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let h = hits_bg.clone();
                let m = mode_bg.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let resp = if m.load(Ordering::Relaxed) == 0 {
                        "HTTP/1.1 418 I'm a teapot\r\nRetry-After: 20\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string()
                    } else {
                        "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 25\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string()
                    };
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let base = format!("http://{addr}");
        let exec_a = TestnetExecutor::new(Some(&base)).expect("exec_a");
        let exec_b = TestnetExecutor::new(Some(&base)).expect("exec_b");

        let err1 = exec_a
            .fetch_usdt_balance("k", "s")
            .await
            .expect_err("first 418 must fail");
        assert!(err1.contains("418"), "got {err1}");
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Second executor targeting same Testnet base URL must share 418 cooldown and skip network
        let err2 = exec_b
            .fetch_usdt_balance("k", "s")
            .await
            .expect_err("second call during 418 cooldown must be blocked locally");
        assert!(err2.contains("418"), "got {err2}");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "shared 418 cooldown must block subsequent calls without hitting Testnet"
        );

        // Now test 429 with Retry-After: 25 on a separate mock port (must fail fast instead of clamping to 5s sleep)
        let listener2 = TcpListener::bind("127.0.0.1:0").await.expect("bind2");
        let addr2 = listener2.local_addr().expect("addr2");
        let hits2 = Arc::new(AtomicUsize::new(0));
        let hits2_bg = hits2.clone();
        let srv2 = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener2.accept().await {
                let h = hits2_bg.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let resp = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 25\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });
        let exec2 = TestnetExecutor::new(Some(&format!("http://{addr2}"))).expect("exec2");
        let started = std::time::Instant::now();
        let err_429 = exec2
            .fetch_usdt_balance("k", "s")
            .await
            .expect_err("429 Retry-After: 25 must return RateLimited immediately");
        assert!(err_429.contains("429"), "got {err_429}");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "429 Retry-After: 25 must NOT sleep 5s+ and retry blindly (elapsed={:?})",
            started.elapsed()
        );
        assert_eq!(hits2.load(Ordering::SeqCst), 1);

        srv.abort();
        srv2.abort();
    }

    #[tokio::test]
    async fn test_issue606_and_625_hedge_compensate_side_isolation_and_avg_price_and_empty_fills() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let (status, body) = if line.contains("/fapi/v1/positionSide/dual") {
                        ("200 OK", r#"{"dualSidePosition":true}"#)
                    } else if line.contains("type=STOP_MARKET") {
                        ("400 Bad Request", r#"{"code":-2021,"msg":"Order would immediately trigger."}"#)
                    } else if line.contains("/fapi/v2/positionRisk") {
                        (
                            "200 OK",
                            r#"[
                                {"symbol":"BTCUSDT","positionAmt":"0.05","positionSide":"LONG","entryPrice":"50000","markPrice":"50100","unRealizedProfit":"5","leverage":"5"},
                                {"symbol":"BTCUSDT","positionAmt":"-0.08","positionSide":"SHORT","entryPrice":"51000","markPrice":"50100","unRealizedProfit":"72","leverage":"5"}
                            ]"#,
                        )
                    } else if line.contains("/fapi/v1/openOrders") {
                        (
                            "200 OK",
                            r#"[
                                {"orderId":7798,"symbol":"BTCUSDT","positionSide":"LONG","type":"STOP_MARKET"},
                                {"orderId":7799,"symbol":"BTCUSDT","positionSide":"SHORT","type":"STOP_MARKET"}
                            ]"#,
                        )
                    } else if line.contains("/fapi/v1/userTrades") {
                        ("200 OK", "[]")
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        ("200 OK", r#"{"code":200,"msg":"success"}"#)
                    } else if line.contains("POST /fapi/v1/order") && line.contains("positionSide=LONG") && line.contains("side=SELL") {
                        ("200 OK", r#"{"orderId":7702,"status":"FILLED","executedQty":"0.05","avgPrice":"50123.4"}"#)
                    } else {
                        ("200 OK", r#"{"orderId":7701,"status":"FILLED","executedQty":"0.05","avgPrice":"50000.0"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        // #625: empty fills returns Ok(None) without panic
        let empty_fill = exec
            .fetch_recent_close_fill_price("k", "s", "BTCUSDT", PositionSideLabel::Long, 1_000)
            .await
            .expect("empty userTrades must return Ok(None)");
        assert!(empty_fill.is_none());

        // #606: Stop rejection compensation in Hedge mode must close ONLY LONG (not SHORT) and return close_avg_price
        let err = exec
            .place_market_order_with_stop(
                "k",
                "s",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.05,
                    stop_price: 49_000.0,
                    take_profit_price: None,
                    client_order_id: "bcm_hedge_cmp_1",
                    spec: None,
                    reference_price: Some(50_000.0),
                },
            )
            .await
            .expect_err("stop rejection must compensate");
        match err {
            TestnetOrderError::StopRejectedCompensated {
                close_order_id,
                close_avg_price,
                ..
            } => {
                assert_eq!(close_order_id, Some(7702));
                assert_eq!(close_avg_price.as_deref(), Some("50123.4"));
            }
            other => panic!("unexpected error variant: {other:?}"),
        }

        {
            let recorded = requests.lock().unwrap();
            assert!(
                !recorded.iter().any(|l| l.contains("POST /fapi/v1/order") && l.contains("positionSide=SHORT")),
                "Hedge-mode LONG compensation must NEVER close opposite SHORT position: {recorded:?}"
            );
            assert!(
                !recorded.iter().any(|l| l.contains("DELETE /fapi/v1/allOpenOrders")),
                "Hedge-mode LONG compensation must NEVER call allOpenOrders: {recorded:?}"
            );
            assert!(
                recorded.iter().any(|l| l.contains("DELETE /fapi/v1/order") && l.contains("orderId=7798")),
                "Hedge-mode LONG compensation must cancel LONG open order 7798: {recorded:?}"
            );
            assert!(
                !recorded.iter().any(|l| l.contains("DELETE /fapi/v1/order") && l.contains("orderId=7799")),
                "Hedge-mode LONG compensation must NEVER cancel opposite SHORT open order 7799: {recorded:?}"
            );
        }

        // Also verify replace_protective_stop -> replace_symbol_stop_or_compensate -> close_positions_with_fills_internal
        // closes ONLY LONG and preserves SHORT position & SHORT open order 7799 while returning close_avg_price.
        requests.lock().unwrap().clear();
        let rep_err = exec
            .replace_protective_stop(
                "k",
                "s",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.05,
                    stop_price: 49_500.0,
                    take_profit_price: None,
                    client_order_id: "bcm_hedge_rep_1",
                    spec: None,
                    reference_price: None,
                },
            )
            .await
            .expect_err("stop rejection in replace_protective_stop must compensate");
        match rep_err {
            TestnetOrderError::StopRejectedCompensated {
                close_order_id,
                close_avg_price,
                ..
            } => {
                assert_eq!(close_order_id, Some(7702));
                assert_eq!(close_avg_price.as_deref(), Some("50123.4"));
            }
            other => panic!("unexpected error variant: {other:?}"),
        }
        let rep_recorded = requests.lock().unwrap();
        assert!(
            !rep_recorded.iter().any(|l| l.contains("POST /fapi/v1/order") && l.contains("positionSide=SHORT")),
            "replace_symbol_stop_or_compensate must NEVER close opposite SHORT position: {rep_recorded:?}"
        );
        assert!(
            !rep_recorded.iter().any(|l| l.contains("DELETE /fapi/v1/allOpenOrders")),
            "replace_symbol_stop_or_compensate in Hedge mode must NEVER call allOpenOrders: {rep_recorded:?}"
        );
        assert!(
            !rep_recorded.iter().any(|l| l.contains("DELETE /fapi/v1/order") && l.contains("orderId=7799")),
            "replace_symbol_stop_or_compensate must NEVER cancel opposite SHORT order 7799: {rep_recorded:?}"
        );
        srv.abort();
    }

    #[tokio::test]
    async fn test_issue606_hedge_mode_query_error_and_partial_reduce_chunk_failure() {
        // 1) /fapi/v1/positionSide/dual HTTP 500 must return Err (never silently assume one-way mode)
        let listener1 = TcpListener::bind("127.0.0.1:0").await.expect("bind1");
        let addr1 = listener1.local_addr().expect("addr1");
        let srv1 = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener1.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let body = r#"{"code":-1000,"msg":"internal error"}"#;
                    let resp = format!(
                        "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });
        let exec1 = TestnetExecutor::new(Some(&format!("http://{addr1}"))).expect("exec1");
        let mode_err = exec1
            .place_market_order_with_stop(
                "key_err",
                "sec_err",
                &TestnetOrderRequest {
                    symbol: "BTCUSDT",
                    side: PositionSideLabel::Long,
                    qty: 0.05,
                    stop_price: 49_000.0,
                    take_profit_price: None,
                    client_order_id: "bcm_mode_err",
                    spec: None,
                    reference_price: None,
                },
            )
            .await
            .expect_err("positionSide/dual failure must abort instead of defaulting to one-way");
        assert!(
            matches!(mode_err, TestnetOrderError::EntryRejected(ref m) if m.contains("positionSide/dual")),
            "unexpected error: {mode_err:?}"
        );
        srv1.abort();

        // 2) Multi-chunk reduce_position_with_stop failing on chunk 1 after chunk 0 filled
        //    must return PartialReduceIncomplete with chunk 0 executed_qty & avg_price
        let listener2 = TcpListener::bind("127.0.0.1:0").await.expect("bind2");
        let addr2 = listener2.local_addr().expect("addr2");
        let chunk_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let chunk_calls_c = chunk_calls.clone();
        let srv2 = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener2.accept().await {
                let cc = chunk_calls_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    let (status, body) = if line.contains("/fapi/v1/positionSide/dual") {
                        ("200 OK", r#"{"dualSidePosition":false}"#)
                    } else if line.contains("POST /fapi/v1/order") {
                        let idx = cc.fetch_add(1, Ordering::SeqCst);
                        if idx == 0 {
                            ("200 OK", r#"{"orderId":8801,"status":"FILLED","executedQty":"50","avgPrice":"1.25"}"#)
                        } else {
                            ("400 Bad Request", r#"{"code":-1003,"msg":"too many orders"}"#)
                        }
                    } else {
                        ("200 OK", "{}")
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });
        let exec2 = TestnetExecutor::new(Some(&format!("http://{addr2}"))).expect("exec2");
        let spec = SymbolTradeSpec {
            step_size: 1.0,
            min_qty: 1.0,
            max_qty: Some(50.0),
            market_max_qty: Some(50.0),
            min_notional: 5.0,
            tick_size: 0.0001,
            ..default_symbol_trade_spec("DOGEUSDT")
        };
        let err = exec2
            .reduce_position_with_stop(
                "key_chunk",
                "sec_chunk",
                &TestnetOrderRequest {
                    symbol: "DOGEUSDT",
                    side: PositionSideLabel::Long,
                    qty: 80.0,
                    stop_price: 1.0,
                    take_profit_price: None,
                    client_order_id: "bcm_chunk_2r",
                    spec: Some(&spec),
                    reference_price: None,
                },
                80.0,
            )
            .await
            .expect_err("second chunk failure must return PartialReduceIncomplete");
        assert_eq!(
            err.partial_reduce_fill(),
            Some((50.0, 1.25)),
            "expected partial_reduce_fill=(50.0, 1.25), got {err:?}"
        );
        srv2.abort();
    }

    #[tokio::test]
    async fn test_issue_640_testnet_set_leverage_clamps_extreme_response_and_caps_body() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    if req.contains("/fapi/v1/leverage") {
                        let body = r#"{"leverage":999999999999}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = s.write_all(resp.as_bytes()).await;
                    } else if req.contains("/fapi/v1/time") {
                        let body = r#"{"serverTime":1750000000000}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = s.write_all(resp.as_bytes()).await;
                    } else {
                        let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 52428800\r\nConnection: close\r\n\r\n";
                        let _ = s.write_all(resp.as_bytes()).await;
                    }
                });
            }
        });

        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let lev = exec
            .set_leverage("k", "s", "BTCUSDT", 10)
            .await
            .expect("set_leverage");
        assert!(
            (1..=125).contains(&lev),
            "set_leverage must clamp extreme response into 1..=125, got {lev}"
        );

        let err = exec
            .fetch_usdt_balance_info("k", "s")
            .await
            .expect_err("oversized 50MB response must fail");
        assert!(
            err.contains("超出上限"),
            "expected size limit error, got: {err}"
        );
        srv.abort();
    }
}
