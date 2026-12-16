use crate::{
    deserialize_unit_enum_with_fallback, finite_or, finite_or_zero, AlertCategory, AlertEvent,
    AlertSeverity,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
#[cfg(feature = "ts-export")]
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum WatchTier {
    #[default]
    VipSubSecond,
    StandardSilent,
}

impl<'de> Deserialize<'de> for WatchTier {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_unit_enum_with_fallback(
            deserializer,
            &[
                ("VipSubSecond", Self::VipSubSecond),
                ("StandardSilent", Self::StandardSilent),
            ],
            Self::StandardSilent,
            "WatchTier",
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum PortfolioStatus {
    #[default]
    Active,
    Closed,
}

impl<'de> Deserialize<'de> for PortfolioStatus {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_unit_enum_with_fallback(
            deserializer,
            &[("Active", Self::Active), ("Closed", Self::Closed)],
            Self::Active,
            "PortfolioStatus",
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum PositionSideLabel {
    #[default]
    Long,
    Short,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct RawOrderFill {
    pub symbol: String,
    pub side: String,
    pub position_side: String,
    pub executed_qty: f64,
    pub avg_price: f64,
    pub total_pnl: f64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub order_time_ms: i64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub order_update_time_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct RawPositionHistory {
    pub symbol: String,
    pub side: String,
    pub status: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub opened_ms: i64,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub closed_ms: Option<i64>,
    pub avg_cost: f64,
    pub avg_close_price: f64,
    pub closing_pnl: f64,
    pub max_open_interest: f64,
    pub closed_volume: f64,
    pub leverage: Option<u32>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub update_time_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct TraderPosition {
    pub symbol: String,
    pub side: PositionSideLabel,
    pub qty: f64,
    pub entry_price: f64,
    pub mark_price: f64,
    pub unrealized_pnl: f64,
    pub roe_pct: f64,
    pub leverage: Option<u32>,
    pub leverage_inferred: bool,
    pub is_hidden_penetrated: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ThreeTierLeverage {
    pub static_wallet_usdt: f64,
    pub dynamic_equity_usdt: f64,
    pub total_notional_usdt: f64,
    pub total_unrealized_pnl_usdt: f64,
    pub nominal_leverage: Option<f64>,
    pub effective_leverage: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum TimelineActionKind {
    #[default]
    OpenEntry,
    AddPosition,
    ReduceTakeProfit,
    ReduceStopLoss,
    FullClose,
}

impl<'de> Deserialize<'de> for TimelineActionKind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_unit_enum_with_fallback(
            deserializer,
            &[
                ("OpenEntry", Self::OpenEntry),
                ("AddPosition", Self::AddPosition),
                ("ReduceTakeProfit", Self::ReduceTakeProfit),
                ("ReduceStopLoss", Self::ReduceStopLoss),
                ("FullClose", Self::FullClose),
            ],
            Self::OpenEntry,
            "TimelineActionKind",
        )
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct TimelineNode {
    pub id: String,
    pub symbol: String,
    pub side: PositionSideLabel,
    pub action: TimelineActionKind,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub start_time_ms: i64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub end_time_ms: i64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub fill_count: usize,
    pub total_qty: f64,
    pub avg_price: f64,
    pub realized_pnl: f64,
    pub qty_before: f64,
    pub qty_after: f64,
    pub avg_cost_after: f64,
}

fn parse_history_side(raw: &str) -> Option<PositionSideLabel> {
    if raw.eq_ignore_ascii_case("long") {
        Some(PositionSideLabel::Long)
    } else if raw.eq_ignore_ascii_case("short") {
        Some(PositionSideLabel::Short)
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy)]
struct RunningLeg {
    qty: f64,
    avg_cost: f64,
}

fn resolve_fill_leg_and_is_open(
    fill: &RawOrderFill,
    long_qty: f64,
    short_qty: f64,
    both_active_hint: Option<PositionSideLabel>,
) -> Option<(PositionSideLabel, bool)> {
    let side_up = fill.side.trim().to_ascii_uppercase();
    let pside_up = fill.position_side.trim().to_ascii_uppercase();

    match (pside_up.as_str(), side_up.as_str()) {
        ("LONG", "BUY") => Some((PositionSideLabel::Long, true)),
        ("LONG", "SELL") => Some((PositionSideLabel::Long, false)),
        ("SHORT", "SELL") => Some((PositionSideLabel::Short, true)),
        ("SHORT", "BUY") => Some((PositionSideLabel::Short, false)),
        (_, "BUY") => {
            if short_qty > 1e-8
                || finite_or_zero(fill.total_pnl).abs() > 1e-8
                || (long_qty <= 1e-8 && both_active_hint == Some(PositionSideLabel::Short))
            {
                Some((PositionSideLabel::Short, false))
            } else {
                Some((PositionSideLabel::Long, true))
            }
        }
        (_, "SELL") => {
            if long_qty > 1e-8
                || finite_or_zero(fill.total_pnl).abs() > 1e-8
                || (short_qty <= 1e-8 && both_active_hint == Some(PositionSideLabel::Long))
            {
                Some((PositionSideLabel::Long, false))
            } else {
                Some((PositionSideLabel::Short, true))
            }
        }
        _ => None,
    }
}

fn opposite_side(side: PositionSideLabel) -> PositionSideLabel {
    match side {
        PositionSideLabel::Long => PositionSideLabel::Short,
        PositionSideLabel::Short => PositionSideLabel::Long,
    }
}

/// Shared fallback leverage used for ROE% calculation when the API omits explicit leverage.
pub fn default_roe_leverage(leverage: Option<u32>) -> f64 {
    leverage.filter(|&l| l > 0).unwrap_or(10) as f64
}

pub fn reconstruct_hidden_positions(
    orders: &[RawOrderFill],
    pos_history: &[RawPositionHistory],
    mark_prices: &HashMap<String, f64>,
) -> Vec<TraderPosition> {
    let upper_marks: HashMap<String, f64> = mark_prices
        .iter()
        .filter_map(|(k, &v)| {
            let sym = k.trim().to_ascii_uppercase();
            (!sym.is_empty() && v.is_finite() && v > 0.0).then_some((sym, v))
        })
        .collect();

    let mut last_all_closed: HashMap<(String, PositionSideLabel), i64> = HashMap::new();
    let mut last_all_closed_sym: HashMap<String, i64> = HashMap::new();
    let mut all_closed_by_sym: HashMap<String, Vec<(i64, PositionSideLabel, &RawPositionHistory)>> =
        HashMap::new();
    let mut active_partial: HashMap<(String, PositionSideLabel), &RawPositionHistory> =
        HashMap::new();
    let mut inferred_lev_by_leg: HashMap<(String, PositionSideLabel), (i64, u32)> = HashMap::new();
    let mut inferred_lev_by_sym: HashMap<String, (i64, u32)> = HashMap::new();

    for ph in pos_history {
        let Some(side) = parse_history_side(&ph.side) else {
            continue;
        };
        let sym = ph.symbol.trim().to_ascii_uppercase();
        if sym.is_empty() {
            continue;
        }
        let ts = ph.closed_ms.unwrap_or(ph.update_time_ms);

        if let Some(lev) = ph.leverage.filter(|&l| l > 0) {
            let entry = inferred_lev_by_leg
                .entry((sym.clone(), side))
                .or_insert((i64::MIN, lev));
            if ts >= entry.0 {
                *entry = (ts, lev);
            }
            let sym_entry = inferred_lev_by_sym
                .entry(sym.clone())
                .or_insert((i64::MIN, lev));
            if ts >= sym_entry.0 {
                *sym_entry = (ts, lev);
            }
        }

        if ph.status.eq_ignore_ascii_case("All Closed") {
            let sym_anchor = last_all_closed_sym.entry(sym.clone()).or_insert(i64::MIN);
            if ts > *sym_anchor {
                *sym_anchor = ts;
            }
            let anchor = last_all_closed.entry((sym.clone(), side)).or_insert(i64::MIN);
            if ts > *anchor {
                *anchor = ts;
            }
            all_closed_by_sym.entry(sym).or_default().push((ts, side, ph));
        } else if ph.closed_ms.is_none() {
            let slot = active_partial.entry((sym, side));
            match slot {
                std::collections::hash_map::Entry::Vacant(v) => {
                    v.insert(ph);
                }
                std::collections::hash_map::Entry::Occupied(mut o) => {
                    if ph.update_time_ms >= o.get().update_time_ms {
                        o.insert(ph);
                    }
                }
            }
        }
    }

    let mut sorted: Vec<&RawOrderFill> = orders
        .iter()
        .filter(|o| {
            o.executed_qty.is_finite()
                && o.executed_qty > 0.0
                && o.avg_price.is_finite()
                && o.avg_price > 0.0
        })
        .collect();
    sorted.sort_by_key(|o| (o.order_update_time_ms, o.order_time_ms));

    // In one-way (`BOTH`) mode, a single order at `closed_ms == T` can close an old position (`All Closed`)
    // AND reverse into a new opposite position with the remaining quantity. Track the remaining quantity
    // of the latest `All Closed` record per symbol so same-ms reversal fills preserve the new leg without
    // resurrecting pre-anchor aged-out fills.
    let mut both_pending_close_at_t: HashMap<String, (i64, PositionSideLabel, f64)> = HashMap::new();
    for (sym, mut records) in all_closed_by_sym {
        records.sort_by_key(|(ts, _, ph)| (*ts, ph.opened_ms, ph.update_time_ms));
        let Some(&(t_max, closed_side, _)) = records.last() else {
            continue;
        };
        let prev_ts = records
            .iter()
            .filter(|(ts, _, _)| *ts < t_max)
            .map(|(ts, _, _)| *ts)
            .max()
            .unwrap_or(i64::MIN);
        let at_tmax_same_side: Vec<&RawPositionHistory> = records
            .iter()
            .filter(|(ts, side, _)| *ts == t_max && *side == closed_side)
            .map(|(_, _, ph)| *ph)
            .collect();
        let closed_total: f64 = at_tmax_same_side
            .iter()
            .map(|ph| {
                if ph.closed_volume.is_finite() && ph.closed_volume > 0.0 {
                    ph.closed_volume
                } else if ph.max_open_interest.is_finite() && ph.max_open_interest > 0.0 {
                    ph.max_open_interest
                } else {
                    0.0
                }
            })
            .sum();
        if closed_total <= 1e-8 {
            continue;
        }
        let min_opened_ms = at_tmax_same_side
            .iter()
            .filter(|ph| ph.opened_ms > 0)
            .map(|ph| ph.opened_ms)
            .min()
            .unwrap_or(0);
        let close_order_side = match closed_side {
            PositionSideLabel::Short => "BUY",
            PositionSideLabel::Long => "SELL",
        };
        let prior_closes: f64 = sorted
            .iter()
            .filter(|fill| {
                fill.symbol.trim().eq_ignore_ascii_case(&sym)
                    && fill.order_update_time_ms > prev_ts
                    && (min_opened_ms <= 0 || fill.order_update_time_ms >= min_opened_ms)
                    && fill.order_update_time_ms < t_max
                    && fill.side.trim().eq_ignore_ascii_case(close_order_side)
                    && (fill.position_side.trim().eq_ignore_ascii_case("BOTH")
                        || parse_history_side(fill.position_side.trim()) == Some(closed_side))
            })
            .map(|fill| fill.executed_qty)
            .sum();
        let pending = (closed_total - prior_closes).max(0.0);
        both_pending_close_at_t.insert(sym, (t_max, closed_side, pending));
    }

    let mut legs: HashMap<(String, PositionSideLabel), RunningLeg> = HashMap::new();
    let mut earliest_open_ms: HashMap<(String, PositionSideLabel), i64> = HashMap::new();
    let mut earliest_open_order_ms: HashMap<(String, PositionSideLabel), i64> = HashMap::new();
    let mut window_open_qty: HashMap<(String, PositionSideLabel), f64> = HashMap::new();

    for fill in &sorted {
        let sym = fill.symbol.trim().to_ascii_uppercase();
        if sym.is_empty() {
            continue;
        }
        let is_both = fill.position_side.trim().eq_ignore_ascii_case("BOTH");
        let mut both_post_close_at_t = false;
        if is_both {
            if let Some((t_max, closed_side, pending_close)) =
                both_pending_close_at_t.get_mut(&sym)
            {
                if fill.order_update_time_ms < *t_max {
                    continue;
                }
                if fill.order_update_time_ms == *t_max {
                    if *pending_close > 1e-8 {
                        let is_closing_dir = match *closed_side {
                            PositionSideLabel::Short => {
                                fill.side.trim().eq_ignore_ascii_case("BUY")
                            }
                            PositionSideLabel::Long => {
                                fill.side.trim().eq_ignore_ascii_case("SELL")
                            }
                        };
                        if !is_closing_dir {
                            continue;
                        }
                        let used = fill.executed_qty.min(*pending_close);
                        *pending_close -= used;
                        let remainder = fill.executed_qty - used;
                        if remainder <= 1e-8 {
                            continue;
                        }
                        let opp = opposite_side(*closed_side);
                        if last_all_closed
                            .get(&(sym.clone(), opp))
                            .is_some_and(|&ct| fill.order_update_time_ms <= ct)
                        {
                            continue;
                        }
                        earliest_open_ms
                            .entry((sym.clone(), opp))
                            .and_modify(|e| *e = (*e).min(fill.order_update_time_ms))
                            .or_insert(fill.order_update_time_ms);
                        if fill.order_time_ms > 0 {
                            let open_order_ts = fill.order_time_ms.min(fill.order_update_time_ms);
                            earliest_open_order_ms
                                .entry((sym.clone(), opp))
                                .and_modify(|e| *e = (*e).min(open_order_ts))
                                .or_insert(open_order_ts);
                        }
                        *window_open_qty.entry((sym.clone(), opp)).or_insert(0.0) += remainder;
                        let leg = legs.entry((sym, opp)).or_insert(RunningLeg {
                            qty: 0.0,
                            avg_cost: 0.0,
                        });
                        let new_qty = leg.qty + remainder;
                        leg.avg_cost = if new_qty > 1e-12 {
                            (leg.qty * leg.avg_cost + remainder * fill.avg_price) / new_qty
                        } else {
                            fill.avg_price
                        };
                        leg.qty = new_qty;
                        continue;
                    }
                    both_post_close_at_t = true;
                }
            } else if let Some(&sym_closed_ts) = last_all_closed_sym.get(&sym) {
                if fill.order_update_time_ms <= sym_closed_ts {
                    continue;
                }
            }
        }

        let l_qty = legs
            .get(&(sym.clone(), PositionSideLabel::Long))
            .map(|l| l.qty)
            .unwrap_or(0.0);
        let s_qty = legs
            .get(&(sym.clone(), PositionSideLabel::Short))
            .map(|l| l.qty)
            .unwrap_or(0.0);

        let both_active_hint = if is_both
            && l_qty <= 1e-8
            && s_qty <= 1e-8
            && finite_or_zero(fill.total_pnl).abs() <= 1e-8
        {
            let active_long = active_partial
                .get(&(sym.clone(), PositionSideLabel::Long))
                .filter(|ph| {
                    let closed_anchor = last_all_closed
                        .get(&(sym.clone(), PositionSideLabel::Long))
                        .copied()
                        .unwrap_or(i64::MIN);
                    ph.update_time_ms > closed_anchor
                        && (ph.opened_ms <= 0 || fill.order_update_time_ms >= ph.opened_ms)
                        && fill.order_update_time_ms <= ph.update_time_ms
                });
            let active_short = active_partial
                .get(&(sym.clone(), PositionSideLabel::Short))
                .filter(|ph| {
                    let closed_anchor = last_all_closed
                        .get(&(sym.clone(), PositionSideLabel::Short))
                        .copied()
                        .unwrap_or(i64::MIN);
                    ph.update_time_ms > closed_anchor
                        && (ph.opened_ms <= 0 || fill.order_update_time_ms >= ph.opened_ms)
                        && fill.order_update_time_ms <= ph.update_time_ms
                });
            match (active_long, active_short) {
                (Some(_), None) => Some(PositionSideLabel::Long),
                (None, Some(_)) => Some(PositionSideLabel::Short),
                _ => None,
            }
        } else {
            None
        };

        let Some((leg_side, is_open)) =
            resolve_fill_leg_and_is_open(fill, l_qty, s_qty, both_active_hint)
        else {
            continue;
        };

        if !both_post_close_at_t {
            if let Some(&closed_ts) = last_all_closed.get(&(sym.clone(), leg_side)) {
                if fill.order_update_time_ms <= closed_ts {
                    continue;
                }
            }
        } else if last_all_closed
            .get(&(sym.clone(), leg_side))
            .is_some_and(|&ct| fill.order_update_time_ms < ct)
        {
            continue;
        }

        if is_open {
            earliest_open_ms
                .entry((sym.clone(), leg_side))
                .and_modify(|e| *e = (*e).min(fill.order_update_time_ms))
                .or_insert(fill.order_update_time_ms);
            if fill.order_time_ms > 0 {
                let open_order_ts = fill.order_time_ms.min(fill.order_update_time_ms);
                earliest_open_order_ms
                    .entry((sym.clone(), leg_side))
                    .and_modify(|e| *e = (*e).min(open_order_ts))
                    .or_insert(open_order_ts);
            }
            *window_open_qty.entry((sym.clone(), leg_side)).or_insert(0.0) += fill.executed_qty;
            let leg = legs.entry((sym, leg_side)).or_insert(RunningLeg {
                qty: 0.0,
                avg_cost: 0.0,
            });
            let (new_qty, new_avg) =
                safe_weighted_avg(leg.qty, leg.avg_cost, fill.executed_qty, fill.avg_price);
            leg.avg_cost = new_avg;
            leg.qty = new_qty;
        } else {
            let prev_qty = legs
                .get(&(sym.clone(), leg_side))
                .map(|l| l.qty)
                .unwrap_or(0.0);
            if is_both && prev_qty > 1e-8 && fill.executed_qty > prev_qty + 1e-8 {
                let remainder = fill.executed_qty - prev_qty;
                legs.insert(
                    (sym.clone(), leg_side),
                    RunningLeg {
                        qty: 0.0,
                        avg_cost: 0.0,
                    },
                );
                let opp = opposite_side(leg_side);
                earliest_open_ms
                    .entry((sym.clone(), opp))
                    .and_modify(|e| *e = (*e).min(fill.order_update_time_ms))
                    .or_insert(fill.order_update_time_ms);
                if fill.order_time_ms > 0 {
                    let open_order_ts = fill.order_time_ms.min(fill.order_update_time_ms);
                    earliest_open_order_ms
                        .entry((sym.clone(), opp))
                        .and_modify(|e| *e = (*e).min(open_order_ts))
                        .or_insert(open_order_ts);
                }
                *window_open_qty.entry((sym.clone(), opp)).or_insert(0.0) += remainder;
                legs.insert(
                    (sym, opp),
                    RunningLeg {
                        qty: remainder,
                        avg_cost: fill.avg_price,
                    },
                );
            } else {
                let leg = legs.entry((sym, leg_side)).or_insert(RunningLeg {
                    qty: 0.0,
                    avg_cost: 0.0,
                });
                leg.qty = (leg.qty - fill.executed_qty).max(0.0);
                if leg.qty <= 1e-8 {
                    leg.qty = 0.0;
                    leg.avg_cost = 0.0;
                }
            }
        }
    }

    // Rescue aged-out open positions (>60d / >page limit) calibrated by active "Partially Closed" history,
    // including post-anchor BOTH-mode breakeven closes and additions.
    for ((sym, side), ph) in &active_partial {
        let closed_anchor = last_all_closed
            .get(&(sym.clone(), *side))
            .copied()
            .unwrap_or(i64::MIN);
        if ph.update_time_ms <= closed_anchor {
            continue;
        }
        let first_ts = earliest_open_ms.get(&(sym.clone(), *side)).copied();
        let first_order_ts = earliest_open_order_ms.get(&(sym.clone(), *side)).copied();
        let window_qty = window_open_qty
            .get(&(sym.clone(), *side))
            .copied()
            .unwrap_or(0.0);
        let has_full_window_replay =
            ph.max_open_interest > 0.0 && window_qty + 1e-6 >= ph.max_open_interest;
        let has_pre_anchor_open = if ph.opened_ms > 0 {
            first_ts.is_some_and(|t| t <= ph.opened_ms)
                || (has_full_window_replay && first_order_ts.is_some_and(|t| t <= ph.opened_ms))
        } else {
            first_ts.is_some_and(|t| t < ph.update_time_ms) || has_full_window_replay
        };
        if has_pre_anchor_open {
            continue;
        }

        let max_oi = if ph.max_open_interest.is_finite() && ph.max_open_interest > 0.0 {
            ph.max_open_interest
        } else {
            0.0
        };
        if max_oi <= 1e-8 || !ph.avg_cost.is_finite() || ph.avg_cost <= 0.0 {
            continue;
        }

        // Reconstruct pre-window base qty from in-window trajectory up to `ph.update_time_ms`
        // so multi-round cycling (`closed_volume >= max_open_interest`) and add-after-reduce
        // sequences (`Open 50 -> Close 30 -> Add 40`) do not undercount or drop open bases.
        let mut running_delta = 0.0_f64;
        let mut min_delta = 0.0_f64;
        let mut max_delta = 0.0_f64;
        let mut window_close_qty = 0.0_f64;
        let mut saw_both_in_window = false;
        let mut pre_update_fills: Vec<(&RawOrderFill, bool)> = Vec::new();
        let mut post_update_close_qty = 0.0_f64;

        for fill in &sorted {
            let fill_sym = fill.symbol.trim().to_ascii_uppercase();
            if fill_sym != *sym || fill.order_update_time_ms <= closed_anchor {
                continue;
            }
            let is_both = fill.position_side.trim().eq_ignore_ascii_case("BOTH");
            let pside = parse_history_side(fill.position_side.trim());
            if !is_both && pside.is_some_and(|s| s != *side) {
                continue;
            }
            let side_up = fill.side.trim().to_ascii_uppercase();
            let is_open_dir = match (*side, side_up.as_str()) {
                (PositionSideLabel::Long, "BUY") | (PositionSideLabel::Short, "SELL") => true,
                (PositionSideLabel::Long, "SELL") | (PositionSideLabel::Short, "BUY") => false,
                _ => continue,
            };
            if fill.order_update_time_ms <= ph.update_time_ms {
                if ph.opened_ms > 0 && fill.order_update_time_ms < ph.opened_ms {
                    continue;
                }
                if is_both {
                    saw_both_in_window = true;
                }
                if is_open_dir {
                    let next = running_delta + fill.executed_qty;
                    if next.is_finite() {
                        running_delta = next;
                    }
                } else {
                    let next = running_delta - fill.executed_qty;
                    if next.is_finite() {
                        running_delta = next;
                    }
                    let next_close = window_close_qty + fill.executed_qty;
                    if next_close.is_finite() {
                        window_close_qty = next_close;
                    }
                }
                min_delta = min_delta.min(running_delta);
                max_delta = max_delta.max(running_delta);
                pre_update_fills.push((fill, is_open_dir));
            } else if !is_open_dir {
                let next_post = post_update_close_qty + fill.executed_qty;
                if next_post.is_finite() {
                    post_update_close_qty = next_post;
                }
            }
        }

        let min_base = (-min_delta).max(0.0);
        let max_base = finite_or_zero((max_oi - max_delta).max(min_base));
        let pre_window_closes = finite_or_zero((ph.closed_volume.max(0.0) - window_close_qty).max(0.0));
        let mut base_before_window =
            finite_or_zero((max_oi - pre_window_closes).clamp(min_base, max_base));
        if base_before_window + running_delta <= 1e-8 {
            // `Partially Closed` proves remaining qty at `ph.update_time_ms` is > 0 even when
            // multi-round cycling pushed `closed_volume >= max_open_interest` and fills aged out.
            let fallback_at_update = if post_update_close_qty > 1e-8 {
                post_update_close_qty.min(max_oi)
            } else {
                (max_oi * 0.5).max(1e-6)
            };
            base_before_window =
                finite_or_zero((fallback_at_update - running_delta).clamp(min_base, max_base));
        }

        let mut cur_side = *side;
        let mut rescued = RunningLeg {
            qty: base_before_window,
            avg_cost: ph.avg_cost,
        };
        for (fill, is_open_dir) in pre_update_fills {
            if is_open_dir {
                let (new_qty, new_avg) = safe_weighted_avg(
                    rescued.qty,
                    rescued.avg_cost,
                    fill.executed_qty,
                    fill.avg_price,
                );
                rescued.avg_cost = new_avg;
                rescued.qty = new_qty;
            } else {
                rescued.qty = (rescued.qty - fill.executed_qty).max(0.0);
                if rescued.qty <= 1e-8 {
                    rescued.qty = 0.0;
                    rescued.avg_cost = 0.0;
                }
            }
        }
        if rescued.qty <= 1e-8 {
            continue;
        }
        let mut has_flipped = false;
        let mut saw_both_fill = saw_both_in_window;

        for fill in &sorted {
            let fill_sym = fill.symbol.trim().to_ascii_uppercase();
            if fill_sym != *sym || fill.order_update_time_ms <= ph.update_time_ms {
                continue;
            }
            let (l_qty, s_qty) = match cur_side {
                PositionSideLabel::Long => (rescued.qty, 0.0),
                PositionSideLabel::Short => (0.0, rescued.qty),
            };
            let Some((f_side, is_open)) = resolve_fill_leg_and_is_open(fill, l_qty, s_qty, None)
            else {
                continue;
            };
            let is_both = fill.position_side.trim().eq_ignore_ascii_case("BOTH");
            if is_both {
                saw_both_fill = true;
            }
            if f_side != cur_side {
                if is_open && is_both && rescued.qty <= 1e-8 {
                    cur_side = f_side;
                    rescued = RunningLeg {
                        qty: fill.executed_qty,
                        avg_cost: fill.avg_price,
                    };
                    has_flipped = true;
                }
                continue;
            }
            if is_open {
                let (new_qty, new_avg) = safe_weighted_avg(
                    rescued.qty,
                    rescued.avg_cost,
                    fill.executed_qty,
                    fill.avg_price,
                );
                rescued.avg_cost = new_avg;
                rescued.qty = new_qty;
            } else if is_both && rescued.qty > 1e-8 && fill.executed_qty > rescued.qty + 1e-8 {
                let remainder = fill.executed_qty - rescued.qty;
                cur_side = opposite_side(cur_side);
                rescued = RunningLeg {
                    qty: remainder,
                    avg_cost: fill.avg_price,
                };
                has_flipped = true;
            } else {
                rescued.qty = (rescued.qty - fill.executed_qty).max(0.0);
                if rescued.qty <= 1e-8 {
                    rescued.qty = 0.0;
                    rescued.avg_cost = 0.0;
                }
            }
        }

        if has_flipped || saw_both_fill {
            legs.remove(&(sym.clone(), PositionSideLabel::Long));
            legs.remove(&(sym.clone(), PositionSideLabel::Short));
            if rescued.qty > 1e-8 {
                legs.insert((sym.clone(), cur_side), rescued);
            }
        } else if rescued.qty > 1e-8 {
            legs.insert((sym.clone(), *side), rescued);
        } else {
            legs.remove(&(sym.clone(), *side));
        }
    }

    let mut out: Vec<TraderPosition> = legs
        .into_iter()
        .filter(|(_, leg)| {
            leg.qty.is_finite() && leg.qty > 1e-8 && leg.avg_cost.is_finite() && leg.avg_cost > 0.0
        })
        .map(|((symbol, side), leg)| {
            // Strictly use the replayed Binance Futures moving entry price (never overwrite with
            // lifetime cumulative position-history.avgCost, which includes already-closed fills).
            let entry_price = leg.avg_cost;

            let mark_price = upper_marks
                .get(&symbol)
                .copied()
                .filter(|&m| m.is_finite() && m > 0.0)
                .unwrap_or(entry_price);

            let unrealized_pnl = finite_or_zero(match side {
                PositionSideLabel::Long => leg.qty * (mark_price - entry_price),
                PositionSideLabel::Short => leg.qty * (entry_price - mark_price),
            });

            let leverage = inferred_lev_by_leg
                .get(&(symbol.clone(), side))
                .map(|x| x.1)
                .or_else(|| inferred_lev_by_sym.get(&symbol).map(|x| x.1));

            let eff_lev = default_roe_leverage(leverage);
            let init_margin = (leg.qty * entry_price) / eff_lev;
            let roe_pct = if init_margin.is_finite() && init_margin > 1e-8 {
                finite_or_zero(unrealized_pnl / init_margin * 100.0)
            } else {
                0.0
            };

            TraderPosition {
                symbol,
                side,
                qty: leg.qty,
                entry_price,
                mark_price,
                unrealized_pnl,
                roe_pct,
                leverage,
                leverage_inferred: true,
                is_hidden_penetrated: true,
            }
        })
        .collect();

    out.sort_by(|a, b| {
        let na = finite_or_zero(crate::compute_futures_notional_usdt(
            &a.symbol,
            a.mark_price,
            a.qty.abs(),
        ));
        let nb = finite_or_zero(crate::compute_futures_notional_usdt(
            &b.symbol,
            b.mark_price,
            b.qty.abs(),
        ));
        nb.partial_cmp(&na).unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

pub fn compute_three_tier_leverage(
    margin_balance_usdt: f64,
    positions: &[TraderPosition],
) -> ThreeTierLeverage {
    const MIN_EQUITY_FOR_LEVERAGE_USDT: f64 = 0.01;
    let total_notional_usdt: f64 = finite_or_zero(
        positions
            .iter()
            .filter_map(|p| {
                if !p.qty.is_finite() {
                    return None;
                }
                let ref_px = if p.mark_price.is_finite() && p.mark_price > 0.0 {
                    p.mark_price
                } else if p.entry_price.is_finite() && p.entry_price > 0.0 {
                    p.entry_price
                } else {
                    return None;
                };
                let notional =
                    crate::compute_futures_notional_usdt(&p.symbol, ref_px, p.qty.abs()).abs();
                notional.is_finite().then_some(notional)
            })
            .sum(),
    );
    let total_unrealized_pnl_usdt: f64 = finite_or_zero(
        positions
            .iter()
            .map(|p| p.unrealized_pnl)
            .filter(|v| v.is_finite())
            .sum(),
    );

    if !margin_balance_usdt.is_finite() {
        return ThreeTierLeverage {
            static_wallet_usdt: 0.0,
            dynamic_equity_usdt: 0.0,
            total_notional_usdt,
            total_unrealized_pnl_usdt,
            nominal_leverage: None,
            effective_leverage: None,
        };
    }

    // Empirically verified on Binance Copy-Trading: `detail.marginBalance` ALREADY includes `unrealizedProfit`.
    let dynamic_equity_usdt = margin_balance_usdt.max(0.0);
    let static_wallet_raw = margin_balance_usdt - total_unrealized_pnl_usdt;

    let (effective_leverage, nominal_leverage) = if total_notional_usdt <= 1e-8 {
        (Some(0.0), Some(0.0))
    } else {
        let eff = if dynamic_equity_usdt > MIN_EQUITY_FOR_LEVERAGE_USDT {
            let v = total_notional_usdt / dynamic_equity_usdt;
            v.is_finite().then_some(v)
        } else {
            None
        };
        let nom = if static_wallet_raw > MIN_EQUITY_FOR_LEVERAGE_USDT && static_wallet_raw.is_finite()
        {
            let v = total_notional_usdt / static_wallet_raw;
            v.is_finite().then_some(v)
        } else {
            None
        };
        (eff, nom)
    };

    ThreeTierLeverage {
        static_wallet_usdt: if static_wallet_raw.is_finite() {
            static_wallet_raw.max(0.0)
        } else {
            0.0
        },
        dynamic_equity_usdt,
        total_notional_usdt,
        total_unrealized_pnl_usdt,
        nominal_leverage,
        effective_leverage,
    }
}

fn is_entry_kind(kind: TimelineActionKind) -> bool {
    matches!(
        kind,
        TimelineActionKind::OpenEntry | TimelineActionKind::AddPosition
    )
}

/// Weighted average `((q1 * p1) + (q2 * p2)) / (q1 + q2)` guarded against intermediate
/// `q * p` overflow to `Infinity` and `total_qty` overflow.
fn safe_weighted_avg(q1: f64, p1: f64, q2: f64, p2: f64) -> (f64, f64) {
    let raw_total = q1 + q2;
    let total_qty = finite_or(raw_total, finite_or_zero(q1.max(q2)));
    if total_qty <= 1e-12 {
        return (total_qty, finite_or_zero(p2));
    }
    let direct = (q1 * p1 + q2 * p2) / raw_total;
    let avg = if direct.is_finite() {
        direct
    } else if raw_total.is_finite() {
        finite_or(p1 + (p2 - p1) * (q2 / raw_total), finite_or_zero(p2))
    } else {
        finite_or_zero(p2)
    };
    (total_qty, avg)
}

#[allow(clippy::too_many_arguments)]
fn push_or_merge_timeline_node(
    nodes: &mut Vec<TimelineNode>,
    id_suffix: String,
    sym: String,
    side: PositionSideLabel,
    step_action: TimelineActionKind,
    ts: i64,
    step_qty: f64,
    avg_price: f64,
    step_pnl: f64,
    qty_before: f64,
    qty_after: f64,
    avg_cost_after: f64,
    merge_window_ms: i64,
) {
    let safe_step_qty = finite_or_zero(step_qty);
    let safe_avg_price = finite_or_zero(avg_price);
    let safe_step_pnl = finite_or_zero(step_pnl);
    let safe_qty_before = finite_or_zero(qty_before);
    let safe_qty_after = finite_or_zero(qty_after);
    let safe_avg_cost_after = finite_or_zero(avg_cost_after);

    if let Some(prev) = nodes.last_mut().filter(|prev| {
        prev.symbol == sym
            && prev.side == side
            && is_entry_kind(prev.action) == is_entry_kind(step_action)
            && ts.saturating_sub(prev.end_time_ms) <= merge_window_ms
            && (prev.total_qty + safe_step_qty).is_finite()
            && (prev.realized_pnl + safe_step_pnl).is_finite()
    }) {
        let (combined_qty, merged_avg) =
            safe_weighted_avg(prev.total_qty, prev.avg_price, safe_step_qty, safe_avg_price);
        prev.avg_price = merged_avg;
        prev.total_qty = combined_qty;
        prev.realized_pnl = finite_or(prev.realized_pnl + safe_step_pnl, prev.realized_pnl);
        prev.fill_count += 1;
        prev.end_time_ms = ts;
        prev.qty_after = safe_qty_after;
        prev.avg_cost_after = safe_avg_cost_after;
        if !is_entry_kind(prev.action) {
            if prev.qty_before > 1e-8 && safe_qty_after <= 1e-8 {
                prev.action = TimelineActionKind::FullClose;
            } else if prev.realized_pnl >= 0.0 {
                prev.action = TimelineActionKind::ReduceTakeProfit;
            } else {
                prev.action = TimelineActionKind::ReduceStopLoss;
            }
        }
    } else {
        nodes.push(TimelineNode {
            id: format!("tl-{sym}-{ts}-{id_suffix}"),
            symbol: sym,
            side,
            action: step_action,
            start_time_ms: ts,
            end_time_ms: ts,
            fill_count: 1,
            total_qty: safe_step_qty,
            avg_price: safe_avg_price,
            realized_pnl: safe_step_pnl,
            qty_before: safe_qty_before,
            qty_after: safe_qty_after,
            avg_cost_after: safe_avg_cost_after,
        });
    }
}

pub fn build_operation_timeline(orders: &[RawOrderFill], merge_window_ms: i64) -> Vec<TimelineNode> {
    let mut sorted: Vec<&RawOrderFill> = orders
        .iter()
        .filter(|o| {
            o.executed_qty.is_finite()
                && o.executed_qty > 0.0
                && o.avg_price.is_finite()
                && o.avg_price > 0.0
        })
        .collect();
    sorted.sort_by_key(|o| (o.order_update_time_ms, o.order_time_ms));

    let mut legs: HashMap<(String, PositionSideLabel), RunningLeg> = HashMap::new();
    let mut nodes: Vec<TimelineNode> = Vec::new();

    for (idx, fill) in sorted.into_iter().enumerate() {
        let sym = fill.symbol.trim().to_ascii_uppercase();
        if sym.is_empty() {
            continue;
        }
        let step_pnl = if fill.total_pnl.is_finite() {
            fill.total_pnl
        } else {
            0.0
        };
        let is_both = fill.position_side.trim().eq_ignore_ascii_case("BOTH");
        let l_qty = legs
            .get(&(sym.clone(), PositionSideLabel::Long))
            .map(|l| l.qty)
            .unwrap_or(0.0);
        let s_qty = legs
            .get(&(sym.clone(), PositionSideLabel::Short))
            .map(|l| l.qty)
            .unwrap_or(0.0);

        let Some((side, is_open)) = resolve_fill_leg_and_is_open(fill, l_qty, s_qty, None) else {
            continue;
        };

        let ts = fill.order_update_time_ms;

        if is_open {
            let leg = legs.entry((sym.clone(), side)).or_insert(RunningLeg {
                qty: 0.0,
                avg_cost: 0.0,
            });
            let qty_before = leg.qty;
            let (new_qty, new_avg) =
                safe_weighted_avg(leg.qty, leg.avg_cost, fill.executed_qty, fill.avg_price);
            leg.avg_cost = new_avg;
            leg.qty = new_qty;
            let step_action = if qty_before <= 1e-8 {
                TimelineActionKind::OpenEntry
            } else {
                TimelineActionKind::AddPosition
            };
            let qty_after = leg.qty;
            let avg_cost_after = leg.avg_cost;

            push_or_merge_timeline_node(
                &mut nodes,
                idx.to_string(),
                sym,
                side,
                step_action,
                ts,
                fill.executed_qty,
                fill.avg_price,
                step_pnl,
                qty_before,
                qty_after,
                avg_cost_after,
                merge_window_ms,
            );
        } else {
            let qty_before = legs
                .get(&(sym.clone(), side))
                .map(|l| l.qty)
                .unwrap_or(0.0);

            if is_both && qty_before > 1e-8 && fill.executed_qty > qty_before + 1e-8 {
                let remainder = fill.executed_qty - qty_before;
                legs.insert(
                    (sym.clone(), side),
                    RunningLeg {
                        qty: 0.0,
                        avg_cost: 0.0,
                    },
                );
                push_or_merge_timeline_node(
                    &mut nodes,
                    format!("{idx}a"),
                    sym.clone(),
                    side,
                    TimelineActionKind::FullClose,
                    ts,
                    qty_before,
                    fill.avg_price,
                    step_pnl,
                    qty_before,
                    0.0,
                    0.0,
                    merge_window_ms,
                );

                let opp = opposite_side(side);
                legs.insert(
                    (sym.clone(), opp),
                    RunningLeg {
                        qty: remainder,
                        avg_cost: fill.avg_price,
                    },
                );
                push_or_merge_timeline_node(
                    &mut nodes,
                    format!("{idx}b"),
                    sym,
                    opp,
                    TimelineActionKind::OpenEntry,
                    ts,
                    remainder,
                    fill.avg_price,
                    0.0,
                    0.0,
                    remainder,
                    fill.avg_price,
                    merge_window_ms,
                );
            } else {
                let leg = legs.entry((sym.clone(), side)).or_insert(RunningLeg {
                    qty: 0.0,
                    avg_cost: 0.0,
                });
                leg.qty = (leg.qty - fill.executed_qty).max(0.0);
                let step_action = if leg.qty <= 1e-8 {
                    leg.qty = 0.0;
                    leg.avg_cost = 0.0;
                    if qty_before > 1e-8 {
                        TimelineActionKind::FullClose
                    } else if step_pnl >= 0.0 {
                        TimelineActionKind::ReduceTakeProfit
                    } else {
                        TimelineActionKind::ReduceStopLoss
                    }
                } else if step_pnl >= 0.0 {
                    TimelineActionKind::ReduceTakeProfit
                } else {
                    TimelineActionKind::ReduceStopLoss
                };
                let qty_after = leg.qty;
                let avg_cost_after = leg.avg_cost;

                push_or_merge_timeline_node(
                    &mut nodes,
                    idx.to_string(),
                    sym,
                    side,
                    step_action,
                    ts,
                    fill.executed_qty,
                    fill.avg_price,
                    step_pnl,
                    qty_before,
                    qty_after,
                    avg_cost_after,
                    merge_window_ms,
                );
            }
        }
    }

    nodes.reverse();
    nodes
}

pub fn diff_positions_for_alerts(
    portfolio_id: &str,
    nickname: &str,
    prev: &[TraderPosition],
    curr: &[TraderPosition],
    phone_urgent: bool,
    now_ms: i64,
) -> Vec<AlertEvent> {
    use std::collections::HashSet;

    let mut prev_map: HashMap<(String, PositionSideLabel), &TraderPosition> = HashMap::new();
    for p in prev {
        prev_map.insert((p.symbol.clone(), p.side), p);
    }

    let mut curr_map: HashMap<(String, PositionSideLabel), &TraderPosition> = HashMap::new();
    for c in curr {
        curr_map.insert((c.symbol.clone(), c.side), c);
    }

    let severity = if phone_urgent {
        AlertSeverity::CriticalPhone
    } else {
        AlertSeverity::Important
    };

    let mut events = Vec::new();
    let mut flipped_symbols: HashSet<String> = HashSet::new();

    // Detect single-symbol direction flips (Long -> Short or Short -> Long) before open/close diffing.
    let mut all_symbols: HashSet<&str> = HashSet::new();
    for (sym, _) in prev_map.keys() {
        all_symbols.insert(sym.as_str());
    }
    for (sym, _) in curr_map.keys() {
        all_symbols.insert(sym.as_str());
    }
    for symbol in all_symbols {
        let p_long = prev_map.get(&(symbol.to_string(), PositionSideLabel::Long)).copied();
        let p_short = prev_map.get(&(symbol.to_string(), PositionSideLabel::Short)).copied();
        let c_long = curr_map.get(&(symbol.to_string(), PositionSideLabel::Long)).copied();
        let c_short = curr_map.get(&(symbol.to_string(), PositionSideLabel::Short)).copied();

        let flip_pair = match (p_long, p_short, c_long, c_short) {
            (Some(pl), None, None, Some(cs)) => Some(("多", "空", "short", pl, cs)),
            (None, Some(ps), Some(cl), None) => Some(("空", "多", "long", ps, cl)),
            _ => None,
        };
        if let Some((prev_cn, curr_cn, tag, p_pos, c_pos)) = flip_pair {
            flipped_symbols.insert(symbol.to_string());
            let lev_note = match c_pos.leverage.filter(|&l| l > 0) {
                Some(l) => format!(" · {l}x"),
                None => String::new(),
            };
            events.push(AlertEvent {
                id: format!("copy-{portfolio_id}-{symbol}-flip-{tag}-{now_ms}"),
                category: AlertCategory::TraderAction,
                severity,
                cooldown_key: format!("trader:{portfolio_id}:{symbol}:flip"),
                title: format!("[{nickname}] {symbol} 平{prev_cn}反手开{curr_cn} {:.4}", c_pos.qty),
                summary: format!(
                    "原{prev_cn}单 {:.4}（均价 {}）已平仓，新开{curr_cn}单 {:.4}（均价 {} · 标记价 {}{lev_note}）",
                    p_pos.qty,
                    crate::format_smart_price(p_pos.entry_price, None, Some(symbol)),
                    c_pos.qty,
                    crate::format_smart_price(c_pos.entry_price, None, Some(symbol)),
                    crate::format_smart_price(c_pos.mark_price, None, Some(symbol)),
                ),
                symbol: Some(symbol.to_string()),
                timestamp_ms: now_ms,
            });
        }
    }

    for (&(ref symbol, side), c_pos) in &curr_map {
        if flipped_symbols.contains(symbol) {
            continue;
        }
        let side_cn = match side {
            PositionSideLabel::Long => "多",
            PositionSideLabel::Short => "空",
        };
        match prev_map.get(&(symbol.clone(), side)) {
            None => {
                events.push(AlertEvent {
                    id: format!("copy-{portfolio_id}-{symbol}-{side:?}-open-{now_ms}"),
                    category: AlertCategory::TraderAction,
                    severity,
                    cooldown_key: format!("trader:{portfolio_id}:{symbol}:{side:?}:entry"),
                    title: format!("[{nickname}] {symbol} 新开{side_cn} {:.4}", c_pos.qty),
                    summary: format!(
                        "开仓均价 {} · 标记价 {}",
                        crate::format_smart_price(c_pos.entry_price, None, Some(symbol)),
                        crate::format_smart_price(c_pos.mark_price, None, Some(symbol))
                    ),
                    symbol: Some(symbol.clone()),
                    timestamp_ms: now_ms,
                });
            }
            Some(p_pos) => {
                let delta = c_pos.qty - p_pos.qty;
                let eps = (p_pos.qty * 1e-6).max(1e-8);
                if delta > eps {
                    events.push(AlertEvent {
                        id: format!("copy-{portfolio_id}-{symbol}-{side:?}-add-{now_ms}"),
                        category: AlertCategory::TraderAction,
                        severity,
                        cooldown_key: format!("trader:{portfolio_id}:{symbol}:{side:?}:entry"),
                        title: format!("[{nickname}] {symbol} 加仓做{side_cn} +{delta:.4}"),
                        summary: format!(
                            "总持仓 {:.4} -> {:.4} · 最新均价 {}",
                            p_pos.qty,
                            c_pos.qty,
                            crate::format_smart_price(c_pos.entry_price, None, Some(symbol))
                        ),
                        symbol: Some(symbol.clone()),
                        timestamp_ms: now_ms,
                    });
                } else if -delta > eps {
                    let reduced = -delta;
                    events.push(AlertEvent {
                        id: format!("copy-{portfolio_id}-{symbol}-{side:?}-reduce-{now_ms}"),
                        category: AlertCategory::TraderAction,
                        severity,
                        cooldown_key: format!("trader:{portfolio_id}:{symbol}:{side:?}:exit"),
                        title: format!("[{nickname}] {symbol} 减仓{side_cn}单 -{reduced:.4}"),
                        summary: format!(
                            "剩余持仓 {:.4} · 当前浮盈亏 {:+.2} USDT",
                            c_pos.qty, c_pos.unrealized_pnl
                        ),
                        symbol: Some(symbol.clone()),
                        timestamp_ms: now_ms,
                    });
                }

                if let (Some(p_lev), Some(c_lev)) = (p_pos.leverage, c_pos.leverage) {
                    if p_lev > 0 && c_lev > 0 && p_lev != c_lev {
                        events.push(AlertEvent {
                            id: format!("copy-{portfolio_id}-{symbol}-{side:?}-lev-{now_ms}"),
                            category: AlertCategory::TraderAction,
                            severity,
                            cooldown_key: format!("trader:{portfolio_id}:{symbol}:{side:?}:leverage"),
                            title: format!(
                                "[{nickname}] {symbol} 调整{side_cn}单杠杆 {p_lev}x → {c_lev}x"
                            ),
                            summary: format!(
                                "当前持仓 {:.4} · 开仓均价 {} · 标记价 {}",
                                c_pos.qty,
                                crate::format_smart_price(c_pos.entry_price, None, Some(symbol)),
                                crate::format_smart_price(c_pos.mark_price, None, Some(symbol)),
                            ),
                            symbol: Some(symbol.clone()),
                            timestamp_ms: now_ms,
                        });
                    }
                }
            }
        }
    }

    for (&(ref symbol, side), p_pos) in &prev_map {
        if flipped_symbols.contains(symbol) {
            continue;
        }
        if !curr_map.contains_key(&(symbol.clone(), side)) {
            let side_cn = match side {
                PositionSideLabel::Long => "多",
                PositionSideLabel::Short => "空",
            };
            events.push(AlertEvent {
                id: format!("copy-{portfolio_id}-{symbol}-{side:?}-close-{now_ms}"),
                category: AlertCategory::TraderAction,
                severity,
                cooldown_key: format!("trader:{portfolio_id}:{symbol}:{side:?}:exit"),
                title: format!("[{nickname}] {symbol} 清仓平{side_cn} {:.4}", p_pos.qty),
                summary: format!(
                    "原开仓均价 {} 已全部平出",
                    crate::format_smart_price(p_pos.entry_price, None, Some(symbol))
                ),
                symbol: Some(symbol.clone()),
                timestamp_ms: now_ms,
            });
        }
    }

    events
}

#[allow(clippy::too_many_arguments)]
pub fn diff_margin_transfer_for_alert(
    portfolio_id: &str,
    nickname: &str,
    prev_status: PortfolioStatus,
    curr_status: PortfolioStatus,
    prev_margin_balance: f64,
    curr_margin_balance: f64,
    prev_static_wallet: f64,
    curr_static_wallet: f64,
    prev_notional: f64,
    curr_notional: f64,
    has_positions_prev: bool,
    has_positions_curr: bool,
    has_position_qty_change: bool,
    phone_urgent: bool,
    now_ms: i64,
) -> Option<AlertEvent> {
    if prev_status != PortfolioStatus::Active || curr_status != PortfolioStatus::Active {
        return None;
    }
    if has_position_qty_change {
        return None;
    }
    if !prev_margin_balance.is_finite()
        || !curr_margin_balance.is_finite()
        || prev_margin_balance <= 0.0
        || curr_margin_balance <= 0.0
        || !prev_static_wallet.is_finite()
        || !curr_static_wallet.is_finite()
        || prev_static_wallet <= 0.0
    {
        return None;
    }
    let wallet_delta = curr_static_wallet - prev_static_wallet;
    let abs_delta = wallet_delta.abs();
    let significant = if !has_positions_prev && !has_positions_curr {
        abs_delta >= 10.0 && abs_delta >= prev_static_wallet * 0.01
    } else {
        let max_notional = finite_or_zero(prev_notional).max(finite_or_zero(curr_notional)).max(0.0);
        abs_delta >= 50.0
            && abs_delta >= prev_static_wallet * 0.03
            && abs_delta >= max_notional * 0.015
    };
    if !significant {
        return None;
    }
    let severity = if phone_urgent {
        AlertSeverity::CriticalPhone
    } else {
        AlertSeverity::Important
    };
    let (kind_tag, action_label, signed_str) = if wallet_delta > 0.0 {
        ("deposit", "账户追加保证金", format!("+{wallet_delta:.2}"))
    } else {
        ("withdraw", "账户划出保证金", format!("-{abs_delta:.2}"))
    };
    Some(AlertEvent {
        id: format!("copy-{portfolio_id}-margin-{kind_tag}-{now_ms}"),
        category: AlertCategory::TraderAction,
        severity,
        cooldown_key: format!("trader:{portfolio_id}:margin:{kind_tag}"),
        title: format!("[{nickname}] {action_label} {signed_str} USDT"),
        summary: format!(
            "静态钱包余额 {prev_static_wallet:.2} -> {curr_static_wallet:.2} USDT · 当前动态权益 {curr_margin_balance:.2} USDT"
        ),
        symbol: None,
        timestamp_ms: now_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn test_three_tier_leverage_matches_live_verified_margin_balance_semantics() {
        let raw = include_str!("../../../../contracts/fixtures/copy_public_pos_sample.json");
        let parsed: serde_json::Value = serde_json::from_str(raw).expect("fixture json");
        let margin_balance = parsed["margin_balance_usdt"].as_f64().unwrap();
        let positions: Vec<TraderPosition> =
            serde_json::from_value(parsed["positions"].clone()).expect("positions");

        let lev = compute_three_tier_leverage(margin_balance, &positions);
        // margin_balance (533,120.38) IS dynamic equity; static_wallet = 533,120.38 - 471,429.99 = 61,690.39
        assert!((lev.dynamic_equity_usdt - 533_120.382376).abs() < 1e-3);
        assert!((lev.static_wallet_usdt - 61_690.390730).abs() < 1e-3);
        assert!((lev.total_notional_usdt - 1_527_355.976).abs() < 1.0);
        assert!((lev.effective_leverage.unwrap() - 2.8649).abs() < 1e-3);
        assert!((lev.nominal_leverage.unwrap() - 24.7584).abs() < 1e-2);

        // Edge case: when unrealized profit exceeds margin_balance (static_wallet <= 1.0), nominal_leverage is None (not negative!)
        let extreme_pos = vec![TraderPosition {
            unrealized_pnl: 600_000.0,
            ..positions[0].clone()
        }];
        let extreme_lev = compute_three_tier_leverage(margin_balance, &extreme_pos);
        assert!(extreme_lev.nominal_leverage.is_none());
        assert!(extreme_lev.effective_leverage.is_some());
    }

    #[test]
    fn test_hidden_replay_respects_all_closed_anchor_and_partially_closed_leverage() {
        let raw = include_str!("../../../../contracts/fixtures/copy_hidden_replay_sample.json");
        let parsed: serde_json::Value = serde_json::from_str(raw).expect("fixture json");
        let orders: Vec<RawOrderFill> =
            serde_json::from_value(parsed["orders"].clone()).expect("orders");
        let pos_history: Vec<RawPositionHistory> =
            serde_json::from_value(parsed["pos_history"].clone()).expect("pos_history");

        let mut marks = HashMap::new();
        marks.insert("ETHUSDT".to_string(), 1500.0);
        marks.insert("SKHYNIXUSDT".to_string(), 770.0);

        let open_positions = reconstruct_hidden_positions(&orders, &pos_history, &marks);
        // SKHYNIXUSDT had an "All Closed" anchor at 1795591572867 >= order fill, so it MUST NOT appear!
        assert_eq!(open_positions.len(), 1);
        let eth = &open_positions[0];
        assert_eq!(eth.symbol, "ETHUSDT");
        assert_eq!(eth.side, PositionSideLabel::Short);
        assert!((eth.qty - 650.0).abs() < 1e-6);
        assert!((eth.entry_price - 1875.148148).abs() < 1e-3);
        assert_eq!(eth.leverage, Some(44));
        assert!(eth.leverage_inferred);
        assert!(eth.is_hidden_penetrated);
        // Short uPnL at mark 1500: 650 * (1875.148148 - 1500) = +243,846.296
        assert!((eth.unrealized_pnl - 243_846.296).abs() < 1.0);
    }

    #[test]
    fn test_timeline_merges_same_action_fragments_and_splits_on_reverse_action() {
        let orders = vec![
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "BUY".into(),
                position_side: "LONG".into(),
                executed_qty: 2.0,
                avg_price: 94000.0,
                total_pnl: 0.0,
                order_time_ms: 1_000,
                order_update_time_ms: 1_000,
            },
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "BUY".into(),
                position_side: "LONG".into(),
                executed_qty: 3.0,
                avg_price: 94200.0,
                total_pnl: 0.0,
                order_time_ms: 21_000,
                order_update_time_ms: 21_000,
            },
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "SELL".into(),
                position_side: "LONG".into(),
                executed_qty: 2.0,
                avg_price: 96000.0,
                total_pnl: 3760.0,
                order_time_ms: 61_000,
                order_update_time_ms: 61_000,
            },
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "BUY".into(),
                position_side: "LONG".into(),
                executed_qty: 1.0,
                avg_price: 95000.0,
                total_pnl: 0.0,
                order_time_ms: 700_000,
                order_update_time_ms: 700_000,
            },
        ];

        let nodes = build_operation_timeline(&orders, 300_000);
        assert_eq!(nodes.len(), 3);
        assert_eq!(nodes[2].action, TimelineActionKind::OpenEntry);
        assert_eq!(nodes[2].fill_count, 2);
        assert!((nodes[2].total_qty - 5.0).abs() < 1e-6);
        assert_eq!(nodes[1].action, TimelineActionKind::ReduceTakeProfit);
        assert!((nodes[1].qty_after - 3.0).abs() < 1e-6);
        assert_eq!(nodes[0].action, TimelineActionKind::AddPosition);
        assert!((nodes[0].qty_after - 4.0).abs() < 1e-6);
    }

    #[test]
    fn test_diff_positions_emits_open_add_reduce_and_close_alerts() {
        let prev = vec![TraderPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 10.0,
            entry_price: 93000.0,
            mark_price: 95000.0,
            unrealized_pnl: 20000.0,
            roe_pct: 50.0,
            leverage: Some(20),
            leverage_inferred: true,
            is_hidden_penetrated: true,
        }];
        let curr = vec![
            TraderPosition {
                qty: 6.0,
                ..prev[0].clone()
            },
            TraderPosition {
                symbol: "ETHUSDT".into(),
                side: PositionSideLabel::Short,
                qty: 100.0,
                entry_price: 3600.0,
                mark_price: 3580.0,
                unrealized_pnl: 2000.0,
                roe_pct: 25.0,
                leverage: Some(25),
                leverage_inferred: true,
                is_hidden_penetrated: true,
            },
        ];

        let alerts =
            diff_positions_for_alerts("p1", "鎏渊", &prev, &curr, true, 1_796_430_000_000);
        assert_eq!(alerts.len(), 2);
        assert!(alerts
            .iter()
            .any(|a| a.symbol.as_deref() == Some("BTCUSDT") && a.title.contains("减仓")));
        assert!(alerts
            .iter()
            .any(|a| a.symbol.as_deref() == Some("ETHUSDT") && a.title.contains("新开")));
    }

    #[test]
    fn test_one_way_both_mode_breakeven_all_closed_and_position_flip() {
        // 1) Breakeven All Closed in BOTH mode must NOT create a phantom Long position
        let orders_scratch = vec![
            RawOrderFill {
                symbol: "SOLUSDT".into(),
                side: "SELL".into(),
                position_side: "BOTH".into(),
                executed_qty: 10.0,
                avg_price: 200.0,
                total_pnl: 0.0,
                order_time_ms: 1_000,
                order_update_time_ms: 1_000,
            },
            RawOrderFill {
                symbol: "SOLUSDT".into(),
                side: "BUY".into(),
                position_side: "BOTH".into(),
                executed_qty: 10.0,
                avg_price: 200.0,
                total_pnl: 0.0,
                order_time_ms: 2_000,
                order_update_time_ms: 2_000,
            },
        ];
        let pos_hist_scratch = vec![RawPositionHistory {
            symbol: "SOLUSDT".into(),
            side: "Short".into(),
            status: "All Closed".into(),
            opened_ms: 1_000,
            closed_ms: Some(2_000),
            avg_cost: 200.0,
            avg_close_price: 200.0,
            closing_pnl: 0.0,
            max_open_interest: 10.0,
            closed_volume: 10.0,
            leverage: Some(20),
            update_time_ms: 2_000,
        }];
        let open_after_scratch =
            reconstruct_hidden_positions(&orders_scratch, &pos_hist_scratch, &HashMap::new());
        assert!(
            open_after_scratch.is_empty(),
            "Breakeven BOTH close before All Closed must not fabricate a phantom position, got: {open_after_scratch:?}"
        );

        // 2) Single-order position flip in BOTH mode: Long 5 -> SELL 12 -> closes Long 5 and opens Short 7
        let orders_flip = vec![
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "BUY".into(),
                position_side: "BOTH".into(),
                executed_qty: 5.0,
                avg_price: 94_000.0,
                total_pnl: 0.0,
                order_time_ms: 10_000,
                order_update_time_ms: 10_000,
            },
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "SELL".into(),
                position_side: "BOTH".into(),
                executed_qty: 12.0,
                avg_price: 95_000.0,
                total_pnl: 5_000.0,
                order_time_ms: 20_000,
                order_update_time_ms: 20_000,
            },
        ];
        let flipped = reconstruct_hidden_positions(&orders_flip, &[], &HashMap::new());
        assert_eq!(flipped.len(), 1);
        assert_eq!(flipped[0].side, PositionSideLabel::Short);
        assert!((flipped[0].qty - 7.0).abs() < 1e-6);
        assert!((flipped[0].entry_price - 95_000.0).abs() < 1e-6);

        let tl = build_operation_timeline(&orders_flip, 300_000);
        assert_eq!(tl.len(), 3, "Timeline should show Open Long 5, FullClose Long 5, Open Short 7");
        assert_eq!(tl[0].side, PositionSideLabel::Short);
        assert_eq!(tl[0].action, TimelineActionKind::OpenEntry);
        assert!((tl[0].total_qty - 7.0).abs() < 1e-6);
        assert_eq!(tl[1].side, PositionSideLabel::Long);
        assert_eq!(tl[1].action, TimelineActionKind::FullClose);
        assert!((tl[1].total_qty - 5.0).abs() < 1e-6);
    }

    #[test]
    fn test_aged_out_partially_closed_fallback_and_timeline_partial_reduce() {
        // Opening fills aged out (>60d ago); orders only has a recent partial close of 200 ETH
        let orders = vec![RawOrderFill {
            symbol: "ETHUSDT".into(),
            side: "BUY".into(),
            position_side: "SHORT".into(),
            executed_qty: 200.0,
            avg_price: 1560.0,
            total_pnl: 63_029.6,
            order_time_ms: 1_796_424_152_996,
            order_update_time_ms: 1_796_425_627_005,
        }];
        let pos_hist = vec![RawPositionHistory {
            symbol: "ETHUSDT".into(),
            side: "Short".into(),
            status: "Partially Closed".into(),
            opened_ms: 1_780_000_000_000,
            closed_ms: None,
            avg_cost: 1875.15,
            avg_close_price: 1560.0,
            closing_pnl: 63_029.6,
            max_open_interest: 850.0,
            closed_volume: 200.0,
            leverage: Some(44),
            update_time_ms: 1_796_425_627_005,
        }];

        let positions = reconstruct_hidden_positions(&orders, &pos_hist, &HashMap::new());
        assert_eq!(positions.len(), 1);
        assert_eq!(positions[0].side, PositionSideLabel::Short);
        assert!((positions[0].qty - 650.0).abs() < 1e-6);
        assert_eq!(positions[0].leverage, Some(44));

        let tl = build_operation_timeline(&orders, 300_000);
        assert_eq!(tl.len(), 1);
        assert_eq!(
            tl[0].action,
            TimelineActionKind::ReduceTakeProfit,
            "Close fill without visible open must be ReduceTakeProfit, not false FullClose"
        );
    }

    #[test]
    fn test_flat_leverage_is_zero_while_house_money_is_none_and_twap_delta_triggers() {
        let flat = compute_three_tier_leverage(0.0, &[]);
        assert_eq!(flat.nominal_leverage, Some(0.0));
        assert_eq!(flat.effective_leverage, Some(0.0));

        let house_pos = vec![TraderPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 100.0,
            entry_price: 80_000.0,
            mark_price: 95_000.0,
            unrealized_pnl: 1_500_000.0,
            roe_pct: 375.0,
            leverage: Some(20),
            leverage_inferred: false,
            is_hidden_penetrated: false,
        }];
        let house = compute_three_tier_leverage(1_400_000.0, &house_pos);
        assert_eq!(house.nominal_leverage, None);
        assert!(house.effective_leverage.unwrap() > 6.0);

        // TWAP +0.4 BTC on 100.0 BTC (0.4% < old 0.5% threshold) MUST still emit an Add alert
        let mut next_pos = house_pos.clone();
        next_pos[0].qty = 100.4;
        let alerts = diff_positions_for_alerts("p1", "鎏渊", &house_pos, &next_pos, true, 5_000);
        assert_eq!(alerts.len(), 1);
        assert!(alerts[0].title.contains("加仓"));
    }

    #[test]
    fn test_copy_math_non_finite_leverage_and_both_mode_aged_out_rescue_precision() {
        // #290: Non-finite position metrics must not yield NaN/Inf leverage
        let bad_pos = vec![TraderPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: f64::INFINITY,
            entry_price: 90_000.0,
            mark_price: 90_000.0,
            unrealized_pnl: 0.0,
            roe_pct: 0.0,
            leverage: Some(10),
            leverage_inferred: false,
            is_hidden_penetrated: false,
        }];
        let tier = compute_three_tier_leverage(10_000.0, &bad_pos);
        assert!(tier.nominal_leverage.is_none_or(|v| v.is_finite()));
        assert!(tier.effective_leverage.is_none_or(|v| v.is_finite()));
        assert_eq!(default_roe_leverage(None), 10.0);

        // #290: BOTH aged-out Partially Closed (base_rem = 5.0) with post-anchor add +2.0 & full close -7.0 -> empty
        let orders = vec![
            RawOrderFill {
                symbol: "ethusdt".into(),
                side: "BUY".into(),
                position_side: "BOTH".into(),
                executed_qty: 2.0,
                avg_price: 3_000.0,
                total_pnl: 0.0,
                order_time_ms: 2_000,
                order_update_time_ms: 2_000,
            },
            RawOrderFill {
                symbol: "ethusdt".into(),
                side: "SELL".into(),
                position_side: "BOTH".into(),
                executed_qty: 7.0,
                avg_price: 3_000.0,
                total_pnl: 0.0,
                order_time_ms: 3_000,
                order_update_time_ms: 3_000,
            },
        ];
        let pos_hist = vec![RawPositionHistory {
            symbol: "ETHUSDT".into(),
            side: "Long".into(),
            status: "Partially Closed".into(),
            opened_ms: 500, // older than earliest retained fill (2_000) -> aged out
            closed_ms: None,
            avg_cost: 2_900.0,
            avg_close_price: 2_950.0,
            closing_pnl: 50.0,
            max_open_interest: 10.0,
            closed_volume: 5.0, // base_rem = 5.0 enters rescue loop
            leverage: Some(15),
            update_time_ms: 1_500,
        }];
        let mut marks = HashMap::new();
        marks.insert("ETHUSDT".into(), 3_100.0);
        let open = reconstruct_hidden_positions(&orders, &pos_hist, &marks);
        assert!(
            open.is_empty(),
            "Equal post-anchor add + close of aged-out base_rem must flatten BOTH position without phantom short, got: {open:?}"
        );

        // #290: BOTH aged-out Partially Closed flip (Long 5 -> SELL 8 -> Short 3) followed by BUY 2 -> Short 1
        let flip_orders = vec![
            RawOrderFill {
                symbol: "ETHUSDT".into(),
                side: "SELL".into(),
                position_side: "BOTH".into(),
                executed_qty: 8.0,
                avg_price: 3_050.0,
                total_pnl: 0.0,
                order_time_ms: 2_000,
                order_update_time_ms: 2_000,
            },
            RawOrderFill {
                symbol: "ETHUSDT".into(),
                side: "BUY".into(),
                position_side: "BOTH".into(),
                executed_qty: 2.0,
                avg_price: 3_020.0,
                total_pnl: 0.0,
                order_time_ms: 3_000,
                order_update_time_ms: 3_000,
            },
        ];
        let flipped_after_reduce = reconstruct_hidden_positions(&flip_orders, &pos_hist, &marks);
        assert_eq!(flipped_after_reduce.len(), 1);
        assert_eq!(flipped_after_reduce[0].side, PositionSideLabel::Short);
        assert!(
            (flipped_after_reduce[0].qty - 1.0).abs() < 1e-6,
            "Post-flip reduce fill must reduce flipped Short from 3.0 to 1.0, got: {:?}",
            flipped_after_reduce
        );
    }

    #[test]
    fn test_hidden_replay_partial_close_and_readd_uses_moving_entry_price() {
        let orders = vec![
            RawOrderFill {
                symbol: "ETHUSDT".into(),
                side: "SELL".into(),
                position_side: "SHORT".into(),
                executed_qty: 850.0,
                avg_price: 1900.0,
                total_pnl: 0.0,
                order_time_ms: 1_000,
                order_update_time_ms: 1_000,
            },
            RawOrderFill {
                symbol: "ETHUSDT".into(),
                side: "BUY".into(),
                position_side: "SHORT".into(),
                executed_qty: 600.0,
                avg_price: 1700.0,
                total_pnl: 120_000.0,
                order_time_ms: 2_000,
                order_update_time_ms: 2_000,
            },
            RawOrderFill {
                symbol: "ETHUSDT".into(),
                side: "SELL".into(),
                position_side: "SHORT".into(),
                executed_qty: 400.0,
                avg_price: 1500.0,
                total_pnl: 0.0,
                order_time_ms: 3_000,
                order_update_time_ms: 3_000,
            },
        ];
        let pos_hist = vec![RawPositionHistory {
            symbol: "ETHUSDT".into(),
            side: "Short".into(),
            status: "Partially Closed".into(),
            opened_ms: 1_000,
            closed_ms: None,
            avg_cost: 1772.0,
            avg_close_price: 1700.0,
            closing_pnl: 120_000.0,
            max_open_interest: 850.0,
            closed_volume: 600.0,
            leverage: Some(44),
            update_time_ms: 3_000,
        }];
        let mut marks = HashMap::new();
        marks.insert("ETHUSDT".into(), 1500.0);

        let open = reconstruct_hidden_positions(&orders, &pos_hist, &marks);
        assert_eq!(open.len(), 1);
        assert!((open[0].qty - 650.0).abs() < 1e-6);
        let expected_entry = (250.0 * 1900.0 + 400.0 * 1500.0) / 650.0;
        assert!(
            (open[0].entry_price - expected_entry).abs() < 1e-4,
            "must use moving entry price ({expected_entry}), not lifetime ph.avg_cost (1772.0), got {}",
            open[0].entry_price
        );
    }

    #[test]
    fn test_hidden_replay_aged_window_readd_does_not_overwrite_with_lifetime_avg_cost() {
        let orders = vec![
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "SELL".into(),
                position_side: "SHORT".into(),
                executed_qty: 20.0,
                avg_price: 83_000.0,
                total_pnl: 0.0,
                order_time_ms: 10_000,
                order_update_time_ms: 10_000,
            },
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "BUY".into(),
                position_side: "SHORT".into(),
                executed_qty: 40.0,
                avg_price: 78_000.0,
                total_pnl: 0.0,
                order_time_ms: 20_000,
                order_update_time_ms: 20_000,
            },
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "SELL".into(),
                position_side: "SHORT".into(),
                executed_qty: 15.0,
                avg_price: 50_023.67,
                total_pnl: 0.0,
                order_time_ms: 30_000,
                order_update_time_ms: 30_000,
            },
        ];
        let pos_hist = vec![RawPositionHistory {
            symbol: "BTCUSDT".into(),
            side: "Short".into(),
            status: "Partially Closed".into(),
            opened_ms: 1_000,
            closed_ms: None,
            avg_cost: 71_940.17,
            avg_close_price: 64_669.62,
            closing_pnl: 0.0,
            max_open_interest: 85.0,
            closed_volume: 119.0,
            leverage: Some(49),
            update_time_ms: 30_000,
        }];
        let mut marks = HashMap::new();
        marks.insert("BTCUSDT".into(), 48_765.5);

        let open = reconstruct_hidden_positions(&orders, &pos_hist, &marks);
        assert_eq!(open.len(), 1);
        assert!(
            (open[0].entry_price - 50_023.67).abs() < 1e-2,
            "must NOT overwrite replayed entry_price with lifetime ph.avg_cost (71940.17), got {}",
            open[0].entry_price
        );
    }

    #[test]
    fn test_timeline_node_merge_and_legacy_json_serde_defaults() {
        let mut nodes = Vec::new();
        push_or_merge_timeline_node(
            &mut nodes,
            "1".into(),
            "BTCUSDT".into(),
            PositionSideLabel::Long,
            TimelineActionKind::OpenEntry,
            1_000,
            1.0,
            50_000.0,
            0.0,
            0.0,
            1.0,
            50_000.0,
            15_000,
        );
        push_or_merge_timeline_node(
            &mut nodes,
            "2".into(),
            "BTCUSDT".into(),
            PositionSideLabel::Long,
            TimelineActionKind::AddPosition,
            5_000,
            1.0,
            52_000.0,
            0.0,
            1.0,
            2.0,
            51_000.0,
            15_000,
        );
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].fill_count, 2);
        assert!((nodes[0].avg_price - 51_000.0).abs() < 1e-6);

        let partial_pos: TraderPosition = serde_json::from_str(r#"{"symbol":"BTCUSDT"}"#)
            .expect("partial TraderPosition JSON must deserialize with defaults");
        assert_eq!(partial_pos.symbol, "BTCUSDT");
        assert_eq!(partial_pos.side, PositionSideLabel::Long);
        assert!(!partial_pos.is_hidden_penetrated);

        let partial_node: TimelineNode = serde_json::from_str(r#"{"id":"n1"}"#)
            .expect("partial TimelineNode JSON must deserialize with defaults");
        assert_eq!(partial_node.id, "n1");
        assert_eq!(partial_node.action, TimelineActionKind::OpenEntry);

        let partial_lev: ThreeTierLeverage = serde_json::from_str("{}")
            .expect("empty ThreeTierLeverage JSON must deserialize with defaults");
        assert_eq!(partial_lev.static_wallet_usdt, 0.0);
    }

    #[test]
    fn test_aged_out_rescue_preserves_base_when_single_add_refreshes_update_time_and_timeline_normalizes() {
        // #356: Base position opened at opened_ms=500 (outside window); single window add +2.0 at
        // ts=2_000 refreshes ph.update_time_ms=2_000 so first_ts == ph.update_time_ms.
        // Rescue must NOT skip the 10.0 base position!
        let orders = vec![
            RawOrderFill {
                symbol: " ethusdt ".into(),
                side: "BUY".into(),
                position_side: "LONG".into(),
                executed_qty: 2.0,
                avg_price: 3_100.0,
                total_pnl: 0.0,
                order_time_ms: 2_000,
                order_update_time_ms: 2_000,
            },
            RawOrderFill {
                symbol: "ETHUSDT".into(),
                side: "BUY".into(),
                position_side: "LONG".into(),
                executed_qty: f64::NAN,
                avg_price: 3_100.0,
                total_pnl: 0.0,
                order_time_ms: 2_500,
                order_update_time_ms: 2_500,
            },
        ];
        let pos_hist = vec![RawPositionHistory {
            symbol: "ETHUSDT".into(),
            side: "Long".into(),
            status: "Partially Closed".into(),
            opened_ms: 500,
            closed_ms: None,
            avg_cost: 2_900.0,
            avg_close_price: 0.0,
            closing_pnl: 0.0,
            max_open_interest: 12.0,
            closed_volume: 0.0,
            leverage: Some(10),
            update_time_ms: 2_000,
        }];
        let mut marks = HashMap::new();
        marks.insert("ETHUSDT".into(), 3_200.0);

        let open = reconstruct_hidden_positions(&orders, &pos_hist, &marks);
        assert_eq!(open.len(), 1);
        assert!(
            (open[0].qty - 12.0).abs() < 1e-6,
            "single add refreshing update_time_ms must preserve 10.0 pre-window base (total 12.0), got {}",
            open[0].qty
        );

        let tl = build_operation_timeline(&orders, 300_000);
        assert_eq!(tl.len(), 1, "NaN fill must be filtered out of timeline");
        assert_eq!(tl[0].symbol, "ETHUSDT", "timeline symbol must be trimmed and uppercased");
        assert!((tl[0].total_qty - 2.0).abs() < 1e-6);
    }

    #[test]
    fn test_in_window_multifill_open_preserves_moving_entry_against_lifetime_avg_cost() {
        // Opening order placed at order_time_ms=995 (<= opened_ms=1000) finishes filling at
        // order_update_time_ms=1050 (> opened_ms), then partially closes & re-adds.
        // Moving entry price must stay (6*50_000 + 2*54_000)/8 = 51_000, NOT lifetime avg_cost=50_666.67.
        let orders = vec![
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "BUY".into(),
                position_side: "LONG".into(),
                executed_qty: 10.0,
                avg_price: 50_000.0,
                total_pnl: 0.0,
                order_time_ms: 995,
                order_update_time_ms: 1_050,
            },
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "SELL".into(),
                position_side: "LONG".into(),
                executed_qty: 4.0,
                avg_price: 52_000.0,
                total_pnl: 8_000.0,
                order_time_ms: 2_000,
                order_update_time_ms: 2_000,
            },
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "BUY".into(),
                position_side: "LONG".into(),
                executed_qty: 2.0,
                avg_price: 54_000.0,
                total_pnl: 0.0,
                order_time_ms: 3_000,
                order_update_time_ms: 3_000,
            },
        ];
        let pos_hist = vec![RawPositionHistory {
            symbol: "BTCUSDT".into(),
            side: "Long".into(),
            status: "Partially Closed".into(),
            opened_ms: 1_000,
            closed_ms: None,
            avg_cost: 50_666.67,
            avg_close_price: 52_000.0,
            closing_pnl: 8_000.0,
            max_open_interest: 12.0,
            closed_volume: 4.0,
            leverage: Some(20),
            update_time_ms: 3_000,
        }];
        let mut marks = HashMap::new();
        marks.insert("BTCUSDT".into(), 53_000.0);

        let open = reconstruct_hidden_positions(&orders, &pos_hist, &marks);
        assert_eq!(open.len(), 1);
        assert!((open[0].qty - 8.0).abs() < 1e-6);
        assert!(
            (open[0].entry_price - 51_000.0).abs() < 1e-2,
            "moving entry price must stay 51000.0, not lifetime ph.avg_cost 50666.67, got {}",
            open[0].entry_price
        );
    }

    #[test]
    fn test_build_operation_timeline_extreme_negative_timestamps_no_overflow() {
        let orders = vec![
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "BUY".into(),
                position_side: "LONG".into(),
                executed_qty: 1.0,
                avg_price: 50_000.0,
                total_pnl: 0.0,
                order_time_ms: i64::MIN + 10,
                order_update_time_ms: i64::MIN + 10,
            },
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "BUY".into(),
                position_side: "LONG".into(),
                executed_qty: 1.0,
                avg_price: 51_000.0,
                total_pnl: 0.0,
                order_time_ms: 1_000,
                order_update_time_ms: 1_000,
            },
        ];
        let nodes = build_operation_timeline(&orders, 300_000);
        assert_eq!(nodes.len(), 2);
    }

    #[test]
    fn test_one_way_both_same_ms_all_closed_reversal_preserves_new_opposite_leg() {
        // 1) In-window Short 5 -> single BUY 15 reversal at ts=2_000 with All Closed Short at ts=2_000
        let orders_flip = vec![
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "SELL".into(),
                position_side: "BOTH".into(),
                executed_qty: 5.0,
                avg_price: 90_000.0,
                total_pnl: 0.0,
                order_time_ms: 1_000,
                order_update_time_ms: 1_000,
            },
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "BUY".into(),
                position_side: "BOTH".into(),
                executed_qty: 15.0,
                avg_price: 89_000.0,
                total_pnl: 5_000.0,
                order_time_ms: 2_000,
                order_update_time_ms: 2_000,
            },
        ];
        let pos_hist_flip = vec![RawPositionHistory {
            symbol: "BTCUSDT".into(),
            side: "Short".into(),
            status: "All Closed".into(),
            opened_ms: 1_000,
            closed_ms: Some(2_000),
            avg_cost: 90_000.0,
            avg_close_price: 89_000.0,
            closing_pnl: 5_000.0,
            max_open_interest: 5.0,
            closed_volume: 5.0,
            leverage: Some(20),
            update_time_ms: 2_000,
        }];
        let mut marks = HashMap::new();
        marks.insert("BTCUSDT".into(), 91_000.0);
        let res = reconstruct_hidden_positions(&orders_flip, &pos_hist_flip, &marks);
        assert_eq!(res.len(), 1, "same-ms BOTH reversal must preserve Long 10, got {res:?}");
        assert_eq!(res[0].side, PositionSideLabel::Long);
        assert!((res[0].qty - 10.0).abs() < 1e-6);
        assert!((res[0].entry_price - 89_000.0).abs() < 1e-6);

        // 2) With prior partial close before reversal: Short 10 -> BUY 4 @ 1500 -> BUY 16 @ 2000 (Long 10)
        let orders_partial_then_flip = vec![
            RawOrderFill {
                symbol: "ETHUSDT".into(),
                side: "SELL".into(),
                position_side: "BOTH".into(),
                executed_qty: 10.0,
                avg_price: 3_000.0,
                total_pnl: 0.0,
                order_time_ms: 1_000,
                order_update_time_ms: 1_000,
            },
            RawOrderFill {
                symbol: "ETHUSDT".into(),
                side: "BUY".into(),
                position_side: "BOTH".into(),
                executed_qty: 4.0,
                avg_price: 2_950.0,
                total_pnl: 200.0,
                order_time_ms: 1_500,
                order_update_time_ms: 1_500,
            },
            RawOrderFill {
                symbol: "ETHUSDT".into(),
                side: "BUY".into(),
                position_side: "BOTH".into(),
                executed_qty: 16.0,
                avg_price: 2_900.0,
                total_pnl: 600.0,
                order_time_ms: 2_000,
                order_update_time_ms: 2_000,
            },
        ];
        let pos_hist_partial = vec![RawPositionHistory {
            symbol: "ETHUSDT".into(),
            side: "Short".into(),
            status: "All Closed".into(),
            opened_ms: 1_000,
            closed_ms: Some(2_000),
            avg_cost: 3_000.0,
            avg_close_price: 2_920.0,
            closing_pnl: 800.0,
            max_open_interest: 10.0,
            closed_volume: 10.0,
            leverage: Some(15),
            update_time_ms: 2_000,
        }];
        let res_partial = reconstruct_hidden_positions(&orders_partial_then_flip, &pos_hist_partial, &marks);
        assert_eq!(res_partial.len(), 1, "partial close + same-ms flip must leave Long 10, got {res_partial:?}");
        assert_eq!(res_partial[0].side, PositionSideLabel::Long);
        assert!((res_partial[0].qty - 10.0).abs() < 1e-6);

        // 3) Aged-out opening fill with same-ms reversal BUY 15 closing Short 5 -> Long 10
        let orders_aged_flip = vec![RawOrderFill {
            symbol: "SOLUSDT".into(),
            side: "BUY".into(),
            position_side: "BOTH".into(),
            executed_qty: 15.0,
            avg_price: 150.0,
            total_pnl: 100.0,
            order_time_ms: 2_000,
            order_update_time_ms: 2_000,
        }];
        let pos_hist_aged = vec![RawPositionHistory {
            symbol: "SOLUSDT".into(),
            side: "Short".into(),
            status: "All Closed".into(),
            opened_ms: 100,
            closed_ms: Some(2_000),
            avg_cost: 170.0,
            avg_close_price: 150.0,
            closing_pnl: 100.0,
            max_open_interest: 5.0,
            closed_volume: 5.0,
            leverage: Some(10),
            update_time_ms: 2_000,
        }];
        let res_aged = reconstruct_hidden_positions(&orders_aged_flip, &pos_hist_aged, &marks);
        assert_eq!(res_aged.len(), 1, "aged-out open + same-ms BOTH flip must leave Long 10, got {res_aged:?}");
        assert_eq!(res_aged[0].side, PositionSideLabel::Long);
        assert!((res_aged[0].qty - 10.0).abs() < 1e-6);

        // 4) Aged-out opening (Short 10 aged out + in-window add SELL 2) + pure BUY 12 close must NOT fabricate phantom Long 10
        let orders_aged_pure_close = vec![
            RawOrderFill {
                symbol: "XRPUSDT".into(),
                side: "SELL".into(),
                position_side: "BOTH".into(),
                executed_qty: 2.0,
                avg_price: 2.0,
                total_pnl: 0.0,
                order_time_ms: 1_000,
                order_update_time_ms: 1_000,
            },
            RawOrderFill {
                symbol: "XRPUSDT".into(),
                side: "BUY".into(),
                position_side: "BOTH".into(),
                executed_qty: 12.0,
                avg_price: 1.9,
                total_pnl: 1.2,
                order_time_ms: 2_000,
                order_update_time_ms: 2_000,
            },
        ];
        let pos_hist_aged_close = vec![RawPositionHistory {
            symbol: "XRPUSDT".into(),
            side: "Short".into(),
            status: "All Closed".into(),
            opened_ms: 100,
            closed_ms: Some(2_000),
            avg_cost: 2.0,
            avg_close_price: 1.9,
            closing_pnl: 1.2,
            max_open_interest: 12.0,
            closed_volume: 12.0,
            leverage: Some(10),
            update_time_ms: 2_000,
        }];
        let res_pure = reconstruct_hidden_positions(&orders_aged_pure_close, &pos_hist_aged_close, &marks);
        assert!(res_pure.is_empty(), "aged-out partial + pure close must remain empty, got {res_pure:?}");

        // 5) Two separate BOTH fills at t_max: BUY 5 closes Short 5 + BUY 10 opens Long 10
        let orders_two_fills = vec![
            RawOrderFill {
                symbol: "DOGEUSDT".into(),
                side: "BUY".into(),
                position_side: "BOTH".into(),
                executed_qty: 5.0,
                avg_price: 0.2,
                total_pnl: 1.0,
                order_time_ms: 2_000,
                order_update_time_ms: 2_000,
            },
            RawOrderFill {
                symbol: "DOGEUSDT".into(),
                side: "BUY".into(),
                position_side: "BOTH".into(),
                executed_qty: 10.0,
                avg_price: 0.21,
                total_pnl: 0.0,
                order_time_ms: 2_001,
                order_update_time_ms: 2_000,
            },
        ];
        let pos_hist_two = vec![RawPositionHistory {
            symbol: "DOGEUSDT".into(),
            side: "Short".into(),
            status: "All Closed".into(),
            opened_ms: 1_000,
            closed_ms: Some(2_000),
            avg_cost: 0.25,
            avg_close_price: 0.2,
            closing_pnl: 1.0,
            max_open_interest: 5.0,
            closed_volume: 5.0,
            leverage: Some(10),
            update_time_ms: 2_000,
        }];
        let res_two = reconstruct_hidden_positions(&orders_two_fills, &pos_hist_two, &marks);
        assert_eq!(res_two.len(), 1);
        assert_eq!(res_two[0].side, PositionSideLabel::Long);
        assert!((res_two[0].qty - 10.0).abs() < 1e-6);

        // 6) Two same-side All Closed lifecycles closing at the exact same t_max=2000 must stay empty
        let orders_double_close = vec![
            RawOrderFill {
                symbol: "ADAUSDT".into(),
                side: "BUY".into(),
                position_side: "BOTH".into(),
                executed_qty: 5.0,
                avg_price: 0.5,
                total_pnl: 0.5,
                order_time_ms: 2_000,
                order_update_time_ms: 2_000,
            },
            RawOrderFill {
                symbol: "ADAUSDT".into(),
                side: "SELL".into(),
                position_side: "BOTH".into(),
                executed_qty: 3.0,
                avg_price: 0.5,
                total_pnl: 0.0,
                order_time_ms: 2_001,
                order_update_time_ms: 2_000,
            },
            RawOrderFill {
                symbol: "ADAUSDT".into(),
                side: "BUY".into(),
                position_side: "BOTH".into(),
                executed_qty: 3.0,
                avg_price: 0.49,
                total_pnl: 0.03,
                order_time_ms: 2_002,
                order_update_time_ms: 2_000,
            },
        ];
        let pos_hist_double = vec![
            RawPositionHistory {
                symbol: "ADAUSDT".into(),
                side: "Short".into(),
                status: "All Closed".into(),
                opened_ms: 1_000,
                closed_ms: Some(2_000),
                avg_cost: 0.6,
                avg_close_price: 0.5,
                closing_pnl: 0.5,
                max_open_interest: 5.0,
                closed_volume: 5.0,
                leverage: Some(10),
                update_time_ms: 2_000,
            },
            RawPositionHistory {
                symbol: "ADAUSDT".into(),
                side: "Short".into(),
                status: "All Closed".into(),
                opened_ms: 2_000,
                closed_ms: Some(2_000),
                avg_cost: 0.5,
                avg_close_price: 0.49,
                closing_pnl: 0.03,
                max_open_interest: 3.0,
                closed_volume: 3.0,
                leverage: Some(10),
                update_time_ms: 2_000,
            },
        ];
        let res_double = reconstruct_hidden_positions(&orders_double_close, &pos_hist_double, &marks);
        assert!(res_double.is_empty(), "two same-side All Closed at t_max must stay empty, got {res_double:?}");

        // 7) Hedge mode (explicit SHORT) with All Closed at t_max must never flip into Long
        let orders_hedge = vec![RawOrderFill {
            symbol: "AVAXUSDT".into(),
            side: "BUY".into(),
            position_side: "SHORT".into(),
            executed_qty: 15.0,
            avg_price: 30.0,
            total_pnl: 10.0,
            order_time_ms: 2_000,
            order_update_time_ms: 2_000,
        }];
        let pos_hist_hedge = vec![RawPositionHistory {
            symbol: "AVAXUSDT".into(),
            side: "Short".into(),
            status: "All Closed".into(),
            opened_ms: 1_000,
            closed_ms: Some(2_000),
            avg_cost: 32.0,
            avg_close_price: 30.0,
            closing_pnl: 10.0,
            max_open_interest: 5.0,
            closed_volume: 5.0,
            leverage: Some(10),
            update_time_ms: 2_000,
        }];
        let res_hedge = reconstruct_hidden_positions(&orders_hedge, &pos_hist_hedge, &marks);
        assert!(res_hedge.is_empty(), "hedge mode SHORT close must never open Long, got {res_hedge:?}");
    }

    #[test]
    fn test_issue_428_micro_equity_leverage_and_smart_alert_prices() {
        // 1) $0.80 dynamic equity holding $5.0 DOGE position -> 6.25x (not truncated to None)
        let doge_pos = TraderPosition {
            symbol: "DOGEUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 25.0,
            entry_price: 0.20,
            mark_price: 0.20,
            unrealized_pnl: 0.0,
            roe_pct: 0.0,
            leverage: Some(10),
            leverage_inferred: false,
            is_hidden_penetrated: false,
        };
        let lev = compute_three_tier_leverage(0.80, std::slice::from_ref(&doge_pos));
        assert!(
            (lev.effective_leverage.expect("0.80 USDT equity must compute effective leverage") - 6.25).abs() < 1e-6
        );
        assert!(
            (lev.nominal_leverage.expect("0.80 USDT wallet must compute nominal leverage") - 6.25).abs() < 1e-6
        );

        // 2) <= 0.01 USDT ultra-low equity cliff still returns None for house-money protection
        let cliff_lev = compute_three_tier_leverage(0.01, std::slice::from_ref(&doge_pos));
        assert!(cliff_lev.effective_leverage.is_none());

        // 3) mark_price <= 0 falls back to entry_price in notional calculation
        let missing_mark_pos = TraderPosition {
            mark_price: 0.0,
            ..doge_pos.clone()
        };
        let fallback_lev = compute_three_tier_leverage(0.80, &[missing_mark_pos]);
        assert!(
            (fallback_lev.total_notional_usdt - 5.0).abs() < 1e-6,
            "mark_price<=0 must fall back to entry_price*qty=5.0, got {}",
            fallback_lev.total_notional_usdt
        );

        // 4) diff_positions_for_alerts preserves sub-cent Meme coin precision (never 0.0037 or 0.0000)
        let pepe_pos = TraderPosition {
            symbol: "1000PEPEUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 10000.0,
            entry_price: 0.00368524,
            mark_price: 0.00371234,
            unrealized_pnl: 0.271,
            roe_pct: 7.35,
            leverage: Some(10),
            leverage_inferred: false,
            is_hidden_penetrated: false,
        };
        let open_alerts = diff_positions_for_alerts("p1", "测试员", &[], std::slice::from_ref(&pepe_pos), false, 1_000);
        assert_eq!(open_alerts.len(), 1);
        assert!(
            open_alerts[0].summary.contains("0.0036852") && open_alerts[0].summary.contains("0.0037123"),
            "1000PEPEUSDT alert must keep 7-decimal precision, got: {}",
            open_alerts[0].summary
        );

        let micro_pos = TraderPosition {
            symbol: "PEPEUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 1_000_000.0,
            entry_price: 0.00001852,
            mark_price: 0.00001910,
            unrealized_pnl: 0.58,
            roe_pct: 3.13,
            leverage: Some(10),
            leverage_inferred: false,
            is_hidden_penetrated: false,
        };
        let micro_alerts = diff_positions_for_alerts("p1", "测试员", &[micro_pos], &[], false, 2_000);
        assert!(
            micro_alerts[0].summary.contains("0.00001852"),
            "sub-0.00005 coin close alert must not collapse to 0.0000, got: {}",
            micro_alerts[0].summary
        );
    }

    #[test]
    fn test_issue_427_aged_rescue_multi_round_and_both_breakeven_close() {
        let mut marks = HashMap::new();
        marks.insert("BTCUSDT".into(), 95_000.0);
        marks.insert("ETHUSDT".into(), 3_000.0);
        marks.insert("SOLUSDT".into(), 150.0);

        // 1) Open 50 (aged out) -> Close 30 (in window) -> Add 40 (in window):
        //    max_open_interest = 60, closed_volume = 30, true remaining = 60 (NOT 30!)
        let orders_1 = vec![
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "SELL".into(),
                position_side: "LONG".into(),
                executed_qty: 30.0,
                avg_price: 92_000.0,
                total_pnl: 60_000.0,
                order_time_ms: 1_500,
                order_update_time_ms: 1_500,
            },
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "BUY".into(),
                position_side: "LONG".into(),
                executed_qty: 40.0,
                avg_price: 94_000.0,
                total_pnl: 0.0,
                order_time_ms: 2_000,
                order_update_time_ms: 2_000,
            },
        ];
        let ph_1 = vec![RawPositionHistory {
            symbol: "BTCUSDT".into(),
            side: "Long".into(),
            status: "Partially Closed".into(),
            opened_ms: 500,
            closed_ms: None,
            avg_cost: 90_000.0,
            avg_close_price: 92_000.0,
            closing_pnl: 60_000.0,
            max_open_interest: 60.0,
            closed_volume: 30.0,
            leverage: Some(10),
            update_time_ms: 2_000,
        }];
        let res_1 = reconstruct_hidden_positions(&orders_1, &ph_1, &marks);
        assert_eq!(res_1.len(), 1);
        assert!(
            (res_1[0].qty - 60.0).abs() < 1e-6,
            "Open 50 -> Close 30 -> Add 40 must recover 60.0, got {}",
            res_1[0].qty
        );

        // 2) Multi-round cycling all aged out where closed_volume (119) >= max_open_interest (85)
        //    must NOT drop the still-open Partially Closed position!
        let ph_2 = vec![RawPositionHistory {
            symbol: "ETHUSDT".into(),
            side: "Short".into(),
            status: "Partially Closed".into(),
            opened_ms: 500,
            closed_ms: None,
            avg_cost: 3_100.0,
            avg_close_price: 3_050.0,
            closing_pnl: 5_950.0,
            max_open_interest: 85.0,
            closed_volume: 119.0,
            leverage: Some(20),
            update_time_ms: 1_500,
        }];
        let res_2 = reconstruct_hidden_positions(&[], &ph_2, &marks);
        assert_eq!(
            res_2.len(),
            1,
            "active Partially Closed position with closed_volume >= max_open_interest must not be dropped"
        );
        assert!(res_2[0].qty > 0.0 && res_2[0].qty <= 85.0);

        // 3) BOTH mode: aged-out Short + in-window breakeven BUY close (total_pnl == 0.0)
        //    must reduce Short instead of fabricating a phantom Long!
        let orders_both_be = vec![RawOrderFill {
            symbol: "SOLUSDT".into(),
            side: "BUY".into(),
            position_side: "BOTH".into(),
            executed_qty: 4.0,
            avg_price: 160.0,
            total_pnl: 0.0,
            order_time_ms: 2_000,
            order_update_time_ms: 2_000,
        }];
        let ph_both_be = vec![RawPositionHistory {
            symbol: "SOLUSDT".into(),
            side: "Short".into(),
            status: "Partially Closed".into(),
            opened_ms: 500,
            closed_ms: None,
            avg_cost: 160.0,
            avg_close_price: 160.0,
            closing_pnl: 0.0,
            max_open_interest: 10.0,
            closed_volume: 4.0,
            leverage: Some(10),
            update_time_ms: 2_000,
        }];
        let res_3 = reconstruct_hidden_positions(&orders_both_be, &ph_both_be, &marks);
        assert_eq!(
            res_3.len(),
            1,
            "BOTH breakeven close on aged-out Short must not create phantom Long, got {res_3:?}"
        );
        assert_eq!(res_3[0].side, PositionSideLabel::Short);
        assert!(
            (res_3[0].qty - 6.0).abs() < 1e-6,
            "Expected remaining Short 6.0 after breakeven close 4.0 from 10.0, got {}",
            res_3[0].qty
        );
    }

    #[test]
    fn test_issue_532_extreme_f64_arithmetic_never_produces_non_finite_or_json_null() {
        let huge_orders = vec![
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "BUY".into(),
                position_side: "LONG".into(),
                executed_qty: 1e200,
                avg_price: 1e120,
                total_pnl: 0.0,
                order_time_ms: 1_000,
                order_update_time_ms: 1_000,
            },
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "BUY".into(),
                position_side: "LONG".into(),
                executed_qty: 1e200,
                avg_price: 2e120,
                total_pnl: 0.0,
                order_time_ms: 2_000,
                order_update_time_ms: 2_000,
            },
        ];
        let mut marks = HashMap::new();
        marks.insert("BTCUSDT".to_string(), 3e120);

        let positions = reconstruct_hidden_positions(&huge_orders, &[], &marks);
        assert_eq!(positions.len(), 1);
        assert!(positions[0].entry_price.is_finite());
        assert!(positions[0].unrealized_pnl.is_finite());
        assert!(positions[0].roe_pct.is_finite());

        let pos_json = serde_json::to_value(&positions[0]).expect("serialize position");
        assert!(pos_json["unrealized_pnl"].is_number(), "got {pos_json}");
        assert!(pos_json["roe_pct"].is_number(), "got {pos_json}");

        let timeline = build_operation_timeline(&huge_orders, 15_000);
        assert!(!timeline.is_empty());
        for node in &timeline {
            assert!(node.total_qty.is_finite());
            assert!(node.avg_price.is_finite());
            assert!(node.realized_pnl.is_finite());
            let node_json = serde_json::to_value(node).expect("serialize timeline node");
            assert!(node_json["avg_price"].is_number(), "got {node_json}");
            assert!(node_json["total_qty"].is_number(), "got {node_json}");
        }
    }

    #[test]
    fn test_issue_555_timeline_sanitizes_non_finite_pnl_and_leverage_uses_coin_m_notional() {
        let orders = vec![
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "BUY".into(),
                position_side: "LONG".into(),
                executed_qty: 2.0,
                avg_price: 90_000.0,
                total_pnl: 0.0,
                order_time_ms: 1_000,
                order_update_time_ms: 1_000,
            },
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "SELL".into(),
                position_side: "LONG".into(),
                executed_qty: 1.0,
                avg_price: 91_000.0,
                total_pnl: f64::NAN,
                order_time_ms: 20_000,
                order_update_time_ms: 20_000,
            },
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "SELL".into(),
                position_side: "LONG".into(),
                executed_qty: 0.5,
                avg_price: 91_500.0,
                total_pnl: f64::INFINITY,
                order_time_ms: 21_000,
                order_update_time_ms: 21_000,
            },
            RawOrderFill {
                symbol: "BTCUSDT".into(),
                side: "SELL".into(),
                position_side: "LONG".into(),
                executed_qty: 0.25,
                avg_price: 92_000.0,
                total_pnl: f64::NAN,
                order_time_ms: 50_000,
                order_update_time_ms: 50_000,
            },
        ];
        let timeline = build_operation_timeline(&orders, 15_000);
        assert_eq!(timeline.len(), 3);
        for node in &timeline {
            assert!(
                node.realized_pnl.is_finite(),
                "timeline node realized_pnl must stay finite, got {node:?}"
            );
        }
        assert_eq!(timeline[0].action, TimelineActionKind::ReduceTakeProfit);
        assert_eq!(timeline[0].realized_pnl, 0.0);
        assert_eq!(timeline[1].action, TimelineActionKind::ReduceTakeProfit);
        assert_eq!(timeline[1].realized_pnl, 0.0);

        let coin_m_pos = vec![TraderPosition {
            symbol: "BTCUSD_PERP".into(),
            side: PositionSideLabel::Long,
            qty: 10.0,
            entry_price: 95_000.0,
            mark_price: 96_000.0,
            unrealized_pnl: 0.0,
            roe_pct: 0.0,
            leverage: Some(10),
            leverage_inferred: false,
            is_hidden_penetrated: false,
        }];
        let summary = compute_three_tier_leverage(1_000.0, &coin_m_pos);
        // 10 BTCUSD_PERP contracts * $100 face value = $1,000 notional (NOT 10 * 96,000 = $960,000!)
        assert!(
            (summary.total_notional_usdt - 1_000.0).abs() < 1e-6,
            "COIN-M total_notional_usdt must be 1000.0, got {}",
            summary.total_notional_usdt
        );
        assert!(
            (summary.effective_leverage.expect("eff lev") - 1.0).abs() < 1e-6,
            "COIN-M effective_leverage must be 1.0x, got {:?}",
            summary.effective_leverage
        );
    }

    #[test]
    fn test_issue_660_diff_positions_detects_flip_and_leverage_adjustment() {
        // 1. Long -> Short flip on same symbol must emit 1 反手 alert (not separate close + open)
        let prev_flip = vec![TraderPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            qty: 2.0,
            entry_price: 94_000.0,
            mark_price: 95_000.0,
            unrealized_pnl: 2_000.0,
            roe_pct: 20.0,
            leverage: Some(10),
            leverage_inferred: false,
            is_hidden_penetrated: false,
        }];
        let curr_flip = vec![TraderPosition {
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Short,
            qty: 3.0,
            entry_price: 95_000.0,
            mark_price: 95_000.0,
            unrealized_pnl: 0.0,
            roe_pct: 0.0,
            leverage: Some(10),
            leverage_inferred: false,
            is_hidden_penetrated: false,
        }];
        let flip_alerts =
            diff_positions_for_alerts("p1", "鎏渊", &prev_flip, &curr_flip, false, 10_000);
        assert_eq!(flip_alerts.len(), 1, "flip must coalesce into 1 alert: {flip_alerts:?}");
        assert!(
            flip_alerts[0].title.contains("反手"),
            "expected 反手 title, got: {}",
            flip_alerts[0].title
        );

        // 2. Leverage adjustment without qty change must emit 调整...杠杆 alert
        let mut curr_lev = prev_flip.clone();
        curr_lev[0].leverage = Some(25);
        let lev_alerts =
            diff_positions_for_alerts("p1", "鎏渊", &prev_flip, &curr_lev, false, 20_000);
        assert_eq!(lev_alerts.len(), 1, "leverage adjustment must emit 1 alert: {lev_alerts:?}");
        assert!(
            lev_alerts[0].title.contains("杠杆") && lev_alerts[0].title.contains("10x") && lev_alerts[0].title.contains("25x"),
            "expected leverage change details, got: {}",
            lev_alerts[0].title
        );

        // 3. Margin deposit / withdraw detection with mark-price drift & closed-portfolio guards
        let dep = diff_margin_transfer_for_alert(
            "p1",
            "鎏渊",
            PortfolioStatus::Active,
            PortfolioStatus::Active,
            50_000.0,
            55_000.0,
            50_000.0,
            55_000.0,
            0.0,
            0.0,
            false,
            false,
            false,
            false,
            30_000,
        )
        .expect("flat deposit must trigger");
        assert!(dep.title.contains("追加保证金"));
        assert!(dep.title.contains("+5000.00"));

        let wd = diff_margin_transfer_for_alert(
            "p1",
            "鎏渊",
            PortfolioStatus::Active,
            PortfolioStatus::Active,
            60_000.0,
            52_000.0,
            58_000.0,
            50_000.0,
            100_000.0,
            100_000.0,
            true,
            true,
            false,
            true,
            40_000,
        )
        .expect("open-position large withdrawal must trigger");
        assert!(wd.title.contains("划出保证金"));
        assert!(wd.title.contains("-8000.00"));

        // Minor mark-price skew (5 USDT on 100k notional) must NOT trigger
        assert!(diff_margin_transfer_for_alert(
            "p1",
            "鎏渊",
            PortfolioStatus::Active,
            PortfolioStatus::Active,
            50_105.0,
            50_110.0,
            50_000.0,
            50_005.0,
            90_000.0,
            90_100.0,
            true,
            true,
            false,
            false,
            50_000,
        )
        .is_none());

        // Portfolio closure resetting balance to 0 must NOT trigger withdrawal
        assert!(diff_margin_transfer_for_alert(
            "p1",
            "鎏渊",
            PortfolioStatus::Active,
            PortfolioStatus::Closed,
            50_000.0,
            0.0,
            50_000.0,
            0.0,
            0.0,
            0.0,
            false,
            false,
            false,
            false,
            60_000,
        )
        .is_none());
    }
}
