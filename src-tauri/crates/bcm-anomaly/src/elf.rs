use crate::coinglass::LiquidationOrderTick;
use bcm_core::{
    coin_m_contract_size_usd, compute_futures_notional_usdt, default_symbol_trade_spec,
    deserialize_unit_enum_with_fallback, format_by_precision, format_smart_price,
    smart_price_decimals, AlertCategory, AlertEvent, AlertSeverity, TickerTick,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
#[cfg(feature = "ts-export")]
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum AnomalyKind {
    RapidPump,
    RapidDump,
    IntegerBreakout,
    StageExtreme,
    WhaleTrade,
    VolumeSurge,
    LargeLiquidation,
    ExtremeFunding,
    OiSurge,
    PriceTargetHit,
}

impl<'de> Deserialize<'de> for AnomalyKind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_unit_enum_with_fallback(
            deserializer,
            &[
                ("RapidPump", Self::RapidPump),
                ("RapidDump", Self::RapidDump),
                ("IntegerBreakout", Self::IntegerBreakout),
                ("StageExtreme", Self::StageExtreme),
                ("WhaleTrade", Self::WhaleTrade),
                ("VolumeSurge", Self::VolumeSurge),
                ("LargeLiquidation", Self::LargeLiquidation),
                ("ExtremeFunding", Self::ExtremeFunding),
                ("OiSurge", Self::OiSurge),
                ("PriceTargetHit", Self::PriceTargetHit),
            ],
            Self::RapidPump,
            "AnomalyKind",
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum PriceCondition {
    CrossAbove,
    CrossBelow,
}

impl<'de> Deserialize<'de> for PriceCondition {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_unit_enum_with_fallback(
            deserializer,
            &[
                ("CrossAbove", Self::CrossAbove),
                ("CrossBelow", Self::CrossBelow),
            ],
            Self::CrossAbove,
            "PriceCondition",
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct PriceAlertRule {
    pub id: String,
    pub symbol: String,
    pub condition: PriceCondition,
    pub target_price: f64,
    pub note: String,
    pub phone_call_enabled: bool,
    pub one_shot: bool,
    pub enabled: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub triggered_at_ms: Option<i64>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub created_at_ms: i64,
}

impl Default for PriceAlertRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            symbol: String::new(),
            condition: PriceCondition::CrossAbove,
            target_price: 0.0,
            note: String::new(),
            phone_call_enabled: false,
            one_shot: true,
            enabled: true,
            triggered_at_ms: None,
            created_at_ms: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct AnomalyRuleConfig {
    pub rapid_move_1m_pct: f64,
    pub rapid_move_5m_pct: f64,
    pub volume_surge_mult: f64,
    pub whale_trade_usdt: f64,
    pub single_liq_usdt: f64,
    pub cascade_liq_60s_usdt: f64,
    pub extreme_funding_pct: f64,
    pub oi_surge_5m_pct: f64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub symbol_cooldown_secs: u64,
    pub phone_on_rapid_move: bool,
    pub phone_on_liquidation_cascade: bool,
    pub phone_on_oi_funding: bool,
}

impl Default for AnomalyRuleConfig {
    fn default() -> Self {
        Self {
            rapid_move_1m_pct: 2.2,
            rapid_move_5m_pct: 4.0,
            volume_surge_mult: 3.5,
            whale_trade_usdt: 500_000.0,
            single_liq_usdt: 100_000.0,
            cascade_liq_60s_usdt: 500_000.0,
            extreme_funding_pct: 0.10,
            oi_surge_5m_pct: 3.0,
            symbol_cooldown_secs: 300,
            phone_on_rapid_move: true,
            phone_on_liquidation_cascade: true,
            phone_on_oi_funding: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ElfAnomalyItem {
    pub id: String,
    pub kind: AnomalyKind,
    pub symbol: String,
    pub is_bullish: bool,
    pub headline: String,
    pub detail: String,
    pub price: f64,
    pub delta_pct: Option<f64>,
    pub notional_usdt: Option<f64>,
    pub phone_triggered: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub timestamp_ms: i64,
}

impl Default for ElfAnomalyItem {
    fn default() -> Self {
        Self {
            id: String::new(),
            kind: AnomalyKind::RapidPump,
            symbol: String::new(),
            is_bullish: true,
            headline: String::new(),
            detail: String::new(),
            price: 0.0,
            delta_pct: None,
            notional_usdt: None,
            phone_triggered: false,
            timestamp_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct AggTradeSample {
    pub symbol: String,
    pub price: f64,
    pub qty: f64,
    pub is_buyer_maker: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub timestamp_ms: i64,
}

#[derive(Debug, Clone)]
pub struct AnomalyEmission {
    pub item: ElfAnomalyItem,
    pub alert: AlertEvent,
    pub triggered_rule_id: Option<String>,
}

#[derive(Debug, Default)]
struct SymbolWindow {
    samples: VecDeque<(i64, f64)>,
    prev_price: Option<f64>,
    last_price_ts: Option<i64>,
    prev_high: f64,
    prev_low: f64,
    last_full_24h_ts: Option<i64>,
    stage_high_anchor: Option<f64>,
    stage_low_anchor: Option<f64>,
    prev_quote_vol: Option<f64>,
    minute_vols: VecDeque<(i64, f64, bool)>,
    int_last_price: Option<f64>,
}

const STAGE_EXTREME_MIN_BREAKOUT_RATIO: f64 = 0.0001;
const INTEGER_BREAKOUT_CONFIRM_RATIO: f64 = 0.0001;
const INTEGER_BREAKOUT_HYSTERESIS_RATIO: f64 = 0.0025;
const INTEGER_BREAKOUT_MIN_COOLDOWN_MS: i64 = 20 * 60_000;
const MAX_ELF_WINDOWS: usize = 128;
const MAX_ELF_COOLDOWNS: usize = 2048;
const MAX_LIQ_CASCADES: usize = 256;
const MAX_FUNDING_STATES: usize = 1024;
const MAX_INTEGER_STATES: usize = 1024;
const ELF_WINDOW_IDLE_EVICT_MS: i64 = 3_600_000;
const ELF_LIQ_CASCADE_WINDOW_MS: i64 = 60_000;
const ELF_PRUNE_INTERVAL_MS: i64 = 60_000;
const EXTREME_FUNDING_SIGNIFICANT_DELTA_PCT: f64 = 0.05;
const EXTREME_FUNDING_HYSTERESIS_RATIO: f64 = 0.8;
pub const EXTREME_FUNDING_RECHECK_MS: i64 = 4 * 3_600_000;

#[derive(Debug, Clone, Copy)]
struct IntegerLevelState {
    last_emitted_ms: i64,
    last_seen_ms: i64,
    left_band: bool,
}

#[derive(Debug, Clone, Copy)]
struct FundingAlertState {
    last_funding_pct: f64,
    last_emitted_ms: i64,
    last_seen_ms: i64,
}

fn is_full_24h_ticker(tick: &TickerTick) -> bool {
    tick.open_price.is_finite()
        && tick.open_price > 0.0
        && tick.high_price.is_finite()
        && tick.high_price > 0.0
        && tick.low_price.is_finite()
        && tick.low_price > 0.0
        && tick.high_price >= tick.low_price
}

#[derive(Default)]
pub struct ShortTermElfEngine {
    windows: HashMap<String, SymbolWindow>,
    liq_cascades: HashMap<(String, bool), VecDeque<(i64, f64)>>,
    cooldowns: HashMap<String, i64>,
    funding_states: HashMap<String, FundingAlertState>,
    integer_states: HashMap<String, HashMap<i64, IntegerLevelState>>,
    last_market_ts_ms: i64,
    last_prune_ms: i64,
    seq: u64,
}

fn major_integer_step(symbol: &str, price: f64) -> Option<f64> {
    let sym = symbol.trim().to_ascii_uppercase();
    if sym.starts_with("BTC") {
        Some(1_000.0)
    } else if sym.starts_with("ETH") {
        Some(100.0)
    } else if sym.starts_with("SOL") || sym.starts_with("BNB") {
        if price >= 100.0 {
            Some(50.0)
        } else {
            Some(10.0)
        }
    } else if price >= 10_000.0 {
        Some(1_000.0)
    } else if price >= 1_000.0 {
        Some(100.0)
    } else if price >= 100.0 {
        Some(10.0)
    } else {
        None
    }
}

fn tier_boundaries(symbol: &str) -> &'static [f64] {
    let sym = symbol.trim().to_ascii_uppercase();
    if sym.starts_with("BTC") || sym.starts_with("ETH") {
        &[]
    } else if sym.starts_with("SOL") || sym.starts_with("BNB") {
        &[100.0]
    } else {
        &[10_000.0, 1_000.0, 100.0]
    }
}

fn is_on_tier_boundary_fence(symbol: &str, price: f64) -> bool {
    tier_boundaries(symbol)
        .iter()
        .any(|&b| (price - b).abs() < b * INTEGER_BREAKOUT_CONFIRM_RATIO)
}

fn crossed_tier_boundary(symbol: &str, anchor_p: f64, price: f64) -> Option<f64> {
    let boundaries = tier_boundaries(symbol);
    if price > anchor_p {
        boundaries
            .iter()
            .copied()
            .find(|&b| anchor_p < b && price >= b)
    } else if price < anchor_p {
        boundaries
            .iter()
            .rev()
            .copied()
            .find(|&b| anchor_p >= b && price < b)
    } else {
        None
    }
}

fn is_on_integer_fence(price: f64, step: f64) -> bool {
    let nearest_k = (price / step).round() as i64;
    let nearest_lvl = (nearest_k as f64) * step;
    nearest_k > 0 && (price - nearest_lvl).abs() < nearest_lvl * INTEGER_BREAKOUT_CONFIRM_RATIO
}

fn format_anomaly_qty(qty: f64, symbol: &str) -> String {
    if coin_m_contract_size_usd(symbol).is_some() {
        let abs = if qty.is_finite() { qty.abs() } else { 0.0 };
        let decimals = if (abs - abs.round()).abs() < 1e-6 {
            0
        } else {
            2
        };
        return format!("{} 张", format_by_precision(qty, decimals));
    }
    let spec_prec = default_symbol_trade_spec(symbol).quantity_precision;
    let abs = if qty.is_finite() { qty.abs() } else { 0.0 };
    let decimals = if abs >= 1_000.0 {
        0
    } else if abs >= 100.0 {
        1
    } else if abs >= 1.0 {
        spec_prec.max(2)
    } else {
        spec_prec.max(4)
    };
    format_by_precision(qty, decimals)
}

fn format_compact_usd_dollar(usd: f64) -> String {
    if !usd.is_finite() || usd <= 0.0 {
        return "$0".to_string();
    }
    if usd >= 1_000_000_000.0 {
        format!("${:.2}B", usd / 1_000_000_000.0)
    } else if usd >= 1_000_000.0 {
        format!("${:.2}M", usd / 1_000_000.0)
    } else if usd >= 1_000.0 {
        format!("${:.1}K", usd / 1_000.0)
    } else if usd < 1.0 {
        "< $1".to_string()
    } else {
        format!("${:.0}", usd)
    }
}

fn cooldown_ms(symbol_cooldown_secs: u64) -> i64 {
    i64::try_from(symbol_cooldown_secs.clamp(5, 86_400))
        .unwrap_or(86_400)
        .saturating_mul(1_000)
}

impl ShortTermElfEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn windows_len(&self) -> usize {
        self.windows.len()
    }

    pub fn liq_cascades_len(&self) -> usize {
        self.liq_cascades.len()
    }

    pub fn cooldowns_len(&self) -> usize {
        self.cooldowns.len()
    }

    pub fn funding_states_len(&self) -> usize {
        self.funding_states.len()
    }

    fn integer_states_len(&self) -> usize {
        self.integer_states.values().map(HashMap::len).sum()
    }

    /// Seed persisted ExtremeFunding baseline so process restarts do not re-emit static funding alerts.
    pub fn seed_funding_state(
        &mut self,
        symbol: &str,
        funding_pct: f64,
        emitted_ms: i64,
        now_ms: i64,
    ) {
        let sym = symbol.trim().to_ascii_uppercase();
        if sym.is_empty() || !funding_pct.is_finite() || emitted_ms <= 0 {
            return;
        }
        if let Some(existing) = self.funding_states.get(&sym) {
            if existing.last_emitted_ms >= emitted_ms {
                return;
            }
        }
        let seen_ms = now_ms.max(emitted_ms);
        self.funding_states.insert(
            sym.clone(),
            FundingAlertState {
                last_funding_pct: funding_pct,
                last_emitted_ms: emitted_ms,
                last_seen_ms: seen_ms,
            },
        );
        self.cooldowns
            .insert(format!("elf:{sym}:funding"), emitted_ms);
    }

    pub fn prune_stale(&mut self, now_ms: i64, max_cooldown_ms: i64) {
        let keep_cd_ms = max_cooldown_ms.max(60_000);
        if now_ms > 0 {
            self.last_prune_ms = now_ms;

            self.liq_cascades.retain(|_, dq| {
                while let Some(&(old_ts, _)) = dq.front() {
                    if now_ms.saturating_sub(old_ts) > ELF_LIQ_CASCADE_WINDOW_MS {
                        dq.pop_front();
                    } else {
                        break;
                    }
                }
                !dq.is_empty()
            });

            self.cooldowns
                .retain(|_, &mut last_ms| now_ms.saturating_sub(last_ms) < keep_cd_ms);

            self.windows.retain(|_, win| {
                let last_ts = match (win.last_price_ts, win.last_full_24h_ts) {
                    (Some(a), Some(b)) => a.max(b),
                    (Some(a), None) | (None, Some(a)) => a,
                    (None, None) => return false,
                };
                now_ms.saturating_sub(last_ts) <= ELF_WINDOW_IDLE_EVICT_MS
            });

            self.funding_states
                .retain(|_, st| now_ms.saturating_sub(st.last_seen_ms) <= ELF_WINDOW_IDLE_EVICT_MS);

            let keep_int_ms = keep_cd_ms.max(ELF_WINDOW_IDLE_EVICT_MS);
            self.integer_states.retain(|_, levels| {
                levels.retain(|_, st| now_ms.saturating_sub(st.last_seen_ms) <= keep_int_ms);
                !levels.is_empty()
            });
        }

        self.enforce_hard_caps();
    }

    fn enforce_hard_caps(&mut self) {
        while self.liq_cascades.len() > MAX_LIQ_CASCADES {
            if let Some(oldest_key) = self
                .liq_cascades
                .iter()
                .min_by_key(|(_, dq)| dq.back().map(|x| x.0).unwrap_or(i64::MIN))
                .map(|(k, _)| k.clone())
            {
                self.liq_cascades.remove(&oldest_key);
            } else {
                break;
            }
        }

        while self.cooldowns.len() > MAX_ELF_COOLDOWNS {
            if let Some(oldest_key) = self
                .cooldowns
                .iter()
                .min_by_key(|(_, &last_ms)| last_ms)
                .map(|(k, _)| k.clone())
            {
                self.cooldowns.remove(&oldest_key);
            } else {
                break;
            }
        }

        while self.windows.len() > MAX_ELF_WINDOWS {
            if let Some(oldest_sym) = self
                .windows
                .iter()
                .min_by_key(|(_, win)| {
                    win.last_price_ts
                        .or(win.last_full_24h_ts)
                        .unwrap_or(i64::MIN)
                })
                .map(|(k, _)| k.clone())
            {
                self.windows.remove(&oldest_sym);
            } else {
                break;
            }
        }

        while self.funding_states.len() > MAX_FUNDING_STATES {
            if let Some(oldest_sym) = self
                .funding_states
                .iter()
                .min_by_key(|(_, st)| st.last_seen_ms)
                .map(|(k, _)| k.clone())
            {
                self.funding_states.remove(&oldest_sym);
            } else {
                break;
            }
        }

        let mut int_count = self.integer_states_len();
        while int_count > MAX_INTEGER_STATES {
            let oldest = self
                .integer_states
                .iter()
                .flat_map(|(sym, levels)| {
                    levels
                        .iter()
                        .map(move |(&lvl, st)| (sym.as_str(), lvl, st.last_seen_ms))
                })
                .min_by_key(|(_, _, seen)| *seen)
                .map(|(sym, lvl, _)| (sym.to_string(), lvl));
            if let Some((sym, lvl)) = oldest {
                if let Some(levels) = self.integer_states.get_mut(&sym) {
                    levels.remove(&lvl);
                    if levels.is_empty() {
                        self.integer_states.remove(&sym);
                    }
                }
                int_count -= 1;
            } else {
                break;
            }
        }
    }

    fn maybe_prune(&mut self, now_ms: i64, config: &AnomalyRuleConfig) {
        let over_hard_cap = self.cooldowns.len() > MAX_ELF_COOLDOWNS
            || self.liq_cascades.len() > MAX_LIQ_CASCADES
            || self.windows.len() > MAX_ELF_WINDOWS
            || self.funding_states.len() > MAX_FUNDING_STATES
            || self.integer_states_len() > MAX_INTEGER_STATES;
        if now_ms <= 0 {
            if over_hard_cap {
                self.enforce_hard_caps();
            }
            return;
        }
        let need_periodic = now_ms.saturating_sub(self.last_prune_ms) >= ELF_PRUNE_INTERVAL_MS;
        let over_soft_cap = now_ms != self.last_prune_ms
            && (self.cooldowns.len() > 512
                || self.liq_cascades.len() > MAX_LIQ_CASCADES
                || self.windows.len() > MAX_ELF_WINDOWS
                || self.funding_states.len() > MAX_FUNDING_STATES
                || self.integer_states_len() > MAX_INTEGER_STATES);
        if need_periodic || over_soft_cap || over_hard_cap {
            let cd_ms = cooldown_ms(config.symbol_cooldown_secs)
                .max(INTEGER_BREAKOUT_MIN_COOLDOWN_MS);
            self.prune_stale(now_ms, cd_ms);
        }
    }

    fn next_id(&mut self, prefix: &str, sym: &str, ts: i64) -> String {
        self.seq = self.seq.wrapping_add(1);
        format!("{prefix}-{sym}-{ts}-{}", self.seq)
    }

    fn try_claim_cooldown(&mut self, key: &str, now_ms: i64, window_ms: i64) -> bool {
        if let Some(&last_ms) = self.cooldowns.get(key) {
            if now_ms.saturating_sub(last_ms) < window_ms {
                return false;
            }
        }
        self.cooldowns.insert(key.to_string(), now_ms);
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn build_emission(
        &mut self,
        kind: AnomalyKind,
        symbol: &str,
        is_bullish: bool,
        headline: String,
        detail: String,
        price: f64,
        delta_pct: Option<f64>,
        notional_usdt: Option<f64>,
        phone_urgent: bool,
        cooldown_key: String,
        ts: i64,
        triggered_rule_id: Option<String>,
    ) -> AnomalyEmission {
        let id = self.next_id("elf", symbol, ts);
        let severity = if phone_urgent {
            AlertSeverity::CriticalPhone
        } else {
            AlertSeverity::Important
        };
        let item = ElfAnomalyItem {
            id: id.clone(),
            kind,
            symbol: symbol.to_string(),
            is_bullish,
            headline: headline.clone(),
            detail: detail.clone(),
            price,
            delta_pct: delta_pct.filter(|v| v.is_finite()),
            notional_usdt: notional_usdt.filter(|v| v.is_finite()),
            phone_triggered: phone_urgent,
            timestamp_ms: ts,
        };
        let alert = AlertEvent {
            id,
            category: AlertCategory::MarketAnomaly,
            severity,
            cooldown_key,
            title: headline,
            summary: detail,
            symbol: Some(symbol.to_string()),
            timestamp_ms: ts,
        };
        AnomalyEmission {
            item,
            alert,
            triggered_rule_id,
        }
    }

    pub fn ingest_ticker(
        &mut self,
        tick: &TickerTick,
        config: &AnomalyRuleConfig,
        rules: &mut [PriceAlertRule],
    ) -> Vec<AnomalyEmission> {
        if !tick.last_price.is_finite() || tick.last_price <= 0.0 || tick.event_time_ms <= 0 {
            return Vec::new();
        }
        let sym = tick.symbol.trim().to_ascii_uppercase();
        let ts = tick.event_time_ms;
        self.last_market_ts_ms = self.last_market_ts_ms.max(ts);
        let price = tick.last_price;
        let cd_ms = cooldown_ms(config.symbol_cooldown_secs);
        let mut out = Vec::new();

        let is_stale_price_precheck = ts > 0
            && self
                .windows
                .get(&sym)
                .and_then(|win| win.last_price_ts)
                .is_some_and(|prev_ts| ts < prev_ts);

        // 1) Custom user price alert rules (evaluated only on fresh in-order ticks)
        if !is_stale_price_precheck {
            for rule in rules.iter_mut() {
                if !rule.enabled
                    || !rule.symbol.trim().eq_ignore_ascii_case(&sym)
                    || !rule.target_price.is_finite()
                    || rule.target_price <= 0.0
                {
                    continue;
                }
                let hit = match rule.condition {
                    PriceCondition::CrossAbove => price >= rule.target_price,
                    PriceCondition::CrossBelow => price <= rule.target_price,
                };
                if !hit {
                    continue;
                }

                let rule_cd_key = format!("prule:{}:{}", rule.id, rule.created_at_ms);
                if !rule.one_shot && !self.try_claim_cooldown(&rule_cd_key, ts, cd_ms) {
                    continue;
                }
                if rule.one_shot {
                    rule.enabled = false;
                }
                rule.triggered_at_ms = Some(ts);

                let is_bull = rule.condition == PriceCondition::CrossAbove;
                let dir_cn = if is_bull { "向上突破" } else { "向下跌破" };
                let note_suffix = if rule.note.trim().is_empty() {
                    String::new()
                } else {
                    format!(" · {}", rule.note.trim())
                };
                out.push(self.build_emission(
                    AnomalyKind::PriceTargetHit,
                    &sym,
                    is_bull,
                    format!(
                        "[点位预警] {sym} {dir_cn} {}",
                        format_smart_price(rule.target_price, None, Some(&sym))
                    ),
                    format!(
                        "当前成交价 {}{note_suffix}",
                        format_smart_price(price, None, Some(&sym))
                    ),
                    price,
                    None,
                    None,
                    rule.phone_call_enabled,
                    rule_cd_key,
                    ts,
                    Some(rule.id.clone()),
                ));
            }
        }

        // Snapshot previous state before mutating window
        let full_24h = is_full_24h_ticker(tick);
        let (
            is_stale_price,
            prev_price,
            prev_high,
            prev_low,
            min_1m,
            max_1m,
            min_5m,
            max_5m,
            vol_surge_ratio,
            cur_min_vol,
        ) = {
            let win = self.windows.entry(sym.clone()).or_default();
            let is_stale_price =
                ts > 0 && win.last_price_ts.is_some_and(|prev_ts| ts < prev_ts);
            let is_stale_24h =
                ts > 0 && win.last_full_24h_ts.is_some_and(|prev_ts| ts < prev_ts);
            let accept_24h = full_24h && !is_stale_24h;

            if !is_stale_price {
                while let Some(&(old_ts, _)) = win.samples.front() {
                    if ts.saturating_sub(old_ts) > 300_000 {
                        win.samples.pop_front();
                    } else {
                        break;
                    }
                }
            }

            let mut min_1m = f64::INFINITY;
            let mut max_1m = f64::NEG_INFINITY;
            let mut min_5m = f64::INFINITY;
            let mut max_5m = f64::NEG_INFINITY;
            for &(s_ts, s_p) in &win.samples {
                if ts.saturating_sub(s_ts) <= 60_000 {
                    min_1m = min_1m.min(s_p);
                    max_1m = max_1m.max(s_p);
                }
                min_5m = min_5m.min(s_p);
                max_5m = max_5m.max(s_p);
            }

            // Only update rolling 24h quote_volume from fresh full 24h tickers (never stale REST or partial ticks)
            let (vol_surge_ratio, cur_min_vol) = if accept_24h && tick.quote_volume.is_finite() {
                let is_initial_tick = win.prev_quote_vol.is_none();
                let mut rolloff_tainted = false;
                let qv_delta = match win.prev_quote_vol {
                    Some(prev_qv) => {
                        let raw_diff = tick.quote_volume - prev_qv;
                        if raw_diff < -1e-6 {
                            rolloff_tainted = true;
                            0.0
                        } else {
                            raw_diff.max(0.0)
                        }
                    }
                    None => 0.0,
                };
                win.prev_quote_vol = Some(tick.quote_volume);

                let min_bucket = ts.div_euclid(60_000);
                match win.minute_vols.back_mut() {
                    Some((b, vol, tainted)) if *b == min_bucket => {
                        *vol += qv_delta;
                        if rolloff_tainted || is_initial_tick {
                            *tainted = true;
                        }
                    }
                    _ => {
                        let prev_bucket = win.minute_vols.back().map(|x| x.0);
                        let mut gap_tainted = false;
                        if let Some(prev_b) = prev_bucket {
                            if min_bucket > prev_b + 1 {
                                gap_tainted = true;
                                let missing = (min_bucket - prev_b - 1).min(8);
                                for b in (min_bucket - missing)..min_bucket {
                                    win.minute_vols.push_back((b, 0.0, true));
                                }
                            } else if min_bucket < prev_b {
                                gap_tainted = true;
                            }
                        }
                        win.minute_vols.push_back((
                            min_bucket,
                            qv_delta,
                            is_initial_tick || rolloff_tainted || gap_tainted,
                        ));
                        while win.minute_vols.len() > 8 {
                            win.minute_vols.pop_front();
                        }
                    }
                }

                let (cur_min_vol, cur_tainted) = win
                    .minute_vols
                    .back()
                    .map(|x| (x.1, x.2))
                    .unwrap_or((0.0, true));
                let prior_pos: Vec<f64> = win
                    .minute_vols
                    .iter()
                    .rev()
                    .skip(1)
                    .filter(|&&(_, v, tainted)| !tainted && v > 0.0)
                    .map(|x| x.1)
                    .collect();
                let ratio = if !cur_tainted && prior_pos.len() >= 3 {
                    let avg = prior_pos.iter().sum::<f64>() / (prior_pos.len() as f64);
                    if avg > 1e-6 && cur_min_vol >= 500_000.0 {
                        Some(cur_min_vol / avg)
                    } else {
                        None
                    }
                } else {
                    None
                };
                (ratio, cur_min_vol)
            } else {
                (None, 0.0)
            };

            let pp = win.prev_price;
            let ph = win.prev_high;
            let pl = win.prev_low;

            if !is_stale_price {
                win.samples.push_back((ts, price));
                win.prev_price = Some(price);
                if win.int_last_price.is_none() {
                    let on_fence = match major_integer_step(&sym, price) {
                        Some(step) => is_on_integer_fence(price, step),
                        None => is_on_tier_boundary_fence(&sym, price),
                    };
                    if !on_fence {
                        win.int_last_price = Some(price);
                    }
                }
                if ts > 0 {
                    win.last_price_ts = Some(ts);
                }
            }
            if accept_24h {
                if tick.high_price.is_finite() && tick.high_price > 0.0 {
                    win.prev_high = tick.high_price;
                }
                if tick.low_price.is_finite() && tick.low_price > 0.0 {
                    win.prev_low = tick.low_price;
                }
                if ts > 0 {
                    win.last_full_24h_ts = Some(ts);
                }
            } else if !is_stale_price
                && win.prev_high.is_finite()
                && win.prev_low.is_finite()
                && win.prev_high > 0.0
                && win.prev_low > 0.0
            {
                win.prev_high = win.prev_high.max(price);
                win.prev_low = win.prev_low.min(price);
            }

            (
                is_stale_price,
                pp,
                ph,
                pl,
                min_1m,
                max_1m,
                min_5m,
                max_5m,
                vol_surge_ratio,
                cur_min_vol,
            )
        };

        // Ignore out-of-order stale ticks and seed baseline on tick 0 without emitting price-move anomalies
        if is_stale_price {
            return out;
        }
        let Some(prev_p) = prev_price else {
            self.maybe_prune(self.last_market_ts_ms, config);
            return out;
        };

        // 2) RapidPump / RapidDump (1m & 5m)
        let calc_pct_move = |diff: f64, base: f64| -> Option<f64> {
            if !diff.is_finite() || !base.is_finite() || base <= 0.0 {
                return None;
            }
            let pct = (diff / base) * 100.0;
            pct.is_finite().then_some(pct)
        };
        let pump_1m = calc_pct_move(price - min_1m, min_1m);
        let pump_5m = calc_pct_move(price - min_5m, min_5m);
        let pump_1m_hit = pump_1m.is_some_and(|p| p >= config.rapid_move_1m_pct);
        let pump_5m_hit = pump_5m.is_some_and(|p| p >= config.rapid_move_5m_pct);
        if pump_1m_hit || pump_5m_hit {
            let (win_lbl, pct) = if pump_1m_hit {
                ("1m", pump_1m.unwrap_or(0.0))
            } else {
                ("5m", pump_5m.unwrap_or(0.0))
            };
            let key = format!("elf:{sym}:pump");
            if pct.is_finite() && self.try_claim_cooldown(&key, ts, cd_ms) {
                out.push(self.build_emission(
                    AnomalyKind::RapidPump,
                    &sym,
                    true,
                    format!("[短线精灵] {sym} {win_lbl} 急速拉升 +{pct:.2}%"),
                    format!(
                        "最新价 {} · 短时买盘动能激增",
                        format_smart_price(price, None, Some(&sym))
                    ),
                    price,
                    Some(pct),
                    None,
                    config.phone_on_rapid_move,
                    key,
                    ts,
                    None,
                ));
            }
        }

        let dump_1m = calc_pct_move(max_1m - price, max_1m);
        let dump_5m = calc_pct_move(max_5m - price, max_5m);
        let dump_1m_hit = dump_1m.is_some_and(|p| p >= config.rapid_move_1m_pct);
        let dump_5m_hit = dump_5m.is_some_and(|p| p >= config.rapid_move_5m_pct);
        if dump_1m_hit || dump_5m_hit {
            let (win_lbl, pct) = if dump_1m_hit {
                ("1m", dump_1m.unwrap_or(0.0))
            } else {
                ("5m", dump_5m.unwrap_or(0.0))
            };
            let key = format!("elf:{sym}:dump");
            if pct.is_finite() && self.try_claim_cooldown(&key, ts, cd_ms) {
                out.push(self.build_emission(
                    AnomalyKind::RapidDump,
                    &sym,
                    false,
                    format!("[短线精灵] {sym} {win_lbl} 高台跳水 -{pct:.2}%"),
                    format!(
                        "最新价 {} · 短时抛压急速宣泄",
                        format_smart_price(price, None, Some(&sym))
                    ),
                    price,
                    Some(-pct),
                    None,
                    config.phone_on_rapid_move,
                    key,
                    ts,
                    None,
                ));
            }
        }

        // 3) IntegerBreakout with confirmation margin, hysteresis band, and >=20m cooldown
        if let Some(levels) = self.integer_states.get_mut(&sym) {
            for (&lvl, st) in levels.iter_mut() {
                st.last_seen_ms = ts;
                let lvl_f = lvl as f64;
                let hyst = lvl_f * INTEGER_BREAKOUT_HYSTERESIS_RATIO;
                if (price - lvl_f).abs() >= hyst {
                    st.left_band = true;
                }
            }
        }

        let step_opt = major_integer_step(&sym, price);
        let on_boundary_fence = match step_opt {
            Some(step) => is_on_integer_fence(price, step),
            None => is_on_tier_boundary_fence(&sym, price),
        };

        if !on_boundary_fence {
            let anchor_opt = {
                let win = self.windows.entry(sym.clone()).or_default();
                let prev_anchor = win.int_last_price;
                win.int_last_price = Some(price);
                prev_anchor
            };

            if let Some(anchor_p) = anchor_opt {
                let is_up = price > anchor_p;
                let crossed_opt =
                    if let Some(tier_lvl) = crossed_tier_boundary(&sym, anchor_p, price) {
                        Some(tier_lvl)
                    } else if let Some(step) = step_opt {
                        let prev_idx = (anchor_p / step).floor() as i64;
                        let curr_idx = (price / step).floor() as i64;
                        if curr_idx != prev_idx {
                            Some(if is_up {
                                (curr_idx as f64) * step
                            } else {
                                (prev_idx as f64) * step
                            })
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                if let Some(crossed_level) = crossed_opt {
                    let lvl_i64 = crossed_level.round() as i64;
                    let int_cd_ms = cd_ms.max(INTEGER_BREAKOUT_MIN_COOLDOWN_MS);
                    let can_emit_hysteresis = match self
                        .integer_states
                        .get(&sym)
                        .and_then(|levels| levels.get(&lvl_i64))
                    {
                        Some(st) => {
                            st.left_band
                                && ts.saturating_sub(st.last_emitted_ms) >= int_cd_ms
                        }
                        None => true,
                    };
                    let key = format!("elf:{sym}:int:{lvl_i64}");
                    if can_emit_hysteresis && self.try_claim_cooldown(&key, ts, int_cd_ms) {
                        self.integer_states.entry(sym.clone()).or_default().insert(
                            lvl_i64,
                            IntegerLevelState {
                                last_emitted_ms: ts,
                                last_seen_ms: ts,
                                left_band: false,
                            },
                        );
                        let act = if is_up {
                            "向上突破整数关口"
                        } else {
                            "向下失守整数关口"
                        };
                        out.push(self.build_emission(
                            AnomalyKind::IntegerBreakout,
                            &sym,
                            is_up,
                            format!(
                                "[短线精灵] {sym} {act} {}",
                                format_by_precision(crossed_level, 0)
                            ),
                            format!(
                                "最新成交价 {}",
                                format_smart_price(price, None, Some(&sym))
                            ),
                            price,
                            None,
                            None,
                            false,
                            key,
                            ts,
                            None,
                        ));
                    }
                }
            }
        }

        // 4) StageExtreme (rolling 24h High / 24h Low breakout with >= 1bps confirmation)
        let has_valid_range = prev_high > prev_low && prev_high > 0.0 && prev_low > 0.0;
        let (high_trigger, low_trigger) = {
            let win = self.windows.entry(sym.clone()).or_default();
            if has_valid_range {
                if prev_p <= prev_high && price > prev_high {
                    win.stage_high_anchor = Some(match win.stage_high_anchor {
                        Some(a) => a.min(prev_high),
                        None => prev_high,
                    });
                }
                if prev_p >= prev_low && price < prev_low {
                    win.stage_low_anchor = Some(match win.stage_low_anchor {
                        Some(a) => a.max(prev_low),
                        None => prev_low,
                    });
                }
            }

            let high_hit = match win.stage_high_anchor {
                Some(anchor) if !has_valid_range || price <= anchor => {
                    win.stage_high_anchor = None;
                    None
                }
                Some(anchor) if price >= anchor * (1.0 + STAGE_EXTREME_MIN_BREAKOUT_RATIO) => {
                    win.stage_high_anchor = None;
                    Some(anchor)
                }
                _ => None,
            };

            let low_hit = match win.stage_low_anchor {
                Some(anchor) if !has_valid_range || price >= anchor => {
                    win.stage_low_anchor = None;
                    None
                }
                Some(anchor) if price <= anchor * (1.0 - STAGE_EXTREME_MIN_BREAKOUT_RATIO) => {
                    win.stage_low_anchor = None;
                    Some(anchor)
                }
                _ => None,
            };

            (high_hit, low_hit)
        };

        if let Some(anchor_high) = high_trigger {
            let key = format!("elf:{sym}:stage_high");
            if self.try_claim_cooldown(&key, ts, cd_ms) {
                let dec = smart_price_decimals(anchor_high.min(price), Some(&sym));
                out.push(self.build_emission(
                    AnomalyKind::StageExtreme,
                    &sym,
                    true,
                    format!("[短线精灵] {sym} 刷新 24H 阶段新高"),
                    format!(
                        "突破前高 {} -> 现价 {}",
                        format_smart_price(anchor_high, Some(dec), Some(&sym)),
                        format_smart_price(price, Some(dec), Some(&sym)),
                    ),
                    price,
                    None,
                    None,
                    false,
                    key,
                    ts,
                    None,
                ));
            }
        } else if let Some(anchor_low) = low_trigger {
            let key = format!("elf:{sym}:stage_low");
            if self.try_claim_cooldown(&key, ts, cd_ms) {
                let dec = smart_price_decimals(anchor_low.min(price), Some(&sym));
                out.push(self.build_emission(
                    AnomalyKind::StageExtreme,
                    &sym,
                    false,
                    format!("[短线精灵] {sym} 跌破 24H 阶段新低"),
                    format!(
                        "失守前低 {} -> 现价 {}",
                        format_smart_price(anchor_low, Some(dec), Some(&sym)),
                        format_smart_price(price, Some(dec), Some(&sym)),
                    ),
                    price,
                    None,
                    None,
                    false,
                    key,
                    ts,
                    None,
                ));
            }
        }

        // 5) VolumeSurge
        if let Some(mult) = vol_surge_ratio {
            if mult.is_finite() && mult >= config.volume_surge_mult {
                let key = format!("elf:{sym}:vol_surge");
                if self.try_claim_cooldown(&key, ts, cd_ms) {
                    let is_bull = price >= prev_p;
                    out.push(self.build_emission(
                        AnomalyKind::VolumeSurge,
                        &sym,
                        is_bull,
                        format!("[短线精灵] {sym} 短时放量激增 {mult:.1}x"),
                        format!(
                            "当前1m成交额 {} · 最新价 {}",
                            format_compact_usd_dollar(cur_min_vol),
                            format_smart_price(price, None, Some(&sym)),
                        ),
                        price,
                        None,
                        Some(cur_min_vol),
                        false,
                        key,
                        ts,
                        None,
                    ));
                }
            }
        }

        self.maybe_prune(self.last_market_ts_ms, config);
        out
    }

    pub fn ingest_agg_trade(
        &mut self,
        trade: &AggTradeSample,
        config: &AnomalyRuleConfig,
    ) -> Option<AnomalyEmission> {
        if trade.timestamp_ms <= 0
            || !trade.price.is_finite()
            || trade.price <= 0.0
            || !trade.qty.is_finite()
            || trade.qty <= 0.0
        {
            return None;
        }
        self.last_market_ts_ms = self.last_market_ts_ms.max(trade.timestamp_ms);
        let sym = trade.symbol.trim().to_ascii_uppercase();
        let notional = compute_futures_notional_usdt(&sym, trade.price, trade.qty);
        if !notional.is_finite() || notional < config.whale_trade_usdt {
            self.maybe_prune(self.last_market_ts_ms, config);
            return None;
        }
        // In Binance aggTrade, `is_buyer_maker == false` means Taker is BUYER (active market buy)
        let is_taker_buy = !trade.is_buyer_maker;
        let key = format!("elf:{sym}:whale:{is_taker_buy}");
        if !self.try_claim_cooldown(&key, trade.timestamp_ms, 30_000) {
            self.maybe_prune(self.last_market_ts_ms, config);
            return None;
        }
        let act = if is_taker_buy {
            "主力大笔主动吃单买入"
        } else {
            "主力大笔主动砸盘卖出"
        };
        let em = self.build_emission(
            AnomalyKind::WhaleTrade,
            &sym,
            is_taker_buy,
            format!(
                "[短线精灵] {sym} {act} {}",
                format_compact_usd_dollar(notional)
            ),
            format!(
                "成交价 {} · 数量 {}",
                format_smart_price(trade.price, None, Some(&sym)),
                format_anomaly_qty(trade.qty, &sym)
            ),
            trade.price,
            None,
            Some(notional),
            false,
            key,
            trade.timestamp_ms,
            None,
        );
        self.maybe_prune(self.last_market_ts_ms, config);
        Some(em)
    }

    pub fn ingest_liquidation(
        &mut self,
        liq: &LiquidationOrderTick,
        config: &AnomalyRuleConfig,
    ) -> Option<AnomalyEmission> {
        if liq.timestamp_ms <= 0
            || !liq.price.is_finite()
            || liq.price <= 0.0
            || !liq.notional_usdt.is_finite()
            || liq.notional_usdt <= 0.0
        {
            return None;
        }
        let sym = liq.symbol.trim().to_ascii_uppercase();
        // Review Focus #3: Forced order `SELL` = Long liquidated (bearish); `BUY` = Short liquidated (bullish)
        let is_long_liquidated = liq.side.trim().eq_ignore_ascii_case("SELL");
        let is_bullish = !is_long_liquidated;
        let ts = liq.timestamp_ms;
        self.last_market_ts_ms = self.last_market_ts_ms.max(ts);

        let sum_60s = {
            let dq = self
                .liq_cascades
                .entry((sym.clone(), is_long_liquidated))
                .or_default();
            while let Some(&(old_ts, _)) = dq.front() {
                if ts.saturating_sub(old_ts) > 60_000 {
                    dq.pop_front();
                } else {
                    break;
                }
            }
            dq.push_back((ts, liq.notional_usdt));
            dq.iter().map(|x| x.1).sum::<f64>()
        };

        let side_cn = if is_long_liquidated { "多单" } else { "空单" };
        let cd_ms = cooldown_ms(config.symbol_cooldown_secs);

        let mut emission = None;
        if sum_60s >= config.cascade_liq_60s_usdt {
            let key = format!("elf:{sym}:liq_cascade:{is_long_liquidated}");
            if self.try_claim_cooldown(&key, ts, cd_ms) {
                emission = Some(self.build_emission(
                    AnomalyKind::LargeLiquidation,
                    &sym,
                    is_bullish,
                    format!(
                        "[连环爆仓] {sym} 60s {side_cn}连环爆仓 {}",
                        format_compact_usd_dollar(sum_60s)
                    ),
                    format!(
                        "最新强平价 {} · 单笔 {}",
                        format_smart_price(liq.price, None, Some(&sym)),
                        format_compact_usd_dollar(liq.notional_usdt)
                    ),
                    liq.price,
                    None,
                    Some(sum_60s),
                    config.phone_on_liquidation_cascade,
                    key,
                    ts,
                    None,
                ));
            }
        }

        if emission.is_none() && liq.notional_usdt >= config.single_liq_usdt {
            let key = format!("elf:{sym}:liq_single:{is_long_liquidated}");
            if self.try_claim_cooldown(&key, ts, 15_000) {
                emission = Some(self.build_emission(
                    AnomalyKind::LargeLiquidation,
                    &sym,
                    is_bullish,
                    format!(
                        "[大额爆仓] {sym} {side_cn}爆仓 {}",
                        format_compact_usd_dollar(liq.notional_usdt)
                    ),
                    format!(
                        "强平执行价 {} · 数量 {}",
                        format_smart_price(liq.price, None, Some(&sym)),
                        format_anomaly_qty(liq.qty, &sym)
                    ),
                    liq.price,
                    None,
                    Some(liq.notional_usdt),
                    false,
                    key,
                    ts,
                    None,
                ));
            }
        }

        self.maybe_prune(self.last_market_ts_ms, config);
        emission
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ingest_funding_and_oi(
        &mut self,
        symbol: &str,
        mark_price: f64,
        funding_pct: f64,
        funding_interval_hours: u32,
        oi_change_5m_pct: f64,
        current_oi_usdt: f64,
        now_ms: i64,
        config: &AnomalyRuleConfig,
    ) -> Vec<AnomalyEmission> {
        if now_ms <= 0 || !mark_price.is_finite() || mark_price <= 0.0 {
            return Vec::new();
        }
        let sym = symbol.trim().to_ascii_uppercase();
        let cd_ms = cooldown_ms(config.symbol_cooldown_secs);
        let mut out = Vec::new();

        if funding_pct.is_finite() {
            let threshold = config.extreme_funding_pct.max(0.01);
            if funding_pct.abs() >= threshold {
                let key = format!("elf:{sym}:funding");
                let should_emit = match self.funding_states.get_mut(&sym) {
                    None => self.try_claim_cooldown(&key, now_ms, cd_ms),
                    Some(prev) => {
                        prev.last_seen_ms = now_ms;
                        let sign_flipped =
                            (funding_pct < 0.0) != (prev.last_funding_pct < 0.0);
                        let elapsed = now_ms.saturating_sub(prev.last_emitted_ms);
                        let delta_abs = (funding_pct - prev.last_funding_pct).abs();
                        let escalated = delta_abs >= EXTREME_FUNDING_SIGNIFICANT_DELTA_PCT
                            && funding_pct.abs() > prev.last_funding_pct.abs();
                        let cycle_refresh = elapsed >= EXTREME_FUNDING_RECHECK_MS;
                        if sign_flipped {
                            self.cooldowns.insert(key.clone(), now_ms);
                            true
                        } else {
                            (escalated || cycle_refresh)
                                && self.try_claim_cooldown(&key, now_ms, cd_ms)
                        }
                    }
                };
                if should_emit {
                    self.funding_states.insert(
                        sym.clone(),
                        FundingAlertState {
                            last_funding_pct: funding_pct,
                            last_emitted_ms: now_ms,
                            last_seen_ms: now_ms,
                        },
                    );
                    let interval_h =
                        crate::coinglass::sanitize_funding_interval_hours(funding_interval_hours);
                    let annualized_pct =
                        crate::coinglass::compute_annualized_funding_pct(funding_pct, interval_h);
                    let is_neg = funding_pct < 0.0;
                    let note = if is_neg {
                        "负费率极值 · 空头拥挤谨防轧空"
                    } else {
                        "正费率极值 · 多头拥挤谨防洗盘"
                    };
                    out.push(self.build_emission(
                        AnomalyKind::ExtremeFunding,
                        &sym,
                        is_neg,
                        format!("[极端费率] {sym} ({interval_h}h) 资金费率 {:+.4}%", funding_pct),
                        format!(
                            "{note} · 年化 {annualized_pct:+.1}% · 标记价 {}",
                            format_smart_price(mark_price, None, Some(&sym))
                        ),
                        mark_price,
                        Some(funding_pct),
                        None,
                        config.phone_on_oi_funding,
                        key,
                        now_ms,
                        None,
                    ));
                }
            } else if funding_pct.abs() < threshold * EXTREME_FUNDING_HYSTERESIS_RATIO {
                self.funding_states.remove(&sym);
            } else if let Some(prev) = self.funding_states.get_mut(&sym) {
                prev.last_seen_ms = now_ms;
            }
        }

        if oi_change_5m_pct.is_finite()
            && oi_change_5m_pct.abs() >= config.oi_surge_5m_pct
            && current_oi_usdt.is_finite()
            && current_oi_usdt >= 5_000_000.0
        {
            let key = format!("elf:{sym}:oi_surge");
            if self.try_claim_cooldown(&key, now_ms, cd_ms) {
                let is_surge = oi_change_5m_pct > 0.0;
                let lbl = if is_surge { "5m 持仓量突增" } else { "5m 持仓量锐减" };
                out.push(self.build_emission(
                    AnomalyKind::OiSurge,
                    &sym,
                    is_surge,
                    format!("[OI异动] {sym} {lbl} {:+.2}%", oi_change_5m_pct),
                    format!(
                        "当前总持仓 {} · 标记价 {}",
                        format_compact_usd_dollar(current_oi_usdt),
                        format_smart_price(mark_price, None, Some(&sym))
                    ),
                    mark_price,
                    Some(oi_change_5m_pct),
                    Some(current_oi_usdt),
                    config.phone_on_oi_funding,
                    key,
                    now_ms,
                    None,
                ));
            }
        }

        let prune_ts = if self.last_market_ts_ms > 0 {
            self.last_market_ts_ms
        } else {
            now_ms
        };
        self.maybe_prune(prune_ts, config);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_tick(symbol: &str, price: f64, high: f64, low: f64, quote_vol: f64, ts: i64) -> TickerTick {
        TickerTick {
            symbol: symbol.into(),
            last_price: price,
            open_price: price * 0.99,
            high_price: high,
            low_price: low,
            quote_volume: quote_vol,
            event_time_ms: ts,
        }
    }

    #[test]
    fn test_rapid_pump_and_dump_detection_with_cooldown() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        let mut rules = vec![];

        assert!(engine
            .ingest_ticker(&mk_tick("SOLUSDT", 200.0, 205.0, 195.0, 1e8, 10_000), &cfg, &mut rules)
            .is_empty());

        let up = engine.ingest_ticker(
            &mk_tick("SOLUSDT", 206.0, 206.0, 195.0, 1.05e8, 40_000),
            &cfg,
            &mut rules,
        );
        assert!(up.iter().any(|e| e.item.kind == AnomalyKind::RapidPump && e.item.is_bullish));

        let dup = engine.ingest_ticker(
            &mk_tick("SOLUSDT", 206.4, 206.4, 195.0, 1.06e8, 45_000),
            &cfg,
            &mut rules,
        );
        assert!(!dup.iter().any(|e| e.item.kind == AnomalyKind::RapidPump));

        let down = engine.ingest_ticker(
            &mk_tick("SOLUSDT", 199.0, 206.4, 195.0, 1.10e8, 65_000),
            &cfg,
            &mut rules,
        );
        assert!(down.iter().any(|e| e.item.kind == AnomalyKind::RapidDump && !e.item.is_bullish));
    }

    #[test]
    fn test_integer_breakout_requires_live_crossing_and_suppresses_oscillation_spam() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        let mut rules = vec![];

        let init = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 45_001.0, 45_001.0, 44_100.0, 5e8, 1_000),
            &cfg,
            &mut rules,
        );
        assert!(init.is_empty(), "Initial session tick must only seed baseline");

        let _ = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 45_990.0, 46_500.0, 44_100.0, 5.1e8, 10_000),
            &cfg,
            &mut rules,
        );
        let crossed = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 46_005.0, 46_500.0, 44_100.0, 5.2e8, 12_000),
            &cfg,
            &mut rules,
        );
        assert!(crossed.iter().any(|e| e.item.kind == AnomalyKind::IntegerBreakout));

        let osc1 = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 45_998.0, 46_500.0, 44_100.0, 5.21e8, 14_000),
            &cfg,
            &mut rules,
        );
        let osc2 = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 46_002.0, 46_500.0, 44_100.0, 5.22e8, 16_000),
            &cfg,
            &mut rules,
        );
        assert!(!osc1.iter().any(|e| e.item.kind == AnomalyKind::IntegerBreakout));
        assert!(!osc2.iter().any(|e| e.item.kind == AnomalyKind::IntegerBreakout));
    }

    #[test]
    fn test_rolling_24h_quote_volume_drop_never_panics_or_fires_false_surge() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        let mut rules = vec![];

        let _ = engine.ingest_ticker(
            &mk_tick("ETHUSDT", 2500.0, 2550.0, 2450.0, 1_000_000_000.0, 60_000),
            &cfg,
            &mut rules,
        );
        let drop_out = engine.ingest_ticker(
            &mk_tick("ETHUSDT", 2501.0, 2550.0, 2450.0, 920_000_000.0, 120_000),
            &cfg,
            &mut rules,
        );
        assert!(!drop_out.iter().any(|e| e.item.kind == AnomalyKind::VolumeSurge));

        let _ = engine.ingest_ticker(
            &mk_tick("ETHUSDT", 2502.0, 2550.0, 2450.0, 921_000_000.0, 180_000),
            &cfg,
            &mut rules,
        );
        let _ = engine.ingest_ticker(
            &mk_tick("ETHUSDT", 2503.0, 2550.0, 2450.0, 922_000_000.0, 240_000),
            &cfg,
            &mut rules,
        );
        let _ = engine.ingest_ticker(
            &mk_tick("ETHUSDT", 2504.0, 2550.0, 2450.0, 923_000_000.0, 300_000),
            &cfg,
            &mut rules,
        );
        let surge = engine.ingest_ticker(
            &mk_tick("ETHUSDT", 2510.0, 2550.0, 2450.0, 929_000_000.0, 360_000),
            &cfg,
            &mut rules,
        );
        assert!(surge.iter().any(|e| e.item.kind == AnomalyKind::VolumeSurge));
    }

    #[test]
    fn test_force_order_sell_is_long_liquidation_and_60s_cascade_aggregates() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();

        let single = engine
            .ingest_liquidation(
                &LiquidationOrderTick {
                    symbol: "BTCUSDT".into(),
                    side: "SELL".into(),
                    price: 45_000.0,
                    qty: 3.5,
                    notional_usdt: 157_500.0,
                    timestamp_ms: 10_000,
                },
                &cfg,
            )
            .expect("single >= $100k liquidation must emit");
        assert!(!single.item.is_bullish, "Forced SELL is Long liquidation (bearish)");
        assert!(single.item.headline.contains("多单爆仓"));

        let mut cascade_hit = None;
        for i in 0..6 {
            let res = engine.ingest_liquidation(
                &LiquidationOrderTick {
                    symbol: "ETHUSDT".into(),
                    side: "BUY".into(),
                    price: 2_500.0,
                    qty: 36.0,
                    notional_usdt: 90_000.0,
                    timestamp_ms: 20_000 + i * 5_000,
                },
                &cfg,
            );
            if res.is_some() {
                cascade_hit = res;
            }
        }
        let cascade = cascade_hit.expect("60s $540k cascade must emit");
        assert!(cascade.item.is_bullish, "Forced BUY is Short liquidation (bullish)");
        assert!(cascade.item.headline.contains("空单连环爆仓"));
        assert_eq!(cascade.alert.severity, AlertSeverity::CriticalPhone);

        let whale = engine
            .ingest_agg_trade(
                &AggTradeSample {
                    symbol: "BTCUSDT".into(),
                    price: 45_100.0,
                    qty: 15.0,
                    is_buyer_maker: false,
                    timestamp_ms: 60_000,
                },
                &cfg,
            )
            .expect("whale taker buy");
        assert!(whale.item.is_bullish);
        assert!(whale.item.headline.contains("主动吃单买入"));
    }

    #[test]
    fn test_price_alert_one_shot_disables_atomically_and_recurring_respects_cooldown() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        let mut rules = vec![
            PriceAlertRule {
                id: "r-oneshot".into(),
                symbol: "BTCUSDT".into(),
                condition: PriceCondition::CrossAbove,
                target_price: 46_000.0,
                note: "突破关键压力位".into(),
                phone_call_enabled: true,
                one_shot: true,
                enabled: true,
                triggered_at_ms: None,
                created_at_ms: 1_000,
            },
            PriceAlertRule {
                id: "r-recur".into(),
                symbol: "BTCUSDT".into(),
                condition: PriceCondition::CrossAbove,
                target_price: 46_000.0,
                note: "持续站上46k提醒".into(),
                phone_call_enabled: false,
                one_shot: false,
                enabled: true,
                triggered_at_ms: None,
                created_at_ms: 1_000,
            },
        ];

        let e1 = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 46_050.0, 46_100.0, 45_000.0, 5e8, 10_000),
            &cfg,
            &mut rules,
        );
        assert_eq!(
            e1.iter().filter(|x| x.item.kind == AnomalyKind::PriceTargetHit).count(),
            2
        );
        assert!(!rules[0].enabled, "One-shot rule must disable immediately after firing");
        assert_eq!(rules[0].triggered_at_ms, Some(10_000));
        assert!(rules[1].enabled, "Recurring rule remains enabled");

        let e2 = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 46_080.0, 46_100.0, 45_000.0, 5.01e8, 11_000),
            &cfg,
            &mut rules,
        );
        assert!(!e2.iter().any(|x| x.item.kind == AnomalyKind::PriceTargetHit));
    }

    #[test]
    fn test_stage_extreme_gradual_breakout_and_24h_rolloff_plus_tainted_volume_bucket_and_rearm_key() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        let mut rules = vec![PriceAlertRule {
            id: "r-rearm".into(),
            symbol: "BTCUSDT".into(),
            condition: PriceCondition::CrossAbove,
            target_price: 45_005.0,
            note: "rearm".into(),
            phone_call_enabled: true,
            one_shot: true,
            enabled: true,
            triggered_at_ms: None,
            created_at_ms: 1_000,
        }];

        // Seed at 45,000 with 24h high 48,000
        let _ = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 45_000.0, 48_000.0, 44_000.0, 5e8, 10_000),
            &cfg,
            &mut rules,
        );

        // 24h window rolls off the old 48,000 spike down to 45,005
        let _ = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 45_002.0, 45_005.0, 44_000.0, 5.001e8, 11_000),
            &cfg,
            &mut rules,
        );

        // Gradual +2 bps breakout (45,002 -> 45,010 > prev 24h high 45,005) MUST emit StageExtreme!
        let brk = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 45_010.0, 45_010.0, 44_000.0, 5.002e8, 12_000),
            &cfg,
            &mut rules,
        );
        assert!(
            brk.iter().any(|e| e.item.kind == AnomalyKind::StageExtreme),
            "Gradual 1s breakout past rolled-off 24h high must emit StageExtreme"
        );

        // Re-arming rule with updated created_at_ms must produce a fresh cooldown_key
        let first_cd_key = brk
            .iter()
            .find(|e| e.item.kind == AnomalyKind::PriceTargetHit)
            .unwrap()
            .alert
            .cooldown_key
            .clone();
        rules[0].enabled = true;
        rules[0].created_at_ms = 20_000;
        let brk2 = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 45_012.0, 45_012.0, 44_000.0, 5.003e8, 13_000),
            &cfg,
            &mut rules,
        );
        let second_cd_key = brk2
            .iter()
            .find(|e| e.item.kind == AnomalyKind::PriceTargetHit)
            .unwrap()
            .alert
            .cooldown_key
            .clone();
        assert_ne!(
            first_cd_key, second_cd_key,
            "Re-armed one-shot rule must get a fresh phone cooldown key"
        );
    }

    #[test]
    fn test_stage_extreme_ignores_partial_trade_ticks_and_sub_bps_jitter() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        let mut rules = vec![];

        // Partial tick before any 24h baseline must NEVER seed fake 24h bounds
        let unseeded_partial = TickerTick {
            symbol: "ETHUSDT".into(),
            last_price: 1_444.78,
            open_price: 0.0,
            high_price: 1_444.78,
            low_price: 1_444.78,
            quote_volume: 0.0,
            event_time_ms: 1_000,
        };
        assert!(engine
            .ingest_ticker(&unseeded_partial, &cfg, &mut rules)
            .is_empty());

        let unseeded_drop = TickerTick {
            symbol: "ETHUSDT".into(),
            last_price: 1_444.61,
            open_price: 0.0,
            high_price: 1_444.61,
            low_price: 1_444.61,
            quote_volume: 0.0,
            event_time_ms: 2_000,
        };
        assert!(
            !engine
                .ingest_ticker(&unseeded_drop, &cfg, &mut rules)
                .iter()
                .any(|e| e.item.kind == AnomalyKind::StageExtreme),
            "Partial ticks before 24h baseline must never emit StageExtreme"
        );

        // Seed BTCUSDT with authentic 24h bounds (46,045.30 ~ 48,750.00), mid-range price 47,500
        assert!(engine
            .ingest_ticker(
                &mk_tick("BTCUSDT", 47_500.0, 48_750.0, 46_045.30, 1.5e9, 10_000),
                &cfg,
                &mut rules
            )
            .is_empty());

        // Mid-range partial trade/kline ticks (open_price = 0) with $0.10 oscillations must NEVER overwrite 24h bounds or trigger StageExtreme
        for (idx, p) in [47_547.6, 47_547.7, 47_496.5, 47_496.4, 47_496.5]
            .into_iter()
            .enumerate()
        {
            let partial = TickerTick {
                symbol: "BTCUSDT".into(),
                last_price: p,
                open_price: 0.0,
                high_price: p,
                low_price: p,
                quote_volume: 0.0,
                event_time_ms: 11_000 + (idx as i64) * 1_000,
            };
            let em = engine.ingest_ticker(&partial, &cfg, &mut rules);
            assert!(
                !em.iter().any(|e| e.item.kind == AnomalyKind::StageExtreme),
                "Mid-range partial tick at {p} must not emit StageExtreme"
            );
            assert!(
                !em.iter().any(|e| e.item.kind == AnomalyKind::VolumeSurge),
                "Partial tick quote_volume=0 must not corrupt VolumeSurge"
            );
        }

        // Sub-1bps ($0.10) poke at the real 24h high/low boundary must NOT spam StageExtreme
        let poke_high = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 48_750.1, 48_750.1, 46_045.30, 1.501e9, 20_000),
            &cfg,
            &mut rules,
        );
        assert!(
            !poke_high.iter().any(|e| e.item.kind == AnomalyKind::StageExtreme),
            "$0.10 poke past 24h high must be filtered as micro-jitter"
        );

        // Pull back inside range resets armed breakout anchor
        let _ = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 48_745.0, 48_750.1, 46_045.30, 1.502e9, 21_000),
            &cfg,
            &mut rules,
        );

        // Genuine gradual breakout (>= 1 bps above 48,750.1 -> e.g. 48,751.0 then 48,756.0) MUST emit StageExtreme
        let step1 = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 48_751.0, 48_751.0, 46_045.30, 1.503e9, 22_000),
            &cfg,
            &mut rules,
        );
        assert!(!step1.iter().any(|e| e.item.kind == AnomalyKind::StageExtreme));

        let step2 = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 48_756.0, 48_756.0, 46_045.30, 1.504e9, 23_000),
            &cfg,
            &mut rules,
        );
        let high_em = step2
            .iter()
            .find(|e| e.item.kind == AnomalyKind::StageExtreme)
            .expect("Genuine >=1bps gradual 24h high breakout must emit StageExtreme");
        assert!(high_em.item.is_bullish);
        assert!(high_em.item.headline.contains("刷新 24H 阶段新高"));
        assert!(high_em.item.detail.contains("48,750.10"));

        // Genuine breakdown below 24h low (46,045.30 -> 46,038.0) via partial live tick MUST emit bearish StageExtreme
        let brk_low = engine.ingest_ticker(
            &TickerTick {
                symbol: "BTCUSDT".into(),
                last_price: 46_038.0,
                open_price: 0.0,
                high_price: 0.0,
                low_price: 0.0,
                quote_volume: 0.0,
                event_time_ms: 24_000,
            },
            &cfg,
            &mut rules,
        );
        let low_em = brk_low
            .iter()
            .find(|e| e.item.kind == AnomalyKind::StageExtreme)
            .expect("Genuine >=1bps 24h low breakdown must emit StageExtreme");
        assert!(!low_em.item.is_bullish);
        assert!(low_em.item.headline.contains("跌破 24H 阶段新低"));
    }

    #[test]
    fn test_stage_extreme_staircase_micro_pullback_and_stale_rest_snapshot_guard() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        let mut rules = vec![];

        // 1) Seed 24h range 88,000 ~ 90,000
        assert!(engine
            .ingest_ticker(
                &mk_tick("BTCUSDT", 89_990.0, 90_000.0, 88_000.0, 1.0e9, 100_000),
                &cfg,
                &mut rules
            )
            .is_empty());

        // 2) Poke above 90,000 to 90,002 (+0.22 bps), then micro-pullback to 90,001.5 (still > 90,000)
        assert!(!engine
            .ingest_ticker(
                &mk_tick("BTCUSDT", 90_002.0, 90_002.0, 88_000.0, 1.001e9, 101_000),
                &cfg,
                &mut rules
            )
            .iter()
            .any(|e| e.item.kind == AnomalyKind::StageExtreme));
        assert!(!engine
            .ingest_ticker(
                &mk_tick("BTCUSDT", 90_001.5, 90_002.0, 88_000.0, 1.002e9, 102_000),
                &cfg,
                &mut rules
            )
            .iter()
            .any(|e| e.item.kind == AnomalyKind::StageExtreme));

        // 3) Staircase continuation to 90,010 (+1.11 bps over original 90,000 anchor) MUST still emit StageExtreme!
        let staircase = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 90_010.0, 90_010.0, 88_000.0, 1.003e9, 103_000),
            &cfg,
            &mut rules,
        );
        let hit = staircase
            .iter()
            .find(|e| e.item.kind == AnomalyKind::StageExtreme)
            .expect("Staircase micro-pullback above anchor must not suppress >=1bps breakout");
        assert!(hit.item.detail.contains("90,000.00"));

        // 4) Stale out-of-order REST snapshot (older ts=99_000, lower 24h high=89_500) must NOT roll back 24h bounds
        assert!(engine
            .ingest_ticker(
                &mk_tick("BTCUSDT", 89_400.0, 89_500.0, 88_000.0, 0.99e9, 99_000),
                &cfg,
                &mut rules
            )
            .is_empty());
        // Subsequent fresh tick at 89,900 (< real 90,010 high) must NOT false-trigger against stale 89,500
        let after_stale = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 89_900.0, 90_010.0, 88_000.0, 1.004e9, 104_000),
            &cfg,
            &mut rules,
        );
        assert!(!after_stale.iter().any(|e| e.item.kind == AnomalyKind::StageExtreme));
    }

    #[test]
    fn test_integer_breakout_and_extreme_funding_direction_semantics() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        let mut rules = vec![];

        // Seed SOLUSDT just above 60.0, then break down to 59.9800 -> bearish (is_bullish = false)
        assert!(engine
            .ingest_ticker(
                &mk_tick("SOLUSDT", 60.02, 61.0, 59.5, 1e8, 10_000),
                &cfg,
                &mut rules
            )
            .is_empty());
        let break_down = engine.ingest_ticker(
            &mk_tick("SOLUSDT", 59.98, 61.0, 59.5, 1.01e8, 20_000),
            &cfg,
            &mut rules,
        );
        let down_em = break_down
            .iter()
            .find(|e| e.item.kind == AnomalyKind::IntegerBreakout)
            .expect("SOLUSDT breaking below 60 must emit IntegerBreakout");
        assert!(!down_em.item.is_bullish);
        assert!(down_em.item.headline.contains("向下失守整数关口 60"));

        // After exiting hysteresis band (59.80 <= 59.85) and 20m integer cooldown, break up -> bullish (is_bullish = true)
        let _ = engine.ingest_ticker(
            &mk_tick("SOLUSDT", 59.80, 61.0, 59.5, 1.02e8, 1_300_000),
            &cfg,
            &mut rules,
        );
        let break_up = engine.ingest_ticker(
            &mk_tick("SOLUSDT", 60.05, 61.0, 59.5, 1.03e8, 1_310_000),
            &cfg,
            &mut rules,
        );
        let up_em = break_up
            .iter()
            .find(|e| e.item.kind == AnomalyKind::IntegerBreakout)
            .expect("SOLUSDT breaking above 60 after cooldown must emit IntegerBreakout");
        assert!(up_em.item.is_bullish);
        assert!(up_em.item.headline.contains("向上突破整数关口 60"));

        // ExtremeFunding: positive funding (long-crowded washout risk) -> bearish (is_bullish = false)
        let pos_fund = engine.ingest_funding_and_oi(
            "DAMDUSDT",
            10.0987,
            0.2301,
            8,
            0.0,
            0.0,
            10_000,
            &cfg,
        );
        let pos_em = pos_fund
            .iter()
            .find(|e| e.item.kind == AnomalyKind::ExtremeFunding)
            .expect("Positive extreme funding must emit ExtremeFunding");
        assert!(!pos_em.item.is_bullish);
        assert!(pos_em.item.headline.contains("+0.2301%"));
        assert!(pos_em.item.detail.contains("正费率极值"));

        // ExtremeFunding: negative funding (short-crowded squeeze risk) -> bullish (is_bullish = true)
        let neg_fund = engine.ingest_funding_and_oi(
            "SOMIUSDT",
            0.1521,
            -0.3022,
            8,
            0.0,
            0.0,
            10_000,
            &cfg,
        );
        let neg_em = neg_fund
            .iter()
            .find(|e| e.item.kind == AnomalyKind::ExtremeFunding)
            .expect("Negative extreme funding must emit ExtremeFunding");
        assert!(neg_em.item.is_bullish);
        assert!(neg_em.item.headline.contains("-0.3022%"));
        assert!(neg_em.item.detail.contains("负费率极值"));
    }

    #[test]
    fn test_elf_engine_prunes_expired_cooldowns_liquidations_and_idle_windows() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        let mut rules = vec![];

        // Seed 200 distinct symbols in windows & liquidations & funding cooldowns at t0 = 100_000
        let t0 = 100_000_i64;
        for i in 0..200 {
            let sym = format!("ALT{i}USDT");
            let _ = engine.ingest_ticker(
                &mk_tick(&sym, 100.0, 105.0, 95.0, 1e6, t0 + (i as i64)),
                &cfg,
                &mut rules,
            );
            let _ = engine.ingest_liquidation(
                &LiquidationOrderTick {
                    symbol: sym.clone(),
                    side: "SELL".into(),
                    price: 100.0,
                    qty: 1500.0,
                    notional_usdt: 150_000.0,
                    timestamp_ms: t0 + (i as i64),
                },
                &cfg,
            );
            let _ = engine.ingest_funding_and_oi(&sym, 100.0, 0.25, 8, 0.0, 0.0, t0, &cfg);
        }

        assert!(
            engine.windows_len() <= MAX_ELF_WINDOWS,
            "windows must remain capped at {MAX_ELF_WINDOWS}, got {}",
            engine.windows_len()
        );
        assert!(engine.liq_cascades_len() > 0);
        assert!(engine.cooldowns_len() >= 200);

        // Advance past liquidation 60s window and 300s symbol cooldown (plus 1h window idle)
        let t_later = t0 + 4_000_000;
        let _ = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 50_000.0, 50_500.0, 49_500.0, 1e9, t_later),
            &cfg,
            &mut rules,
        );

        assert_eq!(
            engine.liq_cascades_len(),
            0,
            "expired >60s liquidation queues must be evicted"
        );
        assert_eq!(
            engine.cooldowns_len(),
            0,
            "expired cooldown entries must be evicted"
        );
        assert_eq!(
            engine.windows_len(),
            1,
            "idle symbol windows (>1h) must be evicted leaving only active BTCUSDT"
        );
    }

    #[test]
    fn test_ingest_funding_and_oi_displays_interval_and_true_annualized() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        // -0.2000% on 4h cycle -> 6 settlements/day * 365 = -438.0% annualized (NOT -219.0%)
        let out = engine.ingest_funding_and_oi("NMRUSDT", 12.5, -0.20, 4, 0.0, 0.0, 10_000, &cfg);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].item.kind, AnomalyKind::ExtremeFunding);
        assert!(
            out[0].item.headline.contains("(4h)"),
            "headline must display settlement interval: {}",
            out[0].item.headline
        );
        assert!(
            out[0].item.detail.contains("-438.0%"),
            "detail must display 4h annualized yield -438.0%: {}",
            out[0].item.detail
        );
    }

    #[test]
    fn test_extreme_funding_suppresses_static_repeat_and_triggers_on_state_change() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default(); // extreme_funding_pct = 0.10, symbol_cooldown_secs = 300

        // 1) Initial entry emits once
        let first = engine.ingest_funding_and_oi("NATGASUSDT", 3.415, -0.5000, 4, 0.0, 0.0, 10_000, &cfg);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].item.kind, AnomalyKind::ExtremeFunding);

        // 2) Same or jittered rate after cooldown (350s and 700s later) must NOT re-emit static noise
        let repeat_same =
            engine.ingest_funding_and_oi("NATGASUSDT", 3.416, -0.5000, 4, 0.0, 0.0, 360_000, &cfg);
        assert!(
            repeat_same.is_empty(),
            "Static extreme funding must not re-emit every cooldown interval"
        );
        let repeat_jitter =
            engine.ingest_funding_and_oi("NATGASUSDT", 3.417, -0.5040, 4, 0.0, 0.0, 720_000, &cfg);
        assert!(
            repeat_jitter.is_empty(),
            "Minor funding jitter must not re-emit"
        );

        // 3) Significant escalation (>= 0.05% worse) after cooldown DOES re-emit
        let escalated =
            engine.ingest_funding_and_oi("NATGASUSDT", 3.420, -0.5600, 4, 0.0, 0.0, 1_080_000, &cfg);
        assert_eq!(escalated.len(), 1, "Significant escalation must emit");

        // 4) Shallow dip inside hysteresis band (0.08%..0.10%) and return must NOT re-emit
        let _ = engine.ingest_funding_and_oi("VANAUSDT", 0.60, -0.1050, 4, 0.0, 0.0, 10_000, &cfg);
        let _ = engine.ingest_funding_and_oi("VANAUSDT", 0.60, -0.0950, 4, 0.0, 0.0, 360_000, &cfg);
        let osc_back =
            engine.ingest_funding_and_oi("VANAUSDT", 0.60, -0.1040, 4, 0.0, 0.0, 720_000, &cfg);
        assert!(
            osc_back.is_empty(),
            "Oscillation within hysteresis band must not re-emit"
        );

        // 5) Full exit (< 0.08%) followed by re-entry after cooldown DOES re-emit
        let _ = engine.ingest_funding_and_oi("VANAUSDT", 0.60, -0.0400, 4, 0.0, 0.0, 1_080_000, &cfg);
        let reenter =
            engine.ingest_funding_and_oi("VANAUSDT", 0.60, -0.1200, 4, 0.0, 0.0, 1_440_000, &cfg);
        assert_eq!(reenter.len(), 1, "Re-entry after full exit must emit");

        // 6) Sign flip (+ <-> -) DOES re-emit
        let flipped =
            engine.ingest_funding_and_oi("VANAUSDT", 0.61, 0.1300, 4, 0.0, 0.0, 1_500_000, &cfg);
        assert_eq!(flipped.len(), 1, "Funding sign flip must emit");
    }

    #[test]
    fn test_integer_breakout_hysteresis_and_cooldown_prevents_oscillation_spam() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default(); // symbol_cooldown_secs = 300
        let mut rules = vec![];

        // 1) Exact boundary touch (59.99 -> 60.0000) must NOT fire IntegerBreakout
        assert!(engine
            .ingest_ticker(
                &mk_tick("SOLUSDT", 59.99, 61.0, 59.0, 1e8, 10_000),
                &cfg,
                &mut rules
            )
            .is_empty());
        let exact_touch = engine.ingest_ticker(
            &mk_tick("SOLUSDT", 60.0000, 61.0, 59.0, 1.001e8, 20_000),
            &cfg,
            &mut rules,
        );
        assert!(
            !exact_touch
                .iter()
                .any(|e| e.item.kind == AnomalyKind::IntegerBreakout),
            "Exact boundary touch 60.0000 without confirmation margin must not emit IntegerBreakout"
        );

        // 2) Confirmed crossing to 60.02 emits once
        let first_up = engine.ingest_ticker(
            &mk_tick("SOLUSDT", 60.02, 61.0, 59.0, 1.002e8, 30_000),
            &cfg,
            &mut rules,
        );
        assert_eq!(
            first_up
                .iter()
                .filter(|e| e.item.kind == AnomalyKind::IntegerBreakout)
                .count(),
            1,
            "Confirmed crossing above 60.0 (59.99 -> 60.0000 -> 60.02) must emit IntegerBreakout once"
        );

        // 3) Narrow oscillation 59.92 ~ 60.02 at 5m24s later (reproducing 14:44:00 -> 14:49:24) must NOT repeat
        let _ = engine.ingest_ticker(
            &mk_tick("SOLUSDT", 59.92, 61.0, 59.0, 1.003e8, 200_000),
            &cfg,
            &mut rules,
        );
        let repeat_5m = engine.ingest_ticker(
            &mk_tick("SOLUSDT", 60.02, 61.0, 59.0, 1.004e8, 354_000),
            &cfg,
            &mut rules,
        );
        assert!(
            !repeat_5m
                .iter()
                .any(|e| e.item.kind == AnomalyKind::IntegerBreakout),
            "Oscillating 59.92~60.02 within 5m24s must not repeat IntegerBreakout"
        );

        // 4) Even after 25 minutes (1_530_000ms), staying inside hysteresis band [59.85, 60.15] must NOT repeat
        let dip_25m = engine.ingest_ticker(
            &mk_tick("SOLUSDT", 59.92, 61.0, 59.0, 1.005e8, 1_520_000),
            &cfg,
            &mut rules,
        );
        assert!(
            !dip_25m
                .iter()
                .any(|e| e.item.kind == AnomalyKind::IntegerBreakout),
            "Dipping to 59.92 inside hysteresis band after 25m must not emit IntegerBreakout"
        );
        let repeat_25m = engine.ingest_ticker(
            &mk_tick("SOLUSDT", 60.02, 61.0, 59.0, 1.006e8, 1_530_000),
            &cfg,
            &mut rules,
        );
        assert!(
            !repeat_25m
                .iter()
                .any(|e| e.item.kind == AnomalyKind::IntegerBreakout),
            "Staying inside hysteresis deadband around 60 must not re-emit even after 25m"
        );

        // 5) Genuine exit beyond hysteresis (<= 59.85, e.g. 59.80) AND past 20m cooldown re-arms level 60
        let exited = engine.ingest_ticker(
            &mk_tick("SOLUSDT", 59.80, 61.0, 59.0, 1.007e8, 1_600_000),
            &cfg,
            &mut rules,
        );
        assert!(
            exited
                .iter()
                .any(|e| e.item.kind == AnomalyKind::IntegerBreakout && !e.item.is_bullish),
            "Genuine break down to 59.80 after 20m cooldown must emit bearish IntegerBreakout"
        );

        // 6) Immediate bounce back across 60 within 20m cooldown after 59.80 must still be suppressed
        let fast_bounce = engine.ingest_ticker(
            &mk_tick("SOLUSDT", 60.20, 61.0, 59.0, 1.008e8, 1_800_000),
            &cfg,
            &mut rules,
        );
        assert!(
            !fast_bounce
                .iter()
                .any(|e| e.item.kind == AnomalyKind::IntegerBreakout),
            "Re-crossing level 60 within 20m cooldown must be suppressed"
        );

        // 7) After waiting 20m+ AND having left hysteresis band (60.20), breaking down again emits
        let valid_next = engine.ingest_ticker(
            &mk_tick("SOLUSDT", 59.95, 61.0, 59.0, 1.009e8, 2_900_000),
            &cfg,
            &mut rules,
        );
        assert!(
            valid_next
                .iter()
                .any(|e| e.item.kind == AnomalyKind::IntegerBreakout && !e.item.is_bullish),
            "Crossing after both 20m cooldown and hysteresis exit must emit IntegerBreakout"
        );
    }

    #[test]
    fn test_integer_breakout_sub_100_boundary_keeps_anchor_and_hysteresis() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        let mut rules = vec![];

        // 1) LTCUSDT drops from 110.5 below $100 (99.5), then rebounds to 101.0 after 20m cooldown:
        //    must NOT emit false bearish 110; must symmetrically emit bearish 100 then bullish 100.
        assert!(engine
            .ingest_ticker(
                &mk_tick("LTCUSDT", 110.5, 112.0, 99.0, 1e8, 10_000),
                &cfg,
                &mut rules,
            )
            .is_empty());
        let below_100 = engine.ingest_ticker(
            &mk_tick("LTCUSDT", 99.5, 112.0, 99.0, 1.01e8, 20_000),
            &cfg,
            &mut rules,
        );
        let down_100 = below_100
            .iter()
            .find(|e| e.item.kind == AnomalyKind::IntegerBreakout)
            .expect("110.5 -> 99.5 must emit bearish IntegerBreakout at 100 (not 110)");
        assert!(!down_100.item.is_bullish);
        assert!(down_100.item.headline.contains("向下失守整数关口 100"));

        let rebound = engine.ingest_ticker(
            &mk_tick("LTCUSDT", 101.0, 112.0, 99.0, 1.02e8, 1_300_000),
            &cfg,
            &mut rules,
        );
        let up_100 = rebound
            .iter()
            .find(|e| e.item.kind == AnomalyKind::IntegerBreakout)
            .expect("99.5 -> 101.0 rebound after 20m cooldown must emit bullish IntegerBreakout at 100");
        assert!(up_100.item.is_bullish);
        assert!(up_100.item.headline.contains("向上突破整数关口 100"));

        // 2) Fresh symbol seeded below $100 (99.5) breaking above $100 (100.5) must emit 100 breakout
        assert!(engine
            .ingest_ticker(
                &mk_tick("AAVEUSDT", 99.5, 102.0, 98.0, 1e8, 10_000),
                &cfg,
                &mut rules,
            )
            .is_empty());
        let aave_up = engine.ingest_ticker(
            &mk_tick("AAVEUSDT", 100.5, 102.0, 98.0, 1.01e8, 20_000),
            &cfg,
            &mut rules,
        );
        assert!(
            aave_up
                .iter()
                .any(|e| e.item.kind == AnomalyKind::IntegerBreakout
                    && e.item.is_bullish
                    && e.item.headline.contains("向上突破整数关口 100")),
            "Fresh symbol 99.5 -> 100.5 must seed anchor at 99.5 and emit 100 breakout"
        );

        // 3) Dipping below $100 (99.5 <= 99.75) updates left_band=true for level 100, so after 20m cooldown 99.5 -> 100.5 re-emits
        let _ = engine.ingest_ticker(
            &mk_tick("AAVEUSDT", 99.5, 102.0, 98.0, 1.02e8, 500_000),
            &cfg,
            &mut rules,
        );
        let aave_rearm = engine.ingest_ticker(
            &mk_tick("AAVEUSDT", 100.5, 102.0, 98.0, 1.03e8, 1_300_000),
            &cfg,
            &mut rules,
        );
        assert!(
            aave_rearm
                .iter()
                .any(|e| e.item.kind == AnomalyKind::IntegerBreakout
                    && e.item.is_bullish
                    && e.item.headline.contains("向上突破整数关口 100")),
            "Sub-$100 excursion must re-arm level 100 hysteresis after 20m cooldown"
        );
    }

    #[test]
    fn test_issue_428_aave_downward_cross_100_symmetry() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        let mut rules = vec![];

        assert!(engine
            .ingest_ticker(
                &mk_tick("AAVEUSDT", 101.0, 102.0, 98.0, 1e8, 10_000),
                &cfg,
                &mut rules,
            )
            .is_empty());

        // On fence just below 100 (99.995) must wait without firing or losing 101.0 anchor
        let fence = engine.ingest_ticker(
            &mk_tick("AAVEUSDT", 99.995, 102.0, 98.0, 1.005e8, 15_000),
            &cfg,
            &mut rules,
        );
        assert!(
            !fence.iter().any(|e| e.item.kind == AnomalyKind::IntegerBreakout),
            "on-fence 99.995 must not prematurely trigger"
        );

        let down = engine.ingest_ticker(
            &mk_tick("AAVEUSDT", 98.5, 102.0, 98.0, 1.01e8, 20_000),
            &cfg,
            &mut rules,
        );
        let down_ev = down
            .iter()
            .find(|e| e.item.kind == AnomalyKind::IntegerBreakout)
            .expect("AAVEUSDT 101.0 -> 98.5 must emit downward 100 IntegerBreakout");
        assert!(!down_ev.item.is_bullish);
        assert!(
            down_ev.item.headline.contains("向下失守整数关口 100"),
            "unexpected headline: {}",
            down_ev.item.headline
        );
    }

    #[test]
    fn test_elf_anomaly_price_formatting_adapts_precision_for_low_price_and_btc() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();

        // 1) Low-price KATUSDT (0.00825): must preserve 6 decimals (0.008250), never truncated to 0.0083
        let kat_fund = engine.ingest_funding_and_oi(
            "KATUSDT",
            0.00825,
            -0.25,
            4,
            4.2,
            10_000_000.0,
            10_000,
            &cfg,
        );
        let fund_item = kat_fund
            .iter()
            .find(|e| e.item.kind == AnomalyKind::ExtremeFunding)
            .expect("KATUSDT extreme funding must emit");
        assert!(
            fund_item.item.detail.contains("标记价 0.008250"),
            "KATUSDT mark_price must not truncate to 4 decimals: {}",
            fund_item.item.detail
        );
        let oi_item = kat_fund
            .iter()
            .find(|e| e.item.kind == AnomalyKind::OiSurge)
            .expect("KATUSDT OI surge must emit");
        assert!(
            oi_item.item.detail.contains("标记价 0.008250"),
            "KATUSDT OI surge mark_price must preserve 6 decimals: {}",
            oi_item.item.detail
        );

        // 2) CKBUSDT rapid pump + stage extreme + price target hit (0.00345 -> 0.00362)
        let mut rules = vec![PriceAlertRule {
            id: "r-ckb".into(),
            symbol: "CKBUSDT".into(),
            condition: PriceCondition::CrossAbove,
            target_price: 0.00355,
            note: "低价突破".into(),
            phone_call_enabled: false,
            one_shot: true,
            enabled: true,
            triggered_at_ms: None,
            created_at_ms: 1_000,
        }];
        let _ = engine.ingest_ticker(
            &mk_tick("CKBUSDT", 0.00345, 0.00350, 0.00330, 2e6, 10_000),
            &cfg,
            &mut rules,
        );
        let ckb_pump = engine.ingest_ticker(
            &mk_tick("CKBUSDT", 0.00362, 0.00362, 0.00330, 2.5e6, 20_000),
            &cfg,
            &mut rules,
        );
        let ckb_target = ckb_pump
            .iter()
            .find(|e| e.item.kind == AnomalyKind::PriceTargetHit)
            .expect("CKBUSDT PriceTargetHit must emit");
        assert!(
            ckb_target.item.headline.contains("0.003550"),
            "CKBUSDT PriceTargetHit headline must preserve 6 decimals: {}",
            ckb_target.item.headline
        );
        assert!(
            ckb_target.item.detail.contains("当前成交价 0.003620"),
            "CKBUSDT PriceTargetHit detail must preserve 6 decimals: {}",
            ckb_target.item.detail
        );
        let ckb_rapid = ckb_pump
            .iter()
            .find(|e| e.item.kind == AnomalyKind::RapidPump)
            .expect("CKBUSDT RapidPump must emit");
        assert!(
            ckb_rapid.item.detail.contains("最新价 0.003620"),
            "CKBUSDT RapidPump detail must preserve 6 decimals: {}",
            ckb_rapid.item.detail
        );
        let ckb_stage = ckb_pump
            .iter()
            .find(|e| e.item.kind == AnomalyKind::StageExtreme)
            .expect("CKBUSDT StageExtreme must emit");
        assert!(
            ckb_stage.item.detail.contains("0.003500 -> 现价 0.003620"),
            "CKBUSDT StageExtreme detail must preserve 6 decimals: {}",
            ckb_stage.item.detail
        );

        // 3) High-price BTCUSDT (89123.3): must format as 89,123.30 without redundant .3000
        let _ = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 86_000.0, 88_000.0, 85_000.0, 1e9, 10_000),
            &cfg,
            &mut rules,
        );
        let btc_pump = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 89_123.3, 89_123.3, 85_000.0, 1.1e9, 20_000),
            &cfg,
            &mut rules,
        );
        let btc_rapid = btc_pump
            .iter()
            .find(|e| e.item.kind == AnomalyKind::RapidPump)
            .expect("BTCUSDT RapidPump must emit");
        assert!(
            btc_rapid.item.detail.contains("最新价 89,123.30 "),
            "BTCUSDT must format as 89,123.30 without .3000: {}",
            btc_rapid.item.detail
        );
        assert!(!btc_rapid.item.detail.contains(".3000"));

        // 4) WhaleTrade & LargeLiquidation on sub-cent KATUSDT
        let kat_whale = engine
            .ingest_agg_trade(
                &AggTradeSample {
                    symbol: "KATUSDT".into(),
                    price: 0.00825,
                    qty: 80_000_000.0,
                    is_buyer_maker: false,
                    timestamp_ms: 30_000,
                },
                &cfg,
            )
            .expect("KATUSDT whale must emit");
        assert!(
            kat_whale.item.detail.contains("成交价 0.008250 · 数量 80,000,000"),
            "KATUSDT WhaleTrade must preserve 6 decimals and clean qty: {}",
            kat_whale.item.detail
        );

        let kat_liq = engine
            .ingest_liquidation(
                &LiquidationOrderTick {
                    symbol: "KATUSDT".into(),
                    side: "SELL".into(),
                    price: 0.00814,
                    qty: 20_000_000.0,
                    notional_usdt: 162_800.0,
                    timestamp_ms: 40_000,
                },
                &cfg,
            )
            .expect("KATUSDT single liquidation must emit");
        assert!(
            kat_liq.item.detail.contains("强平执行价 0.008140 · 数量 20,000,000"),
            "KATUSDT LargeLiquidation must preserve 6 decimals and clean qty: {}",
            kat_liq.item.detail
        );

        // 5) RapidDump, StageExtreme low, IntegerBreakout, VolumeSurge, and LargeLiquidation cascade
        let _ = engine.ingest_ticker(
            &mk_tick("KATUSDT", 0.00850, 0.00860, 0.00820, 1_000_000.0, 60_000),
            &cfg,
            &mut rules,
        );
        for min_i in 1..=3_i64 {
            let _ = engine.ingest_ticker(
                &mk_tick(
                    "KATUSDT",
                    0.00850,
                    0.00860,
                    0.00820,
                    1_000_000.0 + (min_i as f64) * 200_000.0,
                    60_000 + min_i * 60_000,
                ),
                &cfg,
                &mut rules,
            );
        }
        let kat_dump_vol = engine.ingest_ticker(
            &mk_tick("KATUSDT", 0.00815, 0.00860, 0.00820, 2_600_000.0, 300_000),
            &cfg,
            &mut rules,
        );
        let dump_item = kat_dump_vol
            .iter()
            .find(|e| e.item.kind == AnomalyKind::RapidDump)
            .expect("KATUSDT RapidDump must emit");
        assert!(
            dump_item.item.detail.contains("最新价 0.008150"),
            "KATUSDT RapidDump must preserve 6 decimals: {}",
            dump_item.item.detail
        );
        let stage_low_item = kat_dump_vol
            .iter()
            .find(|e| e.item.kind == AnomalyKind::StageExtreme && !e.item.is_bullish)
            .expect("KATUSDT StageExtreme low must emit");
        assert!(
            stage_low_item.item.detail.contains("0.008200 -> 现价 0.008150"),
            "KATUSDT StageExtreme low must preserve 6 decimals: {}",
            stage_low_item.item.detail
        );
        let vol_item = kat_dump_vol
            .iter()
            .find(|e| e.item.kind == AnomalyKind::VolumeSurge)
            .expect("KATUSDT VolumeSurge must emit");
        assert!(
            vol_item.item.detail.contains("最新价 0.008150"),
            "KATUSDT VolumeSurge must preserve 6 decimals: {}",
            vol_item.item.detail
        );

        let _ = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 89_900.0, 91_000.0, 85_000.0, 1.2e9, 30_000),
            &cfg,
            &mut rules,
        );
        let btc_int = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 90_120.3, 91_000.0, 85_000.0, 1.25e9, 40_000),
            &cfg,
            &mut rules,
        );
        let int_item = btc_int
            .iter()
            .find(|e| e.item.kind == AnomalyKind::IntegerBreakout)
            .expect("BTCUSDT IntegerBreakout must emit");
        assert!(
            int_item.item.headline.contains("90,000"),
            "BTCUSDT IntegerBreakout headline must group thousands: {}",
            int_item.item.headline
        );
        assert!(
            int_item.item.detail.contains("最新成交价 90,120.30"),
            "BTCUSDT IntegerBreakout must format as 90,120.30: {}",
            int_item.item.detail
        );

        let cascade = engine
            .ingest_liquidation(
                &LiquidationOrderTick {
                    symbol: "KATUSDT".into(),
                    side: "BUY".into(),
                    price: 0.00825,
                    qty: 65_000_000.0,
                    notional_usdt: 536_250.0,
                    timestamp_ms: 45_000,
                },
                &cfg,
            )
            .expect("KATUSDT cascade liquidation must emit");
        assert!(
            cascade.item.detail.contains("最新强平价 0.008250"),
            "KATUSDT cascade liquidation must preserve 6 decimals: {}",
            cascade.item.detail
        );
    }

    #[test]
    fn test_anomaly_legacy_partial_json_deserializes_with_defaults() {
        let legacy_rule_json = r#"{
            "id": "legacy-rule-1",
            "symbol": "BTCUSDT",
            "condition": "CrossAbove",
            "target_price": 100000.0
        }"#;
        let rule: PriceAlertRule =
            serde_json::from_str(legacy_rule_json).expect("legacy PriceAlertRule must deserialize");
        assert_eq!(rule.id, "legacy-rule-1");
        assert_eq!(rule.symbol, "BTCUSDT");
        assert!((rule.target_price - 100000.0).abs() < 1e-9);
        assert!(rule.enabled);

        let legacy_elf_json = r#"{
            "id": "legacy-elf-1",
            "kind": "RapidPump",
            "symbol": "ETHUSDT",
            "is_bullish": true,
            "headline": "ETH surge",
            "price": 3500.0,
            "timestamp_ms": 123456
        }"#;
        let item: ElfAnomalyItem =
            serde_json::from_str(legacy_elf_json).expect("legacy ElfAnomalyItem must deserialize");
        assert_eq!(item.id, "legacy-elf-1");
        assert_eq!(item.symbol, "ETHUSDT");
        assert!((item.price - 3500.0).abs() < 1e-9);
    }

    #[test]
    fn test_non_positive_timestamp_ticks_are_dropped_without_tainting_cooldowns() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        let mut rules = vec![PriceAlertRule {
            id: "r1".into(),
            symbol: "BTCUSDT".into(),
            condition: PriceCondition::CrossAbove,
            target_price: 50_000.0,
            one_shot: false,
            enabled: true,
            note: String::new(),
            phone_call_enabled: false,
            created_at_ms: 1_000,
            triggered_at_ms: None,
        }];

        // Ticks with event_time_ms <= 0 must be ignored completely and not write a 0 cooldown anchor
        assert!(engine
            .ingest_ticker(&mk_tick("BTCUSDT", 50_100.0, 50_200.0, 49_900.0, 1e9, 0), &cfg, &mut rules)
            .is_empty());
        assert!(engine
            .ingest_ticker(&mk_tick("BTCUSDT", 50_100.0, 50_200.0, 49_900.0, 1e9, -100), &cfg, &mut rules)
            .is_empty());

        // Subsequent valid positive-timestamp tick must still trigger the alert normally
        let hits = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 50_100.0, 50_200.0, 49_900.0, 1e9, 10_000),
            &cfg,
            &mut rules,
        );
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].item.kind, AnomalyKind::PriceTargetHit);

        // Non-finite mark_price or current_oi_usdt must never produce NaN/Inf ElfAnomalyItem
        assert!(engine
            .ingest_funding_and_oi("BTCUSDT", f64::INFINITY, 0.25, 8, 5.0, 1e8, 20_000, &cfg)
            .is_empty());
        assert!(engine
            .ingest_funding_and_oi("BTCUSDT", 90_000.0, 0.01, 8, 5.0, f64::INFINITY, 20_000, &cfg)
            .is_empty());
    }

    #[test]
    fn test_cooldown_extreme_i64_overflow_cannot_bypass_window() {
        // #264: u64::MAX cooldown must clamp instead of wrapping i64 negative and bypassing cooldown
        assert_eq!(cooldown_ms(u64::MAX), 86_400 * 1_000);

        let mut engine = ShortTermElfEngine::default();
        let cfg = AnomalyRuleConfig {
            rapid_move_1m_pct: 2.0,
            symbol_cooldown_secs: u64::MAX,
            ..Default::default()
        };
        let mut rules = Vec::new();
        let _ = engine.ingest_ticker(&mk_tick("BTCUSDT", 100.0, 150.0, 95.0, 1_000_000.0, 10_000), &cfg, &mut rules);
        let first = engine.ingest_ticker(&mk_tick("BTCUSDT", 103.5, 150.0, 95.0, 1_100_000.0, 11_000), &cfg, &mut rules);
        assert!(
            first.iter().any(|e| e.item.kind == AnomalyKind::RapidPump),
            "initial +3.5% surge must emit RapidPump"
        );

        let second = engine.ingest_ticker(&mk_tick("BTCUSDT", 107.0, 150.0, 95.0, 1_200_000.0, 12_000), &cfg, &mut rules);
        assert!(
            second.is_empty(),
            "u64::MAX cooldown must suppress back-to-back emission instead of overflowing i64: {second:?}"
        );
    }

    #[test]
    fn test_coin_m_liquidation_below_threshold_stays_silent_and_large_formats_contracts() {
        let mut engine = ShortTermElfEngine::default();
        let cfg = AnomalyRuleConfig::default();

        // 235 contracts of BTCUSD_PERP = $23,500 (< $100K threshold) -> must NOT emit alert
        let small_coinm = engine.ingest_liquidation(
            &LiquidationOrderTick {
                symbol: "BTCUSD_PERP".into(),
                side: "SELL".into(),
                price: 49_767.4,
                qty: 235.0,
                notional_usdt: 23_500.0,
                timestamp_ms: 1_796_454_000_000,
            },
            &cfg,
        );
        assert!(small_coinm.is_none());

        // 1,500 contracts of BTCUSD_PERP = $150,000 (>= $100K) -> formats quantity in 张
        let large_coinm = engine
            .ingest_liquidation(
                &LiquidationOrderTick {
                    symbol: "BTCUSD_PERP".into(),
                    side: "SELL".into(),
                    price: 50_000.0,
                    qty: 1_500.0,
                    notional_usdt: 150_000.0,
                    timestamp_ms: 1_796_454_005_000,
                },
                &cfg,
            )
            .expect("genuine >=100K COIN-M liquidation must emit");
        assert!(large_coinm.item.headline.contains("$150.0K"));
        assert!(
            large_coinm.item.detail.contains("1,500 张"),
            "detail should label Coin-M qty in 张: {}",
            large_coinm.item.detail
        );

        // Coin-M aggTrade uses contract face value too (235 contracts * $100 = $23,500 < $250K)
        let small_agg = engine.ingest_agg_trade(
            &AggTradeSample {
                symbol: "BTCUSD_PERP".into(),
                price: 50_000.0,
                qty: 235.0,
                is_buyer_maker: false,
                timestamp_ms: 1_796_454_010_000,
            },
            &cfg,
        );
        assert!(small_agg.is_none());
    }

    #[test]
    fn test_volume_surge_taints_multi_minute_silence_gap() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        let mut rules = vec![];

        // Seed initial minute (bucket 1) + 3 clean consecutive 1m buckets (buckets 2, 3, 4) with +100k/min
        for (idx, qv) in [
            1_000_000.0,
            1_100_000.0,
            1_200_000.0,
            1_300_000.0,
        ]
        .into_iter()
        .enumerate()
        {
            let ts = 60_000 * ((idx as i64) + 1);
            let out = engine.ingest_ticker(
                &mk_tick("ALTUSDT", 10.0, 10.5, 9.5, qv, ts),
                &cfg,
                &mut rules,
            );
            assert!(
                !out.iter().any(|e| e.item.kind == AnomalyKind::VolumeSurge),
                "Normal 1m baseline must not emit VolumeSurge at step {idx}"
            );
        }

        // 5-minute silence gap (skip buckets 5, 6, 7, 8), next tick arrives at bucket 9 with +500k accumulated over 5 mins
        let gap_out = engine.ingest_ticker(
            &mk_tick("ALTUSDT", 10.05, 10.5, 9.5, 1_800_000.0, 60_000 * 9),
            &cfg,
            &mut rules,
        );
        assert!(
            !gap_out.iter().any(|e| e.item.kind == AnomalyKind::VolumeSurge),
            "Multi-minute silence gap aggregating 5m volume into 1 bucket must NOT emit false VolumeSurge"
        );

        // Three clean consecutive 1m buckets (10, 11, 12 at +100k) re-establish a 3-minute baseline
        for b in [10_i64, 11, 12] {
            let clean_out = engine.ingest_ticker(
                &mk_tick(
                    "ALTUSDT",
                    10.05 + (b - 9) as f64 * 0.01,
                    10.5,
                    9.5,
                    1_800_000.0 + (b - 9) as f64 * 100_000.0,
                    60_000 * b,
                ),
                &cfg,
                &mut rules,
            );
            assert!(
                !clean_out
                    .iter()
                    .any(|e| e.item.kind == AnomalyKind::VolumeSurge),
                "Normal +100k at bucket {b} must not emit VolumeSurge"
            );
        }

        // A genuine single-minute surge (+600k in bucket 13 vs clean 100k/min baseline) MUST emit VolumeSurge
        let real_surge = engine.ingest_ticker(
            &mk_tick("ALTUSDT", 10.09, 10.5, 9.5, 2_700_000.0, 60_000 * 13),
            &cfg,
            &mut rules,
        );
        assert!(
            real_surge
                .iter()
                .any(|e| e.item.kind == AnomalyKind::VolumeSurge),
            "Genuine single-minute surge after recovering clean baseline must emit VolumeSurge"
        );
    }

    #[test]
    fn test_integer_breakout_tier_boundary_crossing_emits_tier_milestone() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        let mut rules = vec![];

        // 1) SOLUSDT drops across $100 tier boundary (115 -> 95): must report 100, NOT 110
        assert!(engine
            .ingest_ticker(
                &mk_tick("SOLUSDT", 115.0, 120.0, 90.0, 1e8, 10_000),
                &cfg,
                &mut rules,
            )
            .is_empty());
        let sol_drop = engine.ingest_ticker(
            &mk_tick("SOLUSDT", 95.0, 120.0, 90.0, 1.01e8, 20_000),
            &cfg,
            &mut rules,
        );
        let sol_int = sol_drop
            .iter()
            .find(|e| e.item.kind == AnomalyKind::IntegerBreakout)
            .expect("SOLUSDT 115 -> 95 must emit IntegerBreakout");
        assert!(!sol_int.item.is_bullish);
        assert!(
            sol_int.item.headline.contains("向下失守整数关口 100"),
            "SOLUSDT 115 -> 95 must report 100 (not 110): {}",
            sol_int.item.headline
        );

        // 2) Generic symbol drops across $1,000 tier boundary (1050 -> 953): must report 1,000 (not 1,050)
        assert!(engine
            .ingest_ticker(
                &mk_tick("AVAXUSDT", 1_050.0, 1_100.0, 900.0, 1e8, 10_000),
                &cfg,
                &mut rules,
            )
            .is_empty());
        let avax_drop_1k = engine.ingest_ticker(
            &mk_tick("AVAXUSDT", 953.0, 1_100.0, 900.0, 1.01e8, 20_000),
            &cfg,
            &mut rules,
        );
        let avax_int_1k = avax_drop_1k
            .iter()
            .find(|e| e.item.kind == AnomalyKind::IntegerBreakout)
            .expect("AVAXUSDT 1050 -> 953 must emit IntegerBreakout");
        assert!(
            avax_int_1k.item.headline.contains("向下失守整数关口 1,000"),
            "AVAXUSDT 1050 -> 953 must report 1,000: {}",
            avax_int_1k.item.headline
        );

        // 3) Generic symbol drops across $10,000 tier boundary (10,500 -> 9,530): must report 10,000 (not 10,500)
        assert!(engine
            .ingest_ticker(
                &mk_tick("YFIUSDT", 10_500.0, 11_000.0, 9_000.0, 1e8, 10_000),
                &cfg,
                &mut rules,
            )
            .is_empty());
        let yfi_drop_10k = engine.ingest_ticker(
            &mk_tick("YFIUSDT", 9_530.0, 11_000.0, 9_000.0, 1.01e8, 20_000),
            &cfg,
            &mut rules,
        );
        let yfi_int_10k = yfi_drop_10k
            .iter()
            .find(|e| e.item.kind == AnomalyKind::IntegerBreakout)
            .expect("YFIUSDT 10500 -> 9530 must emit IntegerBreakout");
        assert!(
            yfi_int_10k
                .item
                .headline
                .contains("向下失守整数关口 10,000"),
            "YFIUSDT 10500 -> 9530 must report 10,000: {}",
            yfi_int_10k.item.headline
        );
    }

    #[test]
    fn test_ingest_liquidation_rejects_non_positive_timestamp() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();

        let zero_ts = engine.ingest_liquidation(
            &LiquidationOrderTick {
                symbol: "BTCUSDT".into(),
                side: "SELL".into(),
                price: 90_000.0,
                qty: 5.0,
                notional_usdt: 450_000.0,
                timestamp_ms: 0,
            },
            &cfg,
        );
        assert!(zero_ts.is_none());
        assert_eq!(engine.liq_cascades_len(), 0);
        assert_eq!(engine.cooldowns_len(), 0);
    }

    #[test]
    fn test_maybe_prune_non_positive_timestamp_still_enforces_hard_caps() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        for i in 0..150 {
            engine.windows.insert(
                format!("SYM{i}USDT"),
                SymbolWindow {
                    last_price_ts: Some(10_000 + i as i64),
                    ..SymbolWindow::default()
                },
            );
        }
        assert!(engine.windows_len() > MAX_ELF_WINDOWS);
        engine.maybe_prune(0, &cfg);
        assert!(
            engine.windows_len() <= MAX_ELF_WINDOWS,
            "windows must remain capped at {MAX_ELF_WINDOWS} even when maybe_prune is called with non-positive timestamp, got {}",
            engine.windows_len()
        );
    }

    #[test]
    fn test_elf_formats_million_and_billion_usd_with_m_and_b_units() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();

        // 1) Whale trade of $10,331,300 -> must format as $10.33M (never $10331.3K)
        let whale = engine
            .ingest_agg_trade(
                &AggTradeSample {
                    symbol: "ETHUSDT".into(),
                    price: 3_000.0,
                    qty: 10_331_300.0 / 3_000.0,
                    is_buyer_maker: false,
                    timestamp_ms: 100_000,
                },
                &cfg,
            )
            .expect("whale trade must emit");
        assert!(
            whale.item.headline.contains("$10.33M"),
            "expected $10.33M in whale headline, got: {}",
            whale.item.headline
        );
        assert!(!whale.item.headline.contains("10331"));

        // 2) Single liquidation of $1,428,200 -> cascade also triggers ($1.43M), both must use M
        let cascade1 = engine
            .ingest_liquidation(
                &LiquidationOrderTick {
                    symbol: "ETHUSDT".into(),
                    side: "SELL".into(),
                    price: 3_000.0,
                    qty: 1_428_200.0 / 3_000.0,
                    notional_usdt: 1_428_200.0,
                    timestamp_ms: 200_000,
                },
                &cfg,
            )
            .expect("cascade liquidation must emit");
        assert!(
            cascade1.item.headline.contains("$1.43M"),
            "expected $1.43M in cascade headline, got: {}",
            cascade1.item.headline
        );
        assert!(
            cascade1.item.detail.contains("$1.43M"),
            "expected $1.43M in cascade detail, got: {}",
            cascade1.item.detail
        );

        // 3) Single liquidation above single_liq_usdt when cascade is set higher: $1,254,900 -> $1.25M
        let cfg_high_cascade = AnomalyRuleConfig {
            cascade_liq_60s_usdt: 50_000_000.0,
            ..cfg
        };
        let single = engine
            .ingest_liquidation(
                &LiquidationOrderTick {
                    symbol: "BTCUSDT".into(),
                    side: "BUY".into(),
                    price: 90_000.0,
                    qty: 1_254_900.0 / 90_000.0,
                    notional_usdt: 1_254_900.0,
                    timestamp_ms: 300_000,
                },
                &cfg_high_cascade,
            )
            .expect("single large liquidation must emit");
        assert!(
            single.item.headline.contains("$1.25M"),
            "expected $1.25M in single liq headline, got: {}",
            single.item.headline
        );

        // 4) OI surge with $1.234B OI -> $1.23B (not $1234.00M)
        let oi_items = engine.ingest_funding_and_oi(
            "BTCUSDT",
            90_000.0,
            0.01,
            8,
            4.5,
            1_234_000_000.0,
            400_000,
            &cfg,
        );
        let oi_ev = oi_items
            .iter()
            .find(|e| e.item.kind == AnomalyKind::OiSurge)
            .expect("OI surge must emit");
        assert!(
            oi_ev.item.detail.contains("$1.23B"),
            "expected $1.23B in OI surge detail, got: {}",
            oi_ev.item.detail
        );
    }

    #[test]
    fn test_ingest_ticker_stale_tick_does_not_trigger_price_alert_or_exhaust_one_shot() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();

        // 1) Seed latest WS price at ts = 20_000 (price = 95_000)
        assert!(engine
            .ingest_ticker(
                &mk_tick("BTCUSDT", 95_000.0, 96_000.0, 94_500.0, 1.0e9, 20_000),
                &cfg,
                &mut [],
            )
            .is_empty());

        // 2) User sets a one-shot phone alert below 94_000
        let mut rules = vec![PriceAlertRule {
            id: "prule-stale-guard".into(),
            symbol: "BTCUSDT".into(),
            condition: PriceCondition::CrossBelow,
            target_price: 94_000.0,
            note: "跌破94000".into(),
            phone_call_enabled: true,
            one_shot: true,
            enabled: true,
            created_at_ms: 20_100,
            triggered_at_ms: None,
        }];

        // 3) Out-of-order older REST snapshot (ts = 19_000 < 20_000) with price = 93_500 arrives late
        let stale_emissions = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 93_500.0, 96_000.0, 93_000.0, 0.98e9, 19_000),
            &cfg,
            &mut rules,
        );
        assert!(
            stale_emissions.is_empty(),
            "stale out-of-order tick must not trigger PriceAlertRule, got: {stale_emissions:?}"
        );
        assert!(
            rules[0].enabled,
            "one-shot rule must stay enabled when stale tick arrives"
        );
        assert!(
            rules[0].triggered_at_ms.is_none(),
            "triggered_at_ms must stay None for stale tick"
        );

        // 4) Fresh tick at ts = 21_000 crossing below 94_000 DOES trigger cleanly
        let fresh_emissions = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 93_800.0, 96_000.0, 93_500.0, 1.02e9, 21_000),
            &cfg,
            &mut rules,
        );
        assert_eq!(
            fresh_emissions
                .iter()
                .filter(|e| e.item.kind == AnomalyKind::PriceTargetHit)
                .count(),
            1,
            "fresh tick crossing below target must trigger PriceTargetHit"
        );
        assert!(!rules[0].enabled);
    }

    #[test]
    fn test_anomaly_kind_unknown_variant_falls_back_cleanly() {
        let parsed: AnomalyKind =
            serde_json::from_str(r#""FutureOrderbookSpoof""#).expect("unknown AnomalyKind");
        assert_eq!(parsed, AnomalyKind::RapidPump);
        assert!(serde_json::from_str::<AnomalyKind>("123").is_err());
    }

    #[test]
    fn test_price_condition_unknown_variant_falls_back_cleanly() {
        let parsed: PriceCondition =
            serde_json::from_str(r#""TouchBand""#).expect("unknown PriceCondition");
        assert_eq!(parsed, PriceCondition::CrossAbove);
        assert!(serde_json::from_str::<PriceCondition>("123").is_err());
    }

    #[test]
    fn test_issue_600_host_clock_ahead_by_2h_does_not_wipe_windows_or_cooldowns() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        let mut rules = vec![];
        let t0 = 1_700_000_000_000_i64;

        // Seed 1m/5m price window & rapid move cooldown at exchange UTC t0
        assert!(engine
            .ingest_ticker(
                &mk_tick("BTCUSDT", 50_000.0, 50_500.0, 49_500.0, 1e9, t0),
                &cfg,
                &mut rules
            )
            .is_empty());
        let rapid = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 51_500.0, 51_600.0, 49_500.0, 1.05e9, t0 + 10_000),
            &cfg,
            &mut rules,
        );
        assert!(
            rapid.iter().any(|e| e.item.kind == AnomalyKind::RapidPump),
            "initial rapid pump must fire and claim cooldown"
        );

        // Seed active liquidation cascade bucket at t0 + 10s
        let _ = engine.ingest_liquidation(
            &LiquidationOrderTick {
                symbol: "BTCUSDT".into(),
                side: "SELL".into(),
                price: 51_000.0,
                qty: 5.0,
                notional_usdt: 255_000.0,
                timestamp_ms: t0 + 10_000,
            },
            &cfg,
        );
        assert_eq!(engine.windows_len(), 1);
        assert_eq!(engine.liq_cascades_len(), 1);
        assert!(engine.cooldowns_len() >= 1);

        // Derivatives batch arrives using skewed local host clock (+2h ahead of exchange UTC)
        let skewed_host_now_ms = t0 + 2 * 3_600_000;
        let _ = engine.ingest_funding_and_oi(
            "ETHUSDT",
            3_000.0,
            0.01,
            8,
            0.0,
            0.0,
            skewed_host_now_ms,
            &cfg,
        );

        assert_eq!(
            engine.windows_len(),
            1,
            "skewed local clock (+2h) in ingest_funding_and_oi must NOT wipe active market windows"
        );
        assert_eq!(
            engine.liq_cascades_len(),
            1,
            "skewed local clock (+2h) must NOT wipe active liquidation cascades"
        );
        assert!(
            engine.cooldowns_len() >= 1,
            "skewed local clock (+2h) must NOT wipe active cooldowns"
        );

        // Another rapid move 20s later in exchange UTC must still respect cooldown
        let repeat_rapid = engine.ingest_ticker(
            &mk_tick("BTCUSDT", 53_500.0, 53_600.0, 49_500.0, 1.1e9, t0 + 30_000),
            &cfg,
            &mut rules,
        );
        assert!(
            !repeat_rapid
                .iter()
                .any(|e| e.item.kind == AnomalyKind::RapidPump),
            "rapid pump cooldown must survive skewed derivatives batch"
        );
    }

    #[test]
    fn test_issue_640_subnormal_price_does_not_emit_inf_rapid_move() {
        let mut engine = ShortTermElfEngine::new();
        let cfg = AnomalyRuleConfig::default();
        let mut rules = Vec::new();
        let t0 = 1_750_000_000_000;

        // Tick 0: anomalous subnormal price ~1e-308
        let _ = engine.ingest_ticker(
            &mk_tick("SUBUSDT", 1e-308, 1e-308, 1e-308, 1e6, t0),
            &cfg,
            &mut rules,
        );
        // Tick 1: normal price 100.0 -> (100.0 - 1e-308) / 1e-308 * 100.0 overflows f64 to +inf
        let emissions = engine.ingest_ticker(
            &mk_tick("SUBUSDT", 100.0, 100.0, 1e-308, 1e6, t0 + 1_000),
            &cfg,
            &mut rules,
        );
        for e in &emissions {
            assert!(
                !e.item.headline.contains("inf") && !e.item.headline.contains("NaN"),
                "headline must never contain +inf/NaN: {}",
                e.item.headline
            );
            if let Some(d) = e.item.delta_pct {
                assert!(d.is_finite(), "delta_pct must be finite, got {d}");
            }
        }
        assert!(
            !emissions.iter().any(|e| e.item.kind == AnomalyKind::RapidPump),
            "non-finite overflow rapid move must not emit RapidPump"
        );
    }
}
