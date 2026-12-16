use crate::commands::{present_alert_on_host, AppCoreState, WatchedHoldingBrief};
use bcm_anomaly::{
    AnomalyEmission, AnomalyKind, AnomalyRuleConfig, DerivativesOverview, ElfAnomalyItem,
    FundingRateRankItem, LiquidationOrderTick, PriceAlertRule, ShortTermElfEngine,
};
use bcm_binance::{AnomalyWsEvent, AnomalyWsStatus, BinanceNetError};
use bcm_core::{AlertCategory, AlertEvent, AlertSeverity, PositionSideLabel, TickerTick};
use bcm_storage::Storage;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;

const MAX_RECENT_LIQUIDATION_TICKS: usize = 4_000;
const RECENT_LIQUIDATION_WINDOW_MS: i64 = 3_600_000;

pub fn push_recent_liquidation(
    liqs: &mut VecDeque<LiquidationOrderTick>,
    mut liq: LiquidationOrderTick,
    now_ms: i64,
) -> LiquidationOrderTick {
    if liq.timestamp_ms <= 0 {
        liq.timestamp_ms = now_ms;
    }
    liqs.push_back(liq.clone());
    while let Some(front) = liqs.front() {
        let expired = now_ms > 0
            && front.timestamp_ms > 0
            && now_ms.saturating_sub(front.timestamp_ms) > RECENT_LIQUIDATION_WINDOW_MS;
        if expired || liqs.len() > MAX_RECENT_LIQUIDATION_TICKS {
            liqs.pop_front();
        } else {
            break;
        }
    }
    liq
}

pub fn normalize_ws_event_and_record(
    liqs: Option<&mut VecDeque<LiquidationOrderTick>>,
    ws_ev: AnomalyWsEvent,
    now_ms: i64,
) -> (Option<LiquidationOrderTick>, AnomalyWsEvent) {
    match ws_ev {
        AnomalyWsEvent::Liquidation(mut liq) => {
            let normalized_liq = match liqs {
                Some(buf) => push_recent_liquidation(buf, liq, now_ms),
                None => {
                    if liq.timestamp_ms <= 0 {
                        liq.timestamp_ms = now_ms;
                    }
                    liq
                }
            };
            (
                Some(normalized_liq.clone()),
                AnomalyWsEvent::Liquidation(normalized_liq),
            )
        }
        AnomalyWsEvent::WhaleAggTrade(mut tr) => {
            if tr.timestamp_ms <= 0 {
                tr.timestamp_ms = now_ms;
            }
            (None, AnomalyWsEvent::WhaleAggTrade(tr))
        }
    }
}

fn should_emit_ws_status(
    prev: Option<&AnomalyWsStatus>,
    next: &AnomalyWsStatus,
    elapsed: Duration,
) -> bool {
    let Some(p) = prev else {
        return true;
    };
    if p.connected != next.connected
        || p.active_endpoint != next.active_endpoint
        || p.using_proxy != next.using_proxy
        || p.last_error != next.last_error
        || (p.total_frames == 0 && next.total_frames > 0)
        || (p.total_liq_events == 0 && next.total_liq_events > 0)
    {
        return true;
    }
    p != next && elapsed >= Duration::from_secs(5)
}

const PRIORITY_ANOMALY_SYMBOLS: &[&str] = &[
    "BTCUSDT", "ETHUSDT", "SOLUSDT", "BNBUSDT", "DOGEUSDT", "XRPUSDT", "SUIUSDT", "ADAUSDT",
    "LINKUSDT", "AVAXUSDT", "PEPEUSDT", "WIFUSDT", "LTCUSDT", "NEARUSDT", "APTUSDT", "ARBUSDT",
    "OPUSDT", "TRXUSDT", "TONUSDT", "AAVEUSDT",
];

struct PolledDerivativesBatch {
    rates: Vec<FundingRateRankItem>,
    overviews: Vec<DerivativesOverview>,
    fetched_at_ms: i64,
}

#[derive(Default)]
pub struct AnomalyRuntimeCoordinator {
    engine: ShortTermElfEngine,
}

fn sanitize_phone_flag(voice_enabled: bool, em: &mut AnomalyEmission) {
    if !voice_enabled {
        em.item.phone_triggered = false;
    }
}

fn is_watched_symbol(
    raw_symbol: &str,
    rules: &[PriceAlertRule],
    trader_symbols: &HashSet<String>,
) -> bool {
    let trimmed = raw_symbol.trim();
    if trimmed.is_empty() {
        return false;
    }
    PRIORITY_ANOMALY_SYMBOLS
        .iter()
        .any(|p| p.eq_ignore_ascii_case(trimmed))
        || rules
            .iter()
            .any(|r| r.enabled && r.symbol.trim().eq_ignore_ascii_case(trimmed))
        || trader_symbols.contains(&trimmed.to_ascii_uppercase())
}

pub(crate) fn enrich_emissions_with_watched_holdings(
    emissions: &mut [AnomalyEmission],
    holdings: &HashMap<String, Vec<WatchedHoldingBrief>>,
    voice_enabled: bool,
) -> Vec<bool> {
    let mut flags = Vec::with_capacity(emissions.len());
    for em in emissions.iter_mut() {
        let sym = em.item.symbol.trim().to_ascii_uppercase();
        if let Some(holders) = holdings.get(&sym).filter(|v| !v.is_empty()) {
            let mut names: Vec<&str> = Vec::new();
            let mut details: Vec<String> = Vec::new();
            let mut any_phone = false;
            for h in holders {
                if !names.contains(&h.nickname.as_str()) {
                    names.push(h.nickname.as_str());
                }
                if h.phone_call_enabled {
                    any_phone = true;
                }
                let side_zh = match h.side {
                    PositionSideLabel::Long => "多",
                    PositionSideLabel::Short => "空",
                };
                details.push(format!(
                    "{}({side_zh} {:.4} · 均价 {} · 浮盈亏 {:+.2} U)",
                    h.nickname,
                    h.qty,
                    bcm_core::format_smart_price(h.entry_price, None, Some(&sym)),
                    h.unrealized_pnl
                ));
            }
            let trader_label = if names.len() <= 3 {
                names.join("/")
            } else {
                format!("{}+{}人", names[..3].join("/"), names.len() - 3)
            };
            if !em.alert.title.starts_with("[跟单持仓异动") {
                em.alert.title = format!("[跟单持仓异动 · {trader_label}] {}", em.alert.title);
            }
            let detail_str = details.join("；");
            if em.alert.summary.trim().is_empty() {
                em.alert.summary = format!("关联持仓：{detail_str}");
            } else {
                em.alert.summary = format!("{} ｜ 关联持仓：{detail_str}", em.alert.summary);
            }
            if voice_enabled && (any_phone || em.item.phone_triggered) {
                em.alert.severity = AlertSeverity::CriticalPhone;
            } else if em.alert.severity == AlertSeverity::Info
                || (!voice_enabled && em.alert.severity == AlertSeverity::CriticalPhone)
            {
                em.alert.severity = AlertSeverity::Important;
            }
            flags.push(true);
        } else {
            flags.push(false);
        }
    }
    flags
}

impl AnomalyRuntimeCoordinator {
    pub fn new() -> Self {
        Self {
            engine: ShortTermElfEngine::new(),
        }
    }

    /// Hydrate recent ExtremeFunding state from SQLite once on worker startup so restarts
    /// do not immediately re-push identical extreme funding alerts.
    pub fn seed_from_storage(&mut self, storage: &Storage, now_ms: i64) {
        let Ok(items) = storage.list_elf_anomalies(200) else {
            return;
        };
        for item in items {
            if item.kind != AnomalyKind::ExtremeFunding {
                continue;
            }
            if item.timestamp_ms <= 0
                || item.timestamp_ms > now_ms.saturating_add(12 * 3_600_000)
                || now_ms.saturating_sub(item.timestamp_ms) >= bcm_anomaly::EXTREME_FUNDING_RECHECK_MS
            {
                continue;
            }
            if let Some(funding_pct) = item.delta_pct {
                self.engine
                    .seed_funding_state(&item.symbol, funding_pct, item.timestamp_ms, now_ms);
            }
        }
    }

    pub fn process_ticks(
        &mut self,
        storage: &Storage,
        batch: &[TickerTick],
    ) -> Vec<AnomalyEmission> {
        let cfg = match storage.get_anomaly_config() {
            Ok(c) => c,
            Err(err) => {
                eprintln!("[bcm-app] anomaly_worker failed to load anomaly_config: {err}");
                AnomalyRuleConfig::default()
            }
        };
        let mut rules = match storage.list_price_alert_rules() {
            Ok(r) => r,
            Err(err) => {
                eprintln!("[bcm-app] anomaly_worker failed to load price_alert_rules: {err}");
                Vec::new()
            }
        };
        let voice_enabled = match storage.load_settings() {
            Ok(s) => s.voice_phone_enabled,
            Err(err) => {
                eprintln!("[bcm-app] anomaly_worker failed to load settings: {err}");
                false
            }
        };
        let (out, triggered_updates) =
            self.compute_ticks_with_cfg(&cfg, &mut rules, voice_enabled, batch);
        persist_anomaly_outcomes(storage, &out);

        // UPDATE-only batch writeback so concurrently deleted rules are never resurrected
        if !triggered_updates.is_empty() {
            if let Err(err) = storage.mark_price_alert_rules_triggered_batch(&triggered_updates) {
                eprintln!(
                    "[bcm-app] anomaly_worker failed to persist triggered rules: {err}"
                );
            }
        }

        out
    }

    pub fn process_ticks_with_state(
        &mut self,
        state: &AppCoreState,
        batch: &[TickerTick],
    ) -> Vec<AnomalyEmission> {
        let cfg = state.get_anomaly_config_cached();
        let mut rules = state.list_price_alert_rules_cached();
        let voice_enabled = state
            .get_settings_sync()
            .map(|s| s.voice_phone_enabled)
            .unwrap_or(false);
        let storage = state.active_storage();
        let (out, triggered_updates) =
            self.compute_ticks_with_cfg(&cfg, &mut rules, voice_enabled, batch);
        persist_anomaly_outcomes(&storage, &out);

        if !triggered_updates.is_empty() {
            if let Err(err) = state.mark_price_alert_rules_triggered_sync(&triggered_updates) {
                eprintln!(
                    "[bcm-app] anomaly_worker failed to persist triggered price alert rules: {err}"
                );
            }
        }

        out
    }

    fn compute_ticks_with_cfg(
        &mut self,
        cfg: &AnomalyRuleConfig,
        rules: &mut [PriceAlertRule],
        voice_enabled: bool,
        batch: &[TickerTick],
    ) -> (Vec<AnomalyEmission>, Vec<(String, bool, i64)>) {
        let empty = HashSet::new();
        self.compute_ticks_with_cfg_and_symbols(cfg, rules, voice_enabled, batch, &empty)
    }

    pub(crate) fn compute_ticks_with_cfg_and_symbols(
        &mut self,
        cfg: &AnomalyRuleConfig,
        rules: &mut [PriceAlertRule],
        voice_enabled: bool,
        batch: &[TickerTick],
        trader_symbols: &HashSet<String>,
    ) -> (Vec<AnomalyEmission>, Vec<(String, bool, i64)>) {
        let mut out = Vec::new();
        let mut triggered_updates: Vec<(String, bool, i64)> = Vec::new();

        for tick in batch {
            if !is_watched_symbol(&tick.symbol, rules, trader_symbols) {
                continue;
            }
            let emissions = self.engine.ingest_ticker(tick, cfg, rules);
            for mut em in emissions {
                sanitize_phone_flag(voice_enabled, &mut em);
                if let Some(ref rid) = em.triggered_rule_id {
                    let is_oneshot = rules
                        .iter()
                        .find(|r| &r.id == rid)
                        .map(|r| r.one_shot)
                        .unwrap_or(false);
                    triggered_updates.push((rid.clone(), is_oneshot, em.item.timestamp_ms));
                }
                out.push(em);
            }
        }

        (out, triggered_updates)
    }

    pub fn process_ws_event(
        &mut self,
        storage: &Storage,
        ev: &AnomalyWsEvent,
    ) -> Option<AnomalyEmission> {
        let cfg = match storage.get_anomaly_config() {
            Ok(c) => c,
            Err(err) => {
                eprintln!("[bcm-app] anomaly_worker failed to load anomaly_config: {err}");
                AnomalyRuleConfig::default()
            }
        };
        let voice_enabled = match storage.load_settings() {
            Ok(s) => s.voice_phone_enabled,
            Err(err) => {
                eprintln!("[bcm-app] anomaly_worker failed to load settings: {err}");
                false
            }
        };
        let out = self.compute_ws_event_with_cfg(&cfg, voice_enabled, ev);
        if let Some(ref em) = out {
            persist_anomaly_outcomes(storage, std::slice::from_ref(em));
        }
        out
    }

    pub fn process_ws_event_with_state(
        &mut self,
        state: &AppCoreState,
        ev: &AnomalyWsEvent,
    ) -> Option<AnomalyEmission> {
        let cfg = state.get_anomaly_config_cached();
        let voice_enabled = state
            .get_settings_sync()
            .map(|s| s.voice_phone_enabled)
            .unwrap_or(false);
        let out = self.compute_ws_event_with_cfg(&cfg, voice_enabled, ev);
        if let Some(ref em) = out {
            let storage = state.active_storage();
            persist_anomaly_outcomes(&storage, std::slice::from_ref(em));
        }
        out
    }

    fn compute_ws_event_with_cfg(
        &mut self,
        cfg: &AnomalyRuleConfig,
        voice_enabled: bool,
        ev: &AnomalyWsEvent,
    ) -> Option<AnomalyEmission> {
        let mut em = match ev {
            AnomalyWsEvent::Liquidation(liq) => self.engine.ingest_liquidation(liq, cfg),
            AnomalyWsEvent::WhaleAggTrade(tr) => self.engine.ingest_agg_trade(tr, cfg),
        }?;
        sanitize_phone_flag(voice_enabled, &mut em);
        Some(em)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn process_funding_and_oi(
        &mut self,
        storage: &Storage,
        symbol: &str,
        mark_price: f64,
        funding_pct: f64,
        funding_interval_hours: u32,
        oi_change_5m_pct: f64,
        current_oi_usdt: f64,
        now_ms: i64,
    ) -> Vec<AnomalyEmission> {
        let cfg = match storage.get_anomaly_config() {
            Ok(c) => c,
            Err(err) => {
                eprintln!("[bcm-app] anomaly_worker failed to load anomaly_config: {err}");
                AnomalyRuleConfig::default()
            }
        };
        let voice_enabled = match storage.load_settings() {
            Ok(s) => s.voice_phone_enabled,
            Err(err) => {
                eprintln!("[bcm-app] anomaly_worker failed to load settings: {err}");
                false
            }
        };
        self.process_funding_and_oi_with_cfg(
            storage,
            &cfg,
            voice_enabled,
            symbol,
            mark_price,
            funding_pct,
            funding_interval_hours,
            oi_change_5m_pct,
            current_oi_usdt,
            now_ms,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn process_funding_and_oi_with_cfg(
        &mut self,
        storage: &Storage,
        cfg: &AnomalyRuleConfig,
        voice_enabled: bool,
        symbol: &str,
        mark_price: f64,
        funding_pct: f64,
        funding_interval_hours: u32,
        oi_change_5m_pct: f64,
        current_oi_usdt: f64,
        now_ms: i64,
    ) -> Vec<AnomalyEmission> {
        let emissions = self.compute_funding_and_oi_with_cfg(
            cfg,
            voice_enabled,
            symbol,
            mark_price,
            funding_pct,
            funding_interval_hours,
            oi_change_5m_pct,
            current_oi_usdt,
            now_ms,
        );
        persist_anomaly_outcomes(storage, &emissions);
        emissions
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_funding_and_oi_with_cfg(
        &mut self,
        cfg: &AnomalyRuleConfig,
        voice_enabled: bool,
        symbol: &str,
        mark_price: f64,
        funding_pct: f64,
        funding_interval_hours: u32,
        oi_change_5m_pct: f64,
        current_oi_usdt: f64,
        now_ms: i64,
    ) -> Vec<AnomalyEmission> {
        let mut emissions = self.engine.ingest_funding_and_oi(
            symbol,
            mark_price,
            funding_pct,
            funding_interval_hours,
            oi_change_5m_pct,
            current_oi_usdt,
            now_ms,
            cfg,
        );
        for em in &mut emissions {
            sanitize_phone_flag(voice_enabled, em);
        }
        emissions
    }
}

fn persist_anomaly_outcomes(storage: &Storage, emissions: &[AnomalyEmission]) {
    if emissions.is_empty() {
        return;
    }
    let items: Vec<ElfAnomalyItem> = emissions.iter().map(|em| em.item.clone()).collect();
    if let Err(err) = storage.append_elf_anomalies_batch(&items) {
        eprintln!("[bcm-app] failed to append elf_anomalies batch: {err}");
        bcm_storage::log_event(
            bcm_storage::LogLevel::Error,
            "anomaly_worker",
            &format!("failed to append elf_anomalies batch: {err}"),
        );
    }
}

pub(crate) struct PersistAnomalyBatch {
    pub items: Vec<ElfAnomalyItem>,
    pub triggered_updates: Vec<(String, bool, i64)>,
}

const ANOMALY_PERSIST_QUEUE_CAP: usize = 256;
const ANOMALY_PERSIST_DRAIN_MAX_BATCHES: usize = 64;

#[cfg(test)]
pub(crate) async fn run_anomaly_persist_writer(
    state: Arc<AppCoreState>,
    mut rx: mpsc::Receiver<PersistAnomalyBatch>,
) {
    run_anomaly_persist_writer_mut(&state, &mut rx).await;
}

pub(crate) async fn run_anomaly_persist_writer_mut(
    state: &Arc<AppCoreState>,
    rx: &mut mpsc::Receiver<PersistAnomalyBatch>,
) {
    while let Some(first) = rx.recv().await {
        let mut items = first.items;
        let mut triggered_updates = first.triggered_updates;
        let mut drained = 1usize;
        while drained < ANOMALY_PERSIST_DRAIN_MAX_BATCHES {
            match rx.try_recv() {
                Ok(more) => {
                    items.extend(more.items);
                    triggered_updates.extend(more.triggered_updates);
                    drained += 1;
                }
                Err(_) => break,
            }
        }
        if items.is_empty() && triggered_updates.is_empty() {
            continue;
        }
        let st = state.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if !items.is_empty() {
                if let Err(err) = st.active_storage().append_elf_anomalies_batch(&items) {
                    eprintln!("[bcm-app] failed to persist elf_anomalies batch: {err}");
                    bcm_storage::log_event(
                        bcm_storage::LogLevel::Error,
                        "anomaly_worker",
                        &format!("failed to persist elf_anomalies batch: {err}"),
                    );
                }
            }
            if !triggered_updates.is_empty() {
                if let Err(err) = st.persist_price_alert_rules_triggered_to_storage(&triggered_updates)
                {
                    eprintln!(
                        "[bcm-app] anomaly_worker failed to persist triggered price alert rules: {err}"
                    );
                    bcm_storage::log_event(
                        bcm_storage::LogLevel::Error,
                        "anomaly_worker",
                        &format!("failed to persist triggered price alert rules: {err}"),
                    );
                }
            }
        })
        .await;
    }
}

fn enqueue_anomaly_persist(
    state: &Arc<AppCoreState>,
    persist_tx: &mpsc::Sender<PersistAnomalyBatch>,
    emissions: &[AnomalyEmission],
    triggered_updates: Vec<(String, bool, i64)>,
) {
    if !triggered_updates.is_empty() {
        // Immediately update in-memory price_alert_rules_cache so the next fast tick
        // sees disabled one-shot rules without waiting on SQLite write lock.
        state.mark_price_alert_rules_triggered_in_memory(&triggered_updates);
    }
    if emissions.is_empty() && triggered_updates.is_empty() {
        return;
    }
    let items: Vec<ElfAnomalyItem> = emissions.iter().map(|em| em.item.clone()).collect();
    if let Err(err) = persist_tx.try_send(PersistAnomalyBatch {
        items,
        triggered_updates,
    }) {
        let batch = err.into_inner();
        let dropped_items = batch.items.len();
        let dropped_updates = batch.triggered_updates.len();
        if let Ok(permit) = state.anomaly_persist_spill_sem.clone().try_acquire_owned() {
            eprintln!(
                "[bcm-app] anomaly persist queue full/closed, using bounded spill (items={dropped_items}, updates={dropped_updates})"
            );
            let st = state.clone();
            drop(tokio::task::spawn_blocking(move || {
                let _permit = permit;
                if !batch.items.is_empty() {
                    if let Err(db_err) = st.active_storage().append_elf_anomalies_batch(&batch.items)
                    {
                        eprintln!(
                            "[bcm-app] anomaly_worker spill failed to persist elf_anomalies batch: {db_err}"
                        );
                    }
                }
                if !batch.triggered_updates.is_empty() {
                    if let Err(db_err) =
                        st.persist_price_alert_rules_triggered_to_storage(&batch.triggered_updates)
                    {
                        eprintln!(
                            "[bcm-app] anomaly_worker spill failed to persist triggered price alert rules: {db_err}"
                        );
                    }
                }
            }));
        } else {
            let lost = (dropped_items + dropped_updates) as u64;
            state
                .anomaly_persist_dropped_count
                .fetch_add(lost, std::sync::atomic::Ordering::Relaxed);
            eprintln!(
                "[bcm-app] anomaly persist queue and bounded spill saturated, dropped items={dropped_items}, updates={dropped_updates}"
            );
            state.record_degraded_drop_warning(
                "极端行情短线精灵落盘队列达到上限，部分历史记录已降级丢弃",
            );
        }
    }
}

fn should_route_to_host_alert(item: &ElfAnomalyItem) -> bool {
    item.phone_triggered
        || matches!(
            item.kind,
            AnomalyKind::PriceTargetHit
                | AnomalyKind::RapidPump
                | AnomalyKind::RapidDump
                | AnomalyKind::LargeLiquidation
        )
}

fn should_wake_host_popup(item: &ElfAnomalyItem) -> bool {
    item.phone_triggered || matches!(item.kind, AnomalyKind::PriceTargetHit)
}

pub(crate) struct LiqTickThrottler {
    normal_interval: Duration,
    large_interval: Duration,
    last_emit_at: Option<Instant>,
    pending: Option<(LiquidationOrderTick, bool)>,
}

impl LiqTickThrottler {
    pub(crate) fn new(normal_interval: Duration, large_interval: Duration) -> Self {
        Self {
            normal_interval,
            large_interval,
            last_emit_at: None,
            pending: None,
        }
    }

    pub(crate) fn on_tick(
        &mut self,
        now: Instant,
        tick: LiquidationOrderTick,
        is_large: bool,
    ) -> Option<LiquidationOrderTick> {
        let min_gap = if is_large {
            self.large_interval
        } else {
            self.normal_interval
        };
        let can_emit = self
            .last_emit_at
            .is_none_or(|prev| now.saturating_duration_since(prev) >= min_gap);
        if can_emit {
            self.last_emit_at = Some(now);
            self.pending = None;
            return Some(tick);
        }
        // Preserve an already-queued large liquidation unless incoming is also large or higher notional.
        let should_replace = match &self.pending {
            None => true,
            Some((prev, prev_large)) => {
                (is_large && !*prev_large)
                    || (is_large == *prev_large && tick.notional_usdt >= prev.notional_usdt)
            }
        };
        if should_replace {
            self.pending = Some((tick, is_large));
        }
        None
    }

    pub(crate) fn next_flush_at(&self) -> Option<Instant> {
        let ((_, is_large), prev) = (self.pending.as_ref()?, self.last_emit_at?);
        let interval = if *is_large {
            self.large_interval
        } else {
            self.normal_interval
        };
        prev.checked_add(interval)
    }

    pub(crate) fn flush_due(&mut self, now: Instant) -> Option<LiquidationOrderTick> {
        let deadline = self.next_flush_at()?;
        if now >= deadline {
            self.last_emit_at = Some(now);
            self.pending.take().map(|(tick, _)| tick)
        } else {
            None
        }
    }
}

const MAX_ELF_EVENTS_PER_BATCH: usize = 25;
const MAX_INDIVIDUAL_NON_POPUP_HOST_ALERTS_PER_BATCH: usize = 2;

pub(crate) fn coalesce_host_alerts_batch(
    emissions: &[AnomalyEmission],
) -> Vec<(AlertEvent, bool)> {
    let mut out = Vec::new();
    let mut non_popup_market: Vec<&AnomalyEmission> = Vec::new();

    for em in emissions {
        if !should_route_to_host_alert(&em.item) {
            continue;
        }
        if should_wake_host_popup(&em.item) {
            out.push((em.alert.clone(), true));
        } else {
            non_popup_market.push(em);
        }
    }

    if non_popup_market.len() <= MAX_INDIVIDUAL_NON_POPUP_HOST_ALERTS_PER_BATCH {
        for em in non_popup_market {
            out.push((em.alert.clone(), false));
        }
        return out;
    }

    for em in non_popup_market
        .iter()
        .take(MAX_INDIVIDUAL_NON_POPUP_HOST_ALERTS_PER_BATCH)
    {
        out.push((em.alert.clone(), false));
    }

    let overflow = &non_popup_market[MAX_INDIVIDUAL_NON_POPUP_HOST_ALERTS_PER_BATCH..];
    let mut syms: Vec<String> = Vec::new();
    let mut latest_ts = 0i64;
    for em in overflow {
        latest_ts = latest_ts.max(em.item.timestamp_ms);
        let sym = em.item.symbol.trim();
        if !sym.is_empty() && syms.len() < 8 && !syms.iter().any(|s| s == sym) {
            syms.push(sym.to_string());
        }
    }
    let sym_label = if syms.is_empty() {
        "多币种".to_string()
    } else {
        syms.join(", ")
    };
    static BATCH_ALERT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let rest_count = overflow.len();
    let seq = BATCH_ALERT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    out.push((
        AlertEvent {
            id: format!("elf-batch-{latest_ts}-{rest_count}-{seq}"),
            category: AlertCategory::MarketAnomaly,
            severity: AlertSeverity::Important,
            cooldown_key: format!("elf:batch:{latest_ts}"),
            title: format!("[批量异动汇总] 本轮另有 {rest_count} 条行情异动"),
            summary: format!(
                "涉及标的：{sym_label}；完整明细已写入本地告警与短线精灵历史"
            ),
            symbol: syms.into_iter().next(),
            timestamp_ms: latest_ts,
        },
        false,
    ));
    out
}

fn emit_and_dispatch_nonblocking(
    app: &AppHandle,
    state: &Arc<AppCoreState>,
    mut emissions: Vec<AnomalyEmission>,
    holdings: &HashMap<String, Vec<WatchedHoldingBrief>>,
    voice_enabled: bool,
) {
    let holding_flags = enrich_emissions_with_watched_holdings(&mut emissions, holdings, voice_enabled);
    let mut regular_emissions = Vec::new();
    let mut holding_alerts: Vec<AlertEvent> = Vec::new();
    let mut elf_emitted = 0usize;

    for (em, is_holding) in emissions.into_iter().zip(holding_flags) {
        let urgent_holding = is_holding && should_route_to_host_alert(&em.item);
        if urgent_holding || should_wake_host_popup(&em.item) || elf_emitted < MAX_ELF_EVENTS_PER_BATCH {
            let _ = app.emit("elf-anomaly-event", &em.item);
            elf_emitted += 1;
        }
        if urgent_holding {
            holding_alerts.push(em.alert);
        } else {
            regular_emissions.push(em);
        }
    }

    for alert in holding_alerts {
        present_alert_on_host(app, state, &alert, true);
        state.trigger_feishu_alarm_if_enabled(Some(app), alert.clone());
        state.spawn_alert_dispatch(alert);
    }

    let host_alerts = coalesce_host_alerts_batch(&regular_emissions);
    for (alert, wake_popup) in host_alerts {
        present_alert_on_host(app, state, &alert, wake_popup);
        state.spawn_alert_dispatch(alert);
    }
}

pub fn rate_limit_backoff_duration(err: &BinanceNetError) -> Duration {
    if err.is_ip_banned() {
        Duration::from_secs(90)
    } else if err.is_rate_limited() {
        Duration::from_secs(45)
    } else {
        Duration::ZERO
    }
}

pub(crate) fn derivatives_poll_wait_duration(hit_backoff: Duration) -> Duration {
    if hit_backoff.is_zero() {
        Duration::from_secs(45)
    } else {
        hit_backoff
    }
}

pub fn spawn_anomaly_monitor(app: AppHandle, state: Arc<AppCoreState>) {
    let Some(ws_rx) = state
        .anomaly_ws_rx
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
    else {
        return;
    };

    let (deriv_tx, deriv_rx) = mpsc::channel::<PolledDerivativesBatch>(4);
    let (persist_tx, persist_rx) = mpsc::channel::<PersistAnomalyBatch>(ANOMALY_PERSIST_QUEUE_CAP);

    let persist_rx_shared = Arc::new(tokio::sync::Mutex::new(persist_rx));
    let state_persist = state.clone();
    crate::spawn_supervised_worker(
        "anomaly-persist-writer",
        Some(app.clone()),
        state.clone(),
        move || {
            let st = state_persist.clone();
            let rx_lock = persist_rx_shared.clone();
            async move {
                let mut rx = rx_lock.lock().await;
                run_anomaly_persist_writer_mut(&st, &mut rx).await;
            }
        },
    );

    // Separate paced 45s HTTP poller task so hot-path ticker/WS loop never blocks on network I/O
    // and startup App/Futures fetches do not collide into a rate-limit burst.
    let state_poll = state.clone();
    let deriv_tx_poll = deriv_tx.clone();
    crate::spawn_supervised_worker(
        "anomaly-derivatives-poller",
        Some(app.clone()),
        state.clone(),
        move || {
            let state_poll = state_poll.clone();
            let deriv_tx = deriv_tx_poll.clone();
            async move {
                let startup_epoch = state_poll.network_epoch();
                if state_poll
                    .sleep_until_timeout_or_network_epoch(Duration::from_secs(3), startup_epoch)
                    .await
                {
                    // Proxy changed during initial delay; proceed right away.
                }
                if state_poll.shutdown.is_cancelled() {
                    return;
                }

                loop {
                    if state_poll.shutdown.is_cancelled() {
                        break;
                    }

                    let poll_epoch = state_poll.network_epoch();
                    let client = state_poll.derivatives_client().await;
                    let rates = match client.fetch_perpetual_funding_rates().await {
                        Ok(rates) => rates,
                        Err(err) => {
                            if state_poll.network_epoch() != poll_epoch {
                                continue;
                            }
                            let wait =
                                derivatives_poll_wait_duration(rate_limit_backoff_duration(&err));
                            let _ = state_poll
                                .sleep_until_timeout_or_network_epoch(wait, poll_epoch)
                                .await;
                            continue;
                        }
                    };
                    if state_poll.network_epoch() != poll_epoch {
                        continue;
                    }
                    {
                        let fetched_ms = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_millis() as i64)
                            .unwrap_or(0);
                        let mut guard = state_poll.funding_cache.write().await;
                        if state_poll.network_epoch() != poll_epoch {
                            continue;
                        }
                        *guard = rates.clone();
                        state_poll
                            .funding_cache_updated_at_ms
                            .store(fetched_ms, std::sync::atomic::Ordering::Relaxed);
                    }

                    let mut focus_syms: Vec<String> = vec![
                        "BTCUSDT".into(),
                        "ETHUSDT".into(),
                        "SOLUSDT".into(),
                    ];
                    let held_map = state_poll.snapshot_watched_trader_holdings().await;
                    for sym in held_map.keys() {
                        if focus_syms.len() >= 12 {
                            break;
                        }
                        if !focus_syms.iter().any(|s| s == sym) {
                            focus_syms.push(sym.clone());
                        }
                    }
                    let mut overviews = Vec::with_capacity(focus_syms.len());
                    let mut hit_backoff = Duration::ZERO;
                    let mut epoch_changed = false;
                    for (idx, focus_sym) in focus_syms.iter().enumerate() {
                        if state_poll.shutdown.is_cancelled() {
                            return;
                        }
                        if state_poll.network_epoch() != poll_epoch {
                            epoch_changed = true;
                            break;
                        }
                        if idx > 0
                            && state_poll
                                .sleep_until_timeout_or_network_epoch(
                                    Duration::from_millis(1_500),
                                    poll_epoch,
                                )
                                .await
                        {
                            epoch_changed = true;
                            break;
                        }
                        if state_poll.shutdown.is_cancelled() {
                            return;
                        }
                        if state_poll.network_epoch() != poll_epoch {
                            epoch_changed = true;
                            break;
                        }
                        match state_poll
                            .get_or_fetch_derivatives_overview_with_funding_snapshot(
                                &client,
                                focus_sym,
                                "5m",
                                AppCoreState::DERIVATIVES_POLLER_CACHE_TTL_MS,
                                &rates,
                            )
                            .await
                        {
                            Ok(ov) => overviews.push(ov),
                            Err(err) => {
                                if state_poll.network_epoch() != poll_epoch {
                                    epoch_changed = true;
                                    break;
                                }
                                let backoff = rate_limit_backoff_duration(&err);
                                if !backoff.is_zero() {
                                    hit_backoff = backoff;
                                    break;
                                }
                            }
                        }
                    }

                    if epoch_changed || state_poll.network_epoch() != poll_epoch {
                        continue;
                    }

                    let fetched_at_ms = state_poll.futures_server_clock.server_now_ms();
                    let _ = deriv_tx
                        .send(PolledDerivativesBatch {
                            rates,
                            overviews,
                            fetched_at_ms,
                        })
                        .await;

                    let wait = derivatives_poll_wait_duration(hit_backoff);
                    let _ = state_poll
                        .sleep_until_timeout_or_network_epoch(wait, poll_epoch)
                        .await;
                }
            }
        },
    );

    // Sub-millisecond non-blocking stream coordinator task
    let ws_rx_shared = Arc::new(tokio::sync::Mutex::new(ws_rx));
    let deriv_rx_shared = Arc::new(tokio::sync::Mutex::new(deriv_rx));
    let app_coord = app.clone();
    let state_coord = state.clone();
    crate::spawn_supervised_worker(
        "anomaly-stream-coordinator",
        Some(app),
        state,
        move || {
            let app = app_coord.clone();
            let state = state_coord.clone();
            let persist_tx = persist_tx.clone();
            let ws_rx_lock = ws_rx_shared.clone();
            let deriv_rx_lock = deriv_rx_shared.clone();
            async move {
                let mut tick_rx = state.ticker_tx.subscribe();
                let mut ws_status_rx = state.anomaly_ws_status_tx.subscribe();
                let mut ws_rx = ws_rx_lock.lock().await;
                let mut deriv_rx = deriv_rx_lock.lock().await;
                let mut coord = AnomalyRuntimeCoordinator::new();
                let startup_ms = state.futures_server_clock.server_now_ms();
                let storage_for_seed = state.active_storage();
                let seeded_liqs = tokio::task::spawn_blocking(move || {
                    let mut seed_coord = AnomalyRuntimeCoordinator::new();
                    seed_coord.seed_from_storage(&storage_for_seed, startup_ms);
                    seed_coord
                })
                .await
                .ok();
                if let Some(seeded) = seeded_liqs {
                    coord = seeded;
                }
                let initial_status = ws_status_rx.borrow_and_update().clone();
                let mut last_emitted_status: Option<AnomalyWsStatus> = None;
                let mut last_status_emit_at = Instant::now() - Duration::from_secs(10);
                let mut liq_throttler = LiqTickThrottler::new(
                    Duration::from_millis(150),
                    Duration::from_millis(50),
                );
                if initial_status != AnomalyWsStatus::default() {
                    last_emitted_status = Some(initial_status.clone());
                    last_status_emit_at = Instant::now();
                    let _ = app.emit("anomaly-ws-status", &initial_status);
                }

                loop {
                    let liq_flush_sleep = async {
                        match liq_throttler.next_flush_at() {
                            Some(deadline) => {
                                tokio::time::sleep_until(tokio::time::Instant::from_std(deadline))
                                    .await;
                            }
                            None => std::future::pending::<()>().await,
                        }
                    };
                    tokio::select! {
                        _ = state.shutdown.cancelled() => break,
                        _ = liq_flush_sleep => {
                            if let Some(tick) = liq_throttler.flush_due(Instant::now()) {
                                let _ = app.emit("liquidation-tick", &tick);
                            }
                        }
                        Ok(()) = ws_status_rx.changed() => {
                            let current = ws_status_rx.borrow_and_update().clone();
                            if should_emit_ws_status(last_emitted_status.as_ref(), &current, last_status_emit_at.elapsed()) {
                                last_emitted_status = Some(current.clone());
                                last_status_emit_at = Instant::now();
                                let _ = app.emit("anomaly-ws-status", &current);
                            }
                        }
                        tick_msg = tick_rx.recv() => {
                            match tick_msg {
                                Ok(batch) => {
                                    let cfg = state.get_anomaly_config_cached();
                                    let rules_arc = state.list_price_alert_rules_arc();
                                    let holdings_arc = state.watched_trader_holdings_snapshot();
                                    let trader_syms: HashSet<String> = if holdings_arc.is_empty() {
                                        HashSet::new()
                                    } else {
                                        holdings_arc.keys().cloned().collect()
                                    };
                                    let has_matching_rule = rules_arc.iter().any(|r| {
                                        r.enabled
                                            && batch
                                                .iter()
                                                .any(|t| r.symbol.trim().eq_ignore_ascii_case(t.symbol.trim()))
                                    });
                                    let voice_enabled = state
                                        .get_settings_sync()
                                        .map(|s| s.voice_phone_enabled)
                                        .unwrap_or(false);
                                    let (emissions, triggered_updates) = if has_matching_rule {
                                        let mut rules = (*rules_arc).clone();
                                        coord.compute_ticks_with_cfg_and_symbols(&cfg, &mut rules, voice_enabled, &batch, &trader_syms)
                                    } else {
                                        coord.compute_ticks_with_cfg_and_symbols(&cfg, &mut [], voice_enabled, &batch, &trader_syms)
                                    };
                                    if !emissions.is_empty() || !triggered_updates.is_empty() {
                                        enqueue_anomaly_persist(
                                            &state,
                                            &persist_tx,
                                            &emissions,
                                            triggered_updates,
                                        );
                                        if !emissions.is_empty() {
                                            emit_and_dispatch_nonblocking(&app, &state, emissions, &holdings_arc, voice_enabled);
                                        }
                                    }
                                }
                                Err(RecvError::Lagged(skipped)) => {
                                    eprintln!("[bcm-app] anomaly_worker tick_rx lagged by {skipped} batches");
                                    continue;
                                }
                                Err(RecvError::Closed) => break,
                            }
                        }
                        Some(ws_ev) = ws_rx.recv() => {
                            let ev_ts = match &ws_ev {
                                AnomalyWsEvent::Liquidation(l) => l.timestamp_ms,
                                AnomalyWsEvent::WhaleAggTrade(t) => t.timestamp_ms,
                            };
                            if ev_ts > 0 {
                                state
                                    .futures_server_clock
                                    .seed_from_exchange_event_if_unsynced(ev_ts);
                            }
                            let server_now_ms = state.futures_server_clock.server_now_ms();
                            let (maybe_liq, effective_ev) = match ws_ev {
                                AnomalyWsEvent::Liquidation(_) => {
                                    let mut liqs = state.recent_liquidations.write().await;
                                    normalize_ws_event_and_record(
                                        Some(&mut liqs),
                                        ws_ev,
                                        server_now_ms,
                                    )
                                }
                                AnomalyWsEvent::WhaleAggTrade(_) => {
                                    normalize_ws_event_and_record(None, ws_ev, server_now_ms)
                                }
                            };
                            let cfg = state.get_anomaly_config_cached();
                            if let Some(normalized_liq) = maybe_liq {
                                let is_large = normalized_liq.notional_usdt >= cfg.single_liq_usdt;
                                if let Some(emit_tick) =
                                    liq_throttler.on_tick(Instant::now(), normalized_liq, is_large)
                                {
                                    let _ = app.emit("liquidation-tick", &emit_tick);
                                }
                            }
                            let voice_enabled = state
                                .get_settings_sync()
                                .map(|s| s.voice_phone_enabled)
                                .unwrap_or(false);
                            if let Some(em) = coord.compute_ws_event_with_cfg(&cfg, voice_enabled, &effective_ev) {
                                let holdings_arc = state.watched_trader_holdings_snapshot();
                                let batch = vec![em];
                                enqueue_anomaly_persist(&state, &persist_tx, &batch, Vec::new());
                                emit_and_dispatch_nonblocking(&app, &state, batch, &holdings_arc, voice_enabled);
                            }
                        }
                        Some(batch) = deriv_rx.recv() => {
                            // Load cached config & voice setting once per 45s batch instead of 300+ SQLite reads
                            let cfg = state.get_anomaly_config_cached();
                            let voice_enabled = state
                                .get_settings_sync()
                                .map(|s| s.voice_phone_enabled)
                                .unwrap_or(false);
                            let mut all_emissions = Vec::new();
                            for r in &batch.rates {
                                let ems = coord.compute_funding_and_oi_with_cfg(
                                    &cfg,
                                    voice_enabled,
                                    &r.symbol,
                                    r.mark_price,
                                    r.funding_rate_pct,
                                    r.funding_interval_hours,
                                    0.0,
                                    0.0,
                                    batch.fetched_at_ms,
                                );
                                all_emissions.extend(ems);
                            }
                            for ov in batch.overviews {
                                let ems = coord.compute_funding_and_oi_with_cfg(
                                    &cfg,
                                    voice_enabled,
                                    &ov.symbol,
                                    ov.mark_price,
                                    ov.funding_rate_pct,
                                    ov.funding_interval_hours,
                                    ov.oi_change_5m_pct,
                                    ov.current_oi_usdt,
                                    ov.fetched_at_ms,
                                );
                                all_emissions.extend(ems);
                                let _ = app.emit("derivatives-overview-updated", &ov);
                            }
                            if !all_emissions.is_empty() {
                                let holdings_arc = state.watched_trader_holdings_snapshot();
                                enqueue_anomaly_persist(&state, &persist_tx, &all_emissions, Vec::new());
                                emit_and_dispatch_nonblocking(&app, &state, all_emissions, &holdings_arc, voice_enabled);
                            }
                        }
                    }
                }
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use bcm_anomaly::{LiquidationOrderTick, PriceAlertRule, PriceCondition};
    use bcm_storage::DpapiCipher;

    #[test]
    fn test_anomaly_coordinator_persists_triggered_one_shot_rule_and_records_elf_log() {
        let storage = Storage::open_in_memory(Arc::new(DpapiCipher)).expect("storage");
        let mut settings = storage.load_settings().expect("load settings");
        settings.voice_phone_enabled = true;
        storage.save_settings(&settings).expect("enable voice");

        storage
            .upsert_price_alert_rule(&PriceAlertRule {
                id: "rule-eth-break".into(),
                symbol: "ETHUSDT".into(),
                condition: PriceCondition::CrossAbove,
                target_price: 2600.0,
                note: "ETH突破2600电话提醒".into(),
                phone_call_enabled: true,
                one_shot: true,
                enabled: true,
                triggered_at_ms: None,
                created_at_ms: 1_000,
            })
            .expect("save rule");

        let mut coord = AnomalyRuntimeCoordinator::new();
        let batch = vec![TickerTick {
            symbol: "ETHUSDT".into(),
            last_price: 2615.0,
            open_price: 2550.0,
            high_price: 2620.0,
            low_price: 2540.0,
            quote_volume: 500_000_000.0,
            event_time_ms: 20_000,
        }];

        let out = coord.process_ticks(&storage, &batch);
        assert_eq!(out.len(), 1);
        assert!(out[0].item.phone_triggered);

        let saved_rules = storage.list_price_alert_rules().expect("rules");
        assert!(!saved_rules[0].enabled);
        assert_eq!(saved_rules[0].triggered_at_ms, Some(20_000));

        let second_out = coord.process_ticks(&storage, &batch);
        assert!(second_out.is_empty());

        // When global voice_phone_enabled is false, phone_triggered MUST be sanitized to false
        settings.voice_phone_enabled = false;
        storage.save_settings(&settings).expect("disable voice");
        storage
            .upsert_price_alert_rule(&PriceAlertRule {
                id: "rule-btc-silent".into(),
                symbol: "BTCUSDT".into(),
                condition: PriceCondition::CrossAbove,
                target_price: 45_000.0,
                note: "".into(),
                phone_call_enabled: true,
                one_shot: true,
                enabled: true,
                triggered_at_ms: None,
                created_at_ms: 2_000,
            })
            .expect("save silent rule");
        let silent_out = coord.process_ticks(
            &storage,
            &[TickerTick {
                symbol: "BTCUSDT".into(),
                last_price: 45_100.0,
                open_price: 44_900.0,
                high_price: 45_200.0,
                low_price: 44_800.0,
                quote_volume: 800_000_000.0,
                event_time_ms: 25_000,
            }],
        );
        assert_eq!(silent_out.len(), 1);
        assert!(
            !silent_out[0].item.phone_triggered,
            "Must not stamp phone_triggered=true when global voice calling is disabled"
        );

        let liq_em = coord
            .process_ws_event(
                &storage,
                &AnomalyWsEvent::Liquidation(LiquidationOrderTick {
                    symbol: "BTCUSDT".into(),
                    side: "SELL".into(),
                    price: 45_000.0,
                    qty: 4.0,
                    notional_usdt: 180_000.0,
                    timestamp_ms: 30_000,
                }),
            )
            .expect("liq emission");
        assert!(liq_em.item.headline.contains("多单爆仓"));

        let stored_elf = storage.list_elf_anomalies(10).expect("list elf");
        assert_eq!(stored_elf.len(), 3);
    }

    #[test]
    fn test_rate_limit_backoff_duration_handles_ip_ban_and_429() {
        assert_eq!(
            rate_limit_backoff_duration(&BinanceNetError::IpBanned {
                message: "HTTP 418".into(),
                cooldown_secs: 60,
            }),
            Duration::from_secs(90)
        );
        assert_eq!(
            rate_limit_backoff_duration(&BinanceNetError::AllEndpointsFailed(
                "https://www.binance.com -> ip banned: HTTP 418".into()
            )),
            Duration::from_secs(90)
        );
        assert_eq!(
            rate_limit_backoff_duration(&BinanceNetError::RateLimited("HTTP 429".into())),
            Duration::from_secs(45)
        );
        assert_eq!(
            rate_limit_backoff_duration(&BinanceNetError::Transport("timeout".into())),
            Duration::ZERO
        );
    }

    #[test]
    fn test_routine_anomalies_do_not_wake_host_popup() {
        let make_item = |kind: AnomalyKind, phone_triggered: bool| ElfAnomalyItem {
            id: "a1".into(),
            kind,
            symbol: "BTCUSDT".into(),
            is_bullish: true,
            headline: "h".into(),
            detail: "d".into(),
            price: 90_000.0,
            delta_pct: Some(2.5),
            notional_usdt: Some(200_000.0),
            phone_triggered,
            timestamp_ms: 1_000,
        };

        let rapid_routine = make_item(AnomalyKind::RapidPump, false);
        assert!(should_route_to_host_alert(&rapid_routine));
        assert!(!should_wake_host_popup(&rapid_routine));

        let dump_routine = make_item(AnomalyKind::RapidDump, false);
        assert!(!should_wake_host_popup(&dump_routine));

        let liq_routine = make_item(AnomalyKind::LargeLiquidation, false);
        assert!(!should_wake_host_popup(&liq_routine));

        let rapid_phone = make_item(AnomalyKind::RapidPump, true);
        assert!(should_wake_host_popup(&rapid_phone));

        let price_hit = make_item(AnomalyKind::PriceTargetHit, false);
        assert!(should_wake_host_popup(&price_hit));
    }

    #[test]
    fn test_coordinator_ignores_partial_trade_ticks_for_stage_extreme_after_24h_seed() {
        let storage = Storage::open_in_memory(Arc::new(DpapiCipher)).expect("storage");
        let mut coord = AnomalyRuntimeCoordinator::new();

        // Seed real 24h range for BTCUSDT & ETHUSDT
        let seed_batch = vec![
            TickerTick {
                symbol: "BTCUSDT".into(),
                last_price: 47_547.6,
                open_price: 47_000.0,
                high_price: 48_750.0,
                low_price: 46_045.30,
                quote_volume: 1_800_000_000.0,
                event_time_ms: 100_000,
            },
            TickerTick {
                symbol: "ETHUSDT".into(),
                last_price: 1_444.78,
                open_price: 1_450.0,
                high_price: 1_517.70,
                low_price: 1_422.95,
                quote_volume: 900_000_000.0,
                event_time_ms: 100_000,
            },
        ];
        assert!(coord.process_ticks(&storage, &seed_batch).is_empty());

        // Simulate trade/kline ticks in the middle of the 24h range
        for (i, (btc_p, eth_p)) in [
            (47_547.7, 1_444.61),
            (47_496.5, 1_444.70),
            (47_496.4, 1_444.78),
        ]
        .into_iter()
        .enumerate()
        {
            let ts = 101_000 + (i as i64) * 1_000;
            let btc_tick = crate::commands::trade_tick_to_ticker_update(
                &bcm_core::PublicTradeTick {
                    id: i as i64,
                    symbol: "BTCUSDT".into(),
                    price: btc_p,
                    qty: 0.05,
                    is_buyer_maker: false,
                    timestamp_ms: ts,
                },
                ts,
            )
            .unwrap();
            let eth_tick = crate::commands::trade_tick_to_ticker_update(
                &bcm_core::PublicTradeTick {
                    id: 100 + i as i64,
                    symbol: "ETHUSDT".into(),
                    price: eth_p,
                    qty: 0.5,
                    is_buyer_maker: true,
                    timestamp_ms: ts,
                },
                ts,
            )
            .unwrap();
            let out = coord.process_ticks(&storage, &[btc_tick, eth_tick]);
            assert!(
                !out.iter().any(|e| e.item.kind == AnomalyKind::StageExtreme),
                "Mid-range trade ticks must not trigger StageExtreme"
            );
        }
    }

    #[test]
    fn test_anomaly_coordinator_with_state_avoids_sqlite_reads_and_syncs_rule_updates() {
        let state = AppCoreState::new_in_memory().expect("state");
        let mut settings = state.get_settings_sync().expect("settings");
        settings.voice_phone_enabled = true;
        state.save_settings_sync(settings).expect("save settings");

        let mut cfg = state.get_anomaly_config_cached();
        cfg.extreme_funding_pct = 0.05;
        state.save_anomaly_config_sync(&cfg).expect("save cfg");

        state
            .upsert_price_alert_rule_sync(&PriceAlertRule {
                id: "rule-state-1".into(),
                symbol: "SOLUSDT".into(),
                condition: PriceCondition::CrossAbove,
                target_price: 250.0,
                note: "SOL突破".into(),
                phone_call_enabled: true,
                one_shot: true,
                enabled: true,
                triggered_at_ms: None,
                created_at_ms: 1_000,
            })
            .expect("upsert rule");

        let mut coord = AnomalyRuntimeCoordinator::new();
        let storage = state.active_storage();
        let reads_before = storage.read_ops_count();

        // 50 tick batches + 10 WS events + 300-symbol funding scan must perform ZERO SQLite reads
        for i in 0..50_i64 {
            let tick = TickerTick {
                symbol: "SOLUSDT".into(),
                last_price: 200.0 + (i as f64) * 0.01,
                open_price: 198.0,
                high_price: 205.0,
                low_price: 195.0,
                quote_volume: 1e8,
                event_time_ms: 10_000 + i * 1_000,
            };
            let _ = coord.process_ticks_with_state(&state, &[tick]);
        }

        let _ = coord.process_ws_event_with_state(
            &state,
            &AnomalyWsEvent::WhaleAggTrade(bcm_anomaly::AggTradeSample {
                symbol: "BTCUSDT".into(),
                price: 50_000.0,
                qty: 0.1,
                is_buyer_maker: false,
                timestamp_ms: 60_000,
            }),
        );

        let loaded_cfg = state.get_anomaly_config_cached();
        let voice_enabled = state
            .get_settings_sync()
            .map(|s| s.voice_phone_enabled)
            .unwrap_or(false);
        for i in 0..300 {
            let sym = format!("COIN{i}USDT");
            let _ = coord.process_funding_and_oi_with_cfg(
                &storage,
                &loaded_cfg,
                voice_enabled,
                &sym,
                10.0,
                0.01, // below 0.05 threshold -> no DB write either
                8,
                0.0,
                0.0,
                70_000,
            );
        }

        assert_eq!(
            storage.read_ops_count(),
            reads_before,
            "Hot-path tick, WS, and 300-symbol funding loops must perform 0 SQLite reads"
        );

        // Triggering one-shot rule must update both SQLite and cached rules so subsequent ticks don't re-fire
        let hit = coord.process_ticks_with_state(
            &state,
            &[TickerTick {
                symbol: "SOLUSDT".into(),
                last_price: 255.0,
                open_price: 198.0,
                high_price: 256.0,
                low_price: 195.0,
                quote_volume: 1.2e8,
                event_time_ms: 80_000,
            }],
        );
        let price_hit = hit
            .iter()
            .find(|e| e.item.kind == AnomalyKind::PriceTargetHit)
            .expect("PriceTargetHit must fire");
        assert!(price_hit.item.phone_triggered);
        assert!(!state.list_price_alert_rules_cached()[0].enabled);

        let repeat = coord.process_ticks_with_state(
            &state,
            &[TickerTick {
                symbol: "SOLUSDT".into(),
                last_price: 256.0,
                open_price: 198.0,
                high_price: 256.0,
                low_price: 195.0,
                quote_volume: 1.2e8,
                event_time_ms: 81_000,
            }],
        );
        assert!(
            repeat.iter().all(|e| e.item.kind != AnomalyKind::PriceTargetHit),
            "Triggered one-shot rule must stay disabled in cache without re-reading SQLite"
        );
    }

    #[test]
    fn test_anomaly_coordinator_seeds_funding_state_from_storage_across_restarts() {
        let storage = Storage::open_in_memory(Arc::new(DpapiCipher)).expect("storage");
        let mut first_coord = AnomalyRuntimeCoordinator::new();

        let emitted = first_coord.process_funding_and_oi(
            &storage,
            "NATGASUSDT",
            3.415,
            -0.5000,
            4,
            0.0,
            0.0,
            1_000_000,
        );
        assert_eq!(emitted.len(), 1);

        let mut restarted_coord = AnomalyRuntimeCoordinator::new();
        restarted_coord.seed_from_storage(&storage, 1_045_000);
        let duplicate = restarted_coord.process_funding_and_oi(
            &storage,
            "NATGASUSDT",
            3.415,
            -0.5000,
            4,
            0.0,
            0.0,
            1_045_000,
        );
        assert!(
            duplicate.is_empty(),
            "Restarted coordinator seeded from storage must not re-emit identical ExtremeFunding"
        );
    }

    #[test]
    fn test_paused_price_alert_rule_silences_ticks_and_preserves_note_on_resume() {
        let state = AppCoreState::new_in_memory().expect("state");
        let mut rule = PriceAlertRule {
            id: "rule-pause-1".into(),
            symbol: "ETHUSDT".into(),
            condition: PriceCondition::CrossBelow,
            target_price: 1_350.25,
            note: "AI用户测试".into(),
            phone_call_enabled: true,
            one_shot: true,
            enabled: false, // paused before hitting target
            triggered_at_ms: None,
            created_at_ms: 1_000,
        };
        let saved = state
            .upsert_price_alert_rule_sync(&rule)
            .expect("save paused rule");
        assert_eq!(saved[0].note, "AI用户测试");
        assert!(!saved[0].enabled);

        let mut coord = AnomalyRuntimeCoordinator::new();
        let paused_hits = coord.process_ticks_with_state(
            &state,
            &[TickerTick {
                symbol: "ETHUSDT".into(),
                last_price: 1_340.0,
                open_price: 1_400.0,
                high_price: 1_410.0,
                low_price: 1_330.0,
                quote_volume: 1e8,
                event_time_ms: 10_000,
            }],
        );
        assert!(
            paused_hits
                .iter()
                .all(|e| e.item.kind != AnomalyKind::PriceTargetHit),
            "Paused rule must not emit PriceTargetHit"
        );

        // Resume rule while preserving tactical note
        rule.enabled = true;
        rule.created_at_ms = 20_000;
        let resumed = state
            .upsert_price_alert_rule_sync(&rule)
            .expect("resume rule");
        assert_eq!(resumed[0].note, "AI用户测试");
        assert!(resumed[0].enabled);

        let resumed_hits = coord.process_ticks_with_state(
            &state,
            &[TickerTick {
                symbol: "ETHUSDT".into(),
                last_price: 1_340.0,
                open_price: 1_400.0,
                high_price: 1_410.0,
                low_price: 1_330.0,
                quote_volume: 1e8,
                event_time_ms: 21_000,
            }],
        );
        let hit = resumed_hits
            .iter()
            .find(|e| e.item.kind == AnomalyKind::PriceTargetHit)
            .expect("Resumed rule must emit PriceTargetHit");
        assert!(
            hit.item.detail.contains("AI用户测试"),
            "Emitted alert detail must include preserved tactical note"
        );
    }

    #[test]
    fn test_recent_liquidations_retains_full_1h_window_beyond_200_events() {
        let mut liqs = VecDeque::new();
        let now_ms = 10_000_000_i64;
        // Expired >1h entry must be evicted
        push_recent_liquidation(
            &mut liqs,
            LiquidationOrderTick {
                symbol: "OLDUSDT".into(),
                side: "SELL".into(),
                price: 10.0,
                qty: 100.0,
                notional_usdt: 1_000.0,
                timestamp_ms: now_ms - 3_700_000,
            },
            now_ms,
        );
        // Push 320 valid events inside the 1h window (previously truncated at 200)
        for i in 0..320_i64 {
            push_recent_liquidation(
                &mut liqs,
                LiquidationOrderTick {
                    symbol: if i == 0 { "BTCUSDT".into() } else { "ALTUSDT".into() },
                    side: "SELL".into(),
                    price: 50_000.0,
                    qty: 1.0,
                    notional_usdt: 50_000.0,
                    timestamp_ms: now_ms - 3_500_000 + i * 1_000,
                },
                now_ms,
            );
        }
        assert_eq!(liqs.len(), 320);
        assert!(!liqs.iter().any(|l| l.symbol == "OLDUSDT"));
        assert!(
            liqs.iter().any(|l| l.symbol == "BTCUSDT"),
            "BTCUSDT liquidation from 58m ago inside 1H window must not be evicted at 200"
        );
    }

    #[test]
    fn test_normalized_zero_timestamp_liquidation_reaches_elf_engine() {
        let storage = Storage::open_in_memory(Arc::new(DpapiCipher)).expect("storage");
        let mut coord = AnomalyRuntimeCoordinator::new();
        let mut liqs = VecDeque::new();
        let now_ms = 1_796_454_000_000_i64;
        let raw_ev = AnomalyWsEvent::Liquidation(LiquidationOrderTick {
            symbol: "BTCUSDT".into(),
            side: "SELL".into(),
            price: 90_000.0,
            qty: 3.0,
            notional_usdt: 270_000.0,
            timestamp_ms: 0,
        });

        let (maybe_liq, effective_ev) =
            normalize_ws_event_and_record(Some(&mut liqs), raw_ev, now_ms);
        assert_eq!(maybe_liq.expect("liq").timestamp_ms, now_ms);

        let em = coord
            .process_ws_event(&storage, &effective_ev)
            .expect("normalized zero-timestamp large liquidation must reach ELF engine");
        assert_eq!(em.item.timestamp_ms, now_ms);
        let stored = storage.list_elf_anomalies(10).expect("stored");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].timestamp_ms, now_ms);
    }

    #[test]
    fn test_mark_price_alert_rules_triggered_sync_updates_cache_even_on_storage_error() {
        use bcm_anomaly::{PriceAlertRule, PriceCondition};
        use rusqlite::Connection;

        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("alert_db_err.sqlite3");
        let state = AppCoreState::open_at(&db_path).expect("open state");
        state
            .upsert_price_alert_rule_sync(&PriceAlertRule {
                id: "oneshot-btc".into(),
                symbol: "BTCUSDT".into(),
                condition: PriceCondition::CrossAbove,
                target_price: 90_000.0,
                note: "一次性".into(),
                phone_call_enabled: false,
                one_shot: true,
                enabled: true,
                triggered_at_ms: None,
                created_at_ms: 1_000,
            })
            .expect("seed rule");

        // Simulate write-side DB failure on price_alert_rules UPDATE
        let raw_conn = Connection::open(&db_path).expect("raw sqlite");
        raw_conn
            .execute_batch(
                "CREATE TRIGGER fail_rule_update BEFORE UPDATE ON price_alert_rules BEGIN SELECT RAISE(ABORT, 'disk write simulated error'); END;",
            )
            .expect("create trigger");

        let mut coord = AnomalyRuntimeCoordinator::new();
        let tick1 = TickerTick {
            symbol: "BTCUSDT".into(),
            last_price: 90_500.0,
            open_price: 89_000.0,
            high_price: 90_600.0,
            low_price: 88_800.0,
            quote_volume: 1_000_000.0,
            event_time_ms: 2_000,
        };
        let em1 = coord.process_ticks_with_state(&state, &[tick1]);
        assert!(
            em1.iter().any(|e| e.triggered_rule_id.as_deref() == Some("oneshot-btc")),
            "first tick should trigger rule"
        );

        let tick2 = TickerTick {
            symbol: "BTCUSDT".into(),
            last_price: 91_000.0,
            open_price: 89_000.0,
            high_price: 91_100.0,
            low_price: 88_800.0,
            quote_volume: 1_000_000.0,
            event_time_ms: 3_000,
        };
        let em2 = coord.process_ticks_with_state(&state, &[tick2]);
        assert!(
            !em2.iter().any(|e| e.triggered_rule_id.as_deref() == Some("oneshot-btc")),
            "even when DB persistence fails, in-memory cache must disable one-shot rule to prevent repeat alert storm"
        );
    }

    #[tokio::test]
    async fn test_async_persist_writer_drains_batches_nonblocking_and_updates_rules() {
        use bcm_anomaly::{PriceAlertRule, PriceCondition};

        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("async_persist.sqlite3");
        let state = Arc::new(AppCoreState::open_at(&db_path).expect("open state"));
        state
            .upsert_price_alert_rule_sync(&PriceAlertRule {
                id: "oneshot-async".into(),
                symbol: "BTCUSDT".into(),
                condition: PriceCondition::CrossAbove,
                target_price: 90_000.0,
                note: "异步落盘".into(),
                phone_call_enabled: false,
                one_shot: true,
                enabled: true,
                triggered_at_ms: None,
                created_at_ms: 1_000,
            })
            .expect("seed rule");

        let (persist_tx, persist_rx) =
            mpsc::channel::<PersistAnomalyBatch>(ANOMALY_PERSIST_QUEUE_CAP);
        let writer_handle =
            tokio::spawn(run_anomaly_persist_writer(state.clone(), persist_rx));

        let mut coord = AnomalyRuntimeCoordinator::new();
        let cfg = state.get_anomaly_config_cached();
        let mut rules = state.list_price_alert_rules_cached();
        let batch = vec![TickerTick {
            symbol: "BTCUSDT".into(),
            last_price: 90_500.0,
            open_price: 89_000.0,
            high_price: 90_600.0,
            low_price: 88_800.0,
            quote_volume: 1_000_000.0,
            event_time_ms: 5_000,
        }];
        let (emissions, triggered_updates) =
            coord.compute_ticks_with_cfg(&cfg, &mut rules, false, &batch);
        assert!(!emissions.is_empty());
        assert_eq!(triggered_updates.len(), 1);

        enqueue_anomaly_persist(&state, &persist_tx, &emissions, triggered_updates);
        // Immediately after non-blocking enqueue, in-memory rule cache must already be disabled
        let mem_rules = state.list_price_alert_rules_cached();
        assert!(!mem_rules[0].enabled);
        assert_eq!(mem_rules[0].triggered_at_ms, Some(5_000));

        // Drop sender and await writer completion to ensure full drain
        drop(persist_tx);
        writer_handle.await.expect("writer join");

        let stored_items = state
            .active_storage()
            .list_elf_anomalies(10)
            .expect("list elf anomalies");
        assert_eq!(stored_items.len(), emissions.len());
        let db_rules = state
            .active_storage()
            .list_price_alert_rules()
            .expect("list db rules");
        assert!(!db_rules[0].enabled);
        assert_eq!(db_rules[0].triggered_at_ms, Some(5_000));
    }

    #[test]
    fn test_derivatives_poll_wait_duration_does_not_stack_base_45s_with_backoff() {
        assert_eq!(
            derivatives_poll_wait_duration(Duration::ZERO),
            Duration::from_secs(45)
        );
        assert_eq!(
            derivatives_poll_wait_duration(Duration::from_secs(90)),
            Duration::from_secs(90)
        );
    }

    #[test]
    fn test_issue_548_mark_price_alert_rules_triggered_sync_does_not_hold_cache_lock_during_sqlite_io() {
        use bcm_anomaly::{PriceAlertRule, PriceCondition};

        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("lock_order.sqlite3");
        let state = Arc::new(AppCoreState::open_at(&db_path).expect("open state"));
        state
            .upsert_price_alert_rule_sync(&PriceAlertRule {
                id: "rule-lock-1".into(),
                symbol: "BTCUSDT".into(),
                condition: PriceCondition::CrossAbove,
                target_price: 90_000.0,
                note: "锁测试".into(),
                phone_call_enabled: false,
                one_shot: true,
                enabled: true,
                triggered_at_ms: None,
                created_at_ms: 1_000,
            })
            .expect("seed rule");

        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let db_path_hold = db_path.clone();
        let holder = std::thread::spawn(move || {
            let raw_conn = rusqlite::Connection::open(&db_path_hold).expect("open raw sqlite");
            raw_conn
                .execute_batch("BEGIN IMMEDIATE;")
                .expect("acquire sqlite write lock");
            locked_tx.send(()).expect("signal locked");
            std::thread::sleep(std::time::Duration::from_millis(160));
            let _ = raw_conn.execute_batch("ROLLBACK;");
        });
        locked_rx.recv().expect("wait for sqlite lock");

        let st_call = Arc::clone(&state);
        let updater = std::thread::spawn(move || {
            st_call.mark_price_alert_rules_triggered_sync(&[("rule-lock-1".into(), true, 9_999)])
        });

        // Give `updater` enough time to reach SQLite lock wait.
        std::thread::sleep(std::time::Duration::from_millis(35));
        assert!(
            state.price_alert_rules_cache.try_read().is_ok(),
            "price_alert_rules_cache write lock must NOT be held across SQLite I/O"
        );

        holder.join().expect("holder join");
        updater
            .join()
            .expect("updater join")
            .expect("mark triggered sync");
    }

    #[test]
    fn test_issue_548_upsert_price_alert_rule_sync_preserves_in_memory_triggered_oneshot_and_nonblocking() {
        use bcm_anomaly::{PriceAlertRule, PriceCondition};

        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("upsert_preserve.sqlite3");
        let state = Arc::new(AppCoreState::open_at(&db_path).expect("open state"));
        state
            .upsert_price_alert_rule_sync(&PriceAlertRule {
                id: "oneshot-r".into(),
                symbol: "BTCUSDT".into(),
                condition: PriceCondition::CrossAbove,
                target_price: 90_000.0,
                note: "一次性".into(),
                phone_call_enabled: false,
                one_shot: true,
                enabled: true,
                triggered_at_ms: None,
                created_at_ms: 1_000,
            })
            .expect("seed oneshot rule");

        // Simulate fast-path memory disable before async DB persist finishes
        state.mark_price_alert_rules_triggered_in_memory(&[("oneshot-r".into(), true, 2_000)]);

        // Upserting another rule must NOT clobber `oneshot-r`'s in-memory disabled state from stale DB
        let updated_list = state
            .upsert_price_alert_rule_sync(&PriceAlertRule {
                id: "other-r".into(),
                symbol: "ETHUSDT".into(),
                condition: PriceCondition::CrossBelow,
                target_price: 3_000.0,
                note: "另一条".into(),
                phone_call_enabled: false,
                one_shot: true,
                enabled: true,
                triggered_at_ms: None,
                created_at_ms: 2_000,
            })
            .expect("upsert other rule");
        let oneshot = updated_list
            .iter()
            .find(|r| r.id == "oneshot-r")
            .expect("oneshot-r present");
        assert!(
            !oneshot.enabled && oneshot.triggered_at_ms == Some(2_000),
            "upsert of another rule must preserve in-memory disabled one-shot state"
        );
    }

    #[tokio::test]
    async fn test_issue_636_anomaly_worker_bounded_spill_large_liq_throttle_and_batch_coalescing() {
        use bcm_anomaly::LiquidationOrderTick;

        // 1) Large liquidation ticks cannot bypass throttling unthrottled on every 1ms tick
        let mut throttler =
            LiqTickThrottler::new(Duration::from_millis(150), Duration::from_millis(50));
        let t0 = Instant::now();
        let make_tick = |sym: &str, notional: f64| LiquidationOrderTick {
            symbol: sym.into(),
            side: "SELL".into(),
            price: 100.0,
            qty: notional / 100.0,
            notional_usdt: notional,
            timestamp_ms: 1_700_000_000_000,
        };
        assert!(throttler
            .on_tick(t0, make_tick("BTCUSDT", 500_000.0), true)
            .is_some());
        // 5ms later: even a large liquidation must be throttled, not spammed to WebView
        assert!(throttler
            .on_tick(t0 + Duration::from_millis(5), make_tick("ETHUSDT", 900_000.0), true)
            .is_none());
        // Small tick at 10ms must NOT overwrite the pending $900k large liquidation
        assert!(throttler
            .on_tick(t0 + Duration::from_millis(10), make_tick("DOGEUSDT", 10_000.0), false)
            .is_none());
        let flushed = throttler
            .flush_due(t0 + Duration::from_millis(55))
            .expect("pending large tick flushes at large_interval");
        assert_eq!(flushed.symbol, "ETHUSDT");

        // 2) Batch host alert coalescing preserves popup alerts and coalesces excess MarketAnomaly alerts
        let make_em = |id: &str, sym: &str, kind: AnomalyKind, phone: bool| AnomalyEmission {
            item: ElfAnomalyItem {
                id: id.into(),
                symbol: sym.into(),
                kind,
                is_bullish: false,
                headline: id.into(),
                detail: "detail".into(),
                price: 100.0,
                delta_pct: Some(5.0),
                notional_usdt: Some(100_000.0),
                phone_triggered: phone,
                timestamp_ms: 1_700_000_000_000,
            },
            triggered_rule_id: None,
            alert: AlertEvent {
                id: id.into(),
                category: AlertCategory::MarketAnomaly,
                severity: AlertSeverity::Important,
                cooldown_key: id.into(),
                title: id.into(),
                summary: "detail".into(),
                symbol: Some(sym.into()),
                timestamp_ms: 1_700_000_000_000,
            },
        };
        let mut batch = vec![make_em("prule-1", "BTCUSDT", AnomalyKind::PriceTargetHit, true)];
        for i in 0..10 {
            batch.push(make_em(
                &format!("dump-{i}"),
                &format!("COIN{i}USDT"),
                AnomalyKind::RapidDump,
                false,
            ));
        }
        let host_alerts = coalesce_host_alerts_batch(&batch);
        assert_eq!(
            host_alerts.len(),
            4,
            "1 popup + 2 individual + 1 coalesced summary = 4 host alerts instead of 11"
        );
        assert!(host_alerts[0].1 && host_alerts[0].0.id == "prule-1");
        assert!(host_alerts[3].0.title.contains("批量异动汇总"));

        // 3) Bounded spill persists items when persist_tx is full, and counts drops when spill is saturated
        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory state"));
        let (persist_tx, _persist_rx) = mpsc::channel::<PersistAnomalyBatch>(1);
        let em1 = make_em("fill-1", "BTCUSDT", AnomalyKind::RapidPump, false);
        let em2 = make_em("spill-1", "ETHUSDT", AnomalyKind::RapidDump, false);
        enqueue_anomaly_persist(&state, &persist_tx, &[em1], Vec::new());
        // Channel is now full; next enqueue must spill both item + triggered_updates via bounded spill
        enqueue_anomaly_persist(
            &state,
            &persist_tx,
            &[em2],
            vec![("rule-missing".into(), true, 1_700_000_000_000)],
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut found_spill = false;
        while Instant::now() < deadline {
            let stored = state.active_storage().list_elf_anomalies(20).expect("list elf");
            if stored.iter().any(|x| x.id == "spill-1") {
                found_spill = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(found_spill, "spilled ElfAnomalyItem must be persisted instead of silently dropped");

        // Saturate all 4 spill permits and verify drop counter increments cleanly
        let mut held_permits = Vec::new();
        while let Ok(p) = state.anomaly_persist_spill_sem.clone().try_acquire_owned() {
            held_permits.push(p);
        }
        let em3 = make_em("drop-1", "SOLUSDT", AnomalyKind::RapidDump, false);
        enqueue_anomaly_persist(&state, &persist_tx, &[em3], Vec::new());
        assert_eq!(
            state
                .anomaly_persist_dropped_count
                .load(std::sync::atomic::Ordering::Relaxed),
            1
        );
        drop(held_permits);
    }

    #[test]
    fn test_issue_660_watched_trader_held_non_priority_symbol_triggers_enriched_anomaly() {
        let mut coord = AnomalyRuntimeCoordinator::new();
        let cfg = AnomalyRuleConfig {
            rapid_move_1m_pct: 1.5,
            ..AnomalyRuleConfig::default()
        };
        let mut trader_syms = HashSet::new();
        trader_syms.insert("CLUSDT".to_string());

        let t1 = TickerTick {
            symbol: "CLUSDT".into(),
            last_price: 80.0,
            open_price: 80.0,
            high_price: 80.5,
            low_price: 79.5,
            quote_volume: 50_000_000.0,
            event_time_ms: 1_700_000_000_000,
        };
        let t2 = TickerTick {
            symbol: "CLUSDT".into(),
            last_price: 78.0,
            open_price: 80.0,
            high_price: 80.5,
            low_price: 77.8,
            quote_volume: 55_000_000.0,
            event_time_ms: 1_700_000_030_000,
        };
        let (em1, _) =
            coord.compute_ticks_with_cfg_and_symbols(&cfg, &mut [], false, &[t1], &trader_syms);
        assert!(em1.is_empty());
        let (mut em2, _) =
            coord.compute_ticks_with_cfg_and_symbols(&cfg, &mut [], false, &[t2], &trader_syms);
        assert!(
            !em2.is_empty(),
            "non-priority symbol CLUSDT held by watched trader must trigger anomaly"
        );

        let mut holdings = HashMap::new();
        holdings.insert(
            "CLUSDT".to_string(),
            vec![WatchedHoldingBrief {
                nickname: "鎏渊".into(),
                side: PositionSideLabel::Long,
                qty: 20_000.0,
                entry_price: 83.48,
                unrealized_pnl: -111_590.0,
                phone_call_enabled: true,
            }],
        );
        let flags_muted = enrich_emissions_with_watched_holdings(&mut em2.clone(), &holdings, false);
        assert!(flags_muted.iter().all(|&f| f));
        let mut em2_muted = em2.clone();
        enrich_emissions_with_watched_holdings(&mut em2_muted, &holdings, false);
        assert_eq!(em2_muted[0].alert.severity, AlertSeverity::Important);

        let flags = enrich_emissions_with_watched_holdings(&mut em2, &holdings, true);
        assert!(flags.iter().all(|&f| f));
        assert!(em2[0].alert.title.contains("[跟单持仓异动 · 鎏渊]"));
        assert!(em2[0].alert.summary.contains("关联持仓：鎏渊(多"));
        assert_eq!(em2[0].alert.severity, AlertSeverity::CriticalPhone);
        assert!(
            should_route_to_host_alert(&em2[0].item),
            "RapidDump on held symbol must route to host alert"
        );

        // Low-severity WhaleTrade on a held symbol must NOT trigger host popup / Feishu alarm
        let whale_em = coord
            .compute_ws_event_with_cfg(
                &cfg,
                true,
                &AnomalyWsEvent::WhaleAggTrade(bcm_anomaly::AggTradeSample {
                    symbol: "CLUSDT".into(),
                    price: 78.0,
                    qty: 10_000.0,
                    is_buyer_maker: false,
                    timestamp_ms: 1_700_000_035_000,
                }),
            )
            .expect("whale trade");
        assert!(!should_route_to_host_alert(&whale_em.item));
    }
}
