use crate::backtest::{
    apply_fill_slippage, compute_2r_target, compute_partial_2r_split, compute_roe_margin_basis,
    compute_trade_settlement_with_funding, did_breakeven_ratchet_stop_trigger_same_bar,
    funding_ts_for_bar, is_valid_pyramid_add, ratchet_breakeven_stop_with_funding,
    SimulatedTrade, FUNDING_INTERVAL_MS, FUNDING_RATE_8H,
};
use crate::risk::{RiskGuard, StrategyConfig, StrategyPreset, StrategyRiskConfig};
use crate::strategies::{evaluate_signal_at_with_mode, MarketRegime, SignalAction};
use crate::testnet::{TestnetBalanceInfo, TestnetPosition};
use bcm_core::{
    default_symbol_trade_spec, effective_precision, quantize_to_step, KlineBar, PositionSideLabel,
    SymbolTradeSpec,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
#[cfg(feature = "ts-export")]
use ts_rs::TS;

pub const TAKER_FEE_RATE: f64 = 0.0005;
const MAX_CLOSED_TRADES: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct AutoPosition {
    pub symbol: String,
    pub side: PositionSideLabel,
    pub qty: f64,
    pub entry_price: f64,
    pub mark_price: f64,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub initial_stop: f64,
    pub stop_price: f64,
    pub take_profit_price: Option<f64>,
    pub liquidation_price: f64,
    pub leverage: u32,
    pub margin_used_usdt: f64,
    pub unrealized_pnl_usdt: f64,
    pub pyramid_count: u32,
    #[serde(default)]
    pub partial_taken: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub opened_at_ms: i64,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub entry_fee_usdt: f64,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub opened_bar_open_time_ms: Option<i64>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub entry_mode: Option<StrategyPreset>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub last_funding_bucket: Option<i64>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub funding_fee_usdt: f64,
}

impl AutoPosition {
    pub fn effective_initial_stop(&self) -> f64 {
        if self.initial_stop.is_finite() && self.initial_stop > 0.0 {
            self.initial_stop
        } else {
            self.stop_price
        }
    }
}

impl Default for AutoPosition {
    fn default() -> Self {
        Self {
            symbol: String::new(),
            side: PositionSideLabel::Long,
            qty: 0.0,
            entry_price: 0.0,
            mark_price: 0.0,
            initial_stop: 0.0,
            stop_price: 0.0,
            take_profit_price: None,
            liquidation_price: 0.0,
            leverage: 1,
            margin_used_usdt: 0.0,
            unrealized_pnl_usdt: 0.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 0,
            entry_fee_usdt: 0.0,
            opened_bar_open_time_ms: None,
            entry_mode: None,
            last_funding_bucket: None,
            funding_fee_usdt: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PaperLedgerSnapshot {
    pub day_bucket: i64,
    pub available_margin_usdt: f64,
    pub daily_anchor_equity_usdt: f64,
    pub circuit_breaker_reason: Option<String>,
    pub persistent_breaker_lock: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct PaperPortfolio {
    pub initial_capital_usdt: f64,
    pub available_margin_usdt: f64,
    pub equity_usdt: f64,
    pub daily_anchor_equity_usdt: f64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub last_day_bucket: i64,
    pub circuit_breaker_reason: Option<String>,
    pub kill_switch_triggered: bool,
    pub open_positions: Vec<AutoPosition>,
    pub closed_trades: Vec<SimulatedTrade>,
    pub last_regime: MarketRegime,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub last_bar_open_time_ms: HashMap<String, i64>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub next_trade_seq: u64,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub testnet_balance_synced: bool,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub testnet_unpnl_in_avail: f64,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub testnet_cross_unpnl_tracked: bool,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub testnet_external_locked_usdt: f64,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub paper_saved_ledger: Option<PaperLedgerSnapshot>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub testnet_saved_ledger: Option<PaperLedgerSnapshot>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub testnet_saved_breaker: Option<(i64, String)>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub testnet_saved_breaker_persistent: bool,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub last_breaker_day_bucket: Option<i64>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub persistent_breaker_lock: bool,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub pending_testnet_closes: Vec<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(skip))]
    pub pending_testnet_tp_cancels: Vec<String>,
}

impl Default for PaperPortfolio {
    fn default() -> Self {
        Self::new(1_000.0, 0)
    }
}

enum PriceTriggerOutcome {
    None,
    Partial2R(String),
    Closed(String),
}

impl PaperPortfolio {
    pub fn new(initial_capital_usdt: f64, now_ms: i64) -> Self {
        let cap = crate::risk::sanitize_initial_capital(initial_capital_usdt);
        Self {
            initial_capital_usdt: cap,
            available_margin_usdt: cap,
            equity_usdt: cap,
            daily_anchor_equity_usdt: cap,
            last_day_bucket: now_ms / 86_400_000,
            circuit_breaker_reason: None,
            kill_switch_triggered: false,
            open_positions: Vec::new(),
            closed_trades: Vec::new(),
            last_regime: MarketRegime::Warmup,
            last_bar_open_time_ms: HashMap::new(),
            next_trade_seq: 0,
            testnet_balance_synced: false,
            testnet_unpnl_in_avail: 0.0,
            testnet_cross_unpnl_tracked: false,
            testnet_external_locked_usdt: 0.0,
            paper_saved_ledger: None,
            testnet_saved_ledger: None,
            testnet_saved_breaker: None,
            testnet_saved_breaker_persistent: false,
            last_breaker_day_bucket: None,
            persistent_breaker_lock: false,
            pending_testnet_closes: Vec::new(),
            pending_testnet_tp_cancels: Vec::new(),
        }
    }

    pub fn trigger_circuit_breaker(&mut self, reason: String) {
        if self.circuit_breaker_reason.is_some() && self.has_persistent_breaker_lock() {
            return;
        }
        self.circuit_breaker_reason = Some(bcm_core::sanitize_error_for_ui(&reason));
        self.last_breaker_day_bucket = Some(self.last_day_bucket);
    }

    /// Triggers a system/reconciliation fault circuit breaker that must stay locked
    /// across UTC midnight until explicitly reset after manual verification.
    pub fn trigger_persistent_circuit_breaker(&mut self, reason: String) {
        self.persistent_breaker_lock = true;
        self.trigger_circuit_breaker(reason);
    }

    pub fn is_persistent_system_breaker_reason(reason: &str) -> bool {
        reason.contains("同步失败")
            || reason.contains("对账")
            || reason.contains("Kill Switch")
            || reason.contains("人工核")
            || reason.contains("补偿平仓均失败")
    }

    pub fn has_persistent_breaker_lock(&self) -> bool {
        self.kill_switch_triggered
            || self.persistent_breaker_lock
            || self
                .circuit_breaker_reason
                .as_deref()
                .is_some_and(Self::is_persistent_system_breaker_reason)
    }

    fn queue_unique_upper<I, S>(target: &mut Vec<String>, symbols: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for raw in symbols {
            let upper = raw.as_ref().trim().to_ascii_uppercase();
            if !upper.is_empty() && !target.contains(&upper) {
                target.push(upper);
            }
        }
    }

    fn remove_upper<I, S>(target: &mut Vec<String>, symbols: I) -> bool
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let remove_set: HashSet<String> = symbols
            .into_iter()
            .map(|s| s.as_ref().trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .collect();
        if remove_set.is_empty() {
            return false;
        }
        let before = target.len();
        target.retain(|s| !remove_set.contains(&s.to_ascii_uppercase()));
        target.len() != before
    }

    pub fn queue_pending_testnet_closes<I, S>(&mut self, symbols: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::queue_unique_upper(&mut self.pending_testnet_closes, symbols);
    }

    pub fn remove_pending_testnet_closes<I, S>(&mut self, symbols: I) -> bool
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::remove_upper(&mut self.pending_testnet_closes, symbols)
    }

    pub fn queue_pending_testnet_tp_cancels<I, S>(&mut self, symbols: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::queue_unique_upper(&mut self.pending_testnet_tp_cancels, symbols);
    }

    pub fn remove_pending_testnet_tp_cancels<I, S>(&mut self, symbols: I) -> bool
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::remove_upper(&mut self.pending_testnet_tp_cancels, symbols)
    }

    fn alloc_trade_id(&mut self, now_ms: i64) -> String {
        self.next_trade_seq = self.next_trade_seq.saturating_add(1);
        format!("paper-{now_ms}-{}", self.next_trade_seq)
    }

    /// Returns false if persisted portfolio state contains corrupted/out-of-bounds floats.
    pub fn is_sane(&self) -> bool {
        let cap_limit = crate::risk::MAX_INITIAL_CAPITAL_USDT * 100.0;
        let scalars_ok = self.initial_capital_usdt.is_finite()
            && self.initial_capital_usdt >= crate::risk::MIN_INITIAL_CAPITAL_USDT
            && self.initial_capital_usdt <= crate::risk::MAX_INITIAL_CAPITAL_USDT
            && self.available_margin_usdt.is_finite()
            && self.available_margin_usdt >= 0.0
            && self.available_margin_usdt <= cap_limit
            && self.equity_usdt.is_finite()
            && self.equity_usdt >= 0.0
            && self.equity_usdt <= cap_limit
            && self.daily_anchor_equity_usdt.is_finite()
            && self.daily_anchor_equity_usdt >= 0.0
            && self.daily_anchor_equity_usdt <= cap_limit
            && self.testnet_unpnl_in_avail.is_finite()
            && self.testnet_external_locked_usdt.is_finite()
            && self.testnet_external_locked_usdt >= 0.0;
        let positions_ok = self.open_positions.iter().all(|p| {
            p.qty.is_finite()
                && p.qty > 0.0
                && p.entry_price.is_finite()
                && p.entry_price > 0.0
                && p.mark_price.is_finite()
                && p.mark_price > 0.0
                && p.initial_stop.is_finite()
                && p.initial_stop >= 0.0
                && p.stop_price.is_finite()
                && p.stop_price > 0.0
                && p.take_profit_price.is_none_or(|tp| tp.is_finite() && tp > 0.0)
                && p.leverage >= 1
                && p.margin_used_usdt.is_finite()
                && p.margin_used_usdt >= 0.0
                && p.unrealized_pnl_usdt.is_finite()
                && p.entry_fee_usdt.is_finite()
                && p.entry_fee_usdt >= 0.0
                && p.funding_fee_usdt.is_finite()
        });
        let closed_trades_ok = self.closed_trades.len() <= MAX_CLOSED_TRADES
            && self.closed_trades.iter().all(|t| {
                t.entry_price.is_finite()
                    && t.entry_price >= 0.0
                    && t.exit_price.is_finite()
                    && t.exit_price >= 0.0
                    && t.qty.is_finite()
                    && t.qty >= 0.0
                    && t.pnl_usdt.is_finite()
                    && t.pnl_pct.is_finite()
                    && t.fee_usdt.is_finite()
                    && t.fee_usdt >= 0.0
            });
        scalars_ok && positions_ok && closed_trades_ok
    }

    pub fn has_processed_bar(&self, symbol: &str, bar_open_time_ms: i64) -> bool {
        let sym_key = symbol.to_ascii_uppercase();
        self.last_bar_open_time_ms
            .get(&sym_key)
            .is_some_and(|&prev_ts| bar_open_time_ms <= prev_ts)
    }

    pub fn mark_bar_processed(&mut self, symbol: &str, bar_open_time_ms: i64) {
        self.last_bar_open_time_ms
            .insert(symbol.to_ascii_uppercase(), bar_open_time_ms);
    }

    pub fn prune_last_bar_symbols(&mut self, active_symbols: &[String]) {
        let keep: HashSet<String> = active_symbols
            .iter()
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .collect();
        let open_syms: HashSet<String> = self
            .open_positions
            .iter()
            .map(|p| p.symbol.to_ascii_uppercase())
            .collect();
        self.last_bar_open_time_ms
            .retain(|sym, _| keep.contains(sym) || open_syms.contains(sym));
    }

    /// Periodically prunes expired dynamic radar symbols from `last_bar_open_time_ms` while
    /// preserving active watchlist/radar symbols, open positions, and recently seen dynamic symbols
    /// (`ts >= min_keep_ts_ms`) so flickering candidates do not re-trigger the same closed candle.
    pub fn prune_stale_dynamic_bar_symbols(
        &mut self,
        active_symbols: &[String],
        min_keep_ts_ms: i64,
    ) -> usize {
        const MAX_TRACKED_SYMBOLS: usize = 64;
        let before = self.last_bar_open_time_ms.len();
        let keep: HashSet<String> = active_symbols
            .iter()
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .collect();
        let open_syms: HashSet<String> = self
            .open_positions
            .iter()
            .map(|p| p.symbol.to_ascii_uppercase())
            .collect();
        self.last_bar_open_time_ms.retain(|sym, ts| {
            keep.contains(sym) || open_syms.contains(sym) || *ts >= min_keep_ts_ms
        });
        if self.last_bar_open_time_ms.len() > MAX_TRACKED_SYMBOLS {
            let mut extras: Vec<(String, i64)> = self
                .last_bar_open_time_ms
                .iter()
                .filter(|(sym, _)| !keep.contains(*sym) && !open_syms.contains(*sym))
                .map(|(sym, ts)| (sym.clone(), *ts))
                .collect();
            let protected = self.last_bar_open_time_ms.len() - extras.len();
            let allow_extras = MAX_TRACKED_SYMBOLS.saturating_sub(protected);
            if extras.len() > allow_extras {
                extras.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
                let to_drop = extras.len() - allow_extras;
                for (sym, _) in extras.into_iter().take(to_drop) {
                    self.last_bar_open_time_ms.remove(&sym);
                }
            }
        }
        before.saturating_sub(self.last_bar_open_time_ms.len())
    }

    pub fn refresh_equity(&mut self) {
        let locked: f64 = self.open_positions.iter().map(|p| p.margin_used_usdt).sum();
        let unr: f64 = self
            .open_positions
            .iter()
            .map(|p| p.unrealized_pnl_usdt)
            .sum();
        let avail_ex_unpnl = if self.testnet_unpnl_in_avail.is_finite() {
            self.available_margin_usdt - self.testnet_unpnl_in_avail
        } else {
            self.available_margin_usdt
        };
        let raw_equity = avail_ex_unpnl + locked + unr;
        if raw_equity.is_finite() {
            self.equity_usdt = raw_equity.max(0.0);
        }
    }

    fn apply_settled_margin_and_unpnl(
        &mut self,
        margin_released: f64,
        cash_delta: f64,
    ) -> f64 {
        let delta = (if margin_released.is_finite() {
            margin_released
        } else {
            0.0
        }) + (if cash_delta.is_finite() {
            cash_delta
        } else {
            0.0
        });
        if !self.testnet_cross_unpnl_tracked {
            self.testnet_unpnl_in_avail = 0.0;
            let raw_avail = self.available_margin_usdt + delta;
            let next_avail = raw_avail.max(0.0);
            self.available_margin_usdt = next_avail;
            return next_avail - raw_avail;
        }
        let prev_baked = if self.testnet_unpnl_in_avail.is_finite() {
            self.testnet_unpnl_in_avail
        } else {
            0.0
        };
        // Keep signed wallet-minus-locked cash without clamping to 0: under cross margin,
        // positive unrealized PnL can fund additional margin so (available - baked) < 0.
        let prev_free_wallet = self.available_margin_usdt - prev_baked;
        let new_free_wallet = prev_free_wallet + delta;
        let rem_unr: f64 = self
            .open_positions
            .iter()
            .filter(|p| p.unrealized_pnl_usdt.is_finite())
            .map(|p| p.unrealized_pnl_usdt)
            .sum();
        let ext_locked = if self.testnet_external_locked_usdt.is_finite()
            && self.testnet_external_locked_usdt > 0.0
        {
            self.testnet_external_locked_usdt
        } else {
            0.0
        };
        let new_baked = if self.open_positions.is_empty() && ext_locked <= 0.0 {
            0.0
        } else {
            (rem_unr - ext_locked).max(-new_free_wallet)
        };
        let raw_avail = new_free_wallet + new_baked;
        let next_avail = raw_avail.max(0.0);
        self.testnet_unpnl_in_avail = new_baked;
        self.available_margin_usdt = next_avail;
        next_avail - raw_avail
    }

    fn cross_collateral_for_symbol(&self, symbol: &str, pos_margin: f64) -> f64 {
        let baked = if self.testnet_unpnl_in_avail.is_finite() {
            self.testnet_unpnl_in_avail
        } else {
            0.0
        };
        let avail_ex_unpnl = self.available_margin_usdt - baked;
        let other_equity_above_mmr: f64 = self
            .open_positions
            .iter()
            .filter(|p| !p.symbol.eq_ignore_ascii_case(symbol))
            .map(|p| {
                let mmr = if p.mark_price.is_finite() && p.qty.is_finite() {
                    0.004 * p.mark_price * p.qty
                } else {
                    0.0
                };
                p.margin_used_usdt + p.unrealized_pnl_usdt - mmr
            })
            .sum();
        avail_ex_unpnl + pos_margin + other_equity_above_mmr
    }

    fn estimate_cross_liq_for_pos(
        side: PositionSideLabel,
        qty: f64,
        entry_price: f64,
        cross_collateral_usdt: f64,
    ) -> Option<f64> {
        if !qty.is_finite()
            || qty <= 0.0
            || !entry_price.is_finite()
            || entry_price <= 0.0
            || !cross_collateral_usdt.is_finite()
        {
            return None;
        }
        if cross_collateral_usdt > 0.0 {
            RiskGuard::estimate_cross_liq_price(side, qty, entry_price, cross_collateral_usdt)
        } else {
            let mmr = 0.004_f64;
            let col_per_unit = cross_collateral_usdt / qty;
            match side {
                PositionSideLabel::Long => {
                    Some(((entry_price - col_per_unit) / (1.0 - mmr)).max(0.0))
                }
                PositionSideLabel::Short => {
                    Some(((entry_price + col_per_unit) / (1.0 + mmr)).max(0.0))
                }
            }
        }
    }

    pub fn refresh_all_cross_liq_prices(&mut self) {
        let liq_updates: Vec<(usize, f64)> = self
            .open_positions
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let col = self.cross_collateral_for_symbol(&p.symbol, p.margin_used_usdt);
                Self::estimate_cross_liq_for_pos(p.side, p.qty, p.entry_price, col)
                    .map(|l| (i, l))
            })
            .collect();
        for (i, l) in liq_updates {
            self.open_positions[i].liquidation_price = l;
        }
    }

    fn apply_funding_if_due(&mut self, symbol: &str, ts_ms: i64, ref_price: f64) {
        if ts_ms <= 0 || self.testnet_balance_synced {
            return;
        }
        let cur_bucket = ts_ms / FUNDING_INTERVAL_MS;
        let Some(idx) = self
            .open_positions
            .iter()
            .position(|p| p.symbol.eq_ignore_ascii_case(symbol))
        else {
            return;
        };
        let Some(prev_bucket) = self.open_positions[idx].last_funding_bucket else {
            self.open_positions[idx].last_funding_bucket = Some(cur_bucket);
            return;
        };
        if cur_bucket <= prev_bucket {
            return;
        }
        let periods = (cur_bucket - prev_bucket).clamp(0, 90);
        let px = if ref_price.is_finite() && ref_price > 0.0 {
            ref_price
        } else if self.open_positions[idx].mark_price.is_finite()
            && self.open_positions[idx].mark_price > 0.0
        {
            self.open_positions[idx].mark_price
        } else {
            self.open_positions[idx].entry_price
        };
        let raw_funding = px * self.open_positions[idx].qty * FUNDING_RATE_8H * (periods as f64);
        if raw_funding.is_finite() && raw_funding > 0.0 {
            match self.open_positions[idx].side {
                PositionSideLabel::Long => {
                    let mut paid_cash = 0.0;
                    if !self.testnet_cross_unpnl_tracked {
                        paid_cash = raw_funding.min(self.available_margin_usdt.max(0.0));
                        self.available_margin_usdt =
                            (self.available_margin_usdt - paid_cash).max(0.0);
                    }
                    let rem = (raw_funding - paid_cash).max(0.0);
                    let paid_margin = rem.min(self.open_positions[idx].margin_used_usdt.max(0.0));
                    self.open_positions[idx].margin_used_usdt =
                        (self.open_positions[idx].margin_used_usdt - paid_margin).max(0.0);
                    self.open_positions[idx].funding_fee_usdt += paid_cash + paid_margin;
                }
                PositionSideLabel::Short => {
                    self.apply_settled_margin_and_unpnl(0.0, raw_funding);
                    self.open_positions[idx].funding_fee_usdt -= raw_funding;
                }
            }
        }
        self.open_positions[idx].last_funding_bucket = Some(cur_bucket);
        self.refresh_equity();
        self.refresh_all_cross_liq_prices();
    }

    pub fn update_mark_price(&mut self, symbol: &str, mark_price: f64) {
        if !mark_price.is_finite() || mark_price <= 0.0 {
            return;
        }
        for pos in &mut self.open_positions {
            if pos.symbol.eq_ignore_ascii_case(symbol) {
                pos.mark_price = mark_price;
                pos.unrealized_pnl_usdt = match pos.side {
                    PositionSideLabel::Long => (mark_price - pos.entry_price) * pos.qty,
                    PositionSideLabel::Short => (pos.entry_price - mark_price) * pos.qty,
                };
            }
        }
        self.refresh_equity();
        self.refresh_all_cross_liq_prices();
    }

    #[allow(clippy::too_many_arguments)]
    fn partial_close_symbol_for_2r(
        &mut self,
        symbol: &str,
        raw_exit_price: f64,
        half_qty: f64,
        remaining_qty: f64,
        reason: &str,
        now_ms: i64,
    ) -> Option<(f64, f64)> {
        let idx = self
            .open_positions
            .iter()
            .position(|p| p.symbol.eq_ignore_ascii_case(symbol))?;
        let pos_snapshot = self.open_positions[idx].clone();
        let safe_raw_exit = if raw_exit_price.is_finite() && raw_exit_price > 0.0 {
            raw_exit_price
        } else if pos_snapshot.mark_price.is_finite() && pos_snapshot.mark_price > 0.0 {
            pos_snapshot.mark_price
        } else {
            pos_snapshot.entry_price
        };
        let half_frac = (half_qty / pos_snapshot.qty.max(1e-12)).clamp(0.0, 1.0);
        let half_margin = if pos_snapshot.margin_used_usdt.is_finite() {
            pos_snapshot.margin_used_usdt * half_frac
        } else {
            0.0
        };
        let half_entry_fee = if pos_snapshot.entry_fee_usdt.is_finite() && pos_snapshot.entry_fee_usdt >= 0.0 {
            pos_snapshot.entry_fee_usdt * half_frac
        } else {
            0.0
        };
        let half_funding_fee = if pos_snapshot.funding_fee_usdt.is_finite() {
            pos_snapshot.funding_fee_usdt * half_frac
        } else {
            0.0
        };
        let exit_px = apply_fill_slippage(safe_raw_exit, pos_snapshot.side == PositionSideLabel::Short);
        let settlement = compute_trade_settlement_with_funding(
            pos_snapshot.side,
            pos_snapshot.entry_price,
            exit_px,
            half_qty,
            half_entry_fee,
            half_funding_fee,
        );
        let safe_net_pnl = if settlement.net_pnl_usdt.is_finite() {
            settlement.net_pnl_usdt
        } else {
            0.0
        };
        let safe_cash_delta = if settlement.cash_delta_pnl_usdt.is_finite() {
            settlement.cash_delta_pnl_usdt
        } else {
            0.0
        };
        let safe_fee = if settlement.total_fee_usdt.is_finite() {
            settlement.total_fee_usdt
        } else {
            0.0
        };
        let new_stop = {
            let pos = &mut self.open_positions[idx];
            pos.qty = remaining_qty;
            pos.margin_used_usdt = (pos.margin_used_usdt - half_margin).max(0.0);
            pos.entry_fee_usdt = (pos.entry_fee_usdt - half_entry_fee).max(0.0);
            pos.funding_fee_usdt -= half_funding_fee;
            pos.partial_taken = true;
            let t2r = compute_2r_target(pos.side, pos.entry_price, pos.effective_initial_stop());
            pos.stop_price = ratchet_breakeven_stop_with_funding(
                pos.side,
                pos.stop_price,
                pos.entry_price,
                pos.qty,
                pos.funding_fee_usdt,
                Some(t2r),
            );
            pos.unrealized_pnl_usdt = match pos.side {
                PositionSideLabel::Long => (pos.mark_price - pos.entry_price) * pos.qty,
                PositionSideLabel::Short => (pos.entry_price - pos.mark_price) * pos.qty,
            };
            pos.stop_price
        };
        let clamped_relief = self.apply_settled_margin_and_unpnl(half_margin, safe_cash_delta);
        let actual_net_pnl = safe_net_pnl + clamped_relief;
        self.refresh_all_cross_liq_prices();

        let roe_basis = compute_roe_margin_basis(
            pos_snapshot.entry_price,
            half_qty,
            pos_snapshot.leverage,
            half_margin,
        );
        let trade_id = self.alloc_trade_id(now_ms);
        let trade = SimulatedTrade {
            id: trade_id,
            symbol: pos_snapshot.symbol,
            side: pos_snapshot.side,
            entry_price: pos_snapshot.entry_price,
            exit_price: exit_px,
            qty: half_qty,
            leverage: pos_snapshot.leverage,
            pnl_usdt: actual_net_pnl,
            pnl_pct: (actual_net_pnl / roe_basis) * 100.0,
            fee_usdt: safe_fee,
            close_reason: reason.into(),
            opened_at_ms: pos_snapshot.opened_at_ms,
            closed_at_ms: now_ms,
        };
        self.record_closed_trade(trade);
        Some((exit_px, new_stop))
    }

    #[allow(clippy::too_many_arguments)]
    fn check_position_price_triggers(
        &mut self,
        symbol: &str,
        open_price: Option<f64>,
        close_price: Option<f64>,
        low_price: f64,
        high_price: f64,
        fill_at_trigger: bool,
        allow_partial_2r: bool,
        spec: &SymbolTradeSpec,
        liq_reason: &str,
        sl_reason: &str,
        tp_reason: &str,
        now_ms: i64,
    ) -> PriceTriggerOutcome {
        let Some(pos) = self
            .open_positions
            .iter()
            .find(|p| p.symbol.eq_ignore_ascii_case(symbol))
            .cloned()
        else {
            return PriceTriggerOutcome::None;
        };
        let valid_open = open_price.filter(|p| p.is_finite() && *p > 0.0);
        let hit_liq = pos.liquidation_price.is_finite()
            && pos.liquidation_price > 0.0
            && match pos.side {
                PositionSideLabel::Long => low_price <= pos.liquidation_price,
                PositionSideLabel::Short => high_price >= pos.liquidation_price,
            };
        if hit_liq {
            self.liquidate_symbol_position(symbol, pos.liquidation_price, liq_reason, now_ms);
            return PriceTriggerOutcome::Closed(format!(
                "{symbol} {liq_reason} @ {}",
                bcm_core::format_smart_price(pos.liquidation_price, None, Some(symbol))
            ));
        }

        let hit_sl = match pos.side {
            PositionSideLabel::Long => low_price <= pos.stop_price,
            PositionSideLabel::Short => high_price >= pos.stop_price,
        };
        if hit_sl {
            let sl_fill = if fill_at_trigger {
                match (pos.side, valid_open) {
                    (PositionSideLabel::Long, Some(op)) => pos.stop_price.min(op),
                    (PositionSideLabel::Short, Some(op)) => pos.stop_price.max(op),
                    _ => pos.stop_price,
                }
            } else {
                match pos.side {
                    PositionSideLabel::Long => low_price,
                    PositionSideLabel::Short => high_price,
                }
            };
            let actual_px = self
                .close_symbol_position_internal(symbol, sl_fill, sl_reason, now_ms)
                .unwrap_or(sl_fill);
            return PriceTriggerOutcome::Closed(format!(
                "{symbol} {sl_reason} @ {}",
                bcm_core::format_smart_price(actual_px, None, Some(symbol))
            ));
        }

        let mut partial_msg: Option<String> = None;
        let mut active_pos = pos.clone();
        let target_2r =
            compute_2r_target(pos.side, pos.entry_price, pos.effective_initial_stop());
        let hit_2r = allow_partial_2r
            && !pos.partial_taken
            && match pos.side {
                PositionSideLabel::Long => high_price >= target_2r,
                PositionSideLabel::Short => low_price <= target_2r,
            };
        if hit_2r {
            if let Some((half_qty, remaining_qty)) = compute_partial_2r_split(pos.qty, spec) {
                let raw_2r_fill = if fill_at_trigger {
                    match (pos.side, valid_open) {
                        (PositionSideLabel::Long, Some(op)) => target_2r.max(op),
                        (PositionSideLabel::Short, Some(op)) => target_2r.min(op),
                        _ => target_2r,
                    }
                } else {
                    match pos.side {
                        PositionSideLabel::Long => high_price,
                        PositionSideLabel::Short => low_price,
                    }
                };
                if let Some((exit_px, new_stop)) = self.partial_close_symbol_for_2r(
                    symbol,
                    raw_2r_fill,
                    half_qty,
                    remaining_qty,
                    "2R 减半保本",
                    now_ms,
                ) {
                    let pmsg = format!(
                        "{symbol} 2R 减半保本: 平仓 {half_qty} @ {}, 止损移至 {}",
                        bcm_core::format_smart_price(exit_px, None, Some(symbol)),
                        bcm_core::format_smart_price(new_stop, None, Some(symbol))
                    );
                    let Some(fresh_pos) = self
                        .open_positions
                        .iter()
                        .find(|p| p.symbol.eq_ignore_ascii_case(symbol))
                        .cloned()
                    else {
                        return PriceTriggerOutcome::Closed(pmsg);
                    };
                    if did_breakeven_ratchet_stop_trigger_same_bar(
                        fresh_pos.side,
                        new_stop,
                        target_2r,
                        open_price,
                        low_price,
                        high_price,
                        close_price,
                    ) {
                        let actual_px = self
                            .close_symbol_position_internal(symbol, new_stop, sl_reason, now_ms)
                            .unwrap_or(new_stop);
                        return PriceTriggerOutcome::Closed(format!(
                            "{pmsg}; {symbol} {sl_reason} @ {}",
                            bcm_core::format_smart_price(actual_px, None, Some(symbol))
                        ));
                    }
                    active_pos = fresh_pos;
                    partial_msg = Some(pmsg);
                }
            } else {
                // Position is smaller than 2 * min_qty: skip partial close,
                // yet still mark partial_taken and ratchet breakeven stop.
                let new_stop = if let Some(p) = self
                    .open_positions
                    .iter_mut()
                    .find(|p| p.symbol.eq_ignore_ascii_case(symbol))
                {
                    p.partial_taken = true;
                    p.stop_price = ratchet_breakeven_stop_with_funding(
                        p.side,
                        p.stop_price,
                        p.entry_price,
                        p.qty,
                        p.funding_fee_usdt,
                        Some(target_2r),
                    );
                    Some((p.side, p.stop_price))
                } else {
                    None
                };
                if let Some((p_side, new_stop)) = new_stop {
                    let pmsg = format!(
                        "{symbol} 触发 2R 保本（仓位不足最小拆单量，止损移至 {}）",
                        bcm_core::format_smart_price(new_stop, None, Some(symbol))
                    );
                    if did_breakeven_ratchet_stop_trigger_same_bar(
                        p_side,
                        new_stop,
                        target_2r,
                        open_price,
                        low_price,
                        high_price,
                        close_price,
                    ) {
                        let actual_px = self
                            .close_symbol_position_internal(symbol, new_stop, sl_reason, now_ms)
                            .unwrap_or(new_stop);
                        return PriceTriggerOutcome::Closed(format!(
                            "{pmsg}; {symbol} {sl_reason} @ {}",
                            bcm_core::format_smart_price(actual_px, None, Some(symbol))
                        ));
                    }
                    if let Some(fresh_pos) = self
                        .open_positions
                        .iter()
                        .find(|p| p.symbol.eq_ignore_ascii_case(symbol))
                        .cloned()
                    {
                        active_pos = fresh_pos;
                    }
                    partial_msg = Some(pmsg);
                }
            }
        }

        if let Some(tp) = active_pos.take_profit_price {
            let hit_tp = match active_pos.side {
                PositionSideLabel::Long => high_price >= tp,
                PositionSideLabel::Short => low_price <= tp,
            };
            if hit_tp {
                let tp_fill = if fill_at_trigger {
                    match (active_pos.side, valid_open) {
                        (PositionSideLabel::Long, Some(op)) => tp.max(op),
                        (PositionSideLabel::Short, Some(op)) => tp.min(op),
                        _ => tp,
                    }
                } else {
                    match active_pos.side {
                        PositionSideLabel::Long => high_price,
                        PositionSideLabel::Short => low_price,
                    }
                };
                let actual_px = self
                    .close_symbol_position_internal(symbol, tp_fill, tp_reason, now_ms)
                    .unwrap_or(tp_fill);
                let px_str = bcm_core::format_smart_price(actual_px, None, Some(symbol));
                let msg = match partial_msg {
                    Some(pmsg) => format!("{pmsg}; {symbol} {tp_reason} @ {px_str}"),
                    None => format!("{symbol} {tp_reason} @ {px_str}"),
                };
                return PriceTriggerOutcome::Closed(msg);
            }
        }

        match partial_msg {
            Some(msg) => PriceTriggerOutcome::Partial2R(msg),
            None => PriceTriggerOutcome::None,
        }
    }

    pub fn rollover_day_if_needed(&mut self, day_bucket: i64) {
        if day_bucket > self.last_day_bucket {
            if self.circuit_breaker_reason.is_some()
                && (!self.open_positions.is_empty()
                    || !self.pending_testnet_closes.is_empty()
                    || self.has_persistent_breaker_lock())
            {
                // Preserve active breaker across UTC midnight until all residual positions,
                // pending Testnet closes, and system/reconciliation fault locks are cleared.
                return;
            }
            self.last_day_bucket = day_bucket;
            self.refresh_equity();
            self.daily_anchor_equity_usdt = self.equity_usdt;
            self.circuit_breaker_reason = None;
            // Keep yesterday's breaker bucket during the immediate next day (`b + 1 == day_bucket`)
            // so lagged `23:45` candles from `b` on sibling symbols stay locked at `00:00:xx`,
            // and clear it once `day_bucket` advances past `b + 1`.
            if self.last_breaker_day_bucket.is_some_and(|b| b + 1 < day_bucket) {
                self.last_breaker_day_bucket = None;
            }
            if let Some(saved) = self.paper_saved_ledger.as_mut() {
                let saved_persistent = saved.persistent_breaker_lock
                    || saved
                        .circuit_breaker_reason
                        .as_deref()
                        .is_some_and(Self::is_persistent_system_breaker_reason);
                if saved.day_bucket < day_bucket && !saved_persistent {
                    saved.circuit_breaker_reason = None;
                }
            }
            if self.testnet_saved_ledger.as_ref().is_some_and(|s| {
                let s_persistent = s.persistent_breaker_lock
                    || s.circuit_breaker_reason
                        .as_deref()
                        .is_some_and(Self::is_persistent_system_breaker_reason);
                s.day_bucket < day_bucket && !s_persistent
            }) {
                self.testnet_saved_ledger = None;
            }
            if self.testnet_saved_breaker.as_ref().is_some_and(|(d, reason)| {
                *d < day_bucket
                    && !self.testnet_saved_breaker_persistent
                    && !Self::is_persistent_system_breaker_reason(reason)
            }) {
                self.testnet_saved_breaker = None;
                self.testnet_saved_breaker_persistent = false;
            }
        }
    }

    fn close_all_open_positions_for_breaker(
        &mut self,
        primary_symbol: &str,
        primary_price: f64,
        reason: &str,
        now_ms: i64,
    ) -> bool {
        let mut closed_any = false;
        if self
            .open_positions
            .iter()
            .any(|p| p.symbol.eq_ignore_ascii_case(primary_symbol))
        {
            self.close_symbol_position(primary_symbol, primary_price, reason, now_ms);
            closed_any = true;
        }
        while let Some(other_sym) = self.open_positions.first().map(|p| p.symbol.clone()) {
            self.close_symbol_position(&other_sym, 0.0, reason, now_ms);
            closed_any = true;
        }
        closed_any
    }

    /// Evaluates real-time mark-to-market risk (daily drawdown breaker, liquidation, 2R partial TP, SL/TP)
    /// on the unclosed forming candle price without re-evaluating closed-bar entry signals.
    pub fn check_realtime_risk(
        &mut self,
        symbol: &str,
        live_price: f64,
        cfg: &StrategyConfig,
        now_ms: i64,
    ) -> Option<String> {
        self.check_realtime_risk_with_spec(symbol, live_price, cfg, None, now_ms)
    }

    pub fn check_realtime_risk_with_spec(
        &mut self,
        symbol: &str,
        live_price: f64,
        cfg: &StrategyConfig,
        authoritative_spec: Option<&SymbolTradeSpec>,
        now_ms: i64,
    ) -> Option<String> {
        self.check_realtime_risk_with_spec_opts(
            symbol,
            live_price,
            cfg,
            authoritative_spec,
            true,
            now_ms,
        )
    }

    pub fn check_realtime_risk_with_spec_opts(
        &mut self,
        symbol: &str,
        live_price: f64,
        cfg: &StrategyConfig,
        authoritative_spec: Option<&SymbolTradeSpec>,
        allow_partial_2r: bool,
        now_ms: i64,
    ) -> Option<String> {
        if self.kill_switch_triggered {
            return None;
        }
        self.update_mark_price(symbol, live_price);
        let mut pre_breaker_msg: Option<String> = None;
        if let Some(reason) = self.circuit_breaker_reason.clone() {
            if self.close_all_open_positions_for_breaker(symbol, live_price, &reason, now_ms) {
                pre_breaker_msg = Some(reason);
            }
        }
        if now_ms > 0
            && !(cfg.mode == crate::risk::ExecutionMode::BinanceTestnet && pre_breaker_msg.is_some())
        {
            self.rollover_day_if_needed(now_ms / 86_400_000);
        }
        if pre_breaker_msg.is_some() {
            return pre_breaker_msg;
        }
        if !live_price.is_finite() || live_price <= 0.0 {
            return None;
        }
        self.apply_funding_if_due(symbol, now_ms, live_price);

        let spec = authoritative_spec
            .cloned()
            .unwrap_or_else(|| default_symbol_trade_spec(symbol));
        let partial_msg = match self.check_position_price_triggers(
            symbol,
            None,
            None,
            live_price,
            live_price,
            false,
            allow_partial_2r,
            &spec,
            "触发实时强平",
            "实时触发硬止损",
            "实时触发止盈目标",
            now_ms,
        ) {
            PriceTriggerOutcome::Closed(msg) => {
                if self.circuit_breaker_reason.is_none() {
                    if let Some(reason) = RiskGuard::check_daily_breaker(
                        self.equity_usdt,
                        self.daily_anchor_equity_usdt,
                        &cfg.risk,
                    ) {
                        self.trigger_circuit_breaker(reason.clone());
                        let closed_others = self.close_all_open_positions_for_breaker(
                            symbol,
                            live_price,
                            &reason,
                            now_ms,
                        );
                        if closed_others {
                            return Some(format!("{msg}; {reason}"));
                        }
                    }
                }
                return Some(msg);
            }
            PriceTriggerOutcome::Partial2R(msg) => Some(msg),
            PriceTriggerOutcome::None => None,
        };

        if let Some(reason) = self.circuit_breaker_reason.clone() {
            if self.close_all_open_positions_for_breaker(symbol, live_price, &reason, now_ms) {
                return Some(match partial_msg {
                    Some(p) => format!("{p}; {reason}"),
                    None => reason,
                });
            }
            return partial_msg;
        }
        if let Some(reason) = RiskGuard::check_daily_breaker(
            self.equity_usdt,
            self.daily_anchor_equity_usdt,
            &cfg.risk,
        ) {
            self.trigger_circuit_breaker(reason.clone());
            if self.close_all_open_positions_for_breaker(symbol, live_price, &reason, now_ms) {
                return Some(match partial_msg {
                    Some(p) => format!("{p}; {reason}"),
                    None => reason,
                });
            }
            return partial_msg;
        }

        partial_msg
    }

    /// Evaluates the latest closed bar for `symbol` and updates open positions/trades deterministically.
    pub fn step_bar(
        &mut self,
        symbol: &str,
        bars: &[KlineBar],
        cfg: &StrategyConfig,
        risk_multiplier: f64,
        now_ms: i64,
    ) -> Option<String> {
        self.step_bar_with_options(symbol, bars, cfg, None, risk_multiplier, now_ms, true)
    }

    pub fn step_bar_with_spec(
        &mut self,
        symbol: &str,
        bars: &[KlineBar],
        cfg: &StrategyConfig,
        authoritative_spec: Option<&SymbolTradeSpec>,
        risk_multiplier: f64,
        now_ms: i64,
    ) -> Option<String> {
        self.step_bar_with_options(
            symbol,
            bars,
            cfg,
            authoritative_spec,
            risk_multiplier,
            now_ms,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_bar_with_options(
        &mut self,
        symbol: &str,
        bars: &[KlineBar],
        cfg: &StrategyConfig,
        authoritative_spec: Option<&SymbolTradeSpec>,
        risk_multiplier: f64,
        now_ms: i64,
        allow_new_entries: bool,
    ) -> Option<String> {
        self.step_bar_with_external_exposures(
            symbol,
            bars,
            cfg,
            authoritative_spec,
            risk_multiplier,
            now_ms,
            allow_new_entries,
            &[],
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_bar_with_external_exposures(
        &mut self,
        symbol: &str,
        bars: &[KlineBar],
        cfg: &StrategyConfig,
        authoritative_spec: Option<&SymbolTradeSpec>,
        risk_multiplier: f64,
        now_ms: i64,
        allow_new_entries: bool,
        external_exposures: &[crate::risk::OpenExposureSnapshot],
    ) -> Option<String> {
        if self.kill_switch_triggered {
            return Some("全局 Kill Switch 已激活，跳过开仓与加仓".into());
        }
        let last_bar = bars.last()?;
        if self.has_processed_bar(symbol, last_bar.open_time_ms) {
            return None;
        }
        self.mark_bar_processed(symbol, last_bar.open_time_ms);

        let bar_day = last_bar.open_time_ms / 86_400_000;
        let effective_day = now_ms.max(last_bar.close_time_ms) / 86_400_000;
        // Flatten any residual open positions from an active prior-day circuit breaker BEFORE rolling over.
        let mut pre_breaker_msg: Option<String> = None;
        if let Some(reason) = self.circuit_breaker_reason.clone() {
            if self.close_all_open_positions_for_breaker(symbol, last_bar.close, &reason, now_ms) {
                pre_breaker_msg = Some(reason);
            }
        }
        // If the closed candle itself already belongs to the new day, anchor before applying its close;
        // if the candle is the final bar of the previous day (crossing midnight at close), mark it first.
        let is_testnet_mode = cfg.mode == crate::risk::ExecutionMode::BinanceTestnet;
        if bar_day > self.last_day_bucket && !(is_testnet_mode && pre_breaker_msg.is_some()) {
            self.rollover_day_if_needed(bar_day);
        }
        if pre_breaker_msg.is_some() {
            if !is_testnet_mode {
                self.rollover_day_if_needed(effective_day);
            }
            return pre_breaker_msg;
        }

        let spec = authoritative_spec
            .cloned()
            .unwrap_or_else(|| default_symbol_trade_spec(symbol));

        // Apply 8h UTC funding cost for positions held across 00:00 / 08:00 / 16:00 boundaries
        if self.open_positions.iter().any(|p| p.symbol.eq_ignore_ascii_case(symbol)) {
            let funding_ref = if last_bar.open.is_finite() && last_bar.open > 0.0 {
                last_bar.open
            } else {
                last_bar.close
            };
            self.apply_funding_if_due(symbol, funding_ts_for_bar(last_bar), funding_ref);
        }

        // Check liquidation / SL / 2R partial TP / full TP triggers before daily breaker (consistent with backtest.rs)
        // and only for positions opened prior to this closed bar.
        let pos_existed_before_bar = self
            .open_positions
            .iter()
            .find(|p| p.symbol.eq_ignore_ascii_case(symbol))
            .is_some_and(|p| {
                p.opened_bar_open_time_ms
                    .map_or_else(|| p.opened_at_ms <= last_bar.close_time_ms, |t| t < last_bar.open_time_ms)
            });
        let partial_msg = if pos_existed_before_bar {
            match self.check_position_price_triggers(
                symbol,
                Some(last_bar.open),
                Some(last_bar.close),
                last_bar.low,
                last_bar.high,
                true,
                true,
                &spec,
                "触发强平",
                "触发硬止损",
                "触发止盈目标",
                now_ms,
            ) {
                PriceTriggerOutcome::Closed(msg) => {
                    let mut full_msg = msg;
                    if self.circuit_breaker_reason.is_none() {
                        if let Some(reason) = RiskGuard::check_daily_breaker(
                            self.equity_usdt,
                            self.daily_anchor_equity_usdt,
                            &cfg.risk,
                        ) {
                            self.trigger_circuit_breaker(reason.clone());
                            if self.close_all_open_positions_for_breaker(
                                symbol,
                                last_bar.close,
                                &reason,
                                now_ms,
                            ) {
                                full_msg = format!("{full_msg}; {reason}");
                            }
                        }
                    }
                    if !(is_testnet_mode && self.circuit_breaker_reason.is_some()) {
                        self.rollover_day_if_needed(effective_day);
                    }
                    return Some(full_msg);
                }
                PriceTriggerOutcome::Partial2R(msg) => Some(msg),
                PriceTriggerOutcome::None => None,
            }
        } else {
            None
        };

        self.update_mark_price(symbol, last_bar.close);

        if let Some(reason) = self.circuit_breaker_reason.clone() {
            let closed_any =
                self.close_all_open_positions_for_breaker(symbol, last_bar.close, &reason, now_ms);
            if !(is_testnet_mode && closed_any) {
                self.rollover_day_if_needed(effective_day);
            }
            if closed_any {
                return Some(match partial_msg {
                    Some(p) => format!("{p}; {reason}"),
                    None => reason,
                });
            }
            return partial_msg;
        }
        if let Some(reason) = RiskGuard::check_daily_breaker(
            self.equity_usdt,
            self.daily_anchor_equity_usdt,
            &cfg.risk,
        ) {
            self.trigger_circuit_breaker(reason.clone());
            let closed_any =
                self.close_all_open_positions_for_breaker(symbol, last_bar.close, &reason, now_ms);
            if !(is_testnet_mode && closed_any) {
                self.rollover_day_if_needed(effective_day);
            }
            if closed_any {
                return Some(match partial_msg {
                    Some(p) => format!("{p}; {reason}"),
                    None => reason,
                });
            }
            return partial_msg;
        }
        // Even if another symbol's tick already rolled last_day_bucket forward at 00:00:xx,
        // a 23:45 candle belonging to `bar_day` must remain locked by `bar_day`'s breaker.
        if self.last_breaker_day_bucket == Some(bar_day) {
            self.rollover_day_if_needed(effective_day);
            return partial_msg;
        }

        let existing = self
            .open_positions
            .iter()
            .find(|p| p.symbol.eq_ignore_ascii_case(symbol))
            .cloned();
        let unrealized_r = existing
            .as_ref()
            .map(|p| {
                let r_dist = (p.entry_price - p.effective_initial_stop())
                    .abs()
                    .max(p.entry_price.abs() * 1e-12)
                    .max(1e-18);
                match p.side {
                    PositionSideLabel::Long => (last_bar.close - p.entry_price) / r_dist,
                    PositionSideLabel::Short => (p.entry_price - last_bar.close) / r_dist,
                }
            })
            .unwrap_or(0.0);

        let sig = evaluate_signal_at_with_mode(
            cfg.preset,
            bars,
            bars.len().saturating_sub(1),
            existing.as_ref().map(|p| p.side),
            existing.as_ref().and_then(|p| p.entry_mode),
            unrealized_r,
            existing.as_ref().map(|p| p.pyramid_count).unwrap_or(0),
            Some(&cfg.event_catalyst),
        );
        self.last_regime = sig.regime;

        let action_msg = match sig.action {
            SignalAction::CloseAll if existing.is_some() => {
                self.close_symbol_position(symbol, last_bar.close, &sig.reason, now_ms);
                Some(format!("{symbol} 平仓: {}", sig.reason))
            }
            SignalAction::OpenLong | SignalAction::OpenShort
                if existing.is_none() && allow_new_entries =>
            {
                if self.open_positions.len() >= cfg.risk.max_open_positions as usize {
                    None
                } else if let Some(stop_px) = sig.stop_price {
                    let side = if sig.action == SignalAction::OpenLong {
                        PositionSideLabel::Long
                    } else {
                        PositionSideLabel::Short
                    };
                    let mut exposures: Vec<crate::risk::OpenExposureSnapshot> = self
                        .open_positions
                        .iter()
                        .map(|p| crate::risk::OpenExposureSnapshot {
                            side: p.side,
                            notional_usdt: (p.qty * p.mark_price.max(p.entry_price)).abs(),
                        })
                        .collect();
                    exposures.extend_from_slice(external_exposures);
                    let conc = RiskGuard::evaluate_portfolio_concentration(
                        &exposures,
                        side,
                        self.equity_usdt,
                        &cfg.risk,
                    );
                    if !conc.allowed {
                        conc.block_reason.map(|r| format!("{symbol} 拦截开仓: {r}"))
                    } else {
                        let entry_px =
                            apply_fill_slippage(last_bar.close, side == PositionSideLabel::Long);
                        let tp_valid = sig
                            .take_profit_price
                            .is_none_or(|tp| RiskGuard::validate_take_profit(side, entry_px, tp).is_ok());
                        let eff_multiplier = (risk_multiplier * conc.risk_multiplier).clamp(0.1, 1.0);
                        if !tp_valid {
                            None
                        } else if let Ok((qty, margin_used)) = RiskGuard::compute_order_qty_capped(
                            &crate::risk::OrderSizingInput {
                                equity_usdt: self.equity_usdt,
                                available_margin_usdt: self.available_margin_usdt,
                                entry_price: entry_px,
                                stop_price: stop_px,
                                side,
                                risk: &cfg.risk,
                                spec: &spec,
                                risk_multiplier: eff_multiplier,
                            },
                            Some(conc.max_remaining_notional_usdt),
                        ) {
                        let open_fee = entry_px * qty * TAKER_FEE_RATE;
                        if self.available_margin_usdt >= margin_used + open_fee {
                            self.available_margin_usdt -= margin_used + open_fee;
                            let cross_col = self.cross_collateral_for_symbol(symbol, margin_used);
                            let liq_price = Self::estimate_cross_liq_for_pos(
                                side,
                                qty,
                                entry_px,
                                cross_col,
                            )
                            .unwrap_or(0.0);
                            let init_unr = match side {
                                PositionSideLabel::Long => (last_bar.close - entry_px) * qty,
                                PositionSideLabel::Short => (entry_px - last_bar.close) * qty,
                            };
                            let funding_ts = if now_ms > 0 {
                                now_ms.max(last_bar.close_time_ms)
                            } else {
                                last_bar.close_time_ms
                            };
                            self.open_positions.push(AutoPosition {
                                symbol: symbol.into(),
                                side,
                                qty,
                                entry_price: entry_px,
                                mark_price: last_bar.close,
                                initial_stop: stop_px,
                                stop_price: stop_px,
                                take_profit_price: sig.take_profit_price,
                                liquidation_price: liq_price,
                                leverage: cfg.risk.max_leverage,
                                margin_used_usdt: margin_used,
                                unrealized_pnl_usdt: init_unr,
                                pyramid_count: 0,
                                partial_taken: false,
                                opened_at_ms: now_ms,
                                entry_fee_usdt: open_fee,
                                opened_bar_open_time_ms: Some(last_bar.open_time_ms),
                                entry_mode: sig.sub_mode,
                                last_funding_bucket: if funding_ts > 0 {
                                    Some(funding_ts / FUNDING_INTERVAL_MS)
                                } else {
                                    None
                                },
                                funding_fee_usdt: 0.0,
                            });
                            self.refresh_equity();
                            self.refresh_all_cross_liq_prices();
                            Some(format!(
                                "{symbol} 模拟开{}: qty={qty} @ {}, 止损 {}",
                                if side == PositionSideLabel::Long { "多" } else { "空" },
                                bcm_core::format_smart_price(entry_px, None, Some(symbol)),
                                bcm_core::format_smart_price(stop_px, None, Some(symbol))
                            ))
                        } else {
                            None
                        }
                        } else {
                            None
                        }
                    }
                } else {
                    None
                }
            }
            SignalAction::AddPyramid if allow_new_entries => {
                if let (Some(pos), Some(stop_px)) = (existing, sig.stop_price) {
                    let entry_px =
                        apply_fill_slippage(last_bar.close, pos.side == PositionSideLabel::Long);
                    let mut exposures: Vec<crate::risk::OpenExposureSnapshot> = self
                        .open_positions
                        .iter()
                        .map(|p| crate::risk::OpenExposureSnapshot {
                            side: p.side,
                            notional_usdt: (p.qty * p.mark_price.max(p.entry_price)).abs(),
                        })
                        .collect();
                    exposures.extend_from_slice(external_exposures);
                    let remaining_notional = RiskGuard::remaining_portfolio_notional_budget(
                        &exposures,
                        self.equity_usdt,
                        &cfg.risk,
                    );
                    if remaining_notional < spec.min_notional.max(5.0) {
                        Some(format!("{symbol} 拦截加仓: 组合总名义敞口已达上限"))
                    } else if let Ok((add_qty, _add_margin)) = RiskGuard::compute_order_qty_capped(
                        &crate::risk::OrderSizingInput {
                            equity_usdt: self.equity_usdt,
                            available_margin_usdt: self.available_margin_usdt,
                            entry_price: entry_px,
                            stop_price: stop_px,
                            side: pos.side,
                            risk: &cfg.risk,
                            spec: &spec,
                            risk_multiplier: risk_multiplier * 0.5,
                        },
                        Some(remaining_notional),
                    ) {
                        let target_lev = cfg.risk.max_leverage.max(1);
                        let eff_step = spec.effective_market_step_size();
                        let qty_prec = effective_precision(eff_step, spec.quantity_precision);
                        let tot = quantize_to_step(
                            pos.qty + add_qty,
                            eff_step,
                            qty_prec,
                        );
                        let new_qty = if tot > 0.0 { tot } else { pos.qty + add_qty };
                        let actual_add_qty = ((new_qty - pos.qty) * 1e10).round() / 1e10;
                        if !is_valid_pyramid_add(actual_add_qty, entry_px, &spec) {
                            None
                        } else {
                            let open_fee = entry_px * actual_add_qty * TAKER_FEE_RATE;
                            let actual_add_margin = (actual_add_qty * entry_px) / (target_lev as f64);
                            let new_entry = (pos.entry_price * pos.qty + entry_px * actual_add_qty) / new_qty;
                            let prev_lev = pos.leverage.max(1);
                            let existing_extra_margin = if target_lev < prev_lev {
                                ((pos.qty * pos.entry_price) / (target_lev as f64)
                                    - (pos.qty * pos.entry_price) / (prev_lev as f64))
                                    .max(0.0)
                            } else {
                                0.0
                            };
                            let total_margin_add = actual_add_margin + existing_extra_margin;
                            let required_cash = total_margin_add + open_fee;
                            if required_cash.is_finite()
                                && self.available_margin_usdt + 1e-9 >= required_cash
                            {
                                self.available_margin_usdt =
                                    (self.available_margin_usdt - required_cash).max(0.0);
                                if let Some(p) = self
                                    .open_positions
                                    .iter_mut()
                                    .find(|p| p.symbol.eq_ignore_ascii_case(symbol))
                                {
                                    p.entry_price = new_entry;
                                    p.qty = new_qty;
                                    p.mark_price = last_bar.close;
                                    p.leverage = target_lev;
                                    p.margin_used_usdt += total_margin_add;
                                    p.entry_fee_usdt += open_fee;
                                    p.unrealized_pnl_usdt = match p.side {
                                        PositionSideLabel::Long => (p.mark_price - p.entry_price) * p.qty,
                                        PositionSideLabel::Short => (p.entry_price - p.mark_price) * p.qty,
                                    };
                                    p.stop_price = match p.side {
                                        PositionSideLabel::Long => p.stop_price.max(stop_px),
                                        PositionSideLabel::Short => p.stop_price.min(stop_px),
                                    };
                                    p.take_profit_price = sig.take_profit_price;
                                    p.pyramid_count += 1;
                                }
                                self.refresh_equity();
                                self.refresh_all_cross_liq_prices();
                                Some(format!(
                                    "{symbol} 浮盈滚仓加码 +{actual_add_qty} @ {}",
                                    bcm_core::format_smart_price(entry_px, None, Some(symbol))
                                ))
                            } else {
                                None
                            }
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            _ => None,
        };

        // Roll over to effective_day only AFTER evaluating last_bar under its own bar_day bucket
        self.rollover_day_if_needed(effective_day);

        match (partial_msg, action_msg) {
            (Some(p), Some(a)) => Some(format!("{p}; {a}")),
            (Some(p), None) => Some(p),
            (None, Some(a)) => Some(a),
            (None, None) => None,
        }
    }

    fn record_closed_trade(&mut self, trade: SimulatedTrade) {
        self.closed_trades.insert(0, trade);
        if self.closed_trades.len() > MAX_CLOSED_TRADES {
            self.closed_trades.truncate(MAX_CLOSED_TRADES);
        }
        self.refresh_equity();
    }

    pub fn liquidate_symbol_position(
        &mut self,
        symbol: &str,
        liq_price: f64,
        reason: &str,
        now_ms: i64,
    ) {
        let Some(idx) = self
            .open_positions
            .iter()
            .position(|p| p.symbol.eq_ignore_ascii_case(symbol))
        else {
            return;
        };
        let pos = self.open_positions.remove(idx);
        let safe_exit = if liq_price.is_finite() && liq_price > 0.0 {
            liq_price
        } else if pos.mark_price.is_finite() && pos.mark_price > 0.0 {
            pos.mark_price
        } else {
            pos.entry_price
        };
        let safe_entry_fee = if pos.entry_fee_usdt.is_finite() && pos.entry_fee_usdt >= 0.0 {
            pos.entry_fee_usdt
        } else {
            0.0
        };
        let safe_funding_fee = if pos.funding_fee_usdt.is_finite() {
            pos.funding_fee_usdt
        } else {
            0.0
        };
        let safe_margin = if pos.margin_used_usdt.is_finite() && pos.margin_used_usdt >= 0.0 {
            pos.margin_used_usdt
        } else {
            0.0
        };
        let raw_loss = match pos.side {
            PositionSideLabel::Long => (pos.entry_price - safe_exit) * pos.qty,
            PositionSideLabel::Short => (safe_exit - pos.entry_price) * pos.qty,
        }
        .max(0.0);
        let clearance_fee = safe_exit * pos.qty * 0.004;
        let safe_clearance_fee = if clearance_fee.is_finite() && clearance_fee >= 0.0 {
            clearance_fee
        } else {
            0.0
        };
        let cash_loss = (raw_loss + safe_clearance_fee).max(safe_margin);
        let clamped_relief = self.apply_settled_margin_and_unpnl(safe_margin, -cash_loss);
        let net_pnl = -(cash_loss + safe_entry_fee + safe_funding_fee) + clamped_relief;
        let actual_cash_loss = (cash_loss - clamped_relief).max(0.0);
        let effective_clearance_fee = (actual_cash_loss - raw_loss).clamp(0.0, safe_clearance_fee);
        let roe_basis =
            compute_roe_margin_basis(pos.entry_price, pos.qty, pos.leverage, safe_margin);
        let trade_id = self.alloc_trade_id(now_ms);
        let trade = SimulatedTrade {
            id: trade_id,
            symbol: pos.symbol,
            side: pos.side,
            entry_price: pos.entry_price,
            exit_price: safe_exit,
            qty: pos.qty,
            leverage: pos.leverage,
            pnl_usdt: net_pnl,
            pnl_pct: (net_pnl / roe_basis) * 100.0,
            fee_usdt: safe_entry_fee + safe_funding_fee.max(0.0) + effective_clearance_fee,
            close_reason: reason.into(),
            opened_at_ms: pos.opened_at_ms,
            closed_at_ms: now_ms,
        };
        self.record_closed_trade(trade);
        self.refresh_all_cross_liq_prices();
    }

    pub fn close_symbol_position(
        &mut self,
        symbol: &str,
        raw_exit_price: f64,
        reason: &str,
        now_ms: i64,
    ) {
        let _ = self.close_symbol_position_internal(symbol, raw_exit_price, reason, now_ms);
    }

    pub fn close_symbol_position_exact_fill(
        &mut self,
        symbol: &str,
        exact_exit_price: f64,
        reason: &str,
        now_ms: i64,
    ) {
        let _ = self.close_symbol_position_internal_opts(
            symbol,
            exact_exit_price,
            reason,
            now_ms,
            false,
        );
    }

    fn close_symbol_position_internal(
        &mut self,
        symbol: &str,
        raw_exit_price: f64,
        reason: &str,
        now_ms: i64,
    ) -> Option<f64> {
        self.close_symbol_position_internal_opts(symbol, raw_exit_price, reason, now_ms, true)
    }

    fn close_symbol_position_internal_opts(
        &mut self,
        symbol: &str,
        raw_exit_price: f64,
        reason: &str,
        now_ms: i64,
        apply_slippage: bool,
    ) -> Option<f64> {
        let idx = self
            .open_positions
            .iter()
            .position(|p| p.symbol.eq_ignore_ascii_case(symbol))?;
        let pos = self.open_positions.remove(idx);
        let safe_raw_exit = if raw_exit_price.is_finite() && raw_exit_price > 0.0 {
            raw_exit_price
        } else if pos.mark_price.is_finite() && pos.mark_price > 0.0 {
            pos.mark_price
        } else {
            pos.entry_price
        };
        let exit_px = if apply_slippage {
            apply_fill_slippage(safe_raw_exit, pos.side == PositionSideLabel::Short)
        } else {
            safe_raw_exit
        };
        let safe_funding = if pos.funding_fee_usdt.is_finite() {
            pos.funding_fee_usdt
        } else {
            0.0
        };
        let settlement = compute_trade_settlement_with_funding(
            pos.side,
            pos.entry_price,
            exit_px,
            pos.qty,
            pos.entry_fee_usdt,
            safe_funding,
        );
        let safe_net_pnl = if settlement.net_pnl_usdt.is_finite() {
            settlement.net_pnl_usdt
        } else {
            0.0
        };
        let safe_cash_delta = if settlement.cash_delta_pnl_usdt.is_finite() {
            settlement.cash_delta_pnl_usdt
        } else {
            0.0
        };
        let safe_fee = if settlement.total_fee_usdt.is_finite() {
            settlement.total_fee_usdt
        } else {
            0.0
        };
        let margin_released = if pos.margin_used_usdt.is_finite() {
            pos.margin_used_usdt
        } else {
            0.0
        };
        let clamped_relief = self.apply_settled_margin_and_unpnl(margin_released, safe_cash_delta);
        let actual_net_pnl = safe_net_pnl + clamped_relief;
        let roe_basis =
            compute_roe_margin_basis(pos.entry_price, pos.qty, pos.leverage, margin_released);
        let trade_id = self.alloc_trade_id(now_ms);
        let trade = SimulatedTrade {
            id: trade_id,
            symbol: pos.symbol,
            side: pos.side,
            entry_price: pos.entry_price,
            exit_price: exit_px,
            qty: pos.qty,
            leverage: pos.leverage,
            pnl_usdt: actual_net_pnl,
            pnl_pct: (actual_net_pnl / roe_basis) * 100.0,
            fee_usdt: safe_fee,
            close_reason: reason.into(),
            opened_at_ms: pos.opened_at_ms,
            closed_at_ms: now_ms,
        };
        self.record_closed_trade(trade);
        self.refresh_all_cross_liq_prices();
        Some(exit_px)
    }

    /// Rolls back a newly opened paper position (and its entry fee) when the paired Testnet order was never filled.
    pub fn rollback_unfilled_open(&mut self, symbol: &str) -> bool {
        let Some(idx) = self
            .open_positions
            .iter()
            .position(|p| p.symbol.eq_ignore_ascii_case(symbol))
        else {
            return false;
        };
        let pos = self.open_positions.remove(idx);
        let open_fee = if pos.entry_fee_usdt.is_finite() && pos.entry_fee_usdt > 0.0 {
            pos.entry_fee_usdt
        } else {
            pos.entry_price * pos.qty * TAKER_FEE_RATE
        };
        let refund = pos.margin_used_usdt + if open_fee.is_finite() { open_fee } else { 0.0 };
        if refund.is_finite() && refund >= 0.0 {
            self.available_margin_usdt += refund;
        }
        self.refresh_equity();
        true
    }

    /// Restores a prior position snapshot and available margin when a Testnet pyramid add-on
    /// or partial reduce was rejected before execution (and drops any partial close trade recorded at `now_ms`).
    pub fn restore_position_snapshot_at(
        &mut self,
        prev: &AutoPosition,
        prev_available_margin: f64,
        now_ms: i64,
    ) {
        self.restore_position_snapshot_with_unpnl(
            prev,
            prev_available_margin,
            self.testnet_unpnl_in_avail,
            now_ms,
        );
    }

    pub fn restore_position_snapshot_with_unpnl(
        &mut self,
        prev: &AutoPosition,
        prev_available_margin: f64,
        prev_unpnl_in_avail: f64,
        now_ms: i64,
    ) {
        self.closed_trades.retain(|t| {
            !(t.symbol.eq_ignore_ascii_case(&prev.symbol)
                && t.closed_at_ms == now_ms
                && t.close_reason == "2R 减半保本")
        });
        if prev_unpnl_in_avail.is_finite() {
            self.testnet_unpnl_in_avail = prev_unpnl_in_avail;
        }
        self.restore_position_snapshot(prev, prev_available_margin);
    }

    pub fn restore_position_snapshot_preserving_2r_with_unpnl(
        &mut self,
        prev: &AutoPosition,
        prev_available_margin: f64,
        prev_unpnl_in_avail: f64,
    ) {
        if prev_unpnl_in_avail.is_finite() {
            self.testnet_unpnl_in_avail = prev_unpnl_in_avail;
        }
        self.restore_position_snapshot(prev, prev_available_margin);
    }

    pub fn restore_position_snapshot(&mut self, prev: &AutoPosition, prev_available_margin: f64) {
        if let Some(pos) = self
            .open_positions
            .iter_mut()
            .find(|p| p.symbol.eq_ignore_ascii_case(&prev.symbol))
        {
            *pos = prev.clone();
        } else {
            self.open_positions.push(prev.clone());
        }
        if prev_available_margin.is_finite() && prev_available_margin >= 0.0 {
            self.available_margin_usdt = prev_available_margin;
        }
        self.refresh_equity();
    }

    /// Reconciles local `PaperPortfolio` balance and open positions against live Binance Testnet state.
    pub fn sync_testnet_account(
        &mut self,
        tn_avail_usdt: f64,
        tn_positions: &[TestnetPosition],
        now_ms: i64,
    ) -> (bool, Vec<String>) {
        self.sync_testnet_account_with_info(
            TestnetBalanceInfo {
                wallet_balance: tn_avail_usdt,
                available_balance: tn_avail_usdt,
                cross_un_pnl: None,
            },
            tn_positions,
            now_ms,
        )
    }

    pub fn sync_testnet_account_with_info(
        &mut self,
        balance_info: TestnetBalanceInfo,
        tn_positions: &[TestnetPosition],
        now_ms: i64,
    ) -> (bool, Vec<String>) {
        self.sync_testnet_account_with_info_and_fills(
            balance_info,
            tn_positions,
            &HashMap::new(),
            now_ms,
        )
    }

    pub fn sync_testnet_account_with_info_and_fills(
        &mut self,
        balance_info: TestnetBalanceInfo,
        tn_positions: &[TestnetPosition],
        closed_fill_prices: &HashMap<String, f64>,
        now_ms: i64,
    ) -> (bool, Vec<String>) {
        self.sync_testnet_account_with_info_and_evidence(
            balance_info,
            tn_positions,
            closed_fill_prices,
            &HashMap::new(),
            now_ms,
        )
    }

    pub fn sync_testnet_account_with_info_and_evidence(
        &mut self,
        balance_info: TestnetBalanceInfo,
        tn_positions: &[TestnetPosition],
        closed_fill_prices: &HashMap<String, f64>,
        partial_2r_evidence: &HashMap<String, Option<f64>>,
        now_ms: i64,
    ) -> (bool, Vec<String>) {
        let mut changed = false;
        let mut logs = Vec::new();
        let mut to_close: Vec<(String, f64, bool, &'static str)> = Vec::new();

        for pos in &self.open_positions {
            let exact_matched = tn_positions
                .iter()
                .find(|tp| tp.symbol.eq_ignore_ascii_case(&pos.symbol) && tp.side == pos.side);
            if exact_matched.is_some() {
                continue;
            }
            let auth_fill = closed_fill_prices
                .get(&pos.symbol.to_ascii_uppercase())
                .copied()
                .filter(|&p| p.is_finite() && p > 0.0);
            let opposite_matched = tn_positions
                .iter()
                .find(|tp| tp.symbol.eq_ignore_ascii_case(&pos.symbol));
            match opposite_matched {
                None => {
                    let (exit_px, is_exact) = match auth_fill {
                        Some(p) => (p, true),
                        None if pos.mark_price.is_finite() && pos.mark_price > 0.0 => {
                            (pos.mark_price, false)
                        }
                        None => (pos.entry_price, false),
                    };
                    to_close.push((
                        pos.symbol.clone(),
                        exit_px,
                        is_exact,
                        "Testnet 持仓已平仓（交易所止损/强平或外部平仓），本地账本已同步清理",
                    ));
                }
                Some(tp) => {
                    let (exit_px, is_exact) = match auth_fill {
                        Some(p) => (p, true),
                        None if tp.mark_price.is_finite() && tp.mark_price > 0.0 => {
                            (tp.mark_price, false)
                        }
                        None => (pos.mark_price, false),
                    };
                    to_close.push((
                        pos.symbol.clone(),
                        exit_px,
                        is_exact,
                        "Testnet 持仓方向已变更，本地账本已同步清理",
                    ));
                }
            }
        }

        for (sym, exit_px, is_exact, reason) in to_close {
            if is_exact {
                self.close_symbol_position_exact_fill(&sym, exit_px, reason, now_ms);
            } else {
                self.close_symbol_position(&sym, exit_px, reason, now_ms);
            }
            logs.push(format!("{sym} {reason}"));
            changed = true;
        }

        for pos in &mut self.open_positions {
            let Some(tp) = tn_positions
                .iter()
                .find(|tp| tp.symbol.eq_ignore_ascii_case(&pos.symbol) && tp.side == pos.side)
            else {
                continue;
            };
            let new_lev = tp.leverage.max(1);
            if (pos.qty - tp.qty).abs() > 1e-9
                || (pos.entry_price - tp.entry_price).abs() > 1e-6
                || pos.leverage != new_lev
                || (pos.unrealized_pnl_usdt - tp.unrealized_pnl_usdt).abs() > 1e-4
            {
                changed = true;
            }
            if tp.qty.is_finite() && tp.qty > 0.0 {
                let local_qty = pos.qty;
                if !pos.partial_taken
                    && local_qty.is_finite()
                    && local_qty > tp.qty + 1e-9
                    && tp.qty <= local_qty * 0.75
                {
                    if let Some(tn_stop_opt) = partial_2r_evidence.get(&pos.symbol.to_ascii_uppercase()) {
                        let target_2r = compute_2r_target(
                            pos.side,
                            pos.entry_price,
                            pos.effective_initial_stop(),
                        );
                        let mut new_stop = ratchet_breakeven_stop_with_funding(
                            pos.side,
                            pos.stop_price,
                            pos.entry_price,
                            local_qty,
                            pos.funding_fee_usdt,
                            Some(target_2r),
                        );
                        if let Some(tn_stop) = tn_stop_opt.filter(|p| p.is_finite() && *p > 0.0) {
                            new_stop = match pos.side {
                                PositionSideLabel::Long => new_stop.max(tn_stop),
                                PositionSideLabel::Short => new_stop.min(tn_stop),
                            };
                        }
                        pos.partial_taken = true;
                        pos.stop_price = new_stop;
                        changed = true;
                        logs.push(format!(
                            "{} 检测到 Testnet 仓位已减半 ({local_qty} -> {}) 且保本/成交记录已生效，已补标 partial_taken=true 防止重复减半",
                            pos.symbol, tp.qty
                        ));
                    }
                }
                pos.qty = tp.qty;
            }
            if tp.entry_price.is_finite() && tp.entry_price > 0.0 {
                pos.entry_price = tp.entry_price;
            }
            if tp.mark_price.is_finite() && tp.mark_price > 0.0 {
                pos.mark_price = tp.mark_price;
            }
            pos.leverage = new_lev;
            if tp.unrealized_pnl_usdt.is_finite() {
                pos.unrealized_pnl_usdt = tp.unrealized_pnl_usdt;
            }
            pos.margin_used_usdt = (pos.qty * pos.entry_price) / (pos.leverage as f64);
        }

        let tn_avail_usdt = balance_info.available_balance;
        if tn_avail_usdt.is_finite() && tn_avail_usdt >= 0.0 {
            if (self.available_margin_usdt - tn_avail_usdt).abs() > 1e-4 {
                changed = true;
            }
            self.available_margin_usdt = tn_avail_usdt;
            let locked_now: f64 = self.open_positions.iter().map(|p| p.margin_used_usdt).sum();
            let unr_now: f64 = self.open_positions.iter().map(|p| p.unrealized_pnl_usdt).sum();
            let has_cross_unp = balance_info.cross_un_pnl.is_some_and(|v| v.is_finite());
            let has_wallet_match = balance_info.wallet_balance.is_finite()
                && balance_info.wallet_balance > 0.0
                && (tn_avail_usdt + locked_now - balance_info.wallet_balance - unr_now).abs() < 1e-2;
            let has_untracked = tn_positions.iter().any(|tp| {
                !self
                    .open_positions
                    .iter()
                    .any(|p| p.symbol.eq_ignore_ascii_case(&tp.symbol) && p.side == tp.side)
            });
            self.testnet_cross_unpnl_tracked = has_cross_unp || has_wallet_match;
            self.testnet_external_locked_usdt = 0.0;
            self.testnet_unpnl_in_avail = if let Some(cross_unp) =
                balance_info.cross_un_pnl.filter(|v| v.is_finite())
            {
                if balance_info.wallet_balance.is_finite() && balance_info.wallet_balance > 0.0 {
                    // Authoritative Binance cross-margin equity = wallet_balance + crossUnPnl.
                    // Absorb mark-price initial margin deltas and external manual positions in
                    // testnet_unpnl_in_avail so refresh_equity() never under-reports equity.
                    let total_equity = (balance_info.wallet_balance + cross_unp).max(0.0);
                    if has_untracked {
                        self.testnet_external_locked_usdt =
                            (total_equity - tn_avail_usdt - locked_now).max(0.0);
                    }
                    let desired_avail_ex_unpnl = total_equity - locked_now - unr_now;
                    tn_avail_usdt - desired_avail_ex_unpnl
                } else if self.open_positions.is_empty() || (tn_avail_usdt <= 1e-9 && cross_unp < 0.0) {
                    0.0
                } else {
                    cross_unp
                }
            } else if self.open_positions.is_empty() {
                0.0
            } else if has_wallet_match {
                unr_now
            } else {
                0.0
            };
            self.refresh_equity();
            if !self.testnet_balance_synced {
                let sync_day = if now_ms > 0 {
                    now_ms / 86_400_000
                } else {
                    self.last_day_bucket
                };
                if let Some(saved) = self.testnet_saved_ledger.as_ref().filter(|s| {
                    s.day_bucket >= sync_day
                        && s.daily_anchor_equity_usdt.is_finite()
                        && s.daily_anchor_equity_usdt > 0.0
                }) {
                    self.last_day_bucket = saved.day_bucket;
                    self.daily_anchor_equity_usdt = saved.daily_anchor_equity_usdt;
                } else {
                    self.daily_anchor_equity_usdt = self.equity_usdt;
                    self.testnet_saved_ledger = None;
                }
                self.testnet_balance_synced = true;
                changed = true;
            }
        }
        self.refresh_all_cross_liq_prices();
        if now_ms > 0 {
            self.rollover_day_if_needed(now_ms / 86_400_000);
        }
        (changed, logs)
    }

    /// Writes back actual Testnet market open fill (`executed_qty`, `avg_price`, `actual_leverage`)
    /// onto the matching `AutoPosition` and recalibrates local margin/equity and SL/TP/2R ordering.
    /// Returns `true` if `stop_price` or `take_profit_price` had to be adjusted after slippage.
    pub fn apply_testnet_open_fill(
        &mut self,
        symbol: &str,
        executed_qty: f64,
        avg_price: f64,
        actual_leverage: u32,
    ) -> bool {
        let delta_cash;
        let protection_adjusted;
        if let Some(p) = self
            .open_positions
            .iter_mut()
            .find(|p| p.symbol.eq_ignore_ascii_case(symbol))
        {
            let prev_locked = p.margin_used_usdt + p.entry_fee_usdt;
            let prev_entry = p.entry_price;
            let prev_initial_stop = p.effective_initial_stop();
            let prev_stop = p.stop_price;
            let prev_tp = p.take_profit_price;
            if executed_qty.is_finite() && executed_qty > 0.0 {
                p.qty = executed_qty;
            }
            if avg_price.is_finite() && avg_price > 0.0 {
                p.entry_price = avg_price;
            }
            // Ensure stop_price remains strictly on the protective side of actual avg_price
            match p.side {
                PositionSideLabel::Long if p.stop_price >= p.entry_price => {
                    let risk_dist = (prev_entry - prev_initial_stop)
                        .abs()
                        .max(prev_entry * 0.01)
                        .max(p.entry_price * 0.002);
                    p.stop_price = (p.entry_price - risk_dist).max(p.entry_price * 0.05);
                    p.initial_stop = p.stop_price;
                }
                PositionSideLabel::Short if p.stop_price <= p.entry_price => {
                    let risk_dist = (prev_initial_stop - prev_entry)
                        .abs()
                        .max(prev_entry * 0.01)
                        .max(p.entry_price * 0.002);
                    p.stop_price = p.entry_price + risk_dist;
                    p.initial_stop = p.stop_price;
                }
                _ => {
                    let invalid_init = match p.side {
                        PositionSideLabel::Long => p.effective_initial_stop() >= p.entry_price,
                        PositionSideLabel::Short => p.effective_initial_stop() <= p.entry_price,
                    };
                    if invalid_init {
                        p.initial_stop = p.stop_price;
                    }
                }
            }
            // Ensure take_profit_price remains strictly beyond target_2r so full TP never skips 2R partial close
            let target_2r =
                compute_2r_target(p.side, p.entry_price, p.effective_initial_stop());
            if let Some(tp) = p.take_profit_price {
                let prev_r = (prev_entry - prev_initial_stop)
                    .abs()
                    .max(prev_entry.abs() * 1e-12)
                    .max(1e-18);
                let prev_mult = ((tp - prev_entry).abs() / prev_r).max(2.2);
                let new_r = (p.entry_price - p.effective_initial_stop())
                    .abs()
                    .max(p.entry_price.abs() * 1e-12)
                    .max(1e-18);
                match p.side {
                    PositionSideLabel::Long if tp <= target_2r => {
                        let recal = (p.entry_price + prev_mult * new_r)
                            .max(target_2r + new_r * 0.1 + p.entry_price * 0.0015);
                        p.take_profit_price = Some(recal);
                    }
                    PositionSideLabel::Short if tp >= target_2r => {
                        let recal = (p.entry_price - prev_mult * new_r)
                            .min(target_2r - new_r * 0.1 - p.entry_price * 0.0015);
                        p.take_profit_price = if recal.is_finite() && recal > 0.0 && recal < target_2r {
                            Some(recal)
                        } else {
                            None
                        };
                    }
                    _ => {}
                }
            }
            let tp_changed = match (prev_tp, p.take_profit_price) {
                (None, None) => false,
                (Some(a), Some(b)) => (a - b).abs() > a.abs().max(b.abs()).min(1.0) * 1e-9,
                _ => true,
            };
            protection_adjusted =
                (p.stop_price - prev_stop).abs() > p.stop_price.abs().max(prev_stop.abs()).min(1.0) * 1e-9
                    || tp_changed;
            p.leverage = actual_leverage.max(1);
            let new_margin = (p.qty * p.entry_price) / (p.leverage as f64);
            let new_fee = p.entry_price * p.qty * TAKER_FEE_RATE;
            p.margin_used_usdt = new_margin;
            p.entry_fee_usdt = new_fee;
            p.unrealized_pnl_usdt = match p.side {
                PositionSideLabel::Long => (p.mark_price - p.entry_price) * p.qty,
                PositionSideLabel::Short => (p.entry_price - p.mark_price) * p.qty,
            };
            delta_cash = prev_locked - (new_margin + new_fee);
        } else {
            return false;
        }
        self.apply_settled_margin_and_unpnl(delta_cash, 0.0);
        self.refresh_equity();
        self.refresh_all_cross_liq_prices();
        protection_adjusted
    }

    /// Writes back actual Testnet pyramid add-on fill (`executed_add_qty`, `avg_fill_price`,
    /// `actual_leverage`) onto the matching `AutoPosition` and recalibrates weighted entry/margin.
    /// Never truncates already-executed exchange quantities via `quantize_to_step`.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_testnet_pyramid_fill(
        &mut self,
        symbol: &str,
        prev_pos: &AutoPosition,
        prev_available_margin: f64,
        executed_add_qty: f64,
        avg_fill_price: f64,
        actual_leverage: u32,
        _spec: &SymbolTradeSpec,
    ) {
        let total_margin_and_fee_delta = if let Some(p) = self
            .open_positions
            .iter_mut()
            .find(|p| p.symbol.eq_ignore_ascii_case(symbol))
        {
            let add_qty = if executed_add_qty.is_finite() && executed_add_qty > 0.0 {
                executed_add_qty
            } else {
                (p.qty - prev_pos.qty).max(0.0)
            };
            let fill_px = if avg_fill_price.is_finite() && avg_fill_price > 0.0 {
                avg_fill_price
            } else {
                p.entry_price
            };
            let raw_total = prev_pos.qty + add_qty;
            let new_qty = (raw_total * 1e10).round() / 1e10;
            let actual_add = add_qty;
            let new_entry = if new_qty > 0.0 {
                (prev_pos.entry_price * prev_pos.qty + fill_px * actual_add) / new_qty
            } else {
                p.entry_price
            };
            p.leverage = actual_leverage.max(1);
            let add_fee = fill_px * actual_add * TAKER_FEE_RATE;
            p.qty = new_qty;
            p.entry_price = new_entry;
            let new_margin = (p.qty * p.entry_price) / (p.leverage as f64);
            p.margin_used_usdt = new_margin;
            p.entry_fee_usdt = prev_pos.entry_fee_usdt + add_fee;
            p.unrealized_pnl_usdt = match p.side {
                PositionSideLabel::Long => (p.mark_price - p.entry_price) * p.qty,
                PositionSideLabel::Short => (p.entry_price - p.mark_price) * p.qty,
            };
            prev_pos.margin_used_usdt - new_margin - add_fee
        } else {
            return;
        };
        if prev_available_margin.is_finite() && prev_available_margin >= 0.0 {
            self.available_margin_usdt = prev_available_margin;
            // Reconcile from an already-executed Testnet fill: defensive floor at 0 on
            // rounding/fee drift until the next balance sync refreshes exact free margin.
            self.apply_settled_margin_and_unpnl(total_margin_and_fee_delta, 0.0);
        }
        self.refresh_equity();
        self.refresh_all_cross_liq_prices();
    }

    /// Writes back actual Testnet 2R partial-reduce fill (`executed_reduce_qty`, `avg_fill_price`)
    /// onto `PaperPortfolio` and updates the corresponding `"2R 减半保本"` trade record.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_testnet_2r_reduce_fill(
        &mut self,
        symbol: &str,
        prev_pos: &AutoPosition,
        prev_available_margin: f64,
        prev_unpnl_in_avail: f64,
        executed_reduce_qty: f64,
        avg_fill_price: f64,
        _spec: &SymbolTradeSpec,
        now_ms: i64,
    ) {
        let current_stop = self
            .open_positions
            .iter()
            .find(|p| p.symbol.eq_ignore_ascii_case(symbol))
            .map(|p| p.stop_price)
            .unwrap_or_else(|| {
                let t2r = compute_2r_target(
                    prev_pos.side,
                    prev_pos.entry_price,
                    prev_pos.effective_initial_stop(),
                );
                ratchet_breakeven_stop_with_funding(
                    prev_pos.side,
                    prev_pos.stop_price,
                    prev_pos.entry_price,
                    prev_pos.qty,
                    prev_pos.funding_fee_usdt,
                    Some(t2r),
                )
            });
        let current_qty = self
            .open_positions
            .iter()
            .find(|p| p.symbol.eq_ignore_ascii_case(symbol))
            .map(|p| p.qty)
            .unwrap_or(prev_pos.qty * 0.5);
        let actual_reduce_qty = if executed_reduce_qty.is_finite() && executed_reduce_qty > 0.0 {
            executed_reduce_qty.min(prev_pos.qty)
        } else {
            (prev_pos.qty - current_qty).max(0.0)
        };
        if !actual_reduce_qty.is_finite() || actual_reduce_qty <= 0.0 {
            return;
        }
        let fill_px = if avg_fill_price.is_finite() && avg_fill_price > 0.0 {
            avg_fill_price
        } else if prev_pos.mark_price.is_finite() && prev_pos.mark_price > 0.0 {
            prev_pos.mark_price
        } else {
            prev_pos.entry_price
        };

        // Drop tentative paper 2R record created at `now_ms` before writing back authoritative fill
        self.closed_trades.retain(|t| {
            !(t.symbol.eq_ignore_ascii_case(&prev_pos.symbol)
                && t.closed_at_ms == now_ms
                && t.close_reason == "2R 减半保本")
        });
        if prev_unpnl_in_avail.is_finite() {
            self.testnet_unpnl_in_avail = prev_unpnl_in_avail;
        }
        if prev_available_margin.is_finite() && prev_available_margin >= 0.0 {
            self.available_margin_usdt = prev_available_margin;
        }

        let frac = (actual_reduce_qty / prev_pos.qty.max(1e-12)).clamp(0.0, 1.0);
        let released_margin = if prev_pos.margin_used_usdt.is_finite() {
            prev_pos.margin_used_usdt * frac
        } else {
            0.0
        };
        let entry_fee_share =
            if prev_pos.entry_fee_usdt.is_finite() && prev_pos.entry_fee_usdt >= 0.0 {
                prev_pos.entry_fee_usdt * frac
            } else {
                0.0
            };
        let funding_fee_share = if prev_pos.funding_fee_usdt.is_finite() {
            prev_pos.funding_fee_usdt * frac
        } else {
            0.0
        };
        let settlement = compute_trade_settlement_with_funding(
            prev_pos.side,
            prev_pos.entry_price,
            fill_px,
            actual_reduce_qty,
            entry_fee_share,
            funding_fee_share,
        );
        let raw_rem = (prev_pos.qty - actual_reduce_qty).max(0.0);
        let remaining_qty = (raw_rem * 1e10).round() / 1e10;

        if remaining_qty > 1e-9 {
            let mut updated = prev_pos.clone();
            updated.qty = remaining_qty;
            updated.margin_used_usdt = (prev_pos.margin_used_usdt - released_margin).max(0.0);
            updated.entry_fee_usdt = (prev_pos.entry_fee_usdt - entry_fee_share).max(0.0);
            updated.funding_fee_usdt = prev_pos.funding_fee_usdt - funding_fee_share;
            updated.partial_taken = true;
            updated.stop_price = current_stop;
            updated.unrealized_pnl_usdt = match updated.side {
                PositionSideLabel::Long => (updated.mark_price - updated.entry_price) * updated.qty,
                PositionSideLabel::Short => (updated.entry_price - updated.mark_price) * updated.qty,
            };
            if let Some(pos) = self
                .open_positions
                .iter_mut()
                .find(|p| p.symbol.eq_ignore_ascii_case(symbol))
            {
                *pos = updated;
            } else {
                self.open_positions.push(updated);
            }
        } else {
            self.open_positions
                .retain(|p| !p.symbol.eq_ignore_ascii_case(symbol));
        }

        let clamped_relief =
            self.apply_settled_margin_and_unpnl(released_margin, settlement.cash_delta_pnl_usdt);
        let actual_net_pnl = settlement.net_pnl_usdt + clamped_relief;

        let roe_basis = compute_roe_margin_basis(
            prev_pos.entry_price,
            actual_reduce_qty,
            prev_pos.leverage,
            released_margin,
        );
        let trade_id = self.alloc_trade_id(now_ms);
        let trade = SimulatedTrade {
            id: trade_id,
            symbol: prev_pos.symbol.clone(),
            side: prev_pos.side,
            entry_price: prev_pos.entry_price,
            exit_price: fill_px,
            qty: actual_reduce_qty,
            leverage: prev_pos.leverage,
            pnl_usdt: actual_net_pnl,
            pnl_pct: (actual_net_pnl / roe_basis) * 100.0,
            fee_usdt: settlement.total_fee_usdt,
            close_reason: "2R 减半保本".into(),
            opened_at_ms: prev_pos.opened_at_ms,
            closed_at_ms: now_ms,
        };
        self.record_closed_trade(trade);
        self.refresh_all_cross_liq_prices();
    }

    /// Updates a recently recorded full-close `SimulatedTrade` at `now_ms` with Testnet's
    /// authoritative weighted fill price (without applying double slippage).
    pub fn apply_testnet_close_fill(
        &mut self,
        symbol: &str,
        prev_pos: &AutoPosition,
        exact_exit_price: f64,
        now_ms: i64,
    ) {
        if !exact_exit_price.is_finite() || exact_exit_price <= 0.0 {
            return;
        }
        let Some(trade_idx) = self.closed_trades.iter().position(|t| {
            t.symbol.eq_ignore_ascii_case(symbol)
                && t.closed_at_ms == now_ms
                && t.close_reason != "2R 减半保本"
        }) else {
            return;
        };
        let prev_exit_price = self.closed_trades[trade_idx].exit_price;
        let trade_qty = self.closed_trades[trade_idx].qty;
        if (prev_exit_price - exact_exit_price).abs() <= 1e-9 {
            return;
        }
        let frac = if prev_pos.qty.is_finite() && prev_pos.qty > 1e-12 {
            (trade_qty / prev_pos.qty).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let entry_fee_share =
            if prev_pos.entry_fee_usdt.is_finite() && prev_pos.entry_fee_usdt >= 0.0 {
                prev_pos.entry_fee_usdt * frac
            } else {
                0.0
            };
        let safe_funding = if prev_pos.funding_fee_usdt.is_finite() {
            prev_pos.funding_fee_usdt * frac
        } else {
            0.0
        };
        let old_settlement = compute_trade_settlement_with_funding(
            prev_pos.side,
            prev_pos.entry_price,
            prev_exit_price,
            trade_qty,
            entry_fee_share,
            safe_funding,
        );
        let new_settlement = compute_trade_settlement_with_funding(
            prev_pos.side,
            prev_pos.entry_price,
            exact_exit_price,
            trade_qty,
            entry_fee_share,
            safe_funding,
        );
        let old_cash = if old_settlement.cash_delta_pnl_usdt.is_finite() {
            old_settlement.cash_delta_pnl_usdt
        } else {
            0.0
        };
        let new_cash = if new_settlement.cash_delta_pnl_usdt.is_finite() {
            new_settlement.cash_delta_pnl_usdt
        } else {
            0.0
        };
        let cash_diff = new_cash - old_cash;
        let margin_released = if prev_pos.margin_used_usdt.is_finite() {
            prev_pos.margin_used_usdt * frac
        } else {
            0.0
        };
        let roe_basis = compute_roe_margin_basis(
            prev_pos.entry_price,
            trade_qty,
            prev_pos.leverage,
            margin_released,
        );
        let safe_net_pnl = if new_settlement.net_pnl_usdt.is_finite() {
            new_settlement.net_pnl_usdt
        } else {
            0.0
        };
        let safe_fee = if new_settlement.total_fee_usdt.is_finite() {
            new_settlement.total_fee_usdt
        } else {
            0.0
        };
        let clamped_relief = self.apply_settled_margin_and_unpnl(0.0, cash_diff);
        let actual_net_pnl = safe_net_pnl + clamped_relief;
        let trade = &mut self.closed_trades[trade_idx];
        trade.exit_price = exact_exit_price;
        trade.fee_usdt = safe_fee;
        trade.pnl_usdt = actual_net_pnl;
        trade.pnl_pct = (actual_net_pnl / roe_basis) * 100.0;
        self.refresh_equity();
    }

    pub fn emergency_close_all(&mut self, reason: &str, now_ms: i64) -> usize {
        self.kill_switch_triggered = true;
        let symbols: Vec<(String, f64)> = self
            .open_positions
            .iter()
            .map(|p| (p.symbol.clone(), p.mark_price))
            .collect();
        let closed_count = symbols.len();
        for (sym, px) in symbols {
            self.close_symbol_position(&sym, px, reason, now_ms);
        }
        self.refresh_equity();
        closed_count
    }

    pub fn validate_risk_config(risk: &StrategyRiskConfig) -> StrategyRiskConfig {
        RiskGuard::sanitize_config(StrategyConfig {
            risk: risk.clone(),
            ..Default::default()
        })
        .risk
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indicators::tests::make_bar;
    use crate::risk::StrategyPreset;

    #[test]
    fn test_paper_portfolio_steps_and_emergency_kill_switch_flattens_all() {
        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));

        let mut cfg = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::TrendBreakout,
            ..Default::default()
        };
        cfg.symbols = vec!["SOLUSDT".into()];
        let mut paper = PaperPortfolio::new(1_000.0, 55 * 900_000);
        let msg = paper.step_bar("SOLUSDT", &bars, &cfg, 1.0, 55 * 900_000);
        assert!(msg.is_some());
        assert_eq!(paper.open_positions.len(), 1);

        let closed = paper.emergency_close_all("用户点击紧急全平", 56 * 900_000);
        assert_eq!(closed, 1);
        assert!(paper.open_positions.is_empty());
        assert!(paper.kill_switch_triggered);
        assert_eq!(paper.closed_trades.len(), 1);
    }

    #[test]
    fn test_paper_portfolio_new_clamps_extreme_and_nonfinite_capital() {
        let huge = PaperPortfolio::new(1e308, 0);
        assert!(
            (huge.initial_capital_usdt - 10_000_000.0).abs() < 1e-6,
            "1e308 should clamp to 10_000_000.0, got {}",
            huge.initial_capital_usdt
        );
        assert!((huge.equity_usdt - 10_000_000.0).abs() < 1e-6);

        let inf_p = PaperPortfolio::new(f64::INFINITY, 0);
        assert!((inf_p.initial_capital_usdt - 1_000.0).abs() < 1e-6);

        let nan_p = PaperPortfolio::new(f64::NAN, 0);
        assert!((nan_p.initial_capital_usdt - 1_000.0).abs() < 1e-6);

        let neg_p = PaperPortfolio::new(-500.0, 0);
        assert!((neg_p.initial_capital_usdt - 10.0).abs() < 1e-6);
        assert!(neg_p.is_sane());

        // is_sane rejects corrupted persisted margin / open position values
        let mut bad_margin = PaperPortfolio::new(1_000.0, 0);
        bad_margin.available_margin_usdt = 1e308;
        assert!(!bad_margin.is_sane());

        let mut bad_cap = PaperPortfolio::new(1_000.0, 0);
        bad_cap.initial_capital_usdt = 0.0;
        assert!(!bad_cap.is_sane());

        // close_symbol_position with NaN exit price never zeroes available_margin_usdt
        let mut p = PaperPortfolio::new(1_000.0, 0);
        p.available_margin_usdt = 800.0;
        p.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.01,
            entry_price: 50_000.0,
            mark_price: 50_500.0,
            initial_stop: 49_000.0,
            stop_price: 49_000.0,
            take_profit_price: None,
            liquidation_price: 40_000.0,
            leverage: 5,
            margin_used_usdt: 200.0,
            unrealized_pnl_usdt: 5.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 0,
            entry_fee_usdt: 0.0,
            opened_bar_open_time_ms: None,
            entry_mode: None,
            last_funding_bucket: None,
            funding_fee_usdt: 0.0,
        });
        p.close_symbol_position("BTCUSDT", f64::NAN, "异常K线", 1);
        assert!(p.available_margin_usdt.is_finite() && p.available_margin_usdt > 900.0);
    }

    #[test]
    fn test_step_bar_does_not_re_evaluate_or_wick_stop_on_same_closed_bar() {
        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Breakout bar with long lower wick (low = 105.0, close = 121.0)
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 105.0, 121.0));

        let mut cfg = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::TrendBreakout,
            ..Default::default()
        };
        cfg.symbols = vec!["SOLUSDT".into()];
        let mut paper = PaperPortfolio::new(1_000.0, 55 * 900_000);

        let first = paper.step_bar("SOLUSDT", &bars, &cfg, 1.0, 55 * 900_000 + 5_000);
        assert!(first.is_some(), "should open position on closed breakout bar");
        assert_eq!(paper.open_positions.len(), 1);
        assert!(paper.open_positions[0].stop_price > 105.0);

        // Live forming candle updates mark_price to 122.0
        paper.update_mark_price("SOLUSDT", 122.0);

        // 30s later: same closed bar is passed again; must NOT overwrite mark_price or stop out on old wick
        let second = paper.step_bar("SOLUSDT", &bars, &cfg, 1.0, 55 * 900_000 + 35_000);
        assert!(second.is_none(), "same closed bar must not re-evaluate: {second:?}");
        assert_eq!(paper.open_positions.len(), 1, "position must remain open");
        assert!(paper.closed_trades.is_empty(), "must not trigger historical wick stop-loss");
        assert!(
            (paper.open_positions[0].mark_price - 122.0).abs() < 1e-6,
            "old closed bar must not overwrite live mark_price"
        );
    }

    #[test]
    fn test_step_bar_enforces_liquidation_and_pyramid_recalculates_liq_price() {
        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));

        let mut cfg = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::CompoundRollingExp,
            risk: StrategyRiskConfig {
                risk_per_trade_pct: 5.0,
                max_leverage: 10,
                daily_max_drawdown_pct: 25.0,
                ..Default::default()
            },
            ..Default::default()
        };
        cfg.symbols = vec!["SOLUSDT".into()];
        let mut paper = PaperPortfolio::new(1_000.0, 55 * 900_000);
        let open_msg = paper.step_bar("SOLUSDT", &bars, &cfg, 1.0, 55 * 900_000 + 1_000);
        assert!(open_msg.is_some());
        let liq_initial = paper.open_positions[0].liquidation_price;

        // Next bar moves to 127.6 (reaches >= +1.5R for AddPyramid while staying below 4*ATR take-profit ~129.0)
        bars.push(make_bar(56 * 900_000, 121.0, 127.8, 120.8, 127.6));
        let pyr_msg = paper.step_bar("SOLUSDT", &bars, &cfg, 1.0, 56 * 900_000 + 1_000);
        assert!(
            pyr_msg.as_deref().is_some_and(|m| m.contains("加码")),
            "expected pyramid add, got {pyr_msg:?}"
        );
        assert_eq!(paper.open_positions[0].pyramid_count, 1);
        let liq_after_pyramid = paper.open_positions[0].liquidation_price;
        assert!(
            liq_after_pyramid > liq_initial,
            "liquidation_price must be recalculated upward after Long pyramid add: before={liq_initial}, after={liq_after_pyramid}"
        );

        // Same bar again must NOT pyramid a second time
        let dup_pyr = paper.step_bar("SOLUSDT", &bars, &cfg, 1.0, 56 * 900_000 + 31_000);
        assert!(dup_pyr.is_none());
        assert_eq!(paper.open_positions[0].pyramid_count, 1);

        // Crash bar breaches recalculated liquidation_price (raise stop? keep stop below liq or verify liq checked before stop)
        // Here liquidation_price (~112.4) is above stop? Even if stop is higher, force stop below liq to isolate liq check:
        paper.open_positions[0].stop_price = liq_after_pyramid * 0.9;
        bars.push(make_bar(
            57 * 900_000,
            131.0,
            131.2,
            liq_after_pyramid - 1.0,
            liq_after_pyramid - 0.5,
        ));
        let liq_msg = paper.step_bar("SOLUSDT", &bars, &cfg, 1.0, 57 * 900_000 + 1_000);
        assert!(
            liq_msg.as_deref().is_some_and(|m| m.contains("强平")),
            "expected liquidation trigger, got {liq_msg:?}"
        );
        assert!(paper.open_positions.is_empty());
        assert!(paper.closed_trades[0].close_reason.contains("强平"));
    }

    #[test]
    fn test_paper_round_trip_fee_reconciles_equity_and_trade_pnl() {
        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));

        let mut cfg = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::TrendBreakout,
            ..Default::default()
        };
        cfg.symbols = vec!["SOLUSDT".into()];
        let mut paper = PaperPortfolio::new(1_000.0, 55 * 900_000);
        paper
            .step_bar("SOLUSDT", &bars, &cfg, 1.0, 55 * 900_000 + 1_000)
            .expect("open");
        let pos = paper.open_positions[0].clone();

        // Exit with micro gross gain (~0.075% after exit slippage): beats 1x close fee (0.05%)
        // but loses after round-trip open+close fees (0.10%)!
        let raw_exit = pos.entry_price * 1.00105;
        paper.close_symbol_position("SOLUSDT", raw_exit, "微利测试平仓", 55 * 900_000 + 2_000);

        assert_eq!(paper.closed_trades.len(), 1);
        let trade = &paper.closed_trades[0];
        let close_only_fee = trade.exit_price * trade.qty * TAKER_FEE_RATE;
        assert!(
            trade.fee_usdt > close_only_fee * 1.5,
            "fee_usdt must include entry + exit fees, got {} vs close_only {}",
            trade.fee_usdt,
            close_only_fee
        );
        assert!(
            trade.pnl_usdt < 0.0,
            "micro-profit not covering round-trip fee must be net negative, got {}",
            trade.pnl_usdt
        );
        assert!(
            (paper.equity_usdt - paper.initial_capital_usdt - trade.pnl_usdt).abs() < 1e-6,
            "equity delta ({}) must equal recorded pnl_usdt ({})",
            paper.equity_usdt - paper.initial_capital_usdt,
            trade.pnl_usdt
        );
    }

    #[test]
    fn test_legacy_paper_portfolio_json_deserializes_and_skips_preopen_wick() {
        let legacy_json = r#"{
            "initial_capital_usdt": 1000.0,
            "available_margin_usdt": 799.5,
            "equity_usdt": 1000.0,
            "daily_anchor_equity_usdt": 1000.0,
            "last_day_bucket": 572,
            "circuit_breaker_reason": null,
            "kill_switch_triggered": false,
            "open_positions": [{
                "symbol": "SOLUSDT",
                "side": "Long",
                "qty": 5.0,
                "entry_price": 121.0,
                "mark_price": 121.0,
                "stop_price": 116.0,
                "take_profit_price": 130.0,
                "liquidation_price": 109.0,
                "leverage": 5,
                "margin_used_usdt": 200.0,
                "unrealized_pnl_usdt": 0.0,
                "pyramid_count": 0,
                "opened_at_ms": 49505000
            }],
            "closed_trades": [],
            "last_regime": "Trending"
        }"#;
        let mut paper: PaperPortfolio =
            serde_json::from_str(legacy_json).expect("legacy json must deserialize");
        assert!(paper.is_sane());

        // Feed the bar that closed at 49_500_000 (opened_at_ms = 49_505_000 > close_time_ms)
        let mut bars = Vec::new();
        for i in 0..55 {
            let p = 100.0 + (i as f64) * 0.25;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        let mut last = make_bar(55 * 900_000 - 60_000, 114.5, 121.5, 105.0, 121.0);
        last.close_time_ms = 49_500_000;
        bars.push(last);

        let mut cfg = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::TrendBreakout,
            ..Default::default()
        };
        cfg.symbols = vec!["SOLUSDT".into()];
        let _ = paper.step_bar("SOLUSDT", &bars, &cfg, 1.0, 49_535_000);
        assert_eq!(paper.open_positions.len(), 1, "legacy position opened after bar close must not be stopped out by pre-open wick");
    }

    #[test]
    fn test_paper_portfolio_step_bar_with_spec_uses_authoritative_exchange_spec() {
        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));

        let mut cfg = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::TrendBreakout,
            ..Default::default()
        };
        cfg.symbols = vec!["CUSTOMUSDT".into()];
        let custom_spec = SymbolTradeSpec {
            symbol: "CUSTOMUSDT".into(),
            base_asset: "CUSTOM".into(),
            quote_asset: "USDT".into(),
            tick_size: 0.01,
            step_size: 2.0,
            min_qty: 2.0,
            min_notional: 5.0,
            price_precision: 2,
            quantity_precision: 0,
            ..Default::default()
        };

        let mut paper = PaperPortfolio::new(1_000.0, 55 * 900_000);
        let msg = paper.step_bar_with_spec(
            "CUSTOMUSDT",
            &bars,
            &cfg,
            Some(&custom_spec),
            1.0,
            55 * 900_000,
        );
        assert!(msg.is_some());
        assert_eq!(paper.open_positions.len(), 1);
        let qty = paper.open_positions[0].qty;
        assert!(
            qty >= 2.0 && ((qty / 2.0) - (qty / 2.0).round()).abs() < 1e-9,
            "paper qty {qty} must quantize to authoritative step_size=2.0"
        );
    }

    #[test]
    fn test_paper_2r_partial_take_profit_and_breakeven_matches_backtest() {
        // Construct MeanReversion setup where TP >= 2.2R > 2R target
        let mut bars = Vec::new();
        for i in 0..55 {
            let p = 100.0 + ((i % 4) as f64) * 0.15;
            bars.push(make_bar(i * 900_000, p - 0.1, p + 0.3, p - 0.3, p));
        }
        // Sharp 3-bar drop to oversold (RSI <= 34) touching lower Bollinger band, then bullish reversal bar
        bars.push(make_bar(55 * 900_000, 100.2, 100.3, 96.0, 96.2));
        bars.push(make_bar(56 * 900_000, 96.2, 96.4, 93.0, 93.2));
        bars.push(make_bar(57 * 900_000, 93.2, 95.6, 92.8, 95.4));

        let spec = default_symbol_trade_spec("SOLUSDT");
        let mut cfg = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::MeanReversion,
            risk: StrategyRiskConfig {
                daily_max_drawdown_pct: 25.0,
                ..Default::default()
            },
            ..Default::default()
        };
        cfg.symbols = vec!["SOLUSDT".into()];

        let mut paper = PaperPortfolio::new(1_000.0, 57 * 900_000);
        paper
            .step_bar_with_spec("SOLUSDT", &bars, &cfg, Some(&spec), 1.0, 57 * 900_000 + 1_000)
            .expect("open MeanReversion long on bar 57");
        let open_pos = paper.open_positions[0].clone();
        let initial_qty = open_pos.qty;
        let r_dist = (open_pos.entry_price - open_pos.stop_price).abs();
        let target_2r = open_pos.entry_price + 2.0 * r_dist;
        let tp_price = open_pos.take_profit_price.unwrap_or(target_2r + 5.0);
        let bar58_high = target_2r + 0.05;
        assert!(
            bar58_high < tp_price,
            "test setup requires 2R ({target_2r}) < TP ({tp_price})"
        );
        // Bar 58: reaches 2R without hitting full TP (and close stays < bb_mid so CloseAll doesn't fire)
        bars.push(make_bar(
            58 * 900_000,
            95.4,
            bar58_high,
            95.0,
            96.0,
        ));

        let msg58 = paper.step_bar_with_spec(
            "SOLUSDT",
            &bars,
            &cfg,
            Some(&spec),
            1.0,
            58 * 900_000 + 1_000,
        );
        assert!(
            msg58.as_deref().is_some_and(|m| m.contains("2R")),
            "paper must emit 2R 减半保本 log, got {msg58:?}"
        );
        assert_eq!(paper.closed_trades.len(), 1, "paper must record partial 2R close trade");
        assert_eq!(paper.closed_trades[0].close_reason, "2R 减半保本");
        assert_eq!(paper.open_positions.len(), 1, "remaining half must stay open");
        assert!(
            paper.open_positions[0].qty < initial_qty,
            "qty must halve after 2R: initial={initial_qty}, after={}",
            paper.open_positions[0].qty
        );
        let expected_be_min = open_pos.entry_price * 1.001;
        assert!(
            paper.open_positions[0].stop_price >= expected_be_min
                && paper.open_positions[0].stop_price < open_pos.entry_price * 1.005,
            "stop_price must ratchet to fee-buffered breakeven >= {expected_be_min}, got {}",
            paper.open_positions[0].stop_price
        );

        // Bar 59: pullback to entry_price - 0.2 triggers breakeven stop on remaining half with >= 0 net PnL
        bars.push(make_bar(
            59 * 900_000,
            96.0,
            96.2,
            open_pos.entry_price - 0.2,
            open_pos.entry_price - 0.1,
        ));
        let _ = paper.step_bar_with_spec(
            "SOLUSDT",
            &bars,
            &cfg,
            Some(&spec),
            1.0,
            59 * 900_000 + 1_000,
        );
        assert!(paper.open_positions.is_empty(), "breakeven stop must close remaining half");
        assert_eq!(paper.closed_trades.len(), 2);
        assert!(
            paper.closed_trades[0].pnl_usdt >= 0.0,
            "breakeven stop-out must not lose money after fees/slippage, got {}",
            paper.closed_trades[0].pnl_usdt
        );

        let bt = crate::backtest::run_backtest_with_spec(
            "SOLUSDT",
            "15m",
            StrategyPreset::MeanReversion,
            &bars,
            &cfg.risk,
            Some(&spec),
        );
        assert_eq!(bt.total_trades, 2, "backtest must produce the exact same 2 trades");
        assert!(
            (paper.equity_usdt - bt.final_equity_usdt).abs() <= 0.05,
            "paper equity ({}) must match backtest final_equity ({})",
            paper.equity_usdt,
            bt.final_equity_usdt
        );
    }

    #[test]
    fn test_paper_pyramid_preserves_initial_stop_for_unrealized_r_parity_with_backtest() {
        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Bar 55: opens Long (~121.04)
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));

        let spec = default_symbol_trade_spec("SOLUSDT");
        let mut cfg = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::CompoundRollingExp,
            risk: StrategyRiskConfig {
                max_leverage: 10,
                daily_max_drawdown_pct: 25.0,
                ..Default::default()
            },
            ..Default::default()
        };
        cfg.symbols = vec!["SOLUSDT".into()];

        let mut paper = PaperPortfolio::new(1_000.0, 55 * 900_000);
        paper
            .step_bar_with_spec("SOLUSDT", &bars, &cfg, Some(&spec), 1.0, 55 * 900_000 + 1_000)
            .expect("open");
        let entry0 = paper.open_positions[0].entry_price;
        let stop0 = paper.open_positions[0].stop_price;
        let r0 = (entry0 - stop0).abs();

        // Bar 56: close at +1.6R (high stays < 2R) -> triggers 1st AddPyramid and raises stop_price!
        let bar56_close = entry0 + 1.6 * r0;
        bars.push(make_bar(
            56 * 900_000,
            121.0,
            bar56_close + 0.2,
            120.8,
            bar56_close,
        ));
        let msg56 = paper.step_bar_with_spec(
            "SOLUSDT",
            &bars,
            &cfg,
            Some(&spec),
            1.0,
            56 * 900_000 + 1_000,
        );
        assert!(msg56.as_deref().is_some_and(|m| m.contains("加码")));
        assert_eq!(paper.open_positions[0].pyramid_count, 1);

        // Bar 57: close stays below 1.4R relative to initial_stop (but > 1.5R relative to raised stop_price)
        let avg_entry = paper.open_positions[0].entry_price;
        let raised_stop = paper.open_positions[0].stop_price;
        assert!(raised_stop > stop0, "pyramid must have tightened stop_price");
        let bar57_close = avg_entry + 1.35 * r0;
        bars.push(make_bar(
            57 * 900_000,
            bar56_close,
            bar57_close + 0.1,
            bar56_close - 0.3,
            bar57_close,
        ));
        let _ = paper.step_bar_with_spec(
            "SOLUSDT",
            &bars,
            &cfg,
            Some(&spec),
            1.0,
            57 * 900_000 + 1_000,
        );

        let bt = crate::backtest::run_backtest_with_spec(
            "SOLUSDT",
            "15m",
            StrategyPreset::CompoundRollingExp,
            &bars,
            &cfg.risk,
            Some(&spec),
        );
        // Backtest uses initial_stop so unrealized_r = 1.35 < 1.5 -> does NOT pyramid a 2nd time.
        // Paper must match backtest and stay at pyramid_count == 1 (and equal qty/equity at bar 57 close).
        assert_eq!(
            paper.open_positions[0].pyramid_count, 1,
            "paper must use initial_stop for unrealized_r and not falsely trigger 2nd pyramid"
        );
        paper.close_symbol_position("SOLUSDT", bar57_close, "回测期末结算", 57 * 900_000 + 2_000);
        assert!(
            (paper.equity_usdt - bt.final_equity_usdt).abs() <= 0.02,
            "paper equity ({}) must match backtest ({}) after settlement",
            paper.equity_usdt,
            bt.final_equity_usdt
        );
    }

    #[test]
    fn test_paper_trade_ids_stay_unique_past_200_history_cap() {
        let mut paper = PaperPortfolio::new(10_000.0, 1_000);
        for i in 0..205 {
            paper.open_positions.push(AutoPosition {
                symbol: "BTCUSDT".into(),
                side: PositionSideLabel::Long,
                qty: 0.01,
                entry_price: 50_000.0,
                mark_price: 50_100.0,
                initial_stop: 49_000.0,
                stop_price: 49_000.0,
                take_profit_price: None,
                liquidation_price: 40_000.0,
                leverage: 5,
                margin_used_usdt: 100.0,
                unrealized_pnl_usdt: 1.0,
                pyramid_count: 0,
                partial_taken: false,
                opened_at_ms: i,
                entry_fee_usdt: 0.25,
                opened_bar_open_time_ms: None,
                ..Default::default()
            });
            paper.close_symbol_position("BTCUSDT", 50_200.0, "平仓", 9_999);
        }
        assert_eq!(paper.closed_trades.len(), 200);
        let ids: std::collections::HashSet<&str> =
            paper.closed_trades.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            ids.len(),
            200,
            "all 200 retained trade IDs must remain unique even with identical now_ms"
        );
    }

    #[test]
    fn test_paper_step_bar_with_options_protects_orphan_position_without_opening_new_trades() {
        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));

        let cfg = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::TrendBreakout,
            symbols: vec!["BTCUSDT".into()],
            ..Default::default()
        };

        let mut paper = PaperPortfolio::new(1_000.0, 55 * 900_000);
        let msg_no_open = paper.step_bar_with_options(
            "SOLUSDT",
            &bars,
            &cfg,
            None,
            1.0,
            55 * 900_000,
            false,
        );
        assert!(msg_no_open.is_none());
        assert!(paper.open_positions.is_empty());

        paper.open_positions.push(AutoPosition {
            symbol: "SOLUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 2.0,
            entry_price: 120.0,
            mark_price: 121.0,
            initial_stop: 118.0,
            stop_price: 118.0,
            take_profit_price: None,
            liquidation_price: 95.0,
            leverage: 5,
            margin_used_usdt: 48.0,
            unrealized_pnl_usdt: 2.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 55 * 900_000,
            entry_fee_usdt: 0.12,
            opened_bar_open_time_ms: Some(55 * 900_000),
            ..Default::default()
        });
        paper.available_margin_usdt = 950.0;
        bars.push(make_bar(56 * 900_000, 121.0, 121.2, 117.0, 118.5));
        let msg_sl = paper.step_bar_with_options(
            "SOLUSDT",
            &bars,
            &cfg,
            None,
            1.0,
            56 * 900_000 + 1_000,
            false,
        );
        assert!(msg_sl.as_deref().is_some_and(|m| m.contains("触发硬止损")));
        assert!(paper.open_positions.is_empty());
        assert_eq!(paper.closed_trades.len(), 1);
    }

    #[test]
    fn test_paper_sync_testnet_account_and_apply_fill_calibrate_ledger() {
        let mut paper = PaperPortfolio::new(100_000.0, 1_000);
        let (changed, logs) = paper.sync_testnet_account(2_000.0, &[], 2_000);
        assert!(changed);
        assert!(logs.is_empty());
        assert!((paper.available_margin_usdt - 2_000.0).abs() < 1e-6);
        assert!((paper.equity_usdt - 2_000.0).abs() < 1e-6);
        assert!((paper.daily_anchor_equity_usdt - 2_000.0).abs() < 1e-6);
        assert!(RiskGuard::check_daily_breaker(
            paper.equity_usdt,
            paper.daily_anchor_equity_usdt,
            &StrategyRiskConfig::default()
        )
        .is_none());

        paper.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.05,
            entry_price: 50_000.0,
            mark_price: 50_000.0,
            initial_stop: 49_000.0,
            stop_price: 49_000.0,
            take_profit_price: None,
            liquidation_price: 40_000.0,
            leverage: 5,
            margin_used_usdt: 500.0,
            unrealized_pnl_usdt: 0.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 2_500,
            entry_fee_usdt: 1.25,
            opened_bar_open_time_ms: None,
            ..Default::default()
        });
        paper.available_margin_usdt = 1_498.75;
        paper.apply_testnet_open_fill("BTCUSDT", 0.04, 50_500.0, 10);
        let pos = &paper.open_positions[0];
        assert!((pos.qty - 0.04).abs() < 1e-9);
        assert!((pos.entry_price - 50_500.0).abs() < 1e-6);
        assert_eq!(pos.leverage, 10);
        assert!((pos.margin_used_usdt - 202.0).abs() < 1e-6);

        let (closed_changed, close_logs) = paper.sync_testnet_account(1_990.0, &[], 3_000);
        assert!(closed_changed);
        assert_eq!(close_logs.len(), 1);
        assert!(paper.open_positions.is_empty());
        assert_eq!(paper.closed_trades.len(), 1);
        assert!((paper.available_margin_usdt - 1_990.0).abs() < 1e-6);

        let tn_pos = TestnetPosition {
            symbol: "ETHUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 1.0,
            entry_price: 2_000.0,
            mark_price: 1_950.0,
            unrealized_pnl_usdt: -50.0,
            leverage: 10,
        };
        paper.open_positions.push(AutoPosition {
            symbol: "ETHUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 1.0,
            entry_price: 2_000.0,
            mark_price: 1_950.0,
            initial_stop: 1_900.0,
            stop_price: 1_900.0,
            take_profit_price: None,
            liquidation_price: 1_800.0,
            leverage: 10,
            margin_used_usdt: 200.0,
            unrealized_pnl_usdt: -50.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 3_500,
            entry_fee_usdt: 1.0,
            opened_bar_open_time_ms: None,
            ..Default::default()
        });
        let _ = paper.sync_testnet_account_with_info(
            TestnetBalanceInfo {
                wallet_balance: 1_000.0,
                available_balance: 750.0,
                cross_un_pnl: Some(-50.0),
            },
            &[tn_pos],
            4_000,
        );
        assert!(
            (paper.equity_usdt - 950.0).abs() < 1e-6,
            "cross-margin equity must equal wallet + crossUnPnl = 950, got {}",
            paper.equity_usdt
        );
        assert!((paper.available_margin_usdt - 750.0).abs() < 1e-6);

        let prev_eth = paper.open_positions[0].clone();
        let eth_spec = default_symbol_trade_spec("ETHUSDT");
        paper.apply_testnet_pyramid_fill("ETHUSDT", &prev_eth, 750.0, 1.0, 2_000.0, 20, &eth_spec);
        assert!(
            (paper.equity_usdt - 899.0).abs() < 1e-4,
            "pyramid equity must conserve prior equity minus new leg unrealized PnL & fee = 899, got {}",
            paper.equity_usdt
        );
    }

    #[test]
    fn test_cross_margin_floored_available_balance_and_intra_cycle_close_preserve_equity() {
        let mut paper = PaperPortfolio::new(1_000.0, 1_000);
        paper.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.9,
            entry_price: 10_000.0,
            mark_price: 9_666.666666666666,
            initial_stop: 9_000.0,
            stop_price: 9_000.0,
            take_profit_price: None,
            liquidation_price: 8_900.0,
            leverage: 10,
            margin_used_usdt: 900.0,
            unrealized_pnl_usdt: -300.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 1_000,
            entry_fee_usdt: 4.5,
            opened_bar_open_time_ms: None,
            ..Default::default()
        });
        // Negative crossUnPnl (-300) exceeds free wallet (1000 - 900 = 100), so Binance floors availableBalance at 0.
        let tn_pos = TestnetPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.9,
            entry_price: 10_000.0,
            mark_price: 9_666.666666666666,
            unrealized_pnl_usdt: -300.0,
            leverage: 10,
        };
        let _ = paper.sync_testnet_account_with_info(
            TestnetBalanceInfo {
                wallet_balance: 1_000.0,
                available_balance: 0.0,
                cross_un_pnl: Some(-300.0),
            },
            &[tn_pos],
            2_000,
        );
        assert!(
            (paper.equity_usdt - 700.0).abs() < 1e-4,
            "floored availableBalance must still yield equity = wallet + crossUnPnl = 700, got {}",
            paper.equity_usdt
        );
        assert!((paper.available_margin_usdt - 0.0).abs() < 1e-9);

        // Intra-cycle close of that synced position must settle available_margin_usdt back to equity.
        paper.close_symbol_position("BTCUSDT", 9_666.666666666666, "测试平仓", 3_000);
        assert!((paper.equity_usdt - paper.available_margin_usdt).abs() < 1e-6);
        assert!(
            paper.equity_usdt > 690.0 && paper.equity_usdt < 700.0,
            "equity after closing at -300 + exit fee+slip should stay near ~694, got {}",
            paper.equity_usdt
        );

        // Profitable cross-margin synced position: intra-cycle partial 2R close must not double-count unPnL.
        let mut prof = PaperPortfolio::new(1_000.0, 1_000);
        prof.open_positions.push(AutoPosition {
            symbol: "ETHUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 1.0,
            entry_price: 2_000.0,
            mark_price: 2_100.0,
            initial_stop: 1_950.0,
            stop_price: 1_950.0,
            take_profit_price: None,
            liquidation_price: 1_800.0,
            leverage: 10,
            margin_used_usdt: 200.0,
            unrealized_pnl_usdt: 100.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 1_000,
            entry_fee_usdt: 1.0,
            opened_bar_open_time_ms: None,
            ..Default::default()
        });
        let eth_tn = TestnetPosition {
            symbol: "ETHUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 1.0,
            entry_price: 2_000.0,
            mark_price: 2_100.0,
            unrealized_pnl_usdt: 100.0,
            leverage: 10,
        };
        let _ = prof.sync_testnet_account_with_info(
            TestnetBalanceInfo {
                wallet_balance: 1_000.0,
                available_balance: 900.0, // 800 free + 100 crossUnPnl
                cross_un_pnl: Some(100.0),
            },
            &[eth_tn],
            2_000,
        );
        assert!((prof.equity_usdt - 1_100.0).abs() < 1e-6);
        let _ = prof.partial_close_symbol_for_2r("ETHUSDT", 2_100.0, 0.5, 0.5, "2R 减半保本", 3_000);
        // After closing half (+50 realized - exit fee/slip), availableBalance = 900 + 100 margin - ~0.5 fee/slip ≈ 999
        assert!(
            prof.available_margin_usdt < 1_010.0,
            "partial close must not double-count settled unPnL into available_margin_usdt: got {}",
            prof.available_margin_usdt
        );
        assert!((prof.equity_usdt - 1_099.0).abs() < 1.0);
    }

    #[test]
    fn test_pyramid_rejects_when_leverage_reduction_margin_exceeds_available() {
        let cfg = StrategyConfig {
            preset: StrategyPreset::CompoundRollingExp,
            risk: StrategyRiskConfig {
                max_leverage: 2, // Reduced from existing position's 10x leverage
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bars = Vec::new();
        for i in 0..55 {
            let p = 100.0 + (i as f64) * 0.4;
            bars.push(make_bar(i * 60_000, p - 0.2, p + 0.5, p - 0.3, p));
        }
        // Strong uptrend bar while already Long at +4.9R triggers AddPyramid
        bars.push(make_bar(55 * 60_000, 121.0, 125.0, 120.5, 124.5));

        let mut paper = PaperPortfolio::new(1_000.0, 0);
        paper.available_margin_usdt = 150.0;
        paper.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 10.0,
            entry_price: 100.0,
            mark_price: 124.5,
            initial_stop: 95.0,
            stop_price: 100.0,
            take_profit_price: None,
            liquidation_price: 90.0,
            leverage: 10,
            margin_used_usdt: 100.0,
            unrealized_pnl_usdt: 245.0,
            pyramid_count: 0,
            partial_taken: true,
            opened_at_ms: 0,
            entry_fee_usdt: 0.5,
            opened_bar_open_time_ms: Some(1_000),
            ..Default::default()
        });
        paper.refresh_equity();
        paper.daily_anchor_equity_usdt = paper.equity_usdt;
        let pre_sig = crate::evaluate_signal_at(
            cfg.preset,
            &bars,
            bars.len() - 1,
            Some(PositionSideLabel::Long),
            4.9,
            0,
        );
        assert_eq!(pre_sig.action, crate::SignalAction::AddPyramid);

        let before_pos = paper.open_positions[0].clone();
        let before_avail = paper.available_margin_usdt;

        let msg = paper.step_bar("BTCUSDT", &bars, &cfg, 1.0, 56 * 60_000);
        assert!(msg.is_none(), "pyramid must be rejected when leverage reduction margin exceeds available cash: {msg:?}");
        assert_eq!(paper.open_positions[0].pyramid_count, before_pos.pyramid_count);
        assert!((paper.open_positions[0].qty - before_pos.qty).abs() < 1e-9);
        assert!((paper.available_margin_usdt - before_avail).abs() < 1e-9);
    }

    #[test]
    fn test_cross_margin_positive_unpnl_funding_pyramid_conserves_equity() {
        let mut paper = PaperPortfolio::new(1_000.0, 1_000);
        paper.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.4,
            entry_price: 10_000.0,
            mark_price: 11_000.0,
            initial_stop: 9_500.0,
            stop_price: 10_000.0,
            take_profit_price: None,
            liquidation_price: 8_900.0,
            leverage: 10,
            margin_used_usdt: 400.0,
            unrealized_pnl_usdt: 400.0,
            pyramid_count: 0,
            partial_taken: true,
            opened_at_ms: 1_000,
            entry_fee_usdt: 2.0,
            opened_bar_open_time_ms: None,
            ..Default::default()
        });
        let tn_pos = TestnetPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.4,
            entry_price: 10_000.0,
            mark_price: 11_000.0,
            unrealized_pnl_usdt: 400.0,
            leverage: 10,
        };
        let _ = paper.sync_testnet_account_with_info(
            TestnetBalanceInfo {
                wallet_balance: 1_000.0,
                available_balance: 1_000.0, // 600 free wallet + 400 positive crossUnPnl
                cross_un_pnl: Some(400.0),
            },
            &[tn_pos],
            2_000,
        );
        assert!((paper.equity_usdt - 1_400.0).abs() < 1e-6);

        let prev_pos = paper.open_positions[0].clone();
        let btc_spec = default_symbol_trade_spec("BTCUSDT");
        // Add 0.7 BTC @ 11_000 at 10x: additional margin ~ 770 + fee 3.85 > 600 free wallet, funded by +400 unPnL
        paper.apply_testnet_pyramid_fill("BTCUSDT", &prev_pos, 1_000.0, 0.7, 11_000.0, 10, &btc_spec);
        let expected_fee = 0.7 * 11_000.0 * TAKER_FEE_RATE;
        // Exact remaining available = 1000 - (770 + fee) = 226.15; equity = 1400 - fee = 1396.15
        assert!(
            (paper.available_margin_usdt - (230.0 - expected_fee)).abs() < 1e-4,
            "available must conserve crossUnPnl-funded margin, got {}",
            paper.available_margin_usdt
        );
        assert!(
            (paper.equity_usdt - (1_400.0 - expected_fee)).abs() < 1e-4,
            "equity must conserve 1400 - add_fee, got {}",
            paper.equity_usdt
        );

        // Subsequent Testnet account sync with negative free_wallet (1000 - 1170 = -170) preserves equity = wallet + crossUnPnl
        let tn_pos_after = TestnetPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 1.1,
            entry_price: 10_636.363636363636,
            mark_price: 11_000.0,
            unrealized_pnl_usdt: 400.0,
            leverage: 10,
        };
        let _ = paper.sync_testnet_account_with_info(
            TestnetBalanceInfo {
                wallet_balance: 1_000.0 - expected_fee,
                available_balance: 230.0 - expected_fee,
                cross_un_pnl: Some(400.0),
            },
            &[tn_pos_after],
            3_000,
        );
        assert!(
            (paper.equity_usdt - (1_400.0 - expected_fee)).abs() < 1e-4,
            "sync with negative wallet-minus-locked must keep equity = wallet + crossUnPnl, got {}",
            paper.equity_usdt
        );
    }

    #[test]
    fn test_is_sane_rejects_corrupted_or_oversized_closed_trades() {
        let mut bad_nan_trade = PaperPortfolio::new(1_000.0, 0);
        bad_nan_trade.closed_trades.push(SimulatedTrade {
            id: "t1".into(),
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            entry_price: 50_000.0,
            exit_price: 51_000.0,
            qty: 0.1,
            leverage: 5,
            pnl_usdt: f64::NAN,
            pnl_pct: 2.0,
            fee_usdt: 1.0,
            close_reason: "test".into(),
            opened_at_ms: 1_000,
            closed_at_ms: 2_000,
        });
        assert!(!bad_nan_trade.is_sane(), "closed_trades with NaN pnl_usdt must fail is_sane");

        let mut oversized = PaperPortfolio::new(1_000.0, 0);
        for i in 0..205 {
            oversized.closed_trades.push(SimulatedTrade {
                id: format!("t-{i}"),
                symbol: "BTCUSDT".into(),
                side: PositionSideLabel::Long,
                entry_price: 50_000.0,
                exit_price: 50_100.0,
                qty: 0.01,
                leverage: 5,
                pnl_usdt: 1.0,
                pnl_pct: 0.2,
                fee_usdt: 0.1,
                close_reason: "test".into(),
                opened_at_ms: 1_000,
                closed_at_ms: 2_000,
            });
        }
        assert!(!oversized.is_sane(), "closed_trades > 200 must fail is_sane");
    }

    #[test]
    fn test_open_and_add_pyramid_recompute_unrealized_pnl_immediately() {
        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));

        let cfg = StrategyConfig {
            preset: StrategyPreset::CompoundRollingExp,
            symbols: vec!["SOLUSDT".into()],
            interval: "15m".into(),
            risk: StrategyRiskConfig {
                initial_capital_usdt: 1_000.0,
                risk_per_trade_pct: 1.0,
                max_leverage: 10,
                daily_max_drawdown_pct: 25.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut paper = PaperPortfolio::new(1_000.0, 0);
        let msg = paper.step_bar("SOLUSDT", &bars, &cfg, 1.0, 55 * 900_000);
        assert!(msg.is_some(), "bar 55 should open long");
        let p0 = &paper.open_positions[0];
        let expected_unr0 = (121.0 - p0.entry_price) * p0.qty;
        assert!(
            expected_unr0 < -1e-4,
            "entry slippage must yield negative mark-to-market unrealized_pnl"
        );
        assert!(
            (p0.unrealized_pnl_usdt - expected_unr0).abs() < 1e-6,
            "OpenLong must compute unrealized_pnl_usdt immediately ({expected_unr0}), got {}",
            p0.unrealized_pnl_usdt
        );
        assert!(
            (paper.equity_usdt - (1_000.0 - p0.entry_fee_usdt + expected_unr0)).abs() < 1e-6,
            "equity_usdt immediately after open must deduct slippage, got {}",
            paper.equity_usdt
        );

        // Bar 56 triggers AddPyramid (+1.5R without hitting 2R)
        bars.push(make_bar(56 * 900_000, 121.0, 127.8, 120.8, 127.6));
        let msg2 = paper.step_bar("SOLUSDT", &bars, &cfg, 1.0, 56 * 900_000);
        assert!(
            msg2.as_deref().is_some_and(|m| m.contains("滚仓加码")),
            "bar 56 should AddPyramid, got {msg2:?}"
        );
        let p1 = &paper.open_positions[0];
        let expected_unr1 = (127.6 - p1.entry_price) * p1.qty;
        assert!(
            (p1.unrealized_pnl_usdt - expected_unr1).abs() < 1e-6,
            "AddPyramid must recompute unrealized_pnl_usdt ({expected_unr1}), got {}",
            p1.unrealized_pnl_usdt
        );
        let expected_eq1 = paper.available_margin_usdt + p1.margin_used_usdt + expected_unr1;
        assert!(
            (paper.equity_usdt - expected_eq1).abs() < 1e-6,
            "equity_usdt after AddPyramid must match available + margin + unrealized_pnl"
        );
    }

    #[test]
    fn test_close_beyond_cash_reconciles_equity_delta_with_trade_pnl_sum() {
        let initial = 50.0;
        let mut paper = PaperPortfolio::new(initial, 1_000);
        paper.available_margin_usdt = 9.95; // 40 margin + 0.05 fee already deducted
        paper.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 1.0,
            entry_price: 100.0,
            mark_price: 100.0,
            initial_stop: 90.0,
            stop_price: 90.0,
            take_profit_price: None,
            liquidation_price: 0.0,
            leverage: 10,
            margin_used_usdt: 40.0,
            unrealized_pnl_usdt: 0.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 1_000,
            entry_fee_usdt: 0.05,
            opened_bar_open_time_ms: Some(1_000),
            ..Default::default()
        });
        paper.refresh_equity();
        // Extreme gap to $1.0 loses $99 > $49.95 cash+margin, clamping available_margin to 0.0
        paper.close_symbol_position("BTCUSDT", 1.0, "极端跳空穿仓", 2_000);
        let sum_pnl: f64 = paper.closed_trades.iter().map(|t| t.pnl_usdt).sum();
        let equity_delta = paper.equity_usdt - initial;
        assert!(
            (equity_delta - sum_pnl).abs() < 1e-6,
            "equity_delta ({equity_delta}) must equal sum(closed_trades.pnl_usdt) ({sum_pnl})"
        );
    }

    #[test]
    fn test_prune_last_bar_symbols_keeps_active_and_open_position_symbols() {
        let mut paper = PaperPortfolio::new(1_000.0, 0);
        paper.mark_bar_processed("BTCUSDT", 100);
        paper.mark_bar_processed("ETHUSDT", 200);
        paper.mark_bar_processed("DOGEUSDT", 300);
        paper.open_positions.push(AutoPosition {
            symbol: "ETHUSDT".into(),
            ..AutoPosition::default()
        });

        paper.prune_last_bar_symbols(&["BTCUSDT".into()]);
        assert!(paper.last_bar_open_time_ms.contains_key("BTCUSDT"));
        assert!(
            paper.last_bar_open_time_ms.contains_key("ETHUSDT"),
            "open position symbol must be retained even if removed from config.symbols"
        );
        assert!(
            !paper.last_bar_open_time_ms.contains_key("DOGEUSDT"),
            "unwatched symbol without open position must be pruned"
        );
    }

    #[test]
    fn test_prune_stale_dynamic_bar_symbols_keeps_recent_and_evicts_expired() {
        let mut paper = PaperPortfolio::new(1_000.0, 0);
        paper.mark_bar_processed("BTCUSDT", 100);
        paper.mark_bar_processed("OPENCOINUSDT", 100);
        paper.mark_bar_processed("RECENTDYNUSDT", 9_500);
        paper.mark_bar_processed("EXPIREDDYNUSDT", 1_000);
        paper.open_positions.push(AutoPosition {
            symbol: "OPENCOINUSDT".into(),
            ..AutoPosition::default()
        });

        let removed = paper.prune_stale_dynamic_bar_symbols(&["BTCUSDT".into()], 5_000);
        assert_eq!(removed, 1);
        assert!(paper.last_bar_open_time_ms.contains_key("BTCUSDT"));
        assert!(paper.last_bar_open_time_ms.contains_key("OPENCOINUSDT"));
        assert!(paper.last_bar_open_time_ms.contains_key("RECENTDYNUSDT"));
        assert!(!paper.last_bar_open_time_ms.contains_key("EXPIREDDYNUSDT"));
    }

    #[test]
    fn test_add_pyramid_without_existing_position_or_disabled_entries_does_not_panic() {
        let mut portfolio = PaperPortfolio::new(10_000.0, 0);
        let cfg = StrategyConfig {
            preset: StrategyPreset::CompoundRollingExp,
            ..StrategyConfig::default()
        };
        let mut bars = Vec::new();
        for i in 0..60 {
            let close = 100.0 + (i as f64) * 0.5;
            bars.push(KlineBar {
                open_time_ms: i * 60_000,
                close_time_ms: (i + 1) * 60_000 - 1,
                open: close - 0.2,
                high: close + 0.3,
                low: close - 0.3,
                close,
                volume: 1000.0,
                quote_volume: close * 1000.0,
                is_closed: true,
            });
        }
        let msg = portfolio.step_bar_with_options("BTCUSDT", &bars, &cfg, None, 1.0, 60 * 60_000, false);
        assert!(msg.is_none());
        assert!(portfolio.open_positions.is_empty());
    }

    #[test]
    fn test_daily_breaker_closes_all_open_symbols_and_midnight_candle_does_not_bypass_lock() {
        let day0_base = 10 * 86_400_000_i64;
        let mut paper = PaperPortfolio::new(1_000.0, day0_base + 1_000);
        paper.available_margin_usdt = 600.0;
        paper.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.02,
            entry_price: 50_000.0,
            mark_price: 50_000.0,
            initial_stop: 48_000.0,
            stop_price: 48_000.0,
            take_profit_price: None,
            liquidation_price: 40_000.0,
            leverage: 5,
            margin_used_usdt: 200.0,
            unrealized_pnl_usdt: 0.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: day0_base + 1_000,
            entry_fee_usdt: 0.5,
            opened_bar_open_time_ms: Some(day0_base),
            ..Default::default()
        });
        paper.open_positions.push(AutoPosition {
            symbol: "ETHUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 1.0,
            entry_price: 2_000.0,
            mark_price: 2_000.0,
            initial_stop: 1_800.0,
            stop_price: 1_800.0,
            take_profit_price: None,
            liquidation_price: 1_500.0,
            leverage: 10,
            margin_used_usdt: 200.0,
            unrealized_pnl_usdt: 0.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: day0_base + 1_000,
            entry_fee_usdt: 0.5,
            opened_bar_open_time_ms: Some(day0_base),
            ..Default::default()
        });
        paper.refresh_equity();

        let cfg = StrategyConfig {
            risk: StrategyRiskConfig {
                daily_max_drawdown_pct: 3.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // Stepping BTCUSDT with a 4% portfolio loss trips daily breaker and must close BOTH BTCUSDT and ETHUSDT
        let msg = paper.check_realtime_risk("BTCUSDT", 48_100.0, &cfg, day0_base + 5_000);
        assert!(msg.is_some());
        assert!(paper.circuit_breaker_reason.is_some());
        assert!(
            paper.open_positions.is_empty(),
            "daily breaker must flatten ALL open positions, remaining: {:?}",
            paper.open_positions.iter().map(|p| &p.symbol).collect::<Vec<_>>()
        );

        // Next, verify 23:45 candle of day0 evaluated at 00:00:05 of day1 does NOT prematurely unlock breaker
        let mut bars = Vec::new();
        for i in 0..56_i64 {
            let open_ms = day0_base + (96 - 56 + i) * 900_000;
            let base = 100.0 + (i as f64) * 0.2;
            bars.push(make_bar(open_ms, base, base + 0.5, base - 0.3, base + 0.2));
        }
        // Final bar is day0 23:45 (open_ms = day0_base + 95*900_000), strong breakout
        let last_open = day0_base + 95 * 900_000;
        bars.push(make_bar(last_open, 111.5, 130.0, 111.0, 129.0));
        let now_day1 = day0_base + 86_400_000 + 5_000;
        let step_msg = paper.step_bar("BTCUSDT", &bars, &cfg, 1.0, now_day1);
        assert!(
            paper.open_positions.is_empty(),
            "day0 23:45 bar must remain blocked by day0 breaker even when now_ms is day1 00:00:05; msg={step_msg:?}"
        );
        // Even after BTCUSDT rolled last_day_bucket to day1 and cleared circuit_breaker_reason,
        // ETHUSDT evaluating its day0 23:45 candle at day1 00:00:05 must STILL remain locked!
        let eth_step_msg = paper.step_bar("ETHUSDT", &bars, &cfg, 1.0, now_day1);
        assert!(
            paper.open_positions.is_empty(),
            "second symbol evaluating day0 23:45 bar after rollover must remain blocked by day0 breaker; msg={eth_step_msg:?}"
        );
    }

    #[test]
    fn test_paper_is_sane_and_cross_margin_sync_with_mark_margin_and_external_position() {
        let mut bad_lev = PaperPortfolio::new(1_000.0, 0);
        bad_lev.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.1,
            entry_price: 50_000.0,
            mark_price: 50_000.0,
            initial_stop: 49_000.0,
            stop_price: 49_000.0,
            take_profit_price: Some(f64::NAN),
            liquidation_price: 40_000.0,
            leverage: 0,
            margin_used_usdt: 500.0,
            unrealized_pnl_usdt: 0.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 0,
            entry_fee_usdt: 0.0,
            opened_bar_open_time_ms: None,
            entry_mode: None,
            last_funding_bucket: None,
            funding_fee_usdt: 0.0,
        });
        assert!(!bad_lev.is_sane(), "leverage=0 or NaN take_profit_price must fail is_sane");

        let mut bad_unpnl = PaperPortfolio::new(1_000.0, 0);
        bad_unpnl.testnet_unpnl_in_avail = f64::NAN;
        assert!(!bad_unpnl.is_sane(), "NaN testnet_unpnl_in_avail must fail is_sane");

        let mut paper = PaperPortfolio::new(1_000.0, 1_000);
        paper.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.5,
            entry_price: 10_000.0,
            mark_price: 12_000.0,
            initial_stop: 9_500.0,
            stop_price: 9_500.0,
            take_profit_price: None,
            liquidation_price: 8_900.0,
            leverage: 10,
            margin_used_usdt: 500.0,
            unrealized_pnl_usdt: 1_000.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 1_000,
            entry_fee_usdt: 2.5,
            opened_bar_open_time_ms: None,
            ..Default::default()
        });
        let tn_pos = TestnetPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.5,
            entry_price: 10_000.0,
            mark_price: 12_000.0,
            unrealized_pnl_usdt: 1_000.0,
            leverage: 10,
        };
        let _ = paper.sync_testnet_account_with_info(
            TestnetBalanceInfo {
                wallet_balance: 1_000.0,
                available_balance: 1_200.0,
                cross_un_pnl: Some(1_000.0),
            },
            &[tn_pos],
            2_000,
        );
        assert!(
            (paper.equity_usdt - 2_000.0).abs() < 1e-6,
            "equity must equal wallet + crossUnPnl = 2000 even with mark-price & external margin, got {}",
            paper.equity_usdt
        );
    }

    #[test]
    fn test_paper_gap_open_fills_stop_at_worse_open_matching_backtest() {
        let mut paper = PaperPortfolio::new(10_000.0, 0);
        paper.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.1,
            entry_price: 50_000.0,
            mark_price: 50_000.0,
            stop_price: 49_000.0,
            initial_stop: 49_000.0,
            take_profit_price: Some(55_000.0),
            leverage: 10,
            margin_used_usdt: 500.0,
            unrealized_pnl_usdt: 0.0,
            liquidation_price: 45_200.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 1_000,
            entry_fee_usdt: 2.5,
            opened_bar_open_time_ms: Some(0),
            ..Default::default()
        });
        let spec = default_symbol_trade_spec("BTCUSDT");
        let outcome = paper.check_position_price_triggers(
            "BTCUSDT",
            Some(48_000.0),
            None,
            47_500.0,
            48_500.0,
            true,
            true,
            &spec,
            "触发强平",
            "触发硬止损",
            "触发止盈目标",
            2_000,
        );
        assert!(matches!(outcome, PriceTriggerOutcome::Closed(_)));
        assert_eq!(paper.closed_trades.len(), 1);
        // Gap open at 48_000 < stop 49_000 must fill around 48_000*(1 - SLIPPAGE_RATE), NOT 49_000
        assert!(
            paper.closed_trades[0].exit_price < 48_050.0,
            "gap open below stop must fill near 48000, got {}",
            paper.closed_trades[0].exit_price
        );
    }

    #[test]
    fn test_midnight_rollover_preserves_breaker_and_flattens_residual_positions_355() {
        let day0_ms = 20_000 * 86_400_000_i64 + 86_390_000;
        let day1_ms = 20_001 * 86_400_000_i64 + 5_000;
        let mut paper = PaperPortfolio::new(1_000.0, day0_ms);
        paper.trigger_circuit_breaker("昨日回撤熔断未清仓".into());
        paper.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.02,
            entry_price: 50_000.0,
            mark_price: 49_500.0,
            initial_stop: 48_000.0,
            stop_price: 48_000.0,
            take_profit_price: None,
            liquidation_price: 0.0,
            leverage: 10,
            margin_used_usdt: 100.0,
            unrealized_pnl_usdt: -10.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: day0_ms - 60_000,
            entry_fee_usdt: 0.5,
            opened_bar_open_time_ms: Some(day0_ms - 60_000),
            ..Default::default()
        });
        paper.available_margin_usdt = 899.5;
        paper.refresh_equity();

        let cfg = StrategyConfig::default();
        // Midnight crossover tick: must flatten residual breaker position BEFORE clearing breaker
        let rt_msg = paper.check_realtime_risk("BTCUSDT", 49_500.0, &cfg, day1_ms);
        assert!(
            rt_msg.as_deref().is_some_and(|m| m.contains("熔断")),
            "expected breaker close message on midnight rollover, got {rt_msg:?}"
        );
        assert!(
            paper.open_positions.is_empty(),
            "residual breaker position must be flattened instead of surviving midnight rollover"
        );
        assert_eq!(paper.closed_trades.len(), 1);

        // Also when pending_testnet_closes is non-empty, rollover must keep circuit_breaker_reason locked
        paper.last_day_bucket = 20_000;
        paper.trigger_circuit_breaker("Testnet 待平仓".into());
        paper.pending_testnet_closes.push("ETHUSDT".into());
        let _ = paper.check_realtime_risk("ETHUSDT", 3_000.0, &cfg, day1_ms);
        assert!(
            paper.circuit_breaker_reason.is_some(),
            "breaker must remain locked across midnight while pending_testnet_closes is non-empty"
        );
    }

    #[test]
    fn test_paper_8h_funding_and_testnet_pyramid_fill_alignment_355() {
        let mut paper = PaperPortfolio::new(1_000.0, 1_000);
        paper.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.1,
            entry_price: 50_000.0,
            mark_price: 50_000.0,
            initial_stop: 49_000.0,
            stop_price: 49_000.0,
            take_profit_price: None,
            liquidation_price: 40_000.0,
            leverage: 10,
            margin_used_usdt: 500.0,
            unrealized_pnl_usdt: 0.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 1_000,
            entry_fee_usdt: 2.5,
            opened_bar_open_time_ms: Some(0),
            entry_mode: None,
            last_funding_bucket: Some(0),
            funding_fee_usdt: 0.0,
        });
        paper.available_margin_usdt = 497.5;
        paper.refresh_equity();

        // Cross 3 UTC funding windows (24h = 86_400_000ms) -> 3 * 5000 * 0.0001 = 1.5 USDT
        paper.apply_funding_if_due("BTCUSDT", 86_400_000 + 1_000, 50_000.0);
        assert!((paper.open_positions[0].funding_fee_usdt - 1.5).abs() < 1e-6);
        assert!((paper.available_margin_usdt - 496.0).abs() < 1e-6);

        // Close position and verify equity_delta == trade.pnl_usdt
        paper.close_symbol_position("BTCUSDT", 50_000.0, "平仓", 86_400_000 + 2_000);
        let t = &paper.closed_trades[0];
        assert!(t.fee_usdt > 2.5 + 1.5, "fee_usdt must include entry + funding + close fees");
        assert!(
            ((paper.equity_usdt - paper.initial_capital_usdt) - t.pnl_usdt).abs() < 1e-6,
            "equity_delta ({}) must equal trade pnl_usdt ({})",
            paper.equity_usdt - paper.initial_capital_usdt,
            t.pnl_usdt
        );

        // apply_testnet_pyramid_fill numerator/denominator consistency when step truncates raw_total
        let prev = AutoPosition {
            symbol: "ETHUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 1.0,
            entry_price: 100.0,
            mark_price: 110.0,
            initial_stop: 95.0,
            stop_price: 95.0,
            take_profit_price: None,
            liquidation_price: 0.0,
            leverage: 5,
            margin_used_usdt: 20.0,
            unrealized_pnl_usdt: 10.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 1_000,
            entry_fee_usdt: 0.05,
            opened_bar_open_time_ms: Some(0),
            ..Default::default()
        };
        let mut p2 = PaperPortfolio::new(1_000.0, 1_000);
        p2.open_positions.push(prev.clone());
        let coarse_spec = SymbolTradeSpec {
            symbol: "ETHUSDT".into(),
            base_asset: "ETH".into(),
            quote_asset: "USDT".into(),
            tick_size: 0.01,
            step_size: 1.0,
            min_qty: 1.0,
            min_notional: 5.0,
            price_precision: 2,
            quantity_precision: 0,
            ..Default::default()
        };
        p2.apply_testnet_pyramid_fill("ETHUSDT", &prev, 980.0, 1.2, 110.0, 5, &coarse_spec);
        // Executed Testnet fill must NEVER be truncated by local step_size: qty = 1.0 + 1.2 = 2.2
        assert!((p2.open_positions[0].qty - 2.2).abs() < 1e-9);
        assert!(
            (p2.open_positions[0].entry_price - ((100.0 * 1.0 + 110.0 * 1.2) / 2.2)).abs() < 1e-9,
            "weighted entry must match actual executed add / total_qty, got {}",
            p2.open_positions[0].entry_price
        );

        // Defect #4 check: when quantized_total <= prev_pos.qty (e.g. 1.0 + 0.2 -> 1.0), fallback to raw_total (1.2)
        // so numerator (1.0 + 0.2) matches denominator (1.2) and entry_price is (100*1.0 + 110*0.2)/1.2
        let mut p3 = PaperPortfolio::new(1_000.0, 1_000);
        p3.open_positions.push(prev.clone());
        p3.apply_testnet_pyramid_fill("ETHUSDT", &prev, 980.0, 0.2, 110.0, 5, &coarse_spec);
        assert!((p3.open_positions[0].qty - 1.2).abs() < 1e-9);
        assert!(
            (p3.open_positions[0].entry_price - ((100.0 * 1.0 + 110.0 * 0.2) / 1.2)).abs() < 1e-9,
            "sub-step add fallback must keep numerator/denominator consistent, got {}",
            p3.open_positions[0].entry_price
        );

        // Defect #1 check: opening a position on a 07:45-08:00 UTC bar processed at 08:00:05 UTC
        // must NOT charge funding immediately on check_realtime_risk at 08:00:06 UTC
        let mut bars_boundary = Vec::new();
        let bar55_open = 8 * 3_600_000 - 900_000; // 07:45 UTC
        for i in 0..55_i64 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            let open_ms = bar55_open - (55 - i) * 900_000;
            bars_boundary.push(make_bar(open_ms, p - 0.3, p + 0.6, p - 0.6, p));
        }
        bars_boundary.push(make_bar(bar55_open, 114.5, 121.5, 114.2, 121.0));
        let mut cfg_b = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::TrendBreakout,
            ..Default::default()
        };
        cfg_b.symbols = vec!["SOLUSDT".into()];
        let open_now = 8 * 3_600_000 + 5_000; // 08:00:05 UTC
        let mut pb = PaperPortfolio::new(1_000.0, open_now);
        assert!(pb.step_bar("SOLUSDT", &bars_boundary, &cfg_b, 1.0, open_now).is_some());
        let _ = pb.check_realtime_risk("SOLUSDT", 121.0, &cfg_b, open_now + 1_000);
        assert!(
            pb.open_positions[0].funding_fee_usdt.abs() < 1e-12,
            "new position opened after 08:00 boundary must not be charged funding 0ms later, got {}",
            pb.open_positions[0].funding_fee_usdt
        );

        // Defect #3 check: multi-position mark/close must refresh other open positions' cross liq_price
        let mut pm = PaperPortfolio::new(1_000.0, 1_000);
        pm.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.04,
            entry_price: 50_000.0,
            mark_price: 50_000.0,
            initial_stop: 48_000.0,
            stop_price: 48_000.0,
            liquidation_price: 0.0,
            leverage: 10,
            margin_used_usdt: 200.0,
            ..Default::default()
        });
        pm.open_positions.push(AutoPosition {
            symbol: "ETHUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.5,
            entry_price: 3_000.0,
            mark_price: 3_000.0,
            initial_stop: 2_800.0,
            stop_price: 2_800.0,
            liquidation_price: 0.0,
            leverage: 10,
            margin_used_usdt: 150.0,
            ..Default::default()
        });
        pm.available_margin_usdt = 650.0;
        pm.refresh_equity();
        pm.refresh_all_cross_liq_prices();
        let btc_liq_before = pm.open_positions[0].liquidation_price;
        // ETH suffers heavy floating loss -> BTC cross-margin liq_price must rise
        pm.update_mark_price("ETHUSDT", 1_500.0);
        let btc_liq_after = pm.open_positions[0].liquidation_price;
        assert!(
            btc_liq_after > btc_liq_before,
            "BTC cross liq_price must update upward when ETH suffers heavy loss: before={btc_liq_before}, after={btc_liq_after}"
        );
    }

    #[test]
    fn test_paper_2r_same_bar_recheck_pyramid_margin_and_short_funding_credit() {
        // 1) Same-bar 2R partial close + breakeven stop recheck via step_bar
        let mut bars_2r = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars_2r.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        bars_2r.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));
        let mut cfg_2r = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::TrendBreakout,
            ..Default::default()
        };
        cfg_2r.symbols = vec!["BTCUSDT".into()];
        let mut p_2r = PaperPortfolio::new(1_000.0, 55 * 900_000);
        assert!(p_2r
            .step_bar("BTCUSDT", &bars_2r, &cfg_2r, 1.0, 55 * 900_000 + 1_000)
            .is_some());
        // Bar 56: opens slightly below entry (120.5), spikes high to 150.0 (hits 2R & TP),
        // stays above initial_stop (~117-118), and closes at 120.2 (below breakeven stop!)
        bars_2r.push(make_bar(56 * 900_000, 120.5, 150.0, 120.0, 120.2));
        let msg_2r = p_2r
            .step_bar("BTCUSDT", &bars_2r, &cfg_2r, 1.0, 56 * 900_000 + 1_000)
            .expect("2r + breakeven sl");
        assert!(msg_2r.contains("2R 减半保本"), "expected 2R msg in {msg_2r}");
        assert!(
            msg_2r.contains("触发硬止损"),
            "expected breakeven SL instead of TP in {msg_2r}"
        );
        assert!(p_2r.open_positions.is_empty());
        assert_eq!(p_2r.closed_trades.len(), 2);
        // Second trade (closed_trades[0]) must be the breakeven stop exit, NOT bar.open=120.5 or TP
        assert!(
            p_2r.closed_trades[0].pnl_usdt >= -0.05,
            "breakeven stop must fill at ratcheted stop >= entry, got {:?}",
            p_2r.closed_trades[0]
        );

        // 1b) Bullish breakout bar starting below breakeven (open 120.5, low 120.0, high 131 >= 2R, close 130.5)
        //     must NOT false-stop remaining half on pre-2R lower wick
        let mut p_2r_keep = PaperPortfolio::new(1_000.0, 55 * 900_000);
        assert!(p_2r_keep
            .step_bar("BTCUSDT", &bars_2r[..56], &cfg_2r, 1.0, 55 * 900_000 + 1_000)
            .is_some());
        let mut bars_2r_keep = bars_2r[..56].to_vec();
        bars_2r_keep.push(make_bar(56 * 900_000, 120.5, 131.0, 120.0, 130.5));
        let msg_keep = p_2r_keep
            .step_bar("BTCUSDT", &bars_2r_keep, &cfg_2r, 1.0, 56 * 900_000 + 1_000)
            .expect("2r partial only");
        assert!(msg_keep.contains("2R 减半保本") && !msg_keep.contains("硬止损"), "got {msg_keep}");
        assert_eq!(p_2r_keep.open_positions.len(), 1);
        assert!(p_2r_keep.open_positions[0].partial_taken);

        // 2) AddPyramid incremental margin deduction when leverage changed or funding reduced margin_used_usdt
        let mut bars_pyr = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars_pyr.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        bars_pyr.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));
        let mut cfg_pyr = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::CompoundRollingExp,
            ..Default::default()
        };
        cfg_pyr.symbols = vec!["SOLUSDT".into()];
        cfg_pyr.risk.max_leverage = 5;
        let mut p_pyr = PaperPortfolio::new(1_000.0, 55 * 900_000);
        assert!(p_pyr.step_bar("SOLUSDT", &bars_pyr, &cfg_pyr, 1.0, 55 * 900_000 + 1_000).is_some());
        // Simulate prior funding deduction on margin_used_usdt AND raising max_leverage 5 -> 20
        p_pyr.open_positions[0].margin_used_usdt =
            (p_pyr.open_positions[0].margin_used_usdt - 5.0).max(0.0);
        p_pyr.refresh_equity();
        cfg_pyr.risk.max_leverage = 20;
        let avail_before = p_pyr.available_margin_usdt;
        let margin_before = p_pyr.open_positions[0].margin_used_usdt;
        bars_pyr.push(make_bar(56 * 900_000, 121.0, 127.8, 120.8, 127.6));
        let msg_pyr = p_pyr
            .step_bar("SOLUSDT", &bars_pyr, &cfg_pyr, 1.0, 56 * 900_000 + 1_000)
            .expect("pyramid add");
        assert!(msg_pyr.contains("滚仓加码"), "got {msg_pyr}");
        assert!(
            p_pyr.available_margin_usdt < avail_before,
            "AddPyramid must deduct incremental margin+fee even when leverage increased (before={avail_before}, after={})",
            p_pyr.available_margin_usdt
        );
        assert!(
            p_pyr.open_positions[0].margin_used_usdt > margin_before,
            "margin_used_usdt must increase by incremental add margin (before={margin_before}, after={})",
            p_pyr.open_positions[0].margin_used_usdt
        );
        let cash_spent = avail_before - p_pyr.available_margin_usdt;
        let margin_added = p_pyr.open_positions[0].margin_used_usdt - margin_before;
        // Cash spent must equal margin_added + open_fee (< 5 USDT fee), never re-locking the 5 USDT prior funding deduction
        assert!(
            cash_spent - margin_added < 1.0 && cash_spent > margin_added,
            "cash_spent ({cash_spent}) must equal margin_added ({margin_added}) + small open_fee"
        );

        // 3) Short position earns 8h funding credit, stays sane even when funding > trading fees, and reconciles equity
        let mut p_short = PaperPortfolio::new(1_000.0, 1_000);
        p_short.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Short,
            qty: 0.1,
            entry_price: 50_000.0,
            mark_price: 50_000.0,
            initial_stop: 51_000.0,
            stop_price: 51_000.0,
            take_profit_price: None,
            liquidation_price: 60_000.0,
            leverage: 10,
            margin_used_usdt: 500.0,
            unrealized_pnl_usdt: 0.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 1_000,
            entry_fee_usdt: 2.5,
            opened_bar_open_time_ms: Some(0),
            entry_mode: None,
            last_funding_bucket: Some(0),
            funding_fee_usdt: 0.0,
        });
        p_short.available_margin_usdt = 497.5;
        p_short.refresh_equity();
        // 15 days = 45 periods -> 45 * 5000 * 0.0001 = +22.5 USDT funding income (> entry+close fee 5.0!)
        p_short.apply_funding_if_due("BTCUSDT", 45 * 28_800_000 + 1_000, 50_000.0);
        assert!(
            (p_short.available_margin_usdt - (497.5 + 22.5)).abs() < 1e-6,
            "Short must receive funding into available_margin_usdt, got {}",
            p_short.available_margin_usdt
        );
        assert!(
            p_short.is_sane(),
            "PaperPortfolio with negative funding_fee_usdt (Short credit) must remain sane"
        );
        p_short.close_symbol_position("BTCUSDT", 50_000.0, "平仓", 45 * 28_800_000 + 2_000);
        let st = &p_short.closed_trades[0];
        assert!(st.pnl_usdt > 15.0, "net pnl must reflect +22.5 funding credit minus fees, got {}", st.pnl_usdt);
        assert!(p_short.is_sane());
        assert!(
            ((p_short.equity_usdt - p_short.initial_capital_usdt) - st.pnl_usdt).abs() < 1e-6,
            "equity delta ({}) must equal Short trade pnl_usdt ({})",
            p_short.equity_usdt - p_short.initial_capital_usdt,
            st.pnl_usdt
        );

        // 4) Short 2R partial close splits negative funding_fee_usdt cleanly and reconciles equity
        let mut p_s2r = PaperPortfolio::new(1_000.0, 1_000);
        p_s2r.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Short,
            qty: 0.2,
            entry_price: 50_000.0,
            mark_price: 50_000.0,
            initial_stop: 51_000.0,
            stop_price: 51_000.0,
            take_profit_price: None,
            liquidation_price: 60_000.0,
            leverage: 10,
            margin_used_usdt: 1_000.0,
            unrealized_pnl_usdt: 0.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 1_000,
            entry_fee_usdt: 5.0,
            opened_bar_open_time_ms: Some(0),
            entry_mode: None,
            last_funding_bucket: Some(0),
            funding_fee_usdt: 0.0,
        });
        p_s2r.available_margin_usdt = 500.0;
        p_s2r.initial_capital_usdt = 1_505.0;
        p_s2r.refresh_equity();
        p_s2r.apply_funding_if_due("BTCUSDT", 20 * 28_800_000 + 1_000, 50_000.0); // +20.0 funding income
        assert!((p_s2r.open_positions[0].funding_fee_usdt - (-20.0)).abs() < 1e-6);
        let _ = p_s2r.partial_close_symbol_for_2r("BTCUSDT", 48_000.0, 0.1, 0.1, "2R 减半保本", 20 * 28_800_000 + 2_000);
        assert!(
            (p_s2r.open_positions[0].funding_fee_usdt - (-10.0)).abs() < 1e-6,
            "remaining half must preserve negative funding credit (-10.0), got {}",
            p_s2r.open_positions[0].funding_fee_usdt
        );
        p_s2r.close_symbol_position("BTCUSDT", 48_000.0, "平仓", 20 * 28_800_000 + 3_000);
        let sum_s2r_pnl: f64 = p_s2r.closed_trades.iter().map(|t| t.pnl_usdt).sum();
        assert!(
            ((p_s2r.equity_usdt - p_s2r.initial_capital_usdt) - sum_s2r_pnl).abs() < 1e-6,
            "Short 2R + close equity delta ({}) must match sum(pnl) ({sum_s2r_pnl})",
            p_s2r.equity_usdt - p_s2r.initial_capital_usdt
        );

        // 5) AddPyramid when leverage decreases (10 -> 2) with sufficient cash charges existing_extra_margin and conserves equity
        let mut p_dec = PaperPortfolio::new(5_000.0, 55 * 900_000);
        let mut cfg_dec = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::CompoundRollingExp,
            ..Default::default()
        };
        cfg_dec.symbols = vec!["SOLUSDT".into()];
        cfg_dec.risk.max_leverage = 10;
        assert!(p_dec.step_bar("SOLUSDT", &bars_pyr[..56], &cfg_dec, 1.0, 55 * 900_000 + 1_000).is_some());
        cfg_dec.risk.max_leverage = 2;
        let msg_dec = p_dec
            .step_bar("SOLUSDT", &bars_pyr, &cfg_dec, 1.0, 56 * 900_000 + 1_000)
            .expect("leverage reduction pyramid with ample cash");
        assert!(msg_dec.contains("滚仓加码"), "got {msg_dec}");
        let pos_dec = &p_dec.open_positions[0];
        let expected_eq = p_dec.available_margin_usdt + pos_dec.margin_used_usdt + pos_dec.unrealized_pnl_usdt;
        assert!(
            (p_dec.equity_usdt - expected_eq).abs() < 1e-6,
            "equity ({}) must conserve available + margin + unrealized ({expected_eq})",
            p_dec.equity_usdt
        );
    }

    #[test]
    fn test_issue_428_paper_logs_preserve_sub_cent_price_precision() {
        let mut p = PaperPortfolio::new(1_000.0, 0);
        let mut cfg = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::TrendBreakout,
            ..Default::default()
        };
        cfg.symbols = vec!["1000PEPEUSDT".into()];
        let mut bars = Vec::new();
        for i in 0..40 {
            let wave = if i % 2 == 0 { -0.00005 } else { 0.00006 };
            let px = 0.0028 + (i as f64) * 0.000015 + wave;
            bars.push(KlineBar {
                open_time_ms: i * 900_000,
                open: px,
                high: px + 0.00004,
                low: px - 0.00004,
                close: px,
                volume: 1_000_000.0,
                close_time_ms: (i + 1) * 900_000 - 1,
                quote_volume: 3_600.0,
                is_closed: true,
            });
        }
        for i in 40..55 {
            let px = 0.0035 + ((i - 40) as f64) * 0.00001;
            bars.push(KlineBar {
                open_time_ms: i * 900_000,
                open: px,
                high: px + 0.00004,
                low: px - 0.00004,
                close: px,
                volume: 1_000_000.0,
                close_time_ms: (i + 1) * 900_000 - 1,
                quote_volume: 3_600.0,
                is_closed: true,
            });
        }
        bars.push(KlineBar {
            open_time_ms: 55 * 900_000,
            open: 0.00365,
            high: 0.00375,
            low: 0.00363,
            close: 0.00373,
            volume: 1_500_000.0,
            close_time_ms: 56 * 900_000 - 1,
            quote_volume: 5_500.0,
            is_closed: true,
        });
        let open_msg = p
            .step_bar("1000PEPEUSDT", &bars, &cfg, 1.0, 56 * 900_000)
            .expect("open 1000PEPEUSDT paper position");
        assert!(
            !open_msg.contains("@ 0.00,"),
            "1000PEPEUSDT open log must not truncate entry to 0.00: {open_msg}"
        );
        assert!(
            open_msg.contains("0.003"),
            "1000PEPEUSDT open log must keep full smart price: {open_msg}"
        );
    }

    #[test]
    fn test_midnight_rollover_preserves_system_sync_failure_breaker_even_without_positions_483() {
        let day0_ms = 20_000 * 86_400_000_i64 + 86_390_000;
        let day1_ms = 20_001 * 86_400_000_i64 + 5_000;
        let mut paper = PaperPortfolio::new(1_000.0, day0_ms);
        // Also simulate equity below daily drawdown anchor so check_daily_breaker would trigger
        paper.available_margin_usdt = 700.0;
        paper.refresh_equity();
        let fault_reason = "Testnet 组合平仓同步失败，请核对测试网持仓: mock timeout";
        paper.trigger_persistent_circuit_breaker(fault_reason.into());

        let cfg = StrategyConfig::default();
        // Same-day check must NOT overwrite persistent fault reason with daily drawdown reason
        let _ = paper.check_realtime_risk("BTCUSDT", 50_000.0, &cfg, day0_ms + 1_000);
        assert_eq!(
            paper.circuit_breaker_reason.as_deref(),
            Some(fault_reason),
            "daily drawdown check must NOT overwrite active persistent fault reason"
        );

        let _ = paper.check_realtime_risk("BTCUSDT", 50_000.0, &cfg, day1_ms);
        assert_eq!(
            paper.circuit_breaker_reason.as_deref(),
            Some(fault_reason),
            "system sync-failure breaker must NOT be cleared or overwritten across UTC midnight even if open_positions and pending_testnet_closes are empty"
        );
    }

    #[test]
    fn test_issue_427_cross_collateral_reflects_heavy_other_loss_without_pos_margin_floor() {
        let mut pm = PaperPortfolio::new(500.0, 1_000);
        pm.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.01,
            entry_price: 100_000.0,
            mark_price: 100_000.0,
            initial_stop: 80_000.0,
            stop_price: 80_000.0,
            liquidation_price: 0.0,
            leverage: 5,
            margin_used_usdt: 200.0,
            ..Default::default()
        });
        pm.open_positions.push(AutoPosition {
            symbol: "ETHUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 1.0,
            entry_price: 2_000.0,
            mark_price: 1_650.0,
            unrealized_pnl_usdt: -350.0,
            initial_stop: 1_500.0,
            stop_price: 1_500.0,
            liquidation_price: 0.0,
            leverage: 10,
            margin_used_usdt: 200.0,
            ..Default::default()
        });
        pm.available_margin_usdt = 100.0;
        pm.testnet_unpnl_in_avail = 0.0;
        pm.refresh_all_cross_liq_prices();
        // Other equity above mmr = 200 - 350 - (0.004 * 1650 * 1) = -156.6
        // True shared collateral = 100 + 200 - 156.6 = 143.4 (< pos_margin 200.0!)
        // Expected BTC Long liq = (100_000 - 143.4 / 0.01) / (1 - 0.004) ≈ 86,004
        let btc_liq = pm.open_positions[0].liquidation_price;
        assert!(
            btc_liq > 85_000.0,
            "heavy ETH floating loss must raise BTC cross liq above 85,000 instead of masking at pos_margin (80,321), got {btc_liq}"
        );
    }

    #[test]
    fn test_issue_484_cross_collateral_external_margin_and_testnet_fill_recalibration() {
        // 1) Cross-collateral must not clamp upward to pos_margin when another position is deeply underwater
        let mut p_col = PaperPortfolio::new(1_000.0, 1_000);
        p_col.available_margin_usdt = 100.0;
        p_col.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.01,
            entry_price: 50_000.0,
            mark_price: 50_000.0,
            initial_stop: 48_000.0,
            stop_price: 48_000.0,
            leverage: 1,
            margin_used_usdt: 500.0,
            unrealized_pnl_usdt: 0.0,
            ..Default::default()
        });
        p_col.open_positions.push(AutoPosition {
            symbol: "ETHUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 1.0,
            entry_price: 1_000.0,
            mark_price: 400.0,
            initial_stop: 350.0,
            stop_price: 350.0,
            leverage: 2,
            margin_used_usdt: 400.0,
            unrealized_pnl_usdt: -600.0, // ETH equity above MMR = 400 - 600 - 1.6 = -201.6
            ..Default::default()
        });
        let btc_col = p_col.cross_collateral_for_symbol("BTCUSDT", 500.0);
        assert!(
            btc_col < 500.0,
            "heavy loss on ETH must reduce BTC cross collateral below pos_margin (500), got {btc_col}"
        );

        // 2) External manual Testnet position margin must NOT leak into available_margin_usdt when bot closes its last position
        let mut p_ext = PaperPortfolio::new(1_000.0, 1_000);
        p_ext.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.04,
            entry_price: 50_000.0,
            mark_price: 50_000.0,
            initial_stop: 49_000.0,
            stop_price: 49_000.0,
            leverage: 10,
            margin_used_usdt: 200.0,
            unrealized_pnl_usdt: 0.0,
            entry_fee_usdt: 1.0,
            ..Default::default()
        });
        // Testnet: wallet=1000, bot=200 locked, external manual ETH=300 locked (+50 unr), avail=550
        let _ = p_ext.sync_testnet_account_with_info(
            TestnetBalanceInfo {
                wallet_balance: 1_000.0,
                available_balance: 550.0,
                cross_un_pnl: Some(50.0),
            },
            &[
                TestnetPosition {
                    symbol: "BTCUSDT".into(),
                    side: PositionSideLabel::Long,
                    qty: 0.04,
                    entry_price: 50_000.0,
                    mark_price: 50_000.0,
                    unrealized_pnl_usdt: 0.0,
                    leverage: 10,
                },
                TestnetPosition {
                    symbol: "ETHUSDT".into(),
                    side: PositionSideLabel::Long,
                    qty: 1.0,
                    entry_price: 3_000.0,
                    mark_price: 3_050.0,
                    unrealized_pnl_usdt: 50.0,
                    leverage: 10,
                },
            ],
            2_000,
        );
        p_ext.close_symbol_position("BTCUSDT", 50_000.0, "平仓", 3_000);
        assert!(p_ext.open_positions.is_empty());
        assert!(
            p_ext.available_margin_usdt < 800.0,
            "closing bot's last position must NOT release external ETH manual margin (300) into available_margin_usdt (got {})",
            p_ext.available_margin_usdt
        );

        // 3) apply_testnet_open_fill with adverse slippage must keep take_profit_price beyond target_2r
        let mut p_slip = PaperPortfolio::new(1_000.0, 1_000);
        p_slip.available_margin_usdt = 799.0;
        p_slip.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.02,
            entry_price: 100.0,
            mark_price: 100.0,
            initial_stop: 98.0,
            stop_price: 98.0,
            take_profit_price: Some(106.0),
            leverage: 10,
            margin_used_usdt: 0.2,
            entry_fee_usdt: 0.001,
            ..Default::default()
        });
        // Adverse slippage fills at 102.5 -> target_2r = 102.5 + 2*(102.5 - 98.0) = 111.5 > old tp 106.0!
        p_slip.apply_testnet_open_fill("BTCUSDT", 0.02, 102.5, 10);
        let pos_slip = &p_slip.open_positions[0];
        let target_2r = compute_2r_target(pos_slip.side, pos_slip.entry_price, pos_slip.effective_initial_stop());
        assert!(
            pos_slip.take_profit_price.is_some_and(|tp| tp > target_2r),
            "take_profit_price ({:?}) must stay strictly beyond recalibrated target_2r ({target_2r})",
            pos_slip.take_profit_price
        );

        // 4) AutoPosition.entry_mode must survive serde_json round-trip
        let mut p_serde = PaperPortfolio::new(1_000.0, 1_000);
        p_serde.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.1,
            entry_price: 100.0,
            mark_price: 100.0,
            initial_stop: 98.0,
            stop_price: 98.0,
            leverage: 5,
            margin_used_usdt: 2.0,
            entry_mode: Some(StrategyPreset::TrendBreakout),
            ..Default::default()
        });
        let json = serde_json::to_string(&p_serde).expect("serialize");
        let restored: PaperPortfolio = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(restored.open_positions[0].entry_mode, Some(StrategyPreset::TrendBreakout));
    }

    #[test]
    fn test_rollover_day_clears_last_breaker_day_bucket() {
        let day100 = 100_i64;
        let day100_base = day100 * 86_400_000;
        let mut paper = PaperPortfolio::new(1_000.0, day100_base + 1_000);
        paper.last_day_bucket = day100;
        paper.trigger_circuit_breaker("触发日内最大回撤熔断 (-5.00% >= 阈值 -3.00%)".into());
        assert_eq!(paper.last_breaker_day_bucket, Some(day100));
        assert!(paper.circuit_breaker_reason.is_some());

        // On day 101 (immediately after midnight), breaker clears for day 101 while keeping
        // last_breaker_day_bucket == Some(100) so sibling symbols' lagged day-100 23:45 bars stay locked.
        paper.rollover_day_if_needed(101);
        assert!(
            paper.circuit_breaker_reason.is_none(),
            "cross-day rollover without open positions or persistent lock must clear breaker"
        );
        assert_eq!(
            paper.last_breaker_day_bucket,
            Some(day100),
            "day 101 rollover must preserve Some(100) to block lagged day-100 23:45 bars"
        );

        let mut lagged_bars = Vec::new();
        for i in 0..55_i64 {
            let open_ms = day100_base + (40 + i) * 900_000;
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            lagged_bars.push(make_bar(open_ms, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Final bar is day 100 23:45 (open_ms = day100_base + 95 * 900_000) with strong breakout
        lagged_bars.push(make_bar(
            day100_base + 95 * 900_000,
            114.5,
            121.5,
            105.0,
            121.0,
        ));
        let trend_cfg = StrategyConfig {
            preset: StrategyPreset::TrendBreakout,
            ..Default::default()
        };
        let _ = paper.step_bar("ETHUSDT", &lagged_bars, &trend_cfg, 1.0, day100_base + 86_400_000 + 5_000);
        assert!(
            paper.open_positions.is_empty(),
            "lagged day-100 23:45 breakout bar must remain blocked on day 101"
        );

        // Once day_bucket advances past day 101 (day 102+), stale last_breaker_day_bucket must be cleared.
        paper.rollover_day_if_needed(102);
        assert_eq!(
            paper.last_breaker_day_bucket, None,
            "rollover_day_if_needed past b+1 must clear stale last_breaker_day_bucket"
        );
    }

    #[test]
    fn test_issue_556_funding_erosion_roe_stability_and_liquidation_clearance_fee() {
        // 1) Long position with 100 USDT initial margin eroded by funding to 0.001 USDT (and 0.0):
        //    close_symbol_position, partial_close_symbol_for_2r, and liquidate_symbol_position
        //    must compute pnl_pct against nominal initial margin ((entry * qty) / leverage), never 1e-6!
        let mut p_close = PaperPortfolio::new(100.0, 0);
        p_close.available_margin_usdt = 0.0;
        p_close.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.02,
            entry_price: 50_000.0,
            mark_price: 50_000.0,
            initial_stop: 48_000.0,
            stop_price: 48_000.0,
            leverage: 10,
            margin_used_usdt: 100.0,
            entry_fee_usdt: 0.5,
            last_funding_bucket: Some(0),
            ..Default::default()
        });
        // 1000 * 0.0001 = 0.1 USDT per 8h -> 1000 periods drains margin_used_usdt down to 0.0
        p_close.apply_funding_if_due("BTCUSDT", 90 * 28_800_000 + 1_000, 50_000.0);
        p_close.apply_funding_if_due("BTCUSDT", 180 * 28_800_000 + 1_000, 50_000.0);
        p_close.apply_funding_if_due("BTCUSDT", 270 * 28_800_000 + 1_000, 50_000.0);
        p_close.apply_funding_if_due("BTCUSDT", 360 * 28_800_000 + 1_000, 50_000.0);
        p_close.apply_funding_if_due("BTCUSDT", 450 * 28_800_000 + 1_000, 50_000.0);
        p_close.apply_funding_if_due("BTCUSDT", 540 * 28_800_000 + 1_000, 50_000.0);
        p_close.apply_funding_if_due("BTCUSDT", 630 * 28_800_000 + 1_000, 50_000.0);
        p_close.apply_funding_if_due("BTCUSDT", 720 * 28_800_000 + 1_000, 50_000.0);
        p_close.apply_funding_if_due("BTCUSDT", 810 * 28_800_000 + 1_000, 50_000.0);
        p_close.apply_funding_if_due("BTCUSDT", 900 * 28_800_000 + 1_000, 50_000.0);
        p_close.apply_funding_if_due("BTCUSDT", 990 * 28_800_000 + 1_000, 50_000.0);
        p_close.open_positions[0].margin_used_usdt = 0.001;
        p_close.close_symbol_position("BTCUSDT", 50_000.0, "平仓", 991 * 28_800_000);
        let closed = &p_close.closed_trades[0];
        assert!(
            closed.pnl_pct.abs() < 500.0,
            "close pnl_pct must NOT explode when funding erodes margin_used_usdt, got {}",
            closed.pnl_pct
        );

        // 2) 2R partial close after margin_used_usdt eroded to 0.001
        let mut p_2r = PaperPortfolio::new(100.0, 0);
        p_2r.available_margin_usdt = 0.0;
        p_2r.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.02,
            entry_price: 50_000.0,
            mark_price: 54_000.0,
            initial_stop: 48_000.0,
            stop_price: 48_000.0,
            leverage: 10,
            margin_used_usdt: 0.001,
            entry_fee_usdt: 0.5,
            funding_fee_usdt: 99.999,
            ..Default::default()
        });
        let _ = p_2r.partial_close_symbol_for_2r("BTCUSDT", 54_000.0, 0.01, 0.01, "2R 减半保本", 10_000);
        let t2r = &p_2r.closed_trades[0];
        assert!(
            t2r.pnl_pct.abs() < 500.0,
            "2R partial close pnl_pct must NOT explode when margin_used_usdt is eroded, got {}",
            t2r.pnl_pct
        );

        // 3) Liquidation clearance_fee must be recorded in SimulatedTrade.fee_usdt and ROE% must not explode
        let mut p_liq = PaperPortfolio::new(1_500.0, 0);
        p_liq.available_margin_usdt = 1_000.0;
        p_liq.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.1,
            entry_price: 50_000.0,
            mark_price: 41_000.0,
            initial_stop: 48_000.0,
            stop_price: 48_000.0,
            liquidation_price: 41_000.0,
            leverage: 10,
            margin_used_usdt: 0.001, // eroded by funding
            entry_fee_usdt: 2.5,
            funding_fee_usdt: 499.999,
            ..Default::default()
        });
        p_liq.liquidate_symbol_position("BTCUSDT", 41_000.0, "强平", 20_000);
        let liq_trade = &p_liq.closed_trades[0];
        let expected_clearance_fee = 41_000.0 * 0.1 * 0.004; // 16.4 USDT
        let expected_total_fee = 2.5 + 499.999 + expected_clearance_fee;
        assert!(
            (liq_trade.fee_usdt - expected_total_fee).abs() < 1e-6,
            "liquidation fee_usdt ({}) must include clearance_fee ({expected_clearance_fee}), expected {expected_total_fee}",
            liq_trade.fee_usdt
        );
        let expected_raw_loss = (50_000.0 - 41_000.0) * 0.1; // 900.0
        assert!(
            (liq_trade.pnl_usdt - (-(expected_raw_loss + liq_trade.fee_usdt))).abs() < 1e-6,
            "unclamped liquidation net pnl ({}) must equal -(raw_loss + fee_usdt) ({})",
            liq_trade.pnl_usdt,
            -(expected_raw_loss + liq_trade.fee_usdt)
        );
        assert!(
            liq_trade.pnl_pct.abs() < 500.0,
            "liquidation pnl_pct must NOT explode when margin_used_usdt is eroded, got {}",
            liq_trade.pnl_pct
        );

        // 4) Clamped liquidation (remaining cash 900.001 < raw_loss+clearance_fee 916.4) reconciles effective clearance_fee
        let mut p_liq_clamped = PaperPortfolio::new(1_400.0, 0);
        p_liq_clamped.available_margin_usdt = 900.0;
        p_liq_clamped.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.1,
            entry_price: 50_000.0,
            mark_price: 41_000.0,
            initial_stop: 48_000.0,
            stop_price: 48_000.0,
            liquidation_price: 41_000.0,
            leverage: 10,
            margin_used_usdt: 0.001,
            entry_fee_usdt: 2.5,
            funding_fee_usdt: 499.999,
            ..Default::default()
        });
        p_liq_clamped.liquidate_symbol_position("BTCUSDT", 41_000.0, "强平", 20_000);
        let clamped_trade = &p_liq_clamped.closed_trades[0];
        assert!(
            (clamped_trade.fee_usdt - (2.5 + 499.999 + 0.001)).abs() < 1e-6,
            "clamped liquidation fee_usdt must reconcile actual paid clearance fee (0.001), got {}",
            clamped_trade.fee_usdt
        );
        assert!(
            (clamped_trade.pnl_usdt - (-(expected_raw_loss + clamped_trade.fee_usdt))).abs() < 1e-6,
            "clamped liquidation net pnl ({}) must reconcile -(raw_loss + fee_usdt) ({})",
            clamped_trade.pnl_usdt,
            -(expected_raw_loss + clamped_trade.fee_usdt)
        );
    }

    #[test]
    fn test_issue_604_realtime_2r_capped_breakeven_does_not_self_trigger_same_tick() {
        let mut paper = PaperPortfolio::new(1_000.0, 0);
        let entry = 100.0;
        let initial_stop = 99.95; // narrow SL so breakeven stop caps at target_2r (100.10)
        paper.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 1.0,
            entry_price: entry,
            mark_price: entry,
            initial_stop,
            stop_price: initial_stop,
            take_profit_price: Some(100.25),
            liquidation_price: 50.0,
            leverage: 10,
            margin_used_usdt: 10.0,
            unrealized_pnl_usdt: 0.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 1_000,
            entry_fee_usdt: 0.05,
            opened_bar_open_time_ms: Some(0),
            ..Default::default()
        });
        let cfg = StrategyConfig::default();
        let spec = default_symbol_trade_spec("BTCUSDT");
        let target_2r = compute_2r_target(PositionSideLabel::Long, entry, initial_stop); // 100.10

        // Tick 1: live_price == target_2r -> triggers 2R partial close & moves stop to target_2r, must NOT close remainder
        let msg1 = paper.check_realtime_risk_with_spec_opts(
            "BTCUSDT",
            target_2r,
            &cfg,
            Some(&spec),
            true,
            2_000,
        );
        assert!(msg1.is_some(), "expected 2R partial msg");
        assert_eq!(
            paper.open_positions.len(),
            1,
            "remaining position must stay open when live_price == target_2r == new_stop, msg={msg1:?}"
        );
        assert!(paper.open_positions[0].partial_taken);
        assert!((paper.open_positions[0].stop_price - target_2r).abs() < 1e-12);

        // Tick 2: subsequent tick crossing below new_stop closes remaining position cleanly
        let msg2 = paper.check_realtime_risk_with_spec_opts(
            "BTCUSDT",
            target_2r - 0.01,
            &cfg,
            Some(&spec),
            true,
            3_000,
        );
        assert!(msg2.as_deref().is_some_and(|m| m.contains("实时触发硬止损")), "got {msg2:?}");
        assert!(paper.open_positions.is_empty());

        // Short side small-position (no partial split) capped at target_2r must also survive live_price == target_2r
        let mut short_paper = PaperPortfolio::new(1_000.0, 0);
        let s_stop = 100.05;
        short_paper.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Short,
            qty: spec.effective_market_min_qty(), // < 2 * min_qty -> no split branch
            entry_price: entry,
            mark_price: entry,
            initial_stop: s_stop,
            stop_price: s_stop,
            take_profit_price: Some(99.75),
            liquidation_price: 200.0,
            leverage: 10,
            margin_used_usdt: 1.0,
            unrealized_pnl_usdt: 0.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 1_000,
            entry_fee_usdt: 0.005,
            opened_bar_open_time_ms: Some(0),
            ..Default::default()
        });
        let s_target_2r = compute_2r_target(PositionSideLabel::Short, entry, s_stop);
        let s_msg = short_paper.check_realtime_risk_with_spec_opts(
            "BTCUSDT",
            s_target_2r,
            &cfg,
            Some(&spec),
            true,
            2_000,
        );
        assert!(s_msg.is_some());
        assert_eq!(short_paper.open_positions.len(), 1, "Short small pos must stay open: {s_msg:?}");
        assert!(short_paper.open_positions[0].partial_taken);
        assert!((short_paper.open_positions[0].stop_price - s_target_2r).abs() < 1e-12);

        // Micro-price Short apply_testnet_open_fill must recalibrate TP cleanly without clearing it to None
        let mut micro_paper = PaperPortfolio::new(1_000.0, 0);
        micro_paper.open_positions.push(AutoPosition {
            symbol: "MICROUSDT".into(),
            side: PositionSideLabel::Short,
            qty: 1e11,
            entry_price: 1.0e-9,
            mark_price: 1.0e-9,
            initial_stop: 1.05e-9,
            stop_price: 1.05e-9,
            take_profit_price: Some(0.89e-9),
            liquidation_price: 2.0e-9,
            leverage: 10,
            margin_used_usdt: 10.0,
            unrealized_pnl_usdt: 0.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 1_000,
            entry_fee_usdt: 0.05,
            opened_bar_open_time_ms: Some(0),
            ..Default::default()
        });
        let adjusted = micro_paper.apply_testnet_open_fill("MICROUSDT", 1e11, 0.99e-9, 10);
        assert!(adjusted, "expected protection adjustment on micro-price slippage");
        let m_pos = &micro_paper.open_positions[0];
        let m_tp = m_pos.take_profit_price.expect("micro-price Short TP must NOT be cleared to None");
        let m_t2r = compute_2r_target(PositionSideLabel::Short, m_pos.entry_price, m_pos.effective_initial_stop());
        assert!(m_tp > 0.0 && m_tp < m_t2r, "recalibrated micro TP ({m_tp}) must stay positive and < 2R ({m_t2r})");
    }

    #[test]
    fn test_issue606_testnet_midnight_breaker_must_not_clear_before_testnet_close_sync() {
        let day100 = 100_i64;
        let day100_base = day100 * 86_400_000;
        let day101_ms = (day100 + 1) * 86_400_000 + 5_000;
        let mut paper = PaperPortfolio::new(1_000.0, day100_base + 1_000);
        paper.last_day_bucket = day100;
        paper.daily_anchor_equity_usdt = 1_000.0;
        paper.testnet_balance_synced = true;
        paper.open_positions.push(AutoPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 0.1,
            entry_price: 50_000.0,
            mark_price: 50_000.0,
            initial_stop: 49_000.0,
            stop_price: 49_000.0,
            liquidation_price: 40_000.0,
            leverage: 10,
            margin_used_usdt: 500.0,
            unrealized_pnl_usdt: 0.0,
            opened_at_ms: day100_base + 1_000,
            opened_bar_open_time_ms: Some(day100_base),
            ..Default::default()
        });
        paper.available_margin_usdt = 500.0;
        paper.refresh_equity();

        // Build 55 bars ending with day100 23:45 bar dropping -4% equity (triggers daily breaker)
        let mut bars = Vec::new();
        for i in 0..55_i64 {
            let open_ms = day100_base + (40 + i) * 900_000;
            bars.push(make_bar(open_ms, 50_000.0, 50_100.0, 49_900.0, 50_000.0));
        }
        // Final 23:45 bar closes at 49_500 (-50 USDT = -5% equity -> hits -3% daily breaker without hitting 49_000 SL)
        bars.push(make_bar(
            day100_base + 95 * 900_000,
            50_000.0,
            50_050.0,
            49_450.0,
            49_500.0,
        ));
        let cfg = StrategyConfig {
            mode: crate::ExecutionMode::BinanceTestnet,
            ..Default::default()
        };

        let msg = paper.step_bar_with_options("BTCUSDT", &bars, &cfg, None, 1.0, day101_ms, true);
        assert!(msg.is_some(), "expected breaker close message, got None");
        assert!(
            paper.open_positions.is_empty(),
            "memory open_positions should be marked closed for Testnet sync"
        );
        assert!(
            paper.circuit_breaker_reason.is_some(),
            "BinanceTestnet mode must NOT clear circuit_breaker_reason via rollover_day_if_needed before Testnet HTTP close completes"
        );
    }

    #[test]
    fn test_issue_603_paper_portfolio_blocks_same_side_concentration_beyond_cap() {
        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));

        let mut cfg = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::TrendBreakout,
            risk: StrategyRiskConfig {
                max_open_positions: 3,
                max_same_side_positions: 1,
                max_portfolio_exposure_pct: 500.0,
                ..Default::default()
            },
            ..Default::default()
        };
        cfg.symbols = vec!["SOLUSDT".into(), "ETHUSDT".into()];
        let mut paper = PaperPortfolio::new(1_000.0, 55 * 900_000);
        let msg1 = paper.step_bar("SOLUSDT", &bars, &cfg, 1.0, 55 * 900_000 + 1_000);
        assert!(msg1.is_some());
        assert_eq!(paper.open_positions.len(), 1);

        let msg2 = paper.step_bar("ETHUSDT", &bars, &cfg, 1.0, 55 * 900_000 + 2_000);
        assert_eq!(paper.open_positions.len(), 1, "2nd same-side entry must be blocked");
        assert!(msg2.unwrap_or_default().contains("集中度上限"));

        // External untracked Testnet exposure on the same side must also count toward concentration.
        let mut isolated_paper = PaperPortfolio::new(1_000.0, 55 * 900_000);
        let msg_ext = isolated_paper.step_bar_with_external_exposures(
            "SOLUSDT",
            &bars,
            &cfg,
            None,
            1.0,
            55 * 900_000 + 1_000,
            true,
            &[crate::risk::OpenExposureSnapshot {
                side: PositionSideLabel::Long,
                notional_usdt: 300.0,
            }],
        );
        assert!(isolated_paper.open_positions.is_empty());
        assert!(msg_ext.unwrap_or_default().contains("集中度上限"));
    }

    #[test]
    fn test_issue_603_add_pyramid_caps_or_blocks_by_portfolio_notional_budget() {
        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));
        bars.push(make_bar(56 * 900_000, 121.0, 127.8, 120.8, 127.6));

        let mut cfg = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::CompoundRollingExp,
            risk: StrategyRiskConfig {
                max_leverage: 10,
                risk_per_trade_pct: 5.0,
                daily_max_drawdown_pct: 25.0,
                max_portfolio_exposure_pct: 120.0,
                ..Default::default()
            },
            ..Default::default()
        };
        cfg.symbols = vec!["SOLUSDT".into()];
        let mut paper = PaperPortfolio::new(1_000.0, 55 * 900_000);
        let open_msg = paper.step_bar("SOLUSDT", &bars[..56], &cfg, 1.0, 55 * 900_000 + 1_000);
        assert!(open_msg.is_some());
        assert_eq!(paper.open_positions.len(), 1);
        let initial_qty = paper.open_positions[0].qty;

        // Add external exposure exhausting the 120% notional budget so AddPyramid must be blocked.
        let ext = [crate::risk::OpenExposureSnapshot {
            side: PositionSideLabel::Short,
            notional_usdt: 1_500.0,
        }];
        let pyr_msg = paper.step_bar_with_external_exposures(
            "SOLUSDT",
            &bars,
            &cfg,
            None,
            1.0,
            56 * 900_000 + 1_000,
            true,
            &ext,
        );
        assert!(
            pyr_msg.as_deref().is_some_and(|m| m.contains("拦截加仓")),
            "expected portfolio notional cap rejection, got {pyr_msg:?}"
        );
        assert!(
            (paper.open_positions[0].qty - initial_qty).abs() < 1e-9,
            "AddPyramid must not expand qty once portfolio notional budget is exhausted (msg={pyr_msg:?})"
        );
    }
}
