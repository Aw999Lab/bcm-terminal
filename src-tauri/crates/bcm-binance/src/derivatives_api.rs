use crate::endpoints::{ProxyHttpClients, SystemProxyDetector, CLIENT_USER_AGENT};
use crate::futures_api::{sync_futures_server_clock, FuturesServerClock};
use crate::{ensure_rustls_provider, BinanceNetError, EndpointPool};
use bcm_anomaly::{
    compute_annualized_funding_pct, estimate_liquidation_bands, rank_funding_extremes,
    sanitize_funding_interval_hours, DerivativesOverview, FundingRateRankItem,
    LiquidationOrderTick, LongShortRatioPoint, OiSeriesPoint, TakerVolumePoint,
    DEFAULT_FUNDING_INTERVAL_HOURS,
};
use bcm_core::ProxyMode;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;

const FUNDING_INFO_CACHE_TTL_MS: i64 = 10 * 60 * 1000;
pub type FundingInfoCache = Arc<RwLock<Option<(i64, HashMap<String, u32>)>>>;

/// Best-effort derivatives microstructure snapshot for strategy crowding guards.
/// Unavailable sub-metrics are represented as `f64::NAN` (never synthetic `50.0` / `1.0`),
/// while `degraded_warnings` surfaces which non-core sub-endpoints failed or returned non-array data.
#[derive(Debug, Clone)]
pub struct StrategyMicrostructureRaw {
    pub funding_rate_pct: f64,
    pub basis_pct: f64,
    pub current_oi_usdt: f64,
    pub oi_change_1h_pct: f64,
    pub oi_change_4h_pct: f64,
    pub top_trader_long_pct: f64,
    pub top_trader_ls_ratio: f64,
    pub taker_bs_ratio: f64,
    pub degraded_warnings: Vec<String>,
}

fn parse_f64(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().filter(|x| x.is_finite()).unwrap_or(0.0),
        Some(Value::String(s)) => s
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|x| x.is_finite())
            .unwrap_or(0.0),
        _ => 0.0,
    }
}

fn parse_i64(v: Option<&Value>) -> i64 {
    crate::futures_api::parse_i64_val(v).unwrap_or(0)
}

pub fn validate_symbol(raw: &str) -> Result<String, BinanceNetError> {
    let s = raw.trim().to_ascii_uppercase();
    if s.is_empty() || s.len() > 24 || !s.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(BinanceNetError::InvalidPayload(format!(
            "invalid contract symbol: {}",
            bcm_core::truncate_for_error(raw, 48)
        )));
    }
    Ok(s)
}

fn normalize_period(raw: &str) -> &'static str {
    match raw.trim() {
        "15m" => "15m",
        "1h" => "1h",
        "4h" => "4h",
        _ => "5m",
    }
}

pub type CoinGlassCache = Arc<RwLock<Option<(i64, HashMap<String, (f64, f64)>)>>>;

pub fn new_cg_cache() -> CoinGlassCache {
    Arc::new(RwLock::new(None))
}

fn build_cg_http_clients_with_sig(
    proxy_mode: &ProxyMode,
    sys_sig: Option<&str>,
    detector: &SystemProxyDetector,
) -> Result<ProxyHttpClients, String> {
    ensure_rustls_provider();
    ProxyHttpClients::build_with_sys_sig(
        proxy_mode,
        sys_sig.map(str::to_string),
        Duration::from_millis(2_500),
        Some(CLIENT_USER_AGENT),
        detector.uses_explicit_proxy_url(),
    )
    .map_err(|e| match proxy_mode {
        ProxyMode::CustomProxy { .. } => {
            format!("自定义代理配置无效，已阻止 CoinGlass 直连外发：{e}")
        }
        ProxyMode::SystemProxy => {
            format!("系统代理配置无效，已阻止 CoinGlass 直连外发：{e}")
        }
        ProxyMode::DirectFirstAuto => format!("初始化 CoinGlass 网络客户端失败：{e}"),
    })
}

#[derive(Debug, Clone)]
pub struct DerivativesHttpPool {
    proxy_mode: ProxyMode,
    system_proxy_sig: Option<String>,
    detector: SystemProxyDetector,
    cg_clients: Result<ProxyHttpClients, String>,
    cg_cache: CoinGlassCache,
    cg_inflight: Arc<tokio::sync::Mutex<()>>,
    funding_info_cache: FundingInfoCache,
    funding_info_inflight: Arc<tokio::sync::Mutex<()>>,
    clock: Arc<FuturesServerClock>,
}

impl DerivativesHttpPool {
    pub fn new(proxy_mode: &ProxyMode) -> Self {
        Self::new_with_detector(proxy_mode, SystemProxyDetector::Os)
    }

    fn new_with_detector(proxy_mode: &ProxyMode, detector: SystemProxyDetector) -> Self {
        let sys_sig = if matches!(proxy_mode, ProxyMode::CustomProxy { .. }) {
            None
        } else {
            detector.current_signature()
        };
        let cg_clients =
            build_cg_http_clients_with_sig(proxy_mode, sys_sig.as_deref(), &detector);
        Self {
            proxy_mode: proxy_mode.clone(),
            system_proxy_sig: sys_sig,
            detector,
            cg_clients,
            cg_cache: new_cg_cache(),
            cg_inflight: Arc::new(tokio::sync::Mutex::new(())),
            funding_info_cache: Arc::new(RwLock::new(None)),
            funding_info_inflight: Arc::new(tokio::sync::Mutex::new(())),
            clock: Arc::new(FuturesServerClock::new()),
        }
    }

    pub fn with_shared_clock(mut self, clock: Arc<FuturesServerClock>) -> Self {
        self.clock = clock;
        self
    }

    #[cfg(test)]
    pub(crate) fn new_with_proxy_detector_for_test(
        proxy_mode: &ProxyMode,
        detector_fn: Arc<dyn Fn() -> Option<String> + Send + Sync>,
    ) -> Self {
        Self::new_with_detector(proxy_mode, SystemProxyDetector::Mock(detector_fn))
    }

    pub fn build_cg_client_for(
        proxy_mode: &ProxyMode,
    ) -> (Option<String>, Result<ProxyHttpClients, String>) {
        let detector = SystemProxyDetector::Os;
        let next_sig = if matches!(proxy_mode, ProxyMode::CustomProxy { .. }) {
            None
        } else {
            detector.current_signature()
        };
        let clients = build_cg_http_clients_with_sig(proxy_mode, next_sig.as_deref(), &detector);
        (next_sig, clients)
    }

    pub fn apply_prepared_proxy(
        &mut self,
        proxy_mode: &ProxyMode,
        next_sig: Option<String>,
        next_clients: Result<ProxyHttpClients, String>,
    ) -> bool {
        if &self.proxy_mode != proxy_mode || self.system_proxy_sig != next_sig {
            self.proxy_mode = proxy_mode.clone();
            self.system_proxy_sig = next_sig;
            self.cg_clients = next_clients;
            true
        } else {
            false
        }
    }

    pub fn update_proxy(&mut self, proxy_mode: &ProxyMode) -> bool {
        let next_sig = if matches!(proxy_mode, ProxyMode::CustomProxy { .. }) {
            None
        } else {
            self.detector.current_signature()
        };
        if &self.proxy_mode != proxy_mode || self.system_proxy_sig != next_sig {
            self.proxy_mode = proxy_mode.clone();
            self.system_proxy_sig = next_sig.clone();
            self.cg_clients =
                build_cg_http_clients_with_sig(proxy_mode, next_sig.as_deref(), &self.detector);
            true
        } else {
            false
        }
    }

    pub fn client_for(
        &mut self,
        pool: Arc<EndpointPool>,
        proxy_mode: &ProxyMode,
    ) -> DerivativesClient {
        self.update_proxy(proxy_mode);
        DerivativesClient::with_shared_and_clock(
            pool,
            self.cg_clients.clone(),
            self.cg_cache.clone(),
            self.funding_info_cache.clone(),
            self.clock.clone(),
        )
        .with_inflight_locks(self.cg_inflight.clone(), self.funding_info_inflight.clone())
    }

    pub fn matches_proxy_mode_and_sig(
        &self,
        proxy_mode: &ProxyMode,
        sys_sig: Option<&str>,
    ) -> bool {
        if &self.proxy_mode != proxy_mode {
            return false;
        }
        if matches!(proxy_mode, ProxyMode::CustomProxy { .. }) {
            return true;
        }
        self.system_proxy_sig.as_deref() == sys_sig
    }

    pub fn matches_proxy(&self, proxy_mode: &ProxyMode) -> bool {
        if &self.proxy_mode != proxy_mode {
            return false;
        }
        if matches!(proxy_mode, ProxyMode::CustomProxy { .. }) {
            return true;
        }
        self.system_proxy_sig == self.detector.current_signature()
    }

    #[cfg(test)]
    pub(crate) fn system_proxy_signature(&self) -> Option<&str> {
        self.system_proxy_sig.as_deref()
    }

    pub fn build_client(&self, pool: Arc<EndpointPool>) -> DerivativesClient {
        DerivativesClient::with_shared_and_clock(
            pool,
            self.cg_clients.clone(),
            self.cg_cache.clone(),
            self.funding_info_cache.clone(),
            self.clock.clone(),
        )
    }

    pub fn build_client_with_clock(
        &self,
        pool: Arc<EndpointPool>,
        clock: Arc<FuturesServerClock>,
    ) -> DerivativesClient {
        DerivativesClient::with_shared_and_clock(
            pool,
            self.cg_clients.clone(),
            self.cg_cache.clone(),
            self.funding_info_cache.clone(),
            clock,
        )
        .with_inflight_locks(self.cg_inflight.clone(), self.funding_info_inflight.clone())
    }

    pub fn cg_cache(&self) -> &CoinGlassCache {
        &self.cg_cache
    }
}

fn parse_oi_series_json(oi_root: &Value) -> Vec<OiSeriesPoint> {
    let mut oi_series: Vec<OiSeriesPoint> = Vec::new();
    if let Some(arr) = oi_root.as_array() {
        let mut prev_val: Option<f64> = None;
        for row in arr {
            let qty = parse_f64(row.get("sumOpenInterest"));
            let val = parse_f64(row.get("sumOpenInterestValue"));
            let ts = parse_i64(row.get("timestamp"));
            let chg = match prev_val {
                Some(p) if p > 1e-6 => bcm_core::finite_or_zero((val - p) / p * 100.0),
                _ => 0.0,
            };
            if val > 0.0 {
                prev_val = Some(val);
                oi_series.push(OiSeriesPoint {
                    timestamp_ms: ts,
                    open_interest_qty: qty,
                    open_interest_usdt: val,
                    change_pct: chg,
                });
            }
        }
    }
    oi_series
}

#[derive(Debug, Clone)]
pub struct DerivativesClient {
    pool: Arc<EndpointPool>,
    cg_clients: Result<ProxyHttpClients, String>,
    cg_cache: CoinGlassCache,
    cg_inflight: Arc<tokio::sync::Mutex<()>>,
    funding_info_cache: FundingInfoCache,
    funding_info_inflight: Arc<tokio::sync::Mutex<()>>,
    clock: Arc<FuturesServerClock>,
}

impl DerivativesClient {
    pub fn with_proxy(pool: Arc<EndpointPool>, proxy_mode: &ProxyMode) -> Self {
        let (_, cg_clients) = DerivativesHttpPool::build_cg_client_for(proxy_mode);
        Self::with_shared(
            pool,
            cg_clients,
            new_cg_cache(),
            Arc::new(RwLock::new(None)),
        )
    }

    pub fn with_shared(
        pool: Arc<EndpointPool>,
        cg_clients: Result<ProxyHttpClients, String>,
        cg_cache: CoinGlassCache,
        funding_info_cache: FundingInfoCache,
    ) -> Self {
        Self::with_shared_and_clock(
            pool,
            cg_clients,
            cg_cache,
            funding_info_cache,
            Arc::new(FuturesServerClock::new()),
        )
    }

    pub fn with_shared_and_clock(
        pool: Arc<EndpointPool>,
        cg_clients: Result<ProxyHttpClients, String>,
        cg_cache: CoinGlassCache,
        funding_info_cache: FundingInfoCache,
        clock: Arc<FuturesServerClock>,
    ) -> Self {
        Self {
            pool,
            cg_clients,
            cg_cache,
            cg_inflight: Arc::new(tokio::sync::Mutex::new(())),
            funding_info_cache,
            funding_info_inflight: Arc::new(tokio::sync::Mutex::new(())),
            clock,
        }
    }

    pub fn with_inflight_locks(
        mut self,
        cg_inflight: Arc<tokio::sync::Mutex<()>>,
        funding_info_inflight: Arc<tokio::sync::Mutex<()>>,
    ) -> Self {
        self.cg_inflight = cg_inflight;
        self.funding_info_inflight = funding_info_inflight;
        self
    }

    pub fn server_now_ms(&self) -> i64 {
        self.clock.server_now_ms()
    }

    pub fn clock(&self) -> &Arc<FuturesServerClock> {
        &self.clock
    }

    async fn ensure_server_clock_synced(&self) -> i64 {
        if self.clock.needs_refresh(300_000, 30_000) {
            let _ = sync_futures_server_clock(&self.pool, &self.clock).await;
        }
        self.clock.server_now_ms()
    }

    pub fn pool(&self) -> Arc<EndpointPool> {
        self.pool.clone()
    }

    pub fn cg_cache(&self) -> &CoinGlassCache {
        &self.cg_cache
    }

    async fn try_get_or_fetch_funding_intervals(&self, now_ms: i64) -> Option<HashMap<String, u32>> {
        struct CacheRead {
            fresh: Option<HashMap<String, u32>>,
            stale: Option<HashMap<String, u32>>,
        }
        let read_cache = |guard: &Option<(i64, HashMap<String, u32>)>| -> CacheRead {
            if let Some((cached_at, map)) = guard.as_ref() {
                if !map.is_empty() && now_ms.saturating_sub(*cached_at) <= FUNDING_INFO_CACHE_TTL_MS {
                    return CacheRead {
                        fresh: Some(map.clone()),
                        stale: Some(map.clone()),
                    };
                }
                return CacheRead {
                    fresh: None,
                    stale: (!map.is_empty()).then(|| map.clone()),
                };
            }
            CacheRead {
                fresh: None,
                stale: None,
            }
        };

        {
            let guard = self.funding_info_cache.read().await;
            if let Some(fresh) = read_cache(&guard).fresh {
                return Some(fresh);
            }
        }

        let _inflight_guard = self.funding_info_inflight.lock().await;
        let stale_fallback = {
            let guard = self.funding_info_cache.read().await;
            let res = read_cache(&guard);
            if let Some(fresh) = res.fresh {
                return Some(fresh);
            }
            res.stale
        };

        let root = match self.pool.get_json("/fapi/v1/fundingInfo").await {
            Ok(v) => v,
            Err(err) => {
                eprintln!(
                    "[bcm-binance] /fapi/v1/fundingInfo failed, falling back to cached/default 8h: {err}"
                );
                return stale_fallback;
            }
        };
        let Some(arr) = root.as_array() else {
            eprintln!("[bcm-binance] /fapi/v1/fundingInfo returned non-array payload");
            return stale_fallback;
        };

        let mut fresh = HashMap::with_capacity(arr.len());
        for row in arr {
            let Some(sym) = row
                .get("symbol")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let hours = crate::futures_api::parse_u64_val(row.get("fundingIntervalHours"))
                .and_then(|h| u32::try_from(h).ok())
                .map(sanitize_funding_interval_hours)
                .unwrap_or(DEFAULT_FUNDING_INTERVAL_HOURS);
            fresh.insert(sym, hours);
        }

        if !fresh.is_empty() {
            let mut w = self.funding_info_cache.write().await;
            *w = Some((now_ms, fresh.clone()));
            Some(fresh)
        } else {
            eprintln!("[bcm-binance] /fapi/v1/fundingInfo returned empty list, falling back");
            stale_fallback
        }
    }

    async fn get_or_fetch_funding_intervals(&self, now_ms: i64) -> HashMap<String, u32> {
        self.try_get_or_fetch_funding_intervals(now_ms)
            .await
            .unwrap_or_default()
    }

    pub async fn get_symbol_funding_interval_hours(&self, symbol: &str, now_ms: i64) -> u32 {
        let sym = symbol.trim().to_ascii_uppercase();
        let intervals = self.get_or_fetch_funding_intervals(now_ms).await;
        intervals
            .get(&sym)
            .copied()
            .map(sanitize_funding_interval_hours)
            .unwrap_or(DEFAULT_FUNDING_INTERVAL_HOURS)
    }

    async fn resolve_overview_funding_interval_hours(
        &self,
        sym: &str,
        funding_snapshot: &[FundingRateRankItem],
        now_ms: i64,
    ) -> (u32, Option<String>) {
        if let Some(map) = self.try_get_or_fetch_funding_intervals(now_ms).await {
            return (
                map.get(sym)
                    .copied()
                    .map(sanitize_funding_interval_hours)
                    .unwrap_or(DEFAULT_FUNDING_INTERVAL_HOURS),
                None,
            );
        }
        let fallback_hours = funding_snapshot
            .iter()
            .find(|r| r.symbol.eq_ignore_ascii_case(sym))
            .map(|r| sanitize_funding_interval_hours(r.funding_interval_hours))
            .unwrap_or(DEFAULT_FUNDING_INTERVAL_HOURS);
        (
            fallback_hours,
            Some("资金费率结算周期接口 (/fapi/v1/fundingInfo) 暂不可用，当前按缓存或默认 8h 折算年化".into()),
        )
    }

    pub async fn fetch_perpetual_funding_rates(
        &self,
    ) -> Result<Vec<FundingRateRankItem>, BinanceNetError> {
        let local_now_ms = FuturesServerClock::local_now_ms();
        let (_, root_res, intervals) = tokio::join!(
            self.ensure_server_clock_synced(),
            self.pool.get_json("/fapi/v1/premiumIndex"),
            self.get_or_fetch_funding_intervals(local_now_ms)
        );
        let root = root_res?;
        let Some(arr) = root.as_array() else {
            return Err(BinanceNetError::InvalidPayload(
                "expected array from /fapi/v1/premiumIndex".into(),
            ));
        };

        let max_row_time_ms = arr
            .iter()
            .filter_map(|row| crate::futures_api::parse_i64_val(row.get("time")))
            .max()
            .unwrap_or(0);
        if max_row_time_ms > 0 {
            self.clock.seed_from_exchange_event_if_unsynced(max_row_time_ms);
        }
        let server_now_ms = self.clock.server_now_ms();

        let mut items = Vec::with_capacity(arr.len());
        for row in arr {
            let Some(sym) = row.get("symbol").and_then(|v| v.as_str()).map(str::trim) else {
                continue;
            };
            let next_funding_time_ms = parse_i64(row.get("nextFundingTime"));
            // Exclude quarterly delivery contracts (`_270326`, `nextFundingTime == 0`) AND delisted/settled contracts in the past
            if next_funding_time_ms <= server_now_ms.saturating_sub(300_000)
                || sym.contains('_')
                || (!sym.ends_with("USDT") && !sym.ends_with("USDC"))
            {
                continue;
            }
            let mark_price = parse_f64(row.get("markPrice"));
            let index_price = parse_f64(row.get("indexPrice"));
            if mark_price <= 0.0 {
                continue;
            }
            let sym_upper = sym.to_ascii_uppercase();
            let funding_interval_hours = intervals
                .get(&sym_upper)
                .copied()
                .map(sanitize_funding_interval_hours)
                .unwrap_or(DEFAULT_FUNDING_INTERVAL_HOURS);
            let rate_raw = parse_f64(row.get("lastFundingRate"));
            let funding_rate_pct = bcm_core::finite_or_zero(rate_raw * 100.0);
            let annualized_pct =
                compute_annualized_funding_pct(funding_rate_pct, funding_interval_hours);

            items.push(FundingRateRankItem {
                symbol: sym_upper,
                mark_price,
                index_price,
                funding_rate_pct,
                annualized_pct,
                funding_interval_hours,
                next_funding_time_ms,
            });
        }
        Ok(items)
    }

    async fn fetch_coinglass_1h_liq_map_with_base(
        &self,
        base_url: &str,
        api_key: &str,
        now_ms: i64,
        bypass_cache: bool,
    ) -> Result<HashMap<String, (f64, f64)>, String> {
        let trimmed_key = api_key.trim();
        if trimmed_key.is_empty() {
            return Err("请先配置 CoinGlass API Key".to_string());
        }

        if !bypass_cache {
            let guard = self.cg_cache.read().await;
            if let Some((cached_at, map)) = guard.as_ref() {
                if now_ms.saturating_sub(*cached_at) <= 25_000 {
                    return Ok(map.clone());
                }
            }
        }

        let _cg_inflight_guard = self.cg_inflight.lock().await;
        if !bypass_cache {
            let guard = self.cg_cache.read().await;
            if let Some((cached_at, map)) = guard.as_ref() {
                if now_ms.saturating_sub(*cached_at) <= 25_000 {
                    return Ok(map.clone());
                }
            }
        }

        let url = format!("{}/api/futures/liquidation/v2/coin-list", base_url.trim_end_matches('/'));
        let clients = self.cg_clients.as_ref().map_err(Clone::clone)?;
        let max_attempts = 3usize;
        let mut total_inline_wait = Duration::ZERO;
        let max_inline_wait = Duration::from_secs(10);
        let mut resp_opt = None;
        for attempt in 0..max_attempts {
            let resp = clients
                .send_request_with_fallback(&url, |c| c.get(&url).header("CG-API-KEY", trimmed_key))
                .await
                .map_err(|e| {
                    let clean = bcm_core::redact_url_userinfo(&e.without_url().to_string());
                    eprintln!("[bcm-binance] CoinGlass request failed: {clean}");
                    format!("CoinGlass 请求失败: {clean}")
                })?;
            let status = resp.status();
            if status.as_u16() == 429 {
                let now_unix = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                let retry_after = crate::endpoints::parse_retry_after_header_secs(resp.headers(), now_unix)
                    .map(|s| s.clamp(1, 60))
                    .unwrap_or(2);
                let wait = crate::endpoints::apply_backoff_jitter(Duration::from_secs(retry_after));
                if attempt + 1 < max_attempts
                    && retry_after <= 8
                    && total_inline_wait.saturating_add(wait) <= max_inline_wait
                {
                    tokio::time::sleep(wait).await;
                    total_inline_wait = total_inline_wait.saturating_add(wait);
                    continue;
                }
                eprintln!("[bcm-binance] CoinGlass HTTP 429 rate limited (retry_after={retry_after}s)");
                return Err(format!("CoinGlass 接口触发限流 (HTTP 429)，请约 {retry_after} 秒后再试"));
            }
            if status.is_server_error() && attempt + 1 < max_attempts {
                let backoff = Duration::from_millis(350_u64.saturating_mul((attempt as u64) + 1))
                    .saturating_add(crate::endpoints::jitter_duration_ms(40, 200));
                if total_inline_wait.saturating_add(backoff) <= max_inline_wait {
                    tokio::time::sleep(backoff).await;
                    total_inline_wait = total_inline_wait.saturating_add(backoff);
                    continue;
                }
            }
            resp_opt = Some(resp);
            break;
        }
        let resp = resp_opt.ok_or_else(|| "CoinGlass 请求重试已耗尽，请稍后重试".to_string())?;
        if !resp.status().is_success() {
            let status = resp.status();
            eprintln!("[bcm-binance] CoinGlass HTTP status error: {status}");
            return Err(format!("CoinGlass 接口返回 HTTP {status}"));
        }
        let json: Value = crate::read_response_json_limited(resp, crate::MAX_ONCHAIN_RESPONSE_BYTES)
            .await
            .map_err(|e| {
                let clean = bcm_core::redact_url_userinfo(&e);
                eprintln!("[bcm-binance] CoinGlass JSON parse/read failed: {clean}");
                format!("CoinGlass 响应读取或解析异常: {clean}")
            })?;
        let code = json.get("code").and_then(|v| v.as_str());
        if code != Some("0") {
            let raw_msg = json.get("msg").and_then(|v| v.as_str()).unwrap_or("unknown");
            let msg = bcm_core::redact_url_userinfo(raw_msg);
            eprintln!("[bcm-binance] CoinGlass business error code={code:?}: {msg}");
            return Err(match code {
                Some(c) if !c.trim().is_empty() => {
                    format!("CoinGlass 接口返回异常 (code={c}): {msg}")
                }
                _ => format!("CoinGlass 接口返回异常: {msg}"),
            });
        }
        let Some(list) = json.get("data").and_then(|v| v.as_array()) else {
            eprintln!("[bcm-binance] CoinGlass response missing data array");
            return Err("CoinGlass 响应缺少 data 数组".to_string());
        };
        let mut fresh_map = HashMap::with_capacity(list.len());
        for r in list {
            if let Some(coin) = r.get("symbol").and_then(|s| s.as_str()) {
                let l1 = parse_f64(r.get("longVolUsd1h"));
                let s1 = parse_f64(r.get("shortVolUsd1h"));
                fresh_map.insert(coin.to_string(), (l1, s1));
            }
        }
        {
            let mut w = self.cg_cache.write().await;
            *w = Some((now_ms, fresh_map.clone()));
        }
        Ok(fresh_map)
    }

    async fn try_fetch_coinglass_1h_liq_with_base(
        &self,
        base_url: &str,
        symbol: &str,
        api_key: &str,
        now_ms: i64,
    ) -> Result<Option<(f64, f64)>, String> {
        let base_coin = symbol
            .strip_suffix("USDT")
            .or_else(|| symbol.strip_suffix("USDC"))
            .unwrap_or(symbol);
        let map = self
            .fetch_coinglass_1h_liq_map_with_base(base_url, api_key, now_ms, false)
            .await?;
        Ok(map.get(base_coin).copied())
    }

    /// Verifies live CoinGlass Open API Key connectivity (bypassing cache) and returns coin count.
    pub async fn verify_coinglass_api_key(
        &self,
        api_key: &str,
        now_ms: i64,
    ) -> Result<usize, String> {
        let map = self
            .fetch_coinglass_1h_liq_map_with_base(
                "https://open-api-v3.coinglass.com",
                api_key,
                now_ms,
                true,
            )
            .await?;
        Ok(map.len())
    }

    async fn try_fetch_coinglass_1h_liq(
        &self,
        symbol: &str,
        api_key: &str,
        now_ms: i64,
    ) -> Result<Option<(f64, f64)>, String> {
        self.try_fetch_coinglass_1h_liq_with_base(
            "https://open-api-v3.coinglass.com",
            symbol,
            api_key,
            now_ms,
        )
        .await
    }

    pub async fn fetch_derivatives_overview(
        &self,
        symbol: &str,
        period: &str,
        funding_snapshot: &[FundingRateRankItem],
        recent_liqs: &[LiquidationOrderTick],
        coinglass_api_key: Option<&str>,
    ) -> Result<DerivativesOverview, BinanceNetError> {
        self.fetch_derivatives_overview_with_snapshot_freshness(
            symbol,
            period,
            funding_snapshot,
            true,
            recent_liqs,
            coinglass_api_key,
        )
        .await
    }

    pub async fn fetch_derivatives_overview_with_snapshot_freshness(
        &self,
        symbol: &str,
        period: &str,
        funding_snapshot: &[FundingRateRankItem],
        allow_snapshot_price: bool,
        recent_liqs: &[LiquidationOrderTick],
        coinglass_api_key: Option<&str>,
    ) -> Result<DerivativesOverview, BinanceNetError> {
        let sym = validate_symbol(symbol)?;
        let per = normalize_period(period);
        let local_now_ms = FuturesServerClock::local_now_ms();

        let prem_path = format!("/fapi/v1/premiumIndex?symbol={sym}");
        let rt_oi_path = format!("/fapi/v1/openInterest?symbol={sym}");
        let oi_path = format!("/futures/data/openInterestHist?symbol={sym}&period={per}&limit=24");
        let oi_5m_path = format!("/futures/data/openInterestHist?symbol={sym}&period=5m&limit=13");
        let ls_path =
            format!("/futures/data/topLongShortPositionRatio?symbol={sym}&period={per}&limit=24");
        let tk_path =
            format!("/futures/data/takerlongshortRatio?symbol={sym}&period={per}&limit=24");

        let cg_fut = async {
            match coinglass_api_key.filter(|k| !k.trim().is_empty()) {
                Some(k) => Some(self.try_fetch_coinglass_1h_liq(&sym, k, local_now_ms).await),
                None => None,
            }
        };
        let oi_5m_fut = async {
            if per == "5m" {
                Ok(None)
            } else {
                self.pool.get_json(&oi_5m_path).await.map(Some)
            }
        };

        let interval_fut =
            self.resolve_overview_funding_interval_hours(&sym, funding_snapshot, local_now_ms);
        let cached_prem = if allow_snapshot_price {
            funding_snapshot
                .iter()
                .find(|r| r.symbol.eq_ignore_ascii_case(&sym) && r.mark_price > 0.0)
        } else {
            None
        };
        let prem_raw_fut = async {
            if cached_prem.is_some() {
                Ok(None)
            } else {
                self.pool.get_json(&prem_path).await.map(Some)
            }
        };

        let (
            server_now_ms,
            prem_res,
            rt_oi_res,
            oi_res,
            oi_5m_res,
            ls_res,
            tk_res,
            cg_res,
            (funding_interval_hours, funding_info_warning),
        ) = tokio::join!(
            self.ensure_server_clock_synced(),
            prem_raw_fut,
            self.pool.get_json(&rt_oi_path),
            self.pool.get_json(&oi_path),
            oi_5m_fut,
            self.pool.get_json(&ls_path),
            self.pool.get_json(&tk_path),
            cg_fut,
            interval_fut,
        );

        let prem_opt = prem_res?;
        let rt_oi_val = rt_oi_res?;
        let oi_root = oi_res?;
        let oi_5m_opt = oi_5m_res?;
        let ls_root = ls_res?;
        let tk_root = tk_res?;

        if !oi_root.is_array() {
            return Err(BinanceNetError::InvalidPayload(format!(
                "expected array from openInterestHist for {sym}"
            )));
        }
        if oi_5m_opt.as_ref().is_some_and(|v| !v.is_array()) {
            return Err(BinanceNetError::InvalidPayload(format!(
                "expected array from 5m openInterestHist for {sym}"
            )));
        }
        let ls_arr = ls_root.as_array().ok_or_else(|| {
            BinanceNetError::InvalidPayload(format!(
                "expected array from topLongShortPositionRatio for {sym}"
            ))
        })?;
        let tk_arr = tk_root.as_array().ok_or_else(|| {
            BinanceNetError::InvalidPayload(format!(
                "expected array from takerlongshortRatio for {sym}"
            ))
        })?;

        let (mark_price, index_price, funding_rate_pct, next_funding_time_ms) =
            if let Some(prem) = prem_opt {
                (
                    parse_f64(prem.get("markPrice")),
                    parse_f64(prem.get("indexPrice")),
                    bcm_core::finite_or_zero(parse_f64(prem.get("lastFundingRate")) * 100.0),
                    parse_i64(prem.get("nextFundingTime")),
                )
            } else if let Some(item) = cached_prem {
                (
                    item.mark_price,
                    item.index_price,
                    item.funding_rate_pct,
                    item.next_funding_time_ms,
                )
            } else {
                return Err(BinanceNetError::InvalidPayload(format!(
                    "missing premiumIndex snapshot for {sym}"
                )));
            };
        let annualized_pct =
            compute_annualized_funding_pct(funding_rate_pct, funding_interval_hours);

        let oi_series = parse_oi_series_json(&oi_root);
        let kpi_5m_series = if per == "5m" {
            oi_series.clone()
        } else {
            oi_5m_opt
                .as_ref()
                .map(parse_oi_series_json)
                .unwrap_or_default()
        };

        let rt_oi_qty = {
            let qty = parse_f64(rt_oi_val.get("openInterest"));
            (qty > 0.0).then_some(qty)
        };
        let fallback_oi_usdt = oi_series
            .last()
            .or_else(|| kpi_5m_series.last())
            .map(|p| p.open_interest_usdt)
            .unwrap_or(0.0);
        let current_oi_usdt = match (rt_oi_qty, mark_price > 0.0) {
            (Some(qty), true) => bcm_core::finite_or(qty * mark_price, fallback_oi_usdt),
            _ => fallback_oi_usdt,
        };
        let oi_change_5m_pct = kpi_5m_series.last().map(|p| p.change_pct).unwrap_or(0.0);
        let oi_change_1h_pct = if kpi_5m_series.len() >= 13 {
            let lookback_idx = kpi_5m_series.len() - 13;
            let base = kpi_5m_series[lookback_idx].open_interest_usdt;
            if let (true, Some(latest_oi)) = (base > 1e-6, kpi_5m_series.last()) {
                bcm_core::finite_or_zero((latest_oi.open_interest_usdt - base) / base * 100.0)
            } else {
                0.0
            }
        } else {
            0.0
        };

        let top_ls_series: Vec<LongShortRatioPoint> = ls_arr
            .iter()
            .map(|r| LongShortRatioPoint {
                timestamp_ms: parse_i64(r.get("timestamp")),
                long_account_pct: bcm_core::finite_or_zero(parse_f64(r.get("longAccount")) * 100.0),
                short_account_pct: bcm_core::finite_or_zero(
                    parse_f64(r.get("shortAccount")) * 100.0,
                ),
                long_short_ratio: parse_f64(r.get("longShortRatio")),
            })
            .collect();

        let (top_trader_long_pct, top_trader_short_pct, top_trader_ls_ratio) = top_ls_series
            .last()
            .map(|p| (p.long_account_pct, p.short_account_pct, p.long_short_ratio))
            .unwrap_or((50.0, 50.0, 1.0));

        let taker_vol_series: Vec<TakerVolumePoint> = tk_arr
            .iter()
            .map(|r| TakerVolumePoint {
                timestamp_ms: parse_i64(r.get("timestamp")),
                buy_vol: parse_f64(r.get("buyVol")),
                sell_vol: parse_f64(r.get("sellVol")),
                buy_sell_ratio: parse_f64(r.get("buySellRatio")),
            })
            .collect();

        let (taker_buy_pct, taker_sell_pct, taker_bs_ratio) = taker_vol_series
            .last()
            .map(|t| {
                let sum = t.buy_vol + t.sell_vol;
                if sum.is_finite() && sum > 1e-8 {
                    (
                        bcm_core::finite_or(t.buy_vol / sum * 100.0, 50.0),
                        bcm_core::finite_or(t.sell_vol / sum * 100.0, 50.0),
                        t.buy_sell_ratio,
                    )
                } else {
                    (50.0, 50.0, 1.0)
                }
            })
            .unwrap_or((50.0, 50.0, 1.0));

        let mut liq_long_1h_usdt: f64 = bcm_core::finite_or_zero(
            recent_liqs
                .iter()
                .filter(|l| {
                    l.symbol.eq_ignore_ascii_case(&sym)
                        && server_now_ms.saturating_sub(l.timestamp_ms) <= 3_600_000
                        && l.side.eq_ignore_ascii_case("SELL")
                        && l.notional_usdt.is_finite()
                })
                .map(|l| l.notional_usdt)
                .sum(),
        );
        let mut liq_short_1h_usdt: f64 = bcm_core::finite_or_zero(
            recent_liqs
                .iter()
                .filter(|l| {
                    l.symbol.eq_ignore_ascii_case(&sym)
                        && server_now_ms.saturating_sub(l.timestamp_ms) <= 3_600_000
                        && l.side.eq_ignore_ascii_case("BUY")
                        && l.notional_usdt.is_finite()
                })
                .map(|l| l.notional_usdt)
                .sum(),
        );

        let mut coinglass_api_enhanced = false;
        let mut coinglass_error = None;
        match cg_res {
            Some(Ok(Some((cg_long, cg_short)))) => {
                if cg_long.is_finite() {
                    liq_long_1h_usdt = bcm_core::finite_or_zero(liq_long_1h_usdt.max(cg_long));
                }
                if cg_short.is_finite() {
                    liq_short_1h_usdt = bcm_core::finite_or_zero(liq_short_1h_usdt.max(cg_short));
                }
                coinglass_api_enhanced = true;
            }
            Some(Ok(None)) => {}
            Some(Err(err)) => {
                coinglass_error = Some(err);
            }
            None => {}
        }

        let liquidation_bands = estimate_liquidation_bands(
            mark_price,
            current_oi_usdt,
            top_trader_long_pct,
            taker_bs_ratio,
        );
        let (funding_top_positive, funding_top_negative) =
            rank_funding_extremes(funding_snapshot, 8);

        let mut sym_recent: Vec<LiquidationOrderTick> = recent_liqs
            .iter()
            .rev()
            .take(30)
            .cloned()
            .collect();
        sym_recent.sort_by_key(|b| std::cmp::Reverse(b.timestamp_ms));

        Ok(DerivativesOverview {
            symbol: sym,
            period: per.to_string(),
            mark_price,
            index_price,
            funding_rate_pct,
            funding_interval_hours,
            annualized_pct,
            next_funding_time_ms,
            current_oi_usdt,
            oi_change_5m_pct,
            oi_change_1h_pct,
            top_trader_long_pct,
            top_trader_short_pct,
            top_trader_ls_ratio,
            taker_buy_pct,
            taker_sell_pct,
            taker_bs_ratio,
            liq_long_1h_usdt,
            liq_short_1h_usdt,
            oi_series,
            top_ls_series,
            taker_vol_series,
            liquidation_bands,
            funding_top_positive,
            funding_top_negative,
            recent_liquidations: sym_recent,
            coinglass_api_enhanced,
            coinglass_error,
            funding_info_warning,
            fetched_at_ms: server_now_ms,
        })
    }

    /// Best-effort derivatives microstructure fetch for strategy 0-token crowding guards.
    /// Tolerates individual non-core sub-endpoint failures (e.g. `topLongShortPositionRatio` or
    /// `takerlongshortRatio` returning HTTP 400 on newer/minor contracts) by preserving funding rate
    /// and OI metrics, leaving unavailable metrics as `f64::NAN`, and reporting `degraded_warnings`.
    pub async fn fetch_strategy_microstructure(
        &self,
        symbol: &str,
        funding_snapshot: &[FundingRateRankItem],
        allow_snapshot_price: bool,
    ) -> Result<StrategyMicrostructureRaw, BinanceNetError> {
        let sym = validate_symbol(symbol)?;
        let prem_path = format!("/fapi/v1/premiumIndex?symbol={sym}");
        let rt_oi_path = format!("/fapi/v1/openInterest?symbol={sym}");
        let oi_path = format!("/futures/data/openInterestHist?symbol={sym}&period=1h&limit=24");
        let ls_path =
            format!("/futures/data/topLongShortPositionRatio?symbol={sym}&period=1h&limit=24");
        let tk_path = format!("/futures/data/takerlongshortRatio?symbol={sym}&period=1h&limit=24");

        let fresh_prem = if allow_snapshot_price {
            funding_snapshot
                .iter()
                .find(|r| r.symbol.eq_ignore_ascii_case(&sym) && r.mark_price > 0.0)
        } else {
            None
        };
        let fallback_prem = funding_snapshot
            .iter()
            .find(|r| r.symbol.eq_ignore_ascii_case(&sym) && r.mark_price > 0.0);

        let prem_fut = async {
            if fresh_prem.is_some() {
                Ok(None)
            } else {
                self.pool.get_json(&prem_path).await.map(Some)
            }
        };

        let (prem_res, rt_oi_res, oi_res, ls_res, tk_res) = tokio::join!(
            prem_fut,
            self.pool.get_json(&rt_oi_path),
            self.pool.get_json(&oi_path),
            self.pool.get_json(&ls_path),
            self.pool.get_json(&tk_path),
        );

        let mut warnings = Vec::new();
        let (mark_price, index_price, funding_rate_pct) = match prem_res {
            Ok(Some(prem)) => (
                parse_f64(prem.get("markPrice")),
                parse_f64(prem.get("indexPrice")),
                bcm_core::finite_or_zero(parse_f64(prem.get("lastFundingRate")) * 100.0),
            ),
            Ok(None) => {
                let item = fresh_prem.expect("fresh_prem checked");
                (item.mark_price, item.index_price, item.funding_rate_pct)
            }
            Err(err) => {
                if let Some(item) = fallback_prem {
                    warnings.push(format!("premiumIndex失败(回退本地费率缓存): {err}"));
                    (item.mark_price, item.index_price, item.funding_rate_pct)
                } else {
                    warnings.push(format!("premiumIndex失败: {err}"));
                    (0.0, 0.0, f64::NAN)
                }
            }
        };

        let basis_pct = if index_price > 0.0 && mark_price.is_finite() && mark_price > 0.0 {
            (mark_price / index_price - 1.0) * 100.0
        } else {
            f64::NAN
        };

        let oi_series = match oi_res {
            Ok(ref root) if root.is_array() => parse_oi_series_json(root),
            Ok(_) => {
                warnings.push("openInterestHist返回非数组".into());
                Vec::new()
            }
            Err(err) => {
                warnings.push(format!("openInterestHist失败: {err}"));
                Vec::new()
            }
        };

        let rt_oi_qty = match rt_oi_res {
            Ok(ref v) => {
                let qty = parse_f64(v.get("openInterest"));
                (qty > 0.0).then_some(qty)
            }
            Err(err) => {
                warnings.push(format!("openInterest失败: {err}"));
                None
            }
        };

        let fallback_oi_usdt = oi_series.last().map(|p| p.open_interest_usdt);
        let current_oi_usdt = match (rt_oi_qty, mark_price > 0.0) {
            (Some(qty), true) => {
                let v = qty * mark_price;
                if v.is_finite() {
                    v
                } else {
                    fallback_oi_usdt.unwrap_or(f64::NAN)
                }
            }
            _ => fallback_oi_usdt.unwrap_or(f64::NAN),
        };
        let oi_change_1h_pct = oi_series.last().map(|p| p.change_pct).unwrap_or(f64::NAN);
        let oi_change_4h_pct = if oi_series.len() >= 5 {
            let last = oi_series[oi_series.len() - 1].open_interest_usdt;
            let prev4 = oi_series[oi_series.len() - 5].open_interest_usdt;
            if prev4 > 0.0 && last.is_finite() && prev4.is_finite() {
                (last / prev4 - 1.0) * 100.0
            } else {
                oi_change_1h_pct
            }
        } else {
            oi_change_1h_pct
        };

        let (top_trader_long_pct, top_trader_ls_ratio) = match ls_res {
            Ok(ref root) => match root.as_array() {
                Some(arr) if !arr.is_empty() => {
                    let last = &arr[arr.len() - 1];
                    (
                        bcm_core::finite_or_zero(parse_f64(last.get("longAccount")) * 100.0),
                        parse_f64(last.get("longShortRatio")),
                    )
                }
                Some(_) => {
                    warnings.push("topLongShortPositionRatio无数据".into());
                    (f64::NAN, f64::NAN)
                }
                None => {
                    warnings.push("topLongShortPositionRatio返回非数组".into());
                    (f64::NAN, f64::NAN)
                }
            },
            Err(err) => {
                warnings.push(format!("topLongShortPositionRatio失败: {err}"));
                (f64::NAN, f64::NAN)
            }
        };

        let taker_bs_ratio = match tk_res {
            Ok(ref root) => match root.as_array() {
                Some(arr) if !arr.is_empty() => {
                    let r = parse_f64(arr[arr.len() - 1].get("buySellRatio"));
                    if r.is_finite() && r > 0.0 {
                        r
                    } else {
                        f64::NAN
                    }
                }
                Some(_) => {
                    warnings.push("takerlongshortRatio无数据".into());
                    f64::NAN
                }
                None => {
                    warnings.push("takerlongshortRatio返回非数组".into());
                    f64::NAN
                }
            },
            Err(err) => {
                warnings.push(format!("takerlongshortRatio失败: {err}"));
                f64::NAN
            }
        };

        if !funding_rate_pct.is_finite()
            && !current_oi_usdt.is_finite()
            && !oi_change_4h_pct.is_finite()
            && !top_trader_long_pct.is_finite()
            && !taker_bs_ratio.is_finite()
        {
            return Err(BinanceNetError::Transport(format!(
                "全部衍生品微结构子接口不可用 ({}): {}",
                sym,
                warnings.join("; ")
            )));
        }

        Ok(StrategyMicrostructureRaw {
            funding_rate_pct,
            basis_pct,
            current_oi_usdt,
            oi_change_1h_pct,
            oi_change_4h_pct,
            top_trader_long_pct,
            top_trader_ls_ratio,
            taker_bs_ratio,
            degraded_warnings: warnings,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bcm_core::ProxyMode;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_derivatives_router() -> (String, String, Arc<AtomicUsize>) {
        let funding_info_hits = Arc::new(AtomicUsize::new(0));
        let l451 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr451 = l451.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l451.accept().await {
                tokio::spawn(async move {
                    let mut b = [0u8; 1024];
                    let _ = s.read(&mut b).await;
                    let _ = s
                        .write_all(b"HTTP/1.1 451 Restricted\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                        .await;
                });
            }
        });

        let lok = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addrok = lok.local_addr().unwrap();
        let hits_clone = funding_info_hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = lok.accept().await {
                let hits_req = hits_clone.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let now_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0);
                    let fut_next = now_ms + 3_600_000;
                    let body = if first.contains("/fapi/v1/fundingInfo") {
                        hits_req.fetch_add(1, Ordering::SeqCst);
                        r#"[{"symbol":"AGTUSDT","fundingIntervalHours":4},{"symbol":"NMRUSDT","fundingIntervalHours":4},{"symbol":"ACEUSDT","fundingIntervalHours":1},{"symbol":"BTCUSDT","fundingIntervalHours":8}]"#.to_string()
                    } else if first.contains("/fapi/v1/premiumIndex?symbol=NMRUSDT") {
                        format!(
                            r#"{{"symbol":"NMRUSDT","markPrice":"12.50","indexPrice":"12.55","lastFundingRate":"-0.014638","nextFundingTime":{fut_next}}}"#
                        )
                    } else if first.contains("/fapi/v1/premiumIndex?symbol=BTCUSDT") {
                        format!(
                            r#"{{"symbol":"BTCUSDT","markPrice":"45100.0","indexPrice":"45110.0","lastFundingRate":"-0.0001805","nextFundingTime":{fut_next}}}"#
                        )
                    } else if first.contains("/fapi/v1/premiumIndex") {
                        format!(
                            r#"[{{"symbol":"BTCUSDT","markPrice":"45100.0","indexPrice":"45110.0","lastFundingRate":"-0.0001805","nextFundingTime":{fut_next}}},{{"symbol":"ETHUSDT_270326","markPrice":"2600.0","indexPrice":"2500.0","lastFundingRate":"0.0","nextFundingTime":0}},{{"symbol":"DEADUSDT","markPrice":"1.0","indexPrice":"1.0","lastFundingRate":"0.025","nextFundingTime":1700000000000}},{{"symbol":"AGTUSDT","markPrice":"0.023","indexPrice":"0.0229","lastFundingRate":"0.0015","nextFundingTime":{fut_next}}},{{"symbol":"NMRUSDT","markPrice":"12.50","indexPrice":"12.55","lastFundingRate":"-0.014638","nextFundingTime":{fut_next}}},{{"symbol":"ACEUSDT","markPrice":"0.52","indexPrice":"0.52","lastFundingRate":"-0.000455","nextFundingTime":{fut_next}}},{{"symbol":"ALT8HUSDT","markPrice":"1.20","indexPrice":"1.20","lastFundingRate":"-0.0010","nextFundingTime":{fut_next}}}]"#
                        )
                    } else if first.contains("/fapi/v1/openInterest?symbol=BTCUSDT") {
                        r#"{"symbol":"BTCUSDT","openInterest":"120000.0","time":1796453400000}"#.to_string()
                    } else if first.contains("/futures/data/openInterestHist?symbol=BTCUSDT&period=4h") {
                        r#"[{"symbol":"BTCUSDT","sumOpenInterest":"90000.0","sumOpenInterestValue":"4000000000.0","timestamp":1796400000000},{"symbol":"BTCUSDT","sumOpenInterest":"113700.0","sumOpenInterestValue":"5127870000.0","timestamp":1796414400000}]"#.to_string()
                    } else if first.contains("/futures/data/openInterestHist") {
                        r#"[{"symbol":"BTCUSDT","sumOpenInterest":"110000.0","sumOpenInterestValue":"4950000000.0","timestamp":1796453100000},{"symbol":"BTCUSDT","sumOpenInterest":"113700.0","sumOpenInterestValue":"5127870000.0","timestamp":1796453400000}]"#.to_string()
                    } else if first.contains("/futures/data/topLongShortPositionRatio") {
                        r#"[{"symbol":"BTCUSDT","longAccount":"0.6817","shortAccount":"0.3183","longShortRatio":"2.1419","timestamp":1796453400000}]"#.to_string()
                    } else if first.contains("/futures/data/takerlongshortRatio") {
                        r#"[{"buySellRatio":"1.2725","buyVol":"495.7","sellVol":"389.5","timestamp":1796453400000}]"#.to_string()
                    } else {
                        r#"[]"#.to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        (format!("http://{addr451}"), format!("http://{addrok}"), funding_info_hits)
    }

    #[tokio::test]
    async fn test_derivatives_client_fails_over_451_and_filters_delivery_contracts() {
        let (u451, uok, funding_info_hits) = spawn_derivatives_router().await;
        let pool = Arc::new(
            EndpointPool::new(vec![u451, uok], ProxyMode::DirectFirstAuto, Duration::from_secs(2))
                .unwrap(),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);

        let rates = client
            .fetch_perpetual_funding_rates()
            .await
            .expect("failover 451 and parse funding");
        assert_eq!(
            rates.len(),
            5,
            "Delivery ETHUSDT_270326 and delisted past-funding DEADUSDT must both be excluded"
        );
        assert!(rates.iter().all(|r| !r.symbol.contains('_') && r.symbol != "DEADUSDT"));

        // Verify 1h, 4h, 8h (explicit and omitted default) settlement intervals & annualized rates
        let ace = rates.iter().find(|r| r.symbol == "ACEUSDT").expect("ACEUSDT");
        assert_eq!(ace.funding_interval_hours, 1);
        assert!(
            (ace.annualized_pct - (-0.0455 * 24.0 * 365.0)).abs() < 0.05,
            "1h contract annualized_pct must be 24*365 multiplier, got {}",
            ace.annualized_pct
        );

        let nmr = rates.iter().find(|r| r.symbol == "NMRUSDT").expect("NMRUSDT");
        assert_eq!(nmr.funding_interval_hours, 4);
        assert!(
            (nmr.annualized_pct - (-1.4638 * 6.0 * 365.0)).abs() < 0.05,
            "4h contract annualized_pct must be 6*365 multiplier, got {}",
            nmr.annualized_pct
        );

        let alt8h = rates.iter().find(|r| r.symbol == "ALT8HUSDT").expect("ALT8HUSDT");
        assert_eq!(alt8h.funding_interval_hours, 8, "Missing symbol in fundingInfo must default to 8h");
        assert!((alt8h.annualized_pct - (-0.10 * 3.0 * 365.0)).abs() < 0.05);

        // Requesting period="4h" MUST still report true 5m OI delta (~3.59%), NOT 4h delta (+28.2%)!
        let ov_4h = client
            .fetch_derivatives_overview("BTCUSDT", "4h", &rates, &[], None)
            .await
            .expect("4h overview");
        assert_eq!(ov_4h.funding_interval_hours, 8);
        assert!(
            (ov_4h.oi_change_5m_pct - 3.59).abs() < 0.1,
            "4h period view must still report genuine 5m OI delta, got {}",
            ov_4h.oi_change_5m_pct
        );
        assert_eq!(
            ov_4h.oi_change_1h_pct, 0.0,
            "With only 2 x 5m bars (< 13 bars), 1h OI delta must not misreport 5m delta as 1h"
        );

        let overview = client
            .fetch_derivatives_overview("BTCUSDT", "5m", &rates, &[], None)
            .await
            .expect("derivatives overview");
        assert_eq!(overview.symbol, "BTCUSDT");
        assert!(
            (overview.oi_change_5m_pct
                - ((5_127_870_000.0 - 4_950_000_000.0) / 4_950_000_000.0 * 100.0))
                .abs()
                < 0.05
        );
        assert!((overview.top_trader_long_pct - 68.17).abs() < 0.05);
        assert_eq!(overview.liquidation_bands.len(), 8);
        assert_eq!(overview.funding_top_positive[0].symbol, "AGTUSDT");
        assert_eq!(overview.funding_top_positive[0].funding_interval_hours, 4);
        // Negative leaderboard must sort by annualized: NMRUSDT (-3205.7%, 4h) -> ACEUSDT (-398.6%, 1h) -> ALT8HUSDT (-109.5%, 8h)
        assert_eq!(
            overview
                .funding_top_negative
                .iter()
                .map(|i| i.symbol.as_str())
                .collect::<Vec<_>>(),
            vec!["NMRUSDT", "ACEUSDT", "ALT8HUSDT", "BTCUSDT"]
        );

        // Even with empty funding_snapshot, overview for NMRUSDT resolves 4h interval from cached /fapi/v1/fundingInfo
        let nmr_ov = client
            .fetch_derivatives_overview("NMRUSDT", "5m", &[], &[], None)
            .await
            .expect("nmr overview");
        assert_eq!(nmr_ov.funding_interval_hours, 4);
        assert!((nmr_ov.annualized_pct - (-3205.722)).abs() < 0.1);

        // Even if funding_snapshot carried a degraded 8h fallback, warm/live fundingInfo wins
        let degraded_snapshot = vec![FundingRateRankItem {
            symbol: "NMRUSDT".into(),
            mark_price: 12.50,
            index_price: 12.55,
            funding_rate_pct: -1.4638,
            annualized_pct: -1602.9,
            funding_interval_hours: 8,
            next_funding_time_ms: 1_796_457_600_000,
        }];
        let nmr_healed = client
            .fetch_derivatives_overview("NMRUSDT", "5m", &degraded_snapshot, &[], None)
            .await
            .expect("nmr overview healed from fundingInfo");
        assert_eq!(nmr_healed.funding_interval_hours, 4);
        assert!((nmr_healed.annualized_pct - (-3205.722)).abs() < 0.1);

        // Second call must reuse cached fundingInfo (hit count stays 1)
        let _ = client.fetch_perpetual_funding_rates().await.expect("cached fundingInfo");
        assert_eq!(funding_info_hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn test_fetch_derivatives_overview_uses_live_open_interest_when_available() {
        let (u451, uok, _) = spawn_derivatives_router().await;
        let pool = Arc::new(
            EndpointPool::new(vec![u451, uok], ProxyMode::DirectFirstAuto, Duration::from_secs(2))
                .unwrap(),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);
        let ov = client
            .fetch_derivatives_overview("BTCUSDT", "5m", &[], &[], None)
            .await
            .expect("overview with live openInterest");
        // Live /fapi/v1/openInterest = 120000.0 * markPrice 45100.0 = 5,412,000,000.0 (instead of stale 5m hist 5,127,870,000.0)
        assert!(
            (ov.current_oi_usdt - 5_412_000_000.0).abs() < 1.0,
            "expected live openInterest * mark_price = 5412000000, got {}",
            ov.current_oi_usdt
        );
    }

    #[tokio::test]
    async fn test_derivatives_overview_unknown_symbol_returns_invalid_symbol_without_451() {
        let l_api = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_api = l_api.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l_api.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    let body = r#"{"code":-1121,"msg":"Invalid symbol."}"#;
                    let resp = format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });
        let (u451, _, _) = spawn_derivatives_router().await;
        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr_api}"), u451],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);
        let err = client
            .fetch_derivatives_overview("NOTACOIN", "5m", &[], &[], None)
            .await
            .expect_err("NOTACOIN must return InvalidSymbol");
        let msg = err.to_string();
        assert!(matches!(err, BinanceNetError::InvalidSymbol(_)), "got {err:?}");
        assert!(msg.contains("NOTACOIN"), "got {msg}");
        assert!(!msg.contains("451"), "must not contain 451: {msg}");
    }

    #[tokio::test]
    #[ignore = "hits live Binance endpoints; run manually for real surface verification"]
    async fn test_live_binance_funding_info_intervals_and_annualized_ranking() {
        use crate::DEFAULT_FAPI_ENDPOINTS;
        let urls: Vec<String> = DEFAULT_FAPI_ENDPOINTS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let pool = Arc::new(
            EndpointPool::new(urls, ProxyMode::DirectFirstAuto, Duration::from_secs(6)).unwrap(),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);
        let rates = client
            .fetch_perpetual_funding_rates()
            .await
            .expect("live funding rates");
        assert!(!rates.is_empty());
        let non_8h_count = rates.iter().filter(|r| r.funding_interval_hours != 8).count();
        assert!(
            non_8h_count > 0,
            "Expected live perpetuals to contain 1h/4h non-8h contracts"
        );
        let (pos, neg) = rank_funding_extremes(&rates, 5);
        assert!(!pos.is_empty() && !neg.is_empty());
        for w in pos.windows(2) {
            assert!(w[0].annualized_pct >= w[1].annualized_pct);
        }
        for w in neg.windows(2) {
            assert!(w[0].annualized_pct <= w[1].annualized_pct);
        }
        println!(
            "LIVE_VERIFY funding: total={} non_8h={} top_pos={:?}({}h, {:.1}%) top_neg={:?}({}h, {:.1}%)",
            rates.len(),
            non_8h_count,
            pos[0].symbol,
            pos[0].funding_interval_hours,
            pos[0].annualized_pct,
            neg[0].symbol,
            neg[0].funding_interval_hours,
            neg[0].annualized_pct
        );
    }

    #[tokio::test]
    async fn test_fetch_derivatives_overview_propagates_sub_endpoint_error_instead_of_50_pct() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let now_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0);
                    let fut_next = now_ms + 3_600_000;
                    if first.contains("/futures/data/topLongShortPositionRatio") {
                        let body = r#"{"code":-1003,"msg":"too many requests"}"#;
                        let resp = format!(
                            "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = s.write_all(resp.as_bytes()).await;
                        return;
                    }
                    let body = if first.contains("/fapi/v1/premiumIndex") {
                        format!(
                            r#"{{"symbol":"BTCUSDT","markPrice":"45100.0","indexPrice":"45110.0","lastFundingRate":"0.0001","nextFundingTime":{fut_next}}}"#
                        )
                    } else if first.contains("/fapi/v1/openInterest") {
                        r#"{"symbol":"BTCUSDT","openInterest":"120000.0","time":1796453400000}"#.to_string()
                    } else if first.contains("/futures/data/openInterestHist") {
                        r#"[{"symbol":"BTCUSDT","sumOpenInterest":"110000.0","sumOpenInterestValue":"4950000000.0","timestamp":1796453100000}]"#.to_string()
                    } else if first.contains("/futures/data/takerlongshortRatio") {
                        r#"[{"buySellRatio":"1.27","buyVol":"495.7","sellVol":"389.5","timestamp":1796453400000}]"#.to_string()
                    } else {
                        "[]".to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);
        let err = client
            .fetch_derivatives_overview("BTCUSDT", "5m", &[], &[], None)
            .await
            .expect_err("sub-endpoint error on topLongShortPositionRatio must return Err instead of synthetic 50%/50%/1.0");
        assert!(!err.to_string().is_empty());

        // Best-effort strategy microstructure must survive sub-endpoint 400/500 while reporting degraded_warnings
        // and keeping unavailable metrics as NaN instead of synthetic 50%/1.0
        let micro = client
            .fetch_strategy_microstructure("BTCUSDT", &[], false)
            .await
            .expect("strategy microstructure must degrade gracefully when topLongShortPositionRatio fails");
        assert!((micro.funding_rate_pct - 0.01).abs() < 1e-6);
        assert!(micro.top_trader_long_pct.is_nan());
        assert!(micro.top_trader_ls_ratio.is_nan());
        assert!((micro.taker_bs_ratio - 1.27).abs() < 1e-6);
        assert!(
            micro
                .degraded_warnings
                .iter()
                .any(|w| w.contains("topLongShortPositionRatio")),
            "expected warning for failed sub-endpoint, got: {:?}",
            micro.degraded_warnings
        );
    }

    #[tokio::test]
    async fn test_fetch_derivatives_overview_records_coinglass_error_and_propagates_5m_oi_error() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let now_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0);
                    let fut_next = now_ms + 3_600_000;
                    if first.contains("/api/futures/liquidation/v2/coin-list") {
                        let body = r#"{"code":"401","msg":"invalid api key"}"#;
                        let resp = format!(
                            "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = s.write_all(resp.as_bytes()).await;
                        return;
                    }
                    if first.contains("/futures/data/openInterestHist?symbol=BTCUSDT&period=5m") {
                        let body = r#"{"code":-1003,"msg":"5m oi unavailable"}"#;
                        let resp = format!(
                            "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = s.write_all(resp.as_bytes()).await;
                        return;
                    }
                    let body = if first.contains("/fapi/v1/premiumIndex") {
                        format!(
                            r#"{{"symbol":"BTCUSDT","markPrice":"45100.0","indexPrice":"45110.0","lastFundingRate":"0.0001","nextFundingTime":{fut_next}}}"#
                        )
                    } else if first.contains("/fapi/v1/openInterest") {
                        r#"{"symbol":"BTCUSDT","openInterest":"120000.0","time":1796453400000}"#.to_string()
                    } else if first.contains("/futures/data/openInterestHist") {
                        r#"[{"symbol":"BTCUSDT","sumOpenInterest":"110000.0","sumOpenInterestValue":"4950000000.0","timestamp":1796453100000}]"#.to_string()
                    } else if first.contains("/futures/data/topLongShortPositionRatio") {
                        r#"[{"symbol":"BTCUSDT","longAccount":"0.60","shortAccount":"0.40","longShortRatio":"1.50","timestamp":1796453400000}]"#.to_string()
                    } else if first.contains("/futures/data/takerlongshortRatio") {
                        r#"[{"buySellRatio":"1.27","buyVol":"495.7","sellVol":"389.5","timestamp":1796453400000}]"#.to_string()
                    } else {
                        "[]".to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);

        // 1) CoinGlass helper returns Err instead of silently returning Ok(None)
        let cg_err = client
            .try_fetch_coinglass_1h_liq_with_base(
                &format!("http://{addr}"),
                "BTCUSDT",
                "bad-cg-key",
                1_796_453_400_000,
            )
            .await
            .expect_err("CoinGlass HTTP 401 must surface error");
        assert!(cg_err.contains("401"), "got: {cg_err}");

        // 2) 4h overview must propagate 5m OI sub-endpoint error instead of returning 0.0 deltas
        let oi_err = client
            .fetch_derivatives_overview("BTCUSDT", "4h", &[], &[], None)
            .await
            .expect_err("5m OI sub-endpoint error during 4h overview must propagate Err");
        assert!(!oi_err.to_string().is_empty());
    }

    #[tokio::test]
    async fn test_fetch_derivatives_overview_reuses_fresh_snapshot_and_refreshes_stale_snapshot() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let single_prem_hits = Arc::new(AtomicUsize::new(0));
        let hits_c = single_prem_hits.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let h = hits_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let body = if first.contains("/fapi/v1/premiumIndex?symbol=BTCUSDT") {
                        h.fetch_add(1, Ordering::SeqCst);
                        r#"{"symbol":"BTCUSDT","markPrice":"50200.0","indexPrice":"50190.0","lastFundingRate":"0.0002","nextFundingTime":1796457600000}"#
                    } else if first.contains("/fapi/v1/fundingInfo") {
                        r#"[{"symbol":"BTCUSDT","fundingIntervalHours":8}]"#
                    } else if first.contains("/fapi/v1/openInterest?symbol=BTCUSDT") {
                        r#"{"symbol":"BTCUSDT","openInterest":"100.0","time":1796453400000}"#
                    } else if first.contains("/futures/data/openInterestHist") {
                        r#"[{"symbol":"BTCUSDT","sumOpenInterest":"90.0","sumOpenInterestValue":"4500000.0","timestamp":1796453100000},{"symbol":"BTCUSDT","sumOpenInterest":"100.0","sumOpenInterestValue":"5000000.0","timestamp":1796453400000}]"#
                    } else if first.contains("/futures/data/topLongShortPositionRatio") {
                        r#"[{"symbol":"BTCUSDT","longAccount":"0.55","shortAccount":"0.45","longShortRatio":"1.22","timestamp":1796453400000}]"#
                    } else if first.contains("/futures/data/takerlongshortRatio") {
                        r#"[{"buySellRatio":"1.1","buyVol":"110.0","sellVol":"100.0","timestamp":1796453400000}]"#
                    } else {
                        "[]"
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);
        let snapshot = vec![FundingRateRankItem {
            symbol: "BTCUSDT".into(),
            mark_price: 50_000.0,
            index_price: 49_995.0,
            funding_rate_pct: 0.01,
            annualized_pct: 10.95,
            funding_interval_hours: 8,
            next_funding_time_ms: 1_796_457_600_000,
        }];

        // Fresh snapshot: reuses mark_price=50000 without calling single-symbol premiumIndex
        let fresh_ov = client
            .fetch_derivatives_overview_with_snapshot_freshness(
                "BTCUSDT",
                "5m",
                &snapshot,
                true,
                &[],
                None,
            )
            .await
            .expect("fresh overview");
        assert_eq!(fresh_ov.mark_price, 50_000.0);
        assert_eq!(single_prem_hits.load(Ordering::SeqCst), 0);

        // Stale snapshot (allow_snapshot_price=false): fetches fresh single-symbol premiumIndex (50200.0)
        let stale_ov = client
            .fetch_derivatives_overview_with_snapshot_freshness(
                "BTCUSDT",
                "5m",
                &snapshot,
                false,
                &[],
                None,
            )
            .await
            .expect("stale fallback overview");
        assert_eq!(stale_ov.mark_price, 50_200.0);
        assert_eq!(single_prem_hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn test_coinglass_client_disables_redirects_and_strips_url_from_errors() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let target_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind target");
        let target_addr = target_listener.local_addr().expect("target addr");
        let target_hit = Arc::new(AtomicBool::new(false));
        let target_hit_flag = target_hit.clone();
        let target_srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = target_listener.accept().await {
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                target_hit_flag.store(true, Ordering::SeqCst);
                let _ = sock
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                    .await;
                let _ = sock.shutdown().await;
            }
        });

        let redir_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind redir");
        let redir_addr = redir_listener.local_addr().expect("redir addr");
        let redir_srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = redir_listener.accept().await {
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{target_addr}/cg-leak\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{redir_addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);

        let err_redir = client
            .try_fetch_coinglass_1h_liq_with_base(
                &format!("http://{redir_addr}"),
                "BTCUSDT",
                "cg-secret",
                1_000_000,
            )
            .await
            .expect_err("302 must not follow or succeed");
        assert!(err_redir.contains("302"), "got: {err_redir}");
        assert!(!target_hit.load(Ordering::SeqCst));

        // Closed port triggers reqwest transport error; URL must be stripped via without_url()
        target_srv.abort();
        redir_srv.abort();
        let closed_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let closed_addr = closed_listener.local_addr().expect("addr");
        drop(closed_listener);
        let err_conn = client
            .try_fetch_coinglass_1h_liq_with_base(
                &format!("http://secretuser:secretpw@{closed_addr}/secret-path"),
                "BTCUSDT",
                "cg-secret",
                1_000_000,
            )
            .await
            .expect_err("closed port must fail");
        assert!(
            !err_conn.contains("secretuser")
                && !err_conn.contains("secretpw")
                && !err_conn.contains("secret-path"),
            "CoinGlass error must strip URL and credentials: {err_conn}"
        );
    }

    #[tokio::test]
    async fn test_cg_client_fails_closed_on_invalid_custom_or_system_proxy() {
        let target_hit = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let target_hit_srv = Arc::clone(&target_hit);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                target_hit_srv.store(true, Ordering::SeqCst);
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let _ = sock
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                    .await;
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        let bad_custom_pool = DerivativesHttpPool::new(&ProxyMode::CustomProxy {
            url: "socks://127.0.0.1:1080".into(),
        });
        let custom_client = bad_custom_pool.build_client(Arc::clone(&pool));
        let custom_err = custom_client
            .try_fetch_coinglass_1h_liq_with_base(
                &format!("http://{addr}"),
                "BTCUSDT",
                "cg-secret",
                1_000_000,
            )
            .await
            .expect_err("invalid CustomProxy must fail closed on CoinGlass request");
        assert!(custom_err.contains("自定义代理配置无效"), "got: {custom_err}");

        let bad_sys_pool = DerivativesHttpPool::new_with_proxy_detector_for_test(
            &ProxyMode::SystemProxy,
            Arc::new(|| Some("://bad-system-proxy".to_string())),
        );
        let sys_client = bad_sys_pool.build_client(pool);
        let sys_err = sys_client
            .try_fetch_coinglass_1h_liq_with_base(
                &format!("http://{addr}"),
                "BTCUSDT",
                "cg-secret",
                1_000_000,
            )
            .await
            .expect_err("invalid explicit SystemProxy must fail closed on CoinGlass request");
        assert!(sys_err.contains("系统代理配置无效"), "got: {sys_err}");
        assert!(
            !target_hit.load(Ordering::SeqCst),
            "invalid CustomProxy or SystemProxy must never hit CoinGlass directly"
        );
        srv.abort();
    }

    #[tokio::test]
    async fn test_derivatives_http_pool_direct_first_auto_prefers_direct_and_falls_back_to_system_proxy() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let ph = proxy_hits.clone();
        let proxy_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                let h = ph.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let body = r#"{"code":"0","data":[{"symbol":"BTC","longVolUsd1h":123,"shortVolUsd1h":456}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let direct_hits = Arc::new(AtomicUsize::new(0));
        let direct_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind direct");
        let direct_addr = direct_listener.local_addr().expect("direct addr");
        let dh = direct_hits.clone();
        let direct_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = direct_listener.accept().await {
                let h = dh.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let body = r#"{"code":"0","data":[{"symbol":"BTC","longVolUsd1h":777,"shortVolUsd1h":888}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let endpoint_pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{direct_addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        let proxy_url = format!("http://{proxy_addr}");
        let deriv_pool = DerivativesHttpPool::new_with_proxy_detector_for_test(
            &ProxyMode::DirectFirstAuto,
            Arc::new(move || Some(proxy_url.clone())),
        );
        let client = deriv_pool.build_client(endpoint_pool.clone());

        // 1) DirectFirstAuto must attempt direct first even when system proxy is present
        let res_direct = client
            .try_fetch_coinglass_1h_liq_with_base(
                &format!("http://{direct_addr}"),
                "BTCUSDT",
                "cg-secret",
                1_000_000,
            )
            .await
            .expect("direct request should succeed");
        assert_eq!(res_direct, Some((777.0, 888.0)));
        assert_eq!(direct_hits.load(Ordering::SeqCst), 1);
        assert_eq!(
            proxy_hits.load(Ordering::SeqCst),
            0,
            "DirectFirstAuto must not hit system proxy when direct succeeds"
        );

        // 2) DirectFirstAuto must fall back to system proxy when direct transport fails (use past cache expiry)
        let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind dead");
        let dead_addr = dead_listener.local_addr().expect("dead addr");
        drop(dead_listener);
        let res_fb = client
            .try_fetch_coinglass_1h_liq_with_base(
                &format!("http://{dead_addr}"),
                "BTCUSDT",
                "cg-secret",
                2_000_000,
            )
            .await
            .expect("DirectFirstAuto must fall back to system proxy on transport failure");
        assert_eq!(res_fb, Some((123.0, 456.0)));
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 1);

        proxy_srv.abort();
        direct_srv.abort();
    }

    #[tokio::test]
    async fn test_derivatives_http_pool_invalid_custom_proxy_fails_closed() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::io::AsyncWriteExt;

        let direct_hit = Arc::new(AtomicBool::new(false));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let dh = direct_hit.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                dh.store(true, Ordering::SeqCst);
                let _ = s
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                    .await;
            }
        });

        let endpoint_pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        let deriv_pool = DerivativesHttpPool::new(&ProxyMode::CustomProxy {
            url: "socks://127.0.0.1:1080".into(),
        });
        let client = deriv_pool.build_client(endpoint_pool);
        let err = client
            .try_fetch_coinglass_1h_liq_with_base(
                &format!("http://{addr}"),
                "BTCUSDT",
                "cg-secret",
                1_000_000,
            )
            .await
            .expect_err("invalid CustomProxy must fail closed");
        assert!(
            !direct_hit.load(Ordering::SeqCst),
            "invalid CustomProxy must never fall back to direct request: {err}"
        );
        srv.abort();
    }

    #[tokio::test]
    async fn test_derivatives_http_pool_system_proxy_mode_uses_proxy_without_bypass() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let ph = proxy_hits.clone();
        let proxy_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                let h = ph.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let body = r#"{"code":"0","data":[{"symbol":"BTC","longVolUsd1h":111,"shortVolUsd1h":222}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind dead");
        let dead_addr = dead_listener.local_addr().expect("dead addr");
        drop(dead_listener);

        let endpoint_pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{dead_addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        let proxy_url = format!("http://{proxy_addr}");
        let deriv_pool = DerivativesHttpPool::new_with_proxy_detector_for_test(
            &ProxyMode::SystemProxy,
            Arc::new(move || Some(proxy_url.clone())),
        );
        let client = deriv_pool.build_client(endpoint_pool);
        let res = client
            .try_fetch_coinglass_1h_liq_with_base(
                &format!("http://{dead_addr}"),
                "BTCUSDT",
                "cg-secret",
                1_000_000,
            )
            .await
            .expect("SystemProxy must route through system proxy");
        assert_eq!(res, Some((111.0, 222.0)));
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 1);
        proxy_srv.abort();
    }

    #[tokio::test]
    async fn test_issue_447_478_coinglass_verify_bypasses_cache_and_parse_i64_supports_sci() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        assert_eq!(parse_i64(Some(&serde_json::json!(1_700_000_000_000.0_f64))), 1_700_000_000_000);
        assert_eq!(parse_i64(Some(&serde_json::json!("1.7e12"))), 1_700_000_000_000);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut buf = [0u8; 2048];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let (status, body) = if req.to_ascii_lowercase().contains("cg-api-key: good_cg_key") {
                    ("200 OK", r#"{"code":"0","data":[{"symbol":"BTC","longVolUsd1h":10,"shortVolUsd1h":20},{"symbol":"ETH","longVolUsd1h":5,"shortVolUsd1h":6}]}"#)
                } else {
                    ("401 Unauthorized", r#"{"code":"401","msg":"invalid api key"}"#)
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);
        let map = client
            .fetch_coinglass_1h_liq_map_with_base(&format!("http://{addr}"), "good_cg_key", 1000, true)
            .await
            .expect("good key");
        assert_eq!(map.len(), 2);

        // Bad key with bypass_cache=true must fail instead of returning cached good_cg_key map
        let err = client
            .fetch_coinglass_1h_liq_map_with_base(&format!("http://{addr}"), "bad_cg_key", 1001, true)
            .await
            .expect_err("bad key must bypass cache");
        assert!(err.contains("401"));
        srv.abort();
    }

    #[tokio::test]
    async fn test_issue_532_derivatives_extreme_f64_overflow_never_serializes_null() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let oi_extreme = serde_json::json!([
            {"timestamp": 1000, "sumOpenInterest": "1.0", "sumOpenInterestValue": "1e-5"},
            {"timestamp": 2000, "sumOpenInterest": "1.0", "sumOpenInterestValue": "1e307"}
        ]);
        let parsed_oi = parse_oi_series_json(&oi_extreme);
        assert_eq!(parsed_oi.len(), 2);
        assert!(parsed_oi[1].change_pct.is_finite());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let body = if req.contains("/fapi/v1/premiumIndex?") {
                        r#"{"symbol":"BTCUSDT","markPrice":"1e200","indexPrice":"1e200","lastFundingRate":"1e307","nextFundingTime":1796000000000}"#.to_string()
                    } else if req.contains("/fapi/v1/premiumIndex") {
                        r#"[{"symbol":"BTCUSDT","markPrice":"1e200","indexPrice":"1e200","lastFundingRate":"1e307","nextFundingTime":4102444800000}]"#.to_string()
                    } else if req.contains("/fapi/v1/fundingInfo") {
                        r#"[]"#.to_string()
                    } else if req.contains("/fapi/v1/openInterest") {
                        r#"{"symbol":"BTCUSDT","openInterest":"1e200","time":1796000000000}"#.to_string()
                    } else if req.contains("/futures/data/openInterestHist") {
                        let mut pts = Vec::new();
                        for i in 0..13 {
                            let val = if i == 12 { "1e307" } else { "1e-5" };
                            pts.push(format!(r#"{{"timestamp":{},"sumOpenInterest":"100","sumOpenInterestValue":"{val}"}}"#, 1000 + i * 300_000));
                        }
                        format!("[{}]", pts.join(","))
                    } else if req.contains("/futures/data/topLongShortPositionRatio") {
                        r#"[{"timestamp":1000,"longAccount":"1e307","shortAccount":"1e307","longShortRatio":"1.0"}]"#.to_string()
                    } else if req.contains("/futures/data/takerlongshortRatio") {
                        r#"[{"timestamp":1000,"buyVol":"1e308","sellVol":"1e308","buySellRatio":"1.0"}]"#.to_string()
                    } else {
                        "[]".to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                    let _ = s.shutdown().await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);
        let extreme_liqs = vec![
            LiquidationOrderTick {
                symbol: "BTCUSDT".into(),
                side: "SELL".into(),
                price: 100_000.0,
                qty: 1.0,
                notional_usdt: 1e308,
                timestamp_ms: i64::MAX,
            },
            LiquidationOrderTick {
                symbol: "BTCUSDT".into(),
                side: "SELL".into(),
                price: 100_000.0,
                qty: 1.0,
                notional_usdt: 1e308,
                timestamp_ms: i64::MAX,
            },
        ];
        let ov = client
            .fetch_derivatives_overview("BTCUSDT", "5m", &[], &extreme_liqs, None)
            .await
            .expect("overview");
        assert!(ov.liq_long_1h_usdt.is_finite());
        assert!(ov.liq_short_1h_usdt.is_finite());
        assert!(ov.funding_rate_pct.is_finite());
        assert!(ov.annualized_pct.is_finite());
        assert!(ov.current_oi_usdt.is_finite());
        assert!(ov.oi_change_5m_pct.is_finite());
        assert!(ov.oi_change_1h_pct.is_finite());
        assert!(ov.top_trader_long_pct.is_finite());
        assert!(ov.top_trader_short_pct.is_finite());
        assert!(ov.taker_buy_pct.is_finite());
        assert!(ov.taker_sell_pct.is_finite());
        let val = serde_json::to_value(&ov).expect("serialize DerivativesOverview");
        for key in [
            "funding_rate_pct",
            "annualized_pct",
            "current_oi_usdt",
            "oi_change_5m_pct",
            "oi_change_1h_pct",
            "top_trader_long_pct",
            "top_trader_short_pct",
            "taker_buy_pct",
            "taker_sell_pct",
        ] {
            assert!(val[key].is_number(), "field {key} serialized non-number: {val}");
        }
        srv.abort();
    }

    #[tokio::test]
    async fn test_issue_575_coinglass_retries_5xx_and_429_then_succeeds() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_bg = hits.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let h = hits_bg.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    let n = h.fetch_add(1, Ordering::SeqCst);
                    let resp = if n == 0 {
                        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string()
                    } else if n == 1 {
                        "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string()
                    } else {
                        let body = r#"{"code":"0","data":[{"symbol":"BTC","longVolUsd1h":12.5,"shortVolUsd1h":25.0}]}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                    };
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(3),
            )
            .unwrap(),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);
        let map = client
            .fetch_coinglass_1h_liq_map_with_base(&format!("http://{addr}"), "cg_key", 1000, true)
            .await
            .expect("CoinGlass 503 -> 429 -> 200 should recover");
        assert_eq!(map.get("BTC"), Some(&(12.5, 25.0)));
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        srv.abort();
    }

    #[tokio::test]
    async fn test_issue_575_funding_info_failure_surfaces_degraded_warning() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let now_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0);
                    let fut_next = now_ms + 3_600_000;
                    if first.contains("/fapi/v1/fundingInfo") {
                        let resp = "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                        let _ = s.write_all(resp.as_bytes()).await;
                        return;
                    }
                    let body = if first.contains("/fapi/v1/premiumIndex") {
                        format!(
                            r#"{{"symbol":"BTCUSDT","markPrice":"90000.0","indexPrice":"90000.0","lastFundingRate":"0.0001","nextFundingTime":{fut_next}}}"#
                        )
                    } else if first.contains("/fapi/v1/openInterest") {
                        r#"{"symbol":"BTCUSDT","openInterest":"1000.0","time":1796453400000}"#.to_string()
                    } else if first.contains("/futures/data/openInterestHist") {
                        r#"[{"symbol":"BTCUSDT","sumOpenInterest":"1000.0","sumOpenInterestValue":"90000000.0","timestamp":1796453100000}]"#.to_string()
                    } else if first.contains("/futures/data/topLongShortPositionRatio") {
                        r#"[{"symbol":"BTCUSDT","longAccount":"0.55","shortAccount":"0.45","longShortRatio":"1.22","timestamp":1796453400000}]"#.to_string()
                    } else if first.contains("/futures/data/takerlongshortRatio") {
                        r#"[{"buySellRatio":"1.1","buyVol":"100.0","sellVol":"90.0","timestamp":1796453400000}]"#.to_string()
                    } else {
                        "[]".to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);
        let ov = client
            .fetch_derivatives_overview("BTCUSDT", "5m", &[], &[], None)
            .await
            .expect("overview succeeds with degraded funding_info_warning");
        assert_eq!(ov.funding_interval_hours, 8);
        assert!(
            ov.funding_info_warning.as_deref().is_some_and(|w| w.contains("fundingInfo")),
            "expected funding_info_warning, got {:?}",
            ov.funding_info_warning
        );
        srv.abort();
    }

    #[tokio::test]
    async fn test_issue_633_funding_rates_and_1h_liq_immune_to_host_clock_skew() {
        let local_now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        // Simulate host wall clock running +10 hours ahead of Binance UTC server time
        let server_now_ms = local_now_ms - 10 * 3_600_000;
        let fut_next = server_now_ms + 3_600_000; // +1h in server UTC, -9h vs local wall clock
        let dead_next = server_now_ms - 600_000;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let body = if first.contains("/fapi/v1/time") {
                        format!(r#"{{"serverTime":{server_now_ms}}}"#)
                    } else if first.contains("/fapi/v1/fundingInfo") {
                        r#"[{"symbol":"BTCUSDT","fundingIntervalHours":8}]"#.to_string()
                    } else if first.contains("/fapi/v1/premiumIndex") {
                        format!(
                            r#"[{{"symbol":"BTCUSDT","markPrice":"90000.0","indexPrice":"90000.0","lastFundingRate":"0.0001","nextFundingTime":{fut_next},"time":{server_now_ms}}},{{"symbol":"DEADUSDT","markPrice":"1.0","indexPrice":"1.0","lastFundingRate":"0.001","nextFundingTime":{dead_next},"time":{server_now_ms}}}]"#
                        )
                    } else if first.contains("/fapi/v1/openInterest") {
                        r#"{"symbol":"BTCUSDT","openInterest":"1000.0"}"#.to_string()
                    } else if first.contains("/futures/data/openInterestHist") {
                        format!(
                            r#"[{{"symbol":"BTCUSDT","sumOpenInterest":"1000.0","sumOpenInterestValue":"90000000.0","timestamp":{server_now_ms}}}]"#
                        )
                    } else if first.contains("/futures/data/topLongShortPositionRatio") {
                        format!(
                            r#"[{{"symbol":"BTCUSDT","longAccount":"0.55","shortAccount":"0.45","longShortRatio":"1.22","timestamp":{server_now_ms}}}]"#
                        )
                    } else if first.contains("/futures/data/takerlongshortRatio") {
                        format!(
                            r#"[{{"buySellRatio":"1.1","buyVol":"100.0","sellVol":"90.0","timestamp":{server_now_ms}}}]"#
                        )
                    } else {
                        "[]".to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);
        let rates = client
            .fetch_perpetual_funding_rates()
            .await
            .expect("funding rates must succeed under +10h host clock skew");
        assert_eq!(
            rates.len(),
            1,
            "BTCUSDT must NOT be filtered out when host clock is +10h ahead of server UTC (got {:?})",
            rates.iter().map(|r| &r.symbol).collect::<Vec<_>>()
        );
        assert_eq!(rates[0].symbol, "BTCUSDT");

        let recent_liqs = vec![
            LiquidationOrderTick {
                symbol: "BTCUSDT".into(),
                side: "SELL".into(),
                price: 90_000.0,
                qty: 2.0,
                notional_usdt: 180_000.0,
                timestamp_ms: server_now_ms - 1_800_000, // 30m ago in server UTC
            },
            LiquidationOrderTick {
                symbol: "BTCUSDT".into(),
                side: "SELL".into(),
                price: 90_000.0,
                qty: 5.0,
                notional_usdt: 450_000.0,
                timestamp_ms: server_now_ms - 4_000_000, // >1h ago in server UTC
            },
        ];
        let ov = client
            .fetch_derivatives_overview("BTCUSDT", "5m", &rates, &recent_liqs, None)
            .await
            .expect("overview must succeed");
        assert!(
            (ov.liq_long_1h_usdt - 180_000.0).abs() < 1e-6,
            "1H liquidation aggregation must use server UTC window (expected 180000, got {})",
            ov.liq_long_1h_usdt
        );
        assert!(
            (ov.fetched_at_ms - server_now_ms).abs() < 10_000,
            "overview.fetched_at_ms must align with server UTC ({server_now_ms}), got {}",
            ov.fetched_at_ms
        );
        srv.abort();
    }

    #[tokio::test]
    async fn test_issue_547_singleflight_funding_info_and_coinglass_cold_cache() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let funding_hits = Arc::new(AtomicUsize::new(0));
        let cg_hits = Arc::new(AtomicUsize::new(0));
        let funding_hits_srv = funding_hits.clone();
        let cg_hits_srv = cg_hits.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let fh = funding_hits_srv.clone();
                let ch = cg_hits_srv.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    tokio::time::sleep(Duration::from_millis(60)).await;
                    let body = if first.contains("/fapi/v1/fundingInfo") {
                        fh.fetch_add(1, Ordering::SeqCst);
                        r#"[{"symbol":"BTCUSDT","fundingIntervalHours":8},{"symbol":"ETHUSDT","fundingIntervalHours":8}]"#.to_string()
                    } else if first.contains("/api/futures/liquidation/v2/coin-list") {
                        ch.fetch_add(1, Ordering::SeqCst);
                        r#"{"code":"0","data":[{"symbol":"BTC","longVolUsd1h":100.0,"shortVolUsd1h":200.0}]}"#.to_string()
                    } else {
                        "[]".to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(3),
            )
            .unwrap(),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);
        let futs: Vec<_> = (0..6)
            .map(|_| client.try_get_or_fetch_funding_intervals(100_000))
            .collect();
        let results = futures_util::future::join_all(futs).await;
        assert!(results.iter().all(|r| r.as_ref().is_some_and(|m| m.get("BTCUSDT") == Some(&8))));
        assert_eq!(
            funding_hits.load(Ordering::SeqCst),
            1,
            "concurrent cold fundingInfo lookups must coalesce into 1 upstream request"
        );

        let base = format!("http://{addr}");
        let cg_futs: Vec<_> = (0..6)
            .map(|_| client.fetch_coinglass_1h_liq_map_with_base(&base, "cg_test", 100_000, false))
            .collect();
        let cg_results = futures_util::future::join_all(cg_futs).await;
        assert!(cg_results.iter().all(|r| r.as_ref().is_ok_and(|m| m.get("BTC") == Some(&(100.0, 200.0)))));
        assert_eq!(
            cg_hits.load(Ordering::SeqCst),
            1,
            "concurrent cold CoinGlass lookups must coalesce into 1 upstream request"
        );
        srv.abort();
    }

    #[tokio::test]
    async fn test_issue_640_coinglass_oversized_response_rejected() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 52428800\r\nConnection: close\r\n\r\n";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(3),
            )
            .unwrap(),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);
        let err = client
            .fetch_coinglass_1h_liq_map_with_base(&format!("http://{addr}"), "test-cg-key", 100_000, false)
            .await
            .expect_err("oversized 50MB CoinGlass response must fail");
        assert!(err.contains("超出上限"), "expected size cap error, got: {err}");
        srv.abort();
    }
}
