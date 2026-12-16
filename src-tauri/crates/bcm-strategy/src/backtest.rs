use crate::attribution::{compute_trade_attribution, TradeAttributionSummary};
use crate::risk::{EventCatalystConfig, RiskGuard, StrategyPreset, StrategyRiskConfig};
use crate::strategies::{
    evaluate_signal_with_indicators_and_mode, PrecomputedIndicators, SignalAction,
};
use bcm_core::{
    default_symbol_trade_spec, effective_precision, quantize_to_step, KlineBar, PositionSideLabel,
    SymbolTradeSpec,
};
use serde::{Deserialize, Serialize};
#[cfg(feature = "ts-export")]
use ts_rs::TS;

const TAKER_FEE_RATE: f64 = 0.0005;
const SLIPPAGE_RATE: f64 = 0.0003;
pub const FUNDING_RATE_8H: f64 = 0.0001;
pub const FUNDING_INTERVAL_MS: i64 = 28_800_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct EquityPoint {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub timestamp_ms: i64,
    pub equity_usdt: f64,
    pub drawdown_pct: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct SimulatedTrade {
    pub id: String,
    pub symbol: String,
    pub side: PositionSideLabel,
    pub entry_price: f64,
    pub exit_price: f64,
    pub qty: f64,
    pub leverage: u32,
    pub pnl_usdt: f64,
    pub pnl_pct: f64,
    pub fee_usdt: f64,
    pub close_reason: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub opened_at_ms: i64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub closed_at_ms: i64,
}

impl Default for SimulatedTrade {
    fn default() -> Self {
        Self {
            id: String::new(),
            symbol: String::new(),
            side: PositionSideLabel::Long,
            entry_price: 0.0,
            exit_price: 0.0,
            qty: 0.0,
            leverage: 1,
            pnl_usdt: 0.0,
            pnl_pct: 0.0,
            fee_usdt: 0.0,
            close_reason: String::new(),
            opened_at_ms: 0,
            closed_at_ms: 0,
        }
    }
}

fn default_cost_multiplier() -> f64 {
    1.0
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacktestOptions {
    pub cost_multiplier: f64,
    pub walk_forward: bool,
}

impl Default for BacktestOptions {
    fn default() -> Self {
        Self {
            cost_multiplier: 1.0,
            walk_forward: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct BacktestSegmentMetrics {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub bar_count: usize,
    pub initial_capital_usdt: f64,
    pub final_equity_usdt: f64,
    pub total_return_pct: f64,
    pub max_drawdown_pct: f64,
    pub win_rate_pct: f64,
    pub profit_factor: f64,
    pub sharpe_ratio: f64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub total_trades: usize,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub liquidation_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct WalkForwardSummary {
    pub split_ratio_pct: f64,
    pub in_sample: BacktestSegmentMetrics,
    pub out_of_sample: BacktestSegmentMetrics,
    pub win_rate_decay_pct: f64,
    pub return_decay_pct: f64,
    pub drawdown_delta_pct: f64,
    pub profit_factor_ratio: f64,
    pub overfit_warning: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct BacktestReport {
    pub symbol: String,
    pub interval: String,
    pub preset: StrategyPreset,
    pub preset_label: String,
    pub high_risk: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub bar_count: usize,
    pub initial_capital_usdt: f64,
    pub final_equity_usdt: f64,
    pub total_return_pct: f64,
    pub max_drawdown_pct: f64,
    pub win_rate_pct: f64,
    pub profit_factor: f64,
    pub sharpe_ratio: f64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub total_trades: usize,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub liquidation_count: usize,
    pub equity_curve: Vec<EquityPoint>,
    pub trades: Vec<SimulatedTrade>,
    #[serde(default = "default_cost_multiplier")]
    pub cost_multiplier: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub walk_forward: Option<WalkForwardSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub attribution: Option<TradeAttributionSummary>,
}

#[derive(Debug, Clone)]
struct OpenBacktestPos {
    side: PositionSideLabel,
    entry_price: f64,
    initial_stop: f64,
    stop_price: f64,
    take_profit: Option<f64>,
    qty: f64,
    margin_used: f64,
    entry_fee_usdt: f64,
    funding_fee_usdt: f64,
    last_funding_bucket: i64,
    liq_price: f64,
    partial_taken: bool,
    pyramid_count: u32,
    opened_at_ms: i64,
    entry_mode: Option<StrategyPreset>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TradeSettlement {
    pub net_pnl_usdt: f64,
    pub cash_delta_pnl_usdt: f64,
    pub total_fee_usdt: f64,
}

pub fn apply_fill_slippage_with_rate(raw_price: f64, is_buy: bool, slippage_rate: f64) -> f64 {
    if is_buy {
        raw_price * (1.0 + slippage_rate)
    } else {
        raw_price * (1.0 - slippage_rate)
    }
}

pub fn apply_fill_slippage(raw_price: f64, is_buy: bool) -> f64 {
    apply_fill_slippage_with_rate(raw_price, is_buy, SLIPPAGE_RATE)
}

pub fn compute_2r_target(
    side: PositionSideLabel,
    entry_price: f64,
    initial_stop: f64,
) -> f64 {
    let r_dist = (entry_price - initial_stop)
        .abs()
        .max(entry_price.abs() * 1e-12)
        .max(1e-18);
    match side {
        PositionSideLabel::Long => entry_price + 2.0 * r_dist,
        PositionSideLabel::Short => entry_price - 2.0 * r_dist,
    }
}

pub fn compute_partial_2r_split(qty: f64, spec: &SymbolTradeSpec) -> Option<(f64, f64)> {
    let eff_step = spec.effective_market_step_size();
    let eff_min_qty = spec.effective_market_min_qty();
    let qty_prec = effective_precision(eff_step, spec.quantity_precision);
    let half_qty = quantize_to_step(qty * 0.5, eff_step, qty_prec);
    let factor = 10_f64.powi(qty_prec.min(10) as i32);
    let exact_rem = ((qty - half_qty).max(0.0) * factor).round() / factor;
    let remaining_qty = quantize_to_step(exact_rem, eff_step, qty_prec);
    if half_qty >= eff_min_qty && remaining_qty >= eff_min_qty {
        Some((half_qty, remaining_qty))
    } else {
        None
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn ratchet_breakeven_stop(
    side: PositionSideLabel,
    current_stop: f64,
    entry_price: f64,
) -> f64 {
    ratchet_breakeven_stop_with_funding(side, current_stop, entry_price, 1.0, 0.0, None)
}

pub(crate) fn ratchet_breakeven_stop_with_funding(
    side: PositionSideLabel,
    current_stop: f64,
    entry_price: f64,
    qty: f64,
    funding_fee_usdt: f64,
    target_2r: Option<f64>,
) -> f64 {
    ratchet_breakeven_stop_with_rates(
        side,
        current_stop,
        entry_price,
        qty,
        funding_fee_usdt,
        target_2r,
        TAKER_FEE_RATE,
        SLIPPAGE_RATE,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ratchet_breakeven_stop_with_rates(
    side: PositionSideLabel,
    current_stop: f64,
    entry_price: f64,
    qty: f64,
    funding_fee_usdt: f64,
    target_2r: Option<f64>,
    taker_fee_rate: f64,
    slippage_rate: f64,
) -> f64 {
    let funding_per_unit = if funding_fee_usdt.is_finite()
        && funding_fee_usdt > 0.0
        && qty.is_finite()
        && qty > 0.0
    {
        funding_fee_usdt / qty
    } else {
        0.0
    };
    // Include round-trip taker fee + exit slippage + accrued positive funding
    // so breakeven exits never settle as net losses.
    match side {
        PositionSideLabel::Long => {
            let raw_floor = ((entry_price * (1.0 + taker_fee_rate) + funding_per_unit)
                / ((1.0 - slippage_rate) * (1.0 - taker_fee_rate)))
                + entry_price * 1e-5;
            let capped_floor = match target_2r.filter(|t| t.is_finite() && *t > entry_price) {
                Some(t2r) => raw_floor.min(t2r),
                None => raw_floor,
            };
            current_stop.max(capped_floor)
        }
        PositionSideLabel::Short => {
            let raw_ceil = (((entry_price * (1.0 - taker_fee_rate) - funding_per_unit)
                / ((1.0 + slippage_rate) * (1.0 + taker_fee_rate)))
                - entry_price * 1e-5)
                .max(entry_price.max(0.0) * 0.05);
            let capped_ceil =
                match target_2r.filter(|t| t.is_finite() && *t > 0.0 && *t < entry_price) {
                    Some(t2r) => raw_ceil.max(t2r),
                    None => raw_ceil,
                };
            current_stop.min(capped_ceil)
        }
    }
}

pub(crate) fn funding_ts_for_bar(bar: &KlineBar) -> i64 {
    bar.close_time_ms.saturating_sub(1).max(bar.open_time_ms)
}

pub(crate) fn is_valid_pyramid_add(
    actual_add_qty: f64,
    entry_px: f64,
    spec: &SymbolTradeSpec,
) -> bool {
    let eff_min_qty = spec.effective_market_min_qty();
    let within_max = spec
        .effective_market_max_qty()
        .is_none_or(|max_q| actual_add_qty <= max_q);
    actual_add_qty.is_finite()
        && actual_add_qty > 0.0
        && entry_px.is_finite()
        && entry_px > 0.0
        && actual_add_qty >= eff_min_qty
        && within_max
        && (actual_add_qty * entry_px) >= spec.min_notional
}

/// Computes the nominal initial margin denominator for ROE% (`pnl_pct`), avoiding
/// order-of-magnitude inflation when funding fees erode `margin_used_usdt`.
pub(crate) fn compute_roe_margin_basis(
    entry_price: f64,
    qty: f64,
    leverage: u32,
    fallback_margin: f64,
) -> f64 {
    let nominal = if entry_price.is_finite() && entry_price > 0.0 && qty.is_finite() && qty > 0.0 {
        (entry_price * qty) / (leverage.max(1) as f64)
    } else {
        0.0
    };
    if nominal.is_finite() && nominal > 0.0 {
        nominal
    } else if fallback_margin.is_finite() && fallback_margin > 0.0 {
        fallback_margin
    } else {
        1e-6
    }
}

pub(crate) fn did_breakeven_ratchet_stop_trigger_same_bar(
    side: PositionSideLabel,
    new_stop: f64,
    target_2r: f64,
    open_price: Option<f64>,
    low_price: f64,
    high_price: f64,
    close_price: Option<f64>,
) -> bool {
    if !new_stop.is_finite() || new_stop <= 0.0 {
        return false;
    }
    let valid_open = open_price.filter(|p| p.is_finite() && *p > 0.0);
    let valid_close = close_price.filter(|p| p.is_finite() && *p > 0.0);
    let tol = target_2r.abs().max(new_stop.abs()) * 1e-12;
    let capped_at_2r = target_2r.is_finite() && (new_stop - target_2r).abs() <= tol;
    match side {
        PositionSideLabel::Long => {
            if capped_at_2r {
                if valid_open.is_some_and(|o| o > target_2r + tol) && low_price <= new_stop {
                    return true;
                }
                if valid_open.is_some_and(|o| o >= target_2r) && low_price < new_stop - tol {
                    return true;
                }
            } else if valid_open.is_some_and(|o| o >= target_2r) && low_price <= new_stop {
                return true;
            }
            if valid_close.is_some_and(|c| {
                if capped_at_2r && valid_open.is_some_and(|o| o < target_2r) {
                    c < new_stop - tol
                } else {
                    c <= new_stop
                }
            }) {
                return true;
            }
            if let (Some(o), Some(c)) = (valid_open, valid_close) {
                o >= new_stop && c < o && low_price <= new_stop
            } else if valid_open.is_none() && valid_close.is_none() {
                if capped_at_2r {
                    low_price < new_stop - tol
                } else {
                    low_price <= new_stop
                }
            } else {
                false
            }
        }
        PositionSideLabel::Short => {
            if capped_at_2r {
                if valid_open.is_some_and(|o| o < target_2r - tol) && high_price >= new_stop {
                    return true;
                }
                if valid_open.is_some_and(|o| o <= target_2r) && high_price > new_stop + tol {
                    return true;
                }
            } else if valid_open.is_some_and(|o| o <= target_2r) && high_price >= new_stop {
                return true;
            }
            if valid_close.is_some_and(|c| {
                if capped_at_2r && valid_open.is_some_and(|o| o > target_2r) {
                    c > new_stop + tol
                } else {
                    c >= new_stop
                }
            }) {
                return true;
            }
            if let (Some(o), Some(c)) = (valid_open, valid_close) {
                o <= new_stop && c > o && high_price >= new_stop
            } else if valid_open.is_none() && valid_close.is_none() {
                if capped_at_2r {
                    high_price > new_stop + tol
                } else {
                    high_price >= new_stop
                }
            } else {
                false
            }
        }
    }
}

pub fn compute_trade_settlement_with_rates(
    side: PositionSideLabel,
    entry_price: f64,
    exit_price: f64,
    qty: f64,
    entry_fee_usdt: f64,
    funding_fee_usdt: f64,
    taker_fee_rate: f64,
) -> TradeSettlement {
    let raw_pnl = match side {
        PositionSideLabel::Long => (exit_price - entry_price) * qty,
        PositionSideLabel::Short => (entry_price - exit_price) * qty,
    };
    let safe_entry_fee = if entry_fee_usdt.is_finite() && entry_fee_usdt >= 0.0 {
        entry_fee_usdt
    } else {
        0.0
    };
    let safe_funding_fee = if funding_fee_usdt.is_finite() {
        funding_fee_usdt
    } else {
        0.0
    };
    let close_fee = exit_price * qty * taker_fee_rate;
    let total_fee_usdt = safe_entry_fee + close_fee + safe_funding_fee.max(0.0);
    TradeSettlement {
        net_pnl_usdt: raw_pnl - safe_entry_fee - close_fee - safe_funding_fee,
        cash_delta_pnl_usdt: raw_pnl - close_fee,
        total_fee_usdt,
    }
}

pub fn compute_trade_settlement_with_funding(
    side: PositionSideLabel,
    entry_price: f64,
    exit_price: f64,
    qty: f64,
    entry_fee_usdt: f64,
    funding_fee_usdt: f64,
) -> TradeSettlement {
    compute_trade_settlement_with_rates(
        side,
        entry_price,
        exit_price,
        qty,
        entry_fee_usdt,
        funding_fee_usdt,
        TAKER_FEE_RATE,
    )
}

pub fn compute_trade_settlement(
    side: PositionSideLabel,
    entry_price: f64,
    exit_price: f64,
    qty: f64,
    entry_fee_usdt: f64,
) -> TradeSettlement {
    compute_trade_settlement_with_funding(side, entry_price, exit_price, qty, entry_fee_usdt, 0.0)
}

pub fn compute_trade_pnl_and_fee(
    side: PositionSideLabel,
    entry_price: f64,
    exit_price: f64,
    qty: f64,
) -> (f64, f64) {
    let s = compute_trade_settlement(side, entry_price, exit_price, qty, 0.0);
    (s.net_pnl_usdt, s.total_fee_usdt)
}

fn compute_pyramid_fill_totals(
    prev_entry: f64,
    prev_qty: f64,
    add_price: f64,
    add_qty: f64,
    step_size: f64,
    quantity_precision: u32,
) -> Option<(f64, f64)> {
    let qty_prec = effective_precision(step_size, quantity_precision);
    let tot = quantize_to_step(prev_qty + add_qty, step_size, qty_prec);
    let total_qty = if tot > 0.0 && tot.is_finite() {
        tot
    } else {
        prev_qty + add_qty
    };
    if !total_qty.is_finite() || total_qty <= 0.0 {
        return None;
    }
    let raw_add_qty = if prev_qty > 0.0 {
        total_qty - prev_qty
    } else {
        total_qty
    };
    let actual_add_qty = (raw_add_qty * 1e10).round() / 1e10;
    if !actual_add_qty.is_finite() || actual_add_qty <= 0.0 {
        return None;
    }
    let next_entry = (prev_entry * prev_qty + add_price * actual_add_qty) / total_qty;
    if !next_entry.is_finite() || next_entry <= 0.0 {
        return None;
    }
    Some((total_qty, next_entry))
}

#[allow(clippy::too_many_arguments)]
fn settle_backtest_trade(
    trades: &mut Vec<SimulatedTrade>,
    trade_seq: &mut usize,
    cash: &mut f64,
    symbol: &str,
    leverage: u32,
    side: PositionSideLabel,
    entry_price: f64,
    exit_price: f64,
    qty: f64,
    margin_released: f64,
    entry_fee_usdt: f64,
    funding_fee_usdt: f64,
    opened_at_ms: i64,
    closed_at_ms: i64,
    close_reason: impl Into<String>,
    is_liquidation: bool,
    taker_fee_rate: f64,
) {
    let (net_pnl, cash_delta_pnl, total_fee) = if is_liquidation {
        let safe_entry_fee = if entry_fee_usdt.is_finite() && entry_fee_usdt >= 0.0 {
            entry_fee_usdt
        } else {
            0.0
        };
        let safe_funding_fee = if funding_fee_usdt.is_finite() {
            funding_fee_usdt
        } else {
            0.0
        };
        let raw_loss = match side {
            PositionSideLabel::Long => (entry_price - exit_price) * qty,
            PositionSideLabel::Short => (exit_price - entry_price) * qty,
        }
        .max(0.0);
        let clearance_fee = exit_price * qty * 0.004;
        let safe_clearance_fee = if clearance_fee.is_finite() && clearance_fee >= 0.0 {
            clearance_fee
        } else {
            0.0
        };
        let collateral_wiped = (*cash + margin_released).max(margin_released);
        let effective_clearance_fee =
            (collateral_wiped - raw_loss).clamp(0.0, safe_clearance_fee);
        (
            -(collateral_wiped + safe_entry_fee + safe_funding_fee),
            -collateral_wiped,
            safe_entry_fee + safe_funding_fee.max(0.0) + effective_clearance_fee,
        )
    } else {
        let s = compute_trade_settlement_with_rates(
            side,
            entry_price,
            exit_price,
            qty,
            entry_fee_usdt,
            funding_fee_usdt,
            taker_fee_rate,
        );
        (s.net_pnl_usdt, s.cash_delta_pnl_usdt, s.total_fee_usdt)
    };
    let raw_cash = *cash + margin_released + cash_delta_pnl;
    let next_cash = raw_cash.max(0.0);
    let clamped_relief = next_cash - raw_cash;
    let actual_net_pnl = net_pnl + clamped_relief;
    *cash = next_cash;
    *trade_seq += 1;
    let roe_basis = compute_roe_margin_basis(entry_price, qty, leverage, margin_released);
    trades.push(SimulatedTrade {
        id: format!("bt-{}", *trade_seq),
        symbol: symbol.to_string(),
        side,
        entry_price,
        exit_price,
        qty,
        leverage,
        pnl_usdt: actual_net_pnl,
        pnl_pct: (actual_net_pnl / roe_basis) * 100.0,
        fee_usdt: total_fee,
        close_reason: close_reason.into(),
        opened_at_ms,
        closed_at_ms,
    });
}

pub fn run_backtest(
    symbol: &str,
    interval: &str,
    preset: StrategyPreset,
    bars: &[KlineBar],
    raw_risk: &StrategyRiskConfig,
) -> BacktestReport {
    run_backtest_with_spec(symbol, interval, preset, bars, raw_risk, None)
}

pub fn run_backtest_with_spec(
    symbol: &str,
    interval: &str,
    preset: StrategyPreset,
    bars: &[KlineBar],
    raw_risk: &StrategyRiskConfig,
    authoritative_spec: Option<&SymbolTradeSpec>,
) -> BacktestReport {
    run_backtest_with_spec_and_event(
        symbol,
        interval,
        preset,
        bars,
        raw_risk,
        authoritative_spec,
        None,
    )
}

pub fn run_backtest_with_spec_and_event(
    symbol: &str,
    interval: &str,
    preset: StrategyPreset,
    bars: &[KlineBar],
    raw_risk: &StrategyRiskConfig,
    authoritative_spec: Option<&SymbolTradeSpec>,
    event_cfg: Option<&EventCatalystConfig>,
) -> BacktestReport {
    run_backtest_with_options(
        symbol,
        interval,
        preset,
        bars,
        raw_risk,
        authoritative_spec,
        event_cfg,
        BacktestOptions::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn run_backtest_with_options(
    symbol: &str,
    interval: &str,
    preset: StrategyPreset,
    bars: &[KlineBar],
    raw_risk: &StrategyRiskConfig,
    authoritative_spec: Option<&SymbolTradeSpec>,
    event_cfg: Option<&EventCatalystConfig>,
    options: BacktestOptions,
) -> BacktestReport {
    let cost_multiplier = if options.cost_multiplier.is_finite() {
        options.cost_multiplier.clamp(1.0, 5.0)
    } else {
        1.0
    };
    let mut report = run_backtest_segment(
        symbol,
        interval,
        preset,
        bars,
        raw_risk,
        authoritative_spec,
        event_cfg,
        0,
        cost_multiplier,
    );
    report.attribution = Some(compute_trade_attribution(&report.trades));

    if options.walk_forward && bars.len() >= 100 {
        let split_idx = (bars.len() * 70) / 100;
        if split_idx >= 55 && bars.len() - split_idx >= 20 {
            let is_rep = run_backtest_segment(
                symbol,
                interval,
                preset,
                &bars[..split_idx],
                raw_risk,
                authoritative_spec,
                event_cfg,
                0,
                cost_multiplier,
            );
            let oos_rep = run_backtest_segment(
                symbol,
                interval,
                preset,
                bars,
                raw_risk,
                authoritative_spec,
                event_cfg,
                split_idx,
                cost_multiplier,
            );
            let in_sample = BacktestSegmentMetrics {
                bar_count: split_idx,
                initial_capital_usdt: is_rep.initial_capital_usdt,
                final_equity_usdt: is_rep.final_equity_usdt,
                total_return_pct: is_rep.total_return_pct,
                max_drawdown_pct: is_rep.max_drawdown_pct,
                win_rate_pct: is_rep.win_rate_pct,
                profit_factor: is_rep.profit_factor,
                sharpe_ratio: is_rep.sharpe_ratio,
                total_trades: is_rep.total_trades,
                liquidation_count: is_rep.liquidation_count,
            };
            let out_of_sample = BacktestSegmentMetrics {
                bar_count: bars.len() - split_idx,
                initial_capital_usdt: oos_rep.initial_capital_usdt,
                final_equity_usdt: oos_rep.final_equity_usdt,
                total_return_pct: oos_rep.total_return_pct,
                max_drawdown_pct: oos_rep.max_drawdown_pct,
                win_rate_pct: oos_rep.win_rate_pct,
                profit_factor: oos_rep.profit_factor,
                sharpe_ratio: oos_rep.sharpe_ratio,
                total_trades: oos_rep.total_trades,
                liquidation_count: oos_rep.liquidation_count,
            };
            let pf_ratio = if in_sample.profit_factor > 1e-6 && in_sample.profit_factor.is_finite() {
                (out_of_sample.profit_factor / in_sample.profit_factor).min(9.99)
            } else {
                0.0
            };
            let win_decay = ((out_of_sample.win_rate_pct - in_sample.win_rate_pct) * 100.0).round() / 100.0;
            let ret_decay = ((out_of_sample.total_return_pct - in_sample.total_return_pct) * 100.0).round() / 100.0;
            let dd_delta = ((out_of_sample.max_drawdown_pct - in_sample.max_drawdown_pct) * 100.0).round() / 100.0;
            let overfit_warning = (in_sample.total_return_pct > 1.0 && out_of_sample.total_return_pct < -2.0)
                || (in_sample.total_trades >= 3
                    && out_of_sample.total_trades >= 2
                    && (in_sample.win_rate_pct - out_of_sample.win_rate_pct >= 20.0
                        || pf_ratio < 0.5));
            report.walk_forward = Some(WalkForwardSummary {
                split_ratio_pct: 70.0,
                in_sample,
                out_of_sample,
                win_rate_decay_pct: win_decay,
                return_decay_pct: ret_decay,
                drawdown_delta_pct: dd_delta,
                profit_factor_ratio: (pf_ratio * 100.0).round() / 100.0,
                overfit_warning,
            });
        }
    }

    report
}

#[allow(clippy::too_many_arguments)]
fn run_backtest_segment(
    symbol: &str,
    interval: &str,
    preset: StrategyPreset,
    bars: &[KlineBar],
    raw_risk: &StrategyRiskConfig,
    authoritative_spec: Option<&SymbolTradeSpec>,
    event_cfg: Option<&EventCatalystConfig>,
    start_bar_idx: usize,
    cost_multiplier: f64,
) -> BacktestReport {
    let taker_fee_rate = TAKER_FEE_RATE * cost_multiplier;
    let slippage_rate = SLIPPAGE_RATE * cost_multiplier;
    let clean_cfg = RiskGuard::sanitize_config(crate::risk::StrategyConfig {
        preset,
        symbols: vec![symbol.to_string()],
        interval: interval.to_string(),
        risk: raw_risk.clone(),
        ..Default::default()
    });
    let risk = clean_cfg.risk;
    let effective_interval = clean_cfg.interval;
    let sym = clean_cfg.symbols[0].clone();
    let spec = authoritative_spec
        .cloned()
        .unwrap_or_else(|| default_symbol_trade_spec(&sym));

    let initial = risk.initial_capital_usdt;
    let mut cash = initial;
    let mut peak_equity = initial;
    let mut max_dd_pct = 0.0_f64;
    let mut daily_anchor = initial;
    let mut last_day_bucket: Option<i64> = None;
    let mut circuit_locked_day: Option<i64> = None;

    let mut open_pos: Option<OpenBacktestPos> = None;
    let mut trades: Vec<SimulatedTrade> = Vec::new();
    let effective_len = bars.len().saturating_sub(start_bar_idx);
    let mut equity_curve: Vec<EquityPoint> = Vec::with_capacity(effective_len);
    let mut liquidations = 0_usize;
    let mut trade_seq = 0_usize;
    let mut bar_returns: Vec<f64> = Vec::with_capacity(effective_len);
    let mut prev_equity = initial;
    let mut equity_before_last_bar = initial;
    let mut last_valid_price: Option<f64> = None;
    let warmup_bars = if preset == StrategyPreset::LiquiditySweepStructure {
        21
    } else {
        52
    };
    let precomputed = PrecomputedIndicators::new(bars);
    let loop_start = start_bar_idx.min(bars.len());

    for i in loop_start..bars.len() {
        let bar = &bars[i];
        if bar.close.is_finite() && bar.close > 0.0 {
            last_valid_price = Some(bar.close);
        }
        let safe_close = if bar.close.is_finite() && bar.close > 0.0 {
            bar.close
        } else {
            last_valid_price
                .or_else(|| open_pos.as_ref().map(|p| p.entry_price))
                .unwrap_or(0.0)
        };
        let day_bucket = bar.open_time_ms / 86_400_000;
        if last_day_bucket != Some(day_bucket) {
            last_day_bucket = Some(day_bucket);
            daily_anchor = prev_equity;
            circuit_locked_day = None;
        }

        // 1. Apply 8h UTC funding cost (00:00 / 08:00 / 16:00 UTC) and check exits conservatively
        let mut exited_this_bar = false;
        if let Some(mut pos) = open_pos.take() {
            let funding_ts = funding_ts_for_bar(bar);
            let cur_funding_bucket = funding_ts / FUNDING_INTERVAL_MS;
            if funding_ts > 0 && cur_funding_bucket > pos.last_funding_bucket {
                let periods = (cur_funding_bucket - pos.last_funding_bucket).clamp(0, 90);
                let ref_px = if bar.open.is_finite() && bar.open > 0.0 {
                    bar.open
                } else {
                    safe_close
                };
                let raw_funding = ref_px * pos.qty * FUNDING_RATE_8H * (periods as f64);
                if raw_funding.is_finite() && raw_funding > 0.0 {
                    match pos.side {
                        PositionSideLabel::Long => {
                            let paid_cash = raw_funding.min(cash.max(0.0));
                            cash = (cash - paid_cash).max(0.0);
                            let rem = (raw_funding - paid_cash).max(0.0);
                            let paid_margin = rem.min(pos.margin_used.max(0.0));
                            pos.margin_used = (pos.margin_used - paid_margin).max(0.0);
                            pos.funding_fee_usdt += paid_cash + paid_margin;
                        }
                        PositionSideLabel::Short => {
                            cash += raw_funding;
                            pos.funding_fee_usdt -= raw_funding;
                        }
                    }
                }
                pos.last_funding_bucket = cur_funding_bucket;
                pos.liq_price = RiskGuard::estimate_cross_liq_price(
                    pos.side,
                    pos.qty,
                    pos.entry_price,
                    cash + pos.margin_used,
                )
                .unwrap_or(pos.liq_price);
            }
            let mut closed_reason: Option<(f64, &str, bool)> = None;
            let hit_liq = pos.liq_price.is_finite()
                && pos.liq_price > 0.0
                && match pos.side {
                    PositionSideLabel::Long => bar.low <= pos.liq_price,
                    PositionSideLabel::Short => bar.high >= pos.liq_price,
                };
            if hit_liq {
                liquidations += 1;
                closed_reason = Some((pos.liq_price, "强平", true));
            } else {
                let hit_sl = match pos.side {
                    PositionSideLabel::Long => bar.low <= pos.stop_price,
                    PositionSideLabel::Short => bar.high >= pos.stop_price,
                };
                if hit_sl {
                    let trigger_px = match pos.side {
                        PositionSideLabel::Long => {
                            if bar.open.is_finite() && bar.open <= pos.stop_price {
                                bar.open
                            } else {
                                pos.stop_price
                            }
                        }
                        PositionSideLabel::Short => {
                            if bar.open.is_finite() && bar.open >= pos.stop_price {
                                bar.open
                            } else {
                                pos.stop_price
                            }
                        }
                    };
                    let exit_px = apply_fill_slippage_with_rate(
                        trigger_px,
                        pos.side == PositionSideLabel::Short,
                        slippage_rate,
                    );
                    closed_reason = Some((exit_px, "止损离场", false));
                } else {
                    // Check partial 2R take profit & breakeven ratchet before full TP
                    let target_2r = compute_2r_target(pos.side, pos.entry_price, pos.initial_stop);
                    let hit_2r = !pos.partial_taken
                        && match pos.side {
                            PositionSideLabel::Long => bar.high >= target_2r,
                            PositionSideLabel::Short => bar.low <= target_2r,
                        };
                    if hit_2r {
                        if let Some((half_qty, remaining_qty)) =
                            compute_partial_2r_split(pos.qty, &spec)
                        {
                            let half_frac = (half_qty / pos.qty).clamp(0.0, 1.0);
                            let half_margin = pos.margin_used * half_frac;
                            let half_entry_fee = pos.entry_fee_usdt * half_frac;
                            let half_funding_fee = pos.funding_fee_usdt * half_frac;
                            let fill_2r = match pos.side {
                                PositionSideLabel::Long => {
                                    if bar.open.is_finite() && bar.open >= target_2r {
                                        bar.open
                                    } else {
                                        target_2r
                                    }
                                }
                                PositionSideLabel::Short => {
                                    if bar.open.is_finite() && bar.open <= target_2r {
                                        bar.open
                                    } else {
                                        target_2r
                                    }
                                }
                            };
                            let exit_px = apply_fill_slippage_with_rate(
                                fill_2r,
                                pos.side == PositionSideLabel::Short,
                                slippage_rate,
                            );
                            settle_backtest_trade(
                                &mut trades,
                                &mut trade_seq,
                                &mut cash,
                                &sym,
                                risk.max_leverage,
                                pos.side,
                                pos.entry_price,
                                exit_px,
                                half_qty,
                                half_margin,
                                half_entry_fee,
                                half_funding_fee,
                                pos.opened_at_ms,
                                bar.close_time_ms,
                                "2R 减半保本",
                                false,
                                taker_fee_rate,
                            );
                            pos.qty = remaining_qty;
                            pos.margin_used -= half_margin;
                            pos.entry_fee_usdt -= half_entry_fee;
                            pos.funding_fee_usdt -= half_funding_fee;
                            pos.partial_taken = true;
                            pos.stop_price = ratchet_breakeven_stop_with_rates(
                                pos.side,
                                pos.stop_price,
                                pos.entry_price,
                                pos.qty,
                                pos.funding_fee_usdt,
                                Some(target_2r),
                                taker_fee_rate,
                                slippage_rate,
                            );
                            pos.liq_price = RiskGuard::estimate_cross_liq_price(
                                pos.side,
                                pos.qty,
                                pos.entry_price,
                                cash + pos.margin_used,
                            )
                            .unwrap_or(pos.liq_price);
                            if did_breakeven_ratchet_stop_trigger_same_bar(
                                pos.side,
                                pos.stop_price,
                                target_2r,
                                Some(bar.open),
                                bar.low,
                                bar.high,
                                Some(bar.close),
                            ) {
                                let be_exit_px = apply_fill_slippage_with_rate(
                                    pos.stop_price,
                                    pos.side == PositionSideLabel::Short,
                                    slippage_rate,
                                );
                                closed_reason = Some((be_exit_px, "止损离场", false));
                            }
                        } else {
                            // Position is smaller than 2 * min_qty: skip partial close,
                            // yet still mark partial_taken and ratchet breakeven stop.
                            pos.partial_taken = true;
                            pos.stop_price = ratchet_breakeven_stop_with_rates(
                                pos.side,
                                pos.stop_price,
                                pos.entry_price,
                                pos.qty,
                                pos.funding_fee_usdt,
                                Some(target_2r),
                                taker_fee_rate,
                                slippage_rate,
                            );
                            if did_breakeven_ratchet_stop_trigger_same_bar(
                                pos.side,
                                pos.stop_price,
                                target_2r,
                                Some(bar.open),
                                bar.low,
                                bar.high,
                                Some(bar.close),
                            ) {
                                let be_exit_px = apply_fill_slippage_with_rate(
                                    pos.stop_price,
                                    pos.side == PositionSideLabel::Short,
                                    slippage_rate,
                                );
                                closed_reason = Some((be_exit_px, "止损离场", false));
                            }
                        }
                    }
                    if closed_reason.is_none() {
                        if let Some(tp) = pos.take_profit {
                            let hit_tp = match pos.side {
                                PositionSideLabel::Long => bar.high >= tp,
                                PositionSideLabel::Short => bar.low <= tp,
                            };
                            if hit_tp {
                                let fill_tp = match pos.side {
                                    PositionSideLabel::Long => {
                                        if bar.open.is_finite() && bar.open >= tp {
                                            bar.open
                                        } else {
                                            tp
                                        }
                                    }
                                    PositionSideLabel::Short => {
                                        if bar.open.is_finite() && bar.open <= tp {
                                            bar.open
                                        } else {
                                            tp
                                        }
                                    }
                                };
                                let exit_px = apply_fill_slippage_with_rate(
                                    fill_tp,
                                    pos.side == PositionSideLabel::Short,
                                    slippage_rate,
                                );
                                closed_reason = Some((exit_px, "止盈目标", false));
                            }
                        }
                    }
                }
            }

            if let Some((exit_px, reason, is_liq)) = closed_reason {
                exited_this_bar = true;
                settle_backtest_trade(
                    &mut trades,
                    &mut trade_seq,
                    &mut cash,
                    &sym,
                    risk.max_leverage,
                    pos.side,
                    pos.entry_price,
                    exit_px,
                    pos.qty,
                    pos.margin_used,
                    pos.entry_fee_usdt,
                    pos.funding_fee_usdt,
                    pos.opened_at_ms,
                    bar.close_time_ms,
                    reason,
                    is_liq,
                    taker_fee_rate,
                );
            } else {
                open_pos = Some(pos);
            }
        }

        // 2. Compute mark-to-market equity & check daily breaker
        let unrealized = open_pos
            .as_ref()
            .map(|p| match p.side {
                PositionSideLabel::Long => (safe_close - p.entry_price) * p.qty,
                PositionSideLabel::Short => (p.entry_price - safe_close) * p.qty,
            })
            .unwrap_or(0.0);
        let locked_margin = open_pos.as_ref().map(|p| p.margin_used).unwrap_or(0.0);
        let equity = (cash + locked_margin + unrealized).max(0.0);

        if RiskGuard::check_daily_breaker(equity, daily_anchor, &risk).is_some() {
            circuit_locked_day = Some(day_bucket);
            if let Some(pos) = open_pos.take() {
                let exit_px = apply_fill_slippage_with_rate(
                    safe_close,
                    pos.side == PositionSideLabel::Short,
                    slippage_rate,
                );
                settle_backtest_trade(
                    &mut trades,
                    &mut trade_seq,
                    &mut cash,
                    &sym,
                    risk.max_leverage,
                    pos.side,
                    pos.entry_price,
                    exit_px,
                    pos.qty,
                    pos.margin_used,
                    pos.entry_fee_usdt,
                    pos.funding_fee_usdt,
                    pos.opened_at_ms,
                    bar.close_time_ms,
                    "日内回撤熔断平仓",
                    false,
                    taker_fee_rate,
                );
            }
        }

        // 3. Evaluate strategy signal on current bar (disallow same-bar re-entry after SL/TP/liq exit; allow CloseAll even when cash==0)
        if !exited_this_bar && circuit_locked_day != Some(day_bucket) && (cash > 0.0 || open_pos.is_some()) {
            let unrealized_r = open_pos
                .as_ref()
                .map(|p| {
                    let r_dist = (p.entry_price - p.initial_stop)
                        .abs()
                        .max(p.entry_price.abs() * 1e-12)
                        .max(1e-18);
                    match p.side {
                        PositionSideLabel::Long => (bar.close - p.entry_price) / r_dist,
                        PositionSideLabel::Short => (p.entry_price - bar.close) / r_dist,
                    }
                })
                .unwrap_or(0.0);

            let sig = evaluate_signal_with_indicators_and_mode(
                preset,
                bars,
                i,
                &precomputed,
                open_pos.as_ref().map(|p| p.side),
                open_pos.as_ref().and_then(|p| p.entry_mode),
                unrealized_r,
                open_pos.as_ref().map(|p| p.pyramid_count).unwrap_or(0),
                event_cfg,
            );

            match sig.action {
                SignalAction::CloseAll => {
                    if let Some(pos) = open_pos.take() {
                        let exit_px = apply_fill_slippage_with_rate(
                            safe_close,
                            pos.side == PositionSideLabel::Short,
                            slippage_rate,
                        );
                        settle_backtest_trade(
                            &mut trades,
                            &mut trade_seq,
                            &mut cash,
                            &sym,
                            risk.max_leverage,
                            pos.side,
                            pos.entry_price,
                            exit_px,
                            pos.qty,
                            pos.margin_used,
                            pos.entry_fee_usdt,
                            pos.funding_fee_usdt,
                            pos.opened_at_ms,
                            bar.close_time_ms,
                            sig.reason,
                            false,
                            taker_fee_rate,
                        );
                    }
                }
                SignalAction::AddPyramid => {
                    if let Some(ref mut pos) = open_pos {
                        if let Some(new_stop) = sig.stop_price {
                            let entry_px = apply_fill_slippage_with_rate(
                                bar.close,
                                pos.side == PositionSideLabel::Long,
                                slippage_rate,
                            );
                            let exposures = [crate::risk::OpenExposureSnapshot {
                                side: pos.side,
                                notional_usdt: (pos.qty * bar.close).abs(),
                            }];
                            let remaining_notional = RiskGuard::remaining_portfolio_notional_budget(
                                &exposures,
                                equity,
                                &risk,
                            );
                            if let Ok((add_qty, _add_margin)) = RiskGuard::compute_order_qty_capped(
                                &crate::risk::OrderSizingInput {
                                    equity_usdt: equity,
                                    available_margin_usdt: cash,
                                    entry_price: entry_px,
                                    stop_price: new_stop,
                                    side: pos.side,
                                    risk: &risk,
                                    spec: &spec,
                                    risk_multiplier: 0.5,
                                },
                                Some(remaining_notional),
                            ) {
                                if let Some((total_qty, next_entry)) = compute_pyramid_fill_totals(
                                    pos.entry_price,
                                    pos.qty,
                                    entry_px,
                                    add_qty,
                                    spec.effective_market_step_size(),
                                    spec.quantity_precision,
                                ) {
                                    let actual_add_qty =
                                        ((total_qty - pos.qty) * 1e10).round() / 1e10;
                                    if is_valid_pyramid_add(actual_add_qty, entry_px, &spec) {
                                        let open_fee = entry_px * actual_add_qty * taker_fee_rate;
                                        let actual_add_margin =
                                            (actual_add_qty * entry_px) / (risk.max_leverage.max(1) as f64);
                                        if cash >= actual_add_margin + open_fee {
                                            cash -= actual_add_margin + open_fee;
                                            pos.entry_price = next_entry;
                                            pos.qty = total_qty;
                                            pos.margin_used += actual_add_margin;
                                            pos.entry_fee_usdt += open_fee;
                                            pos.stop_price = match pos.side {
                                                PositionSideLabel::Long => pos.stop_price.max(new_stop),
                                                PositionSideLabel::Short => pos.stop_price.min(new_stop),
                                            };
                                            // Clear/update fixed take-profit cap on pyramid add-on so compounded trend runs via trailing stop / MA exit
                                            pos.take_profit = sig.take_profit_price;
                                            pos.liq_price = RiskGuard::estimate_cross_liq_price(
                                                pos.side,
                                                pos.qty,
                                                pos.entry_price,
                                                cash + pos.margin_used,
                                            )
                                            .unwrap_or(pos.liq_price);
                                            pos.pyramid_count += 1;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                SignalAction::OpenLong | SignalAction::OpenShort => {
                    if open_pos.is_none() {
                        let side = if sig.action == SignalAction::OpenLong {
                            PositionSideLabel::Long
                        } else {
                            PositionSideLabel::Short
                        };
                        if let Some(stop_px) = sig.stop_price {
                            let entry_px = apply_fill_slippage_with_rate(
                                bar.close,
                                side == PositionSideLabel::Long,
                                slippage_rate,
                            );
                            let tp_valid = sig
                                .take_profit_price
                                .is_none_or(|tp| RiskGuard::validate_take_profit(side, entry_px, tp).is_ok());
                            if tp_valid {
                                let remaining_notional = RiskGuard::remaining_portfolio_notional_budget(
                                    &[],
                                    equity,
                                    &risk,
                                );
                                if let Ok((qty, margin_used)) = RiskGuard::compute_order_qty_capped(
                                    &crate::risk::OrderSizingInput {
                                        equity_usdt: equity,
                                        available_margin_usdt: cash,
                                        entry_price: entry_px,
                                        stop_price: stop_px,
                                        side,
                                        risk: &risk,
                                        spec: &spec,
                                        risk_multiplier: 1.0,
                                    },
                                    Some(remaining_notional),
                                ) {
                                    let open_fee = entry_px * qty * taker_fee_rate;
                                    if cash >= margin_used + open_fee {
                                        cash -= margin_used + open_fee;
                                        let liq_price = RiskGuard::estimate_cross_liq_price(
                                            side,
                                            qty,
                                            entry_px,
                                            cash + margin_used,
                                        )
                                        .unwrap_or(0.0);
                                        open_pos = Some(OpenBacktestPos {
                                            side,
                                            entry_price: entry_px,
                                            initial_stop: stop_px,
                                            stop_price: stop_px,
                                            take_profit: sig.take_profit_price,
                                            qty,
                                            margin_used,
                                            entry_fee_usdt: open_fee,
                                            funding_fee_usdt: 0.0,
                                            last_funding_bucket: if bar.close_time_ms > 0 {
                                                bar.close_time_ms / FUNDING_INTERVAL_MS
                                            } else {
                                                0
                                            },
                                            liq_price,
                                            partial_taken: false,
                                            pyramid_count: 0,
                                            opened_at_ms: bar.close_time_ms,
                                            entry_mode: sig.sub_mode,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
                SignalAction::Hold => {}
            }
        }

        // 4. Record end-of-bar equity point
        let end_unr = open_pos
            .as_ref()
            .map(|p| match p.side {
                PositionSideLabel::Long => (safe_close - p.entry_price) * p.qty,
                PositionSideLabel::Short => (p.entry_price - safe_close) * p.qty,
            })
            .unwrap_or(0.0);
        let end_locked = open_pos.as_ref().map(|p| p.margin_used).unwrap_or(0.0);
        let end_equity = (cash + end_locked + end_unr).max(0.0);
        if end_equity > peak_equity {
            peak_equity = end_equity;
        }
        let dd_pct = if peak_equity > 0.0 {
            ((peak_equity - end_equity) / peak_equity) * 100.0
        } else {
            0.0
        };
        if dd_pct > max_dd_pct {
            max_dd_pct = dd_pct;
        }
        if i >= warmup_bars.max(loop_start) && prev_equity > 0.0 {
            bar_returns.push((end_equity - prev_equity) / prev_equity);
        }
        equity_before_last_bar = prev_equity;
        prev_equity = end_equity;

        equity_curve.push(EquityPoint {
            timestamp_ms: bar.close_time_ms,
            equity_usdt: (end_equity * 100.0).round() / 100.0,
            drawdown_pct: (dd_pct * 100.0).round() / 100.0,
        });
    }

    // Close leftover position cleanly at last close for report summary
    let mut unrounded_final_equity = if effective_len == 0 {
        cash.max(0.0)
    } else {
        prev_equity.max(0.0)
    };
    if let (Some(pos), Some(last_bar)) = (open_pos.take(), bars.last()) {
        let raw_end_close = if last_bar.close.is_finite() && last_bar.close > 0.0 {
            last_bar.close
        } else {
            last_valid_price
                .filter(|&p| p.is_finite() && p > 0.0)
                .unwrap_or(pos.entry_price)
        };
        let exit_px = apply_fill_slippage_with_rate(
            raw_end_close,
            pos.side == PositionSideLabel::Short,
            slippage_rate,
        );
        settle_backtest_trade(
            &mut trades,
            &mut trade_seq,
            &mut cash,
            &sym,
            risk.max_leverage,
            pos.side,
            pos.entry_price,
            exit_px,
            pos.qty,
            pos.margin_used,
            pos.entry_fee_usdt,
            pos.funding_fee_usdt,
            pos.opened_at_ms,
            last_bar.close_time_ms,
            "回测期末结算",
            false,
            taker_fee_rate,
        );
        let settled_equity = cash.max(0.0);
        unrounded_final_equity = settled_equity;
        if equity_before_last_bar > 0.0 {
            if let Some(last_ret) = bar_returns.last_mut() {
                *last_ret = (settled_equity - equity_before_last_bar) / equity_before_last_bar;
            }
        }
        let settled_dd = if peak_equity > 0.0 {
            ((peak_equity - settled_equity) / peak_equity).max(0.0) * 100.0
        } else {
            0.0
        };
        if settled_dd > max_dd_pct {
            max_dd_pct = settled_dd;
        }
        if let Some(last_pt) = equity_curve.last_mut() {
            last_pt.equity_usdt = (settled_equity * 100.0).round() / 100.0;
            last_pt.drawdown_pct = (settled_dd * 100.0).round() / 100.0;
        }
    }

    let final_equity = unrounded_final_equity;
    let total_return_pct = ((final_equity - initial) / initial.max(1e-9)) * 100.0;
    let total_trades = trades.len();
    let wins = trades.iter().filter(|t| t.pnl_usdt > 0.0).count();
    let win_rate_pct = if total_trades > 0 {
        (wins as f64 / total_trades as f64) * 100.0
    } else {
        0.0
    };
    let gross_profit: f64 = trades.iter().filter(|t| t.pnl_usdt > 0.0).map(|t| t.pnl_usdt).sum();
    let gross_loss: f64 = trades
        .iter()
        .filter(|t| t.pnl_usdt < 0.0)
        .map(|t| -t.pnl_usdt)
        .sum();
    let profit_factor = if gross_loss > 1e-6 {
        (gross_profit / gross_loss).min(98.99)
    } else if gross_profit > 0.0 {
        99.0
    } else {
        0.0
    };
    let sharpe_ratio = compute_sharpe(&bar_returns, &effective_interval);

    BacktestReport {
        symbol: sym,
        interval: effective_interval,
        preset,
        preset_label: preset.label_zh().to_string(),
        high_risk: preset.is_high_risk(),
        bar_count: effective_len,
        initial_capital_usdt: initial,
        final_equity_usdt: (final_equity * 100.0).round() / 100.0,
        total_return_pct: (total_return_pct * 100.0).round() / 100.0,
        max_drawdown_pct: (max_dd_pct * 100.0).round() / 100.0,
        win_rate_pct: (win_rate_pct * 100.0).round() / 100.0,
        profit_factor: (profit_factor * 100.0).round() / 100.0,
        sharpe_ratio: (sharpe_ratio * 100.0).round() / 100.0,
        total_trades,
        liquidation_count: liquidations,
        equity_curve,
        trades,
        cost_multiplier,
        walk_forward: None,
        attribution: None,
    }
}

fn bars_per_year(interval: &str) -> f64 {
    match interval.trim() {
        "1m" => 365.0 * 24.0 * 60.0,
        "5m" => 365.0 * 24.0 * 12.0,
        "15m" => 365.0 * 24.0 * 4.0,
        "1h" => 365.0 * 24.0,
        "4h" => 365.0 * 6.0,
        "1d" => 365.0,
        _ => 365.0 * 24.0 * 4.0,
    }
}

fn compute_sharpe(returns: &[f64], interval: &str) -> f64 {
    if returns.len() < 4 {
        return 0.0;
    }
    let n = returns.len() as f64;
    let mean = returns.iter().sum::<f64>() / n;
    let var = returns.iter().map(|r| (r - mean) * (r - mean)).sum::<f64>() / (n - 1.0);
    let std = var.sqrt();
    if std <= 1e-9 {
        0.0
    } else {
        (mean / std) * bars_per_year(interval).sqrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indicators::tests::make_bar;

    #[test]
    fn test_backtest_produces_trades_metrics_and_enforces_drawdown_limit() {
        let mut bars = Vec::new();
        for i in 0..60 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Extended rally then reversal with realistic waves
        for i in 60..110 {
            let wave = if i % 4 == 0 { -1.2 } else { 0.6 };
            let p = 115.0 + ((i - 60) as f64) * 0.9 + wave;
            bars.push(make_bar(i * 900_000, p - 0.5, p + 1.2, p - 0.8, p));
        }
        for i in 110..150 {
            let wave = if i % 4 == 0 { 1.0 } else { -0.5 };
            let p = 160.0 - ((i - 110) as f64) * 0.9 + wave;
            bars.push(make_bar(i * 900_000, p + 0.6, p + 1.0, p - 1.1, p));
        }

        let report = run_backtest(
            "BTCUSDT",
            "15m",
            StrategyPreset::TrendBreakout,
            &bars,
            &StrategyRiskConfig::default(),
        );
        assert_eq!(report.bar_count, 150);
        assert_eq!(report.equity_curve.len(), 150);
        assert!(report.total_trades >= 1, "Expected at least one simulated trade");
        assert!(report.max_drawdown_pct < 20.0);
        assert_eq!(report.liquidation_count, 0);
    }

    #[test]
    fn test_backtest_cross_day_anchor_includes_unrealized_pnl() {
        // Part A: Overnight profit pullback must trigger next-day breaker even if equity > initial capital
        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar((39 + i) * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Bar 94 (day 0): breakout opens Long at ~121.04 (TP ~129.0, SL ~117.0)
        bars.push(make_bar(94 * 900_000, 114.5, 121.5, 114.2, 121.0));
        // Bar 95 (last bar of day 0): rallies to 126.5 (< 2R/TP, large unrealized profit -> equity > 1060)
        bars.push(make_bar(95 * 900_000, 121.0, 126.8, 120.8, 126.5));
        // Bar 96 (first bar of day 1, open_time_ms = 86_400_000): pulls back to 122.0 (> entry 121.04, > SL 117.0)
        // Equity stays > 1000 initial capital, yet drops > 3% from day-0 closing equity (~1065 -> ~1010)
        bars.push(make_bar(96 * 900_000, 126.5, 126.6, 121.8, 122.0));
        let risk = StrategyRiskConfig {
            risk_per_trade_pct: 5.0,
            max_leverage: 20,
            daily_max_drawdown_pct: 3.0,
            initial_capital_usdt: 1_000.0,
            ..Default::default()
        };
        let report_a = run_backtest("SOLUSDT", "15m", StrategyPreset::TrendBreakout, &bars, &risk);
        assert!(
            report_a
                .trades
                .iter()
                .any(|t| t.close_reason.contains("日内回撤熔断")),
            "overnight profit pullback >3% from day-start equity must trigger daily breaker; trades: {:?}",
            report_a.trades
        );

        // Part B: Small overnight floating loss (~ -2.5%) + small next-day dip (~ -0.8%) must NOT falsely trigger
        // because intraday drawdown from day-start equity is < 3% (whereas from initial capital it exceeds 3%).
        let mut bars_b = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars_b.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Open at bar 55 (121.0), stay near 120.5 on bar 56..95? Put breakout at bar 95 (last bar of day 0) or dip gently on day 0
        bars_b.push(make_bar(95 * 900_000, 114.5, 121.5, 114.2, 121.0));
        // Shift timestamps so bar 55 is actually bar 95 (day 0 last bar)
        let mut shifted_b = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            let ts = (40 + i) * 900_000;
            shifted_b.push(make_bar(ts, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Day 0 bar 94 opens Long at 121.0, Day 0 bar 95 dips slightly (~ -2.2% equity)
        shifted_b.push(make_bar(94 * 900_000, 114.5, 121.5, 114.2, 121.0));
        shifted_b.push(make_bar(95 * 900_000, 121.0, 121.1, 119.5, 119.6));
        // Day 1 bar 96 dips another tiny bit (~ -1.0% equity, total from initial ~ -3.2% >= 3%, but intraday ~ -1.0% < 3%)
        shifted_b.push(make_bar(96 * 900_000, 119.6, 119.7, 118.9, 118.95));

        let risk_b = StrategyRiskConfig {
            risk_per_trade_pct: 5.0,
            max_leverage: 10,
            daily_max_drawdown_pct: 3.0,
            initial_capital_usdt: 1_000.0,
            ..Default::default()
        };
        let report_b = run_backtest(
            "SOLUSDT",
            "15m",
            StrategyPreset::TrendBreakout,
            &shifted_b,
            &risk_b,
        );
        assert!(
            !report_b
                .trades
                .iter()
                .any(|t| t.close_reason.contains("日内回撤熔断")),
            "small intraday dip after overnight floating loss must not falsely trigger daily breaker; trades: {:?}",
            report_b.trades
        );
    }

    #[test]
    fn test_backtest_round_trip_fees_reconcile_equity_and_trades() {
        let mut bars = Vec::new();
        for i in 0..60 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        for i in 60..110 {
            let wave = if i % 4 == 0 { -1.2 } else { 0.6 };
            let p = 115.0 + ((i - 60) as f64) * 0.9 + wave;
            bars.push(make_bar(i * 900_000, p - 0.5, p + 1.2, p - 0.8, p));
        }
        for i in 110..150 {
            let wave = if i % 4 == 0 { 1.0 } else { -0.5 };
            let p = 160.0 - ((i - 110) as f64) * 0.9 + wave;
            bars.push(make_bar(i * 900_000, p + 0.6, p + 1.0, p - 1.1, p));
        }

        let report = run_backtest(
            "BTCUSDT",
            "15m",
            StrategyPreset::TrendBreakout,
            &bars,
            &StrategyRiskConfig::default(),
        );
        assert!(!report.trades.is_empty());
        for t in &report.trades {
            if !t.close_reason.contains("强平") {
                let close_only_fee = t.exit_price * t.qty * TAKER_FEE_RATE;
                assert!(
                    t.fee_usdt > close_only_fee * 1.5,
                    "trade {} fee_usdt ({}) must include entry + exit fees (close_only={})",
                    t.id,
                    t.fee_usdt,
                    close_only_fee
                );
            }
        }
        let sum_pnl: f64 = report.trades.iter().map(|t| t.pnl_usdt).sum();
        let equity_delta = report.final_equity_usdt - report.initial_capital_usdt;
        assert!(
            (equity_delta - sum_pnl).abs() <= 0.05,
            "final_equity delta ({equity_delta:.4}) must reconcile with sum(trades.pnl_usdt) ({sum_pnl:.4})"
        );
    }

    #[test]
    fn test_backtest_sharpe_scales_with_interval_annualization() {
        let mut bars = Vec::new();
        for i in 0..60 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        for i in 60..110 {
            let wave = if i % 4 == 0 { -1.2 } else { 0.6 };
            let p = 115.0 + ((i - 60) as f64) * 0.9 + wave;
            bars.push(make_bar(i * 900_000, p - 0.5, p + 1.2, p - 0.8, p));
        }
        let risk = StrategyRiskConfig::default();
        let r_1d = run_backtest("BTCUSDT", "1d", StrategyPreset::TrendBreakout, &bars, &risk);
        let r_4h = run_backtest("BTCUSDT", "4h", StrategyPreset::TrendBreakout, &bars, &risk);
        let r_1h = run_backtest("BTCUSDT", "1h", StrategyPreset::TrendBreakout, &bars, &risk);
        let r_15m = run_backtest("BTCUSDT", "15m", StrategyPreset::TrendBreakout, &bars, &risk);

        assert_eq!(r_1d.interval, "1d");
        assert!(r_1d.sharpe_ratio.abs() > 0.01);
        assert!(
            ((r_4h.sharpe_ratio / r_1d.sharpe_ratio) - 6.0_f64.sqrt()).abs() < 0.08,
            "4h vs 1d sharpe ratio should scale by sqrt(6): 4h={}, 1d={}",
            r_4h.sharpe_ratio,
            r_1d.sharpe_ratio
        );
        assert!(
            ((r_1h.sharpe_ratio / r_1d.sharpe_ratio) - 24.0_f64.sqrt()).abs() < 0.15,
            "1h vs 1d sharpe ratio should scale by sqrt(24): 1h={}, 1d={}",
            r_1h.sharpe_ratio,
            r_1d.sharpe_ratio
        );
        assert!(
            ((r_15m.sharpe_ratio / r_1d.sharpe_ratio) - 96.0_f64.sqrt()).abs() < 0.25,
            "15m vs 1d sharpe ratio should scale by sqrt(96): 15m={}, 1d={}",
            r_15m.sharpe_ratio,
            r_1d.sharpe_ratio
        );
    }

    #[test]
    fn test_run_backtest_with_spec_uses_authoritative_exchange_spec() {
        let mut bars = Vec::new();
        for i in 0..60 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        for i in 60..110 {
            let wave = if i % 4 == 0 { -1.2 } else { 0.6 };
            let p = 115.0 + ((i - 60) as f64) * 0.9 + wave;
            bars.push(make_bar(i * 900_000, p - 0.5, p + 1.2, p - 0.8, p));
        }

        // Authoritative spec has integer step_size=1.0 (default for TESTSPECUSDT would be 0.1)
        let custom_spec = SymbolTradeSpec {
            symbol: "TESTSPECUSDT".into(),
            base_asset: "TESTSPEC".into(),
            quote_asset: "USDT".into(),
            tick_size: 0.01,
            step_size: 1.0,
            min_qty: 1.0,
            min_notional: 5.0,
            price_precision: 2,
            quantity_precision: 0,
            ..Default::default()
        };
        let report = run_backtest_with_spec(
            "TESTSPECUSDT",
            "15m",
            StrategyPreset::TrendBreakout,
            &bars,
            &StrategyRiskConfig::default(),
            Some(&custom_spec),
        );
        assert!(report.total_trades >= 1);
        for tr in &report.trades {
            assert!(
                (tr.qty - tr.qty.round()).abs() < 1e-9,
                "backtest trade qty {} must conform to authoritative step_size=1.0",
                tr.qty
            );
        }

        // Fractional step_size=0.1 must avoid IEEE-754 subtraction dust in 2R partial TP
        let frac_spec = SymbolTradeSpec {
            symbol: "FRACUSDT".into(),
            base_asset: "FRAC".into(),
            quote_asset: "USDT".into(),
            tick_size: 0.01,
            step_size: 0.1,
            min_qty: 0.1,
            min_notional: 5.0,
            price_precision: 2,
            quantity_precision: 1,
            ..Default::default()
        };
        let frac_report = run_backtest_with_spec(
            "FRACUSDT",
            "15m",
            StrategyPreset::TrendBreakout,
            &bars,
            &StrategyRiskConfig::default(),
            Some(&frac_spec),
        );
        assert!(frac_report.total_trades >= 1);
        for tr in &frac_report.trades {
            let scaled = tr.qty * 10.0;
            assert!(
                (scaled - scaled.round()).abs() < 1e-9,
                "fractional step_size=0.1 trade qty {} must have no IEEE-754 float dust",
                tr.qty
            );
        }
    }

    #[test]
    fn test_compute_partial_2r_split_preserves_total_qty_for_large_step_counts() {
        let spec_milli = SymbolTradeSpec {
            symbol: "BTCUSDT".into(),
            base_asset: "BTC".into(),
            quote_asset: "USDT".into(),
            tick_size: 0.1,
            step_size: 0.001,
            min_qty: 0.001,
            min_notional: 5.0,
            price_precision: 1,
            quantity_precision: 3,
            ..Default::default()
        };
        let (half, rem) = compute_partial_2r_split(16.005, &spec_milli).expect("split");
        assert!((half - 8.002).abs() < 1e-9, "got half={half}");
        assert!((rem - 8.003).abs() < 1e-9, "got rem={rem}");
        assert!(((half + rem) - 16.005).abs() < 1e-9);

        let spec_centi = SymbolTradeSpec {
            symbol: "SOLUSDT".into(),
            base_asset: "SOL".into(),
            quote_asset: "USDT".into(),
            tick_size: 0.01,
            step_size: 0.01,
            min_qty: 0.01,
            min_notional: 5.0,
            price_precision: 2,
            quantity_precision: 2,
            ..Default::default()
        };
        let (half2, rem2) = compute_partial_2r_split(327.71, &spec_centi).expect("split");
        assert!(((half2 + rem2) - 327.71).abs() < 1e-9, "half2={half2}, rem2={rem2}");
    }

    #[test]
    fn test_trend_breakout_2r_partial_breakeven_triggers_without_same_bar_tp_override() {
        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Bar 55: breakout opens Long near 121.04 (2R ~ 129.08, 3R TP ~ 132.98)
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));
        // Bar 56: reaches 2R (high 129.5 >= 129.08, < 3R TP ~ 132.98)
        bars.push(make_bar(56 * 900_000, 121.0, 129.5, 120.8, 128.5));
        // Bar 57: pulls back cleanly to entry (121.04) -> triggers breakeven stop on remaining 50% on a DIFFERENT bar
        bars.push(make_bar(57 * 900_000, 128.5, 128.6, 120.5, 122.0));

        let report = run_backtest(
            "SOLUSDT",
            "15m",
            StrategyPreset::TrendBreakout,
            &bars,
            &StrategyRiskConfig::default(),
        );
        let partial = report
            .trades
            .iter()
            .find(|t| t.close_reason == "2R 减半保本")
            .expect("TrendBreakout must actually execute 2R 减半保本");
        let remainder = report
            .trades
            .iter()
            .find(|t| t.closed_at_ms > partial.closed_at_ms)
            .expect("remaining 50% must survive past the 2R bar to close on a later bar");
        assert!(
            remainder.close_reason == "止损离场" || remainder.close_reason == "回测期末结算",
            "expected breakeven stop or end settlement on remainder, got {:?}",
            remainder
        );
    }

    #[test]
    fn test_compound_rolling_pyramid_clears_stale_take_profit_cap_and_preserves_stop() {
        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Bar 55: opens Long near 121.04
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));
        // Bar 56: reaches +1.6R (close 127.6 >= +1.5R, high 127.8 < 2R ~ 129.08) -> triggers AddPyramid & raises stop
        bars.push(make_bar(56 * 900_000, 121.0, 127.8, 120.8, 127.6));
        // Bar 57: rallies past original 6*ATR (~133) to 136.0; also triggers 2R partial breakeven (~131.5)
        bars.push(make_bar(57 * 900_000, 127.6, 136.2, 127.0, 136.0));

        let report = run_backtest(
            "SOLUSDT",
            "15m",
            StrategyPreset::CompoundRollingExp,
            &bars,
            &StrategyRiskConfig::default(),
        );
        assert!(
            !report.trades.iter().any(|t| t.close_reason == "止盈目标"),
            "pyramided position must clear old fixed take_profit cap instead of exiting at 止盈目标: {:?}",
            report.trades
        );
        let final_trade = report.trades.last().expect("final settled trade");
        assert!(
            final_trade.exit_price > 134.0,
            "pyramided position should ride trend to 136.0 settlement instead of capping near 131, got {}",
            final_trade.exit_price
        );

        // Bar 57 also triggers 2nd AddPyramid (moving weighted entry ~128, 2R ~150).
        // Bar 58 spikes past 150 to 155.0 -> triggers 2R partial breakeven; Bar 59 pulls back to 121.0 -> must exit at tighter AddPyramid stop (> entry + 1.0), NOT loosened to entry_price
        let mut bars2 = bars.clone();
        bars2.push(make_bar(58 * 900_000, 136.0, 155.0, 135.5, 153.0));
        bars2.push(make_bar(59 * 900_000, 153.0, 153.2, 121.0, 121.5));
        let report2 = run_backtest(
            "SOLUSDT",
            "15m",
            StrategyPreset::CompoundRollingExp,
            &bars2,
            &StrategyRiskConfig {
                daily_max_drawdown_pct: 25.0,
                ..Default::default()
            },
        );
        let partial2 = report2
            .trades
            .iter()
            .find(|t| t.close_reason == "2R 减半保本")
            .unwrap_or_else(|| {
                panic!(
                    "should execute 2R partial breakeven on bar 58, trades={:?}",
                    report2.trades
                )
            });
        let sl_after_2r = report2
            .trades
            .iter()
            .find(|t| t.closed_at_ms > partial2.closed_at_ms && t.close_reason == "止损离场")
            .expect("should exit at trailing stop on bar 59");
        assert!(
            sl_after_2r.exit_price > partial2.entry_price + 1.0,
            "2R partial breakeven must not loosen AddPyramid trailing stop ({}) back down to entry ({})",
            sl_after_2r.exit_price,
            partial2.entry_price
        );
        assert!((ratchet_breakeven_stop(PositionSideLabel::Long, 126.0, 123.0) - 126.0).abs() < 1e-9);
        assert!((ratchet_breakeven_stop(PositionSideLabel::Short, 120.0, 123.0) - 120.0).abs() < 1e-9);
    }

    #[test]
    fn test_add_pyramid_zero_quantized_total_qty_never_divides_by_zero() {
        // Direct guard check: even if quantize_to_step floors fractional sum to 0.0, helper never divides by zero
        assert_eq!(
            compute_pyramid_fill_totals(100.0, 0.0, 105.0, 0.0, 1.0, 0),
            None
        );
        let (qty_fallback, entry_fallback) =
            compute_pyramid_fill_totals(100.0, 0.2, 110.0, 0.2, 1.0, 0)
                .expect("positive unquantized sum should fall back cleanly");
        assert!((qty_fallback - 0.4).abs() < 1e-9);
        assert!((entry_fallback - 105.0).abs() < 1e-9);

        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));
        bars.push(make_bar(56 * 900_000, 121.0, 127.8, 120.8, 127.6));
        bars.push(make_bar(57 * 900_000, 127.6, 136.2, 127.0, 136.0));

        // Coercing quantity_precision=0 with fractional step_size=0.0001 and zero min thresholds
        // must cleanly reject 0-qty orders in RiskGuard and never emit NaN/Inf in backtest.
        let degenerate_spec = SymbolTradeSpec {
            symbol: "SOLUSDT".into(),
            base_asset: "SOL".into(),
            quote_asset: "USDT".into(),
            price_precision: 2,
            quantity_precision: 0,
            tick_size: 0.01,
            step_size: 0.0001,
            min_qty: 0.0,
            min_notional: 0.0,
            ..Default::default()
        };
        let report = run_backtest_with_spec(
            "SOLUSDT",
            "15m",
            StrategyPreset::CompoundRollingExp,
            &bars,
            &StrategyRiskConfig {
                initial_capital_usdt: 100.0,
                risk_per_trade_pct: 1.0,
                max_leverage: 10,
                daily_max_drawdown_pct: 25.0,
                ..Default::default()
            },
            Some(&degenerate_spec),
        );
        assert!(report.final_equity_usdt.is_finite());
        assert!(report.total_return_pct.is_finite());
        for t in &report.trades {
            assert!(t.entry_price.is_finite(), "trade entry_price must stay finite: {t:?}");
            assert!(t.exit_price.is_finite(), "trade exit_price must stay finite: {t:?}");
            assert!(t.pnl_usdt.is_finite(), "trade pnl_usdt must stay finite: {t:?}");
        }
    }

    #[test]
    fn test_forced_end_close_updates_sharpe_and_unrounded_return_and_cash_clamp_invariant() {
        // 1. Small initial capital (10.0 USDT) with an open position settled at end of backtest:
        //    total_return_pct must reflect unrounded settled_equity, and bar_returns.last() must reflect exit friction.
        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Bar 55 breaks out and opens long (close 121.0); bar 56 closes flat at 121.0 and is settled at end
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));
        bars.push(make_bar(56 * 900_000, 121.0, 121.5, 120.5, 121.0));

        let spec = SymbolTradeSpec {
            symbol: "SOLUSDT".into(),
            base_asset: "SOL".into(),
            quote_asset: "USDT".into(),
            price_precision: 2,
            quantity_precision: 2,
            tick_size: 0.01,
            step_size: 0.01,
            min_qty: 0.01,
            min_notional: 5.0,
            ..Default::default()
        };
        let risk = StrategyRiskConfig {
            initial_capital_usdt: 10.0,
            risk_per_trade_pct: 5.0,
            max_leverage: 10,
            daily_max_drawdown_pct: 25.0,
            ..Default::default()
        };
        let report = run_backtest_with_spec(
            "SOLUSDT",
            "15m",
            StrategyPreset::TrendBreakout,
            &bars,
            &risk,
            Some(&spec),
        );
        assert!(!report.trades.is_empty(), "should have forced-closed trade");
        let settled_sum: f64 = report.trades.iter().map(|t| t.pnl_usdt).sum();
        let expected_unrounded_return_pct = (settled_sum / 10.0) * 100.0;
        let expected_rounded_ret = (expected_unrounded_return_pct * 100.0).round() / 100.0;
        assert!(
            (report.total_return_pct - expected_rounded_ret).abs() < 1e-6,
            "total_return_pct ({}) must be computed from unrounded settled_equity (expected {expected_rounded_ret})",
            report.total_return_pct
        );

        // With only 2 active bars (bar 55 return and bar 56 return), if bar 56 did NOT update bar_returns.last(),
        // bar 56 return would be ~0.0 (only 121.0 -> 121.0 unrealized) instead of negative exit friction.
        // Verify sharpe matches settled last bar return rather than pre-close mark-to-market return.
        assert!(
            report.sharpe_ratio < 0.0,
            "flat trade losing entry+exit fees/slippage must produce negative sharpe_ratio, got {}",
            report.sharpe_ratio
        );

        // 2. settle_backtest_trade cash clamp invariant
        let mut trades = Vec::new();
        let mut seq = 0;
        let initial = 50.0;
        let mut cash = 9.95; // 40 margin + 0.05 entry fee deducted
        settle_backtest_trade(
            &mut trades,
            &mut seq,
            &mut cash,
            "BTCUSDT",
            10,
            PositionSideLabel::Long,
            100.0,
            1.0,
            1.0,
            40.0,
            0.05,
            0.0,
            1_000,
            2_000,
            "穿仓",
            false,
            TAKER_FEE_RATE,
        );
        assert_eq!(cash, 0.0);
        assert!(
            ((cash - initial) - trades[0].pnl_usdt).abs() < 1e-6,
            "cash delta ({}) must equal recorded pnl_usdt ({})",
            cash - initial,
            trades[0].pnl_usdt
        );
    }

    #[test]
    fn test_backtest_breakeven_fee_buffer_sharpe_no_same_bar_reentry_and_gap_open() {
        // 1. 2R breakeven stop must cover round-trip fee + close slippage so net PnL >= 0
        let be_long = ratchet_breakeven_stop(PositionSideLabel::Long, 95.0, 100.0);
        assert!(be_long > 100.1, "Long BE stop must include fee/slip buffer, got {be_long}");
        let be_exit_long = apply_fill_slippage(be_long, false);
        let settle_long = compute_trade_settlement(
            PositionSideLabel::Long,
            100.0,
            be_exit_long,
            1.0,
            100.0 * TAKER_FEE_RATE,
        );
        assert!(
            settle_long.net_pnl_usdt >= 0.0,
            "2R breakeven stop-out must not record net loss: {}",
            settle_long.net_pnl_usdt
        );

        let be_short = ratchet_breakeven_stop(PositionSideLabel::Short, 105.0, 100.0);
        assert!(be_short < 99.9, "Short BE stop must include fee/slip buffer, got {be_short}");
        let be_exit_short = apply_fill_slippage(be_short, true);
        let settle_short = compute_trade_settlement(
            PositionSideLabel::Short,
            100.0,
            be_exit_short,
            1.0,
            100.0 * TAKER_FEE_RATE,
        );
        assert!(
            settle_short.net_pnl_usdt >= 0.0,
            "Short 2R breakeven stop-out must not record net loss: {}",
            settle_short.net_pnl_usdt
        );

        // 2. Same-bar exit + re-entry forbidden & gap open fills at bar.open
        let mut bars = Vec::new();
        for i in 0..55 {
            let trend = (i as f64) * 0.25;
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + trend + wave;
            bars.push(make_bar(i * 60_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Bar 55 breaks out and opens Long @ ~121.0 with stop around ~118.5
        bars.push(make_bar(55 * 60_000, 114.5, 121.5, 114.2, 121.0));
        // Bar 56 gaps open DOWN at 112.0 (well below stop!) then recovers above 20-bar high at 122.0!
        bars.push(make_bar(56 * 60_000, 112.0, 122.5, 111.5, 122.0));

        let rep = run_backtest(
            "BTCUSDT",
            "15m",
            StrategyPreset::TrendBreakout,
            &bars,
            &StrategyRiskConfig::default(),
        );
        assert_eq!(
            rep.trades.len(),
            1,
            "stopped-out position on bar 56 must NOT re-enter on bar 56: {:?}",
            rep.trades
        );
        assert!(
            rep.trades[0].exit_price <= 112.0,
            "gap open below stop must fill near bar.open (112.0), got {}",
            rep.trades[0].exit_price
        );
    }

    #[test]
    fn test_regime_adaptive_submode_and_cross_margin_and_funding_355() {
        // 1) compute_pyramid_fill_totals must return None when quantized delta <= 0
        assert_eq!(
            compute_pyramid_fill_totals(100.0, 1.0, 110.0, 0.2, 1.0, 0),
            None,
            "zero quantized add delta must return None instead of inflating entry price"
        );

        // 2) RegimeAdaptive: open in Trending -> next bar ExtremeVolatility (>4% ATR) above bb_mid
        //    must NOT falsely exit via MeanReversion "回归布林中轨止盈平仓"
        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 3_600_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Bar 55: breakout Long @ 121.0 (Trending)
        bars.push(make_bar(55 * 3_600_000, 114.5, 121.5, 114.2, 121.0));
        // Bar 56: wide high/low bar (>4% ATR -> ExtremeVolatility) staying safely above stop (~117) and above bb_mid (~110)
        bars.push(make_bar(56 * 3_600_000, 121.0, 124.0, 119.0, 121.5));
        let rep_ra = run_backtest(
            "BTCUSDT",
            "1h",
            StrategyPreset::RegimeAdaptive,
            &bars,
            &StrategyRiskConfig::default(),
        );
        assert!(
            !rep_ra.trades.iter().any(|t| t.close_reason.contains("回归布林中轨")),
            "RegimeAdaptive breakout Long must not immediately exit via MeanReversion bb_mid rule on regime flip: {:?}",
            rep_ra.trades
        );

        // 3) Cross-margin wide-stop altcoin (20x max_leverage, 1% risk, 1000U equity) must NOT phantom-liquidate before stop-loss
        let mut wide_bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 2 == 0 { -0.6 } else { 0.8 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            wide_bars.push(make_bar(i * 3_600_000, p, p + 6.0, p - 6.0, p));
        }
        // Breakout at 132.0 with ATR ~7.0 -> stop ~118.0 (-10.6%), whereas 20x isolated liq would be ~125.9 (-4.6%)
        wide_bars.push(make_bar(55 * 3_600_000, 116.0, 133.0, 115.5, 132.0));
        // Dip to 123.0 (below 20x isolated liq ~125.9, well above stop ~108.0) then hit stop at 106.0
        wide_bars.push(make_bar(56 * 3_600_000, 132.0, 132.5, 123.0, 124.0));
        wide_bars.push(make_bar(57 * 3_600_000, 124.0, 124.5, 106.0, 107.0));
        let wide_risk = StrategyRiskConfig {
            risk_per_trade_pct: 1.0,
            max_leverage: 20,
            daily_max_drawdown_pct: 25.0,
            initial_capital_usdt: 1_000.0,
            ..Default::default()
        };
        let rep_wide = run_backtest("SOLUSDT", "1h", StrategyPreset::TrendBreakout, &wide_bars, &wide_risk);
        assert_eq!(rep_wide.liquidation_count, 0, "cross-margin funded account must not phantom-liquidate before wide stop: {:?}", rep_wide.trades);
        assert!(
            rep_wide.trades.iter().any(|t| t.close_reason.contains("止损")),
            "expected stop-loss exit instead of liquidation: {:?}",
            rep_wide.trades
        );

        // 4) 8h UTC funding cost (00:00 / 08:00 / 16:00) is charged across multi-day TrendBreakout hold
        let mut fund_bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            fund_bars.push(make_bar(i * 3_600_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Bar 55 (55h UTC): opens Long, then holds 48 hours (6 funding boundaries) flat above entry/stop
        fund_bars.push(make_bar(55 * 3_600_000, 114.5, 121.5, 114.2, 121.0));
        for k in 56..104 {
            fund_bars.push(make_bar(k * 3_600_000, 121.0, 121.2, 120.8, 121.0));
        }
        let rep_fund = run_backtest(
            "BTCUSDT",
            "1h",
            StrategyPreset::TrendBreakout,
            &fund_bars,
            &StrategyRiskConfig::default(),
        );
        assert_eq!(rep_fund.trades.len(), 1);
        let t = &rep_fund.trades[0];
        let rt_trade_fee = (t.entry_price + t.exit_price) * t.qty * TAKER_FEE_RATE;
        assert!(
            t.fee_usdt > rt_trade_fee + 0.05,
            "multi-day hold must include 8h funding fees on top of round-trip taker fees ({} vs rt={})",
            t.fee_usdt,
            rt_trade_fee
        );
        let eq_delta = rep_fund.final_equity_usdt - rep_fund.initial_capital_usdt;
        assert!(
            (eq_delta - t.pnl_usdt).abs() <= 0.05,
            "equity delta ({eq_delta}) must reconcile with pnl_usdt ({})",
            t.pnl_usdt
        );
    }

    #[test]
    fn test_backtest_2r_same_bar_breakeven_recheck_and_short_funding_credit() {
        // 1) Long hits 2R on bar 56 then reverses below breakeven stop and closes below breakeven
        let mut bars_2r = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars_2r.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Bar 55: opens Long ~ 121.0 (initial stop ~ 117-118, 2R ~ 128-130, TP ~ 129-135)
        bars_2r.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));
        // Bar 56: opens slightly below entry (120.5), spikes high to 150.0 (hitting 2R & TP),
        // stays above initial_stop (low = 120.0), and closes at 120.2 (below breakeven stop ~ 121.2).
        bars_2r.push(make_bar(56 * 900_000, 120.5, 150.0, 120.0, 120.2));

        let rep_2r = run_backtest(
            "BTCUSDT",
            "15m",
            StrategyPreset::TrendBreakout,
            &bars_2r,
            &StrategyRiskConfig::default(),
        );
        assert_eq!(
            rep_2r.trades.len(),
            2,
            "2R partial + same-bar breakeven stop must close both halves on bar 56, got {:?}",
            rep_2r.trades
        );
        assert_eq!(rep_2r.trades[0].close_reason, "2R 减半保本");
        assert_eq!(
            rep_2r.trades[1].close_reason,
            "止损离场",
            "same-bar pullback below breakeven must exit via stop-loss, NOT take-profit"
        );
        // Breakeven stop fill must use ratcheted breakeven (>= entry_price), NOT bar.open (120.5)
        assert!(
            rep_2r.trades[1].pnl_usdt >= -0.05,
            "same-bar breakeven stop must not fill at bar.open below entry: {:?}",
            rep_2r.trades[1]
        );

        // 1b) Bullish breakout bar starting below breakeven (open 120.5, low 120.0 > initial_stop, high 131 >= 2R, close 130.5 > breakeven)
        //     must keep the remaining half open rather than false-stopping on the pre-2R lower wick!
        let mut bars_2r_keep = bars_2r[..56].to_vec();
        bars_2r_keep.push(make_bar(56 * 900_000, 120.5, 131.0, 120.0, 130.5));
        let rep_keep = run_backtest(
            "BTCUSDT",
            "15m",
            StrategyPreset::TrendBreakout,
            &bars_2r_keep,
            &StrategyRiskConfig::default(),
        );
        assert_eq!(rep_keep.trades.len(), 2, "expected 2R partial + end-of-backtest settle");
        assert_eq!(rep_keep.trades[0].close_reason, "2R 减半保本");
        assert_eq!(
            rep_keep.trades[1].close_reason,
            "回测期末结算",
            "bullish breakout bar closing above breakeven must not false-stop on lower wick: {:?}",
            rep_keep.trades
        );

        // 1c) Gap open >= target_2r (140.0) followed by pullback below breakeven (low=120.0) while closing at 125.0
        //     must STILL trigger breakeven stop because 2R armed at bar open!
        let mut bars_2r_gap = bars_2r[..56].to_vec();
        bars_2r_gap.push(make_bar(56 * 900_000, 140.0, 142.0, 120.0, 125.0));
        let rep_gap = run_backtest(
            "BTCUSDT",
            "15m",
            StrategyPreset::TrendBreakout,
            &bars_2r_gap,
            &StrategyRiskConfig::default(),
        );
        assert_eq!(rep_gap.trades.len(), 2);
        assert_eq!(rep_gap.trades[0].close_reason, "2R 减半保本");
        assert_eq!(
            rep_gap.trades[1].close_reason,
            "止损离场",
            "gap open >= 2R then dipping below breakeven must stop out even if close > breakeven: {:?}",
            rep_gap.trades
        );

        // 2) Short position held across 8h UTC funding windows receives funding credit (not charge!)
        let mut short_bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { 0.7 } else { -0.35 };
            let p = 200.0 - (i as f64) * 0.25 + wave;
            short_bars.push(make_bar(i * 3_600_000, p + 0.3, p + 0.6, p - 0.6, p));
        }
        // Bar 55: breakdown Short ~ 179.0
        short_bars.push(make_bar(55 * 3_600_000, 185.5, 185.8, 178.5, 179.0));
        // Hold flat for 48 hours (6 funding windows) above TP / below stop
        for k in 56..104 {
            short_bars.push(make_bar(k * 3_600_000, 179.0, 179.2, 178.8, 179.0));
        }
        let rep_short = run_backtest(
            "BTCUSDT",
            "1h",
            StrategyPreset::TrendBreakout,
            &short_bars,
            &StrategyRiskConfig::default(),
        );
        assert_eq!(rep_short.trades.len(), 1);
        let st = &rep_short.trades[0];
        assert_eq!(st.side, PositionSideLabel::Short);
        let round_trip_taker = (st.entry_price + st.exit_price) * st.qty * TAKER_FEE_RATE;
        // Short earns 6 * 8h * 0.01% = +0.06% notional funding; round-trip taker + slippage is ~0.13%,
        // so net loss must be strictly smaller than round-trip taker+slippage without funding deduction!
        let gross_pnl = (st.entry_price - st.exit_price) * st.qty;
        assert!(
            st.pnl_usdt > gross_pnl - round_trip_taker + 0.05,
            "Short must earn positive 8h funding credit (pnl={}, gross={}, rt_fee={})",
            st.pnl_usdt,
            gross_pnl,
            round_trip_taker
        );
        let eq_delta = rep_short.final_equity_usdt - rep_short.initial_capital_usdt;
        assert!(
            (eq_delta - st.pnl_usdt).abs() <= 0.05,
            "Short equity delta ({eq_delta}) must reconcile with pnl_usdt ({})",
            st.pnl_usdt
        );
    }

    #[test]
    fn test_issue_485_backtest_small_2r_breakeven_funding_boundary_and_nan_end() {
        // 1) Small position (< 2 * min_qty) hitting 2R must still ratchet breakeven stop & mark partial_taken
        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Bar 55: opens Long near 121.0
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));
        // Bar 56: spikes to 2R (~129.5) without hitting TP (~133)
        bars.push(make_bar(56 * 900_000, 121.0, 130.0, 120.8, 129.0));
        // Bar 57: pulls back below entry (119.5), above initial_stop (~117) -> must hit ratcheted breakeven stop!
        bars.push(make_bar(57 * 900_000, 129.0, 129.2, 119.5, 120.0));
        let coarse_spec = SymbolTradeSpec {
            symbol: "SMALLUSDT".into(),
            base_asset: "SMALL".into(),
            quote_asset: "USDT".into(),
            tick_size: 0.01,
            step_size: 0.1,
            min_qty: 0.5, // so a ~0.8 qty position has qty < 2 * min_qty (cannot split into two >= 0.5 halves)
            min_notional: 5.0,
            price_precision: 2,
            quantity_precision: 1,
            ..Default::default()
        };
        let small_risk = StrategyRiskConfig {
            initial_capital_usdt: 200.0,
            risk_per_trade_pct: 2.0,
            max_leverage: 10,
            daily_max_drawdown_pct: 25.0,
            ..Default::default()
        };
        let rep_small = run_backtest_with_spec(
            "SMALLUSDT",
            "15m",
            StrategyPreset::TrendBreakout,
            &bars,
            &small_risk,
            Some(&coarse_spec),
        );
        assert_eq!(rep_small.trades.len(), 1, "single unsplit position: {:?}", rep_small.trades);
        assert_eq!(
            rep_small.trades[0].close_reason, "止损离场",
            "small position after 2R must exit at breakeven stop on bar 57 pullback: {:?}",
            rep_small.trades[0]
        );
        assert!(
            rep_small.trades[0].pnl_usdt >= -0.05,
            "small position breakeven stop must protect profit >= 0, got {:?}",
            rep_small.trades[0]
        );

        // 2) Exact-hour close_time_ms ([07:00, 08:00] with close_time_ms = 28_800_000) stopping out inside bar must NOT prepay 08:00 funding
        let mut exact_bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            let open_ms = (i as i64) * 3_600_000;
            exact_bars.push(KlineBar {
                open_time_ms: open_ms,
                close_time_ms: open_ms + 3_600_000,
                open: p - 0.3,
                high: p + 0.6,
                low: p - 0.6,
                close: p,
                volume: 1000.0,
                quote_volume: 1000.0 * p,
                is_closed: true,
            });
        }
        let shift = 21_600_000 - 54 * 3_600_000;
        for b in &mut exact_bars {
            b.open_time_ms += shift;
            b.close_time_ms += shift;
        }
        exact_bars[54] = KlineBar {
            open_time_ms: 21_600_000,
            close_time_ms: 25_200_000,
            open: 114.5,
            high: 121.5,
            low: 114.2,
            close: 121.0,
            volume: 1000.0,
            quote_volume: 121_000.0,
            is_closed: true,
        };
        exact_bars.push(KlineBar {
            open_time_ms: 25_200_000,
            close_time_ms: 28_800_000,
            open: 121.0,
            high: 121.2,
            low: 100.0,
            close: 105.0,
            volume: 1000.0,
            quote_volume: 105_000.0,
            is_closed: true,
        });
        let rep_exact = run_backtest(
            "BTCUSDT",
            "1h",
            StrategyPreset::TrendBreakout,
            &exact_bars,
            &StrategyRiskConfig {
                daily_max_drawdown_pct: 25.0,
                ..Default::default()
            },
        );
        assert_eq!(rep_exact.trades.len(), 1);
        let et = &rep_exact.trades[0];
        let expected_rt_fee = (et.entry_price + et.exit_price) * et.qty * TAKER_FEE_RATE;
        assert!(
            (et.fee_usdt - expected_rt_fee).abs() < 1e-6,
            "trade stopped out inside [07:00, 08:00] must NOT prepay 08:00 funding fee (fee={}, rt_fee={})",
            et.fee_usdt,
            expected_rt_fee
        );

        // 3) Non-finite final bar close must NOT poison report with NaN
        let mut nan_bars = bars[..56].to_vec();
        nan_bars.push(KlineBar {
            open_time_ms: 56 * 900_000,
            close_time_ms: 57 * 900_000 - 1,
            open: 121.0,
            high: 121.5,
            low: 120.5,
            close: f64::NAN,
            volume: 1000.0,
            quote_volume: 0.0,
            is_closed: true,
        });
        let rep_nan = run_backtest(
            "BTCUSDT",
            "15m",
            StrategyPreset::TrendBreakout,
            &nan_bars,
            &StrategyRiskConfig::default(),
        );
        assert!(rep_nan.final_equity_usdt.is_finite(), "final_equity must stay finite, got {}", rep_nan.final_equity_usdt);
        assert!(rep_nan.total_return_pct.is_finite());
        for t in &rep_nan.trades {
            assert!(t.pnl_usdt.is_finite() && t.exit_price.is_finite(), "trade must stay finite: {t:?}");
        }

        // 4) ratchet_breakeven_stop_with_funding covers accumulated positive funding so breakeven exit >= 0
        let be_long_fund = ratchet_breakeven_stop_with_funding(
            PositionSideLabel::Long,
            95.0,
            100.0,
            2.0,
            1.5, // +0.75 USDT/unit funding cost
            Some(110.0),
        );
        let settle_fund = compute_trade_settlement_with_funding(
            PositionSideLabel::Long,
            100.0,
            apply_fill_slippage(be_long_fund, false),
            2.0,
            100.0 * 2.0 * TAKER_FEE_RATE,
            1.5,
        );
        assert!(
            settle_fund.net_pnl_usdt >= 0.0,
            "ratchet_breakeven_stop_with_funding must cover funding + fees + slippage, got {}",
            settle_fund.net_pnl_usdt
        );

        // 5) compute_pyramid_fill_totals preserves 0.1 + 0.7 = 0.8 and is_valid_pyramid_add enforces min_qty & min_notional
        let (tot_qty, next_ep) = compute_pyramid_fill_totals(100.0, 0.1, 110.0, 0.7, 0.1, 1)
            .expect("0.1 + 0.7 must not drop step");
        assert!((tot_qty - 0.8).abs() < 1e-9, "got {tot_qty}");
        assert!((next_ep - ((100.0 * 0.1 + 110.0 * 0.7) / 0.8)).abs() < 1e-9);
        assert!(!is_valid_pyramid_add(0.04, 100.0, &coarse_spec)); // < min_qty 0.5 and < min_notional 5.0
        assert!(is_valid_pyramid_add(0.5, 100.0, &coarse_spec));
    }

    #[test]
    fn test_issue_556_backtest_roe_stability_under_eroded_margin() {
        let mut trades = Vec::new();
        let mut seq = 0_usize;
        let mut cash = 50.0;
        // Simulate 10x BTC Long (nominal initial margin = (50_000 * 0.02)/10 = 100 USDT)
        // whose margin_released was eroded by funding down to 0.001 USDT.
        settle_backtest_trade(
            &mut trades,
            &mut seq,
            &mut cash,
            "BTCUSDT",
            10,
            PositionSideLabel::Long,
            50_000.0,
            49_000.0,
            0.02,
            0.001,
            0.5,
            99.999,
            0,
            10_000,
            "止损离场",
            false,
            TAKER_FEE_RATE,
        );
        assert_eq!(trades.len(), 1);
        assert!(
            trades[0].pnl_pct.abs() < 500.0,
            "backtest pnl_pct must NOT explode when margin_released is eroded by funding, got {}",
            trades[0].pnl_pct
        );

        // Liquidation path must also include effective clearance_fee in fee_usdt and stabilize ROE%
        let mut liq_trades = Vec::new();
        let mut liq_seq = 0_usize;
        let mut liq_cash = 916.4;
        settle_backtest_trade(
            &mut liq_trades,
            &mut liq_seq,
            &mut liq_cash,
            "BTCUSDT",
            10,
            PositionSideLabel::Long,
            50_000.0,
            41_000.0,
            0.1,
            0.001,
            2.5,
            499.999,
            0,
            20_000,
            "强平",
            true,
            TAKER_FEE_RATE,
        );
        let lt = &liq_trades[0];
        let expected_clearance_fee = 41_000.0 * 0.1 * 0.004; // 16.4
        assert!(
            (lt.fee_usdt - (2.5 + 499.999 + expected_clearance_fee)).abs() < 1e-6,
            "backtest liquidation fee_usdt ({}) must include clearance_fee ({expected_clearance_fee})",
            lt.fee_usdt
        );
        assert!(
            lt.pnl_pct.abs() < 500.0,
            "backtest liquidation pnl_pct must NOT explode when margin_released is eroded, got {}",
            lt.pnl_pct
        );
    }

    #[test]
    fn test_issue_604_capped_2r_breakeven_does_not_self_trigger_on_exact_trigger_tick() {
        let entry = 100.0;
        let narrow_stop = 99.95; // r_dist = 0.05 <= 0.000655 * 100 -> raw_floor > target_2r
        let t2r = compute_2r_target(PositionSideLabel::Long, entry, narrow_stop); // 100.10
        let new_stop = ratchet_breakeven_stop_with_funding(
            PositionSideLabel::Long,
            narrow_stop,
            entry,
            1.0,
            0.0,
            Some(t2r),
        );
        assert!((new_stop - t2r).abs() < 1e-12, "new_stop ({new_stop}) should be capped at t2r ({t2r})");

        // Real-time tick right at target_2r must NOT self-trigger same-tick SL
        assert!(
            !did_breakeven_ratchet_stop_trigger_same_bar(
                PositionSideLabel::Long,
                new_stop,
                t2r,
                None,
                t2r,
                t2r,
                None,
            ),
            "Long realtime tick == target_2r == new_stop must not self-trigger SL"
        );
        // K-line bar opening below target_2r and closing right at peak target_2r must NOT self-trigger
        assert!(
            !did_breakeven_ratchet_stop_trigger_same_bar(
                PositionSideLabel::Long,
                new_stop,
                t2r,
                Some(entry),
                entry - 0.01,
                t2r,
                Some(t2r),
            ),
            "Long K-line closing at peak target_2r must not self-trigger SL"
        );
        // K-line bar closing strictly below capped new_stop MUST trigger SL
        assert!(
            did_breakeven_ratchet_stop_trigger_same_bar(
                PositionSideLabel::Long,
                new_stop,
                t2r,
                Some(entry),
                new_stop - 0.02,
                t2r + 0.02,
                Some(new_stop - 0.01),
            ),
            "Long K-line closing strictly below capped new_stop must trigger SL"
        );

        // Short side symmetric check
        let short_stop = 100.05;
        let short_t2r = compute_2r_target(PositionSideLabel::Short, entry, short_stop); // 99.90
        let short_new_stop = ratchet_breakeven_stop_with_funding(
            PositionSideLabel::Short,
            short_stop,
            entry,
            1.0,
            0.0,
            Some(short_t2r),
        );
        assert!((short_new_stop - short_t2r).abs() < 1e-12);
        assert!(
            !did_breakeven_ratchet_stop_trigger_same_bar(
                PositionSideLabel::Short,
                short_new_stop,
                short_t2r,
                None,
                short_t2r,
                short_t2r,
                None,
            ),
            "Short realtime tick == target_2r == new_stop must not self-trigger SL"
        );
        assert!(
            !did_breakeven_ratchet_stop_trigger_same_bar(
                PositionSideLabel::Short,
                short_new_stop,
                short_t2r,
                Some(entry),
                short_t2r,
                entry + 0.01,
                Some(short_t2r),
            ),
            "Short K-line closing at trough target_2r must not self-trigger SL"
        );
        assert!(
            did_breakeven_ratchet_stop_trigger_same_bar(
                PositionSideLabel::Short,
                short_new_stop,
                short_t2r,
                Some(entry),
                short_t2r - 0.02,
                short_new_stop + 0.02,
                Some(short_new_stop + 0.01),
            ),
            "Short K-line closing strictly above capped new_stop must trigger SL"
        );

        // K-line bar opening right at target_2r and rallying (never crossing below new_stop) must NOT self-trigger
        assert!(
            !did_breakeven_ratchet_stop_trigger_same_bar(
                PositionSideLabel::Long,
                new_stop,
                t2r,
                Some(t2r),
                t2r,
                t2r + 0.05,
                Some(t2r + 0.04),
            ),
            "Long K-line opening at target_2r and rallying must not self-trigger SL"
        );
        // K-line bar opening inside [target_2r - tol, target_2r) and closing at target_2r must NOT self-trigger
        let just_below_t2r = t2r - t2r * 0.5e-12;
        assert!(
            !did_breakeven_ratchet_stop_trigger_same_bar(
                PositionSideLabel::Long,
                new_stop,
                t2r,
                Some(just_below_t2r),
                just_below_t2r,
                t2r,
                Some(t2r),
            ),
            "Long K-line opening just below target_2r and closing at target_2r must not self-trigger SL"
        );
        // Micro-price short breakeven stop must stay strictly below entry (not clamped to 1e-8)
        let micro_entry = 1e-9;
        let micro_short_be = ratchet_breakeven_stop_with_funding(
            PositionSideLabel::Short,
            micro_entry * 1.05,
            micro_entry,
            1e9,
            0.0,
            None,
        );
        assert!(
            micro_short_be > 0.0 && micro_short_be < micro_entry,
            "micro-price short BE stop ({micro_short_be}) must stay < entry ({micro_entry})"
        );
    }

    #[test]
    fn test_liquidity_sweep_backtest_records_trades_and_sharpe_below_52_bars() {
        let mut bars = Vec::new();
        for i in 0..21 {
            let base = 100.0 + ((i % 4) as f64 - 1.5) * 0.4;
            let mut b = make_bar(i * 900_000, base, base + 1.0, 98.5, base + 0.1);
            b.volume = 100.0;
            bars.push(b);
        }
        let mut sweep_low = make_bar(21 * 900_000, 98.8, 99.6, 97.2, 99.3);
        sweep_low.volume = 180.0;
        bars.push(sweep_low);
        for i in 22..32 {
            let p = 99.5 + ((i - 22) as f64) * 0.8;
            let mut b = make_bar(i * 900_000, p - 0.3, p + 0.5, p - 0.4, p);
            b.volume = 110.0;
            bars.push(b);
        }

        let risk = StrategyRiskConfig::default();
        let rep = run_backtest("NEWUSDT", "15m", StrategyPreset::LiquiditySweepStructure, &bars, &risk);
        assert!(rep.total_trades >= 1, "expected >= 1 trade in 32-bar LiquiditySweep backtest");
        assert!(
            rep.sharpe_ratio.is_finite() && rep.sharpe_ratio != 0.0,
            "expected non-zero sharpe_ratio from bars 21..31, got {}",
            rep.sharpe_ratio
        );
    }

    #[test]
    fn test_issue_603_walk_forward_oos_and_cost_stress_multiplier() {
        // Build 140 bars: first 70% steady uptrend (IS profitable), last 30% whipsaw downtrend (OOS negative)
        let mut bars = Vec::new();
        for i in 0..98 {
            let wave = if i % 4 == 0 { -0.6 } else { 0.45 };
            let p = 100.0 + (i as f64) * 0.4 + wave;
            let mut b = make_bar(i * 900_000, p - 0.25, p + 0.65, p - 0.55, p);
            b.volume = 120.0;
            bars.push(b);
        }
        for i in 98..140 {
            let shock = if i % 2 == 0 { -2.4 } else { 1.1 };
            let p = (139.0 - ((i - 98) as f64) * 0.7 + shock).max(60.0);
            let mut b = make_bar(i * 900_000, p + 0.5, p + 1.8, p - 2.0, p);
            b.volume = 150.0;
            bars.push(b);
        }

        let risk = StrategyRiskConfig::default();
        let rep_1x = run_backtest_with_options(
            "SOLUSDT",
            "15m",
            StrategyPreset::TrendBreakout,
            &bars,
            &risk,
            None,
            None,
            BacktestOptions {
                cost_multiplier: 1.0,
                walk_forward: true,
            },
        );
        let rep_3x = run_backtest_with_options(
            "SOLUSDT",
            "15m",
            StrategyPreset::TrendBreakout,
            &bars,
            &risk,
            None,
            None,
            BacktestOptions {
                cost_multiplier: 3.0,
                walk_forward: true,
            },
        );

        assert!((rep_1x.cost_multiplier - 1.0).abs() < 1e-6);
        assert!((rep_3x.cost_multiplier - 3.0).abs() < 1e-6);
        assert!(rep_1x.total_trades >= 1);
        let fee_1x: f64 = rep_1x.trades.iter().map(|t| t.fee_usdt).sum();
        let fee_3x: f64 = rep_3x.trades.iter().map(|t| t.fee_usdt).sum();
        assert!(fee_3x > fee_1x, "3x stress cost must increase total fees: 1x={fee_1x}, 3x={fee_3x}");
        assert!(
            rep_3x.final_equity_usdt <= rep_1x.final_equity_usdt,
            "3x stress cost must reduce or equal final equity: 1x={}, 3x={}",
            rep_1x.final_equity_usdt,
            rep_3x.final_equity_usdt
        );

        let wf = rep_1x.walk_forward.expect("walk_forward must be populated for >= 100 bars");
        assert_eq!(wf.in_sample.bar_count, 98);
        assert_eq!(wf.out_of_sample.bar_count, 42);
        assert!(rep_1x.attribution.is_some());
    }
}
