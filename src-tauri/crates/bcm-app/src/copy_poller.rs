use crate::commands::{acquire_inflight_lock, present_alert_on_host, AppCoreState, PollerSyncSource, PollerSyncStatus};
use bcm_binance::{
    merge_fast_orders_with_cached, sanitize_trusted_media_url_opt, BinanceNetError,
    CopyTradeClient, TraderFullSnapshot, FAST_RETAINED_ORDERS,
};
use bcm_core::{
    build_operation_timeline, compute_three_tier_leverage, diff_positions_for_alerts,
    diff_trader_margin_for_alerts, reconstruct_hidden_positions, AlertEvent, PortfolioStatus,
    ThreeTierLeverage, TraderPosition, WatchTier,
};
use bcm_storage::{Storage, WatchedTraderRecord};
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};
#[cfg(feature = "ts-export")]
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct TraderPositionsDelta {
    pub portfolio_id: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub fetched_at_ms: i64,
    pub margin_balance_usdt: f64,
    pub leverage_summary: ThreeTierLeverage,
    pub positions: Vec<TraderPosition>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SnapshotIpcKind {
    None,
    Delta,
    Full,
}

const MAX_FRAGMENT_COALESCER_ENTRIES: usize = 512;

pub struct FragmentCoalescer {
    window_ms: i64,
    seen: Mutex<HashMap<String, i64>>,
}

impl FragmentCoalescer {
    pub fn new(window_ms: i64) -> Self {
        Self {
            window_ms,
            seen: Mutex::new(HashMap::new()),
        }
    }

    pub fn should_dispatch_external(&self, key: &str, now_ms: i64) -> bool {
        let mut guard = self.seen.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(&prev_ms) = guard.get(key) {
            if now_ms.saturating_sub(prev_ms) < self.window_ms {
                return false;
            }
        }
        if guard.len() >= 64 {
            guard.retain(|_, &mut prev_ms| now_ms.saturating_sub(prev_ms) < self.window_ms);
        }
        while guard.len() >= MAX_FRAGMENT_COALESCER_ENTRIES && !guard.contains_key(key) {
            if let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, &ts)| ts)
                .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest_key);
            } else {
                break;
            }
        }
        guard.insert(key.to_string(), now_ms);
        true
    }
}

#[derive(Debug, Clone)]
struct TraderBaseline {
    positions: Vec<TraderPosition>,
    position_show: bool,
    confirmed_margin_positions: Vec<TraderPosition>,
    confirmed_margin_balance_usdt: f64,
    confirmed_position_show: bool,
    pending_margin_dir: Option<bool>,
}

pub struct PollerAlertTracker {
    live_baselines: HashMap<String, TraderBaseline>,
    coalescer: FragmentCoalescer,
}

impl PollerAlertTracker {
    pub fn new(window_ms: i64) -> Self {
        Self {
            live_baselines: HashMap::new(),
            coalescer: FragmentCoalescer::new(window_ms),
        }
    }

    pub fn prune_unwatched(&mut self, active_ids: &HashSet<String>) {
        self.live_baselines.retain(|k, _| active_ids.contains(k));
    }

    pub fn seed_baseline_if_absent(&mut self, portfolio_id: &str, positions: &[TraderPosition]) {
        self.live_baselines
            .entry(portfolio_id.to_string())
            .or_insert_with(|| TraderBaseline {
                positions: positions.to_vec(),
                position_show: true,
                confirmed_margin_positions: positions.to_vec(),
                confirmed_margin_balance_usdt: 0.0,
                confirmed_position_show: true,
                pending_margin_dir: None,
            });
    }

    pub fn seed_baseline_from_snap(&mut self, portfolio_id: &str, snap: &TraderFullSnapshot) {
        self.live_baselines
            .entry(portfolio_id.to_string())
            .or_insert_with(|| TraderBaseline {
                positions: snap.positions.clone(),
                position_show: snap.position_show,
                confirmed_margin_positions: snap.positions.clone(),
                confirmed_margin_balance_usdt: snap.margin_balance_usdt,
                confirmed_position_show: snap.position_show,
                pending_margin_dir: None,
            });
    }

    pub fn ingest_poll(
        &mut self,
        trader: &WatchedTraderRecord,
        snap: &TraderFullSnapshot,
    ) -> Vec<(AlertEvent, bool)> {
        let Some(prev_base) = self.live_baselines.get(&trader.portfolio_id).cloned() else {
            // Initial hydration in this process: record baseline silently without firing stale alerts
            self.live_baselines.insert(
                trader.portfolio_id.clone(),
                TraderBaseline {
                    positions: snap.positions.clone(),
                    position_show: snap.position_show,
                    confirmed_margin_positions: snap.positions.clone(),
                    confirmed_margin_balance_usdt: snap.margin_balance_usdt,
                    confirmed_position_show: snap.position_show,
                    pending_margin_dir: None,
                },
            );
            return Vec::new();
        };

        let mut next_base = TraderBaseline {
            positions: snap.positions.clone(),
            position_show: snap.position_show,
            confirmed_margin_positions: prev_base.confirmed_margin_positions.clone(),
            confirmed_margin_balance_usdt: prev_base.confirmed_margin_balance_usdt,
            confirmed_position_show: prev_base.confirmed_position_show,
            pending_margin_dir: None,
        };

        if !trader.alerts_enabled {
            next_base.confirmed_margin_positions = snap.positions.clone();
            next_base.confirmed_margin_balance_usdt = snap.margin_balance_usdt;
            next_base.confirmed_position_show = snap.position_show;
            self.live_baselines.insert(trader.portfolio_id.clone(), next_base);
            return Vec::new();
        }

        let ts_ms = snap.effective_positions_fetched_at_ms();
        let mut alerts = diff_positions_for_alerts(
            &trader.portfolio_id,
            &snap.nickname,
            &prev_base.positions,
            &snap.positions,
            trader.phone_call_enabled,
            ts_ms,
        );
        if !alerts.is_empty() || prev_base.position_show != snap.position_show {
            next_base.confirmed_margin_positions = snap.positions.clone();
            next_base.confirmed_margin_balance_usdt = snap.margin_balance_usdt;
            next_base.confirmed_position_show = snap.position_show;
        } else if let Some(margin_ev) = diff_trader_margin_for_alerts(
            &trader.portfolio_id,
            &snap.nickname,
            &prev_base.confirmed_margin_positions,
            prev_base.confirmed_margin_balance_usdt,
            prev_base.confirmed_position_show,
            &snap.positions,
            snap.margin_balance_usdt,
            snap.position_show,
            trader.phone_call_enabled,
            ts_ms,
        ) {
            let is_add = margin_ev.cooldown_key.ends_with("margin-add");
            if prev_base.pending_margin_dir == Some(is_add) {
                // Confirmed across 2 consecutive polls: emit alert and advance confirmed baseline.
                alerts.push(margin_ev);
                next_base.confirmed_margin_positions = snap.positions.clone();
                next_base.confirmed_margin_balance_usdt = snap.margin_balance_usdt;
                next_base.confirmed_position_show = snap.position_show;
                next_base.pending_margin_dir = None;
            } else {
                // First observation: hold confirmed baseline and require next poll confirmation
                // to reject 1-poll REST/WS mark-price lag spikes.
                next_base.pending_margin_dir = Some(is_add);
            }
        } else {
            next_base.confirmed_margin_positions = snap.positions.clone();
            next_base.confirmed_margin_balance_usdt = snap.margin_balance_usdt;
            next_base.confirmed_position_show = snap.position_show;
            next_base.pending_margin_dir = None;
        }

        self.live_baselines.insert(trader.portfolio_id.clone(), next_base);

        alerts
            .into_iter()
            .map(|ev| {
                let first_in_burst = self
                    .coalescer
                    .should_dispatch_external(&ev.cooldown_key, ev.timestamp_ms);
                (ev, first_in_burst)
            })
            .collect()
    }
}

pub fn is_trader_poll_due(tier: WatchTier, last_polled_ms: Option<i64>, now_ms: i64) -> bool {
    let Some(last) = last_polled_ms else {
        return true;
    };
    let interval_ms = match tier {
        WatchTier::VipSubSecond => 1_000,
        WatchTier::StandardSilent => 15_000,
    };
    now_ms.saturating_sub(last) >= interval_ms
}

pub fn next_poll_anchor_after_error(now_ms: i64, err: &BinanceNetError) -> i64 {
    if err.is_ip_banned() {
        now_ms.saturating_add(30_000)
    } else if err.is_rate_limited() || matches!(err, BinanceNetError::AllEndpointsFailed(_)) {
        now_ms.saturating_add(5_000)
    } else {
        now_ms
    }
}

/// Computes `last_polled` anchor so `anchor + tier_interval` equals the intended error cooldown
/// without stacking `StandardSilent`'s 15s period on top of 30s/5s backoffs.
pub fn next_poll_anchor_after_error_for_tier(
    tier: WatchTier,
    now_ms: i64,
    err: &BinanceNetError,
) -> i64 {
    let interval_ms = match tier {
        WatchTier::VipSubSecond => 1_000,
        WatchTier::StandardSilent => 15_000,
    };
    let cooldown_ms = if err.is_ip_banned() {
        30_000
    } else if err.is_rate_limited() || matches!(err, BinanceNetError::AllEndpointsFailed(_)) {
        5_000
    } else {
        interval_ms
    };
    let target_due = now_ms.saturating_add(cooldown_ms.max(interval_ms));
    target_due.saturating_sub(interval_ms)
}

pub fn compute_copy_poller_global_throttle_ms(now_ms: i64, err: &BinanceNetError) -> Option<i64> {
    if err.is_ip_banned() || err.is_rate_limited() {
        Some(next_poll_anchor_after_error(now_ms, err))
    } else {
        None
    }
}

pub(crate) fn load_cached_snapshot(storage: &Storage, portfolio_id: &str) -> Option<TraderFullSnapshot> {
    storage
        .load_trader_snapshot_json(portfolio_id)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<TraderFullSnapshot>(&raw).ok())
        .map(|mut snap| {
            snap.avatar_url = sanitize_trusted_media_url_opt(snap.avatar_url.as_deref());
            snap
        })
}

pub(crate) fn reconcile_poller_snapshot(
    mut curr: TraderFullSnapshot,
    latest_db: Option<&TraderFullSnapshot>,
) -> Option<TraderFullSnapshot> {
    if let Some(db) = latest_db {
        let curr_pos_ts = curr.effective_positions_fetched_at_ms();
        let db_pos_ts = db.effective_positions_fetched_at_ms();
        if db_pos_ts > curr_pos_ts {
            return None;
        }
        curr.positions_fetched_at_ms = Some(curr_pos_ts);
        if curr.status != PortfolioStatus::Closed && db.time_range != curr.time_range {
            curr.time_range = db.time_range.clone();
            curr.roi_30d = db.roi_30d;
            curr.pnl_30d = db.pnl_30d;
            curr.mdd_30d = db.mdd_30d;
            curr.win_rate_30d = db.win_rate_30d;
            curr.sharp_ratio = db.sharp_ratio;
            curr.win_orders = db.win_orders;
            curr.total_orders = db.total_orders;
            curr.roi_curve = db.roi_curve.clone();
            curr.coin_preferences = db.coin_preferences.clone();
            curr.fetched_at_ms = curr.fetched_at_ms.max(db.fetched_at_ms);
        }
        if !curr.position_show
            && !db.position_show
            && db.recent_orders.len() > curr.recent_orders.len()
            && curr.recent_orders.len() >= 100
        {
            let curr_oldest = curr
                .recent_orders
                .iter()
                .map(|o| o.order_update_time_ms)
                .filter(|&t| t > 0)
                .min();
            let db_newest = db
                .recent_orders
                .iter()
                .map(|o| o.order_update_time_ms)
                .filter(|&t| t > 0)
                .max();
            let overlaps = match (curr_oldest, db_newest) {
                (Some(co), Some(dn)) => co <= dn,
                _ => true,
            };
            if overlaps {
                let prev_len = curr.recent_orders.len();
                let start_60d_ms = (curr.fetched_at_ms - 60_i64 * 86_400_000).max(0);
                curr.recent_orders = merge_fast_orders_with_cached(
                    curr.recent_orders,
                    Some(db.recent_orders.as_slice()),
                    start_60d_ms,
                    FAST_RETAINED_ORDERS,
                );
                curr.timeline = build_operation_timeline(&curr.recent_orders, 300_000);
                if curr.recent_orders.len() > prev_len {
                    let mut marks: HashMap<String, f64> = HashMap::new();
                    for p in db.positions.iter().chain(curr.positions.iter()) {
                        if p.mark_price.is_finite() && p.mark_price > 0.0 {
                            marks.insert(p.symbol.trim().to_ascii_uppercase(), p.mark_price);
                        }
                    }
                    curr.positions = reconstruct_hidden_positions(
                        &curr.recent_orders,
                        &curr.position_history,
                        &marks,
                    );
                    curr.leverage_summary =
                        compute_three_tier_leverage(curr.margin_balance_usdt, &curr.positions);
                }
            }
        }
    }
    Some(curr)
}

fn current_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub struct PollerSeedWindow {
    pub full_positions_ts: Option<i64>,
    pub process_started_ms: i64,
    pub now_ms: i64,
    pub allow_last_polled_seed: bool,
}

pub fn try_seed_from_fresh_cache(
    alert_tracker: &mut PollerAlertTracker,
    last_polled: &mut HashMap<String, i64>,
    last_full_hydration: &mut HashMap<String, i64>,
    trader: &WatchedTraderRecord,
    cached_snap: Option<&TraderFullSnapshot>,
    window: PollerSeedWindow,
) -> bool {
    if last_polled.contains_key(&trader.portfolio_id) {
        return false;
    }
    let Some(snap) = cached_snap else {
        return false;
    };
    // Only seed from snapshots fetched within the current process so a fast restart
    // never turns pre-restart SQLite state into a baseline and fires false alerts.
    let pos_ts = snap.effective_positions_fetched_at_ms();
    if pos_ts < window.process_started_ms
        || pos_ts <= 0
        || pos_ts > window.now_ms
        || window.now_ms.saturating_sub(pos_ts) >= 30_000
    {
        return false;
    }
    alert_tracker.seed_baseline_from_snap(&trader.portfolio_id, snap);
    if !window.allow_last_polled_seed {
        return false;
    }
    if let Some(pts) = window.full_positions_ts.filter(|&pts| {
        pts >= window.process_started_ms
            && pts <= window.now_ms
            && window.now_ms.saturating_sub(pts) < 30_000
    }) {
        last_full_hydration.insert(trader.portfolio_id.clone(), pts);
    }
    last_polled.insert(trader.portfolio_id.clone(), pos_ts);
    true
}

pub fn compute_next_poll_delay(
    watched: &[WatchedTraderRecord],
    last_polled: &HashMap<String, i64>,
    now_ms: i64,
) -> Option<Duration> {
    if watched.is_empty() {
        return None;
    }
    let mut min_wait_ms = i64::MAX;
    for trader in watched {
        let Some(&prev_ms) = last_polled.get(&trader.portfolio_id) else {
            return Some(Duration::ZERO);
        };
        let interval_ms = match trader.tier {
            WatchTier::VipSubSecond => 1_000,
            WatchTier::StandardSilent => 15_000,
        };
        let due_at = prev_ms.saturating_add(interval_ms);
        let wait_ms = due_at.saturating_sub(now_ms).max(0);
        min_wait_ms = min_wait_ms.min(wait_ms);
        if min_wait_ms == 0 {
            return Some(Duration::ZERO);
        }
    }
    Some(Duration::from_millis(min_wait_ms.clamp(25, 60_000) as u64))
}

fn positions_structurally_equal(a: &[TraderPosition], b: &[TraderPosition]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(pa, pb)| {
            pa.symbol == pb.symbol
                && pa.side == pb.side
                && pa.qty == pb.qty
                && pa.entry_price == pb.entry_price
                && pa.leverage == pb.leverage
                && pa.leverage_inferred == pb.leverage_inferred
                && pa.is_hidden_penetrated == pb.is_hidden_penetrated
        })
}

pub fn snapshot_has_structural_changes(
    prev: &TraderFullSnapshot,
    curr: &TraderFullSnapshot,
) -> bool {
    prev.portfolio_id != curr.portfolio_id
        || prev.nickname != curr.nickname
        || prev.avatar_url != curr.avatar_url
        || prev.status != curr.status
        || prev.position_show != curr.position_show
        || prev.time_range != curr.time_range
        || prev.current_copy_count != curr.current_copy_count
        || prev.max_copy_count != curr.max_copy_count
        || prev.total_copy_count != curr.total_copy_count
        || prev.close_lead_count != curr.close_lead_count
        || prev.aum_usdt != curr.aum_usdt
        || prev.copy_aum_usdt != curr.copy_aum_usdt
        || prev.copier_pnl_usdt != curr.copier_pnl_usdt
        || prev.profit_sharing_rate != curr.profit_sharing_rate
        || prev.min_copy_usdt != curr.min_copy_usdt
        || prev.roi_30d != curr.roi_30d
        || prev.pnl_30d != curr.pnl_30d
        || prev.mdd_30d != curr.mdd_30d
        || prev.win_rate_30d != curr.win_rate_30d
        || prev.sharp_ratio != curr.sharp_ratio
        || prev.win_orders != curr.win_orders
        || prev.total_orders != curr.total_orders
        || prev.tags != curr.tags
        || prev.roi_curve != curr.roi_curve
        || prev.coin_preferences != curr.coin_preferences
        || !positions_structurally_equal(&prev.positions, &curr.positions)
        || prev.timeline != curr.timeline
        || prev.recent_orders != curr.recent_orders
        || prev.position_history != curr.position_history
}

pub fn snapshot_has_ui_changes(prev: &TraderFullSnapshot, curr: &TraderFullSnapshot) -> bool {
    snapshot_has_structural_changes(prev, curr)
        || prev.margin_balance_usdt != curr.margin_balance_usdt
        || prev.positions != curr.positions
        || prev.leverage_summary != curr.leverage_summary
}

const DEFAULT_SINGLE_POLL_FAST_TIMEOUT: Duration = Duration::from_secs(12);
const DEFAULT_SINGLE_POLL_FULL_TIMEOUT: Duration = Duration::from_secs(25);

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn process_polled_snapshot_with_kind(
    state: &AppCoreState,
    curr_snap: TraderFullSnapshot,
    last_db_persisted_ms: Option<i64>,
    now_ms: i64,
) -> Option<(TraderFullSnapshot, SnapshotIpcKind, bool)> {
    process_polled_snapshot_with_epoch(state, curr_snap, last_db_persisted_ms, now_ms, None).await
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn process_polled_snapshot_with_epoch(
    state: &AppCoreState,
    curr_snap: TraderFullSnapshot,
    last_db_persisted_ms: Option<i64>,
    now_ms: i64,
    expected_network_epoch: Option<u64>,
) -> Option<(TraderFullSnapshot, SnapshotIpcKind, bool)> {
    process_polled_snapshot_with_guards(
        state,
        curr_snap,
        last_db_persisted_ms,
        now_ms,
        expected_network_epoch,
        false,
    )
    .await
}

pub(crate) async fn process_polled_snapshot_with_guards(
    state: &AppCoreState,
    curr_snap: TraderFullSnapshot,
    last_db_persisted_ms: Option<i64>,
    now_ms: i64,
    expected_network_epoch: Option<u64>,
    require_watched: bool,
) -> Option<(TraderFullSnapshot, SnapshotIpcKind, bool)> {
    if let Some(ep) = expected_network_epoch {
        if state.network_epoch() != ep {
            return None;
        }
    }
    if require_watched && state.find_watched_trader_cached(&curr_snap.portfolio_id).is_none() {
        return None;
    }
    let pid_lock =
        acquire_inflight_lock(&state.trader_snapshot_inflight, curr_snap.portfolio_id.clone())
            .await;
    let _permit = pid_lock.lock().await;

    if let Some(ep) = expected_network_epoch {
        if state.network_epoch() != ep {
            return None;
        }
    }
    if require_watched && state.find_watched_trader_cached(&curr_snap.portfolio_id).is_none() {
        return None;
    }

    let latest_mem = state.load_latest_trader_snapshot(&curr_snap.portfolio_id).await;
    let reconciled = reconcile_poller_snapshot(curr_snap, latest_mem.as_ref())?;
    let ui_changed = latest_mem
        .as_ref()
        .is_none_or(|prev| snapshot_has_ui_changes(prev, &reconciled));
    let structural_changed = latest_mem
        .as_ref()
        .is_none_or(|prev| snapshot_has_structural_changes(prev, &reconciled));
    let emit_kind = if structural_changed {
        SnapshotIpcKind::Full
    } else if ui_changed {
        SnapshotIpcKind::Delta
    } else {
        SnapshotIpcKind::None
    };
    let should_persist = structural_changed
        || (ui_changed
            && last_db_persisted_ms.is_none_or(|t| now_ms.saturating_sub(t) >= 30_000));

    if expected_network_epoch.is_some_and(|ep| state.network_epoch() != ep) {
        return None;
    }
    if require_watched && state.find_watched_trader_cached(&reconciled.portfolio_id).is_none() {
        return None;
    }
    let mut did_persist = false;
    if should_persist {
        let storage = state.active_storage();
        let snap_for_db = reconciled.clone();
        let persist_res = tokio::task::spawn_blocking(move || -> Result<bool, String> {
            let json_str = serde_json::to_string(&snap_for_db).map_err(|e| e.to_string())?;
            if require_watched {
                storage
                    .save_watched_trader_snapshot_json(&snap_for_db.portfolio_id, &json_str)
                    .map_err(|e| e.to_string())
            } else {
                storage
                    .save_trader_snapshot_json(&snap_for_db.portfolio_id, &json_str)
                    .map_err(|e| e.to_string())?;
                Ok(true)
            }
        })
        .await;
        match persist_res {
            Ok(Ok(true)) => {
                did_persist = true;
            }
            Ok(Ok(false)) => {
                state.purge_trader_memory_caches(&reconciled.portfolio_id).await;
                return None;
            }
            Ok(Err(err)) => {
                eprintln!(
                    "[bcm-app] copy_poller failed to persist snapshot for {}: {err}",
                    reconciled.portfolio_id
                );
                bcm_storage::log_event(
                    bcm_storage::LogLevel::Error,
                    "copy_poller",
                    &format!("failed to persist snapshot for {}: {err}", reconciled.portfolio_id),
                );
            }
            Err(err) => {
                eprintln!(
                    "[bcm-app] copy_poller persist task failed for {}: {err}",
                    reconciled.portfolio_id
                );
                bcm_storage::log_event(
                    bcm_storage::LogLevel::Error,
                    "copy_poller",
                    &format!("persist task failed for {}: {err}", reconciled.portfolio_id),
                );
            }
        }
    }
    if expected_network_epoch.is_some_and(|ep| state.network_epoch() != ep) {
        return None;
    }
    if require_watched && state.find_watched_trader_cached(&reconciled.portfolio_id).is_none() {
        state.purge_trader_memory_caches(&reconciled.portfolio_id).await;
        return None;
    }
    state
        .update_latest_trader_snapshot_for_epoch(&reconciled, expected_network_epoch)
        .await;
    let pos_ts = reconciled.effective_positions_fetched_at_ms();
    state
        .record_fresh_trader_snapshot_for_epoch(&reconciled, pos_ts, expected_network_epoch)
        .await;
    Some((reconciled, emit_kind, did_persist))
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn process_polled_snapshot(
    state: &AppCoreState,
    curr_snap: TraderFullSnapshot,
    last_db_persisted_ms: Option<i64>,
    now_ms: i64,
) -> Option<(TraderFullSnapshot, bool, bool)> {
    process_polled_snapshot_with_kind(state, curr_snap, last_db_persisted_ms, now_ms)
        .await
        .map(|(snap, kind, persisted)| (snap, kind != SnapshotIpcKind::None, persisted))
}

struct CopyPollerShared {
    process_started_ms: i64,
    alert_tracker: Mutex<PollerAlertTracker>,
    global_throttle: Mutex<(u64, i64)>,
    last_poll_error: Mutex<HashSet<String>>,
    last_db_persisted: Mutex<HashMap<String, i64>>,
}

impl CopyPollerShared {
    fn new(process_started_ms: i64) -> Self {
        Self {
            process_started_ms,
            alert_tracker: Mutex::new(PollerAlertTracker::new(15_000)),
            global_throttle: Mutex::new((0, 0)),
            last_poll_error: Mutex::new(HashSet::new()),
            last_db_persisted: Mutex::new(HashMap::new()),
        }
    }

    fn update_global_throttle(&self, until_ms: i64, epoch: u64) {
        let mut guard = self
            .global_throttle
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let (cur_epoch, cur_until) = *guard;
        if epoch > cur_epoch || (epoch == cur_epoch && until_ms > cur_until) {
            *guard = (epoch, until_ms);
        }
    }

    fn active_global_throttle(&self, current_epoch: u64) -> Option<i64> {
        let (ep, until) = *self
            .global_throttle
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if ep == current_epoch && until > 0 {
            Some(until)
        } else {
            None
        }
    }
}

struct PollTaskOutcome {
    portfolio_id: String,
    poll_started_ms: i64,
    full_hydrated: bool,
    err: Option<BinanceNetError>,
}

struct TraderPollJob {
    trader: WatchedTraderRecord,
    cached_snap: Option<TraderFullSnapshot>,
    needs_full: bool,
    mark_prices: Arc<HashMap<String, f64>>,
    reference_prices: Arc<HashMap<String, f64>>,
    poll_started: i64,
    poll_timeout: Option<Duration>,
}

async fn run_single_trader_poll(
    app: Option<AppHandle>,
    state: Arc<AppCoreState>,
    shared: Arc<CopyPollerShared>,
    client: CopyTradeClient,
    job: TraderPollJob,
    req_epoch: u64,
) -> PollTaskOutcome {
    let TraderPollJob {
        trader,
        cached_snap,
        needs_full,
        mark_prices,
        reference_prices,
        poll_started,
        poll_timeout,
    } = job;
    let timeout_dur = poll_timeout.unwrap_or(if needs_full {
        DEFAULT_SINGLE_POLL_FULL_TIMEOUT
    } else {
        DEFAULT_SINGLE_POLL_FAST_TIMEOUT
    });
    let net_notified = state.network_epoch_notify.notified();
    tokio::pin!(net_notified);
    net_notified.as_mut().enable();
    if state.network_epoch() != req_epoch || state.shutdown.is_cancelled() {
        return PollTaskOutcome {
            portfolio_id: trader.portfolio_id,
            poll_started_ms: poll_started,
            full_hydrated: false,
            err: None,
        };
    }

    let fetch_fut = async {
        if needs_full {
            let target_range = cached_snap
                .as_ref()
                .map(|c| c.time_range.as_str())
                .unwrap_or("30D");
            client
                .fetch_trader_snapshot_with_prices(
                    &trader.portfolio_id,
                    target_range,
                    &mark_prices,
                    &reference_prices,
                )
                .await
        } else {
            client
                .fetch_trader_positions_fast_with_prices(
                    &trader.portfolio_id,
                    cached_snap.as_ref(),
                    Some(&trader.nickname),
                    &mark_prices,
                    &reference_prices,
                )
                .await
        }
    };

    let fetch_res = tokio::select! {
        _ = state.shutdown.cancelled() => {
            return PollTaskOutcome {
                portfolio_id: trader.portfolio_id,
                poll_started_ms: poll_started,
                full_hydrated: false,
                err: None,
            };
        }
        _ = &mut net_notified => {
            if state.network_epoch() != req_epoch {
                return PollTaskOutcome {
                    portfolio_id: trader.portfolio_id,
                    poll_started_ms: poll_started,
                    full_hydrated: false,
                    err: None,
                };
            }
            // Spurious wake without epoch change? Fallback to timed fetch below would lose fut;
            // only epoch bump triggers notify_waiters on network_epoch_notify, so treat epoch check.
            return PollTaskOutcome {
                portfolio_id: trader.portfolio_id,
                poll_started_ms: poll_started,
                full_hydrated: false,
                err: None,
            };
        }
        res = tokio::time::timeout(timeout_dur, fetch_fut) => {
            match res {
                Ok(inner) => inner,
                Err(_) => Err(BinanceNetError::AllEndpointsFailed(format!(
                    "单带单员轮询超时 (>{}ms)",
                    timeout_dur.as_millis()
                ))),
            }
        }
    };

    let mut curr_snap = match fetch_res {
        Ok(snap) => {
            if state.network_epoch() != req_epoch {
                return PollTaskOutcome {
                    portfolio_id: trader.portfolio_id,
                    poll_started_ms: poll_started,
                    full_hydrated: false,
                    err: None,
                };
            }
            let cleared_all = {
                let mut errs = shared
                    .last_poll_error
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                errs.remove(&trader.portfolio_id) && errs.is_empty()
            };
            if cleared_all {
                if let Some(ref app_handle) = app {
                    let _ = app_handle.emit(
                        "poller-sync-status",
                        PollerSyncStatus::ok(PollerSyncSource::Copy, current_epoch_ms()),
                    );
                }
            }
            snap
        }
        Err(err) => {
            if state.network_epoch() != req_epoch {
                return PollTaskOutcome {
                    portfolio_id: trader.portfolio_id,
                    poll_started_ms: poll_started,
                    full_hydrated: false,
                    err: None,
                };
            }
            let err_now_ms = current_epoch_ms();
            let raw_err_msg = err.to_string();
            let status_payload =
                PollerSyncStatus::failure(PollerSyncSource::Copy, &raw_err_msg, err_now_ms);
            let safe_err_msg = status_payload.error.as_deref().unwrap_or("");
            let first_err = {
                let mut errs = shared
                    .last_poll_error
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                errs.insert(trader.portfolio_id.clone())
            };
            if first_err {
                eprintln!(
                    "[bcm-app] copy_poller fetch failed for {}: {safe_err_msg}",
                    trader.portfolio_id
                );
                bcm_storage::log_event(
                    bcm_storage::LogLevel::Warn,
                    "copy_poller",
                    &format!("fetch failed for {}: {safe_err_msg}", trader.portfolio_id),
                );
            }
            if let Some(ref app_handle) = app {
                let _ = app_handle.emit("poller-sync-status", status_payload);
            }
            return PollTaskOutcome {
                portfolio_id: trader.portfolio_id,
                poll_started_ms: poll_started,
                full_hydrated: false,
                err: Some(err),
            };
        }
    };

    let Some(latest_before_save) = state.find_watched_trader_cached(&trader.portfolio_id) else {
        return PollTaskOutcome {
            portfolio_id: trader.portfolio_id,
            poll_started_ms: poll_started,
            full_hydrated: false,
            err: None,
        };
    };
    if curr_snap.nickname == latest_before_save.portfolio_id
        && !latest_before_save.nickname.trim().is_empty()
    {
        curr_snap.nickname = latest_before_save.nickname.clone();
    }

    let prev_persist_ms = {
        let map = shared
            .last_db_persisted
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        map.get(&trader.portfolio_id).copied()
    };
    let Some((curr_snap, emit_kind, did_persist)) = process_polled_snapshot_with_guards(
        &state,
        curr_snap,
        prev_persist_ms,
        poll_started,
        Some(req_epoch),
        true,
    )
    .await
    else {
        return PollTaskOutcome {
            portfolio_id: trader.portfolio_id,
            poll_started_ms: poll_started,
            full_hydrated: false,
            err: None,
        };
    };
    if did_persist {
        shared
            .last_db_persisted
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(trader.portfolio_id.clone(), poll_started);
    }

    let Some(latest_trader) = state.find_watched_trader_cached(&trader.portfolio_id) else {
        state.purge_trader_memory_caches(&trader.portfolio_id).await;
        return PollTaskOutcome {
            portfolio_id: trader.portfolio_id,
            poll_started_ms: poll_started,
            full_hydrated: false,
            err: None,
        };
    };

    if let Some(ref app_handle) = app {
        match emit_kind {
            SnapshotIpcKind::Full => {
                let _ = app_handle.emit("trader-snapshot-updated", &curr_snap);
            }
            SnapshotIpcKind::Delta => {
                let delta = TraderPositionsDelta {
                    portfolio_id: curr_snap.portfolio_id.clone(),
                    fetched_at_ms: curr_snap.effective_positions_fetched_at_ms(),
                    margin_balance_usdt: curr_snap.margin_balance_usdt,
                    leverage_summary: curr_snap.leverage_summary.clone(),
                    positions: curr_snap.positions.clone(),
                };
                let _ = app_handle.emit("trader-positions-delta", &delta);
            }
            SnapshotIpcKind::None => {}
        }
    }

    // Always evaluate alert diffs against PollerAlertTracker's own baseline even if
    // concurrent UI detail/comparison fetches already populated latest_trader_snapshots.
    let emitted = {
        let mut tracker = shared
            .alert_tracker
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        tracker.ingest_poll(&latest_trader, &curr_snap)
    };
    if let Some(ref app_handle) = app {
        if state
            .find_watched_trader_cached(&latest_trader.portfolio_id)
            .is_some_and(|w| w.alerts_enabled)
        {
            for (ev, first_in_burst) in emitted {
                present_alert_on_host(app_handle, &state, &ev, first_in_burst);
                if first_in_burst {
                    state.trigger_feishu_alarm_if_enabled(Some(app_handle), ev.clone());
                    state.spawn_alert_dispatch(ev);
                }
            }
        }
    }

    PollTaskOutcome {
        portfolio_id: trader.portfolio_id,
        poll_started_ms: poll_started,
        full_hydrated: needs_full,
        err: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_poll_join_result(
    state: &AppCoreState,
    shared: &CopyPollerShared,
    target_tier: WatchTier,
    observed_network_epoch: u64,
    res: Result<PollTaskOutcome, tokio::task::JoinError>,
    in_flight_ids: &mut HashSet<String>,
    in_flight_tasks: &mut HashMap<tokio::task::Id, String>,
    last_polled: &mut HashMap<String, i64>,
    last_full_hydration: &mut HashMap<String, i64>,
) -> bool {
    let outcome = match res {
        Ok(outcome) => {
            in_flight_tasks.retain(|_, pid| pid != &outcome.portfolio_id);
            outcome
        }
        Err(join_err) => {
            if let Some(pid) = in_flight_tasks.remove(&join_err.id()) {
                in_flight_ids.remove(&pid);
            }
            return false;
        }
    };
    in_flight_ids.remove(&outcome.portfolio_id);
    let epoch_valid = state.network_epoch() == observed_network_epoch;
    let mut hit_global_throttle = false;
    if let Some(err) = outcome.err {
        if epoch_valid {
            let err_now_ms = current_epoch_ms();
            let anchor = next_poll_anchor_after_error_for_tier(target_tier, err_now_ms, &err);
            last_polled.insert(outcome.portfolio_id, anchor);
            if let Some(global_until) = compute_copy_poller_global_throttle_ms(err_now_ms, &err) {
                shared.update_global_throttle(global_until, observed_network_epoch);
                hit_global_throttle = true;
            }
        }
    } else if epoch_valid && outcome.full_hydrated {
        last_full_hydration.insert(outcome.portfolio_id, outcome.poll_started_ms);
    }
    hit_global_throttle
}

async fn run_copy_tier_poller_with_client(
    app: Option<AppHandle>,
    state: Arc<AppCoreState>,
    target_tier: WatchTier,
    shared: Arc<CopyPollerShared>,
    client_override: Option<CopyTradeClient>,
) {
    run_copy_tier_poller_with_options(app, state, target_tier, shared, client_override, None).await;
}

async fn run_copy_tier_poller_with_options(
    app: Option<AppHandle>,
    state: Arc<AppCoreState>,
    target_tier: WatchTier,
    shared: Arc<CopyPollerShared>,
    client_override: Option<CopyTradeClient>,
    poll_timeout_override: Option<Duration>,
) {
    let mut last_polled: HashMap<String, i64> = HashMap::new();
    let mut last_full_hydration: HashMap<String, i64> = HashMap::new();
    let mut in_flight_ids: HashSet<String> = HashSet::new();
    let mut in_flight_tasks: HashMap<tokio::task::Id, String> = HashMap::new();
    let mut join_set: tokio::task::JoinSet<PollTaskOutcome> = tokio::task::JoinSet::new();
    let mut observed_network_epoch = state.network_epoch();
    let max_in_flight = match target_tier {
        WatchTier::VipSubSecond => 3,
        WatchTier::StandardSilent => 2,
    };

    loop {
        if state.shutdown.is_cancelled() {
            join_set.abort_all();
            break;
        }

        let current_network_epoch = state.network_epoch();
        if current_network_epoch != observed_network_epoch {
            observed_network_epoch = current_network_epoch;
            // Abort & drop old JoinSet immediately so stale-epoch outcomes cannot drain in the new epoch.
            join_set.abort_all();
            join_set = tokio::task::JoinSet::new();
            in_flight_ids.clear();
            in_flight_tasks.clear();
            last_polled.clear();
            last_full_hydration.clear();
        }

        while let Some(res) = join_set.try_join_next() {
            handle_poll_join_result(
                &state,
                &shared,
                target_tier,
                observed_network_epoch,
                res,
                &mut in_flight_ids,
                &mut in_flight_tasks,
                &mut last_polled,
                &mut last_full_hydration,
            );
        }

        let now_ms = current_epoch_ms();
        if let Some(throttle_until) = shared.active_global_throttle(observed_network_epoch) {
            if now_ms < throttle_until {
                let wait_ms = (throttle_until - now_ms).clamp(50, 60_000) as u64;
                let net_notified = state.network_epoch_notify.notified();
                tokio::pin!(net_notified);
                net_notified.as_mut().enable();
                if state.network_epoch() != observed_network_epoch {
                    continue;
                }
                tokio::select! {
                    _ = state.shutdown.cancelled() => {
                        join_set.abort_all();
                        break;
                    }
                    _ = &mut net_notified => continue,
                    Some(res) = join_set.join_next(), if !join_set.is_empty() => {
                        handle_poll_join_result(
                            &state,
                            &shared,
                            target_tier,
                            observed_network_epoch,
                            res,
                            &mut in_flight_ids,
                            &mut in_flight_tasks,
                            &mut last_polled,
                            &mut last_full_hydration,
                        );
                        continue;
                    }
                    _ = tokio::time::sleep(Duration::from_millis(wait_ms)) => continue,
                }
            }
        }

        let observed_epoch = state.watched_traders_epoch.load(Ordering::Acquire);
        let all_watched = state.list_watched_traders_cached();
        let all_ids: HashSet<String> = all_watched
            .iter()
            .map(|w| w.portfolio_id.clone())
            .collect();
        let tier_watched: Vec<WatchedTraderRecord> = all_watched
            .into_iter()
            .filter(|w| w.tier == target_tier)
            .collect();
        let tier_ids: HashSet<String> = tier_watched
            .iter()
            .map(|w| w.portfolio_id.clone())
            .collect();

        {
            let mut tracker = shared
                .alert_tracker
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            tracker.prune_unwatched(&all_ids);
        }
        {
            let mut db_map = shared
                .last_db_persisted
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            db_map.retain(|k, _| all_ids.contains(k));
        }
        last_polled.retain(|k, _| tier_ids.contains(k));
        last_full_hydration.retain(|k, _| tier_ids.contains(k));

        let had_poll_errors = {
            let mut errs = shared
                .last_poll_error
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let had = !errs.is_empty();
            errs.retain(|k| all_ids.contains(k));
            had && errs.is_empty()
        };
        if had_poll_errors {
            if let Some(ref app_handle) = app {
                let _ = app_handle.emit(
                    "poller-sync-status",
                    PollerSyncStatus::ok(PollerSyncSource::Copy, current_epoch_ms()),
                );
            }
        }

        let notified = state.watched_traders_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let net_notified = state.network_epoch_notify.notified();
        tokio::pin!(net_notified);
        net_notified.as_mut().enable();
        if state.watched_traders_epoch.load(Ordering::Acquire) != observed_epoch
            || state.network_epoch() != observed_network_epoch
        {
            continue;
        }

        let idle_tier_watched: Vec<WatchedTraderRecord> = tier_watched
            .into_iter()
            .filter(|w| !in_flight_ids.contains(&w.portfolio_id))
            .collect();
        let has_slot = in_flight_ids.len() < max_in_flight;
        let now_ms = current_epoch_ms();
        let next_delay = if has_slot {
            compute_next_poll_delay(&idle_tier_watched, &last_polled, now_ms)
        } else {
            None
        };

        match next_delay {
            Some(delay) if delay.is_zero() => {}
            Some(delay) => {
                tokio::select! {
                    _ = state.shutdown.cancelled() => {
                        join_set.abort_all();
                        break;
                    }
                    _ = &mut notified => continue,
                    _ = &mut net_notified => continue,
                    Some(res) = join_set.join_next(), if !join_set.is_empty() => {
                        handle_poll_join_result(
                            &state,
                            &shared,
                            target_tier,
                            observed_network_epoch,
                            res,
                            &mut in_flight_ids,
                            &mut in_flight_tasks,
                            &mut last_polled,
                            &mut last_full_hydration,
                        );
                        continue;
                    }
                    _ = tokio::time::sleep(delay) => {}
                }
            }
            None => {
                tokio::select! {
                    _ = state.shutdown.cancelled() => {
                        join_set.abort_all();
                        break;
                    }
                    _ = &mut notified => continue,
                    _ = &mut net_notified => continue,
                    Some(res) = join_set.join_next(), if !join_set.is_empty() => {
                        handle_poll_join_result(
                            &state,
                            &shared,
                            target_tier,
                            observed_network_epoch,
                            res,
                            &mut in_flight_ids,
                            &mut in_flight_tasks,
                            &mut last_polled,
                            &mut last_full_hydration,
                        );
                        continue;
                    }
                }
            }
        }

        if state.network_epoch() != observed_network_epoch {
            continue;
        }

        let available_slots = max_in_flight.saturating_sub(in_flight_ids.len());
        if available_slots == 0 {
            continue;
        }

        let candidates: Vec<WatchedTraderRecord> = state
            .list_watched_traders_cached()
            .into_iter()
            .filter(|w| w.tier == target_tier && !in_flight_ids.contains(&w.portfolio_id))
            .collect();
        if candidates.is_empty() {
            continue;
        }

        let prefetched = join_all(candidates.iter().map(|trader| {
            let state_ref = &state;
            let need_seed_meta = !last_polled.contains_key(&trader.portfolio_id);
            async move {
                let cached = state_ref
                    .load_latest_trader_snapshot(&trader.portfolio_id)
                    .await;
                if need_seed_meta {
                    let (snap_epoch, full_pts) = tokio::join!(
                        state_ref.latest_trader_snapshot_epoch(&trader.portfolio_id),
                        state_ref.fresh_trader_positions_ts_in_memory(&trader.portfolio_id)
                    );
                    (cached, Some((snap_epoch, full_pts)))
                } else {
                    (cached, None)
                }
            }
        }))
        .await;

        let mut due_queue: Vec<(WatchedTraderRecord, Option<TraderFullSnapshot>, bool, i64)> =
            Vec::new();
        for (trader, (cached_snap, seed_meta)) in candidates.into_iter().zip(prefetched) {
            if state.shutdown.is_cancelled() {
                join_set.abort_all();
                return;
            }
            if let Some((snap_epoch, full_pts)) = seed_meta {
                let seed_now_ms = current_epoch_ms();
                let mut tracker = shared
                    .alert_tracker
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                try_seed_from_fresh_cache(
                    &mut tracker,
                    &mut last_polled,
                    &mut last_full_hydration,
                    &trader,
                    cached_snap.as_ref(),
                    PollerSeedWindow {
                        full_positions_ts: full_pts,
                        process_started_ms: shared.process_started_ms,
                        now_ms: seed_now_ms,
                        allow_last_polled_seed: observed_network_epoch == 0
                            || snap_epoch == Some(observed_network_epoch),
                    },
                );
            }
            let trader_now_ms = current_epoch_ms();
            let prev_poll = last_polled.get(&trader.portfolio_id).copied();
            if !is_trader_poll_due(trader.tier, prev_poll, trader_now_ms) {
                continue;
            }
            let poll_started = current_epoch_ms();
            last_polled.insert(trader.portfolio_id.clone(), poll_started);
            let needs_full = cached_snap.is_none()
                || last_full_hydration
                    .get(&trader.portfolio_id)
                    .is_none_or(|&t| poll_started.saturating_sub(t) >= 30_000);
            due_queue.push((trader, cached_snap, needs_full, poll_started));
            if due_queue.len() >= available_slots {
                break;
            }
        }

        if due_queue.is_empty() {
            continue;
        }

        let (mark_prices, reference_prices) = tokio::join!(
            state.snapshot_mark_prices(),
            state.snapshot_reference_prices()
        );
        let mark_prices = Arc::new(mark_prices);
        let reference_prices = Arc::new(reference_prices);
        let poll_epoch = state.network_epoch();
        if poll_epoch != observed_network_epoch {
            continue;
        }
        let client = match client_override {
            Some(ref c) => c.clone(),
            None => state.copy_client().await,
        };

        for (trader, cached_snap, needs_full, poll_started) in due_queue {
            let pid = trader.portfolio_id.clone();
            let handle = join_set.spawn(run_single_trader_poll(
                app.clone(),
                state.clone(),
                shared.clone(),
                client.clone(),
                TraderPollJob {
                    trader,
                    cached_snap,
                    needs_full,
                    mark_prices: Arc::clone(&mark_prices),
                    reference_prices: Arc::clone(&reference_prices),
                    poll_started,
                    poll_timeout: poll_timeout_override,
                },
                poll_epoch,
            ));
            in_flight_ids.insert(pid.clone());
            in_flight_tasks.insert(handle.id(), pid);
        }
    }
}

pub fn spawn_copy_monitor_poller(app: AppHandle, state: Arc<AppCoreState>) {
    let shared = Arc::new(CopyPollerShared::new(current_epoch_ms()));
    let app_vip = app.clone();
    let state_vip = state.clone();
    let shared_vip = shared.clone();
    crate::spawn_supervised_worker(
        "copy-poller-vip",
        Some(app.clone()),
        state.clone(),
        move || {
            run_copy_tier_poller_with_client(
                Some(app_vip.clone()),
                state_vip.clone(),
                WatchTier::VipSubSecond,
                shared_vip.clone(),
                None,
            )
        },
    );
    let app_std = app.clone();
    let state_std = state.clone();
    crate::spawn_supervised_worker(
        "copy-poller-standard",
        Some(app),
        state,
        move || {
            run_copy_tier_poller_with_client(
                Some(app_std.clone()),
                state_std.clone(),
                WatchTier::StandardSilent,
                shared.clone(),
                None,
            )
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fragment_burst_coalescer_fires_first_immediately_and_suppresses_15s_followups() {
        let coalescer = FragmentCoalescer::new(15_000);

        assert!(coalescer.should_dispatch_external("trader:p1:BTCUSDT:Long:entry", 1_000));
        assert!(!coalescer.should_dispatch_external("trader:p1:BTCUSDT:Long:entry", 3_000));
        assert!(!coalescer.should_dispatch_external("trader:p1:BTCUSDT:Long:entry", 15_000));
        assert!(coalescer.should_dispatch_external("trader:p1:BTCUSDT:Long:exit", 5_000));
        assert!(coalescer.should_dispatch_external("trader:p1:BTCUSDT:Long:entry", 16_500));
    }

    #[test]
    fn test_tier_schedule_due_check_respects_vip_and_standard_cadence() {
        assert!(is_trader_poll_due(WatchTier::VipSubSecond, None, 10_000));
        assert!(!is_trader_poll_due(
            WatchTier::VipSubSecond,
            Some(9_400),
            10_000
        ));
        assert!(is_trader_poll_due(
            WatchTier::VipSubSecond,
            Some(8_900),
            10_000
        ));

        assert!(!is_trader_poll_due(
            WatchTier::StandardSilent,
            Some(2_000),
            10_000
        ));
        assert!(is_trader_poll_due(
            WatchTier::StandardSilent,
            Some(2_000),
            18_000
        ));

        let busy_anchor =
            next_poll_anchor_after_error(10_000, &BinanceNetError::BusinessBusy("11012005".into()));
        assert!(!is_trader_poll_due(
            WatchTier::VipSubSecond,
            Some(busy_anchor),
            12_000
        ));
        assert!(is_trader_poll_due(
            WatchTier::VipSubSecond,
            Some(busy_anchor),
            16_500
        ));

        let ban_anchor = next_poll_anchor_after_error(
            10_000,
            &BinanceNetError::AllEndpointsFailed(
                "https://www.binance.com -> ip banned: HTTP 418 (cooldown 60s remaining)".into(),
            ),
        );
        assert!(!is_trader_poll_due(
            WatchTier::VipSubSecond,
            Some(ban_anchor),
            35_000
        ));
        assert!(is_trader_poll_due(
            WatchTier::VipSubSecond,
            Some(ban_anchor),
            41_500
        ));
    }

    #[test]
    fn test_poller_alert_tracker_skips_startup_hydration_and_flags_burst_followups() {
        use bcm_core::{PortfolioStatus, PositionSideLabel, ThreeTierLeverage};

        let mut tracker = PollerAlertTracker::new(15_000);
        let trader = WatchedTraderRecord {
            portfolio_id: "p1".into(),
            nickname: "鎏渊".into(),
            avatar_url: None,
            tier: WatchTier::VipSubSecond,
            alerts_enabled: true,
            phone_call_enabled: true,
            added_at_ms: 1_000,
        };

        let make_snap = |qty: f64, ts: i64| TraderFullSnapshot {
            portfolio_id: "p1".into(),
            nickname: "鎏渊".into(),
            avatar_url: None,
            status: PortfolioStatus::Active,
            position_show: false,
            time_range: "30D".into(),
            current_copy_count: 600,
            max_copy_count: 600,
            total_copy_count: 1000,
            close_lead_count: 1,
            aum_usdt: 1_000_000.0,
            copy_aum_usdt: 500_000.0,
            margin_balance_usdt: 500_000.0,
            copier_pnl_usdt: 0.0,
            profit_sharing_rate: 10.0,
            min_copy_usdt: 100.0,
            roi_30d: 50.0,
            pnl_30d: 100_000.0,
            mdd_30d: 10.0,
            win_rate_30d: 75.0,
            sharp_ratio: Some(2.0),
            win_orders: 5,
            total_orders: 6,
            tags: vec![],
            roi_curve: vec![],
            coin_preferences: vec![],
            leverage_summary: ThreeTierLeverage {
                static_wallet_usdt: 500_000.0,
                dynamic_equity_usdt: 500_000.0,
                total_notional_usdt: qty * 95_000.0,
                total_unrealized_pnl_usdt: 0.0,
                nominal_leverage: Some(1.9),
                effective_leverage: Some(1.9),
            },
            positions: vec![TraderPosition {
                symbol: "BTCUSDT".into(),
                side: PositionSideLabel::Long,
                qty,
                entry_price: 95_000.0,
                mark_price: 95_000.0,
                unrealized_pnl: 0.0,
                roe_pct: 0.0,
                leverage: Some(20),
                leverage_inferred: true,
                is_hidden_penetrated: true,
            }],
            timeline: vec![],
            recent_orders: vec![],
            position_history: vec![],
            fetched_at_ms: ts,
            positions_fetched_at_ms: Some(ts),
        };

        // 1) Initial session hydration with already-open 100 BTC MUST emit 0 alerts (Critical #2)
        let first = tracker.ingest_poll(&trader, &make_snap(100.0, 10_000));
        assert!(first.is_empty(), "First session poll must hydrate silently");

        // 2) Next poll 1s later adds +0.4 BTC TWAP: fires immediately with first_in_burst = true
        let second = tracker.ingest_poll(&trader, &make_snap(100.4, 11_000));
        assert_eq!(second.len(), 1);
        assert!(second[0].1, "First fill in burst must wake popup/TTS/external");

        // 3) Follow-up fragment 2s later (+0.4 BTC -> 100.8 BTC): first_in_burst = false (silent toast update only)
        let third = tracker.ingest_poll(&trader, &make_snap(100.8, 13_000));
        assert_eq!(third.len(), 1);
        assert!(!third[0].1, "Follow-up fill within 15s must be coalesced");
    }

    #[test]
    fn test_reconcile_poller_snapshot_rejects_stale_and_preserves_range_and_orders() {
        use bcm_core::{PortfolioStatus, RawOrderFill, ThreeTierLeverage};

        let make_fill = |ts: i64| RawOrderFill {
            symbol: "BTCUSDT".into(),
            side: "BUY".into(),
            position_side: "LONG".into(),
            executed_qty: 1.0,
            avg_price: 90_000.0,
            total_pnl: 0.0,
            order_time_ms: ts,
            order_update_time_ms: ts,
        };

        let make_base = |ts: i64, range: &str, roi: f64, order_count: usize| TraderFullSnapshot {
            portfolio_id: "p1".into(),
            nickname: "小杰瑞jerry".into(),
            avatar_url: None,
            status: PortfolioStatus::Active,
            position_show: false,
            time_range: range.into(),
            current_copy_count: 100,
            max_copy_count: 500,
            total_copy_count: 200,
            close_lead_count: 0,
            aum_usdt: 100_000.0,
            copy_aum_usdt: 50_000.0,
            margin_balance_usdt: 50_000.0,
            copier_pnl_usdt: 0.0,
            profit_sharing_rate: 10.0,
            min_copy_usdt: 100.0,
            roi_30d: roi,
            pnl_30d: 10_000.0,
            mdd_30d: 5.0,
            win_rate_30d: 70.0,
            sharp_ratio: Some(2.0),
            win_orders: 7,
            total_orders: 10,
            tags: vec![],
            roi_curve: vec![],
            coin_preferences: vec![],
            leverage_summary: ThreeTierLeverage {
                static_wallet_usdt: 50_000.0,
                dynamic_equity_usdt: 50_000.0,
                total_notional_usdt: 0.0,
                total_unrealized_pnl_usdt: 0.0,
                nominal_leverage: Some(0.0),
                effective_leverage: Some(0.0),
            },
            positions: vec![],
            timeline: vec![],
            recent_orders: (0..order_count)
                .map(|i| make_fill(ts - (i as i64) * 600_000))
                .collect(),
            position_history: vec![],
            fetched_at_ms: ts,
            positions_fetched_at_ms: Some(ts),
        };

        let db_snap = make_base(2_000_000_000_000, "90D", 888.88, 250);

        let stale_poll = make_base(1_999_999_990_000, "30D", 105.0, 100);
        assert!(reconcile_poller_snapshot(stale_poll, Some(&db_snap)).is_none());

        let newer_poll = make_base(2_000_000_005_000, "30D", 105.0, 100);
        let merged = reconcile_poller_snapshot(newer_poll, Some(&db_snap))
            .expect("newer poll should reconcile");
        assert_eq!(merged.time_range, "90D");
        assert!((merged.roi_30d - 888.88).abs() < 1e-6);
        assert!(merged.recent_orders.len() >= 250);
        assert!(!merged.timeline.is_empty());
    }

    #[tokio::test]
    async fn test_copy_poller_dynamic_delay_and_unchanged_snapshot_skip_db_and_ipc() {
        use bcm_core::{PortfolioStatus, PositionSideLabel, ThreeTierLeverage};

        // 1) Dynamic poll delay: empty -> None (parks on notify); standard -> up to 15s; vip -> 1s
        assert_eq!(compute_next_poll_delay(&[], &HashMap::new(), 10_000), None);

        let std_trader = WatchedTraderRecord {
            portfolio_id: "p_std".into(),
            nickname: "Std".into(),
            avatar_url: None,
            tier: WatchTier::StandardSilent,
            alerts_enabled: true,
            phone_call_enabled: false,
            added_at_ms: 1_000,
        };
        let vip_trader = WatchedTraderRecord {
            portfolio_id: "p_vip".into(),
            nickname: "Vip".into(),
            avatar_url: None,
            tier: WatchTier::VipSubSecond,
            alerts_enabled: true,
            phone_call_enabled: true,
            added_at_ms: 2_000,
        };
        let mut last = HashMap::new();
        last.insert("p_std".to_string(), 8_000);
        assert_eq!(
            compute_next_poll_delay(std::slice::from_ref(&std_trader), &last, 10_000),
            Some(Duration::from_millis(13_000))
        );
        last.insert("p_vip".to_string(), 9_400);
        assert_eq!(
            compute_next_poll_delay(&[std_trader, vip_trader], &last, 10_000),
            Some(Duration::from_millis(400))
        );

        // 2) process_polled_snapshot: avoids repeated SQLite reads & skips DB write / IPC emit when unchanged
        let state = AppCoreState::new_in_memory().expect("state");
        let make_snap = |ts: i64, mark: f64, qty: f64| TraderFullSnapshot {
            portfolio_id: "p1".into(),
            nickname: "鎏渊".into(),
            avatar_url: None,
            status: PortfolioStatus::Active,
            position_show: false,
            time_range: "30D".into(),
            current_copy_count: 100,
            max_copy_count: 500,
            total_copy_count: 200,
            close_lead_count: 0,
            aum_usdt: 100_000.0,
            copy_aum_usdt: 50_000.0,
            margin_balance_usdt: 50_000.0,
            copier_pnl_usdt: 0.0,
            profit_sharing_rate: 10.0,
            min_copy_usdt: 100.0,
            roi_30d: 50.0,
            pnl_30d: 10_000.0,
            mdd_30d: 5.0,
            win_rate_30d: 75.0,
            sharp_ratio: Some(2.0),
            win_orders: 5,
            total_orders: 6,
            tags: vec![],
            roi_curve: vec![],
            coin_preferences: vec![],
            leverage_summary: ThreeTierLeverage {
                static_wallet_usdt: 50_000.0,
                dynamic_equity_usdt: 50_000.0 + (mark - 90_000.0) * qty,
                total_notional_usdt: qty * mark,
                total_unrealized_pnl_usdt: (mark - 90_000.0) * qty,
                nominal_leverage: Some(1.8),
                effective_leverage: Some(1.8),
            },
            positions: vec![TraderPosition {
                symbol: "BTCUSDT".into(),
                side: PositionSideLabel::Long,
                qty,
                entry_price: 90_000.0,
                mark_price: mark,
                unrealized_pnl: (mark - 90_000.0) * qty,
                roe_pct: 0.0,
                leverage: Some(20),
                leverage_inferred: true,
                is_hidden_penetrated: true,
            }],
            timeline: vec![],
            recent_orders: vec![],
            position_history: vec![],
            fetched_at_ms: ts,
            positions_fetched_at_ms: Some(ts),
        };

        // Initial poll persists & emits
        let (_s1, emit1, persist1) =
            process_polled_snapshot(&state, make_snap(10_000, 90_000.0, 1.0), None, 10_000)
                .await
                .expect("initial");
        assert!(emit1);
        assert!(persist1);

        let storage = state.active_storage();
        let reads_after_first = storage.read_ops_count();
        let writes_after_first = storage.write_ops_count();

        // Identical poll 1s later (only fetched_at_ms changed): 0 DB reads, 0 DB writes, 0 IPC emits
        let (_s2, emit2, persist2) =
            process_polled_snapshot(&state, make_snap(11_000, 90_000.0, 1.0), Some(10_000), 11_000)
                .await
                .expect("unchanged");
        assert!(!emit2, "unchanged snapshot must not emit trader-snapshot-updated");
        assert!(!persist2, "unchanged snapshot must not write SQLite");
        assert_eq!(storage.read_ops_count(), reads_after_first);
        assert_eq!(storage.write_ops_count(), writes_after_first);

        // Mark-price-only tick 1s later (including margin_balance_usdt & static_wallet_usdt drift):
        // emits lightweight Delta IPC (not Full 300-order snapshot), throttles SQLite write (<30s)
        let mut mark_tick_snap = make_snap(12_000, 90_100.0, 1.0);
        mark_tick_snap.margin_balance_usdt = 50_105.0;
        mark_tick_snap.leverage_summary.static_wallet_usdt = 50_005.0;
        let (_s3, kind3, persist3) =
            process_polled_snapshot_with_kind(&state, mark_tick_snap, Some(10_000), 12_000)
                .await
                .expect("mark tick");
        assert_eq!(kind3, SnapshotIpcKind::Delta);
        assert!(!persist3, "mark-price-only drift within 30s must not write SQLite");
        assert_eq!(storage.read_ops_count(), reads_after_first);
        assert_eq!(storage.write_ops_count(), writes_after_first);

        // Stale poll (older fetched_at_ms than latest_trader_snapshots) must be rejected
        assert!(
            process_polled_snapshot(&state, make_snap(11_500, 90_050.0, 1.0), Some(10_000), 12_500)
                .await
                .is_none(),
            "stale poller snapshot must not overwrite newer snapshot"
        );

        // Structural position change (qty 1.0 -> 2.0): emits Full IPC AND persists to SQLite immediately
        let (_s4, kind4, persist4) =
            process_polled_snapshot_with_kind(&state, make_snap(13_000, 90_100.0, 2.0), Some(10_000), 13_000)
                .await
                .expect("structural");
        assert_eq!(kind4, SnapshotIpcKind::Full);
        assert!(persist4);
        assert_eq!(storage.read_ops_count(), reads_after_first);
        assert_eq!(storage.write_ops_count(), writes_after_first + 1);
    }

    #[test]
    fn test_copy_poller_seeds_fresh_cache_without_redundant_poll_and_detects_subsequent_change() {
        use bcm_core::{PortfolioStatus, PositionSideLabel, ThreeTierLeverage};

        let mut tracker = PollerAlertTracker::new(15_000);
        let mut last_polled: HashMap<String, i64> = HashMap::new();
        let mut last_full: HashMap<String, i64> = HashMap::new();

        let trader = WatchedTraderRecord {
            portfolio_id: "p_seed".into(),
            nickname: "测试带单".into(),
            avatar_url: None,
            tier: WatchTier::StandardSilent,
            alerts_enabled: true,
            phone_call_enabled: false,
            added_at_ms: 100_000,
        };

        let make_snap = |ts: i64, qty: f64| TraderFullSnapshot {
            portfolio_id: "p_seed".into(),
            nickname: "测试带单".into(),
            avatar_url: None,
            status: PortfolioStatus::Active,
            position_show: false,
            time_range: "30D".into(),
            current_copy_count: 10,
            max_copy_count: 100,
            total_copy_count: 20,
            close_lead_count: 0,
            aum_usdt: 100_000.0,
            copy_aum_usdt: 50_000.0,
            margin_balance_usdt: 50_000.0,
            copier_pnl_usdt: 0.0,
            profit_sharing_rate: 10.0,
            min_copy_usdt: 100.0,
            roi_30d: 10.0,
            pnl_30d: 1_000.0,
            mdd_30d: 2.0,
            win_rate_30d: 70.0,
            sharp_ratio: Some(2.0),
            win_orders: 7,
            total_orders: 10,
            tags: vec![],
            roi_curve: vec![],
            coin_preferences: vec![],
            leverage_summary: ThreeTierLeverage {
                static_wallet_usdt: 50_000.0,
                dynamic_equity_usdt: 50_000.0,
                total_notional_usdt: qty * 90_000.0,
                total_unrealized_pnl_usdt: 0.0,
                nominal_leverage: Some(1.8),
                effective_leverage: Some(1.8),
            },
            positions: vec![TraderPosition {
                symbol: "BTCUSDT".into(),
                side: PositionSideLabel::Long,
                qty,
                entry_price: 90_000.0,
                mark_price: 90_000.0,
                unrealized_pnl: 0.0,
                roe_pct: 0.0,
                leverage: Some(10),
                leverage_inferred: false,
                is_hidden_penetrated: false,
            }],
            timeline: vec![],
            recent_orders: vec![],
            position_history: vec![],
            fetched_at_ms: ts,
            positions_fetched_at_ms: Some(ts),
        };

        // 0) Pre-restart SQLite snapshot (even <30s old) must NOT seed baseline
        let process_started = 190_000;
        let pre_restart_snap = make_snap(188_000, 1.0);
        assert!(
            !try_seed_from_fresh_cache(
                &mut tracker,
                &mut last_polled,
                &mut last_full,
                &trader,
                Some(&pre_restart_snap),
                PollerSeedWindow {
                    full_positions_ts: Some(188_000),
                    process_started_ms: process_started,
                    now_ms: 200_000,
                    allow_last_polled_seed: true,
                },
            ),
            "pre-restart snapshot (< process_started_ms) must not be seeded"
        );
        assert!(!last_polled.contains_key("p_seed"));

        // 1) Stale cache (>30s old) must NOT seed baseline or suppress immediate poll
        let stale_snap = make_snap(100_000, 1.0);
        assert!(
            !try_seed_from_fresh_cache(
                &mut tracker,
                &mut last_polled,
                &mut last_full,
                &trader,
                Some(&stale_snap),
                PollerSeedWindow {
                    full_positions_ts: Some(100_000),
                    process_started_ms: 90_000,
                    now_ms: 145_000,
                    allow_last_polled_seed: true,
                },
            ),
            "stale cache >30s must not be seeded"
        );
        assert!(!last_polled.contains_key("p_seed"));

        // 2) Fresh in-process cache (fetched 500ms ago right before user clicked watch, with older positions_ts) MUST seed baseline & true positions_ts
        let fresh_snap = make_snap(199_500, 1.0);
        assert!(
            try_seed_from_fresh_cache(
                &mut tracker,
                &mut last_polled,
                &mut last_full,
                &trader,
                Some(&fresh_snap),
                PollerSeedWindow {
                    full_positions_ts: Some(195_000),
                    process_started_ms: process_started,
                    now_ms: 200_000,
                    allow_last_polled_seed: true,
                },
            ),
            "fresh cache <30s should seed poller baseline & schedules"
        );
        assert!(!is_trader_poll_due(
            WatchTier::StandardSilent,
            last_polled.get("p_seed").copied(),
            200_000
        ));
        assert_eq!(last_full.get("p_seed").copied(), Some(195_000));

        // 3) Because baseline was seeded at qty=1.0, next poll with qty=2.0 must fire an alert rather than treating 2.0 as silent baseline
        let alerts = tracker.ingest_poll(&trader, &make_snap(215_000, 2.0));
        assert_eq!(
            alerts.len(),
            1,
            "seeded baseline must allow detecting subsequent position increases"
        );

        // 4) After a proxy switch (allow_last_polled_seed=false), pre-switch cache must NOT delay polling via last_polled
        let mut switched_last_polled: HashMap<String, i64> = HashMap::new();
        let mut switched_last_full: HashMap<String, i64> = HashMap::new();
        let mut switched_tracker = PollerAlertTracker::new(15_000);
        assert!(
            !try_seed_from_fresh_cache(
                &mut switched_tracker,
                &mut switched_last_polled,
                &mut switched_last_full,
                &trader,
                Some(&fresh_snap),
                PollerSeedWindow {
                    full_positions_ts: Some(195_000),
                    process_started_ms: process_started,
                    now_ms: 200_000,
                    allow_last_polled_seed: false,
                },
            ),
            "pre-switch snapshot must not populate last_polled after proxy switch"
        );
        assert!(switched_last_polled.is_empty());
        assert!(switched_last_full.is_empty());
        assert!(switched_tracker.live_baselines.contains_key("p_seed"));
    }

    #[test]
    fn test_fragment_coalescer_bounds_seen_under_burst_of_distinct_keys() {
        let coalescer = FragmentCoalescer::new(15_000);
        for i in 0..700 {
            let key = format!("burst-key-{i}");
            assert!(coalescer.should_dispatch_external(&key, 100_000 + i));
        }
        let guard = coalescer.seen.lock().unwrap();
        assert!(
            guard.len() <= 512,
            "FragmentCoalescer::seen must stay capped under burst, got {}",
            guard.len()
        );
    }

    #[test]
    fn test_copy_poller_global_throttle_activates_on_418_and_429() {
        let ban_err = BinanceNetError::IpBanned {
            message: "HTTP 418".into(),
            cooldown_secs: 60,
        };
        assert_eq!(
            compute_copy_poller_global_throttle_ms(10_000, &ban_err),
            Some(40_000)
        );
        let rl_err = BinanceNetError::RateLimited("HTTP 429".into());
        assert_eq!(
            compute_copy_poller_global_throttle_ms(10_000, &rl_err),
            Some(15_000)
        );
        let net_err = BinanceNetError::Transport("timeout".into());
        assert_eq!(compute_copy_poller_global_throttle_ms(10_000, &net_err), None);
    }

    #[tokio::test]
    async fn test_vip_poller_not_blocked_by_slow_standard_trader() {
        use bcm_binance::EndpointPool;
        use bcm_core::ProxyMode;
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let vip_detail_hits = Arc::new(AtomicUsize::new(0));
        let std_detail_hits = Arc::new(AtomicUsize::new(0));
        let vip_hits_c = vip_detail_hits.clone();
        let std_hits_c = std_detail_hits.clone();

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let vip_h = vip_hits_c.clone();
                let std_h = std_hits_c.clone();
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
                    let first_line = hdr_str.lines().next().unwrap_or("").to_string();
                    let is_std = first_line.contains("std999");

                    if is_std && first_line.contains("lead-portfolio/detail?") {
                        std_h.fetch_add(1, AtomicOrdering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(800)).await;
                    } else if !is_std && first_line.contains("lead-portfolio/detail?") {
                        vip_h.fetch_add(1, AtomicOrdering::SeqCst);
                    }

                    let body = if first_line.contains("lead-portfolio/detail?") {
                        let pid = if is_std { "std999" } else { "vip111" };
                        format!(
                            r#"{{"code":"000000","data":{{"leadPortfolioId":"{pid}","nickname":"{pid}","status":"ACTIVE","marginBalance":"50000.0","positionShow":true}},"success":true}}"#
                        )
                    } else if first_line.contains("lead-portfolio/performance?") {
                        r#"{"code":"000000","data":{"roi":10.0,"pnl":500.0,"mdd":2.0,"winRate":60.0,"winOrders":3,"totalOrder":5},"success":true}"#.to_string()
                    } else if first_line.contains("lead-portfolio/chart-data?") {
                        r#"{"code":"000000","data":[],"success":true}"#.to_string()
                    } else if first_line.contains("lead-portfolio/performance/coin?") {
                        r#"{"code":"000000","data":{"data":[]},"success":true}"#.to_string()
                    } else if first_line.contains("lead-data/positions?") {
                        r#"{"code":"000000","data":[],"success":true}"#.to_string()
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
                Duration::from_secs(3),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));
        state
            .upsert_watched_trader_sync(&WatchedTraderRecord {
                portfolio_id: "std999".into(),
                nickname: "慢速普通员".into(),
                avatar_url: None,
                tier: WatchTier::StandardSilent,
                alerts_enabled: false,
                phone_call_enabled: false,
                added_at_ms: 1_000,
            })
            .expect("watch std");
        state
            .upsert_watched_trader_sync(&WatchedTraderRecord {
                portfolio_id: "vip111".into(),
                nickname: "VIP毫秒员".into(),
                avatar_url: None,
                tier: WatchTier::VipSubSecond,
                alerts_enabled: true,
                phone_call_enabled: false,
                added_at_ms: 1_000,
            })
            .expect("watch vip");

        let shared = Arc::new(CopyPollerShared::new(current_epoch_ms()));
        let vip_task = tokio::spawn(run_copy_tier_poller_with_client(
            None,
            state.clone(),
            WatchTier::VipSubSecond,
            shared.clone(),
            Some(client.clone()),
        ));
        let std_task = tokio::spawn(run_copy_tier_poller_with_client(
            None,
            state.clone(),
            WatchTier::StandardSilent,
            shared,
            Some(client),
        ));

        // Wait 1.3s: VIP trader (1s cadence) should complete >= 2 polls even while Standard trader takes 800ms
        tokio::time::sleep(Duration::from_millis(1_350)).await;
        state.shutdown.cancel();
        let _ = tokio::join!(vip_task, std_task);

        let vip_count = vip_detail_hits.load(AtomicOrdering::SeqCst);
        let std_count = std_detail_hits.load(AtomicOrdering::SeqCst);
        assert!(
            vip_count >= 2 && std_count >= 1,
            "VIP poller must run independently (>=2 polls) while slow Standard trader runs (got vip={vip_count}, std={std_count})"
        );
    }

    #[tokio::test]
    async fn test_adding_vip_trader_wakes_idle_vip_loop_while_standard_loop_waits() {
        use bcm_binance::EndpointPool;
        use bcm_core::ProxyMode;
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let vip_hits = Arc::new(AtomicUsize::new(0));
        let vip_hits_c = vip_hits.clone();

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let vip_h = vip_hits_c.clone();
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
                    let first_line = String::from_utf8_lossy(&raw[..hdr_end])
                        .lines()
                        .next()
                        .unwrap_or("")
                        .to_string();
                    if first_line.contains("vip_wake") && first_line.contains("lead-portfolio/detail?") {
                        vip_h.fetch_add(1, AtomicOrdering::SeqCst);
                    }
                    let body = if first_line.contains("lead-portfolio/detail?") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"vip_wake","nickname":"vip_wake","status":"ACTIVE","marginBalance":"50000.0","positionShow":true},"success":true}"#
                    } else if first_line.contains("lead-portfolio/performance?") {
                        r#"{"code":"000000","data":{"roi":10.0,"pnl":500.0,"mdd":2.0,"winRate":60.0,"winOrders":3,"totalOrder":5},"success":true}"#
                    } else if first_line.contains("lead-portfolio/chart-data?") || first_line.contains("lead-data/positions?") {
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
                Duration::from_secs(3),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));
        let shared = Arc::new(CopyPollerShared::new(current_epoch_ms()));

        // Start BOTH empty loops first so both park on watched_traders_notify.notified()
        let vip_task = tokio::spawn(run_copy_tier_poller_with_client(
            None,
            state.clone(),
            WatchTier::VipSubSecond,
            shared.clone(),
            Some(client.clone()),
        ));
        let std_task = tokio::spawn(run_copy_tier_poller_with_client(
            None,
            state.clone(),
            WatchTier::StandardSilent,
            shared,
            Some(client),
        ));

        tokio::time::sleep(Duration::from_millis(80)).await;
        state
            .upsert_watched_trader_sync(&WatchedTraderRecord {
                portfolio_id: "vip_wake".into(),
                nickname: "即时唤醒VIP".into(),
                avatar_url: None,
                tier: WatchTier::VipSubSecond,
                alerts_enabled: true,
                phone_call_enabled: false,
                added_at_ms: 1_000,
            })
            .expect("watch vip_wake");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while vip_hits.load(AtomicOrdering::SeqCst) == 0 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        state.shutdown.cancel();
        let _ = tokio::join!(vip_task, std_task);
        assert!(
            vip_hits.load(AtomicOrdering::SeqCst) >= 1,
            "adding VIP trader must wake the idle VIP poller loop even while Standard loop is waiting"
        );
    }

    #[test]
    fn test_next_poll_anchor_after_error_does_not_stack_standard_15s_interval() {
        let ban_err = BinanceNetError::IpBanned {
            message: "HTTP 418".into(),
            cooldown_secs: 60,
        };
        let std_ban_anchor =
            next_poll_anchor_after_error_for_tier(WatchTier::StandardSilent, 10_000, &ban_err);
        // 418 wants 30s total cooldown -> due at 40_000 (not 55_000!)
        assert!(!is_trader_poll_due(
            WatchTier::StandardSilent,
            Some(std_ban_anchor),
            39_500
        ));
        assert!(is_trader_poll_due(
            WatchTier::StandardSilent,
            Some(std_ban_anchor),
            40_000
        ));

        let rl_err = BinanceNetError::RateLimited("HTTP 429".into());
        let std_rl_anchor =
            next_poll_anchor_after_error_for_tier(WatchTier::StandardSilent, 10_000, &rl_err);
        // 429 on StandardSilent (15s) -> due at 25_000 (not 30_000!)
        assert!(!is_trader_poll_due(
            WatchTier::StandardSilent,
            Some(std_rl_anchor),
            24_500
        ));
        assert!(is_trader_poll_due(
            WatchTier::StandardSilent,
            Some(std_rl_anchor),
            25_000
        ));
    }

    #[tokio::test]
    async fn test_process_polled_snapshot_discards_stale_network_epoch_and_reconciles_positions_ts()
    {
        let state = AppCoreState::new_in_memory().expect("state");
        let ep0 = state.network_epoch();
        let base_snap = TraderFullSnapshot {
            portfolio_id: "p_epoch".into(),
            nickname: "测试员".into(),
            avatar_url: None,
            status: PortfolioStatus::Active,
            position_show: true,
            time_range: "7D".into(),
            current_copy_count: 1,
            max_copy_count: 100,
            total_copy_count: 1,
            close_lead_count: 0,
            aum_usdt: 1000.0,
            copy_aum_usdt: 500.0,
            margin_balance_usdt: 1000.0,
            copier_pnl_usdt: 0.0,
            profit_sharing_rate: 10.0,
            min_copy_usdt: 10.0,
            roi_30d: 15.0,
            pnl_30d: 100.0,
            mdd_30d: 2.0,
            win_rate_30d: 60.0,
            sharp_ratio: None,
            win_orders: 1,
            total_orders: 2,
            tags: vec![],
            roi_curve: vec![],
            coin_preferences: vec![],
            leverage_summary: bcm_core::compute_three_tier_leverage(1000.0, &[]),
            positions: vec![],
            timeline: vec![],
            recent_orders: vec![],
            position_history: vec![],
            fetched_at_ms: 20_000, // 7D stats fetched later at 20_000
            positions_fetched_at_ms: Some(10_000), // positions were reused from 10_000
        };
        state.save_trader_snapshot_if_not_stale(&base_snap).await;

        // Poller started at 12_000 (< stats 20_000, > positions 10_000) MUST NOT be rejected!
        let mut fresher_pos_snap = base_snap.clone();
        fresher_pos_snap.time_range = "30D".into();
        fresher_pos_snap.roi_30d = 99.0;
        fresher_pos_snap.fetched_at_ms = 12_000;
        fresher_pos_snap.positions_fetched_at_ms = Some(12_000);
        let (merged, _, _) = process_polled_snapshot_with_epoch(
            &state,
            fresher_pos_snap,
            None,
            12_500,
            Some(ep0),
        )
        .await
        .expect("fresher positions at 12_000 must be accepted over reused 10_000 positions");
        assert_eq!(merged.positions_fetched_at_ms, Some(12_000));
        assert_eq!(merged.time_range, "7D");
        assert!((merged.roi_30d - 15.0).abs() < 1e-6);

        // Now bump network_epoch (proxy switched) and verify stale-epoch snapshot is rejected
        state.bump_network_epoch_and_clear_caches().await;
        let mut stale_epoch_snap = base_snap.clone();
        stale_epoch_snap.fetched_at_ms = 30_000;
        stale_epoch_snap.positions_fetched_at_ms = Some(30_000);
        assert!(
            process_polled_snapshot_with_epoch(
                &state,
                stale_epoch_snap,
                None,
                30_000,
                Some(ep0),
            )
            .await
            .is_none(),
            "snapshot from prior network_epoch must be discarded"
        );
    }

    #[test]
    fn test_issue_516_reconcile_preserves_500_orders_and_positions_without_30s_oscillation() {
        use bcm_core::{PortfolioStatus, PositionSideLabel, RawOrderFill, ThreeTierLeverage};

        let make_fill = |sym: &str, side: &str, qty: f64, px: f64, ts: i64| RawOrderFill {
            symbol: sym.into(),
            side: side.into(),
            position_side: "LONG".into(),
            executed_qty: qty,
            avg_price: px,
            total_pnl: 0.0,
            order_time_ms: ts,
            order_update_time_ms: ts,
        };

        // Cached snapshot from fast poll has 450 fills:
        // - 1 older ETHUSDT Long open fill (index 449, outside 300-order full hydration window!)
        // - 449 newer BTCUSDT fills (100..449)
        let base_ts = 2_000_000_000_000_i64;
        let mut db_orders: Vec<RawOrderFill> = (0..449)
            .map(|i| make_fill("BTCUSDT", "BUY", 0.001, 90_000.0, base_ts - (i as i64) * 1_000))
            .collect();
        db_orders.push(make_fill("ETHUSDT", "BUY", 5.0, 3_000.0, base_ts - 449_000));

        let mut db_snap = TraderFullSnapshot {
            portfolio_id: "p516".into(),
            nickname: "震荡测试".into(),
            avatar_url: None,
            status: PortfolioStatus::Active,
            position_show: false,
            time_range: "30D".into(),
            current_copy_count: 10,
            max_copy_count: 100,
            total_copy_count: 20,
            close_lead_count: 0,
            aum_usdt: 100_000.0,
            copy_aum_usdt: 50_000.0,
            margin_balance_usdt: 50_000.0,
            copier_pnl_usdt: 0.0,
            profit_sharing_rate: 10.0,
            min_copy_usdt: 100.0,
            roi_30d: 10.0,
            pnl_30d: 1_000.0,
            mdd_30d: 5.0,
            win_rate_30d: 60.0,
            sharp_ratio: Some(1.5),
            win_orders: 6,
            total_orders: 10,
            tags: vec![],
            roi_curve: vec![],
            coin_preferences: vec![],
            leverage_summary: ThreeTierLeverage::default(),
            positions: vec![TraderPosition {
                symbol: "ETHUSDT".into(),
                side: PositionSideLabel::Long,
                qty: 5.0,
                entry_price: 3_000.0,
                mark_price: 3_100.0,
                unrealized_pnl: 500.0,
                roe_pct: 33.3,
                leverage: Some(10),
                leverage_inferred: true,
                is_hidden_penetrated: true,
            }],
            timeline: vec![],
            recent_orders: db_orders.clone(),
            position_history: vec![],
            fetched_at_ms: base_ts,
            positions_fetched_at_ms: Some(base_ts),
        };
        db_snap.leverage_summary = bcm_core::compute_three_tier_leverage(50_000.0, &db_snap.positions);

        // 30s full hydration only returns the newest 300 BTCUSDT fills (ETHUSDT is at #450)
        let mut full_snap = db_snap.clone();
        full_snap.fetched_at_ms = base_ts + 5_000;
        full_snap.positions_fetched_at_ms = Some(base_ts + 5_000);
        full_snap.recent_orders = (0..300)
            .map(|i| make_fill("BTCUSDT", "BUY", 0.001, 90_000.0, base_ts + 5_000 - (i as i64) * 1_000))
            .collect();
        full_snap.positions = vec![]; // missing ETHUSDT because 300 orders truncated it!

        let reconciled = reconcile_poller_snapshot(full_snap, Some(&db_snap)).expect("reconciled");
        assert_eq!(
            reconciled.recent_orders.len(),
            455,
            "30s full hydration must not truncate fast-poll 450+ order window back to 300"
        );
        assert!(
            reconciled.positions.iter().any(|p| p.symbol == "ETHUSDT"),
            "reconciled snapshot must preserve ETHUSDT position across 30s full hydration without oscillating"
        );
    }

    #[test]
    fn test_issue_541_copy_poller_sync_status_sanitizes_error_payload() {
        let win_dir = "Users";
        let unix_dir = "home";
        let raw_err = format!(
            r#"connect failed via http://alice:pw123@127.0.0.1:7890 reading C:\{win_dir}\alice\cert.pem and /{unix_dir}/alice/ca.crt"#
        );
        let st = PollerSyncStatus::failure(PollerSyncSource::Copy, &raw_err, 1_700_000_000_000);
        assert!(!st.ok);
        let err_text = st.error.as_deref().expect("error payload must be present");
        assert!(
            !err_text.contains("alice")
                && !err_text.contains("pw123")
                && !err_text.contains(win_dir)
                && !err_text.contains(unix_dir),
            "copy_poller PollerSyncStatus error must redact paths and credentials: {err_text}"
        );
        assert!(err_text.contains("http://***@127.0.0.1:7890"), "got: {err_text}");
    }

    #[tokio::test]
    async fn test_issue_517_hung_vip_trader_does_not_starve_other_vip_trader() {
        use bcm_binance::EndpointPool;
        use bcm_core::ProxyMode;
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let fast_hits = Arc::new(AtomicUsize::new(0));
        let fast_hits_c = fast_hits.clone();

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let fast_h = fast_hits_c.clone();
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
                    let first_line = String::from_utf8_lossy(&raw[..hdr_end])
                        .lines()
                        .next()
                        .unwrap_or("")
                        .to_string();
                    if first_line.contains("vip_hung") {
                        // Sleep longer than test window + timeout to simulate hung endpoint
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        return;
                    }
                    if first_line.contains("vip_fast") && first_line.contains("lead-portfolio/detail?") {
                        fast_h.fetch_add(1, AtomicOrdering::SeqCst);
                    }
                    let body = if first_line.contains("lead-portfolio/detail?") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"vip_fast","nickname":"vip_fast","status":"ACTIVE","marginBalance":"50000.0","positionShow":true},"success":true}"#
                    } else if first_line.contains("lead-portfolio/performance?") {
                        r#"{"code":"000000","data":{"roi":10.0,"pnl":500.0,"mdd":2.0,"winRate":60.0,"winOrders":3,"totalOrder":5},"success":true}"#
                    } else if first_line.contains("lead-portfolio/chart-data?")
                        || first_line.contains("lead-data/positions?")
                    {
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
                Duration::from_secs(6),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));
        state
            .upsert_watched_trader_sync(&WatchedTraderRecord {
                portfolio_id: "vip_hung".into(),
                nickname: "卡死VIP".into(),
                avatar_url: None,
                tier: WatchTier::VipSubSecond,
                alerts_enabled: false,
                phone_call_enabled: false,
                added_at_ms: 1_000,
            })
            .expect("watch hung");
        state
            .upsert_watched_trader_sync(&WatchedTraderRecord {
                portfolio_id: "vip_fast".into(),
                nickname: "极速VIP".into(),
                avatar_url: None,
                tier: WatchTier::VipSubSecond,
                alerts_enabled: false,
                phone_call_enabled: false,
                added_at_ms: 2_000,
            })
            .expect("watch fast");

        let shared = Arc::new(CopyPollerShared::new(current_epoch_ms()));
        let task = tokio::spawn(run_copy_tier_poller_with_options(
            None,
            state.clone(),
            WatchTier::VipSubSecond,
            shared,
            Some(client),
            Some(Duration::from_secs(3)),
        ));

        tokio::time::sleep(Duration::from_millis(2_350)).await;
        state.shutdown.cancel();
        let _ = task.await;

        let hits = fast_hits.load(AtomicOrdering::SeqCst);
        assert!(
            hits >= 2,
            "fast VIP trader must keep polling at ~1s cadence (>=2 polls in 2.3s) even while vip_hung stalls 3s+, got hits={hits}"
        );
    }

    #[tokio::test]
    async fn test_issue_531_inflight_poll_does_not_resurrect_unwatched_trader_or_fire_muted_alert() {
        use bcm_core::{PortfolioStatus, PositionSideLabel, ThreeTierLeverage};

        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));
        let shared = Arc::new(CopyPollerShared::new(current_epoch_ms()));
        let trader = WatchedTraderRecord {
            portfolio_id: "p_race_531".into(),
            nickname: "竞态带单员".into(),
            avatar_url: None,
            tier: WatchTier::VipSubSecond,
            alerts_enabled: true,
            phone_call_enabled: true,
            added_at_ms: 1_000,
        };
        state
            .upsert_watched_trader_sync(&trader)
            .expect("watch trader");

        let make_snap = |qty: f64, ts: i64| TraderFullSnapshot {
            portfolio_id: "p_race_531".into(),
            nickname: "竞态带单员".into(),
            avatar_url: None,
            status: PortfolioStatus::Active,
            position_show: true,
            time_range: "30D".into(),
            current_copy_count: 10,
            max_copy_count: 100,
            total_copy_count: 10,
            close_lead_count: 0,
            aum_usdt: 100_000.0,
            copy_aum_usdt: 50_000.0,
            margin_balance_usdt: 50_000.0,
            copier_pnl_usdt: 0.0,
            profit_sharing_rate: 10.0,
            min_copy_usdt: 100.0,
            roi_30d: 10.0,
            pnl_30d: 1_000.0,
            mdd_30d: 5.0,
            win_rate_30d: 60.0,
            sharp_ratio: None,
            win_orders: 3,
            total_orders: 5,
            tags: vec![],
            roi_curve: vec![],
            coin_preferences: vec![],
            leverage_summary: ThreeTierLeverage::default(),
            positions: if qty > 0.0 {
                vec![TraderPosition {
                    symbol: "BTCUSDT".into(),
                    side: PositionSideLabel::Long,
                    qty,
                    entry_price: 90_000.0,
                    mark_price: 90_500.0,
                    unrealized_pnl: 50.0,
                    roe_pct: 5.0,
                    leverage: Some(10),
                    leverage_inferred: false,
                    is_hidden_penetrated: false,
                }]
            } else {
                vec![]
            },
            timeline: vec![],
            recent_orders: vec![],
            position_history: vec![],
            fetched_at_ms: ts,
            positions_fetched_at_ms: Some(ts),
        };

        // 1. Seed baseline while watched
        let ep = state.network_epoch();
        let seeded = process_polled_snapshot_with_guards(
            &state,
            make_snap(0.0, 10_000),
            None,
            10_000,
            Some(ep),
            true,
        )
        .await
        .expect("baseline persisted");
        {
            let mut tracker = shared.alert_tracker.lock().unwrap();
            assert!(tracker.ingest_poll(&trader, &seeded.0).is_empty());
        }

        // 2. Mute alerts in latest watched record: even if a poll captured the old `trader` record,
        // ingest_poll with latest_trader must suppress alerts.
        let mut muted = trader.clone();
        muted.alerts_enabled = false;
        muted.phone_call_enabled = false;
        state.upsert_watched_trader_sync(&muted).expect("mute");
        let latest = state
            .find_watched_trader_cached("p_race_531")
            .expect("still watched");
        let after_mute_snap = make_snap(1.0, 11_000);
        {
            let mut tracker = shared.alert_tracker.lock().unwrap();
            assert!(
                tracker.ingest_poll(&latest, &after_mute_snap).is_empty(),
                "muted trader config must suppress alerts"
            );
        }

        // 3. Remove trader, then run process_polled_snapshot_with_guards -> must NOT resurrect DB or memory cache!
        state
            .remove_watched_trader_sync("p_race_531")
            .expect("unwatch");
        state.purge_trader_memory_caches("p_race_531").await;
        let res = process_polled_snapshot_with_guards(
            &state,
            make_snap(2.0, 12_000),
            None,
            12_000,
            Some(ep),
            true,
        )
        .await;
        assert!(
            res.is_none(),
            "in-flight snapshot for unwatched trader must be discarded"
        );
        assert!(
            state
                .active_storage()
                .load_trader_snapshot_json("p_race_531")
                .expect("load db")
                .is_none(),
            "unwatched trader snapshot must NOT be resurrected in SQLite"
        );
        assert!(
            state.latest_trader_snapshots.read().await.get("p_race_531").is_none(),
            "unwatched trader snapshot must NOT be resurrected in memory"
        );
    }

    #[tokio::test]
    async fn test_issue_542_snapshot_persist_failure_reports_did_persist_false() {
        use bcm_core::{PortfolioStatus, ThreeTierLeverage};

        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("snap_fail_542.sqlite3");
        let state = AppCoreState::open_at(&db_path).expect("open");
        {
            let raw_conn = rusqlite::Connection::open(&db_path).expect("raw sqlite");
            raw_conn
                .execute_batch(
                    "CREATE TRIGGER fail_snap_insert BEFORE INSERT ON trader_snapshots BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
                )
                .expect("trigger");
        }
        let snap = TraderFullSnapshot {
            portfolio_id: "p_fail_542".into(),
            nickname: "落盘失败测试".into(),
            avatar_url: None,
            status: PortfolioStatus::Active,
            position_show: true,
            time_range: "30D".into(),
            current_copy_count: 1,
            max_copy_count: 100,
            total_copy_count: 1,
            close_lead_count: 0,
            aum_usdt: 1000.0,
            copy_aum_usdt: 500.0,
            margin_balance_usdt: 1000.0,
            copier_pnl_usdt: 0.0,
            profit_sharing_rate: 10.0,
            min_copy_usdt: 10.0,
            roi_30d: 10.0,
            pnl_30d: 100.0,
            mdd_30d: 2.0,
            win_rate_30d: 60.0,
            sharp_ratio: None,
            win_orders: 1,
            total_orders: 2,
            tags: vec![],
            roi_curve: vec![],
            coin_preferences: vec![],
            leverage_summary: ThreeTierLeverage::default(),
            positions: vec![],
            timeline: vec![],
            recent_orders: vec![],
            position_history: vec![],
            fetched_at_ms: 10_000,
            positions_fetched_at_ms: Some(10_000),
        };
        let ep = state.network_epoch();
        let (_out_snap, _kind, did_persist) =
            process_polled_snapshot_with_epoch(&state, snap, None, 10_000, Some(ep))
                .await
                .expect("returns updated memory snapshot even if DB write failed");
        assert!(
            !did_persist,
            "SQLite write failure must return did_persist=false so last_db_persisted cooldown is NOT refreshed"
        );
    }

    #[tokio::test]
    async fn test_issue_576_copy_poller_network_epoch_bump_forces_full_hydration() {
        use bcm_binance::EndpointPool;
        use bcm_core::ProxyMode;
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let perf_hits = Arc::new(AtomicUsize::new(0));
        let perf_hits_c = perf_hits.clone();

        let srv = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let perf_h = perf_hits_c.clone();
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
                    let first_line = String::from_utf8_lossy(&raw[..hdr_end])
                        .lines()
                        .next()
                        .unwrap_or("")
                        .to_string();
                    if first_line.contains("lead-portfolio/performance?") {
                        perf_h.fetch_add(1, AtomicOrdering::SeqCst);
                    }
                    let body = if first_line.contains("lead-portfolio/detail?") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"epoch_576","nickname":"epoch_576","status":"ACTIVE","marginBalance":"50000.0","positionShow":true},"success":true}"#
                    } else if first_line.contains("lead-portfolio/performance?") {
                        r#"{"code":"000000","data":{"roi":10.0,"pnl":500.0,"mdd":2.0,"winRate":60.0,"winOrders":3,"totalOrder":5},"success":true}"#
                    } else if first_line.contains("lead-portfolio/chart-data?") || first_line.contains("lead-data/positions?") {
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
                Duration::from_secs(3),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));
        state
            .upsert_watched_trader_sync(&WatchedTraderRecord {
                portfolio_id: "epoch_576".into(),
                nickname: "epoch_576".into(),
                avatar_url: None,
                tier: WatchTier::StandardSilent,
                alerts_enabled: false,
                phone_call_enabled: false,
                added_at_ms: 1_000,
            })
            .expect("watch");

        let shared = Arc::new(CopyPollerShared::new(current_epoch_ms()));
        let task = tokio::spawn(run_copy_tier_poller_with_client(
            None,
            state.clone(),
            WatchTier::StandardSilent,
            shared,
            Some(client),
        ));

        for _ in 0..40 {
            if perf_hits.load(AtomicOrdering::SeqCst) >= 1
                && state.load_latest_trader_snapshot("epoch_576").await.is_some()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(perf_hits.load(AtomicOrdering::SeqCst), 1);

        // Bump network_epoch within < 30s (simulating proxy switch): must NOT skip full hydration via stale SQLite cache
        state.bump_network_epoch_and_clear_caches().await;
        for _ in 0..40 {
            if perf_hits.load(AtomicOrdering::SeqCst) >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        state.shutdown.cancel();
        let _ = task.await;
        srv.abort();

        assert!(
            perf_hits.load(AtomicOrdering::SeqCst) >= 2,
            "network_epoch change must clear last_full_hydration and force full hydration (got perf_hits={})",
            perf_hits.load(AtomicOrdering::SeqCst)
        );
    }

    #[test]
    fn test_issue_660_margin_transfer_requires_two_consecutive_polls_to_reject_rest_ws_lag() {
        let mut tracker = PollerAlertTracker::new(10_000);
        let trader = WatchedTraderRecord {
            portfolio_id: "p660".into(),
            nickname: "鎏渊".into(),
            avatar_url: None,
            tier: WatchTier::VipSubSecond,
            alerts_enabled: true,
            phone_call_enabled: true,
            added_at_ms: 1_000,
        };
        let pos = vec![bcm_core::TraderPosition {
            symbol: "BTCUSDT".into(),
            side: bcm_core::PositionSideLabel::Long,
            qty: 1.0,
            entry_price: 90_000.0,
            mark_price: 92_000.0,
            unrealized_pnl: 2_000.0,
            roe_pct: 20.0,
            leverage: Some(10),
            leverage_inferred: false,
            is_hidden_penetrated: false,
        }];
        let base_snap = TraderFullSnapshot {
            portfolio_id: "p660".into(),
            nickname: "鎏渊".into(),
            avatar_url: None,
            status: PortfolioStatus::Active,
            position_show: true,
            time_range: "30D".into(),
            current_copy_count: 100,
            max_copy_count: 500,
            total_copy_count: 500,
            close_lead_count: 0,
            aum_usdt: 500_000.0,
            copy_aum_usdt: 200_000.0,
            margin_balance_usdt: 100_000.0,
            copier_pnl_usdt: 0.0,
            profit_sharing_rate: 10.0,
            min_copy_usdt: 100.0,
            roi_30d: 10.0,
            pnl_30d: 10_000.0,
            mdd_30d: 5.0,
            win_rate_30d: 60.0,
            sharp_ratio: Some(1.5),
            win_orders: 6,
            total_orders: 10,
            tags: vec![],
            roi_curve: vec![],
            coin_preferences: vec![],
            leverage_summary: ThreeTierLeverage {
                static_wallet_usdt: 98_000.0,
                dynamic_equity_usdt: 100_000.0,
                total_notional_usdt: 92_000.0,
                total_unrealized_pnl_usdt: 2_000.0,
                nominal_leverage: Some(0.92),
                effective_leverage: Some(0.92),
            },
            positions: pos,
            timeline: vec![],
            recent_orders: vec![],
            position_history: vec![],
            fetched_at_ms: 10_000,
            positions_fetched_at_ms: Some(10_000),
        };

        assert!(tracker.ingest_poll(&trader, &base_snap).is_empty());

        // Transient 1-poll REST/WS skew (+6,000 then reverts to 100,000): must NOT alert
        let mut spike = base_snap.clone();
        spike.positions_fetched_at_ms = Some(11_000);
        spike.margin_balance_usdt = 106_000.0;
        assert!(tracker.ingest_poll(&trader, &spike).is_empty());

        let mut reverted = base_snap.clone();
        reverted.positions_fetched_at_ms = Some(12_000);
        reverted.margin_balance_usdt = 100_000.0;
        assert!(tracker.ingest_poll(&trader, &reverted).is_empty());

        // Real persistent margin deposit (+10,000 across 2 consecutive polls): must alert on 2nd poll
        let mut dep1 = base_snap.clone();
        dep1.positions_fetched_at_ms = Some(13_000);
        dep1.margin_balance_usdt = 110_000.0;
        assert!(tracker.ingest_poll(&trader, &dep1).is_empty());

        let mut dep2 = base_snap;
        dep2.positions_fetched_at_ms = Some(14_000);
        dep2.margin_balance_usdt = 110_000.0;
        let emitted = tracker.ingest_poll(&trader, &dep2);
        assert_eq!(emitted.len(), 1);
        assert!(emitted[0].0.title.contains("追加保证金 +10000 USDT"));
    }
}
