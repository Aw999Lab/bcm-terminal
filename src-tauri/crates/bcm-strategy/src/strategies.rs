use crate::indicators::{
    adx_at, adx_series, atr_series, bollinger_at, donchian_prev, ema_series, rsi_series,
};
use crate::risk::{EventCatalystBias, EventCatalystConfig, RiskGuard, StrategyPreset};
use bcm_core::{deserialize_unit_enum_with_fallback, KlineBar, PositionSideLabel};
use serde::{Deserialize, Serialize};
#[cfg(feature = "ts-export")]
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum MarketRegime {
    Trending,
    Ranging,
    ExtremeVolatility,
    Warmup,
}

impl<'de> Deserialize<'de> for MarketRegime {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_unit_enum_with_fallback(
            deserializer,
            &[
                ("Trending", Self::Trending),
                ("Ranging", Self::Ranging),
                ("ExtremeVolatility", Self::ExtremeVolatility),
                ("Warmup", Self::Warmup),
            ],
            Self::Ranging,
            "MarketRegime",
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignalAction {
    Hold,
    OpenLong,
    OpenShort,
    AddPyramid,
    CloseAll,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StrategySignal {
    pub action: SignalAction,
    pub stop_price: Option<f64>,
    pub take_profit_price: Option<f64>,
    pub regime: MarketRegime,
    pub reason: String,
    pub sub_mode: Option<StrategyPreset>,
}

fn hold(regime: MarketRegime, reason: impl Into<String>) -> StrategySignal {
    StrategySignal {
        action: SignalAction::Hold,
        stop_price: None,
        take_profit_price: None,
        regime,
        reason: reason.into(),
        sub_mode: None,
    }
}

/// Evaluates the strategy on closed history ending at `end_idx` (inclusive).
/// Note: defaults `entry_sub_mode` to `None`; callers tracking `RegimeAdaptive` positions should use
/// [`evaluate_signal_at_with_mode`] so entry sub-mode exits remain locked.
pub fn evaluate_signal_at(
    preset: StrategyPreset,
    bars: &[KlineBar],
    end_idx: usize,
    open_side: Option<PositionSideLabel>,
    unrealized_r: f64,
    pyramid_count: u32,
) -> StrategySignal {
    evaluate_signal_at_with_event(
        preset,
        bars,
        end_idx,
        open_side,
        unrealized_r,
        pyramid_count,
        None,
    )
}

/// Precomputed O(N) indicator series for deterministic single-pass backtest evaluation.
#[derive(Debug, Clone)]
pub struct PrecomputedIndicators {
    pub ema20: Vec<Option<f64>>,
    pub ema50: Vec<Option<f64>>,
    pub atr14: Vec<Option<f64>>,
    pub rsi14: Vec<Option<f64>>,
    pub adx14: Vec<Option<f64>>,
}

impl PrecomputedIndicators {
    pub fn new(bars: &[KlineBar]) -> Self {
        let closes: Vec<f64> = bars.iter().map(|b| b.close).collect();
        Self {
            ema20: ema_series(&closes, 20),
            ema50: ema_series(&closes, 50),
            atr14: atr_series(bars, 14),
            rsi14: rsi_series(bars, 14),
            adx14: adx_series(bars, 14),
        }
    }
}

fn clamp_long_stop(close: f64, raw_stop: f64) -> f64 {
    let floor = close * 0.05;
    let clamped = if raw_stop.is_finite() {
        raw_stop.max(floor)
    } else {
        close * 0.99
    };
    if RiskGuard::validate_stop_loss(PositionSideLabel::Long, close, clamped).is_ok() {
        clamped
    } else {
        close * 0.99
    }
}

fn clamp_short_stop(close: f64, raw_stop: f64) -> f64 {
    let ceil = close * 10.0;
    let clamped = if raw_stop.is_finite() {
        raw_stop.min(ceil)
    } else {
        close * 1.01
    };
    if RiskGuard::validate_stop_loss(PositionSideLabel::Short, close, clamped).is_ok() {
        clamped
    } else {
        close * 1.01
    }
}

fn clamp_short_take_profit(close: f64, raw_tp: f64) -> f64 {
    let floor = close * 0.05;
    let clamped = if raw_tp.is_finite() {
        raw_tp.max(floor)
    } else {
        close * 0.99
    };
    if RiskGuard::validate_take_profit(PositionSideLabel::Short, close, clamped).is_ok() {
        clamped
    } else {
        close * 0.99
    }
}

/// Evaluates the strategy with optional event-driven catalyst & macro pause context.
/// Note: defaults `entry_sub_mode` to `None`; use [`evaluate_signal_at_with_mode`] when managing an open position.
pub fn evaluate_signal_at_with_event(
    preset: StrategyPreset,
    bars: &[KlineBar],
    end_idx: usize,
    open_side: Option<PositionSideLabel>,
    unrealized_r: f64,
    pyramid_count: u32,
    event_cfg: Option<&EventCatalystConfig>,
) -> StrategySignal {
    evaluate_signal_at_with_mode(
        preset,
        bars,
        end_idx,
        open_side,
        None,
        unrealized_r,
        pyramid_count,
        event_cfg,
    )
}

/// Evaluates the strategy while honoring the position's entry sub-mode (e.g. RegimeAdaptive).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_signal_at_with_mode(
    preset: StrategyPreset,
    bars: &[KlineBar],
    end_idx: usize,
    open_side: Option<PositionSideLabel>,
    entry_sub_mode: Option<StrategyPreset>,
    unrealized_r: f64,
    pyramid_count: u32,
    event_cfg: Option<&EventCatalystConfig>,
) -> StrategySignal {
    let min_warmup = if preset == StrategyPreset::LiquiditySweepStructure {
        21
    } else {
        52
    };
    if bars.is_empty() || end_idx >= bars.len() || end_idx < min_warmup {
        return hold(MarketRegime::Warmup, "K线样本不足，等待预热");
    }

    let prefix = &bars[..=end_idx];
    let atr_vec = atr_series(prefix, 14);
    let Some(atr) = atr_vec[end_idx] else {
        return hold(MarketRegime::Warmup, "指标计算预热中");
    };
    let (ema20, ema50, rsi) = if preset == StrategyPreset::LiquiditySweepStructure {
        let px = bars[end_idx].close;
        (px, px, 50.0)
    } else {
        let closes: Vec<f64> = prefix.iter().map(|b| b.close).collect();
        let ema20_vec = ema_series(&closes, 20);
        let ema50_vec = ema_series(&closes, 50);
        let rsi_vec = rsi_series(prefix, 14);
        let (Some(e20), Some(e50), Some(r)) = (
            ema20_vec[end_idx],
            ema50_vec[end_idx],
            rsi_vec[end_idx],
        ) else {
            return hold(MarketRegime::Warmup, "指标计算预热中");
        };
        (e20, e50, r)
    };
    let adx = adx_at(prefix, end_idx, 14)
        .filter(|v| v.is_finite())
        .unwrap_or(20.0);

    evaluate_signal_from_values(
        preset,
        bars,
        end_idx,
        open_side,
        entry_sub_mode,
        unrealized_r,
        pyramid_count,
        event_cfg,
        ema20,
        ema50,
        atr,
        rsi,
        adx,
    )
}

/// Evaluates the strategy at `end_idx` using O(N) precomputed indicator series (zero per-bar prefix allocations).
/// Note: defaults `entry_sub_mode` to `None`; use [`evaluate_signal_with_indicators_and_mode`] when managing an open position.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_signal_with_indicators(
    preset: StrategyPreset,
    bars: &[KlineBar],
    end_idx: usize,
    indicators: &PrecomputedIndicators,
    open_side: Option<PositionSideLabel>,
    unrealized_r: f64,
    pyramid_count: u32,
    event_cfg: Option<&EventCatalystConfig>,
) -> StrategySignal {
    evaluate_signal_with_indicators_and_mode(
        preset,
        bars,
        end_idx,
        indicators,
        open_side,
        None,
        unrealized_r,
        pyramid_count,
        event_cfg,
    )
}

/// Evaluates the strategy with precomputed indicators while honoring the position's entry sub-mode.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_signal_with_indicators_and_mode(
    preset: StrategyPreset,
    bars: &[KlineBar],
    end_idx: usize,
    indicators: &PrecomputedIndicators,
    open_side: Option<PositionSideLabel>,
    entry_sub_mode: Option<StrategyPreset>,
    unrealized_r: f64,
    pyramid_count: u32,
    event_cfg: Option<&EventCatalystConfig>,
) -> StrategySignal {
    let min_warmup = if preset == StrategyPreset::LiquiditySweepStructure {
        21
    } else {
        52
    };
    if bars.is_empty() || end_idx >= bars.len() || end_idx < min_warmup {
        return hold(MarketRegime::Warmup, "K线样本不足，等待预热");
    }
    let Some(atr) = indicators.atr14.get(end_idx).copied().flatten() else {
        return hold(MarketRegime::Warmup, "指标计算预热中");
    };
    let (ema20, ema50, rsi) = if preset == StrategyPreset::LiquiditySweepStructure {
        let px = bars[end_idx].close;
        (px, px, 50.0)
    } else {
        let (Some(e20), Some(e50), Some(r)) = (
            indicators.ema20.get(end_idx).copied().flatten(),
            indicators.ema50.get(end_idx).copied().flatten(),
            indicators.rsi14.get(end_idx).copied().flatten(),
        ) else {
            return hold(MarketRegime::Warmup, "指标计算预热中");
        };
        (e20, e50, r)
    };
    let adx = indicators
        .adx14
        .get(end_idx)
        .copied()
        .flatten()
        .filter(|v| v.is_finite())
        .unwrap_or(20.0);

    evaluate_signal_from_values(
        preset,
        bars,
        end_idx,
        open_side,
        entry_sub_mode,
        unrealized_r,
        pyramid_count,
        event_cfg,
        ema20,
        ema50,
        atr,
        rsi,
        adx,
    )
}

#[allow(clippy::too_many_arguments)]
fn evaluate_signal_from_values(
    preset: StrategyPreset,
    bars: &[KlineBar],
    end_idx: usize,
    open_side: Option<PositionSideLabel>,
    entry_sub_mode: Option<StrategyPreset>,
    unrealized_r: f64,
    pyramid_count: u32,
    event_cfg: Option<&EventCatalystConfig>,
    ema20: f64,
    ema50: f64,
    atr: f64,
    rsi: f64,
    adx: f64,
) -> StrategySignal {
    let bar = &bars[end_idx];
    let prev_bar = &bars[end_idx - 1];
    let bar_ok = bar.open.is_finite()
        && bar.high.is_finite()
        && bar.low.is_finite()
        && bar.close.is_finite()
        && bar.close > 0.0
        && prev_bar.open.is_finite()
        && prev_bar.high.is_finite()
        && prev_bar.low.is_finite()
        && prev_bar.close.is_finite()
        && prev_bar.close > 0.0;
    if !bar_ok
        || !ema20.is_finite()
        || !ema50.is_finite()
        || !atr.is_finite()
        || atr <= 0.0
        || !rsi.is_finite()
    {
        return hold(MarketRegime::Warmup, "行情或指标数据异常/零波动，暂停信号");
    }
    let atr_pct = (atr / bar.close) * 100.0;

    let regime = if atr_pct > 4.0 {
        MarketRegime::ExtremeVolatility
    } else if adx >= 22.0 {
        MarketRegime::Trending
    } else {
        MarketRegime::Ranging
    };

    // Guardrail: avoid opening fresh positions during chaotic volatility spikes except experimental rolling
    if open_side.is_none()
        && matches!(preset, StrategyPreset::RegimeAdaptive)
        && regime == MarketRegime::ExtremeVolatility
    {
        return hold(regime, format!("波动率过高 (ATR {atr_pct:.2}% > 4%)，回避插针"));
    }

    let active_mode = match preset {
        StrategyPreset::RegimeAdaptive => {
            if open_side.is_some() {
                match entry_sub_mode {
                    Some(m @ (StrategyPreset::TrendBreakout | StrategyPreset::MeanReversion)) => m,
                    _ => {
                        if regime == MarketRegime::Trending {
                            StrategyPreset::TrendBreakout
                        } else {
                            StrategyPreset::MeanReversion
                        }
                    }
                }
            } else if regime == MarketRegime::Trending {
                StrategyPreset::TrendBreakout
            } else {
                StrategyPreset::MeanReversion
            }
        }
        other => other,
    };

    match active_mode {
        StrategyPreset::TrendBreakout | StrategyPreset::CompoundRollingExp => {
            let is_rolling = active_mode == StrategyPreset::CompoundRollingExp;
            if let Some(side) = open_side {
                if is_rolling && unrealized_r >= 1.5 && pyramid_count < 2 {
                    let trend_ok = match side {
                        PositionSideLabel::Long => bar.close > ema20 && ema20 > ema50,
                        PositionSideLabel::Short => bar.close < ema20 && ema20 < ema50,
                    };
                    if trend_ok {
                        let new_stop = match side {
                            PositionSideLabel::Long => {
                                clamp_long_stop(bar.close, (bar.close - 1.5 * atr).max(ema20 * 0.995))
                            }
                            PositionSideLabel::Short => {
                                clamp_short_stop(bar.close, (bar.close + 1.5 * atr).min(ema20 * 1.005))
                            }
                        };
                        return StrategySignal {
                            action: SignalAction::AddPyramid,
                            stop_price: Some(new_stop),
                            take_profit_price: None,
                            regime,
                            reason: format!("浮盈 +{unrealized_r:.2}R 顺势滚仓加码并上移保护"),
                            sub_mode: Some(active_mode),
                        };
                    }
                }
                let trend_broken = match side {
                    PositionSideLabel::Long => bar.close < ema20 && ema20 < ema50,
                    PositionSideLabel::Short => bar.close > ema20 && ema20 > ema50,
                };
                if trend_broken {
                    return StrategySignal {
                        action: SignalAction::CloseAll,
                        stop_price: None,
                        take_profit_price: None,
                        regime,
                        reason: "趋势均线拐头破坏，主动离场".into(),
                        sub_mode: Some(active_mode),
                    };
                }
                return hold(regime, "顺势持仓跟踪中");
            }

            let Some((prev_low, prev_high)) = donchian_prev(&bars[..=end_idx], end_idx, 20) else {
                return hold(regime, "唐奇安通道样本不足");
            };

            if ema20 > ema50 && bar.close > prev_high && rsi < 82.0 {
                let stop = clamp_long_stop(bar.close, bar.close - 2.0 * atr);
                let eff_risk = (bar.close - stop).max(0.0);
                // Keep fixed take-profit (~3R) strictly beyond 2R partial-breakeven (even after 0.03% entry slippage or ULP stop fallback)
                let tp_dist = (6.0 * atr)
                    .max(3.0 * eff_risk)
                    .max(2.0 * eff_risk + bar.close * 0.0015);
                let tp = bar.close + tp_dist;
                return StrategySignal {
                    action: SignalAction::OpenLong,
                    stop_price: Some(stop),
                    take_profit_price: Some(tp),
                    regime,
                    reason: format!(
                        "突破20周期高点 ({}) 且 EMA20>EMA50，ATR止损",
                        bcm_core::format_smart_price(prev_high, None, None)
                    ),
                    sub_mode: Some(active_mode),
                };
            }
            if ema20 < ema50 && bar.close < prev_low && rsi > 18.0 {
                let stop = clamp_short_stop(bar.close, bar.close + 2.0 * atr);
                let eff_risk = (stop - bar.close).max(0.0);
                let tp_dist = (6.0 * atr)
                    .max(3.0 * eff_risk)
                    .max(2.0 * eff_risk + bar.close * 0.0015);
                let tp = clamp_short_take_profit(bar.close, bar.close - tp_dist);
                return StrategySignal {
                    action: SignalAction::OpenShort,
                    stop_price: Some(stop),
                    take_profit_price: Some(tp),
                    regime,
                    reason: format!(
                        "跌破20周期低点 ({}) 且 EMA20<EMA50，ATR止损",
                        bcm_core::format_smart_price(prev_low, None, None)
                    ),
                    sub_mode: Some(active_mode),
                };
            }
            hold(regime, "等待结构突破")
        }
        StrategyPreset::MeanReversion | StrategyPreset::RegimeAdaptive => {
            let Some((bb_lo, bb_mid, bb_hi)) = bollinger_at(&bars[..=end_idx], end_idx, 20, 2.0)
            else {
                return hold(regime, "布林带样本不足");
            };

            if let Some(side) = open_side {
                let exit_hit = match side {
                    PositionSideLabel::Long => bar.close >= bb_mid && prev_bar.close >= bb_mid,
                    PositionSideLabel::Short => bar.close <= bb_mid && prev_bar.close <= bb_mid,
                };
                if exit_hit {
                    return StrategySignal {
                        action: SignalAction::CloseAll,
                        stop_price: None,
                        take_profit_price: None,
                        regime,
                        reason: "回归布林中轨止盈平仓".into(),
                        sub_mode: Some(active_mode),
                    };
                }
                return hold(regime, "均值回归持仓等待中轨");
            }

            let touched_lower = prev_bar.low <= bb_lo || bar.low <= bb_lo;
            let touched_upper = prev_bar.high >= bb_hi || bar.high >= bb_hi;

            if touched_lower && rsi <= 34.0 && bar.close > bar.open && bar.close < bb_mid {
                let stop = clamp_long_stop(bar.close, (bar.low.min(prev_bar.low)) - 0.8 * atr);
                let risk_dist = (bar.close - stop).max(0.0);
                let min_tp_dist = (2.2 * risk_dist).max(2.0 * risk_dist + bar.close * 0.0015);
                let tp = bb_mid.max(bar.close + min_tp_dist);
                return StrategySignal {
                    action: SignalAction::OpenLong,
                    stop_price: Some(stop),
                    take_profit_price: Some(tp),
                    regime,
                    reason: format!(
                        "RSI超卖 ({rsi:.1}) 触及布林下轨 ({}) 收阳拐头",
                        bcm_core::format_smart_price(bb_lo, None, None)
                    ),
                    sub_mode: Some(active_mode),
                };
            }
            if touched_upper && rsi >= 66.0 && bar.close < bar.open && bar.close > bb_mid {
                let stop = clamp_short_stop(bar.close, (bar.high.max(prev_bar.high)) + 0.8 * atr);
                let risk_dist = (stop - bar.close).max(0.0);
                let min_tp_dist = (2.2 * risk_dist).max(2.0 * risk_dist + bar.close * 0.0015);
                let tp = clamp_short_take_profit(bar.close, bb_mid.min(bar.close - min_tp_dist));
                return StrategySignal {
                    action: SignalAction::OpenShort,
                    stop_price: Some(stop),
                    take_profit_price: Some(tp),
                    regime,
                    reason: format!(
                        "RSI超买 ({rsi:.1}) 触及布林上轨 ({}) 收阴拐头",
                        bcm_core::format_smart_price(bb_hi, None, None)
                    ),
                    sub_mode: Some(active_mode),
                };
            }
            hold(regime, "等待极端偏离拐点")
        }
        StrategyPreset::EventDrivenAoying => {
            if open_side.is_none()
                && event_cfg.is_some_and(|e| e.pause_before_macro_event)
            {
                return hold(regime, "宏观事件夜避险开关生效，等待事件落地");
            }

            let win_start = end_idx.saturating_sub(48);
            let short_idx = end_idx.saturating_sub(12);
            let mut range_low = f64::INFINITY;
            let mut range_high = f64::NEG_INFINITY;
            for b in &bars[win_start..=end_idx] {
                if b.low.is_finite() && b.low < range_low {
                    range_low = b.low;
                }
                if b.high.is_finite() && b.high > range_high {
                    range_high = b.high;
                }
            }
            if !range_low.is_finite()
                || !range_high.is_finite()
                || !bars[short_idx].close.is_finite()
                || bars[short_idx].close <= 0.0
                || !bars[win_start].close.is_finite()
                || bars[win_start].close <= 0.0
            {
                return hold(regime, "事件驱动区间行情数据异常，暂停信号");
            }
            let span = (range_high - range_low).max(bar.close * 1e-9).max(1e-18);
            let pos_pct = (((bar.close - range_low) / span) * 100.0).clamp(0.0, 100.0);
            let short_chg_pct = (bar.close / bars[short_idx].close - 1.0) * 100.0;
            let macro_chg_pct = (bar.close / bars[win_start].close - 1.0) * 100.0;

            if let Some(side) = open_side {
                let take_profit_exit = match side {
                    PositionSideLabel::Long => {
                        pos_pct >= 78.0 && unrealized_r >= 1.5 && bar.close < bar.open
                    }
                    PositionSideLabel::Short => {
                        pos_pct <= 22.0 && unrealized_r >= 1.5 && bar.close > bar.open
                    }
                };
                if take_profit_exit {
                    let reason = match side {
                        PositionSideLabel::Long => "事件催化兑现冲高回落，落袋离场",
                        PositionSideLabel::Short => "恐慌释放到位止跌反抽，落袋离场",
                    };
                    return StrategySignal {
                        action: SignalAction::CloseAll,
                        stop_price: None,
                        take_profit_price: None,
                        regime,
                        reason: reason.into(),
                        sub_mode: Some(active_mode),
                    };
                }
                return hold(regime, "事件驱动持仓跟踪中");
            }

            let bias = event_cfg.map(|e| e.bias).unwrap_or(EventCatalystBias::Neutral);
            if macro_chg_pct < -20.0 && bias != EventCatalystBias::Bearish {
                return hold(
                    regime,
                    format!("区间跌幅超20% ({macro_chg_pct:.1}%) 疑似基本面破坏，拒绝盲目接针"),
                );
            }

            let setup_a_panic = bias != EventCatalystBias::Bearish
                && short_chg_pct <= -3.5
                && pos_pct <= 30.0
                && rsi <= 38.0;
            let setup_a_pre = bias == EventCatalystBias::Bullish
                && pos_pct <= 40.0
                && bar.close > bar.open
                && bar.close > prev_bar.close
                && rsi <= 52.0;

            if setup_a_panic || setup_a_pre {
                let raw_stop = bar.low.min(prev_bar.low) - 0.6 * atr;
                let risk_dist = (bar.close - raw_stop).clamp(0.8 * atr, 3.0 * atr);
                let stop = clamp_long_stop(bar.close, bar.close - risk_dist);
                let eff_risk = (bar.close - stop).max(0.0);
                let tp_dist = (2.5 * eff_risk).max(2.0 * eff_risk + bar.close * 0.0015);
                let tp = bar.close + tp_dist;
                let tag = if setup_a_panic {
                    format!("熬鹰接恐慌 (短线 {short_chg_pct:.1}%, 区间分位 {pos_pct:.0}%)")
                } else {
                    format!("事件偏多预期差提前卡位 (分位 {pos_pct:.0}%, RSI {rsi:.1})")
                };
                return StrategySignal {
                    action: SignalAction::OpenLong,
                    stop_price: Some(stop),
                    take_profit_price: Some(tp),
                    regime,
                    reason: tag,
                    sub_mode: Some(active_mode),
                };
            }

            let setup_b_euphoria = bias != EventCatalystBias::Bullish
                && short_chg_pct >= 5.5
                && pos_pct >= 85.0
                && rsi >= 64.0;
            let setup_b_pre = bias == EventCatalystBias::Bearish
                && pos_pct >= 65.0
                && bar.close < bar.open
                && bar.close < prev_bar.close
                && rsi >= 48.0;

            if setup_b_euphoria || setup_b_pre {
                let raw_stop = bar.high.max(prev_bar.high) + 0.6 * atr;
                let risk_dist = (raw_stop - bar.close).clamp(0.8 * atr, 3.0 * atr);
                let stop = clamp_short_stop(bar.close, bar.close + risk_dist);
                let eff_risk = (stop - bar.close).max(0.0);
                let tp_dist = (2.5 * eff_risk).max(2.0 * eff_risk + bar.close * 0.0015);
                let tp = clamp_short_take_profit(bar.close, bar.close - tp_dist);
                let tag = if setup_b_euphoria {
                    format!("熬鹰反亢奋 (短线 +{short_chg_pct:.1}%, 区间分位 {pos_pct:.0}%)")
                } else {
                    format!("事件偏空预期差/利好兑现转空 (分位 {pos_pct:.0}%, RSI {rsi:.1})")
                };
                return StrategySignal {
                    action: SignalAction::OpenShort,
                    stop_price: Some(stop),
                    take_profit_price: Some(tp),
                    regime,
                    reason: tag,
                    sub_mode: Some(active_mode),
                };
            }

            hold(regime, "等待事件预期差或极端情绪分位触发")
        }
        StrategyPreset::LiquiditySweepStructure => {
            // Pure Naked-K structure + liquidity sweep rejection + event/black-swan gate (zero MA dependency)
            if open_side.is_none()
                && event_cfg.is_some_and(|e| e.pause_before_macro_event)
            {
                return hold(regime, "宏观事件夜避险开关生效，暂停裸K开新单防双向插针");
            }
            if end_idx < 21 {
                return hold(MarketRegime::Warmup, "K 线结构预热不足 21 根");
            }
            let event_bias = event_cfg.map(|e| e.bias).unwrap_or(EventCatalystBias::Neutral);
            let macro_start = end_idx.saturating_sub(48);
            let raw_macro_anchor = bars[macro_start].close;
            let allow_long = raw_macro_anchor.is_finite()
                && raw_macro_anchor > 0.0
                && event_bias != EventCatalystBias::Bearish
                && ((bar.close / raw_macro_anchor - 1.0) * 100.0) > -20.0;
            let allow_short = event_bias != EventCatalystBias::Bullish;
            let prev_window = &bars[end_idx - 20..end_idx];
            let prev_high = prev_window
                .iter()
                .map(|b| b.high)
                .fold(f64::NEG_INFINITY, f64::max);
            let prev_low = prev_window
                .iter()
                .map(|b| b.low)
                .fold(f64::INFINITY, f64::min);
            let avg_vol = prev_window.iter().map(|b| b.volume).sum::<f64>()
                / (prev_window.len() as f64);

            let recent8 = &bars[end_idx.saturating_sub(8)..end_idx];
            let recent_high_8 = recent8
                .iter()
                .map(|b| b.high)
                .fold(f64::NEG_INFINITY, f64::max);
            let recent_low_8 = recent8
                .iter()
                .map(|b| b.low)
                .fold(f64::INFINITY, f64::min);
            if !prev_high.is_finite()
                || !prev_low.is_finite()
                || !recent_high_8.is_finite()
                || !recent_low_8.is_finite()
            {
                return hold(regime, "裸K结构区间行情数据异常，暂停信号");
            }

            let range = (bar.high - bar.low).max(bar.close * 1e-9).max(1e-18);
            let body = (bar.close - bar.open).abs();
            let lower_wick = bar.open.min(bar.close) - bar.low;
            let upper_wick = bar.high - bar.open.max(bar.close);
            let close_pos = (bar.close - bar.low) / range;
            let vol_ok = avg_vol <= 0.0 || bar.volume >= avg_vol * 1.10;

            if let Some(side) = open_side {
                match side {
                    PositionSideLabel::Long => {
                        let struct_broken = bar.close < recent_low_8;
                        let exhaustion = unrealized_r >= 1.5
                            && bar.high >= prev_high * 0.998
                            && upper_wick >= range * 0.45
                            && bar.close < bar.open;
                        if struct_broken || exhaustion {
                            return StrategySignal {
                                action: SignalAction::CloseAll,
                                stop_price: None,
                                take_profit_price: None,
                                regime,
                                reason: if struct_broken {
                                    format!(
                                        "跌破近8根结构低点 ({})，破坏多头结构离场",
                                        bcm_core::format_smart_price(recent_low_8, None, None)
                                    )
                                } else {
                                    format!("浮盈 {unrealized_r:.1}R 触及前高长上影受阻止盈")
                                },
                                sub_mode: Some(active_mode),
                            };
                        }
                    }
                    PositionSideLabel::Short => {
                        let struct_broken = bar.close > recent_high_8;
                        let exhaustion = unrealized_r >= 1.5
                            && bar.low <= prev_low * 1.002
                            && lower_wick >= range * 0.45
                            && bar.close > bar.open;
                        if struct_broken || exhaustion {
                            return StrategySignal {
                                action: SignalAction::CloseAll,
                                stop_price: None,
                                take_profit_price: None,
                                regime,
                                reason: if struct_broken {
                                    format!(
                                        "突破近8根结构高点 ({})，破坏空头结构离场",
                                        bcm_core::format_smart_price(recent_high_8, None, None)
                                    )
                                } else {
                                    format!("浮盈 {unrealized_r:.1}R 触及前低长下影止跌止盈")
                                },
                                sub_mode: Some(active_mode),
                            };
                        }
                    }
                }
                return hold(regime, "结构未破坏，维持窄止损持有");
            }

            // Setup A: Liquidity sweep below prior swing low + rejection wick + reclaim above swing low
            let sweep_low = allow_long
                && bar.low <= prev_low * 1.0015
                && bar.close > prev_low
                && lower_wick >= range * 0.35
                && lower_wick >= body * 0.9
                && close_pos >= 0.50
                && vol_ok;

            if sweep_low {
                let raw_stop = bar.low - 0.35 * atr;
                let risk_dist = (bar.close - raw_stop).clamp(0.5 * atr, 2.2 * atr);
                let stop = clamp_long_stop(bar.close, bar.close - risk_dist);
                let eff_risk = (bar.close - stop).max(0.0);
                let tp_dist = (2.5 * eff_risk).max(2.0 * eff_risk + bar.close * 0.0015);
                let tp = (bar.close + tp_dist).max(prev_high);
                return StrategySignal {
                    action: SignalAction::OpenLong,
                    stop_price: Some(stop),
                    take_profit_price: Some(tp),
                    regime,
                    reason: format!(
                        "扫破前低 ({}) 放量插针收回，窄止损博流动性反转多",
                        bcm_core::format_smart_price(prev_low, None, None)
                    ),
                    sub_mode: Some(active_mode),
                };
            }

            // Setup B: Liquidity sweep above prior swing high + rejection wick + reclaim below swing high
            let sweep_high = allow_short
                && bar.high >= prev_high * 0.9985
                && bar.close < prev_high
                && upper_wick >= range * 0.35
                && upper_wick >= body * 0.9
                && close_pos <= 0.50
                && vol_ok;

            if sweep_high {
                let raw_stop = bar.high + 0.35 * atr;
                let risk_dist = (raw_stop - bar.close).clamp(0.5 * atr, 2.2 * atr);
                let stop = clamp_short_stop(bar.close, bar.close + risk_dist);
                let eff_risk = (stop - bar.close).max(0.0);
                let tp_dist = (2.5 * eff_risk).max(2.0 * eff_risk + bar.close * 0.0015);
                let tp = clamp_short_take_profit(
                    bar.close,
                    (bar.close - tp_dist).min(prev_low),
                );
                return StrategySignal {
                    action: SignalAction::OpenShort,
                    stop_price: Some(stop),
                    take_profit_price: Some(tp),
                    regime,
                    reason: format!(
                        "扫破前高 ({}) 放量上影回落，窄止损博拥挤反抽空",
                        bcm_core::format_smart_price(prev_high, None, None)
                    ),
                    sub_mode: Some(active_mode),
                };
            }

            // Setup C: Volume breakout retest hold above prior 20-bar high
            if end_idx >= 22 {
                let prior20_before_prev = &bars[end_idx - 21..end_idx - 1];
                let prior_break_level = prior20_before_prev
                    .iter()
                    .map(|b| b.high)
                    .fold(f64::NEG_INFINITY, f64::max);
                let prev_vol_ok = avg_vol <= 0.0 || prev_bar.volume >= avg_vol * 1.20;
                let breakout_retest = allow_long
                    && prior_break_level.is_finite()
                    && prev_bar.close > prior_break_level
                    && prev_vol_ok
                    && bar.low <= prior_break_level * 1.008
                    && bar.close >= prior_break_level * 0.996
                    && bar.close > bar.open
                    && close_pos >= 0.55;
                if breakout_retest {
                    let raw_stop = bar.low.min(prior_break_level) - 0.4 * atr;
                    let risk_dist = (bar.close - raw_stop).clamp(0.5 * atr, 2.2 * atr);
                    let stop = clamp_long_stop(bar.close, bar.close - risk_dist);
                    let eff_risk = (bar.close - stop).max(0.0);
                    let tp_dist = (2.5 * eff_risk).max(2.0 * eff_risk + bar.close * 0.0015);
                    let tp = bar.close + tp_dist;
                    return StrategySignal {
                        action: SignalAction::OpenLong,
                        stop_price: Some(stop),
                        take_profit_price: Some(tp),
                        regime,
                        reason: format!(
                            "放量突破前高 ({}) 后回踩承接企稳，顺势多",
                            bcm_core::format_smart_price(prior_break_level, None, None)
                        ),
                        sub_mode: Some(active_mode),
                    };
                }
            }

            hold(regime, "未触发前高/前低流动性扫损或突破回踩，空仓等待")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indicators::tests::make_bar;

    #[test]
    fn test_trend_breakout_emits_long_signal_on_upside_donchian_break() {
        let mut bars = Vec::new();
        for i in 0..55 {
            let trend = (i as f64) * 0.25;
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + trend + wave;
            bars.push(make_bar(i * 60_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Strong breakout candle above prior 20-bar high
        let last_close = 121.0;
        bars.push(make_bar(55 * 60_000, 114.5, 121.5, 114.2, last_close));

        let sig = evaluate_signal_at(
            StrategyPreset::TrendBreakout,
            &bars,
            bars.len() - 1,
            None,
            0.0,
            0,
        );
        assert_eq!(sig.action, SignalAction::OpenLong);
        assert!(sig.stop_price.unwrap() < last_close);
        assert!(sig.take_profit_price.unwrap() > last_close);
    }

    #[test]
    fn test_compound_rolling_adds_pyramid_only_after_profitable_r() {
        let mut bars = Vec::new();
        for i in 0..56 {
            let p = 100.0 + (i as f64) * 0.5;
            bars.push(make_bar(i * 60_000, p - 0.2, p + 0.5, p - 0.4, p + 0.3));
        }
        let sig = evaluate_signal_at(
            StrategyPreset::CompoundRollingExp,
            &bars,
            bars.len() - 1,
            Some(PositionSideLabel::Long),
            1.8,
            0,
        );
        assert_eq!(sig.action, SignalAction::AddPyramid);
        assert!(sig.stop_price.is_some());
        assert!(sig.take_profit_price.is_none());
    }

    #[test]
    fn test_trend_breakout_take_profit_stays_beyond_2r_after_slippage() {
        let mut bars = Vec::new();
        for i in 0..55 {
            let trend = (i as f64) * 0.25;
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + trend + wave;
            bars.push(make_bar(i * 60_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        let last_close = 121.0;
        bars.push(make_bar(55 * 60_000, 114.5, 121.5, 114.2, last_close));

        let sig = evaluate_signal_at(
            StrategyPreset::TrendBreakout,
            &bars,
            bars.len() - 1,
            None,
            0.0,
            0,
        );
        assert_eq!(sig.action, SignalAction::OpenLong);
        let stop = sig.stop_price.unwrap();
        let tp = sig.take_profit_price.unwrap();
        let entry_with_slip = last_close * 1.0003;
        let target_2r = entry_with_slip + 2.0 * (entry_with_slip - stop);
        assert!(
            tp > target_2r,
            "TrendBreakout take_profit ({tp}) must sit strictly beyond 2R target ({target_2r})"
        );
    }

    #[test]
    fn test_mean_reversion_take_profit_stays_beyond_2r_in_low_atr() {
        let mut bars = Vec::new();
        for i in 0..55 {
            let p = 100.0 + (i % 4) as f64 * 0.01;
            bars.push(make_bar(i * 60_000, p, p + 0.015, p - 0.015, p));
        }
        // Oversold sharp dip in ultra-low ATR regime
        bars.push(make_bar(55 * 60_000, 100.0, 100.0, 99.88, 99.89));
        bars.push(make_bar(56 * 60_000, 99.88, 99.90, 99.875, 99.895));

        let sig = evaluate_signal_at(
            StrategyPreset::MeanReversion,
            &bars,
            bars.len() - 1,
            None,
            0.0,
            0,
        );
        assert_eq!(sig.action, SignalAction::OpenLong);
        let stop = sig.stop_price.unwrap();
        let tp = sig.take_profit_price.unwrap();
        let last_close = bars.last().unwrap().close;
        let entry_with_slip = last_close * 1.0003;
        let target_2r = entry_with_slip + 2.0 * (entry_with_slip - stop);
        assert!(
            tp > target_2r,
            "MeanReversion take_profit ({tp}) must sit strictly beyond 2R target ({target_2r})"
        );
    }

    #[test]
    fn test_event_driven_aoying_panic_catch_logic_break_and_macro_pause() {
        // 1. Setup A panic-catch long after >=3.5% drop into bottom <=30% range
        let mut bars = Vec::new();
        for i in 0..48 {
            let p = 100.0 + ((i % 6) as f64) * 0.4;
            bars.push(make_bar(i * 60_000, p - 0.1, p + 0.3, p - 0.3, p));
        }
        // Sharp 6% panic flush over last 8 bars (<= 20% total drop)
        for j in 0..8 {
            let p = 100.5 - (j as f64) * 0.78;
            bars.push(make_bar((48 + j) * 60_000, p + 0.3, p + 0.4, p - 0.3, p));
        }

        let sig_long = evaluate_signal_at_with_event(
            StrategyPreset::EventDrivenAoying,
            &bars,
            bars.len() - 1,
            None,
            0.0,
            0,
            Some(&EventCatalystConfig::default()),
        );
        assert_eq!(sig_long.action, SignalAction::OpenLong);
        assert!(sig_long.stop_price.unwrap() < bars.last().unwrap().close);

        // 2. Macro event night pause blocks opening new positions
        let paused = EventCatalystConfig {
            catalyst_note: "FOMC".into(),
            bias: EventCatalystBias::Neutral,
            pause_before_macro_event: true,
        };
        let sig_paused = evaluate_signal_at_with_event(
            StrategyPreset::EventDrivenAoying,
            &bars,
            bars.len() - 1,
            None,
            0.0,
            0,
            Some(&paused),
        );
        assert_eq!(sig_paused.action, SignalAction::Hold);

        // 3. >20% collapse across lookback window triggers logic-break filter (rejects knife catch)
        let mut crash_bars = Vec::new();
        for i in 0..55 {
            let p = if i < 20 { 130.0 } else { 100.0 - ((i - 20) as f64) * 0.65 };
            crash_bars.push(make_bar(i * 60_000, p + 0.2, p + 0.4, p - 0.4, p));
        }
        let sig_crash = evaluate_signal_at_with_event(
            StrategyPreset::EventDrivenAoying,
            &crash_bars,
            crash_bars.len() - 1,
            None,
            0.0,
            0,
            None,
        );
        assert_eq!(sig_crash.action, SignalAction::Hold);
        assert!(sig_crash.reason.contains("基本面破坏"));
    }

    #[test]
    fn test_event_driven_aoying_euphoria_short_and_bullish_pre_fermentation() {
        // 1. Setup B euphoria fade short after >=5.5% spike into top >=85% range
        let mut up_bars = Vec::new();
        for i in 0..48 {
            let p = 100.0 + ((i % 4) as f64) * 0.2;
            up_bars.push(make_bar(i * 60_000, p - 0.1, p + 0.2, p - 0.2, p));
        }
        for j in 0..8 {
            let p = 100.5 + (j as f64) * 0.95;
            up_bars.push(make_bar((48 + j) * 60_000, p - 0.3, p + 0.4, p - 0.4, p));
        }
        let sig_short = evaluate_signal_at_with_event(
            StrategyPreset::EventDrivenAoying,
            &up_bars,
            up_bars.len() - 1,
            None,
            0.0,
            0,
            None,
        );
        assert_eq!(sig_short.action, SignalAction::OpenShort);
        assert!(sig_short.stop_price.unwrap() > up_bars.last().unwrap().close);

        // 2. Bullish bias pre-fermentation reversal candle near bottom <=40% triggers OpenLong
        let mut bull_bars = Vec::new();
        for i in 0..53 {
            let p = if i < 25 { 104.0 } else { 101.0 + ((i % 3) as f64) * 0.15 };
            bull_bars.push(make_bar(i * 60_000, p, p + 0.2, p - 0.2, p));
        }
        bull_bars.push(make_bar(53 * 60_000, 101.0, 101.1, 100.1, 100.2));
        bull_bars.push(make_bar(54 * 60_000, 100.2, 101.4, 100.1, 101.3));
        let bull_cfg = EventCatalystConfig {
            catalyst_note: "MU buyback restriction lifted".into(),
            bias: EventCatalystBias::Bullish,
            pause_before_macro_event: false,
        };
        let sig_bull = evaluate_signal_at_with_event(
            StrategyPreset::EventDrivenAoying,
            &bull_bars,
            bull_bars.len() - 1,
            None,
            0.0,
            0,
            Some(&bull_cfg),
        );
        assert_eq!(sig_bull.action, SignalAction::OpenLong);
    }

    #[test]
    fn test_high_atr_short_take_profit_stays_meaningfully_positive() {
        // Construct high-ATR downtrend with alternating swings so RSI > 18 and 6*ATR > bar.close
        let mut bars = Vec::new();
        for i in 0..55 {
            let trend = 26.0 - (i as f64) * 0.25;
            let wave = if i % 2 == 0 { 1.4 } else { -1.2 };
            let p = trend + wave;
            bars.push(make_bar(i * 60_000, p + 0.5, p + 3.2, p - 3.2, p));
        }
        // Breakdown candle below prior 20-bar low (~8.35) with ATR ~4.6 -> 6*ATR (~27) > close (7.0)
        bars.push(make_bar(55 * 60_000, 12.5, 13.0, 6.5, 7.0));

        let sig = evaluate_signal_at(
            StrategyPreset::TrendBreakout,
            &bars,
            bars.len() - 1,
            None,
            0.0,
            0,
        );
        assert_eq!(sig.action, SignalAction::OpenShort);
        let tp = sig.take_profit_price.expect("short tp");
        let close = bars.last().unwrap().close;
        assert!(
            tp >= close * 0.05 && tp < close,
            "high-ATR short take_profit ({tp}) must stay >= 5% of close ({close}) and < close"
        );
        assert!(RiskGuard::validate_take_profit(PositionSideLabel::Short, close, -2.0).is_err());
        assert!(RiskGuard::validate_take_profit(PositionSideLabel::Short, close, tp).is_ok());
    }

    #[test]
    fn test_precomputed_indicators_match_pointwise_evaluation_across_all_presets() {
        let mut bars = Vec::new();
        for i in 0..90 {
            let phase = (i as f64) * 0.35;
            let p = 100.0 + phase.sin() * 6.0 + (i as f64) * 0.12;
            bars.push(make_bar(i * 60_000, p - 0.4, p + 1.1, p - 1.1, p));
        }
        let pre = PrecomputedIndicators::new(&bars);
        let adx_all = adx_series(&bars, 14);
        for i in 0..bars.len() {
            match (adx_all[i], adx_at(&bars[..=i], i, 14)) {
                (Some(a), Some(b)) => assert!((a - b).abs() < 1e-12, "adx mismatch at {i}: {a} vs {b}"),
                (None, None) => {}
                (a, b) => panic!("adx Some/None mismatch at {i}: {a:?} vs {b:?}"),
            }
        }
        for preset in StrategyPreset::all() {
            for i in 0..bars.len() {
                let s1 = evaluate_signal_at_with_event(preset, &bars, i, None, 0.0, 0, None);
                let s2 = evaluate_signal_with_indicators(preset, &bars, i, &pre, None, 0.0, 0, None);
                assert_eq!(s1, s2, "mismatch for {preset:?} at bar {i}");
            }
        }
    }

    #[test]
    fn test_trend_breakout_short_slice_returns_hold_without_panic() {
        let mut bars = Vec::new();
        for i in 0..15 {
            let p = 100.0 + (i as f64) * 0.2;
            bars.push(make_bar(i * 60_000, p - 0.1, p + 0.2, p - 0.2, p));
        }
        let sig = evaluate_signal_at_with_event(
            StrategyPreset::TrendBreakout,
            &bars,
            bars.len() - 1,
            None,
            0.0,
            0,
            None,
        );
        assert_eq!(sig.action, SignalAction::Hold);
    }

    #[test]
    fn test_strategies_reject_nan_and_zero_atr_without_panic() {
        let mut nan_bars = Vec::new();
        for i in 0..55 {
            nan_bars.push(make_bar(i * 60_000, 100.0, 101.0, 99.0, 100.0));
        }
        nan_bars.push(make_bar(55 * 60_000, f64::NAN, f64::NAN, f64::NAN, 90.0));
        for preset in StrategyPreset::all() {
            let sig = evaluate_signal_at_with_event(
                preset,
                &nan_bars,
                nan_bars.len() - 1,
                None,
                0.0,
                0,
                None,
            );
            assert_eq!(sig.action, SignalAction::Hold, "NaN bars must Hold safely for {preset:?}");
        }

        // Flat zero-ATR market must not emit OpenLong/OpenShort with stop == close
        let flat_bars = vec![make_bar(0, 100.0, 100.0, 100.0, 100.0); 56];
        for preset in StrategyPreset::all() {
            let sig = evaluate_signal_at_with_event(
                preset,
                &flat_bars,
                flat_bars.len() - 1,
                None,
                0.0,
                0,
                None,
            );
            assert_eq!(sig.action, SignalAction::Hold, "zero ATR bars must Hold safely for {preset:?}");
        }
    }

    #[test]
    fn test_trend_breakout_and_mean_reversion_clamp_extreme_atr_long_stop_355() {
        // TrendBreakout OpenLong under huge ATR (> 0.5 * bar.close)
        let mut tb_bars = Vec::new();
        for i in 0..40 {
            let wave = if i % 2 == 0 { -0.25 } else { 0.30 };
            let p = 10.0 + (i as f64) * 0.05 + wave;
            tb_bars.push(make_bar(i * 60_000, p, p + 0.3, p - 0.3, p));
        }
        // Massive downside shakeout wicks spike ATR14 (> 8.0, so 2*ATR > 16 > close) while keeping prev_high ~13.0 and RSI < 82
        for i in 40..55 {
            let p = 12.1 + ((i - 40) as f64) * 0.04;
            tb_bars.push(make_bar(i * 60_000, p, p + 0.3, 0.1, p));
        }
        tb_bars.push(make_bar(55 * 60_000, 12.7, 13.6, 0.1, 13.4));
        let tb_sig = evaluate_signal_at(
            StrategyPreset::TrendBreakout,
            &tb_bars,
            tb_bars.len() - 1,
            None,
            0.0,
            0,
        );
        assert_eq!(tb_sig.action, SignalAction::OpenLong, "got {tb_sig:?}");
        let tb_stop = tb_sig.stop_price.expect("tb stop");
        assert!(
            tb_stop > 0.0 && RiskGuard::validate_stop_loss(PositionSideLabel::Long, 13.4, tb_stop).is_ok(),
            "extreme ATR TrendBreakout Long stop must be clamped > 0 and < close, got {tb_stop}"
        );

        // MeanReversion OpenLong under huge ATR where min_low - 0.8*ATR <= 0
        let mut mr_bars = Vec::new();
        for i in 0..53 {
            let p = 10.0;
            mr_bars.push(make_bar(i * 60_000, p, p + 4.0, p - 4.0, p));
        }
        // Push RSI down and touch lower BB without breaking below 0
        mr_bars.push(make_bar(53 * 60_000, 9.0, 9.5, 2.0, 3.0));
        mr_bars.push(make_bar(54 * 60_000, 3.0, 4.0, 0.5, 2.5));
        mr_bars.push(make_bar(55 * 60_000, 2.5, 3.5, 1.0, 3.2));
        let mr_sig = evaluate_signal_at(
            StrategyPreset::MeanReversion,
            &mr_bars,
            mr_bars.len() - 1,
            None,
            0.0,
            0,
        );
        assert_eq!(mr_sig.action, SignalAction::OpenLong, "got {mr_sig:?}");
        let mr_stop = mr_sig.stop_price.expect("mr stop");
        assert!(
            mr_stop > 0.0 && RiskGuard::validate_stop_loss(PositionSideLabel::Long, 3.2, mr_stop).is_ok(),
            "extreme ATR MeanReversion Long stop must be clamped > 0 and < close, got {mr_stop}"
        );
    }

    #[test]
    fn test_issue_428_strategies_preserve_sub_cent_price_precision() {
        // Sub-cent 1000PEPEUSDT-level bars (~0.003685) breaking 20-bar high must not display (0.00)
        let mut bars = Vec::new();
        for i in 0..40 {
            let wave = if i % 2 == 0 { -0.00005 } else { 0.00006 };
            let p = 0.0028 + (i as f64) * 0.000015 + wave;
            bars.push(make_bar(i * 60_000, p, p + 0.00004, p - 0.00004, p));
        }
        for i in 40..55 {
            let p = 0.0035 + ((i - 40) as f64) * 0.00001;
            bars.push(make_bar(i * 60_000, p, p + 0.00004, p - 0.00004, p));
        }
        bars.push(make_bar(55 * 60_000, 0.00365, 0.00375, 0.00363, 0.00373));
        let sig = evaluate_signal_at(
            StrategyPreset::TrendBreakout,
            &bars,
            bars.len() - 1,
            None,
            0.0,
            0,
        );
        assert_eq!(sig.action, SignalAction::OpenLong, "got {sig:?}");
        assert!(
            !sig.reason.contains("(0.00)"),
            "sub-cent signal reason must not truncate price to 0.00: {}",
            sig.reason
        );
        assert!(
            sig.reason.contains("0.0036"),
            "sub-cent signal reason must keep smart precision: {}",
            sig.reason
        );
    }

    #[test]
    fn test_issue_485_short_ultra_tiny_atr_clamps_stop_strictly_above_close() {
        // Ultra-tiny ATR (< 0.5 * ULP(close)) on a high-priced downtrend bar must still yield stop > close
        // At 100_000.0, 0.5 * ULP = 7.2759576e-12; step down by 1e-10 (so ema20 < ema50) with bar range 1e-12.
        let mut tiny_bars = Vec::new();
        for i in 0..55 {
            let p = 100_000.0 - (i as f64) * 1e-10;
            tiny_bars.push(make_bar(i * 60_000, p, p, p - 1e-12, p));
        }
        // Last bar breaks prev_low while ATR14 stays ~1e-10 (or let's test direct ultra-tiny atr = 1e-12):
        let last_close = 100_000.0 - 55.0 * 1e-10 - 1e-10;
        tiny_bars.push(make_bar(
            55 * 60_000,
            last_close,
            last_close,
            last_close - 1e-12,
            last_close,
        ));
        // Also verify evaluate_signal_from_values directly with atr = 1e-12 (< 0.5 * ULP(100_000))
        let sig_direct = evaluate_signal_from_values(
            StrategyPreset::TrendBreakout,
            &tiny_bars,
            tiny_bars.len() - 1,
            None,
            None,
            0.0,
            0,
            None,
            99_999.9,
            100_000.0,
            1e-12,
            30.0,
            25.0,
        );
        assert_eq!(sig_direct.action, SignalAction::OpenShort, "got {sig_direct:?}");
        let stop = sig_direct.stop_price.expect("short stop_price");
        assert!(
            stop > last_close,
            "ultra-tiny ATR short stop ({stop}) must remain strictly above close ({last_close})"
        );
    }

    #[test]
    fn test_issue_485_regime_adaptive_honors_entry_sub_mode_across_both_mode_apis() {
        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 3_600_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Bar 55: breakout above prev_high while trending -> sub_mode = TrendBreakout
        bars.push(make_bar(55 * 3_600_000, 114.5, 121.5, 114.2, 121.0));
        // Bar 56: wide high-volatility bar (> 4% ATR -> ExtremeVolatility) staying above bb_mid and EMA20>EMA50
        bars.push(make_bar(56 * 3_600_000, 121.0, 124.5, 118.5, 121.5));

        let entry_sig = evaluate_signal_at_with_mode(
            StrategyPreset::RegimeAdaptive,
            &bars,
            55,
            None,
            None,
            0.0,
            0,
            None,
        );
        assert_eq!(entry_sig.action, SignalAction::OpenLong);
        assert_eq!(entry_sig.sub_mode, Some(StrategyPreset::TrendBreakout));

        let pre = PrecomputedIndicators::new(&bars);
        let hold_at = evaluate_signal_at_with_mode(
            StrategyPreset::RegimeAdaptive,
            &bars,
            56,
            Some(PositionSideLabel::Long),
            entry_sig.sub_mode,
            0.2,
            0,
            None,
        );
        let hold_ind = evaluate_signal_with_indicators_and_mode(
            StrategyPreset::RegimeAdaptive,
            &bars,
            56,
            &pre,
            Some(PositionSideLabel::Long),
            entry_sig.sub_mode,
            0.2,
            0,
            None,
        );
        assert_eq!(hold_at.action, SignalAction::Hold, "got {hold_at:?}");
        assert_eq!(hold_ind.action, SignalAction::Hold, "got {hold_ind:?}");
    }

    #[test]
    fn test_liquidity_sweep_structure_emits_long_short_and_struct_exit() {
        // 1. Setup A: Sweep below 20-bar low (98.0) and reclaim above with long lower wick & volume
        let mut bars = Vec::new();
        for i in 0..60 {
            let base = 100.0 + ((i % 4) as f64 - 1.5) * 0.4;
            let mut b = make_bar(i * 60_000, base, base + 1.0, 98.5, base + 0.1);
            b.volume = 100.0;
            bars.push(b);
        }
        let mut sweep_low_bar = make_bar(60 * 60_000, 98.8, 99.6, 97.2, 99.3);
        sweep_low_bar.volume = 180.0;
        bars.push(sweep_low_bar);

        let sig_long = evaluate_signal_at(
            StrategyPreset::LiquiditySweepStructure,
            &bars,
            bars.len() - 1,
            None,
            0.0,
            0,
        );
        assert_eq!(sig_long.action, SignalAction::OpenLong);
        let stop = sig_long.stop_price.expect("long stop");
        let tp = sig_long.take_profit_price.expect("long tp");
        assert!(stop < 99.3 && tp > 99.3);
        assert!((tp - 99.3) / (99.3 - stop) >= 2.4);

        // 2. Setup B: Sweep above 20-bar high and close back below with long upper wick
        let mut bars_short = Vec::new();
        for i in 0..60 {
            let base = 100.0 + ((i % 4) as f64 - 1.5) * 0.4;
            let mut b = make_bar(i * 60_000, base, 101.5, base - 1.0, base - 0.1);
            b.volume = 100.0;
            bars_short.push(b);
        }
        let mut sweep_high_bar = make_bar(60 * 60_000, 101.2, 103.0, 100.6, 100.9);
        sweep_high_bar.volume = 180.0;
        bars_short.push(sweep_high_bar);

        let sig_short = evaluate_signal_at(
            StrategyPreset::LiquiditySweepStructure,
            &bars_short,
            bars_short.len() - 1,
            None,
            0.0,
            0,
        );
        assert_eq!(sig_short.action, SignalAction::OpenShort);
        let s_stop = sig_short.stop_price.expect("short stop");
        let s_tp = sig_short.take_profit_price.expect("short tp");
        assert!(s_stop > 100.9 && s_tp < 100.9);
        assert!((100.9 - s_tp) / (s_stop - 100.9) >= 2.4);

        // 3. Structural exit for existing Long when closing below 8-bar low
        let mut break_bar = make_bar(61 * 60_000, 99.0, 99.1, 96.0, 96.5);
        break_bar.volume = 150.0;
        bars.push(break_bar);
        let sig_exit = evaluate_signal_at(
            StrategyPreset::LiquiditySweepStructure,
            &bars,
            bars.len() - 1,
            Some(PositionSideLabel::Long),
            0.2,
            0,
        );
        assert_eq!(sig_exit.action, SignalAction::CloseAll);
    }

    #[test]
    fn test_liquidity_sweep_respects_macro_pause_and_event_bias() {
        let mut bars = Vec::new();
        for i in 0..60 {
            let base = 100.0 + ((i % 4) as f64 - 1.5) * 0.4;
            let mut b = make_bar(i * 60_000, base, base + 1.0, 98.5, base + 0.1);
            b.volume = 100.0;
            bars.push(b);
        }
        let mut sweep_low_bar = make_bar(60 * 60_000, 98.8, 99.6, 97.2, 99.3);
        sweep_low_bar.volume = 180.0;
        bars.push(sweep_low_bar);

        // Macro pause blocks new entry
        let paused = EventCatalystConfig {
            catalyst_note: "CPI".into(),
            bias: EventCatalystBias::Neutral,
            pause_before_macro_event: true,
        };
        let sig_paused = evaluate_signal_at_with_event(
            StrategyPreset::LiquiditySweepStructure,
            &bars,
            bars.len() - 1,
            None,
            0.0,
            0,
            Some(&paused),
        );
        assert_eq!(sig_paused.action, SignalAction::Hold);

        // Bearish catalyst blocks knife-catching sweep long
        let bearish = EventCatalystConfig {
            catalyst_note: "hack".into(),
            bias: EventCatalystBias::Bearish,
            pause_before_macro_event: false,
        };
        let sig_bear = evaluate_signal_at_with_event(
            StrategyPreset::LiquiditySweepStructure,
            &bars,
            bars.len() - 1,
            None,
            0.0,
            0,
            Some(&bearish),
        );
        assert_eq!(sig_bear.action, SignalAction::Hold);
    }

    #[test]
    fn test_issue_604_liquidity_sweep_low_atr_tp_stays_beyond_entry_and_2r() {
        // Setup A (Long) in ultra-low ATR: prev_low = 99.99, prev_high = 100.01, bar.close = 100.0
        let mut bars_a = Vec::new();
        for i in 0..55 {
            let p = 100.0 + ((i % 2) as f64) * 0.004;
            let mut b = make_bar(i * 60_000, p, 100.01, 99.99, p);
            b.volume = 100.0;
            bars_a.push(b);
        }
        // Sweep below prev_low (99.99) with long lower wick, close at 100.0
        let mut sweep_a = make_bar(55 * 60_000, 99.996, 100.002, 99.985, 100.0);
        sweep_a.volume = 180.0;
        bars_a.push(sweep_a);

        let sig_a = evaluate_signal_at(
            StrategyPreset::LiquiditySweepStructure,
            &bars_a,
            bars_a.len() - 1,
            None,
            0.0,
            0,
        );
        assert_eq!(sig_a.action, SignalAction::OpenLong, "Setup A expected OpenLong: {sig_a:?}");
        let stop_a = sig_a.stop_price.expect("setup A stop");
        let tp_a = sig_a.take_profit_price.expect("setup A tp");
        let entry_a = 100.0 * 1.0003;
        let target_2r_a = entry_a + 2.0 * (entry_a - stop_a);
        assert!(
            tp_a > entry_a && tp_a > target_2r_a,
            "Setup A low-ATR TP ({tp_a}) must stay strictly above entry ({entry_a}) and 2R ({target_2r_a})"
        );

        // Setup B (Short) in ultra-low ATR: prev_high = 100.01, prev_low = 99.99, bar.close = 100.0
        let mut bars_b = Vec::new();
        for i in 0..55 {
            let p = 100.0 - ((i % 2) as f64) * 0.004;
            let mut b = make_bar(i * 60_000, p, 100.01, 99.99, p);
            b.volume = 100.0;
            bars_b.push(b);
        }
        let mut sweep_b = make_bar(55 * 60_000, 100.004, 100.015, 99.998, 100.0);
        sweep_b.volume = 180.0;
        bars_b.push(sweep_b);

        let sig_b = evaluate_signal_at(
            StrategyPreset::LiquiditySweepStructure,
            &bars_b,
            bars_b.len() - 1,
            None,
            0.0,
            0,
        );
        assert_eq!(sig_b.action, SignalAction::OpenShort, "Setup B expected OpenShort: {sig_b:?}");
        let stop_b = sig_b.stop_price.expect("setup B stop");
        let tp_b = sig_b.take_profit_price.expect("setup B tp");
        let entry_b = 100.0 * 0.9997;
        let target_2r_b = entry_b - 2.0 * (stop_b - entry_b);
        assert!(
            tp_b < entry_b && tp_b < target_2r_b,
            "Setup B low-ATR TP ({tp_b}) must stay strictly below entry ({entry_b}) and 2R ({target_2r_b})"
        );

        // Setup C (Long breakout retest) in ultra-low ATR
        let mut bars_c = Vec::new();
        for i in 0..54 {
            let p = 100.0 + ((i % 2) as f64) * 0.002;
            let mut b = make_bar(i * 60_000, p, 100.005, 99.995, p);
            b.volume = 100.0;
            bars_c.push(b);
        }
        // Bar 54 breaks out above prior 20-bar high (100.005) with >= 1.2x avg vol
        let mut brk = make_bar(54 * 60_000, 100.002, 100.012, 100.001, 100.010);
        brk.volume = 200.0;
        bars_c.push(brk);
        // Bar 55 retests 100.005 without triggering sweep_low (prev_low = 99.995) and closes green above 100.005
        let mut ret = make_bar(55 * 60_000, 100.005, 100.012, 100.003, 100.011);
        ret.volume = 90.0;
        bars_c.push(ret);

        let sig_c = evaluate_signal_at(
            StrategyPreset::LiquiditySweepStructure,
            &bars_c,
            bars_c.len() - 1,
            None,
            0.0,
            0,
        );
        assert_eq!(sig_c.action, SignalAction::OpenLong, "Setup C expected OpenLong: {sig_c:?}");
        let stop_c = sig_c.stop_price.expect("setup C stop");
        let tp_c = sig_c.take_profit_price.expect("setup C tp");
        let entry_c = 100.011 * 1.0003;
        let target_2r_c = entry_c + 2.0 * (entry_c - stop_c);
        assert!(
            tp_c > entry_c && tp_c > target_2r_c,
            "Setup C low-ATR TP ({tp_c}) must stay strictly above entry ({entry_c}) and 2R ({target_2r_c})"
        );
    }

    #[test]
    fn test_issue_604_liquidity_sweep_nan_macro_anchor_and_micro_price_clamps() {
        // 1. Non-finite macro_anchor (NaN / <= 0) must block Long entries instead of clamping to 1e-8
        let mut bars = Vec::new();
        for i in 0..60 {
            let base = 100.0 + ((i % 4) as f64 - 1.5) * 0.4;
            let mut b = make_bar(i * 60_000, base, base + 1.0, 98.5, base + 0.1);
            b.volume = 100.0;
            bars.push(b);
        }
        let mut sweep_low_bar = make_bar(60 * 60_000, 98.8, 99.6, 97.2, 99.3);
        sweep_low_bar.volume = 180.0;
        bars.push(sweep_low_bar);

        let macro_idx = (bars.len() - 1).saturating_sub(48);
        // (1a) Direct evaluate_signal_from_values with NaN macro_anchor
        bars[macro_idx].close = f64::NAN;
        let sig_nan_macro = evaluate_signal_from_values(
            StrategyPreset::LiquiditySweepStructure,
            &bars,
            bars.len() - 1,
            None,
            None,
            0.0,
            0,
            None,
            100.0,
            100.0,
            1.5,
            45.0,
            20.0,
        );
        assert_eq!(
            sig_nan_macro.action,
            SignalAction::Hold,
            "NaN macro_anchor must block Long entry, got {sig_nan_macro:?}"
        );
        // (1b) evaluate_signal_at with non-positive (0.0) macro_anchor
        bars[macro_idx].close = 0.0;
        let sig_zero_macro = evaluate_signal_at(
            StrategyPreset::LiquiditySweepStructure,
            &bars,
            bars.len() - 1,
            None,
            0.0,
            0,
        );
        assert_eq!(
            sig_zero_macro.action,
            SignalAction::Hold,
            "zero macro_anchor must block Long entry, got {sig_zero_macro:?}"
        );

        // 2. Ultra-micro-price (<= 1e-8) clamp_long_stop & clamp_short_take_profit must remain valid
        let micro_close = 1e-9;
        let micro_long_stop = clamp_long_stop(micro_close, micro_close * 0.9);
        assert!(
            RiskGuard::validate_stop_loss(PositionSideLabel::Long, micro_close, micro_long_stop).is_ok(),
            "micro-price long stop ({micro_long_stop}) must remain < close ({micro_close})"
        );
        let micro_short_tp = clamp_short_take_profit(micro_close, micro_close * 0.8);
        assert!(
            RiskGuard::validate_take_profit(PositionSideLabel::Short, micro_close, micro_short_tp).is_ok(),
            "micro-price short tp ({micro_short_tp}) must remain < close ({micro_close})"
        );
        let micro_short_stop = clamp_short_stop(micro_close, micro_close);
        assert!(
            RiskGuard::validate_stop_loss(PositionSideLabel::Short, micro_close, micro_short_stop).is_ok()
                && micro_short_stop < micro_close * 2.0,
            "micro-price short stop ({micro_short_stop}) must stay proportional near close ({micro_close})"
        );

        // 3. TrendBreakout with ULP-underflow ATR (1e-12 on 100_000.0) must keep short TP beyond 2R
        let mut tiny_bars = Vec::new();
        for i in 0..55 {
            let p = 100_000.0 - (i as f64) * 1e-10;
            tiny_bars.push(make_bar(i * 60_000, p, p, p - 1e-12, p));
        }
        let last_close = 100_000.0 - 55.0 * 1e-10 - 1e-10;
        tiny_bars.push(make_bar(55 * 60_000, last_close, last_close, last_close - 1e-12, last_close));
        let sig_ulp = evaluate_signal_from_values(
            StrategyPreset::TrendBreakout,
            &tiny_bars,
            tiny_bars.len() - 1,
            None,
            None,
            0.0,
            0,
            None,
            99_999.9,
            100_000.0,
            1e-12,
            30.0,
            25.0,
        );
        assert_eq!(sig_ulp.action, SignalAction::OpenShort);
        let ulp_stop = sig_ulp.stop_price.unwrap();
        let ulp_tp = sig_ulp.take_profit_price.unwrap();
        let ulp_entry = last_close * 0.9997;
        let ulp_2r = ulp_entry - 2.0 * (ulp_stop - ulp_entry);
        assert!(
            ulp_tp < ulp_2r,
            "ULP fallback short TP ({ulp_tp}) must remain strictly beyond 2R ({ulp_2r})"
        );
    }

    #[test]
    fn test_liquidity_sweep_evaluates_after_21_bar_warmup_without_ema50_delay() {
        let mut bars = Vec::new();
        for i in 0..21 {
            let base = 100.0 + ((i % 4) as f64 - 1.5) * 0.4;
            let mut b = make_bar(i * 60_000, base, base + 1.0, 98.5, base + 0.1);
            b.volume = 100.0;
            bars.push(b);
        }
        let mut sweep_low_bar = make_bar(21 * 60_000, 98.8, 99.6, 97.2, 99.3);
        sweep_low_bar.volume = 180.0;
        bars.push(sweep_low_bar);

        let sig_point = evaluate_signal_at(
            StrategyPreset::LiquiditySweepStructure,
            &bars,
            21,
            None,
            0.0,
            0,
        );
        assert_eq!(sig_point.action, SignalAction::OpenLong);
        let pre = PrecomputedIndicators::new(&bars);
        let sig_pre = evaluate_signal_with_indicators(
            StrategyPreset::LiquiditySweepStructure,
            &bars,
            21,
            &pre,
            None,
            0.0,
            0,
            None,
        );
        assert_eq!(sig_pre, sig_point);
    }
}
