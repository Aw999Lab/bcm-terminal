use crate::{BinanceNetError, EndpointPool};
use bcm_core::{
    default_symbol_trade_spec, KlineBar, OrderBookLevel, OrderBookSnapshot, PublicTradeTick,
    SymbolTradeSpec, TickerTick,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;
#[cfg(feature = "ts-export")]
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FuturesMarketSnapshot {
    pub symbol: String,
    pub interval: String,
    pub spec: SymbolTradeSpec,
    pub klines: Vec<KlineBar>,
    pub depth: OrderBookSnapshot,
    pub recent_trades: Vec<PublicTradeTick>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub fetched_at_ms: i64,
}

pub fn normalize_kline_interval(raw: &str) -> Result<&'static str, BinanceNetError> {
    match raw.trim() {
        "1m" => Ok("1m"),
        "5m" => Ok("5m"),
        "15m" => Ok("15m"),
        "1h" => Ok("1h"),
        "4h" => Ok("4h"),
        "1d" => Ok("1d"),
        other => Err(BinanceNetError::InvalidPayload(format!(
            "unsupported kline interval: {}",
            bcm_core::truncate_for_error(other, 24)
        ))),
    }
}

pub fn validate_futures_symbol(raw: &str) -> Result<String, BinanceNetError> {
    let s = raw.trim().to_ascii_uppercase();
    if s.is_empty() || s.len() > 24 || !s.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(BinanceNetError::InvalidPayload(format!(
            "invalid contract symbol: {}",
            bcm_core::truncate_for_error(raw, 48)
        )));
    }
    Ok(s)
}

pub fn parse_f64_val(v: Option<&Value>) -> Option<f64> {
    let raw = v?;
    let parsed = match raw {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    parsed.is_finite().then_some(parsed)
}

fn finite_f64_to_i64(f: f64) -> Option<i64> {
    if !f.is_finite() {
        return None;
    }
    let trunc = f.trunc();
    if trunc >= (i64::MIN as f64) && trunc < (i64::MAX as f64) {
        Some(trunc as i64)
    } else {
        None
    }
}

fn finite_f64_to_u64(f: f64) -> Option<u64> {
    if !f.is_finite() {
        return None;
    }
    let trunc = f.trunc();
    if trunc >= 0.0 && trunc < (u64::MAX as f64) {
        Some(trunc as u64)
    } else {
        None
    }
}

pub fn parse_i64_val(v: Option<&Value>) -> Option<i64> {
    let raw = v?;
    match raw {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_u64().and_then(|u| i64::try_from(u).ok()))
            .or_else(|| n.as_f64().and_then(finite_f64_to_i64)),
        Value::String(s) => {
            let trimmed = s.trim();
            trimmed
                .parse::<i64>()
                .ok()
                .or_else(|| trimmed.parse::<f64>().ok().and_then(finite_f64_to_i64))
        }
        _ => None,
    }
}

pub fn parse_u64_val(v: Option<&Value>) -> Option<u64> {
    let raw = v?;
    match raw {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().and_then(finite_f64_to_u64)),
        Value::String(s) => {
            let trimmed = s.trim();
            trimmed
                .parse::<u64>()
                .ok()
                .or_else(|| trimmed.parse::<f64>().ok().and_then(finite_f64_to_u64))
        }
        _ => None,
    }
}

pub fn parse_depth_levels(arr: Option<&Vec<Value>>, limit: usize) -> Vec<OrderBookLevel> {
    let Some(rows) = arr else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(rows.len().min(limit));
    let mut running = 0.0_f64;
    for row in rows {
        let Some(pair) = row.as_array() else {
            continue;
        };
        let Some(price) = parse_f64_val(pair.first()).filter(|&p| p > 0.0) else {
            continue;
        };
        let Some(qty) = parse_f64_val(pair.get(1)).filter(|&q| q > 0.0) else {
            continue;
        };
        let next_running = running + qty;
        if next_running.is_finite() {
            running = next_running;
        }
        out.push(OrderBookLevel {
            price,
            qty,
            total: running,
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

fn decimals_from_step_str(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    trimmed
        .parse::<f64>()
        .ok()
        .filter(|&x| x.is_finite() && x > 0.0)?;
    let (mantissa, exp) = match trimmed.split_once(['e', 'E']) {
        Some((m, e)) => (m.trim(), e.trim().parse::<i32>().ok()?),
        None => (trimmed, 0),
    };
    let mantissa = mantissa.strip_prefix('+').unwrap_or(mantissa);
    let (int_part, frac_sig) = match mantissa.split_once('.') {
        Some((i, f)) => (i, f.trim_end_matches('0')),
        None => (mantissa, ""),
    };
    let decimals = if !frac_sig.is_empty() {
        (frac_sig.len() as i32 - exp).max(0) as u32
    } else {
        let int_trimmed = int_part.trim_end_matches('0');
        let trailing_zeros = (int_part.len() - int_trimmed.len()) as i32;
        (-exp - trailing_zeros).max(0) as u32
    };
    Some(decimals)
}

pub fn parse_24hr_tickers(root: &Value) -> Vec<TickerTick> {
    let rows: Vec<&Value> = if let Some(arr) = root.as_array() {
        arr.iter().collect()
    } else if root.is_object() {
        vec![root]
    } else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(symbol) = row
            .get("symbol")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(last_price) = parse_f64_val(row.get("lastPrice")).filter(|&v| v > 0.0) else {
            continue;
        };
        let open_price = parse_f64_val(row.get("openPrice"))
            .filter(|&v| v > 0.0)
            .unwrap_or(last_price);
        let high_price = parse_f64_val(row.get("highPrice"))
            .filter(|&v| v > 0.0)
            .unwrap_or(last_price);
        let low_price = parse_f64_val(row.get("lowPrice"))
            .filter(|&v| v > 0.0)
            .unwrap_or(last_price);
        let quote_volume = parse_f64_val(row.get("quoteVolume")).unwrap_or(0.0);
        let event_time_ms = parse_i64_val(row.get("closeTime")).unwrap_or(0);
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

#[derive(Debug, Default)]
pub struct FuturesServerClock {
    offset_ms: AtomicI64,
    last_synced_local_ms: AtomicI64,
    last_failed_local_ms: AtomicI64,
    last_ws_seed_local_ms: AtomicI64,
}

impl FuturesServerClock {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn local_now_ms() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }

    pub fn server_now_ms(&self) -> i64 {
        Self::local_now_ms().saturating_add(self.offset_ms.load(Ordering::Relaxed))
    }

    pub fn offset_ms(&self) -> i64 {
        self.offset_ms.load(Ordering::Relaxed)
    }

    pub fn set_offset_ms(&self, offset_ms: i64) {
        self.offset_ms.store(offset_ms, Ordering::Relaxed);
        self.last_synced_local_ms
            .store(Self::local_now_ms().max(1), Ordering::Relaxed);
        self.last_failed_local_ms.store(0, Ordering::Relaxed);
    }

    pub fn synced_within(&self, max_age_ms: i64) -> bool {
        let last_ok = self.last_synced_local_ms.load(Ordering::Relaxed);
        if last_ok <= 0 {
            return false;
        }
        Self::local_now_ms().saturating_sub(last_ok) < max_age_ms
    }

    pub fn needs_refresh(&self, max_age_ms: i64, retry_cooldown_ms: i64) -> bool {
        let now = Self::local_now_ms();
        let last_fail = self.last_failed_local_ms.load(Ordering::Relaxed);
        if last_fail > 0 && now.saturating_sub(last_fail) < retry_cooldown_ms {
            return false;
        }
        let last_ok = self.last_synced_local_ms.load(Ordering::Relaxed);
        if last_ok <= 0 {
            return true;
        }
        now.saturating_sub(last_ok) >= max_age_ms
    }

    pub fn record_success(&self, offset: i64) {
        self.offset_ms.store(offset, Ordering::Relaxed);
        self.last_synced_local_ms
            .store(Self::local_now_ms().max(1), Ordering::Relaxed);
        self.last_failed_local_ms.store(0, Ordering::Relaxed);
    }

    pub fn record_failure(&self) {
        self.last_failed_local_ms
            .store(Self::local_now_ms().max(1), Ordering::Relaxed);
    }

    /// Seeds an approximate server clock offset from a fresh exchange WS/REST event timestamp
    /// when `/fapi/v1/time` has not yet succeeded, without suppressing subsequent REST calibration.
    pub fn seed_from_exchange_event_if_unsynced(&self, exchange_ts_ms: i64) {
        if exchange_ts_ms <= 0 || self.synced_within(600_000) {
            return;
        }
        let local_now = Self::local_now_ms();
        let prev_seed = self.last_ws_seed_local_ms.load(Ordering::Relaxed);
        if prev_seed > 0 && local_now.saturating_sub(prev_seed) < 30_000 {
            return;
        }
        let offset = exchange_ts_ms.saturating_sub(local_now);
        self.offset_ms.store(offset, Ordering::Relaxed);
        self.last_ws_seed_local_ms
            .store(local_now.max(1), Ordering::Relaxed);
    }
}

/// Synchronizes `clock` against Binance Futures `/fapi/v1/time` using midpoint RTT compensation.
pub async fn sync_futures_server_clock(
    pool: &EndpointPool,
    clock: &FuturesServerClock,
) -> Result<i64, BinanceNetError> {
    let t0 = FuturesServerClock::local_now_ms();
    let root = match pool.get_json("/fapi/v1/time").await {
        Ok(v) => v,
        Err(err) => {
            clock.record_failure();
            return Err(err);
        }
    };
    let t1 = FuturesServerClock::local_now_ms();
    let Some(srv_ms) = parse_i64_val(root.get("serverTime")) else {
        clock.record_failure();
        return Err(BinanceNetError::InvalidPayload(
            "expected serverTime from /fapi/v1/time".into(),
        ));
    };
    let mid = t0.saturating_add(t1.saturating_sub(t0) / 2);
    let offset = srv_ms.saturating_sub(mid);
    clock.record_success(offset);
    Ok(offset)
}

#[derive(Debug, Clone)]
pub struct FuturesMarketClient {
    pool: Arc<EndpointPool>,
    specs_cache: Arc<RwLock<HashMap<String, SymbolTradeSpec>>>,
    specs_inflight: Arc<tokio::sync::Mutex<()>>,
    clock: Arc<FuturesServerClock>,
}

impl FuturesMarketClient {
    pub fn new(pool: Arc<EndpointPool>) -> Self {
        Self {
            pool,
            specs_cache: Arc::new(RwLock::new(HashMap::new())),
            specs_inflight: Arc::new(tokio::sync::Mutex::new(())),
            clock: Arc::new(FuturesServerClock::new()),
        }
    }

    pub fn with_shared_cache(
        pool: Arc<EndpointPool>,
        specs_cache: Arc<RwLock<HashMap<String, SymbolTradeSpec>>>,
    ) -> Self {
        Self {
            pool,
            specs_cache,
            specs_inflight: Arc::new(tokio::sync::Mutex::new(())),
            clock: Arc::new(FuturesServerClock::new()),
        }
    }

    pub fn with_shared_cache_and_clock(
        pool: Arc<EndpointPool>,
        specs_cache: Arc<RwLock<HashMap<String, SymbolTradeSpec>>>,
        clock: Arc<FuturesServerClock>,
    ) -> Self {
        Self {
            pool,
            specs_cache,
            specs_inflight: Arc::new(tokio::sync::Mutex::new(())),
            clock,
        }
    }

    pub fn with_specs_inflight(mut self, specs_inflight: Arc<tokio::sync::Mutex<()>>) -> Self {
        self.specs_inflight = specs_inflight;
        self
    }

    pub fn server_now_ms(&self) -> i64 {
        self.clock.server_now_ms()
    }

    pub fn server_time_offset_ms(&self) -> i64 {
        self.clock.offset_ms()
    }

    pub fn set_server_time_offset_ms(&self, offset_ms: i64) {
        self.clock.set_offset_ms(offset_ms);
    }

    pub async fn sync_server_time(&self) -> Result<i64, BinanceNetError> {
        sync_futures_server_clock(&self.pool, &self.clock).await
    }

    pub async fn ensure_server_time_synced(&self) {
        if self.clock.needs_refresh(300_000, 15_000) {
            let _ = self.sync_server_time().await;
        }
    }

    pub async fn fetch_exchange_specs(
        &self,
    ) -> Result<HashMap<String, SymbolTradeSpec>, BinanceNetError> {
        let root = self.pool.get_json("/fapi/v1/exchangeInfo").await?;
        let Some(symbols) = root.get("symbols").and_then(|v| v.as_array()) else {
            return Err(BinanceNetError::InvalidPayload(
                "expected symbols array from /fapi/v1/exchangeInfo".into(),
            ));
        };

        let mut map = HashMap::with_capacity(symbols.len());
        for item in symbols {
            let Some(sym) = item
                .get("symbol")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let base_asset = item
                .get("baseAsset")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let quote_asset = item
                .get("quoteAsset")
                .and_then(|v| v.as_str())
                .unwrap_or("USDT")
                .to_string();
            let mut price_precision = parse_u64_val(item.get("pricePrecision"))
                .map(|v| v.min(u32::MAX as u64) as u32)
                .unwrap_or(2);
            let mut quantity_precision = parse_u64_val(item.get("quantityPrecision"))
                .map(|v| v.min(u32::MAX as u64) as u32)
                .unwrap_or(3);

            let mut tick_size = 0.01;
            let mut step_size = 0.001;
            let mut min_qty = 0.001;
            let mut max_qty: Option<f64> = None;
            let mut market_step_size: Option<f64> = None;
            let mut market_min_qty: Option<f64> = None;
            let mut market_max_qty: Option<f64> = None;
            let mut min_notional = 5.0;

            if let Some(filters) = item.get("filters").and_then(|v| v.as_array()) {
                for f in filters {
                    let ftype = f.get("filterType").and_then(|v| v.as_str()).unwrap_or("");
                    match ftype {
                        "PRICE_FILTER" => {
                            if let Some(ts_str) = f.get("tickSize").and_then(|v| v.as_str()) {
                                if let Some(ts) = ts_str
                                    .parse::<f64>()
                                    .ok()
                                    .filter(|&x| x.is_finite() && x > 0.0)
                                {
                                    tick_size = ts;
                                    if let Some(d) = decimals_from_step_str(ts_str) {
                                        price_precision = d;
                                    }
                                }
                            }
                        }
                        "LOT_SIZE" => {
                            if let Some(ss_str) = f.get("stepSize").and_then(|v| v.as_str()) {
                                if let Some(ss) = ss_str
                                    .parse::<f64>()
                                    .ok()
                                    .filter(|&x| x.is_finite() && x > 0.0)
                                {
                                    step_size = ss;
                                    quantity_precision = decimals_from_step_str(ss_str).unwrap_or(0);
                                }
                            }
                            if let Some(mq) = parse_f64_val(f.get("minQty")).filter(|&x| x > 0.0) {
                                min_qty = mq;
                            }
                            if let Some(xq) = parse_f64_val(f.get("maxQty")).filter(|&x| x > 0.0) {
                                max_qty = Some(xq);
                            }
                        }
                        "MARKET_LOT_SIZE" => {
                            if let Some(ss) = parse_f64_val(f.get("stepSize")).filter(|&x| x > 0.0)
                            {
                                market_step_size = Some(ss);
                            }
                            if let Some(mq) = parse_f64_val(f.get("minQty")).filter(|&x| x > 0.0) {
                                market_min_qty = Some(mq);
                            }
                            if let Some(xq) = parse_f64_val(f.get("maxQty")).filter(|&x| x > 0.0) {
                                market_max_qty = Some(xq);
                            }
                        }
                        "MIN_NOTIONAL" => {
                            if let Some(mn) = parse_f64_val(f.get("notional")).filter(|&x| x > 0.0)
                            {
                                min_notional = mn;
                            }
                        }
                        _ => {}
                    }
                }
            }

            map.insert(
                sym.clone(),
                SymbolTradeSpec {
                    symbol: sym,
                    base_asset,
                    quote_asset,
                    tick_size,
                    step_size,
                    min_qty,
                    max_qty,
                    market_step_size,
                    market_min_qty,
                    market_max_qty,
                    min_notional,
                    price_precision,
                    quantity_precision,
                },
            );
        }

        if map.is_empty() {
            return Err(BinanceNetError::InvalidPayload(
                "empty symbol specs in /fapi/v1/exchangeInfo".into(),
            ));
        }

        {
            let mut guard = self.specs_cache.write().await;
            *guard = map.clone();
        }
        Ok(map)
    }

    pub async fn get_or_fetch_exchange_specs(
        &self,
    ) -> Result<HashMap<String, SymbolTradeSpec>, BinanceNetError> {
        {
            let guard = self.specs_cache.read().await;
            if !guard.is_empty() {
                return Ok(guard.clone());
            }
        }
        let _inflight_guard = self.specs_inflight.lock().await;
        {
            let guard = self.specs_cache.read().await;
            if !guard.is_empty() {
                return Ok(guard.clone());
            }
        }
        self.fetch_exchange_specs().await
    }

    pub async fn get_or_fetch_spec(&self, symbol: &str) -> SymbolTradeSpec {
        let sym = symbol.trim().to_ascii_uppercase();
        if let Some(cached) = self.specs_cache.read().await.get(&sym).cloned() {
            return cached;
        }
        let _inflight_guard = self.specs_inflight.lock().await;
        if let Some(cached) = self.specs_cache.read().await.get(&sym).cloned() {
            return cached;
        }
        if let Ok(map) = self.fetch_exchange_specs().await {
            if let Some(found) = map.get(&sym).cloned() {
                return found;
            }
        }
        default_symbol_trade_spec(&sym)
    }

    pub async fn fetch_klines(
        &self,
        symbol: &str,
        interval: &str,
        limit: usize,
    ) -> Result<Vec<KlineBar>, BinanceNetError> {
        let sym = validate_futures_symbol(symbol)?;
        let int = normalize_kline_interval(interval)?;
        let lim = limit.clamp(10, 1500);
        let path = format!("/fapi/v1/klines?symbol={sym}&interval={int}&limit={lim}");
        let root = self.pool.get_json(&path).await?;
        let Some(rows) = root.as_array() else {
            return Err(BinanceNetError::InvalidPayload(
                "expected array from /fapi/v1/klines".into(),
            ));
        };

        let mut bars = Vec::with_capacity(rows.len());
        for row in rows {
            let Some(cols) = row.as_array() else {
                continue;
            };
            let Some(open_time_ms) = parse_i64_val(cols.first()) else {
                continue;
            };
            let Some(open) = parse_f64_val(cols.get(1)).filter(|&v| v > 0.0) else {
                continue;
            };
            let Some(high) = parse_f64_val(cols.get(2)).filter(|&v| v > 0.0) else {
                continue;
            };
            let Some(low) = parse_f64_val(cols.get(3)).filter(|&v| v > 0.0) else {
                continue;
            };
            let Some(close) = parse_f64_val(cols.get(4)).filter(|&v| v > 0.0) else {
                continue;
            };
            let volume = parse_f64_val(cols.get(5)).unwrap_or(0.0);
            let close_time_ms = parse_i64_val(cols.get(6)).unwrap_or(open_time_ms);
            let quote_volume = parse_f64_val(cols.get(7)).unwrap_or(0.0);
            bars.push(KlineBar {
                open_time_ms,
                open,
                high,
                low,
                close,
                volume,
                close_time_ms,
                quote_volume,
                is_closed: true,
            });
        }
        self.ensure_server_time_synced().await;
        let now_ms = self.server_now_ms();
        if let Some(last) = bars.last_mut() {
            last.is_closed = now_ms > 0 && last.close_time_ms <= now_ms;
        }
        if bars.is_empty() {
            return Err(BinanceNetError::InvalidPayload(format!(
                "no valid klines returned for {sym} {int}"
            )));
        }
        Ok(bars)
    }

    pub async fn fetch_depth(
        &self,
        symbol: &str,
        limit: usize,
    ) -> Result<OrderBookSnapshot, BinanceNetError> {
        let sym = validate_futures_symbol(symbol)?;
        let lim = match limit {
            0..=5 => 5,
            6..=10 => 10,
            11..=20 => 20,
            21..=50 => 50,
            _ => 100,
        };
        let path = format!("/fapi/v1/depth?symbol={sym}&limit={lim}");
        let root = self.pool.get_json(&path).await?;
        let asks = parse_depth_levels(root.get("asks").and_then(|v| v.as_array()), lim);
        let bids = parse_depth_levels(root.get("bids").and_then(|v| v.as_array()), lim);
        if asks.is_empty() && bids.is_empty() {
            return Err(BinanceNetError::InvalidPayload(format!(
                "empty order book returned for {sym}"
            )));
        }
        let updated_at_ms = parse_i64_val(root.get("T"))
            .or_else(|| parse_i64_val(root.get("E")))
            .unwrap_or_else(|| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0)
            });
        Ok(OrderBookSnapshot {
            symbol: sym,
            asks,
            bids,
            updated_at_ms,
        })
    }

    pub async fn fetch_recent_trades(
        &self,
        symbol: &str,
        limit: usize,
    ) -> Result<Vec<PublicTradeTick>, BinanceNetError> {
        let sym = validate_futures_symbol(symbol)?;
        let lim = limit.clamp(1, 100);
        let path = format!("/fapi/v1/aggTrades?symbol={sym}&limit={lim}");
        let root = self.pool.get_json(&path).await?;
        let Some(rows) = root.as_array() else {
            return Err(BinanceNetError::InvalidPayload(
                "expected array from /fapi/v1/aggTrades".into(),
            ));
        };
        let mut trades = Vec::with_capacity(rows.len());
        for row in rows {
            let Some(price) = parse_f64_val(row.get("p")).filter(|&v| v > 0.0) else {
                continue;
            };
            let Some(qty) = parse_f64_val(row.get("q")).filter(|&v| v > 0.0) else {
                continue;
            };
            let id = parse_i64_val(row.get("a")).unwrap_or(0);
            let timestamp_ms = parse_i64_val(row.get("T")).unwrap_or(0);
            let is_buyer_maker = row.get("m").and_then(|v| v.as_bool()).unwrap_or(false);
            trades.push(PublicTradeTick {
                id,
                symbol: sym.clone(),
                price,
                qty,
                is_buyer_maker,
                timestamp_ms,
            });
        }
        trades.sort_by_key(|t| std::cmp::Reverse((t.timestamp_ms, t.id)));
        Ok(trades)
    }

    pub async fn fetch_market_snapshot(
        &self,
        symbol: &str,
        interval: &str,
    ) -> Result<FuturesMarketSnapshot, BinanceNetError> {
        let sym = validate_futures_symbol(symbol)?;
        let int = normalize_kline_interval(interval)?;
        let (klines_res, depth_res, trades_res, spec) = tokio::join!(
            self.fetch_klines(&sym, int, 200),
            self.fetch_depth(&sym, 20),
            self.fetch_recent_trades(&sym, 30),
            self.get_or_fetch_spec(&sym),
        );
        let klines = klines_res?;
        let depth = depth_res?;
        let recent_trades = trades_res.unwrap_or_default();
        let fetched_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        Ok(FuturesMarketSnapshot {
            symbol: sym,
            interval: int.to_string(),
            spec,
            klines,
            depth,
            recent_trades,
            fetched_at_ms,
        })
    }

    pub async fn fetch_24hr_tickers(&self) -> Result<Vec<TickerTick>, BinanceNetError> {
        let root = self.pool.get_json("/fapi/v1/ticker/24hr").await?;
        let ticks = parse_24hr_tickers(&root);
        if ticks.is_empty() {
            return Err(BinanceNetError::InvalidPayload(
                "no valid tickers returned from /fapi/v1/ticker/24hr".into(),
            ));
        }
        Ok(ticks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bcm_core::ProxyMode;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_futures_router() -> (String, String) {
        let l451 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr451 = l451.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l451.accept().await {
                tokio::spawn(async move {
                    let mut b = [0u8; 1024];
                    let _ = s.read(&mut b).await;
                    let _ = s
                        .write_all(
                            b"HTTP/1.1 451 Restricted\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                        )
                        .await;
                });
            }
        });

        let lok = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addrok = lok.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = lok.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");

                    let body = if first.contains("/fapi/v1/exchangeInfo") {
                        r#"{"symbols":[{"symbol":"SOLUSDT","baseAsset":"SOL","quoteAsset":"USDT","pricePrecision":4,"quantityPrecision":0,"filters":[{"filterType":"PRICE_FILTER","tickSize":"0.0100"},{"filterType":"LOT_SIZE","stepSize":"1","minQty":"1"},{"filterType":"MIN_NOTIONAL","notional":"5"}]}]}"#.to_string()
                    } else if first.contains("/fapi/v1/klines") {
                        r#"[
                            [1796450000000,"210.50","215.00","209.00","214.20","12000.0",1796450899999,"2550000.0",510,"7000","1480000","0"],
                            [1796450900000,"214.20","218.50","213.80","217.90","15400.0",1796451799999,"3320000.0",620,"9200","1990000","0"]
                        ]"#.to_string()
                    } else if first.contains("/fapi/v1/depth") {
                        r#"{"lastUpdateId":999,"T":1796451799000,"asks":[["218.00","10.5"],["218.05","20.0"]],"bids":[["217.90","15.0"],["217.85","25.5"]]}"#.to_string()
                    } else if first.contains("/fapi/v1/aggTrades") {
                        r#"[{"a":1001,"p":"217.88","q":"5.2","T":1796451798000,"m":true},{"a":1002,"p":"217.90","q":"12.4","T":1796451799000,"m":false}]"#.to_string()
                    } else if first.contains("/fapi/v1/ticker/24hr") {
                        r#"[{"symbol":"BTCUSDT","lastPrice":"44875.10","openPrice":"44278.10","highPrice":"45111.00","lowPrice":"40797.10","quoteVolume":"26261327113.46","closeTime":1796554094723},{"symbol":"ETHUSDT","lastPrice":"2410.50","openPrice":"2380.00","highPrice":"2440.00","lowPrice":"2350.00","quoteVolume":"9123456789.0","closeTime":1796554094723}]"#.to_string()
                    } else {
                        "{}".to_string()
                    };

                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        (format!("http://{addr451}"), format!("http://{addrok}"))
    }

    #[tokio::test]
    async fn test_futures_market_client_fails_over_451_and_parses_klines_depth_trades_and_specs() {
        let (u451, uok) = spawn_futures_router().await;
        let pool = Arc::new(
            EndpointPool::new(vec![u451, uok], ProxyMode::DirectFirstAuto, Duration::from_secs(2))
                .unwrap(),
        );
        let client = FuturesMarketClient::new(pool);

        let snap = client
            .fetch_market_snapshot("SOLUSDT", "15m")
            .await
            .expect("failover and fetch snapshot");

        assert_eq!(snap.symbol, "SOLUSDT");
        assert_eq!(snap.interval, "15m");
        assert_eq!(snap.spec.step_size, 1.0);
        assert_eq!(snap.spec.quantity_precision, 0);
        assert_eq!(snap.spec.min_notional, 5.0);
        assert_eq!(snap.klines.len(), 2);
        assert!((snap.klines[1].close - 217.90).abs() < 1e-6);
        assert_eq!(snap.depth.asks.len(), 2);
        assert!((snap.depth.asks[1].total - 30.5).abs() < 1e-6);
        assert_eq!(snap.depth.bids.len(), 2);
        assert!((snap.depth.bids[1].total - 40.5).abs() < 1e-6);
        assert_eq!(snap.recent_trades.len(), 2);
        assert_eq!(snap.recent_trades[0].id, 1002);

        let ticks = client
            .fetch_24hr_tickers()
            .await
            .expect("failover and fetch 24hr tickers");
        assert_eq!(ticks.len(), 2);
        assert_eq!(ticks[0].symbol, "BTCUSDT");
        assert!((ticks[0].last_price - 44875.10).abs() < 1e-6);
        assert!((ticks[0].open_price - 44278.10).abs() < 1e-6);
        assert!((ticks[0].high_price - 45111.00).abs() < 1e-6);
        assert!((ticks[0].low_price - 40797.10).abs() < 1e-6);
        assert_eq!(ticks[1].symbol, "ETHUSDT");
    }

    #[test]
    fn test_normalize_kline_interval_accepts_6_timeframes_and_rejects_invalid() {
        for tf in ["1m", "5m", "15m", "1h", "4h", "1d"] {
            assert_eq!(normalize_kline_interval(tf).unwrap(), tf);
        }
        assert!(normalize_kline_interval("3y").is_err());
    }

    #[tokio::test]
    #[ignore = "hits live Binance endpoints; run manually for real surface verification"]
    async fn test_live_binance_futures_klines_depth_trades_and_specs() {
        use crate::DEFAULT_FAPI_ENDPOINTS;
        let urls: Vec<String> = DEFAULT_FAPI_ENDPOINTS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let pool = Arc::new(
            EndpointPool::new(urls, ProxyMode::DirectFirstAuto, Duration::from_secs(6)).unwrap(),
        );
        let client = FuturesMarketClient::new(pool);
        let snap = client
            .fetch_market_snapshot("BTCUSDT", "15m")
            .await
            .expect("live BTCUSDT 15m snapshot");
        assert_eq!(snap.symbol, "BTCUSDT");
        assert!(snap.klines.len() >= 100);
        assert!(!snap.depth.asks.is_empty());
        assert!(!snap.depth.bids.is_empty());
        assert!(!snap.recent_trades.is_empty());
        assert!(snap.spec.step_size > 0.0);
        println!(
            "LIVE_VERIFY BTCUSDT 15m: klines={} close={} asks={} bids={} trades={} step_size={} min_notional={}",
            snap.klines.len(),
            snap.klines.last().unwrap().close,
            snap.depth.asks.len(),
            snap.depth.bids.len(),
            snap.recent_trades.len(),
            snap.spec.step_size,
            snap.spec.min_notional
        );

        let ticks = client
            .fetch_24hr_tickers()
            .await
            .expect("live 24hr tickers");
        let btc = ticks
            .iter()
            .find(|t| t.symbol == "BTCUSDT")
            .expect("BTCUSDT in 24hr tickers");
        let eth = ticks
            .iter()
            .find(|t| t.symbol == "ETHUSDT")
            .expect("ETHUSDT in 24hr tickers");
        assert!(btc.last_price > 0.0 && eth.last_price > 0.0);
        println!(
            "LIVE_VERIFY 24hr_tickers: count={} BTCUSDT={} ETHUSDT={}",
            ticks.len(),
            btc.last_price,
            eth.last_price
        );
    }

    #[test]
    fn test_exchange_info_filter_rejects_non_finite_tick_and_step() {
        let tick_inf = "Infinity".parse::<f64>().ok().filter(|&x| x.is_finite() && x > 0.0);
        let step_nan = "NaN".parse::<f64>().ok().filter(|&x| x.is_finite() && x > 0.0);
        assert_eq!(tick_inf, None);
        assert_eq!(step_nan, None);
    }

    #[tokio::test]
    async fn test_fetch_klines_marks_future_close_time_as_unclosed_and_past_close_time_as_closed() {
        let lok = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = lok.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = lok.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await.unwrap_or(0);
                    let body = r#"[
                        [1700000000000,"100.0","102.0","99.0","101.0","500.0",1700000899999,"50000.0",10,"250","25000","0"],
                        [1700000900000,"101.0","103.0","100.5","102.5","300.0",9999999999999,"30000.0",8,"150","15000","0"]
                    ]"#;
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
        let client = FuturesMarketClient::new(pool);
        let bars = client.fetch_klines("BTCUSDT", "15m", 10).await.expect("klines");
        assert_eq!(bars.len(), 2);
        assert!(bars[0].is_closed, "historical bar must be closed");
        assert!(
            !bars[1].is_closed,
            "trailing bar with close_time_ms in the future must NOT be marked closed"
        );
    }

    #[tokio::test]
    async fn test_fetch_exchange_specs_parses_scientific_and_integer_steps_288() {
        let lok = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = lok.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = lok.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await.unwrap_or(0);
                    let body = r#"{
                        "symbols": [
                            {
                                "symbol": "INTUSDT",
                                "baseAsset": "INT",
                                "quoteAsset": "USDT",
                                "pricePrecision": 2,
                                "quantityPrecision": 3,
                                "filters": [
                                    {"filterType": "PRICE_FILTER", "tickSize": "1"},
                                    {"filterType": "LOT_SIZE", "stepSize": "1e-5", "minQty": "1e-5"},
                                    {"filterType": "MIN_NOTIONAL", "notional": "5"}
                                ]
                            },
                            {
                                "symbol": "SCIUSDT",
                                "baseAsset": "SCI",
                                "quoteAsset": "USDT",
                                "pricePrecision": 4,
                                "quantityPrecision": 1,
                                "filters": [
                                    {"filterType": "PRICE_FILTER", "tickSize": "1.0e-7"},
                                    {"filterType": "LOT_SIZE", "stepSize": "10", "minQty": "10"},
                                    {"filterType": "MIN_NOTIONAL", "notional": "5"}
                                ]
                            }
                        ]
                    }"#;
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
        let client = FuturesMarketClient::new(pool);
        let map = client.fetch_exchange_specs().await.expect("specs");
        let int_spec = map.get("INTUSDT").expect("INTUSDT");
        assert_eq!(int_spec.price_precision, 0, "integer tickSize='1' must set price_precision=0");
        assert_eq!(int_spec.quantity_precision, 5, "stepSize='1e-5' must set quantity_precision=5");
        let sci_spec = map.get("SCIUSDT").expect("SCIUSDT");
        assert_eq!(sci_spec.price_precision, 7, "tickSize='1.0e-7' must set price_precision=7");
        assert_eq!(sci_spec.quantity_precision, 0, "integer stepSize='10' must set quantity_precision=0");
    }

    #[test]
    fn test_issue_478_parse_i64_val_handles_floats_and_scientific_notation() {
        assert_eq!(
            parse_i64_val(Some(&serde_json::json!(1_700_000_000_000.0_f64))),
            Some(1_700_000_000_000)
        );
        assert_eq!(
            parse_i64_val(Some(&serde_json::json!("1700000000000.0"))),
            Some(1_700_000_000_000)
        );
        assert_eq!(
            parse_i64_val(Some(&serde_json::json!("1.7e12"))),
            Some(1_700_000_000_000)
        );
        assert_eq!(
            parse_i64_val(Some(&serde_json::json!("9223372036854775807"))),
            Some(i64::MAX)
        );
        assert_eq!(parse_i64_val(Some(&serde_json::json!("1e30"))), None);
        assert_eq!(parse_i64_val(Some(&serde_json::json!("NaN"))), None);
    }

    #[tokio::test]
    async fn test_issue_484_fetch_klines_uses_server_time_offset_for_close_check() {
        let local_now = FuturesServerClock::local_now_ms();
        // Server is 5 seconds behind local clock (local clock is 5s fast)
        let server_now = local_now - 5_000;
        // Trailing bar closes at local_now - 1_500: looks closed under raw local clock,
        // but is STILL OPEN under calibrated server_now!
        let bar_close = local_now - 1_500;
        let bar_open = bar_close - 899_999;

        let lok = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = lok.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = lok.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let body = if first.contains("/fapi/v1/time") {
                        format!(r#"{{"serverTime":{server_now}}}"#)
                    } else {
                        format!(
                            r#"[
                                [{}, "100.0", "102.0", "99.0", "101.0", "500.0", {}, "50000.0", 10, "250", "25000", "0"],
                                [{bar_open}, "101.0", "103.0", "100.5", "102.5", "300.0", {bar_close}, "30000.0", 8, "150", "15000", "0"]
                            ]"#,
                            bar_open - 900_000,
                            bar_open - 1
                        )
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
        let client = FuturesMarketClient::new(pool);
        let bars = client.fetch_klines("BTCUSDT", "15m", 10).await.expect("klines");
        assert_eq!(bars.len(), 2);
        assert!(bars[0].is_closed);
        assert!(
            !bars[1].is_closed,
            "trailing bar closing after calibrated server_now must NOT be marked closed when local clock is fast (offset={})",
            client.server_time_offset_ms()
        );
    }

    #[test]
    fn test_issue_532_parse_depth_levels_total_stays_finite() {
        let rows = vec![
            serde_json::json!(["100.0", "1e308"]),
            serde_json::json!(["101.0", "1e308"]),
        ];
        let levels = parse_depth_levels(Some(&rows), 10);
        assert_eq!(levels.len(), 2);
        assert!(levels.iter().all(|l| l.total.is_finite()));
    }

    #[tokio::test]
    async fn test_issue_556_fetch_exchange_specs_parses_market_lot_size() {
        let lok = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = lok.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = lok.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await.unwrap_or(0);
                    let body = r#"{
                        "symbols": [
                            {
                                "symbol": "BTCUSDT",
                                "baseAsset": "BTC",
                                "quoteAsset": "USDT",
                                "pricePrecision": 1,
                                "quantityPrecision": 3,
                                "filters": [
                                    {"filterType": "PRICE_FILTER", "tickSize": "0.1"},
                                    {"filterType": "LOT_SIZE", "stepSize": "0.001", "minQty": "0.001", "maxQty": "1000"},
                                    {"filterType": "MARKET_LOT_SIZE", "stepSize": "0.01", "minQty": "0.01", "maxQty": "120"},
                                    {"filterType": "MIN_NOTIONAL", "notional": "50"}
                                ]
                            },
                            {
                                "symbol": "ETHUSDT",
                                "baseAsset": "ETH",
                                "quoteAsset": "USDT",
                                "pricePrecision": 2,
                                "quantityPrecision": 3,
                                "filters": [
                                    {"filterType": "PRICE_FILTER", "tickSize": "0.01"},
                                    {"filterType": "LOT_SIZE", "stepSize": "0.001", "minQty": "0.001", "maxQty": "10000"},
                                    {"filterType": "MARKET_LOT_SIZE", "stepSize": "0.001", "minQty": "0.001", "maxQty": "2000"},
                                    {"filterType": "MIN_NOTIONAL", "notional": "20"}
                                ]
                            }
                        ]
                    }"#;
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
        let client = FuturesMarketClient::new(pool);
        let map = client.fetch_exchange_specs().await.expect("specs");
        let btc = map.get("BTCUSDT").expect("BTCUSDT");
        assert_eq!(btc.max_qty, Some(1000.0));
        assert_eq!(btc.market_step_size, Some(0.01));
        assert_eq!(btc.market_min_qty, Some(0.01));
        assert_eq!(btc.market_max_qty, Some(120.0));
        assert!((btc.effective_market_step_size() - 0.01).abs() < 1e-12);
        assert!((btc.effective_market_min_qty() - 0.01).abs() < 1e-12);
        assert_eq!(btc.effective_market_max_qty(), Some(120.0));

        let eth = map.get("ETHUSDT").expect("ETHUSDT");
        assert_eq!(eth.max_qty, Some(10000.0));
        assert_eq!(eth.market_max_qty, Some(2000.0));
        assert_eq!(eth.effective_market_max_qty(), Some(2000.0));
    }

    #[tokio::test]
    async fn test_issue_547_singleflight_exchange_specs_cold_cache() {
        let lok = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = lok.local_addr().unwrap();
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = lok.accept().await {
                let h = hits_srv.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await.unwrap_or(0);
                    h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(60)).await;
                    let body = r#"{
                        "symbols": [
                            {"symbol":"BTCUSDT","baseAsset":"BTC","quoteAsset":"USDT","pricePrecision":1,"quantityPrecision":3,"filters":[]},
                            {"symbol":"ETHUSDT","baseAsset":"ETH","quoteAsset":"USDT","pricePrecision":2,"quantityPrecision":3,"filters":[]}
                        ]
                    }"#;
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
        let client = FuturesMarketClient::new(pool);
        let syms = ["BTCUSDT", "ETHUSDT", "BTCUSDT", "ETHUSDT", "BTCUSDT", "ETHUSDT"];
        let specs = futures_util::future::join_all(syms.iter().map(|s| client.get_or_fetch_spec(s))).await;
        assert_eq!(specs[0].price_precision, 1);
        assert_eq!(specs[1].price_precision, 2);
        assert_eq!(
            hits.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "concurrent cold get_or_fetch_spec calls must coalesce into 1 exchangeInfo request"
        );
        srv.abort();
    }
}
