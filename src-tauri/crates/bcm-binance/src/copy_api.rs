use crate::{parse_avatar_url, BinanceNetError, EndpointPool};
use bcm_core::{
    build_operation_timeline, compute_three_tier_leverage, reconstruct_hidden_positions,
    PortfolioStatus, PositionSideLabel, RawOrderFill, RawPositionHistory, ThreeTierLeverage,
    TimelineNode, TraderPosition,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
#[cfg(feature = "ts-export")]
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct LobbyQuery {
    pub page_number: u32,
    pub page_size: u32,
    pub time_range: String,
    pub data_type: String,
    pub nickname: String,
    pub hide_full: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct SparklinePoint {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub timestamp_ms: i64,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct LobbyTraderCard {
    pub portfolio_id: String,
    pub nickname: String,
    pub avatar_url: Option<String>,
    pub current_copy_count: u32,
    pub max_copy_count: u32,
    pub roi: f64,
    pub pnl: f64,
    pub aum: f64,
    pub mdd: f64,
    pub win_rate: f64,
    pub sharp_ratio: Option<f64>,
    pub tags: Vec<String>,
    pub sparkline: Vec<SparklinePoint>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct LobbyPage {
    pub total: u32,
    pub items: Vec<LobbyTraderCard>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct CoinPreferenceItem {
    pub asset: String,
    pub ratio_pct: f64,
}

fn default_time_range() -> String {
    "30D".to_string()
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct TraderFullSnapshot {
    pub portfolio_id: String,
    pub nickname: String,
    pub avatar_url: Option<String>,
    pub status: PortfolioStatus,
    pub position_show: bool,
    #[serde(default = "default_time_range")]
    pub time_range: String,
    pub current_copy_count: u32,
    pub max_copy_count: u32,
    pub total_copy_count: u32,
    pub close_lead_count: u32,
    pub aum_usdt: f64,
    pub copy_aum_usdt: f64,
    pub margin_balance_usdt: f64,
    pub copier_pnl_usdt: f64,
    pub profit_sharing_rate: f64,
    pub min_copy_usdt: f64,
    pub roi_30d: f64,
    pub pnl_30d: f64,
    pub mdd_30d: f64,
    pub win_rate_30d: f64,
    pub sharp_ratio: Option<f64>,
    pub win_orders: u32,
    pub total_orders: u32,
    pub tags: Vec<String>,
    pub roi_curve: Vec<SparklinePoint>,
    pub coin_preferences: Vec<CoinPreferenceItem>,
    pub leverage_summary: ThreeTierLeverage,
    pub positions: Vec<TraderPosition>,
    pub timeline: Vec<TimelineNode>,
    pub recent_orders: Vec<RawOrderFill>,
    pub position_history: Vec<RawPositionHistory>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub fetched_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub positions_fetched_at_ms: Option<i64>,
}

impl TraderFullSnapshot {
    pub fn effective_positions_fetched_at_ms(&self) -> i64 {
        self.positions_fetched_at_ms
            .filter(|&ts| ts > 0)
            .unwrap_or(self.fetched_at_ms)
    }
}

fn num_f64(v: Option<&Value>) -> f64 {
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

pub fn validate_portfolio_id(raw: &str) -> Result<&str, BinanceNetError> {
    let pid = raw.trim();
    if pid.is_empty()
        || pid.len() > 64
        || !pid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(BinanceNetError::InvalidPayload(format!(
            "invalid portfolio_id: {}",
            bcm_core::truncate_for_error(raw, 48)
        )));
    }
    Ok(pid)
}

fn non_empty_trimmed(val: Option<&Value>) -> Option<&str> {
    val.and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn parse_detail_tags(detail: &Value) -> Vec<String> {
    detail
        .get("tagItemVos")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| {
                    non_empty_trimmed(t.get("tagLangKeyMessage"))
                        .or_else(|| non_empty_trimmed(t.get("tagName")))
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn normalize_time_range(raw: &str) -> &'static str {
    match raw.trim().to_ascii_uppercase().as_str() {
        "7D" => "7D",
        "90D" => "90D",
        "180D" => "180D",
        _ => "30D",
    }
}

fn ensure_bapi_ok(root: &Value, ctx: &str) -> Result<(), BinanceNetError> {
    if let Some(code) = root.get("code").and_then(|v| v.as_str()) {
        if code != "000000" {
            let msg = root
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("non-zero business code");
            return Err(BinanceNetError::InvalidPayload(format!(
                "{ctx} failed ({code}): {msg}"
            )));
        }
    }
    if root.get("success").and_then(|v| v.as_bool()) == Some(false) {
        return Err(BinanceNetError::InvalidPayload(format!(
            "{ctx} returned success=false"
        )));
    }
    Ok(())
}

fn opt_f64(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64().filter(|x| x.is_finite()),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        _ => None,
    }
}

fn num_u32(v: Option<&Value>) -> u32 {
    crate::futures_api::parse_u64_val(v)
        .map(|u| u.min(u32::MAX as u64) as u32)
        .unwrap_or(0)
}

fn num_i64(v: Option<&Value>) -> i64 {
    crate::futures_api::parse_i64_val(v).unwrap_or(0)
}

fn is_closed_portfolio_code(code: Option<&str>) -> bool {
    matches!(code, Some("11012028" | "11012030"))
}

const ORDER_HISTORY_PAGE_SIZE: usize = 100;
const FULL_ORDER_PAGES: usize = 3;
const FAST_ORDER_BURST_MAX_PAGES: usize = 5;
const POSITION_HISTORY_PAGE_SIZE: usize = 50;
const POSITION_HISTORY_MAX_PAGES: usize = 3;
pub const MAX_RETAINED_ORDERS: usize = ORDER_HISTORY_PAGE_SIZE * FULL_ORDER_PAGES;
pub const FAST_RETAINED_ORDERS: usize = ORDER_HISTORY_PAGE_SIZE * FAST_ORDER_BURST_MAX_PAGES;

fn current_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn canonical_f64_bits(v: f64) -> u64 {
    if v == 0.0 {
        0.0_f64.to_bits()
    } else {
        v.to_bits()
    }
}

#[derive(Hash, PartialEq, Eq)]
struct OrderFillKey<'a> {
    symbol: &'a str,
    side: &'a str,
    position_side: &'a str,
    order_time_ms: i64,
    order_update_time_ms: i64,
    qty_bits: u64,
    price_bits: u64,
    pnl_bits: u64,
}

impl<'a> OrderFillKey<'a> {
    fn from_fill(fill: &'a RawOrderFill) -> Self {
        Self {
            symbol: fill.symbol.as_str(),
            side: fill.side.as_str(),
            position_side: fill.position_side.as_str(),
            order_time_ms: fill.order_time_ms,
            order_update_time_ms: fill.order_update_time_ms,
            qty_bits: canonical_f64_bits(fill.executed_qty),
            price_bits: canonical_f64_bits(fill.avg_price),
            pnl_bits: canonical_f64_bits(fill.total_pnl),
        }
    }
}

/// Preserves older paginated order-history fills during 1-page fast polls so hidden-trader
/// timelines and order counts do not collapse from 300 down to 100 between 30s full hydrations.
pub fn merge_fast_orders_with_cached(
    mut latest_orders: Vec<RawOrderFill>,
    cached_orders: Option<&[RawOrderFill]>,
    start_ms: i64,
    max_orders: usize,
) -> Vec<RawOrderFill> {
    if latest_orders.len() < ORDER_HISTORY_PAGE_SIZE {
        return latest_orders;
    }
    let Some(cached) = cached_orders.filter(|c| !c.is_empty()) else {
        latest_orders.truncate(max_orders);
        return latest_orders;
    };

    let mut latest_counts: HashMap<OrderFillKey<'_>, usize> =
        HashMap::with_capacity(latest_orders.len());
    for fill in &latest_orders {
        *latest_counts
            .entry(OrderFillKey::from_fill(fill))
            .or_insert(0) += 1;
    }

    let mut tail: Vec<RawOrderFill> = Vec::new();
    for fill in cached {
        if fill.order_update_time_ms < start_ms {
            continue;
        }
        if let Some(rem) = latest_counts.get_mut(&OrderFillKey::from_fill(fill)) {
            if *rem > 0 {
                *rem -= 1;
                continue;
            }
        }
        tail.push(fill.clone());
    }
    drop(latest_counts);

    latest_orders.extend(tail);
    latest_orders.sort_by(|a, b| {
        b.order_update_time_ms
            .cmp(&a.order_update_time_ms)
            .then_with(|| b.order_time_ms.cmp(&a.order_time_ms))
    });
    latest_orders.truncate(max_orders);
    latest_orders
}

#[derive(Debug, Clone, PartialEq)]
pub struct TraderRangeStats {
    pub time_range: String,
    pub roi_30d: f64,
    pub pnl_30d: f64,
    pub mdd_30d: f64,
    pub win_rate_30d: f64,
    pub sharp_ratio: Option<f64>,
    pub win_orders: u32,
    pub total_orders: u32,
    pub roi_curve: Vec<SparklinePoint>,
    pub coin_preferences: Vec<CoinPreferenceItem>,
    pub fetched_at_ms: i64,
}

#[derive(Debug, Clone)]
pub struct CopyTradeClient {
    pool: Arc<EndpointPool>,
}

impl CopyTradeClient {
    pub fn new(pool: Arc<EndpointPool>) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> Arc<EndpointPool> {
        self.pool.clone()
    }

    pub async fn query_lobby(&self, query: &LobbyQuery) -> Result<LobbyPage, BinanceNetError> {
        let time_range = if query.time_range.trim().is_empty() {
            "30D".to_string()
        } else {
            query.time_range.trim().to_ascii_uppercase()
        };
        let data_type = if query.data_type.trim().is_empty() {
            "PNL".to_string()
        } else {
            query.data_type.trim().to_ascii_uppercase()
        };
        let payload = json!({
            "pageNumber": query.page_number.max(1),
            "pageSize": query.page_size.clamp(1, 50),
            "timeRange": time_range,
            "dataType": data_type,
            "favoriteOnly": false,
            "hideFull": query.hide_full,
            "nickname": query.nickname.trim(),
            "order": "DESC",
            "userAsset": 0,
            "portfolioType": "PUBLIC",
            "useAiRecommended": false
        });

        let root = self
            .pool
            .post_json(
                "/bapi/futures/v1/friendly/future/copy-trade/home-page/query-list",
                &payload,
            )
            .await?;
        ensure_bapi_ok(&root, "home-page/query-list")?;

        let data = root.get("data").unwrap_or(&Value::Null);
        let list = data
            .get("list")
            .and_then(|v| v.as_array())
            .ok_or_else(|| {
                BinanceNetError::InvalidPayload("query-list missing data.list array".into())
            })?;
        let total = num_u32(data.get("total"));
        let mut items = Vec::new();

        for row in list {
                let Some(pid) = row.get("leadPortfolioId").and_then(|v| v.as_str()) else {
                    continue;
                };
                let nickname = row
                    .get("nickname")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Unknown")
                    .to_string();
                let avatar_url = parse_avatar_url(row.get("avatarUrl"));

                let mut tags = Vec::new();
                if let Some(tf) = non_empty_trimmed(row.get("tradFiTag")) {
                    tags.push(tf.to_string());
                }
                if let Some(ak) = non_empty_trimmed(row.get("apiKeyTag")) {
                    tags.push(ak.to_string());
                }

                let sparkline = row
                    .get("chartItems")
                    .and_then(|v| v.as_array())
                    .map(|pts| {
                        pts.iter()
                            .map(|pt| SparklinePoint {
                                timestamp_ms: num_i64(pt.get("dateTime")),
                                value: num_f64(pt.get("value")),
                            })
                            .collect()
                    })
                    .unwrap_or_default();

                items.push(LobbyTraderCard {
                    portfolio_id: pid.to_string(),
                    nickname,
                    avatar_url,
                    current_copy_count: num_u32(row.get("currentCopyCount")),
                    max_copy_count: num_u32(row.get("maxCopyCount")),
                    roi: num_f64(row.get("roi")),
                    pnl: num_f64(row.get("pnl")),
                    aum: num_f64(row.get("aum")),
                    mdd: num_f64(row.get("mdd")),
                    win_rate: num_f64(row.get("winRate")),
                    sharp_ratio: opt_f64(row.get("sharpRatio")),
                    tags,
                    sparkline,
                });
        }

        Ok(LobbyPage { total, items })
    }

    async fn fetch_orders_page(
        &self,
        pid: &str,
        start_ms: i64,
        cursor_end: i64,
    ) -> Result<(Vec<RawOrderFill>, Option<i64>), BinanceNetError> {
        let orders_body = json!({
            "portfolioId": pid,
            "startTime": start_ms,
            "endTime": cursor_end,
            "pageSize": ORDER_HISTORY_PAGE_SIZE
        });
        let root = self
            .pool
            .post_json(
                "/bapi/futures/v1/friendly/future/copy-trade/lead-portfolio/order-history",
                &orders_body,
            )
            .await?;
        ensure_bapi_ok(&root, "order-history")?;
        let page = Self::parse_orders(Some(&root))?;
        let count = page.len();
        let next_cursor = if count < ORDER_HISTORY_PAGE_SIZE {
            None
        } else {
            page.iter()
                .map(|o| o.order_update_time_ms)
                .filter(|&ts| ts > 0)
                .min()
                .filter(|&ts| ts > start_ms)
                .map(|ts| {
                    if ts < cursor_end {
                        ts
                    } else {
                        eprintln!(
                            "[bcm-binance] order-history page saturated at ms={ts} for {pid}; stepping cursor to {}",
                            ts.saturating_sub(1)
                        );
                        ts.saturating_sub(1)
                    }
                })
        };
        Ok((page, next_cursor))
    }

    async fn fetch_position_history_page(
        &self,
        pid: &str,
        page_number: usize,
    ) -> Result<(Vec<RawPositionHistory>, Option<usize>), BinanceNetError> {
        let pos_hist_body = json!({
            "pageNumber": page_number.max(1),
            "pageSize": POSITION_HISTORY_PAGE_SIZE,
            "portfolioId": pid,
            "sort": "OPENING"
        });
        let hist_root = self
            .pool
            .post_json(
                "/bapi/futures/v1/friendly/future/copy-trade/lead-portfolio/position-history",
                &pos_hist_body,
            )
            .await?;
        ensure_bapi_ok(&hist_root, "position-history")?;
        let total = hist_root
            .get("data")
            .and_then(|d| crate::futures_api::parse_u64_val(d.get("total")))
            .map(|t| t as usize);
        let items = Self::parse_position_history(Some(&hist_root))?;
        Ok((items, total))
    }

    async fn finish_position_history_pages(
        &self,
        pid: &str,
        mut hist: Vec<RawPositionHistory>,
        total: Option<usize>,
        max_pages: usize,
    ) -> Result<Vec<RawPositionHistory>, BinanceNetError> {
        if hist.len() < POSITION_HISTORY_PAGE_SIZE || max_pages <= 1 {
            return Ok(hist);
        }
        if total.is_some_and(|t| hist.len() >= t) {
            return Ok(hist);
        }
        let mut seen: std::collections::HashSet<(String, String, i64, i64)> = hist
            .iter()
            .map(|h| (h.symbol.clone(), h.side.clone(), h.opened_ms, h.update_time_ms))
            .collect();
        let mut target_max_pages = max_pages;
        let mut page_num = 2usize;
        while page_num <= target_max_pages {
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            let (page_items, page_total) = self.fetch_position_history_page(pid, page_num).await?;
            let page_len = page_items.len();
            let mut added = 0usize;
            for item in page_items {
                let key = (
                    item.symbol.clone(),
                    item.side.clone(),
                    item.opened_ms,
                    item.update_time_ms,
                );
                if seen.insert(key) {
                    hist.push(item);
                    added += 1;
                }
            }
            let effective_total = page_total.or(total);
            let drifted = page_len == POSITION_HISTORY_PAGE_SIZE
                && (added < page_len || page_total > total)
                && effective_total.is_some_and(|t| hist.len() < t);
            if drifted && page_num == target_max_pages && target_max_pages == max_pages {
                target_max_pages += 1;
            }
            if page_len < POSITION_HISTORY_PAGE_SIZE
                || (added == 0 && page_total <= total)
                || effective_total.is_some_and(|t| hist.len() >= t)
            {
                break;
            }
            page_num += 1;
        }
        Ok(hist)
    }

    fn extend_orders_dedup(orders: &mut Vec<RawOrderFill>, next_page: Vec<RawOrderFill>) {
        if next_page.is_empty() {
            return;
        }
        let mut keep = vec![true; next_page.len()];
        {
            let mut seen: HashMap<OrderFillKey<'_>, usize> = HashMap::with_capacity(orders.len());
            for fill in orders.iter() {
                *seen.entry(OrderFillKey::from_fill(fill)).or_insert(0) += 1;
            }
            for (idx, fill) in next_page.iter().enumerate() {
                let key = OrderFillKey::from_fill(fill);
                if let Some(rem) = seen.get_mut(&key) {
                    if *rem > 0 {
                        *rem -= 1;
                        keep[idx] = false;
                    }
                }
            }
        }
        for (fill, include) in next_page.into_iter().zip(keep) {
            if include {
                orders.push(fill);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn finish_orders_tail_and_stats(
        &self,
        pid: &str,
        start_ms: i64,
        mut orders: Vec<RawOrderFill>,
        next_cursor_2: Option<i64>,
        prefetched_perf: Option<Result<Value, BinanceNetError>>,
        perf_path: &str,
        chart_path: &str,
        coin_path: &str,
    ) -> Result<
        (
            Vec<RawOrderFill>,
            Result<Value, BinanceNetError>,
            Result<Value, BinanceNetError>,
            Result<Value, BinanceNetError>,
        ),
        BinanceNetError,
    > {
        const WAVE_SPACING: std::time::Duration = std::time::Duration::from_millis(80);
        tokio::time::sleep(WAVE_SPACING).await;

        let (perf_res, chart_res, coin_res) = match (prefetched_perf, next_cursor_2) {
            (Some(perf_res), Some(cursor2)) => {
                let (page2_res, chart_res, coin_res) = tokio::join!(
                    self.fetch_orders_page(pid, start_ms, cursor2),
                    self.pool.get_json(chart_path),
                    self.pool.get_json(coin_path),
                );
                let (page2, next_cursor_3) = page2_res?;
                Self::extend_orders_dedup(&mut orders, page2);
                if let Some(cursor3) = next_cursor_3 {
                    tokio::time::sleep(WAVE_SPACING).await;
                    let (page3, _) = self.fetch_orders_page(pid, start_ms, cursor3).await?;
                    Self::extend_orders_dedup(&mut orders, page3);
                }
                (perf_res, chart_res, coin_res)
            }
            (Some(perf_res), None) => {
                let (chart_res, coin_res) =
                    tokio::join!(self.pool.get_json(chart_path), self.pool.get_json(coin_path));
                (perf_res, chart_res, coin_res)
            }
            (None, Some(cursor2)) => {
                let (page2_res, perf_res, chart_res) = tokio::join!(
                    self.fetch_orders_page(pid, start_ms, cursor2),
                    self.pool.get_json(perf_path),
                    self.pool.get_json(chart_path),
                );
                let (page2, next_cursor_3) = page2_res?;
                Self::extend_orders_dedup(&mut orders, page2);
                tokio::time::sleep(WAVE_SPACING).await;
                let coin_res = if let Some(cursor3) = next_cursor_3 {
                    let (page3_res, coin_res) = tokio::join!(
                        self.fetch_orders_page(pid, start_ms, cursor3),
                        self.pool.get_json(coin_path),
                    );
                    let (page3, _) = page3_res?;
                    Self::extend_orders_dedup(&mut orders, page3);
                    coin_res
                } else {
                    self.pool.get_json(coin_path).await
                };
                (perf_res, chart_res, coin_res)
            }
            (None, None) => {
                tokio::join!(
                    self.pool.get_json(perf_path),
                    self.pool.get_json(chart_path),
                    self.pool.get_json(coin_path),
                )
            }
        };

        Ok((orders, perf_res, chart_res, coin_res))
    }

    fn parse_range_stats_results(
        range: &str,
        detail: Option<&Value>,
        perf_res: Result<Value, BinanceNetError>,
        chart_res: Result<Value, BinanceNetError>,
        coin_res: Result<Value, BinanceNetError>,
        fetched_at_ms: i64,
    ) -> Result<TraderRangeStats, BinanceNetError> {
        let perf_root = perf_res?;
        ensure_bapi_ok(&perf_root, "lead-portfolio/performance")?;

        let perf_data = perf_root.get("data").unwrap_or(&Value::Null);

        let roi_curve: Vec<SparklinePoint> = match chart_res.and_then(|root| {
            ensure_bapi_ok(&root, "lead-portfolio/chart-data")?;
            Ok(root)
        }) {
            Ok(chart_root) => chart_root
                .get("data")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .map(|pt| SparklinePoint {
                            timestamp_ms: num_i64(pt.get("dateTime")),
                            value: num_f64(pt.get("value")),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            Err(err) => {
                eprintln!("[bcm-binance] lead-portfolio/chart-data degraded to empty curve: {err}");
                Vec::new()
            }
        };

        let coin_preferences: Vec<CoinPreferenceItem> = match coin_res.and_then(|root| {
            ensure_bapi_ok(&root, "lead-portfolio/performance/coin")?;
            Ok(root)
        }) {
            Ok(coin_root) => coin_root
                .get("data")
                .and_then(|v| v.get("data"))
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            let asset = item.get("asset")?.as_str()?.to_string();
                            Some(CoinPreferenceItem {
                                asset,
                                ratio_pct: num_f64(item.get("volume")),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default(),
            Err(err) => {
                eprintln!(
                    "[bcm-binance] lead-portfolio/performance/coin degraded to empty preferences: {err}"
                );
                Vec::new()
            }
        };

        Ok(TraderRangeStats {
            time_range: range.to_string(),
            roi_30d: num_f64(perf_data.get("roi")),
            pnl_30d: num_f64(perf_data.get("pnl")),
            mdd_30d: num_f64(perf_data.get("mdd")),
            win_rate_30d: num_f64(perf_data.get("winRate")),
            sharp_ratio: opt_f64(perf_data.get("sharpRatio"))
                .or_else(|| detail.and_then(|d| opt_f64(d.get("sharpRatio")))),
            win_orders: num_u32(perf_data.get("winOrders")),
            total_orders: num_u32(perf_data.get("totalOrder")),
            roi_curve,
            coin_preferences,
            fetched_at_ms,
        })
    }

    /// Refreshes only time-range-dependent performance, ROI curve, and coin preferences
    /// so switching 7D/30D/90D on a fresh cached snapshot avoids re-fetching orders & positions.
    pub async fn fetch_trader_range_stats(
        &self,
        portfolio_id: &str,
        time_range: &str,
    ) -> Result<TraderRangeStats, BinanceNetError> {
        let pid = validate_portfolio_id(portfolio_id)?;
        let range = normalize_time_range(time_range);
        let now_ms = current_epoch_ms();
        let perf_path = format!(
            "/bapi/futures/v1/public/future/copy-trade/lead-portfolio/performance?portfolioId={pid}&timeRange={range}"
        );
        let chart_path = format!(
            "/bapi/futures/v1/public/future/copy-trade/lead-portfolio/chart-data?portfolioId={pid}&timeRange={range}&dataType=ROI"
        );
        let coin_path = format!(
            "/bapi/futures/v1/public/future/copy-trade/lead-portfolio/performance/coin?portfolioId={pid}&timeRange={range}"
        );
        let (perf_res, chart_res, coin_res) = tokio::join!(
            self.pool.get_json(&perf_path),
            self.pool.get_json(&chart_path),
            self.pool.get_json(&coin_path),
        );

        Self::parse_range_stats_results(
            range,
            None,
            perf_res,
            chart_res,
            coin_res,
            now_ms,
        )
    }

    pub async fn fetch_trader_snapshot(
        &self,
        portfolio_id: &str,
        time_range: &str,
        mark_prices: &HashMap<String, f64>,
    ) -> Result<TraderFullSnapshot, BinanceNetError> {
        self.fetch_trader_snapshot_with_prices(portfolio_id, time_range, mark_prices, mark_prices)
            .await
    }

    pub async fn fetch_trader_snapshot_with_prices(
        &self,
        portfolio_id: &str,
        time_range: &str,
        live_mark_prices: &HashMap<String, f64>,
        hidden_ref_prices: &HashMap<String, f64>,
    ) -> Result<TraderFullSnapshot, BinanceNetError> {
        let pid = validate_portfolio_id(portfolio_id)?;
        let range = normalize_time_range(time_range);
        let now_ms = current_epoch_ms();

        let detail_root = self
            .pool
            .get_json(&format!(
                "/bapi/futures/v1/friendly/future/copy-trade/lead-portfolio/detail?portfolioId={pid}"
            ))
            .await?;

        let code = detail_root.get("code").and_then(|v| v.as_str());
        if is_closed_portfolio_code(code) {
            return Ok(Self::closed_snapshot_placeholder(pid, None, range, now_ms));
        }
        ensure_bapi_ok(&detail_root, "lead-portfolio/detail")?;

        let detail = detail_root.get("data").unwrap_or(&Value::Null);
        if detail.is_null() {
            return Err(BinanceNetError::InvalidPayload(format!(
                "missing portfolio detail data for {pid}"
            )));
        }

        let status_str = detail
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("ACTIVE");
        let status = if status_str.eq_ignore_ascii_case("ACTIVE") {
            PortfolioStatus::Active
        } else {
            PortfolioStatus::Closed
        };
        let position_show = detail
            .get("positionShow")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let start_60d_ms = (now_ms - 60_i64 * 86_400_000).max(0);
        let end_ms = now_ms + 60_000;

        let perf_path = format!(
            "/bapi/futures/v1/public/future/copy-trade/lead-portfolio/performance?portfolioId={pid}&timeRange={range}"
        );
        let chart_path = format!(
            "/bapi/futures/v1/public/future/copy-trade/lead-portfolio/chart-data?portfolioId={pid}&timeRange={range}&dataType=ROI"
        );
        let coin_path = format!(
            "/bapi/futures/v1/public/future/copy-trade/lead-portfolio/performance/coin?portfolioId={pid}&timeRange={range}"
        );
        // Keep peak concurrent /bapi calls <= 3 so Binance anti-burst limits (11012005 / 90801003)
        // are not triggered while pipelining range stats alongside order pagination.
        let (positions, recent_orders, position_history, stats) = if position_show {
            let pub_path = format!(
                "/bapi/futures/v1/friendly/future/copy-trade/lead-data/positions?portfolioId={pid}"
            );
            let pub_fut = self.pool.get_json(&pub_path);
            let page1_fut = self.fetch_orders_page(pid, start_60d_ms, end_ms);
            let pos_hist_fut = self.fetch_position_history_page(pid, 1);
            let (pub_res, page1_res, pos_hist_res) = tokio::join!(pub_fut, page1_fut, pos_hist_fut);
            let pub_root = pub_res?;
            ensure_bapi_ok(&pub_root, "lead-data/positions")?;
            let pub_positions = Self::parse_public_positions(Some(&pub_root), live_mark_prices)?;
            let (orders_p1, next_cursor_2) = page1_res?;
            let (hist_p1, hist_total) = pos_hist_res?;

            let (orders, perf_res, chart_res, coin_res) = self
                .finish_orders_tail_and_stats(
                    pid,
                    start_60d_ms,
                    orders_p1,
                    next_cursor_2,
                    None,
                    &perf_path,
                    &chart_path,
                    &coin_path,
                )
                .await?;
            let hist = self
                .finish_position_history_pages(pid, hist_p1, hist_total, POSITION_HISTORY_MAX_PAGES)
                .await?;
            let stats = Self::parse_range_stats_results(
                range,
                Some(detail),
                perf_res,
                chart_res,
                coin_res,
                now_ms,
            )?;
            (pub_positions, orders, hist, stats)
        } else {
            let page1_fut = self.fetch_orders_page(pid, start_60d_ms, end_ms);
            let pos_hist_fut = self.fetch_position_history_page(pid, 1);
            let perf_fut = self.pool.get_json(&perf_path);
            let (page1_res, pos_hist_res, perf_res) =
                tokio::join!(page1_fut, pos_hist_fut, perf_fut);
            let (orders_p1, next_cursor_2) = page1_res?;
            let (hist_p1, hist_total) = pos_hist_res?;

            let (orders, perf_res, chart_res, coin_res) = self
                .finish_orders_tail_and_stats(
                    pid,
                    start_60d_ms,
                    orders_p1,
                    next_cursor_2,
                    Some(perf_res),
                    &perf_path,
                    &chart_path,
                    &coin_path,
                )
                .await?;
            let hist = self
                .finish_position_history_pages(pid, hist_p1, hist_total, POSITION_HISTORY_MAX_PAGES)
                .await?;

            let penetrated = reconstruct_hidden_positions(&orders, &hist, hidden_ref_prices);
            let stats = Self::parse_range_stats_results(
                range,
                Some(detail),
                perf_res,
                chart_res,
                coin_res,
                now_ms,
            )?;
            (penetrated, orders, hist, stats)
        };

        let margin_balance_usdt = num_f64(detail.get("marginBalance"));
        let leverage_summary = compute_three_tier_leverage(margin_balance_usdt, &positions);
        let timeline = build_operation_timeline(&recent_orders, 300_000);

        let tags = parse_detail_tags(detail);

        Ok(TraderFullSnapshot {
            portfolio_id: pid.to_string(),
            nickname: detail
                .get("nickname")
                .and_then(|v| v.as_str())
                .unwrap_or(pid)
                .to_string(),
            avatar_url: parse_avatar_url(detail.get("avatarUrl")),
            status,
            position_show,
            time_range: stats.time_range,
            current_copy_count: num_u32(detail.get("currentCopyCount")),
            max_copy_count: num_u32(detail.get("maxCopyCount")),
            total_copy_count: num_u32(detail.get("totalCopyCount")),
            close_lead_count: num_u32(detail.get("closeLeadCount")),
            aum_usdt: num_f64(detail.get("aumAmount")),
            copy_aum_usdt: num_f64(detail.get("copyAum")),
            margin_balance_usdt,
            copier_pnl_usdt: num_f64(detail.get("copierPnl")),
            profit_sharing_rate: num_f64(detail.get("profitSharingRate")),
            min_copy_usdt: num_f64(detail.get("fixedAmountMinCopyUsd")),
            roi_30d: stats.roi_30d,
            pnl_30d: stats.pnl_30d,
            mdd_30d: stats.mdd_30d,
            win_rate_30d: stats.win_rate_30d,
            sharp_ratio: stats.sharp_ratio,
            win_orders: stats.win_orders,
            total_orders: stats.total_orders,
            tags,
            roi_curve: stats.roi_curve,
            coin_preferences: stats.coin_preferences,
            leverage_summary,
            positions,
            timeline,
            recent_orders,
            position_history,
            fetched_at_ms: now_ms,
            positions_fetched_at_ms: Some(now_ms),
        })
    }

    pub async fn fetch_trader_positions_fast(
        &self,
        portfolio_id: &str,
        cached: Option<&TraderFullSnapshot>,
        fallback_nickname: Option<&str>,
        mark_prices: &HashMap<String, f64>,
    ) -> Result<TraderFullSnapshot, BinanceNetError> {
        self.fetch_trader_positions_fast_with_prices(
            portfolio_id,
            cached,
            fallback_nickname,
            mark_prices,
            mark_prices,
        )
        .await
    }

    pub async fn fetch_trader_positions_fast_with_prices(
        &self,
        portfolio_id: &str,
        cached: Option<&TraderFullSnapshot>,
        fallback_nickname: Option<&str>,
        live_mark_prices: &HashMap<String, f64>,
        hidden_ref_prices: &HashMap<String, f64>,
    ) -> Result<TraderFullSnapshot, BinanceNetError> {
        let pid = validate_portfolio_id(portfolio_id)?;
        let range = cached.map(|c| c.time_range.as_str()).unwrap_or("30D");
        let now_ms = current_epoch_ms();

        let detail_root = self
            .pool
            .get_json(&format!(
                "/bapi/futures/v1/friendly/future/copy-trade/lead-portfolio/detail?portfolioId={pid}"
            ))
            .await?;

        let code = detail_root.get("code").and_then(|v| v.as_str());
        if is_closed_portfolio_code(code) {
            let preserved_name = fallback_nickname
                .filter(|s| !s.trim().is_empty())
                .or_else(|| cached.map(|c| c.nickname.as_str()));
            return Ok(Self::closed_snapshot_placeholder(
                pid,
                preserved_name,
                range,
                now_ms,
            ));
        }
        ensure_bapi_ok(&detail_root, "lead-portfolio/detail")?;

        let detail = detail_root.get("data").unwrap_or(&Value::Null);
        if detail.is_null() {
            return Err(BinanceNetError::InvalidPayload(format!(
                "missing portfolio detail data for {pid}"
            )));
        }

        let status_str = detail
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("ACTIVE");
        let status = if status_str.eq_ignore_ascii_case("ACTIVE") {
            PortfolioStatus::Active
        } else {
            PortfolioStatus::Closed
        };
        let position_show = detail
            .get("positionShow")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let start_60d_ms = (now_ms - 60_i64 * 86_400_000).max(0);
        let end_ms = now_ms + 60_000;

        let (positions, recent_orders, position_history, timeline) = if position_show {
            let pub_root = self
                .pool
                .get_json(&format!(
                    "/bapi/futures/v1/friendly/future/copy-trade/lead-data/positions?portfolioId={pid}"
                ))
                .await?;
            ensure_bapi_ok(&pub_root, "lead-data/positions")?;
            let pub_positions = Self::parse_public_positions(Some(&pub_root), live_mark_prices)?;
            let orders = cached.map(|c| c.recent_orders.clone()).unwrap_or_default();
            let hist = cached
                .map(|c| c.position_history.clone())
                .unwrap_or_default();
            let tl = cached.map(|c| c.timeline.clone()).unwrap_or_default();
            (pub_positions, orders, hist, tl)
        } else {
            let eligible_cached = cached.filter(|c| !c.position_show);
            let orders_fut = self.fetch_orders_page(pid, start_60d_ms, end_ms);
            let pos_hist_fut = self.fetch_position_history_page(pid, 1);
            let (orders_res, pos_hist_res) = tokio::join!(orders_fut, pos_hist_fut);
            let (mut latest_orders, mut next_cursor) = orders_res?;
            let cached_newest_ms = eligible_cached
                .and_then(|c| c.recent_orders.iter().map(|o| o.order_update_time_ms).max())
                .filter(|&ts| ts > 0);
            let mut pages_fetched = 1usize;
            while let Some(cursor) = next_cursor {
                if pages_fetched >= FAST_ORDER_BURST_MAX_PAGES {
                    break;
                }
                let need_more = match cached_newest_ms {
                    Some(newest_cached) => latest_orders
                        .iter()
                        .map(|o| o.order_update_time_ms)
                        .filter(|&t| t > 0)
                        .min()
                        .is_some_and(|oldest_fetched| oldest_fetched >= newest_cached),
                    None => pages_fetched < FULL_ORDER_PAGES,
                };
                if !need_more {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                let (next_page, next_c) = self.fetch_orders_page(pid, start_60d_ms, cursor).await?;
                pages_fetched += 1;
                let prev_len = latest_orders.len();
                Self::extend_orders_dedup(&mut latest_orders, next_page);
                next_cursor = if latest_orders.len() > prev_len || next_c.is_some_and(|nc| nc < cursor) {
                    next_c
                } else {
                    None
                };
            }
            let oldest_fetched_ms = latest_orders
                .iter()
                .map(|o| o.order_update_time_ms)
                .filter(|&t| t > 0)
                .min();
            let burst_gap_detected = next_cursor.is_some()
                && pages_fetched >= FAST_ORDER_BURST_MAX_PAGES
                && cached_newest_ms.is_some_and(|newest_cached| {
                    oldest_fetched_ms.is_some_and(|oldest| oldest > newest_cached)
                });
            if burst_gap_detected {
                eprintln!(
                    "[bcm-binance] order-history burst >{} fills for {pid} without reaching cached window; omitting stale tail to prevent gap",
                    latest_orders.len()
                );
            }
            let cached_len = if burst_gap_detected {
                0
            } else {
                eligible_cached.map_or(0, |c| c.recent_orders.len())
            };
            let retain_cap = latest_orders
                .len()
                .max(cached_len)
                .clamp(MAX_RETAINED_ORDERS, FAST_RETAINED_ORDERS);
            let orders = merge_fast_orders_with_cached(
                latest_orders,
                if burst_gap_detected {
                    None
                } else {
                    eligible_cached.map(|c| c.recent_orders.as_slice())
                },
                start_60d_ms,
                retain_cap,
            );
            let (hist_p1, hist_total) = pos_hist_res?;
            let hist = self
                .finish_position_history_pages(pid, hist_p1, hist_total, POSITION_HISTORY_MAX_PAGES)
                .await?;
            let penetrated = reconstruct_hidden_positions(&orders, &hist, hidden_ref_prices);
            let tl = build_operation_timeline(&orders, 300_000);
            (penetrated, orders, hist, tl)
        };

        let margin_balance_usdt = num_f64(detail.get("marginBalance"));
        let leverage_summary = compute_three_tier_leverage(margin_balance_usdt, &positions);

        let tags = parse_detail_tags(detail);

        Ok(TraderFullSnapshot {
            portfolio_id: pid.to_string(),
            nickname: detail
                .get("nickname")
                .and_then(|v| v.as_str())
                .or(fallback_nickname)
                .unwrap_or(pid)
                .to_string(),
            avatar_url: parse_avatar_url(detail.get("avatarUrl")),
            status,
            position_show,
            time_range: range.to_string(),
            current_copy_count: num_u32(detail.get("currentCopyCount")),
            max_copy_count: num_u32(detail.get("maxCopyCount")),
            total_copy_count: num_u32(detail.get("totalCopyCount")),
            close_lead_count: num_u32(detail.get("closeLeadCount")),
            aum_usdt: num_f64(detail.get("aumAmount")),
            copy_aum_usdt: num_f64(detail.get("copyAum")),
            margin_balance_usdt,
            copier_pnl_usdt: num_f64(detail.get("copierPnl")),
            profit_sharing_rate: num_f64(detail.get("profitSharingRate")),
            min_copy_usdt: num_f64(detail.get("fixedAmountMinCopyUsd")),
            roi_30d: cached.map(|c| c.roi_30d).unwrap_or(0.0),
            pnl_30d: cached.map(|c| c.pnl_30d).unwrap_or(0.0),
            mdd_30d: cached.map(|c| c.mdd_30d).unwrap_or(0.0),
            win_rate_30d: cached.map(|c| c.win_rate_30d).unwrap_or(0.0),
            sharp_ratio: opt_f64(detail.get("sharpRatio"))
                .or_else(|| cached.and_then(|c| c.sharp_ratio)),
            win_orders: cached.map(|c| c.win_orders).unwrap_or(0),
            total_orders: cached.map(|c| c.total_orders).unwrap_or(0),
            tags,
            roi_curve: cached.map(|c| c.roi_curve.clone()).unwrap_or_default(),
            coin_preferences: cached
                .map(|c| c.coin_preferences.clone())
                .unwrap_or_default(),
            leverage_summary,
            positions,
            timeline,
            recent_orders,
            position_history,
            fetched_at_ms: now_ms,
            positions_fetched_at_ms: Some(now_ms),
        })
    }

    fn closed_snapshot_placeholder(
        portfolio_id: &str,
        fallback_nickname: Option<&str>,
        time_range: &str,
        now_ms: i64,
    ) -> TraderFullSnapshot {
        TraderFullSnapshot {
            portfolio_id: portfolio_id.to_string(),
            nickname: fallback_nickname.unwrap_or(portfolio_id).to_string(),
            avatar_url: None,
            status: PortfolioStatus::Closed,
            position_show: false,
            time_range: time_range.to_string(),
            current_copy_count: 0,
            max_copy_count: 0,
            total_copy_count: 0,
            close_lead_count: 0,
            aum_usdt: 0.0,
            copy_aum_usdt: 0.0,
            margin_balance_usdt: 0.0,
            copier_pnl_usdt: 0.0,
            profit_sharing_rate: 0.0,
            min_copy_usdt: 0.0,
            roi_30d: 0.0,
            pnl_30d: 0.0,
            mdd_30d: 0.0,
            win_rate_30d: 0.0,
            sharp_ratio: None,
            win_orders: 0,
            total_orders: 0,
            tags: Vec::new(),
            roi_curve: Vec::new(),
            coin_preferences: Vec::new(),
            leverage_summary: compute_three_tier_leverage(0.0, &[]),
            positions: Vec::new(),
            timeline: Vec::new(),
            recent_orders: Vec::new(),
            position_history: Vec::new(),
            fetched_at_ms: now_ms,
            positions_fetched_at_ms: Some(now_ms),
        }
    }

    fn parse_orders(root: Option<&Value>) -> Result<Vec<RawOrderFill>, BinanceNetError> {
        let Some(list) = root
            .and_then(|r| r.get("data"))
            .and_then(|d| d.get("list"))
            .and_then(|l| l.as_array())
        else {
            return Err(BinanceNetError::InvalidPayload(
                "order-history missing data.list array".into(),
            ));
        };

        Ok(list
            .iter()
            .filter_map(|row| {
                let symbol = row.get("symbol")?.as_str()?.to_string();
                let side = row.get("side")?.as_str()?.to_string();
                let position_side = row
                    .get("positionSide")
                    .and_then(|v| v.as_str())
                    .unwrap_or("BOTH")
                    .to_string();
                Some(RawOrderFill {
                    symbol,
                    side,
                    position_side,
                    executed_qty: num_f64(row.get("executedQty")),
                    avg_price: num_f64(row.get("avgPrice")),
                    total_pnl: num_f64(row.get("totalPnl")),
                    order_time_ms: num_i64(row.get("orderTime")),
                    order_update_time_ms: num_i64(row.get("orderUpdateTime")),
                })
            })
            .collect())
    }

    fn parse_position_history(
        root: Option<&Value>,
    ) -> Result<Vec<RawPositionHistory>, BinanceNetError> {
        let Some(list) = root
            .and_then(|r| r.get("data"))
            .and_then(|d| d.get("list"))
            .and_then(|l| l.as_array())
        else {
            return Err(BinanceNetError::InvalidPayload(
                "position-history missing data.list array".into(),
            ));
        };

        Ok(list
            .iter()
            .filter_map(|row| {
                let symbol = row.get("symbol")?.as_str()?.to_string();
                let side = row.get("side")?.as_str()?.to_string();
                let status = row
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let closed_ms = row
                    .get("closed")
                    .and_then(|v| if v.is_null() { None } else { Some(num_i64(Some(v))) })
                    .filter(|&ts| ts > 0);
                let leverage = match row.get("leverage") {
                    Some(v) => Some(num_u32(Some(v))).filter(|&l| l > 0),
                    None => None,
                };
                Some(RawPositionHistory {
                    symbol,
                    side,
                    status,
                    opened_ms: num_i64(row.get("opened")),
                    closed_ms,
                    avg_cost: num_f64(row.get("avgCost")),
                    avg_close_price: num_f64(row.get("avgClosePrice")),
                    closing_pnl: num_f64(row.get("closingPnl")),
                    max_open_interest: num_f64(row.get("maxOpenInterest")),
                    closed_volume: num_f64(row.get("closedVolume")),
                    leverage,
                    update_time_ms: num_i64(row.get("updateTime")),
                })
            })
            .collect())
    }

    fn parse_public_positions(
        root: Option<&Value>,
        mark_prices: &HashMap<String, f64>,
    ) -> Result<Vec<TraderPosition>, BinanceNetError> {
        let Some(list) = root.and_then(|r| r.get("data")).and_then(|d| d.as_array()) else {
            return Err(BinanceNetError::InvalidPayload(
                "lead-data/positions missing data array".into(),
            ));
        };

        Ok(list
            .iter()
            .filter_map(|row| {
                let raw_amt = num_f64(row.get("positionAmount"));
                if raw_amt.abs() <= 1e-8 {
                    return None;
                }
                let symbol = row
                    .get("symbol")?
                    .as_str()?
                    .trim()
                    .to_ascii_uppercase();
                if symbol.is_empty() {
                    return None;
                }
                let side = if raw_amt >= 0.0 {
                    PositionSideLabel::Long
                } else {
                    PositionSideLabel::Short
                };
                let qty = raw_amt.abs();
                let entry_price = num_f64(row.get("entryPrice"));
                let has_valid_entry = entry_price.is_finite() && entry_price > 0.0;
                let api_mark = num_f64(row.get("markPrice"));
                let live_mark = mark_prices
                    .get(&symbol)
                    .copied()
                    .or_else(|| {
                        mark_prices
                            .iter()
                            .find(|(k, _)| k.trim().eq_ignore_ascii_case(&symbol))
                            .map(|(_, &v)| v)
                    })
                    .filter(|&m| m.is_finite() && m > 0.0);
                let mark_price = live_mark.unwrap_or(if api_mark.is_finite() && api_mark > 0.0 {
                    api_mark
                } else if has_valid_entry {
                    entry_price
                } else {
                    0.0
                });
                let unrealized_pnl = if live_mark.is_some() && has_valid_entry {
                    bcm_core::finite_or_zero(match side {
                        PositionSideLabel::Long => qty * (mark_price - entry_price),
                        PositionSideLabel::Short => qty * (entry_price - mark_price),
                    })
                } else {
                    num_f64(row.get("unrealizedProfit"))
                };
                let lev = num_u32(row.get("leverage"));
                let leverage_opt = if lev > 0 { Some(lev) } else { None };
                let eff_lev = bcm_core::default_roe_leverage(leverage_opt);
                let init_margin = if has_valid_entry {
                    (qty * entry_price) / eff_lev
                } else {
                    0.0
                };
                let roe_pct = if init_margin.is_finite() && init_margin > 1e-8 {
                    bcm_core::finite_or_zero(unrealized_pnl / init_margin * 100.0)
                } else {
                    0.0
                };
                Some(TraderPosition {
                    symbol,
                    side,
                    qty,
                    entry_price,
                    mark_price,
                    unrealized_pnl,
                    roe_pct,
                    leverage: leverage_opt,
                    leverage_inferred: false,
                    is_hidden_penetrated: false,
                })
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EndpointPool;
    use bcm_core::{PortfolioStatus, PositionSideLabel, ProxyMode};
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_router_server() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");

                    let body = if first_line.contains(
                        "POST /bapi/futures/v1/friendly/future/copy-trade/home-page/query-list",
                    ) {
                        r#"{"code":"000000","data":{"total":9120,"list":[{"leadPortfolioId":"5108371059752839168","nickname":"鎏渊","avatarUrl":"https://img.example/a.jpg","currentCopyCount":600,"maxCopyCount":600,"roi":982.52,"pnl":2171359.75,"aum":2452784.07,"mdd":20.21,"winRate":78.18,"sharpRatio":2.29,"tradFiTag":"Tradfi","chartItems":[{"value":-13.6,"dateTime":1794096000000},{"value":119.8,"dateTime":1794268800000}]}]},"success":true}"#
                    } else if first_line.contains("portfolioId=CLOSED_999") {
                        r#"{"code":"11012028","message":"当前项目已关闭。","success":false}"#
                    } else if first_line.contains("lead-portfolio/detail?portfolioId=FLAKY_HIDDEN") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"FLAKY_HIDDEN","nickname":"熬鹰资本","status":"ACTIVE","marginBalance":"500000.0","positionShow":false},"success":true}"#
                    } else if first_line.contains("lead-portfolio/detail?portfolioId=FLAKY_PUBLIC") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"FLAKY_PUBLIC","nickname":"公开测试","status":"ACTIVE","marginBalance":"500000.0","positionShow":true},"success":true}"#
                    } else if first_line.contains("lead-portfolio/detail?portfolioId=FLAKY_PUB_ORD") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"FLAKY_PUB_ORD","nickname":"公开订单异常","status":"ACTIVE","marginBalance":"500000.0","positionShow":true},"success":true}"#
                    } else if first_line.contains("lead-data/positions?portfolioId=FLAKY_PUBLIC") {
                        r#"{"code":"500001","message":"upstream degraded","success":false}"#
                    } else if first_line.contains("lead-data/positions?portfolioId=FLAKY_PUB_ORD") {
                        r#"{"code":"000000","data":[{"symbol":"BTCUSDT","positionAmount":"1.0","entryPrice":"90000.0","markPrice":"91000.0","unrealizedProfit":"1000.0","leverage":10}],"success":true}"#
                    } else if first_line
                        .contains("lead-portfolio/detail?portfolioId=5108371059752839168")
                    {
                        r#"{"code":"000000","data":{"leadPortfolioId":"5108371059752839168","nickname":"鎏渊","avatarUrl":null,"status":"ACTIVE","currentCopyCount":600,"maxCopyCount":600,"totalCopyCount":2718,"closeLeadCount":6,"marginBalance":"1148538.0","aumAmount":"2452784.0","copyAum":"1304246.0","copierPnl":"1142109.0","profitSharingRate":"15.00","fixedAmountMinCopyUsd":200.0,"positionShow":false,"sharpRatio":"2.30","tagItemVos":[{"tagLangKeyMessage":"Top Performer"},{"tagLangKeyMessage":"TradFi"}]},"success":true}"#
                    } else if first_line.contains("lead-portfolio/performance?") {
                        r#"{"code":"000000","data":{"roi":105.44,"pnl":1083097.48,"mdd":20.21,"winRate":78.18,"winOrders":9,"totalOrder":11,"sharpRatio":"2.43"},"success":true}"#
                    } else if first_line.contains("lead-portfolio/chart-data?") {
                        r#"{"code":"000000","data":[{"value":-12.5,"dateTime":1794000000000},{"value":105.44,"dateTime":1795000000000}],"success":true}"#
                    } else if first_line.contains("lead-portfolio/performance/coin?") {
                        r#"{"code":"000000","data":{"data":[{"asset":"BTC","volume":60.0},{"asset":"ETH","volume":40.0}]},"success":true}"#
                    } else if first_line.contains(
                        "POST /bapi/futures/v1/friendly/future/copy-trade/lead-portfolio/order-history",
                    ) {
                        if req.contains("FLAKY_HIDDEN") || req.contains("FLAKY_PUB_ORD") {
                            r#"{"code":"500001","message":"order-history degraded","success":false}"#
                        } else {
                            r#"{"code":"000000","data":{"total":2,"list":[{"symbol":"BTCUSDT","side":"BUY","positionSide":"LONG","executedQty":8.0,"avgPrice":94000.0,"totalPnl":0.0,"orderTime":1796000000000,"orderUpdateTime":1796000000000},{"symbol":"BTCUSDT","side":"BUY","positionSide":"LONG","executedQty":6.0,"avgPrice":93533.3333,"totalPnl":0.0,"orderTime":1796000060000,"orderUpdateTime":1796000060000}]},"success":true}"#
                        }
                    } else if first_line.contains(
                        "POST /bapi/futures/v1/friendly/future/copy-trade/lead-portfolio/position-history",
                    ) {
                        r#"{"code":"000000","data":{"total":1,"list":[{"symbol":"BTCUSDT","side":"Long","status":"Partially Closed","opened":1796000000000,"closed":null,"avgCost":93800.0,"avgClosePrice":95000.0,"closingPnl":5000.0,"maxOpenInterest":14.0,"closedVolume":2.0,"leverage":"50","updateTime":1796000060000}]},"success":true}"#
                    } else {
                        r#"{"code":"000000","data":[],"success":true}"#
                    };

                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn test_post_json_failover_and_query_lobby_parses_cards_and_sparkline() {
        let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = dead.local_addr().unwrap();
        drop(dead);

        let live_url = spawn_router_server().await;
        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{dead_addr}"), live_url],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        let client = CopyTradeClient::new(pool);

        let page = client
            .query_lobby(&LobbyQuery {
                page_number: 1,
                page_size: 20,
                time_range: "30D".into(),
                data_type: "PNL".into(),
                nickname: "".into(),
                hide_full: false,
            })
            .await
            .expect("query lobby");

        assert_eq!(page.total, 9120);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].nickname, "鎏渊");
        assert_eq!(page.items[0].sparkline.len(), 2);
        assert!(page.items[0].tags.contains(&"Tradfi".to_string()));
    }

    #[tokio::test]
    async fn test_query_lobby_rejects_business_error_instead_of_returning_empty() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = vec![0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let body = r#"{"code":"500001","message":"upstream error","success":false,"data":null}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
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
        let client = CopyTradeClient::new(pool);
        let err = client
            .query_lobby(&LobbyQuery {
                page_number: 1,
                page_size: 20,
                time_range: "30D".into(),
                data_type: "ROI".into(),
                nickname: "".into(),
                hide_full: false,
            })
            .await
            .expect_err("non-zero business code must return Err");
        assert!(
            err.to_string().contains("home-page/query-list"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn test_fetch_hidden_trader_snapshot_penetrates_orders_and_computes_timeline() {
        let live_url = spawn_router_server().await;
        let pool = Arc::new(
            EndpointPool::new(vec![live_url], ProxyMode::DirectFirstAuto, Duration::from_secs(2))
                .unwrap(),
        );
        let client = CopyTradeClient::new(pool);

        let mut marks = HashMap::new();
        marks.insert("BTCUSDT".into(), 96420.5);

        let snap = client
            .fetch_trader_snapshot("5108371059752839168", "30D", &marks)
            .await
            .expect("snapshot");

        assert_eq!(snap.status, PortfolioStatus::Active);
        assert!(!snap.position_show);
        assert_eq!(snap.positions.len(), 1);
        assert_eq!(snap.positions[0].symbol, "BTCUSDT");
        assert_eq!(snap.positions[0].side, PositionSideLabel::Long);
        assert!((snap.positions[0].qty - 14.0).abs() < 1e-6);
        assert_eq!(snap.positions[0].leverage, Some(50));
        assert!(snap.positions[0].is_hidden_penetrated);
        assert_eq!(snap.timeline.len(), 1);
        assert_eq!(snap.timeline[0].fill_count, 2);
        assert!(snap.leverage_summary.effective_leverage.unwrap() > 1.0);
    }

    #[tokio::test]
    async fn test_closed_portfolio_11012028_returns_closed_status_without_endpoint_demotion() {
        let live_url = spawn_router_server().await;
        let pool = Arc::new(
            EndpointPool::new(
                vec![live_url.clone()],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        let client = CopyTradeClient::new(pool.clone());

        let snap = client
            .fetch_trader_snapshot("CLOSED_999", "30D", &HashMap::new())
            .await
            .expect("closed portfolio should return Closed snapshot, not network error");
        assert_eq!(snap.status, PortfolioStatus::Closed);

        let health = pool.snapshot_health().await;
        assert!(
            health[0].healthy,
            "Closed portfolio code 11012028 must NOT mark the Binance mirror unhealthy"
        );
    }

    #[tokio::test]
    async fn test_sub_endpoint_error_propagates_instead_of_false_empty_positions_and_validation() {
        let live_url = spawn_router_server().await;
        let pool = Arc::new(
            EndpointPool::new(vec![live_url], ProxyMode::DirectFirstAuto, Duration::from_secs(2))
                .unwrap(),
        );
        let client = CopyTradeClient::new(pool);

        // Critical #1a: Hidden trader with degraded order-history MUST return Err, never Ok(positions: [])
        let err_hidden = client
            .fetch_trader_snapshot("FLAKY_HIDDEN", "30D", &HashMap::new())
            .await
            .expect_err("degraded order-history must return Err to prevent false close alerts");
        assert!(err_hidden.to_string().contains("500001"));

        // Critical #1b: Public trader with degraded lead-data/positions MUST return Err, never fallback to partial orders
        let err_pub = client
            .fetch_trader_snapshot("FLAKY_PUBLIC", "30D", &HashMap::new())
            .await
            .expect_err("degraded public positions must return Err");
        assert!(err_pub.to_string().contains("500001"));

        // Critical #1c: Public trader with degraded order-history MUST return Err, never wipe timeline/orders to []
        let err_pub_ord = client
            .fetch_trader_snapshot("FLAKY_PUB_ORD", "30D", &HashMap::new())
            .await
            .expect_err("degraded public order-history must return Err");
        assert!(err_pub_ord.to_string().contains("500001"));

        // Invalid portfolio_id injection rejected upfront
        let err_bad_id = client
            .fetch_trader_snapshot("12345&timeRange=bad", "30D", &HashMap::new())
            .await
            .expect_err("malformed portfolio_id must be rejected");
        assert!(err_bad_id.to_string().contains("portfolio"));

        // Closed portfolio in fast poll preserves known trader nickname instead of raw ID
        let closed_snap = client
            .fetch_trader_positions_fast("CLOSED_999", None, Some("玺九爺HBJX"), &HashMap::new())
            .await
            .expect("closed fast poll");
        assert_eq!(closed_snap.status, PortfolioStatus::Closed);
        assert_eq!(closed_snap.nickname, "玺九爺HBJX");

        // Fast poll preserves cached ROI curve & 90D range while refreshing live positions
        let full = client
            .fetch_trader_snapshot("5108371059752839168", "90D", &HashMap::new())
            .await
            .expect("full 90D");
        assert_eq!(full.time_range, "90D");
        assert_eq!(full.roi_curve.len(), 2);

        let fast = client
            .fetch_trader_positions_fast("5108371059752839168", Some(&full), Some("鎏渊"), &HashMap::new())
            .await
            .expect("fast poll");
        assert_eq!(fast.time_range, "90D");
        assert_eq!(fast.roi_curve.len(), 2);
        assert_eq!(fast.positions.len(), 1);
    }

    #[tokio::test]
    async fn test_fetch_trader_snapshot_limits_concurrent_burst_to_avoid_throttle() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let active_c = active.clone();
        let max_active_c = max_active.clone();

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let active_r = active_c.clone();
                let max_r = max_active_c.clone();
                tokio::spawn(async move {
                    let cur = active_r.fetch_add(1, Ordering::SeqCst) + 1;
                    max_r.fetch_max(cur, Ordering::SeqCst);
                    let mut buf = vec![0u8; 8192];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    tokio::time::sleep(Duration::from_millis(60)).await;
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");

                    let body = if cur > 3 {
                        r#"{"code":"11012005","message":"The system is currently busy. Please try again later.","success":false}"#
                    } else if first_line.contains("lead-portfolio/detail?") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"5108371059752839168","nickname":"鎏渊","status":"ACTIVE","marginBalance":"100000.0","positionShow":false},"success":true}"#
                    } else if first_line.contains("lead-portfolio/performance?") {
                        r#"{"code":"000000","data":{"roi":10.0,"pnl":1000.0,"mdd":5.0,"winRate":60.0,"winOrders":3,"totalOrder":5},"success":true}"#
                    } else if first_line.contains("lead-portfolio/chart-data?") {
                        r#"{"code":"000000","data":[],"success":true}"#
                    } else if first_line.contains("lead-portfolio/performance/coin?") {
                        r#"{"code":"000000","data":{"data":[]},"success":true}"#
                    } else if first_line.contains("order-history") {
                        r#"{"code":"000000","data":{"total":1,"list":[{"symbol":"BTCUSDT","side":"BUY","positionSide":"LONG","executedQty":1.0,"avgPrice":90000.0,"totalPnl":0.0,"orderTime":1796000000000,"orderUpdateTime":1796000000000}]},"success":true}"#
                    } else {
                        r#"{"code":"000000","data":{"total":0,"list":[]},"success":true}"#
                    };

                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    active_r.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let snap = client
            .fetch_trader_snapshot("5108371059752839168", "30D", &HashMap::new())
            .await
            .expect("paced snapshot fetch should avoid concurrent burst > 3");
        assert_eq!(snap.nickname, "鎏渊");
        assert!(
            max_active.load(Ordering::SeqCst) <= 3,
            "peak concurrent requests must stay <= 3, got {}",
            max_active.load(Ordering::SeqCst)
        );
    }

    #[test]
    fn test_parse_avatar_url_and_detail_tags_edge_cases() {
        assert_eq!(parse_avatar_url(Some(&json!("javascript:alert(1)"))), None);
        assert_eq!(parse_avatar_url(Some(&json!("ftp://files.example/a.png"))), None);
        assert_eq!(parse_avatar_url(Some(&json!("http://img.example/a.png"))), None);
        assert_eq!(
            parse_avatar_url(Some(&json!("http://public.bnbstatic.com/a.png"))),
            None
        );
        assert_eq!(
            parse_avatar_url(Some(&json!("https://evil-999.file.myqcloud.com/a.png"))),
            None
        );
        assert_eq!(
            parse_avatar_url(Some(&json!(
                "https://public-1306379396.file.myqcloud.com/image/pgc/202508/a.png"
            ))),
            Some("https://public-1306379396.file.myqcloud.com/image/pgc/202508/a.png".to_string())
        );
        assert_eq!(
            parse_avatar_url(Some(&json!(
                "https://public.nftstatic.com/static/nft/res/nft-cex/S3/a.png"
            ))),
            Some("https://public.nftstatic.com/static/nft/res/nft-cex/S3/a.png".to_string())
        );
        assert_eq!(
            parse_avatar_url(Some(&json!(" //public.bnbstatic.com/a.jpg "))),
            Some("https://public.bnbstatic.com/a.jpg".to_string())
        );
        assert_eq!(
            parse_avatar_url(Some(&json!(
                "https://bin.bnbstatic.com/static/content/static-sources/square-default-avatar.png"
            ))),
            None
        );

        let detail = json!({
            "tagItemVos": [
                { "tagLangKeyMessage": "   ", "tagName": "API_KEY_TRADE" },
                { "tagLangKeyMessage": "", "tagName": "" },
                { "tagLangKeyMessage": "  Top Performer  ", "tagName": "Top_Performer" }
            ]
        });
        assert_eq!(
            parse_detail_tags(&detail),
            vec!["API_KEY_TRADE".to_string(), "Top Performer".to_string()]
        );
    }

    #[tokio::test]
    async fn test_query_lobby_normalizes_placeholder_and_protocol_relative_avatar_urls() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let _ = socket.read(&mut buf).await;
                    let body = r#"{"code":"000000","data":{"total":3,"list":[
                        {"leadPortfolioId":"1","nickname":"云沚","avatarUrl":"https://bin.bnbstatic.com/static/content/static-sources/square-default-avatar.png","currentCopyCount":1,"maxCopyCount":10,"roi":10.0,"pnl":100.0,"aum":1000.0,"mdd":5.0,"winRate":50.0},
                        {"leadPortfolioId":"2","nickname":"空格","avatarUrl":"   ","currentCopyCount":1,"maxCopyCount":10,"roi":10.0,"pnl":100.0,"aum":1000.0,"mdd":5.0,"winRate":50.0},
                        {"leadPortfolioId":"3","nickname":"相对协议","avatarUrl":" //public.bnbstatic.com/image/a.jpg ","currentCopyCount":1,"maxCopyCount":10,"roi":10.0,"pnl":100.0,"aum":1000.0,"mdd":5.0,"winRate":50.0}
                    ]},"success":true}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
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
        let client = CopyTradeClient::new(pool);
        let page = client
            .query_lobby(&LobbyQuery {
                page_number: 1,
                page_size: 10,
                time_range: "30D".into(),
                data_type: "PNL".into(),
                nickname: "".into(),
                hide_full: false,
            })
            .await
            .expect("query lobby");

        assert_eq!(page.items.len(), 3);
        assert_eq!(page.items[0].avatar_url, None);
        assert_eq!(page.items[1].avatar_url, None);
        assert_eq!(
            page.items[2].avatar_url.as_deref(),
            Some("https://public.bnbstatic.com/image/a.jpg")
        );
    }

    #[tokio::test]
    async fn test_fetch_trader_snapshot_pipelines_stats_during_pagination_within_concurrency_limit() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let order_page = Arc::new(AtomicUsize::new(0));
        let perf_hits = Arc::new(AtomicUsize::new(0));
        let perf_seen_before_page3 = Arc::new(AtomicUsize::new(0));

        let active_c = active.clone();
        let max_c = max_active.clone();
        let order_page_c = order_page.clone();
        let perf_hits_c = perf_hits.clone();
        let perf_before_p3_c = perf_seen_before_page3.clone();

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let active_r = active_c.clone();
                let max_r = max_c.clone();
                let op_r = order_page_c.clone();
                let ph_r = perf_hits_c.clone();
                let pbp3_r = perf_before_p3_c.clone();
                tokio::spawn(async move {
                    let cur = active_r.fetch_add(1, Ordering::SeqCst) + 1;
                    max_r.fetch_max(cur, Ordering::SeqCst);
                    let mut buf = vec![0u8; 8192];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    tokio::time::sleep(Duration::from_millis(30)).await;

                    let body = if first_line.contains("lead-portfolio/detail?") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"5108371059752839168","nickname":"鎏渊","status":"ACTIVE","marginBalance":"100000.0","positionShow":false},"success":true}"#.to_string()
                    } else if first_line.contains("lead-portfolio/performance?") {
                        ph_r.fetch_add(1, Ordering::SeqCst);
                        r#"{"code":"000000","data":{"roi":10.0,"pnl":1000.0,"mdd":5.0,"winRate":60.0,"winOrders":3,"totalOrder":5},"success":true}"#.to_string()
                    } else if first_line.contains("lead-portfolio/chart-data?") {
                        r#"{"code":"000000","data":[],"success":true}"#.to_string()
                    } else if first_line.contains("lead-portfolio/performance/coin?") {
                        r#"{"code":"000000","data":{"data":[]},"success":true}"#.to_string()
                    } else if first_line.contains("order-history") {
                        let page = op_r.fetch_add(1, Ordering::SeqCst) + 1;
                        if page == 3 {
                            pbp3_r.store(ph_r.load(Ordering::SeqCst), Ordering::SeqCst);
                        }
                        let count = if page <= 2 { 100 } else { 1 };
                        let base_ts = 1_796_000_000_000_i64 - (page as i64) * 1_000_000;
                        let items: Vec<String> = (0..count)
                            .map(|i| {
                                let ts = base_ts - (i as i64) * 1000;
                                format!(
                                    r#"{{"symbol":"BTCUSDT","side":"BUY","positionSide":"LONG","executedQty":0.1,"avgPrice":90000.0,"totalPnl":0.0,"orderTime":{ts},"orderUpdateTime":{ts}}}"#
                                )
                            })
                            .collect();
                        format!(
                            r#"{{"code":"000000","data":{{"total":{count},"list":[{}]}},"success":true}}"#,
                            items.join(",")
                        )
                    } else {
                        r#"{"code":"000000","data":{"total":0,"list":[]},"success":true}"#.to_string()
                    };

                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    active_r.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let snap = client
            .fetch_trader_snapshot("5108371059752839168", "30D", &HashMap::new())
            .await
            .expect("pipelined snapshot fetch");
        assert_eq!(snap.recent_orders.len(), 201);
        assert!(
            max_active.load(Ordering::SeqCst) <= 3,
            "peak concurrent requests must stay <= 3, got {}",
            max_active.load(Ordering::SeqCst)
        );
        assert!(
            perf_seen_before_page3.load(Ordering::SeqCst) >= 1,
            "stats endpoints (performance/chart) should be pipelined with order-history page 2 instead of waiting for all 3 sequential order pages"
        );
    }

    #[tokio::test]
    async fn test_fetch_trader_snapshot_public_pipelines_positions_orders_and_stats_within_concurrency_limit() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let order_page = Arc::new(AtomicUsize::new(0));
        let perf_hits = Arc::new(AtomicUsize::new(0));
        let perf_seen_before_page3 = Arc::new(AtomicUsize::new(0));

        let active_c = active.clone();
        let max_c = max_active.clone();
        let order_page_c = order_page.clone();
        let perf_hits_c = perf_hits.clone();
        let perf_before_p3_c = perf_seen_before_page3.clone();

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let active_r = active_c.clone();
                let max_r = max_c.clone();
                let op_r = order_page_c.clone();
                let ph_r = perf_hits_c.clone();
                let pbp3_r = perf_before_p3_c.clone();
                tokio::spawn(async move {
                    let cur = active_r.fetch_add(1, Ordering::SeqCst) + 1;
                    max_r.fetch_max(cur, Ordering::SeqCst);
                    let mut buf = vec![0u8; 8192];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    tokio::time::sleep(Duration::from_millis(30)).await;

                    let body = if first_line.contains("lead-portfolio/detail?") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"8888888888888888888","nickname":"公开高速","status":"ACTIVE","marginBalance":"100000.0","positionShow":true},"success":true}"#.to_string()
                    } else if first_line.contains("lead-data/positions?") {
                        r#"{"code":"000000","data":[{"symbol":"BTCUSDT","positionAmount":"1.0","entryPrice":"90000.0","markPrice":"91000.0","unrealizedProfit":"1000.0","leverage":10}],"success":true}"#.to_string()
                    } else if first_line.contains("lead-portfolio/performance?") {
                        ph_r.fetch_add(1, Ordering::SeqCst);
                        r#"{"code":"000000","data":{"roi":10.0,"pnl":1000.0,"mdd":5.0,"winRate":60.0,"winOrders":3,"totalOrder":5},"success":true}"#.to_string()
                    } else if first_line.contains("lead-portfolio/chart-data?") {
                        r#"{"code":"000000","data":[],"success":true}"#.to_string()
                    } else if first_line.contains("lead-portfolio/performance/coin?") {
                        r#"{"code":"000000","data":{"data":[]},"success":true}"#.to_string()
                    } else if first_line.contains("order-history") {
                        let page = op_r.fetch_add(1, Ordering::SeqCst) + 1;
                        if page == 3 {
                            pbp3_r.store(ph_r.load(Ordering::SeqCst), Ordering::SeqCst);
                        }
                        let count = if page <= 2 { 100 } else { 1 };
                        let base_ts = 1_796_000_000_000_i64 - (page as i64) * 1_000_000;
                        let items: Vec<String> = (0..count)
                            .map(|i| {
                                let ts = base_ts - (i as i64) * 1000;
                                format!(
                                    r#"{{"symbol":"BTCUSDT","side":"BUY","positionSide":"LONG","executedQty":0.1,"avgPrice":90000.0,"totalPnl":0.0,"orderTime":{ts},"orderUpdateTime":{ts}}}"#
                                )
                            })
                            .collect();
                        format!(
                            r#"{{"code":"000000","data":{{"total":{count},"list":[{}]}},"success":true}}"#,
                            items.join(",")
                        )
                    } else {
                        r#"{"code":"000000","data":{"total":0,"list":[]},"success":true}"#.to_string()
                    };

                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    active_r.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let snap = client
            .fetch_trader_snapshot("8888888888888888888", "30D", &HashMap::new())
            .await
            .expect("pipelined public snapshot fetch");
        assert!(snap.position_show);
        assert_eq!(snap.positions.len(), 1);
        assert_eq!(snap.recent_orders.len(), 201);
        assert!(
            max_active.load(Ordering::SeqCst) <= 3,
            "peak concurrent requests must stay <= 3, got {}",
            max_active.load(Ordering::SeqCst)
        );
        assert!(
            perf_seen_before_page3.load(Ordering::SeqCst) >= 1,
            "position_show=true must pipeline performance/chart stats during order pagination instead of waiting for all 3 sequential order pages"
        );
    }

    #[tokio::test]
    async fn test_fetch_trader_range_stats_errors_on_partial_or_nonzero_bapi_response() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let body = if first_line.contains("lead-portfolio/performance?") {
                        r#"{"code":"500001","message":"performance temporarily unavailable","success":false}"#
                    } else if first_line.contains("lead-portfolio/chart-data?") {
                        r#"{"code":"000000","data":[{"dateTime":1796000000000,"value":10.0}],"success":true}"#
                    } else {
                        r#"{"code":"000000","data":{"data":[{"asset":"BTC","volume":100.0}]},"success":true}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let err = client
            .fetch_trader_range_stats("5108371059752839168", "7D")
            .await
            .expect_err("partial non-zero code on performance must return Err, not zero out KPIs");
        assert!(err.to_string().contains("500001"));
    }

    #[tokio::test]
    async fn test_fast_poll_preserves_cached_paginated_orders_and_timeline() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        let now_ms = current_epoch_ms();

        // 250 historical fills spaced 10 minutes apart (well inside 60d, > 5m merge window -> 250 timeline nodes)
        let mut base_fills: Vec<Value> = (0..250)
            .map(|idx| {
                let ts = now_ms - 600_000 - (idx as i64) * 600_000;
                json!({
                    "symbol": "BTCUSDT",
                    "side": if idx % 2 == 0 { "BUY" } else { "SELL" },
                    "positionSide": "LONG",
                    "executedQty": 1.0,
                    "avgPrice": 90000.0 + (idx as f64),
                    "totalPnl": if idx % 2 == 1 { 50.0 } else { 0.0 },
                    "orderTime": ts,
                    "orderUpdateTime": ts
                })
            })
            .collect();
        // Add an extra fill sharing idx 97's timestamp: both are inside page 1 on initial full fetch,
        // then when 2 new fills arrive, one stays on page 1 and the other crosses into cached tail.
        let boundary_ts = now_ms - 600_000 - 97 * 600_000;
        base_fills.insert(
            98,
            json!({
                "symbol": "ETHUSDT",
                "side": "BUY",
                "positionSide": "LONG",
                "executedQty": 2.0,
                "avgPrice": 3200.0,
                "totalPnl": 0.0,
                "orderTime": boundary_ts,
                "orderUpdateTime": boundary_ts
            }),
        );

        let include_new_fills = Arc::new(AtomicBool::new(false));
        let order_history_calls = Arc::new(AtomicUsize::new(0));
        let fills_arc = Arc::new(base_fills);
        let include_c = include_new_fills.clone();
        let calls_c = order_history_calls.clone();

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let fills = fills_arc.clone();
                let inc = include_c.clone();
                let calls = calls_c.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 4096];
                    let header_end = loop {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break None;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break Some(pos + 4);
                        }
                    };
                    let Some(hdr_end) = header_end else {
                        return;
                    };
                    let hdr_str = String::from_utf8_lossy(&raw[..hdr_end]).to_string();
                    let content_len = hdr_str
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    while raw.len() < hdr_end + content_len {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&buf[..n]);
                    }
                    let first_line = hdr_str.lines().next().unwrap_or("");
                    let body_bytes = &raw[hdr_end..raw.len().min(hdr_end + content_len)];

                    let resp_body = if first_line.contains("lead-portfolio/detail?") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"7777777777777777777","nickname":"小杰瑞jerry","status":"ACTIVE","marginBalance":"500000.0","positionShow":false},"success":true}"#.to_string()
                    } else if first_line.contains("lead-portfolio/performance?") {
                        r#"{"code":"000000","data":{"roi":45.0,"pnl":12000.0,"mdd":8.0,"winRate":70.0,"winOrders":10,"totalOrder":14},"success":true}"#.to_string()
                    } else if first_line.contains("lead-portfolio/chart-data?") {
                        r#"{"code":"000000","data":[],"success":true}"#.to_string()
                    } else if first_line.contains("lead-portfolio/performance/coin?") {
                        r#"{"code":"000000","data":{"data":[]},"success":true}"#.to_string()
                    } else if first_line.contains("order-history") {
                        calls.fetch_add(1, Ordering::SeqCst);
                        let req_json: Value = serde_json::from_slice(body_bytes).unwrap_or(Value::Null);
                        let start_t = req_json.get("startTime").and_then(|v| v.as_i64()).unwrap_or(0);
                        let end_t = req_json.get("endTime").and_then(|v| v.as_i64()).unwrap_or(i64::MAX);
                        let page_sz = req_json.get("pageSize").and_then(|v| v.as_u64()).unwrap_or(100) as usize;

                        let mut all: Vec<Value> = Vec::new();
                        if inc.load(Ordering::SeqCst) {
                            all.push(json!({
                                "symbol": "SOLUSDT",
                                "side": "BUY",
                                "positionSide": "LONG",
                                "executedQty": 10.0,
                                "avgPrice": 180.0,
                                "totalPnl": 0.0,
                                "orderTime": now_ms - 60_000,
                                "orderUpdateTime": now_ms - 60_000
                            }));
                            all.push(json!({
                                "symbol": "BTCUSDT",
                                "side": "BUY",
                                "positionSide": "LONG",
                                "executedQty": 1.5,
                                "avgPrice": 91000.0,
                                "totalPnl": 0.0,
                                "orderTime": now_ms - 120_000,
                                "orderUpdateTime": now_ms - 120_000
                            }));
                        }
                        all.extend(fills.iter().cloned());
                        let page: Vec<Value> = all
                            .into_iter()
                            .filter(|item| {
                                let t = item.get("orderUpdateTime").and_then(|v| v.as_i64()).unwrap_or(0);
                                t >= start_t && t <= end_t
                            })
                            .take(page_sz)
                            .collect();
                        json!({"code": "000000", "data": {"total": page.len(), "list": page}, "success": true}).to_string()
                    } else {
                        r#"{"code":"000000","data":{"total":0,"list":[]},"success":true}"#.to_string()
                    };

                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);

        let full = client
            .fetch_trader_snapshot("7777777777777777777", "30D", &HashMap::new())
            .await
            .expect("full snapshot");
        assert_eq!(full.recent_orders.len(), 251);
        assert_eq!(full.timeline.len(), 251);

        // Simulate 2 new fills arriving before the next 1-page fast poll
        include_new_fills.store(true, Ordering::SeqCst);
        order_history_calls.store(0, Ordering::SeqCst);

        let fast = client
            .fetch_trader_positions_fast(
                "7777777777777777777",
                Some(&full),
                Some("小杰瑞jerry"),
                &HashMap::new(),
            )
            .await
            .expect("fast poll");

        assert_eq!(
            order_history_calls.load(Ordering::SeqCst),
            1,
            "fast poll must only issue 1 order-history request"
        );
        assert_eq!(
            fast.recent_orders.len(),
            253,
            "fast poll must merge new fills with cached pages instead of truncating to 100"
        );
        assert_eq!(
            fast.timeline.len(),
            253,
            "fast poll must preserve full timeline instead of collapsing from 251 to 100"
        );
        assert!(
            fast.positions.iter().any(|p| p.symbol == "SOLUSDT"),
            "newly arrived fill in fast poll must be reflected in penetrated positions"
        );
    }

    #[test]
    fn test_merge_fast_orders_with_cached_edge_cases() {
        let make_fill = |sym: &str, ts: i64| RawOrderFill {
            symbol: sym.to_string(),
            side: "BUY".to_string(),
            position_side: "LONG".to_string(),
            executed_qty: 1.0,
            avg_price: 100.0,
            total_pnl: 0.0,
            order_time_ms: ts,
            order_update_time_ms: ts,
        };

        let start_ms = 1_000_000;

        // 1) When page 1 has < 100 fills, return latest_orders as-is (do not resurrect aged-out orders)
        let short_latest: Vec<RawOrderFill> = (0..40)
            .map(|i| make_fill("BTCUSDT", start_ms + 500_000 - i * 1000))
            .collect();
        let old_cached: Vec<RawOrderFill> = (0..200)
            .map(|i| make_fill("BTCUSDT", start_ms + 500_000 - i * 1000))
            .collect();
        let merged_short = merge_fast_orders_with_cached(
            short_latest,
            Some(&old_cached),
            start_ms,
            MAX_RETAINED_ORDERS,
        );
        assert_eq!(merged_short.len(), 40);

        // 2) Full 300 cached + 5 new fills on page 1 -> capped at 300 newest without duplicates,
        //    and expired (< start_ms) cached fills are pruned
        let cached_300: Vec<RawOrderFill> = (0..300)
            .map(|i| {
                let ts = if i >= 298 {
                    start_ms - (i - 297) * 1000
                } else {
                    start_ms + 1_000_000 - i * 1000
                };
                make_fill("ETHUSDT", ts)
            })
            .collect();
        let mut latest_100: Vec<RawOrderFill> = (1..=5)
            .rev()
            .map(|k| make_fill("ETHUSDT", start_ms + 1_000_000 + k * 1000))
            .collect();
        latest_100.extend(cached_300.iter().take(95).cloned());
        assert_eq!(latest_100.len(), 100);

        let merged_cap = merge_fast_orders_with_cached(
            latest_100,
            Some(&cached_300),
            start_ms,
            MAX_RETAINED_ORDERS,
        );
        assert_eq!(merged_cap.len(), 300);
        assert_eq!(merged_cap[0].order_update_time_ms, start_ms + 1_005_000);
        assert_eq!(
            merged_cap.last().unwrap().order_update_time_ms,
            start_ms + 1_000_000 - 294 * 1000
        );

        // 3) Duplicate identical fills spanning page-1 boundary preserve exact multiplicity
        let dup_fill = make_fill("SOLUSDT", start_ms + 50_000);
        let mut cached_dup: Vec<RawOrderFill> = (0..99)
            .map(|i| make_fill("SOLUSDT", start_ms + 200_000 - i * 1000))
            .collect();
        cached_dup.push(dup_fill.clone());
        cached_dup.push(dup_fill.clone());
        let latest_dup: Vec<RawOrderFill> = cached_dup.iter().take(100).cloned().collect();
        let merged_dup = merge_fast_orders_with_cached(
            latest_dup,
            Some(&cached_dup),
            start_ms,
            MAX_RETAINED_ORDERS,
        );
        assert_eq!(merged_dup.len(), 101);
        assert_eq!(
            merged_dup
                .iter()
                .filter(|f| f.symbol == "SOLUSDT" && f.order_update_time_ms == start_ms + 50_000)
                .count(),
            2
        );

        // 4) Unsorted latest_orders across seam is sorted descending before truncation
        let mut unsorted_latest: Vec<RawOrderFill> = (0..99)
            .map(|i| make_fill("BTCUSDT", start_ms + 500_000 - i * 1000))
            .collect();
        unsorted_latest.push(make_fill("BTCUSDT", start_ms + 900_000));
        let older_tail: Vec<RawOrderFill> = (0..201)
            .map(|i| make_fill("BTCUSDT", start_ms + 300_000 - i * 1000))
            .collect();
        let merged_sorted = merge_fast_orders_with_cached(
            unsorted_latest,
            Some(&older_tail),
            start_ms,
            MAX_RETAINED_ORDERS,
        );
        assert_eq!(merged_sorted.len(), 300);
        assert_eq!(merged_sorted[0].order_update_time_ms, start_ms + 900_000);
        assert!(merged_sorted
            .windows(2)
            .all(|w| w[0].order_update_time_ms >= w[1].order_update_time_ms));
    }

    #[tokio::test]
    async fn test_query_lobby_errors_on_nonzero_bapi_code_and_parses_cards() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let call_num = Arc::new(AtomicUsize::new(0));
        let call_num_c = call_num.clone();

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let seq = call_num_c.fetch_add(1, Ordering::SeqCst) + 1;
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let _ = socket.read(&mut buf).await;
                    let body = if seq == 1 {
                        r#"{"code":"500001","message":"lobby temporarily unavailable","success":false}"#
                    } else if seq == 2 {
                        r#"{"code":"000000","data":null,"success":true}"#
                    } else {
                        r#"{"code":"000000","data":{"total":1,"list":[{"leadPortfolioId":"5108371059752839168","nickname":"鎏渊","currentCopyCount":599,"maxCopyCount":600,"roi":188.5,"pnl":250000.0,"aum":1200000.0,"mdd":12.4,"winRate":68.0,"sharpRatio":2.1,"tradFiTag":"Tradfi","chartItems":[{"dateTime":1796000000000,"value":10.0},{"dateTime":1796086400000,"value":18.5}]}]},"success":true}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let query = LobbyQuery {
            page_number: 1,
            page_size: 20,
            time_range: "30D".into(),
            data_type: "PNL".into(),
            nickname: "".into(),
            hide_full: false,
        };

        let err = client
            .query_lobby(&query)
            .await
            .expect_err("non-zero business code on query-list must return Err, not empty LobbyPage");
        assert!(err.to_string().contains("500001"));

        let err_null = client
            .query_lobby(&query)
            .await
            .expect_err("missing data.list array must return Err, not empty LobbyPage");
        assert!(err_null.to_string().contains("data.list"));

        let page = client.query_lobby(&query).await.expect("valid lobby page");
        assert_eq!(page.total, 1);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].nickname, "鎏渊");
    }

    #[tokio::test]
    #[ignore = "hits live Binance copy-trading endpoints; run manually for real surface verification"]
    async fn test_live_binance_copy_trader_snapshot_3_rounds() {
        let urls: Vec<String> = crate::DEFAULT_BAPI_ENDPOINTS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let pool = Arc::new(
            EndpointPool::new(
                urls,
                ProxyMode::DirectFirstAuto,
                std::time::Duration::from_secs(6),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool.clone());
        let page = client
            .query_lobby(&LobbyQuery {
                page_number: 1,
                page_size: 3,
                time_range: "30D".into(),
                data_type: "PNL".into(),
                nickname: "".into(),
                hide_full: false,
            })
            .await
            .expect("live query_lobby");
        assert!(!page.items.is_empty(), "lobby must return lead traders");

        let pid = &page.items[0].portfolio_id;
        for round in 1..=3 {
            let t0 = std::time::Instant::now();
            let snap = client
                .fetch_trader_snapshot(pid, "30D", &HashMap::new())
                .await
                .unwrap_or_else(|e| panic!("round {round} failed for {pid}: {e}"));
            assert!(!snap.nickname.is_empty());
            println!(
                "round {round} ok ({}, {}ms, positions={}, timeline={})",
                snap.nickname,
                t0.elapsed().as_millis(),
                snap.positions.len(),
                snap.timeline.len()
            );
        }
    }

    #[test]
    fn test_parse_public_positions_uses_uppercase_marks_and_shared_default_roe_leverage() {
        assert_eq!(bcm_core::default_roe_leverage(None), 10.0);
        let payload = serde_json::json!({
            "data": [{
                "symbol": "ethusdt",
                "positionSide": "LONG",
                "positionAmount": "2.0",
                "entryPrice": "3000.0",
                "markPrice": "0",
                "unrealizedProfit": "200.0",
                "leverage": null
            }]
        });
        let mut marks = HashMap::new();
        marks.insert("ETHUSDT".to_string(), 3100.0);
        let parsed = CopyTradeClient::parse_public_positions(Some(&payload), &marks)
            .expect("valid positions array");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].symbol, "ETHUSDT");
        assert!((parsed[0].mark_price - 3100.0).abs() < 1e-6);
        // Initial margin at entry = (2 * 3000) / 10 = 600; PnL = 200 -> ROE = 33.3333%
        assert!((parsed[0].roe_pct - (200.0 / 600.0 * 100.0)).abs() < 1e-3);
    }

    #[test]
    fn test_issue_428_parse_public_positions_entry_zero_preserves_pnl() {
        let payload = serde_json::json!({
            "data": [{
                "symbol": "BTCUSDT",
                "positionSide": "LONG",
                "positionAmount": "1.5",
                "entryPrice": "0",
                "markPrice": "90000.0",
                "unrealizedProfit": "123.45",
                "leverage": 10
            }]
        });
        let mut marks = HashMap::new();
        marks.insert("BTCUSDT".to_string(), 90100.0);
        let parsed = CopyTradeClient::parse_public_positions(Some(&payload), &marks)
            .expect("valid positions array");
        assert_eq!(parsed.len(), 1);
        assert!(
            (parsed[0].unrealized_pnl - 123.45).abs() < 1e-6,
            "missing/zero entry_price must preserve authoritative unrealizedProfit instead of qty*mark, got {}",
            parsed[0].unrealized_pnl
        );
    }

    #[tokio::test]
    async fn test_fetch_trader_snapshot_propagates_sub_endpoint_error_instead_of_zeroing_stats() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let body = if first_line.contains("lead-portfolio/detail?") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"5108371059752839168","nickname":"鎏渊","status":"ACTIVE","marginBalance":"100000.0","positionShow":false},"success":true}"#
                    } else if first_line.contains("lead-portfolio/performance?") {
                        r#"{"code":"500001","message":"performance unavailable","success":false}"#
                    } else if first_line.contains("lead-portfolio/chart-data?") {
                        r#"{"code":"000000","data":[],"success":true}"#
                    } else if first_line.contains("lead-portfolio/performance/coin?") {
                        r#"{"code":"000000","data":{"data":[]},"success":true}"#
                    } else {
                        r#"{"code":"000000","data":{"total":0,"list":[]},"success":true}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let err = client
            .fetch_trader_snapshot("5108371059752839168", "30D", &HashMap::new())
            .await
            .expect_err("performance sub-endpoint failure in fetch_trader_snapshot must return Err, not 0.0 stats");
        assert!(err.to_string().contains("500001"), "unexpected error: {err}");
    }

    #[test]
    fn test_copy_api_models_deserialize_legacy_partial_json_with_defaults() {
        let legacy_lobby = r#"{"total":1,"items":[{"portfolio_id":"p1","nickname":"旧版带单员"}]}"#;
        let page: LobbyPage =
            serde_json::from_str(legacy_lobby).expect("legacy LobbyPage must deserialize");
        assert_eq!(page.total, 1);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].portfolio_id, "p1");
        assert!(page.items[0].sparkline.is_empty());

        let legacy_snap = r#"{"portfolio_id":"p1","nickname":"旧版带单员","positions":[{"symbol":"BTCUSDT"}]}"#;
        let snap: TraderFullSnapshot =
            serde_json::from_str(legacy_snap).expect("legacy TraderFullSnapshot must deserialize");
        assert_eq!(snap.portfolio_id, "p1");
        assert_eq!(snap.time_range, "30D");
        assert_eq!(snap.positions.len(), 1);
        assert_eq!(snap.positions[0].symbol, "BTCUSDT");
        assert!(snap.timeline.is_empty());
    }

    #[tokio::test]
    async fn test_fetch_orders_page_advances_cursor_by_order_update_time_without_skipping_old_limit_orders() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let now_ms = current_epoch_ms();
        let ten_days_ago_ms = now_ms - 10 * 86_400_000;

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 4096];
                    let header_end = loop {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break None;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break Some(pos + 4);
                        }
                    };
                    let Some(hdr_end) = header_end else {
                        return;
                    };
                    let hdr_str = String::from_utf8_lossy(&raw[..hdr_end]).to_string();
                    let content_len = hdr_str
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    while raw.len() < hdr_end + content_len {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&buf[..n]);
                    }
                    let first_line = hdr_str.lines().next().unwrap_or("").to_string();
                    let req_body = String::from_utf8_lossy(&raw[hdr_end..]).to_string();

                    let body = if first_line.contains("lead-portfolio/detail?") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"5108371059752839168","nickname":"限价单测试","status":"ACTIVE","marginBalance":"100000.0","positionShow":false},"success":true}"#.to_string()
                    } else if first_line.contains("lead-portfolio/performance?") {
                        r#"{"code":"000000","data":{"roi":10.0,"pnl":1000.0,"mdd":5.0,"winRate":60.0,"winOrders":3,"totalOrder":5},"success":true}"#.to_string()
                    } else if first_line.contains("lead-portfolio/chart-data?") {
                        r#"{"code":"000000","data":[],"success":true}"#.to_string()
                    } else if first_line.contains("lead-portfolio/performance/coin?") {
                        r#"{"code":"000000","data":{"data":[]},"success":true}"#.to_string()
                    } else if first_line.contains("order-history") {
                        let end_time = serde_json::from_str::<Value>(&req_body)
                            .ok()
                            .and_then(|v| v.get("endTime").and_then(|t| t.as_i64()))
                            .unwrap_or(i64::MAX);
                        // Page 1 has 100 recent fills (newest at now_ms - 1_000, oldest at now_ms - 100_000),
                        // including one limit order placed 10 days ago that filled at now_ms - 50_000!
                        let mut all_orders: Vec<Value> = (0..100)
                            .map(|idx| {
                                let update_ts = now_ms - 1_000 - (idx as i64) * 1_000;
                                let order_ts = if idx == 49 { ten_days_ago_ms } else { update_ts };
                                json!({
                                    "symbol": "BTCUSDT",
                                    "side": "BUY",
                                    "positionSide": "LONG",
                                    "executedQty": 0.1,
                                    "avgPrice": 90000.0 + (idx as f64),
                                    "totalPnl": 0.0,
                                    "orderTime": order_ts,
                                    "orderUpdateTime": update_ts
                                })
                            })
                            .collect();
                        // Page 2 has an order at now_ms - 200_000 (which must NOT be skipped by 10-day-old orderTime!)
                        // plus a boundary fill sharing now_ms - 100_000 to verify dedup.
                        all_orders.push(json!({
                            "symbol": "SOLUSDT",
                            "side": "BUY",
                            "positionSide": "LONG",
                            "executedQty": 5.0,
                            "avgPrice": 180.0,
                            "totalPnl": 0.0,
                            "orderTime": now_ms - 200_000,
                            "orderUpdateTime": now_ms - 200_000
                        }));
                        let filtered: Vec<Value> = all_orders
                            .into_iter()
                            .filter(|item| {
                                item.get("orderUpdateTime").and_then(|v| v.as_i64()).unwrap_or(0)
                                    <= end_time
                            })
                            .take(ORDER_HISTORY_PAGE_SIZE)
                            .collect();
                        json!({
                            "code": "000000",
                            "data": { "total": filtered.len(), "list": filtered },
                            "success": true
                        })
                        .to_string()
                    } else {
                        r#"{"code":"000000","data":{"total":0,"list":[]},"success":true}"#.to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let snap = client
            .fetch_trader_snapshot("5108371059752839168", "30D", &HashMap::new())
            .await
            .expect("snapshot fetch");
        assert!(
            snap.recent_orders.iter().any(|o| o.symbol == "SOLUSDT"),
            "old limit order's orderTime must NOT cause page 2 order (SOLUSDT) to be skipped! got {} orders",
            snap.recent_orders.len()
        );
        assert_eq!(
            snap.recent_orders.len(),
            101,
            "boundary deduplication must keep exactly 101 unique fills"
        );
    }

    #[tokio::test]
    async fn test_fetch_trader_positions_fast_bridges_burst_beyond_100_orders_with_cache() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let now_ms = current_epoch_ms();

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 4096];
                    let header_end = loop {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break None;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break Some(pos + 4);
                        }
                    };
                    let Some(hdr_end) = header_end else {
                        return;
                    };
                    let hdr_str = String::from_utf8_lossy(&raw[..hdr_end]).to_string();
                    let content_len = hdr_str
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    while raw.len() < hdr_end + content_len {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&buf[..n]);
                    }
                    let first_line = hdr_str.lines().next().unwrap_or("").to_string();
                    let req_body = String::from_utf8_lossy(&raw[hdr_end..]).to_string();

                    let body = if first_line.contains("lead-portfolio/detail?") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"5108371059752839168","nickname":"高频突发","status":"ACTIVE","marginBalance":"100000.0","positionShow":false},"success":true}"#.to_string()
                    } else if first_line.contains("order-history") {
                        let end_time = serde_json::from_str::<Value>(&req_body)
                            .ok()
                            .and_then(|v| v.get("endTime").and_then(|t| t.as_i64()))
                            .unwrap_or(i64::MAX);
                        // 145 new fills above cached_newest (now_ms - 200_000), plus 10 older fills
                        let all_orders: Vec<Value> = (0..155)
                            .map(|idx| {
                                let ts = now_ms - 1_000 - (idx as i64) * 1_000;
                                json!({
                                    "symbol": "BTCUSDT",
                                    "side": "BUY",
                                    "positionSide": "LONG",
                                    "executedQty": 0.01,
                                    "avgPrice": 90000.0 + (idx as f64),
                                    "totalPnl": 0.0,
                                    "orderTime": ts,
                                    "orderUpdateTime": ts
                                })
                            })
                            .collect();
                        let filtered: Vec<Value> = all_orders
                            .into_iter()
                            .filter(|item| {
                                item.get("orderUpdateTime").and_then(|v| v.as_i64()).unwrap_or(0)
                                    <= end_time
                            })
                            .take(ORDER_HISTORY_PAGE_SIZE)
                            .collect();
                        json!({
                            "code": "000000",
                            "data": { "total": filtered.len(), "list": filtered },
                            "success": true
                        })
                        .to_string()
                    } else {
                        r#"{"code":"000000","data":{"total":0,"list":[]},"success":true}"#.to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);

        let cached_orders: Vec<RawOrderFill> = (145..165)
            .map(|idx| {
                let ts = now_ms - 1_000 - (idx as i64) * 1_000;
                RawOrderFill {
                    symbol: "BTCUSDT".into(),
                    side: "BUY".into(),
                    position_side: "LONG".into(),
                    executed_qty: 0.01,
                    avg_price: 90000.0 + (idx as f64),
                    total_pnl: 0.0,
                    order_time_ms: ts,
                    order_update_time_ms: ts,
                }
            })
            .collect();
        let cached = TraderFullSnapshot {
            portfolio_id: "5108371059752839168".into(),
            time_range: "30D".into(),
            recent_orders: cached_orders,
            ..Default::default()
        };

        let snap = client
            .fetch_trader_positions_fast(
                "5108371059752839168",
                Some(&cached),
                None,
                &HashMap::new(),
            )
            .await
            .expect("fast poll");

        assert_eq!(
            snap.recent_orders.len(),
            165,
            "fast poll burst >100 orders must bridge page 2 with cache without dropping orders 101..145"
        );
        assert!(
            snap.recent_orders
                .iter()
                .any(|o| (o.avg_price - 90120.0).abs() < 1e-6),
            "order idx 120 in burst gap must be retained"
        );
    }

    #[tokio::test]
    async fn test_fetch_trader_snapshot_paginates_position_history_beyond_50() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let now_ms = current_epoch_ms();

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 4096];
                    let header_end = loop {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break None;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break Some(pos + 4);
                        }
                    };
                    let Some(hdr_end) = header_end else {
                        return;
                    };
                    let hdr_str = String::from_utf8_lossy(&raw[..hdr_end]).to_string();
                    let content_len = hdr_str
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    while raw.len() < hdr_end + content_len {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&buf[..n]);
                    }
                    let first_line = hdr_str.lines().next().unwrap_or("").to_string();
                    let req_body = String::from_utf8_lossy(&raw[hdr_end..]).to_string();

                    let body = if first_line.contains("lead-portfolio/detail?") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"5108371059752839168","nickname":"多页仓位","status":"ACTIVE","marginBalance":"100000.0","positionShow":false},"success":true}"#.to_string()
                    } else if first_line.contains("lead-portfolio/performance?") {
                        r#"{"code":"000000","data":{"roi":10.0,"pnl":1000.0,"mdd":5.0,"winRate":60.0,"winOrders":3,"totalOrder":5},"success":true}"#.to_string()
                    } else if first_line.contains("lead-portfolio/chart-data?") {
                        r#"{"code":"000000","data":[],"success":true}"#.to_string()
                    } else if first_line.contains("lead-portfolio/performance/coin?") {
                        r#"{"code":"000000","data":{"data":[]},"success":true}"#.to_string()
                    } else if first_line.contains("position-history") {
                        let page_num = serde_json::from_str::<Value>(&req_body)
                            .ok()
                            .and_then(|v| v.get("pageNumber").and_then(|p| p.as_u64()))
                            .unwrap_or(1);
                        let (start_idx, end_idx) = match page_num {
                            1 => (0usize, 50usize),
                            2 => (50usize, 65usize),
                            _ => (0usize, 0usize),
                        };
                        let items: Vec<Value> = (start_idx..end_idx)
                            .map(|i| {
                                let open_ts = now_ms - (i as i64 + 1) * 10_000;
                                json!({
                                    "symbol": "ETHUSDT",
                                    "side": "Long",
                                    "status": "Closed",
                                    "opened": open_ts,
                                    "closed": open_ts + 5_000,
                                    "avgCost": 3000.0,
                                    "avgClosePrice": 3010.0,
                                    "closingPnl": 10.0,
                                    "maxOpenInterest": 1.0,
                                    "closedVolume": 1.0,
                                    "leverage": 10,
                                    "updateTime": open_ts + 5_000
                                })
                            })
                            .collect();
                        json!({
                            "code": "000000",
                            "data": { "total": 65, "list": items },
                            "success": true
                        })
                        .to_string()
                    } else {
                        r#"{"code":"000000","data":{"total":0,"list":[]},"success":true}"#.to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let snap = client
            .fetch_trader_snapshot("5108371059752839168", "30D", &HashMap::new())
            .await
            .expect("snapshot fetch");
        assert_eq!(
            snap.position_history.len(),
            65,
            "position-history must paginate past 50 items"
        );
    }

    #[tokio::test]
    async fn test_fetch_orders_page_same_ms_boundary_preserves_all_fills() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let now_ms = current_epoch_ms();
        let boundary_ts = now_ms - 50_000;

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 4096];
                    let header_end = loop {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break None;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break Some(pos + 4);
                        }
                    };
                    let Some(hdr_end) = header_end else {
                        return;
                    };
                    let hdr_str = String::from_utf8_lossy(&raw[..hdr_end]).to_string();
                    let content_len = hdr_str
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    while raw.len() < hdr_end + content_len {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&buf[..n]);
                    }
                    let first_line = hdr_str.lines().next().unwrap_or("").to_string();
                    let req_body = String::from_utf8_lossy(&raw[hdr_end..]).to_string();

                    let body = if first_line.contains("order-history") {
                        let end_time = serde_json::from_str::<Value>(&req_body)
                            .ok()
                            .and_then(|v| v.get("endTime").and_then(|t| t.as_i64()))
                            .unwrap_or(i64::MAX);
                        let mut all_orders: Vec<Value> = (0..96)
                            .map(|idx| {
                                let ts = now_ms - 1_000 - (idx as i64) * 100;
                                json!({
                                    "symbol": "BTCUSDT",
                                    "side": "BUY",
                                    "positionSide": "LONG",
                                    "executedQty": 0.01,
                                    "avgPrice": 90000.0 + (idx as f64),
                                    "totalPnl": 0.0,
                                    "orderTime": ts,
                                    "orderUpdateTime": ts
                                })
                            })
                            .collect();
                        // 8 fills sharing the exact same boundary_ts (4 on page 1, 4 on page 2)
                        for sub in 0..8 {
                            all_orders.push(json!({
                                "symbol": "ETHUSDT",
                                "side": "BUY",
                                "positionSide": "LONG",
                                "executedQty": 0.1 + (sub as f64) * 0.01,
                                "avgPrice": 3000.0 + (sub as f64),
                                "totalPnl": 0.0,
                                "orderTime": boundary_ts,
                                "orderUpdateTime": boundary_ts
                            }));
                        }
                        let filtered: Vec<Value> = all_orders
                            .into_iter()
                            .filter(|item| {
                                item.get("orderUpdateTime").and_then(|v| v.as_i64()).unwrap_or(0)
                                    <= end_time
                            })
                            .take(ORDER_HISTORY_PAGE_SIZE)
                            .collect();
                        json!({
                            "code": "000000",
                            "data": { "total": filtered.len(), "list": filtered },
                            "success": true
                        })
                        .to_string()
                    } else {
                        r#"{"code":"000000","data":{"total":0,"list":[]},"success":true}"#.to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let (p1, c2) = client
            .fetch_orders_page("5108371059752839168", now_ms - 86_400_000, now_ms + 60_000)
            .await
            .expect("p1");
        assert_eq!(c2, Some(boundary_ts));
        let (p2, _) = client
            .fetch_orders_page("5108371059752839168", now_ms - 86_400_000, c2.unwrap())
            .await
            .expect("p2");
        let mut combined = p1;
        CopyTradeClient::extend_orders_dedup(&mut combined, p2);
        let eth_at_boundary = combined
            .iter()
            .filter(|o| o.symbol == "ETHUSDT" && o.order_update_time_ms == boundary_ts)
            .count();
        assert_eq!(
            eth_at_boundary, 8,
            "same-millisecond fills spanning page 1 and page 2 must all be preserved"
        );
    }

    #[tokio::test]
    async fn test_code_000000_null_data_returns_invalid_payload_not_empty_positions() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let body = if first_line.contains("lead-portfolio/detail?portfolioId=NULL_POS") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"NULL_POS","nickname":"异常空仓测试","status":"ACTIVE","marginBalance":"50000.0","positionShow":true},"success":true}"#
                    } else if first_line.contains("lead-portfolio/detail?portfolioId=NULL_ORD") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"NULL_ORD","nickname":"异常空单测试","status":"ACTIVE","marginBalance":"50000.0","positionShow":false},"success":true}"#
                    } else if first_line.contains("lead-data/positions?portfolioId=NULL_POS") {
                        r#"{"code":"000000","data":null,"success":true}"#
                    } else if first_line.contains("order-history") {
                        r#"{"code":"000000","data":{"total":0,"list":null},"success":true}"#
                    } else if first_line.contains("position-history") {
                        r#"{"code":"000000","data":{"total":0,"list":[]},"success":true}"#
                    } else if first_line.contains("lead-portfolio/performance?") {
                        r#"{"code":"000000","data":{"roi":1.0,"pnl":10.0,"mdd":1.0,"winRate":50.0,"winOrders":1,"totalOrder":2},"success":true}"#
                    } else if first_line.contains("lead-portfolio/chart-data?") {
                        r#"{"code":"000000","data":[],"success":true}"#
                    } else if first_line.contains("lead-portfolio/performance/coin?") {
                        r#"{"code":"000000","data":{"data":[]},"success":true}"#
                    } else {
                        r#"{"code":"000000","data":null,"success":true}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);

        let err_pos = client
            .fetch_trader_snapshot("NULL_POS", "30D", &HashMap::new())
            .await
            .expect_err("data: null on lead-data/positions must return InvalidPayload, not empty vec");
        assert!(
            matches!(err_pos, BinanceNetError::InvalidPayload(_)),
            "expected InvalidPayload for null positions data, got {err_pos:?}"
        );

        let err_ord = client
            .fetch_trader_snapshot("NULL_ORD", "30D", &HashMap::new())
            .await
            .expect_err("data.list: null on order-history must return InvalidPayload, not empty vec");
        assert!(
            matches!(err_ord, BinanceNetError::InvalidPayload(_)),
            "expected InvalidPayload for null order list, got {err_ord:?}"
        );
    }

    #[tokio::test]
    async fn test_snapshot_timestamps_reflect_collection_start_not_completion() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    if first_line.contains("portfolioId=SLOW_REQ") {
                        tokio::time::sleep(Duration::from_millis(120)).await;
                    }
                    let body = if first_line.contains("lead-portfolio/detail?") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"p1","nickname":"t","status":"ACTIVE","marginBalance":"50000.0","positionShow":true},"success":true}"#
                    } else if first_line.contains("lead-data/positions?") {
                        r#"{"code":"000000","data":[],"success":true}"#
                    } else {
                        r#"{"code":"000000","data":{"total":0,"list":[]},"success":true}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);

        let marks = HashMap::new();
        let slow_fut = client.fetch_trader_positions_fast("SLOW_REQ", None, None, &marks);
        let fast_fut = async {
            tokio::time::sleep(Duration::from_millis(25)).await;
            client
                .fetch_trader_positions_fast("FAST_REQ", None, None, &marks)
                .await
        };
        let (slow_res, fast_res) = tokio::join!(slow_fut, fast_fut);
        let slow = slow_res.expect("slow ok");
        let fast = fast_res.expect("fast ok");
        assert!(
            slow.fetched_at_ms < fast.fetched_at_ms,
            "earlier slow request ({}) must have smaller fetched_at_ms than later fast request ({})",
            slow.fetched_at_ms,
            fast.fetched_at_ms
        );
        assert_eq!(slow.positions_fetched_at_ms, Some(slow.fetched_at_ms));
        assert_eq!(fast.positions_fetched_at_ms, Some(fast.fetched_at_ms));
    }

    #[tokio::test]
    async fn test_issue_516_position_history_drift_fast_pages_same_ms_cursor_and_position_show_flip() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let now_ms = current_epoch_ms();
        let pos_hist_page1_served = Arc::new(AtomicBool::new(false));
        let pos_hist_page1_flag = pos_hist_page1_served.clone();
        let scenario = Arc::new(AtomicUsize::new(0));
        let scenario_srv = scenario.clone();

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let p1_flag = pos_hist_page1_flag.clone();
                let sc_flag = scenario_srv.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 4096];
                    let header_end = loop {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break None;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break Some(pos + 4);
                        }
                    };
                    let Some(hdr_end) = header_end else {
                        return;
                    };
                    let hdr_str = String::from_utf8_lossy(&raw[..hdr_end]).to_string();
                    let content_len = hdr_str
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    while raw.len() < hdr_end + content_len {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&buf[..n]);
                    }
                    let first_line = hdr_str.lines().next().unwrap_or("");
                    let body_bytes = &raw[hdr_end..raw.len().min(hdr_end + content_len)];
                    let req_json: Value = serde_json::from_slice(body_bytes).unwrap_or(Value::Null);
                    let cur_sc = sc_flag.load(Ordering::SeqCst);

                    let resp_body = if first_line.contains("lead-portfolio/detail?") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"516001","nickname":"边界测试","status":"ACTIVE","marginBalance":"500000.0","positionShow":false},"success":true}"#.to_string()
                    } else if first_line.contains("position-history") {
                        if cur_sc == 0 {
                            let page_num = req_json.get("pageNumber").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
                            let mut items: Vec<Value> = Vec::new();
                            if page_num == 1 {
                                p1_flag.store(true, Ordering::SeqCst);
                                for i in 0..50 {
                                    let idx = i + 1;
                                    items.push(json!({
                                        "symbol": format!("COIN{idx}USDT"),
                                        "side": "Long",
                                        "status": "All Closed",
                                        "opened": now_ms - 10_000_000 - (idx as i64) * 1_000,
                                        "closed": now_ms - 9_000_000 - (idx as i64) * 1_000,
                                        "avgCost": 100.0,
                                        "avgClosePrice": 101.0,
                                        "closingPnl": 10.0,
                                        "maxOpenInterest": 1.0,
                                        "closedVolume": 1.0,
                                        "leverage": 10,
                                        "updateTime": now_ms - 9_000_000 - (idx as i64) * 1_000
                                    }));
                                }
                                json!({"code":"000000","data":{"total":150,"list":items},"success":true}).to_string()
                            } else {
                                // Shift by +1 new item inserted at index 0 after page 1 was read!
                                let start = (page_num - 1) * 50;
                                for offset in 0..50 {
                                    let idx = start + offset; // 50..100 for page 2, 100..150 for page 3, 150 for page 4
                                    if idx <= 150 {
                                        items.push(json!({
                                            "symbol": format!("COIN{idx}USDT"),
                                            "side": "Long",
                                            "status": "All Closed",
                                            "opened": now_ms - 10_000_000 - (idx as i64) * 1_000,
                                            "closed": now_ms - 9_000_000 - (idx as i64) * 1_000,
                                            "avgCost": 100.0,
                                            "avgClosePrice": 101.0,
                                            "closingPnl": 10.0,
                                            "maxOpenInterest": 1.0,
                                            "closedVolume": 1.0,
                                            "leverage": 10,
                                            "updateTime": now_ms - 9_000_000 - (idx as i64) * 1_000
                                        }));
                                    }
                                }
                                json!({"code":"000000","data":{"total":151,"list":items},"success":true}).to_string()
                            }
                        } else {
                            r#"{"code":"000000","data":{"total":0,"list":[]},"success":true}"#.to_string()
                        }
                    } else if first_line.contains("order-history") {
                        if cur_sc == 1 {
                            // Same-ms 100 fills at T = now_ms - 10_000, plus 1 older fill at T - 5_000
                            let end_t = req_json.get("endTime").and_then(|v| v.as_i64()).unwrap_or(i64::MAX);
                            let t_burst = now_ms - 10_000;
                            let mut list: Vec<Value> = Vec::new();
                            if end_t >= t_burst {
                                for i in 0..100 {
                                    list.push(json!({
                                        "symbol": "BTCUSDT",
                                        "side": "BUY",
                                        "positionSide": "LONG",
                                        "executedQty": 0.01,
                                        "avgPrice": 90_000.0 + (i as f64),
                                        "totalPnl": 0.0,
                                        "orderTime": t_burst,
                                        "orderUpdateTime": t_burst
                                    }));
                                }
                            } else {
                                list.push(json!({
                                    "symbol": "ETHUSDT",
                                    "side": "BUY",
                                    "positionSide": "LONG",
                                    "executedQty": 2.0,
                                    "avgPrice": 3_000.0,
                                    "totalPnl": 0.0,
                                    "orderTime": t_burst - 5_000,
                                    "orderUpdateTime": t_burst - 5_000
                                }));
                            }
                            json!({"code":"000000","data":{"total":list.len(),"list":list},"success":true}).to_string()
                        } else if cur_sc == 2 {
                            // positionShow flip true->false: 150 orders across 2 pages
                            let end_t = req_json.get("endTime").and_then(|v| v.as_i64()).unwrap_or(i64::MAX);
                            let list: Vec<Value> = (0..150)
                                .map(|i| now_ms - 5_000 - (i as i64) * 1_000)
                                .filter(|&ts| ts <= end_t)
                                .take(100)
                                .map(|ts| json!({
                                    "symbol": "BTCUSDT",
                                    "side": "BUY",
                                    "positionSide": "LONG",
                                    "executedQty": 0.1,
                                    "avgPrice": 90_000.0,
                                    "totalPnl": 0.0,
                                    "orderTime": ts,
                                    "orderUpdateTime": ts
                                }))
                                .collect();
                            json!({"code":"000000","data":{"total":150,"list":list},"success":true}).to_string()
                        } else {
                            r#"{"code":"000000","data":{"total":0,"list":[]},"success":true}"#.to_string()
                        }
                    } else {
                        r#"{"code":"000000","data":{},"success":true}"#.to_string()
                    };

                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(vec![format!("http://{addr}")], ProxyMode::DirectFirstAuto, Duration::from_secs(2))
                .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);

        // 1) Fast poll must fetch all 3 position_history pages + 1 drift compensation page (recovering COIN150USDT)
        let fast_drift = client
            .fetch_trader_positions_fast("516001", None, None, &HashMap::new())
            .await
            .expect("drift fast poll");
        assert!(
            fast_drift.position_history.len() >= 150,
            "fast poll must cover 150+ position_history items and recover drifted boundary items, got {}",
            fast_drift.position_history.len()
        );
        assert!(
            fast_drift.position_history.iter().any(|h| h.symbol == "COIN150USDT"),
            "boundary item COIN150USDT pushed to page 4 by drift must be recovered"
        );

        // 2) Same-ms 100-fill page must step cursor to T-1 instead of dropping older ETHUSDT fill
        scenario.store(1, Ordering::SeqCst);
        let same_ms = client
            .fetch_trader_positions_fast("516001", None, None, &HashMap::new())
            .await
            .expect("same-ms fast poll");
        assert!(
            same_ms.recent_orders.iter().any(|o| o.symbol == "ETHUSDT"),
            "fast poll must continue past same-ms 100-fill page to T-1 and retrieve ETHUSDT"
        );

        // 3) positionShow flip true->false must NOT stop at page 1 using stale cached_newest_ms
        scenario.store(2, Ordering::SeqCst);
        let mut stale_public_cached = fast_drift.clone();
        stale_public_cached.position_show = true;
        stale_public_cached.recent_orders = vec![RawOrderFill {
            symbol: "OLDUSDT".into(),
            side: "BUY".into(),
            position_side: "LONG".into(),
            executed_qty: 1.0,
            avg_price: 10.0,
            total_pnl: 0.0,
            order_time_ms: now_ms - 20_000,
            order_update_time_ms: now_ms - 20_000,
        }];
        let flipped = client
            .fetch_trader_positions_fast("516001", Some(&stale_public_cached), None, &HashMap::new())
            .await
            .expect("positionShow flip fast poll");
        assert_eq!(
            flipped.recent_orders.len(),
            150,
            "switching positionShow true->false must fetch full order pages instead of stopping against stale public cache"
        );

        // 4) 1-page fast poll must preserve >300 cached orders up to FAST_RETAINED_ORDERS (500)
        // Scenario 2 returns 100 BTCUSDT orders on page 1 down to now_ms - 104_000; add 350 older
        // cached fills (total 450 <= 500) so index 349 would be truncated under the old 300 cap.
        let mut cached_450 = flipped.clone();
        cached_450.position_show = false;
        cached_450.recent_orders = (0..100)
            .map(|i| RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "BUY".into(),
                position_side: "LONG".into(),
                executed_qty: 0.1,
                avg_price: 90_000.0,
                total_pnl: 0.0,
                order_time_ms: now_ms - 5_000 - i as i64 * 1_000,
                order_update_time_ms: now_ms - 5_000 - i as i64 * 1_000,
            })
            .chain((0..350).map(|i| RawOrderFill {
                symbol: if i == 349 { "DEEP450USDT".into() } else { "SOLUSDT".into() },
                side: "BUY".into(),
                position_side: "LONG".into(),
                executed_qty: 1.0,
                avg_price: 100.0,
                total_pnl: 0.0,
                order_time_ms: now_ms - 200_000 - i as i64 * 100,
                order_update_time_ms: now_ms - 200_000 - i as i64 * 100,
            }))
            .collect();
        let kept_450 = client
            .fetch_trader_positions_fast("516001", Some(&cached_450), None, &HashMap::new())
            .await
            .expect("1-page fast poll preserving 450 cached orders");
        assert_eq!(
            kept_450.recent_orders.len(),
            450,
            "1-page fast poll must preserve 450 cached+fresh orders instead of truncating to 300"
        );
        assert!(
            kept_450.recent_orders.iter().any(|o| o.symbol == "DEEP450USDT"),
            "deep cached order #449 must survive subsequent 1-page fast polls"
        );
    }

    #[test]
    fn test_issue_532_parse_public_positions_extreme_numbers_stay_finite_not_json_null() {
        let root = json!({
            "data": [{
                "symbol": "BTCUSDT",
                "positionAmount": "1e200",
                "entryPrice": "1e120",
                "markPrice": "2e120",
                "unrealizedProfit": "10.0",
                "leverage": 20
            }]
        });
        let mut marks = HashMap::new();
        marks.insert("BTCUSDT".to_string(), 2e120);
        let parsed = CopyTradeClient::parse_public_positions(Some(&root), &marks).expect("parse positions");
        assert_eq!(parsed.len(), 1);
        assert!(parsed[0].unrealized_pnl.is_finite());
        assert!(parsed[0].roe_pct.is_finite());
        let val = serde_json::to_value(&parsed[0]).expect("serialize TraderPosition");
        assert!(val["unrealized_pnl"].is_number(), "got {val}");
        assert!(val["roe_pct"].is_number(), "got {val}");
    }

    #[test]
    fn test_issue_632_auxiliary_chart_or_coin_failure_degrades_without_failing_stats() {
        let perf_ok = json!({
            "code": "000000",
            "data": {
                "roi": 42.5,
                "pnl": 12000.0,
                "mdd": 4.2,
                "winRate": 68.0,
                "sharpRatio": 2.1,
                "winOrders": 15,
                "totalOrder": 22
            }
        });
        let chart_err = Err(BinanceNetError::AllEndpointsFailed("HTTP 500".into()));
        let coin_bad_code = Ok(json!({ "code": "999999", "message": "temporary error" }));

        let stats = CopyTradeClient::parse_range_stats_results(
            "30D",
            None,
            Ok(perf_ok.clone()),
            chart_err,
            coin_bad_code,
            1_796_000_000_000,
        )
        .expect("chart/coin auxiliary failure must degrade instead of failing TraderRangeStats");
        assert!((stats.roi_30d - 42.5).abs() < 1e-6);
        assert!((stats.pnl_30d - 12000.0).abs() < 1e-6);
        assert!(stats.roi_curve.is_empty());
        assert!(stats.coin_preferences.is_empty());

        // Core performance failure must still propagate error
        let perf_fail = CopyTradeClient::parse_range_stats_results(
            "30D",
            None,
            Err(BinanceNetError::AllEndpointsFailed("HTTP 500".into())),
            Ok(json!({ "code": "000000", "data": [] })),
            Ok(json!({ "code": "000000", "data": { "data": [] } })),
            1_796_000_000_000,
        );
        assert!(perf_fail.is_err());
    }
}
