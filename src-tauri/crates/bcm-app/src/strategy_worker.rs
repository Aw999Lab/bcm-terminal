use crate::commands::AppCoreState;
use bcm_binance::FuturesMarketClient;
use bcm_core::{KlineBar, SymbolTradeSpec};
use bcm_strategy::{
    chain_address_key, compute_partial_2r_split, evaluate_signal_at_with_mode,
    evaluate_with_ai_full_context_with_proxy, fetch_okx_swap_funding_rate_pct,
    fetch_token_prices_usd_with_report_and_proxy, fetch_token_prices_usd_with_report_proxy,
    rank_futures_opportunities, scan_golden_dogs_with_report_and_proxy,
    scan_golden_dogs_with_report_proxy, AiDecision, AutoPosition, ExecutionMode,
    MarketMicrostructureContext, MtmPriceFetchResult, SignalAction, StrategyConfig, StrategyPreset,
    TestnetExecutor, TestnetOrderError, TestnetOrderReceipt, TestnetOrderRequest,
};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};


fn build_microstructure_context_from_raw(
    raw: &bcm_binance::StrategyMicrostructureRaw,
    okx_funding_rate_pct: Option<f64>,
) -> MarketMicrostructureContext {
    MarketMicrostructureContext {
        funding_rate_pct: raw.funding_rate_pct,
        basis_pct: raw.basis_pct,
        current_oi_usdt: raw.current_oi_usdt,
        oi_change_1h_pct: raw.oi_change_1h_pct,
        oi_change_4h_pct: raw.oi_change_4h_pct,
        top_trader_long_pct: raw.top_trader_long_pct,
        top_trader_ls_ratio: raw.top_trader_ls_ratio,
        taker_bs_ratio: raw.taker_bs_ratio,
        okx_funding_rate_pct,
    }
}

pub fn spawn_strategy_worker(app: AppHandle, state: Arc<AppCoreState>) {
    let app_worker = app.clone();
    let state_worker = state.clone();
    crate::spawn_supervised_worker(
        "strategy-worker",
        Some(app),
        state,
        move || {
            let app_inner = app_worker.clone();
            let state_inner = state_worker.clone();
            async move {
                tokio::select! {
                    _ = state_inner.shutdown.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                }

                let mut ticker = tokio::time::interval(Duration::from_secs(30));
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

                loop {
                    tokio::select! {
                        _ = state_inner.shutdown.cancelled() => break,
                        _ = ticker.tick() => {
                            run_strategy_cycle(&app_inner, &state_inner).await;
                        }
                    }
                }
            }
        },
    );
}

pub fn spawn_meme_radar_worker(app: AppHandle, state: Arc<AppCoreState>) {
    let app_worker = app.clone();
    let state_worker = state.clone();
    crate::spawn_supervised_worker(
        "meme-radar-worker",
        Some(app),
        state,
        move || {
            let app_inner = app_worker.clone();
            let state_inner = state_worker.clone();
            async move {
                tokio::select! {
                    _ = state_inner.shutdown.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_secs(7)) => {}
                }

                let mut ticker = tokio::time::interval(Duration::from_secs(30));
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

                loop {
                    tokio::select! {
                        _ = state_inner.shutdown.cancelled() => break,
                        _ = ticker.tick() => {
                            if let Some(backoff) = run_meme_radar_cycle(&app_inner, &state_inner).await {
                                tokio::select! {
                                    _ = state_inner.shutdown.cancelled() => break,
                                    _ = tokio::time::sleep(backoff) => {}
                                }
                                ticker.reset();
                            }
                        }
                    }
                }
            }
        },
    );
}

async fn emit_strategy_state_if_present(app: Option<&AppHandle>, state: &Arc<AppCoreState>) {
    if let Some(handle) = app {
        let snapshot = state.get_strategy_dashboard_state().await;
        let _ = handle.emit("strategy-state-updated", &snapshot);
    }
}

async fn persist_strategy_state_with_log(
    state: &Arc<AppCoreState>,
    sym: &str,
    err_prefix: &str,
) {
    if let Err(err) = state.persist_strategy_state().await {
        eprintln!("[bcm-app] strategy_worker failed to persist state ({sym}): {err}");
        bcm_storage::log_event(
            bcm_storage::LogLevel::Error,
            "strategy_worker",
            &format!("failed to persist state ({sym}): {err}"),
        );
        state
            .append_strategy_log("ERROR", sym, format!("{err_prefix}: {err}"))
            .await;
    }
}

async fn retry_pending_testnet_closes_with_exec(
    state: &Arc<AppCoreState>,
    exec: &TestnetExecutor,
    api_key: &str,
    api_secret: &str,
    untracked_tn_syms: &mut HashSet<String>,
    expected_epoch: Option<u64>,
) -> bool {
    let pending_closes = state
        .paper_portfolio
        .read()
        .await
        .pending_testnet_closes
        .clone();
    if pending_closes.is_empty() {
        return false;
    }
    let specs = state.get_futures_specs_snapshot().await;
    match exec
        .close_symbols_detailed(api_key, api_secret, &pending_closes, &specs)
        .await
    {
        Ok(actions) => {
            for act in actions {
                state.append_strategy_log("INFO", "TESTNET", act).await;
            }
            if !epoch_stale(state, expected_epoch) {
                let _op_guard = state.strategy_op_lock.lock().await;
                if !epoch_stale(state, expected_epoch) {
                    let mut paper = state.paper_portfolio.write().await;
                    paper.remove_pending_testnet_closes(&pending_closes);
                    untracked_tn_syms.retain(|s| {
                        !pending_closes
                            .iter()
                            .any(|c| c.eq_ignore_ascii_case(s))
                    });
                    return true;
                }
            }
            false
        }
        Err(err) => {
            if is_testnet_rate_limit_msg(&err.message) {
                state
                    .strategy_testnet_rate_limited
                    .store(true, Ordering::SeqCst);
            }
            for act in err.actions {
                state.append_strategy_log("INFO", "TESTNET", act).await;
            }
            state
                .append_strategy_log(
                    "ERROR",
                    "TESTNET",
                    format!("重试 Testnet 待平仓队列失败: {}", err.message),
                )
                .await;
            if !err.failed_symbols.is_empty() && !epoch_stale(state, expected_epoch) {
                let failed_set: HashSet<String> = err
                    .failed_symbols
                    .iter()
                    .map(|s| s.trim().to_ascii_uppercase())
                    .collect();
                let succeeded: Vec<String> = pending_closes
                    .iter()
                    .filter(|s| !failed_set.contains(&s.trim().to_ascii_uppercase()))
                    .cloned()
                    .collect();
                if !succeeded.is_empty() {
                    let _op_guard = state.strategy_op_lock.lock().await;
                    if !epoch_stale(state, expected_epoch) {
                        let mut paper = state.paper_portfolio.write().await;
                        let removed = paper.remove_pending_testnet_closes(&succeeded);
                        untracked_tn_syms.retain(|s| {
                            !succeeded.iter().any(|c| c.eq_ignore_ascii_case(s))
                        });
                        return removed;
                    }
                }
            }
            false
        }
    }
}

async fn retry_pending_testnet_tp_cancels_with_exec(
    state: &Arc<AppCoreState>,
    exec: &TestnetExecutor,
    api_key: &str,
    api_secret: &str,
    expected_epoch: Option<u64>,
) -> bool {
    let pending = state
        .paper_portfolio
        .read()
        .await
        .pending_testnet_tp_cancels
        .clone();
    if pending.is_empty() {
        return false;
    }
    let mut resolved = Vec::new();
    for sym in &pending {
        if epoch_stale(state, expected_epoch) {
            break;
        }
        match exec.cancel_take_profit_orders(api_key, api_secret, sym).await {
            Ok(cancelled) => {
                resolved.push(sym.clone());
                if cancelled > 0 {
                    state
                        .append_strategy_log(
                            "INFO",
                            sym,
                            format!(
                                "重试撤销 Testnet {cancelled} 笔遗留旧止盈单 (TAKE_PROFIT_MARKET) 成功"
                            ),
                        )
                        .await;
                }
            }
            Err(err) => {
                state
                    .append_strategy_log(
                        "WARN",
                        sym,
                        format!("重试撤销 Testnet 遗留止盈单失败: {err}"),
                    )
                    .await;
            }
        }
    }
    if !resolved.is_empty() && !epoch_stale(state, expected_epoch) {
        let _op_guard = state.strategy_op_lock.lock().await;
        if !epoch_stale(state, expected_epoch) {
            let mut paper = state.paper_portfolio.write().await;
            return paper.remove_pending_testnet_tp_cancels(&resolved);
        }
    }
    false
}

async fn run_strategy_cycle(app: &AppHandle, state: &Arc<AppCoreState>) {
    run_strategy_cycle_inner(Some(app), state).await;
}

const AI_FALLBACK_LOG_COOLDOWN: Duration = Duration::from_secs(300);

fn should_log_ai_fallback_warn(state: &AppCoreState, reason: &str) -> bool {
    let epoch = state.strategy_epoch.load(Ordering::SeqCst);
    let Ok(mut guard) = state.last_ai_fallback_warn.lock() else {
        return true;
    };
    if let Some((prev_epoch, prev_reason, prev_at)) = guard.as_ref() {
        if *prev_epoch == epoch
            && prev_reason == reason
            && prev_at.elapsed() < AI_FALLBACK_LOG_COOLDOWN
        {
            return false;
        }
    }
    *guard = Some((epoch, reason.to_string(), std::time::Instant::now()));
    true
}

fn is_testnet_rate_limit_msg(msg: &str) -> bool {
    msg.contains("HTTP 418") || msg.contains("HTTP 429")
}

const STRATEGY_FETCH_TIMEOUT: Duration = Duration::from_secs(15);

async fn run_until_strategy_epoch_change<F, T>(
    state: &Arc<AppCoreState>,
    expected_epoch: Option<u64>,
    fut: F,
) -> Option<T>
where
    F: std::future::Future<Output = T>,
{
    let Some(exp) = expected_epoch else {
        return Some(fut.await);
    };
    let notified = state.strategy_epoch_notify.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if state.strategy_epoch.load(Ordering::SeqCst) != exp || state.shutdown.is_cancelled() {
        return None;
    }
    tokio::select! {
        _ = state.shutdown.cancelled() => None,
        _ = &mut notified => None,
        res = fut => {
            if state.strategy_epoch.load(Ordering::SeqCst) != exp {
                None
            } else {
                Some(res)
            }
        }
    }
}

pub(crate) async fn run_strategy_cycle_inner(app: Option<&AppHandle>, state: &Arc<AppCoreState>) {
    let _cycle_guard = state.strategy_cycle_lock.lock().await;
    state
        .strategy_testnet_rate_limited
        .store(false, Ordering::SeqCst);
    let start_epoch = state.strategy_epoch.load(Ordering::SeqCst);
    let cfg = state.strategy_config.read().await.clone();
    if !cfg.auto_enabled {
        return;
    }
    let kill_active = state.paper_portfolio.read().await.kill_switch_triggered;
    if kill_active {
        {
            let mut cfg_w = state.strategy_config.write().await;
            cfg_w.auto_enabled = false;
        }
        state
            .append_strategy_log(
                "WARN",
                "SYSTEM",
                "Kill Switch 已激活，自动托管已停止；请先重置模拟盘状态再重启".into(),
            )
            .await;
        if let Err(err) = state.persist_strategy_state().await {
            eprintln!("[bcm-app] strategy_worker failed to persist kill-switch state: {err}");
            bcm_storage::log_event(
                bcm_storage::LogLevel::Error,
                "strategy_worker",
                &format!("failed to persist kill-switch state: {err}"),
            );
            state
                .append_strategy_log(
                    "ERROR",
                    "SYSTEM",
                    format!("策略 Kill Switch 状态落盘失败: {err}"),
                )
                .await;
        }
        emit_strategy_state_if_present(app, state).await;
        return;
    }

    let need_ai_key = cfg.ai_filter.enabled;
    let need_tn_creds = cfg.mode == ExecutionMode::BinanceTestnet && !state.is_sandbox();
    let (ai_key_res, tn_key_res, tn_sec_res) = if need_ai_key || need_tn_creds {
        let storage_for_secrets = state.active_storage();
        tokio::task::spawn_blocking(move || {
            let ai_res = if need_ai_key {
                storage_for_secrets
                    .get_secret("ai_filter_api_key")
                    .map_err(|e| e.to_string())
            } else {
                Ok(None)
            };
            let (tn_k_res, tn_s_res) = if need_tn_creds {
                (
                    storage_for_secrets
                        .get_secret("binance_testnet_api_key")
                        .map_err(|e| e.to_string()),
                    storage_for_secrets
                        .get_secret("binance_testnet_api_secret")
                        .map_err(|e| e.to_string()),
                )
            } else {
                (Ok(None), Ok(None))
            };
            (ai_res, tn_k_res, tn_s_res)
        })
        .await
        .map_err(|e| format!("读取策略密钥任务异常: {e}"))
        .unwrap_or_else(|e| (Err(e.clone()), Err(e.clone()), Err(e)))
    } else {
        (Ok(None), Ok(None), Ok(None))
    };
    let mut changed = false;
    let ai_key = match ai_key_res {
        Ok(v) => v,
        Err(err) => {
            eprintln!("[bcm-app] strategy_worker failed to decrypt ai_filter_api_key: {err}");
            bcm_storage::log_event(
                bcm_storage::LogLevel::Error,
                "strategy_worker",
                &format!("failed to decrypt ai_filter_api_key: {err}"),
            );
            if cfg.ai_filter.enabled {
                state
                    .append_strategy_log(
                        "WARN",
                        "SYSTEM",
                        format!("AI 过滤密钥无法解密，已降级跳过 AI 过滤（请重新保存）: {err}"),
                    )
                    .await;
                changed = true;
            }
            None
        }
    };

    let cycle_futures_client = state.futures_client().await;
    if run_until_strategy_epoch_change(
        state,
        Some(start_epoch),
        cycle_futures_client.ensure_server_time_synced(),
    )
    .await
    .is_none()
    {
        return;
    }
    let now_ms = cycle_futures_client.server_now_ms();

    let mut untracked_tn_syms = HashSet::new();
    let mut untracked_tn_exposures: Vec<bcm_strategy::OpenExposureSnapshot> = Vec::new();
    let tn_creds: Option<(zeroize::Zeroizing<String>, zeroize::Zeroizing<String>)> =
        if cfg.mode == ExecutionMode::BinanceTestnet && !state.is_sandbox() {
            let (tn_key, tn_sec) = match (tn_key_res, tn_sec_res) {
                (Ok(k), Ok(s)) => (k, s),
                (Err(err), _) | (_, Err(err)) => {
                    eprintln!("[bcm-app] strategy_worker failed to decrypt Testnet secrets: {err}");
                    bcm_storage::log_event(
                        bcm_storage::LogLevel::Error,
                        "strategy_worker",
                        &format!("failed to decrypt Testnet secrets: {err}"),
                    );
                    state
                        .append_strategy_log(
                            "ERROR",
                            "TESTNET",
                            format!("Testnet API 密钥无法解密（可能更换设备或主密钥已重建），本轮暂停自动托管，请重新保存密钥: {err}"),
                        )
                        .await;
                    emit_strategy_state_if_present(app, state).await;
                    return;
                }
            };
            let Some((k, s)) = tn_key.zip(tn_sec) else {
                state
                    .append_strategy_log(
                        "WARN",
                        "SYSTEM",
                        "Testnet 模式已开启但尚未配置 API Key/Secret，跳过本轮自动托管".into(),
                    )
                    .await;
                emit_strategy_state_if_present(app, state).await;
                return;
            };
            let proxy_mode = state
                .get_settings_sync()
                .map(|s| s.proxy_mode)
                .unwrap_or_default();
            match TestnetExecutor::new_with_proxy_async(None, &proxy_mode).await {
                Ok(exec) => {
                    let Some(closes_changed) = run_until_strategy_epoch_change(
                        state,
                        Some(start_epoch),
                        retry_pending_testnet_closes_with_exec(
                            state,
                            &exec,
                            &k,
                            &s,
                            &mut untracked_tn_syms,
                            Some(start_epoch),
                        ),
                    )
                    .await
                    else {
                        return;
                    };
                    if closes_changed {
                        changed = true;
                        if !epoch_stale(state, Some(start_epoch)) {
                            persist_strategy_state_with_log(
                                state,
                                "TESTNET",
                                "Testnet 待平仓队列更新落盘失败",
                            )
                            .await;
                        }
                    }
                    if epoch_stale(state, Some(start_epoch)) {
                        return;
                    }
                    if state.strategy_testnet_rate_limited.load(Ordering::SeqCst) {
                        emit_strategy_state_if_present(app, state).await;
                        return;
                    }
                    let Some(tp_cancels_changed) = run_until_strategy_epoch_change(
                        state,
                        Some(start_epoch),
                        retry_pending_testnet_tp_cancels_with_exec(
                            state,
                            &exec,
                            &k,
                            &s,
                            Some(start_epoch),
                        ),
                    )
                    .await
                    else {
                        return;
                    };
                    if tp_cancels_changed {
                        changed = true;
                        if !epoch_stale(state, Some(start_epoch)) {
                            persist_strategy_state_with_log(
                                state,
                                "TESTNET",
                                "Testnet 待撤止盈队列更新落盘失败",
                            )
                            .await;
                        }
                    }
                    if epoch_stale(state, Some(start_epoch)) {
                        return;
                    }
                    let Some(rec_res) = run_until_strategy_epoch_change(
                        state,
                        Some(start_epoch),
                        reconcile_testnet_portfolio_with_exposures(
                            state,
                            &exec,
                            &k,
                            &s,
                            now_ms,
                            Some(start_epoch),
                        ),
                    )
                    .await
                    else {
                        return;
                    };
                    match rec_res {
                        Ok((rec_changed, untracked, exposures)) => {
                            if rec_changed {
                                persist_strategy_state_with_log(
                                    state,
                                    "SYSTEM",
                                    "策略对账状态写盘失败",
                                )
                                .await;
                            }
                            untracked_tn_syms = untracked;
                            untracked_tn_exposures = exposures;
                        }
                        Err(err) => {
                            state
                                .append_strategy_log(
                                    "ERROR",
                                    "TESTNET",
                                    format!("Testnet 账户/持仓对账失败，本轮跳过托管执行以防失步: {err}"),
                                )
                                .await;
                            emit_strategy_state_if_present(app, state).await;
                            return;
                        }
                    }
                }
                Err(err) => {
                    state
                        .append_strategy_log(
                            "ERROR",
                            "TESTNET",
                            format!("Testnet 执行器初始化失败: {err}"),
                        )
                        .await;
                    emit_strategy_state_if_present(app, state).await;
                    return;
                }
            }
            Some((k, s))
        } else {
            None
        };

    let (open_syms, last_bar_map) = {
        let paper = state.paper_portfolio.read().await;
        (
            paper
                .open_positions
                .iter()
                .map(|p| p.symbol.to_ascii_uppercase())
                .collect::<Vec<_>>(),
            paper.last_bar_open_time_ms.clone(),
        )
    };
    let open_syms_set: HashSet<String> = open_syms.iter().cloned().collect();
    let iv_ms = interval_duration_ms(&cfg.interval);
    enum SymbolPrefetch {
        RealtimePrice {
            sym: String,
            live_price: Option<f64>,
            now_ms: i64,
        },
        FullBars {
            sym: String,
            allow_new_entries: bool,
            bars_res: Result<Vec<KlineBar>, String>,
            bar_now_ms: i64,
        },
    }

    // Dynamic 300+ futures opportunity radar for LiquiditySweepStructure (best-effort 0-token scan)
    let effective_symbols: Vec<String> =
        if cfg.preset == StrategyPreset::LiquiditySweepStructure && cfg.dynamic_radar_enabled {
            let radar_futures_client = state.futures_client().await;
            let deriv_client = state.derivatives_client().await;
            let cached_rates = {
                let ts = state.funding_cache_updated_at_ms.load(Ordering::Relaxed);
                let rates = state.funding_cache.read().await;
                if !rates.is_empty()
                    && ts > 0
                    && now_ms.saturating_sub(ts) <= AppCoreState::FUNDING_CACHE_TTL_MS
                {
                    Some(rates.clone())
                } else {
                    None
                }
            };
            let net_epoch_before = state.network_epoch.load(Ordering::SeqCst);
            let Some(radar_res) = run_until_strategy_epoch_change(
                state,
                Some(start_epoch),
                tokio::time::timeout(STRATEGY_FETCH_TIMEOUT, async {
                    if let Some(rates) = cached_rates {
                        (radar_futures_client.fetch_24hr_tickers().await, Ok(rates), false)
                    } else {
                        let (t_res, f_res) = tokio::join!(
                            radar_futures_client.fetch_24hr_tickers(),
                            deriv_client.fetch_perpetual_funding_rates(),
                        );
                        (t_res, f_res, true)
                    }
                }),
            )
            .await
            else {
                return;
            };
            match radar_res {
                Ok((Ok(tickers), funding_res, fetched_funding)) => {
                    let mut fr_map = HashMap::new();
                    match funding_res {
                        Ok(rates) => {
                            if fetched_funding
                                && state.network_epoch.load(Ordering::SeqCst) == net_epoch_before
                            {
                                let fresh_ms = SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .map(|d| d.as_millis() as i64)
                                    .unwrap_or(now_ms);
                                let mut w = state.funding_cache.write().await;
                                if state.network_epoch.load(Ordering::SeqCst) == net_epoch_before {
                                    *w = rates.clone();
                                    state
                                        .funding_cache_updated_at_ms
                                        .store(fresh_ms, Ordering::Relaxed);
                                }
                            }
                            for r in rates {
                                fr_map.insert(r.symbol.to_ascii_uppercase(), r.funding_rate_pct);
                            }
                        }
                        Err(err) => {
                            state
                                .append_strategy_log(
                                    "WARN",
                                    "SYSTEM",
                                    format!("动态选币雷达费率快照拉取失败，仅按成交额与高低点评分: {err}"),
                                )
                                .await;
                            changed = true;
                        }
                    }
                    rank_futures_opportunities(&tickers, &fr_map, &cfg.symbols, 6)
                }
                Ok((Err(err), _, _)) => {
                    state
                        .append_strategy_log(
                            "WARN",
                            "SYSTEM",
                            format!("全市场动态选币雷达拉取失败，本轮回退至托管标的名单: {err}"),
                        )
                        .await;
                    changed = true;
                    cfg.symbols.clone()
                }
                Err(_) => {
                    state
                        .append_strategy_log(
                            "WARN",
                            "SYSTEM",
                            format!(
                                "全市场动态选币雷达拉取超时 (>{}s)，本轮回退至托管标的名单",
                                STRATEGY_FETCH_TIMEOUT.as_secs()
                            ),
                        )
                        .await;
                    changed = true;
                    cfg.symbols.clone()
                }
            }
        } else {
            cfg.symbols.clone()
        };
    let monitor_plan = build_monitor_plan(&effective_symbols, &open_syms, &untracked_tn_syms);
    state
        .prune_testnet_failed_bar_guard(&effective_symbols, &open_syms)
        .await;
    let mut open_plan = Vec::new();
    let mut entry_plan = Vec::new();
    for item in monitor_plan {
        if open_syms_set.contains(&item.0.to_ascii_uppercase()) {
            open_plan.push(item);
        } else {
            entry_plan.push(item);
        }
    }

    async fn log_untracked_if_needed(state: &Arc<AppCoreState>, sym: &str) -> bool {
        let already_logged = {
            let logs = state.strategy_logs.read().await;
            logs.iter()
                .take(15)
                .any(|l| l.symbol == sym && l.message.contains("未托管持仓"))
        };
        if !already_logged {
            state
                .append_strategy_log(
                    "WARN",
                    sym,
                    "检测到 Testnet 存在未托管持仓，暂停该标的新开仓以免仓位冲突".into(),
                )
                .await;
            return true;
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    async fn fetch_symbol_data(
        state: Arc<AppCoreState>,
        futures_client: FuturesMarketClient,
        sym: String,
        interval: String,
        allow_new_entries: bool,
        has_open_pos: bool,
        bar_still_forming: bool,
        now_ms: i64,
    ) -> SymbolPrefetch {
        let sym_upper = sym.to_ascii_uppercase();
        if bar_still_forming && has_open_pos {
            let ws_px = fresh_ws_symbol_price(&state, &sym_upper, now_ms).await;
            let live_price = match ws_px {
                Some(p) => Some(p),
                None => tokio::time::timeout(
                    STRATEGY_FETCH_TIMEOUT,
                    futures_client.fetch_klines(&sym, &interval, 2),
                )
                .await
                .ok()
                .and_then(Result::ok)
                .and_then(|b| b.last().map(|k| k.close))
                .filter(|&p| p.is_finite() && p > 0.0),
            };
            SymbolPrefetch::RealtimePrice {
                sym,
                live_price,
                now_ms: futures_client.server_now_ms(),
            }
        } else {
            let bars_res = match tokio::time::timeout(
                STRATEGY_FETCH_TIMEOUT,
                futures_client.fetch_klines(&sym, &interval, 501),
            )
            .await
            {
                Ok(Ok(b)) => Ok(b),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err(format!(
                    "拉取 {sym} K线超时 (>{}s)",
                    STRATEGY_FETCH_TIMEOUT.as_secs()
                )),
            };
            SymbolPrefetch::FullBars {
                sym,
                allow_new_entries,
                bars_res,
                bar_now_ms: futures_client.server_now_ms(),
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn apply_prefetched_symbol(
        state: &Arc<AppCoreState>,
        futures_client: &FuturesMarketClient,
        cfg: &StrategyConfig,
        ai_key: Option<&str>,
        tn_creds: Option<(&str, &str)>,
        open_syms_set: &HashSet<String>,
        untracked_tn_exposures: &[bcm_strategy::OpenExposureSnapshot],
        now_ms: i64,
        start_epoch: u64,
        prefetched: SymbolPrefetch,
        changed: &mut bool,
    ) -> Result<bool, ()> {
        match prefetched {
            SymbolPrefetch::RealtimePrice {
                sym,
                live_price: Some(price),
                now_ms: px_now_ms,
            } => {
                let sym_changed = process_realtime_risk_price_only(
                    state,
                    futures_client,
                    &sym,
                    price,
                    cfg,
                    tn_creds,
                    None,
                    px_now_ms,
                    Some(start_epoch),
                )
                .await;
                if sym_changed {
                    *changed = true;
                    if !epoch_stale(state, Some(start_epoch)) {
                        persist_strategy_state_with_log(
                            state,
                            &sym,
                            "盘中实时风控状态即时写盘失败",
                        )
                        .await;
                    }
                    if state.paper_portfolio.read().await.kill_switch_triggered {
                        return Ok(true);
                    }
                }
            }
            SymbolPrefetch::RealtimePrice { .. } => {}
            SymbolPrefetch::FullBars {
                sym,
                allow_new_entries,
                bars_res,
                bar_now_ms,
            } => {
                let sym_upper = sym.to_ascii_uppercase();
                let has_open_pos = open_syms_set.contains(&sym_upper);
                let bars = match bars_res {
                    Ok(b) => {
                        let had_recent_err = {
                            let logs = state.strategy_logs.read().await;
                            logs.iter()
                                .find(|l| l.symbol == sym)
                                .is_some_and(|l| l.level == "WARN" && l.message.contains("K线获取失败"))
                        };
                        if had_recent_err {
                            state
                                .append_strategy_log(
                                    "INFO",
                                    &sym,
                                    "K线获取已恢复正常，继续策略评估".into(),
                                )
                                .await;
                            *changed = true;
                        }
                        b
                    }
                    Err(err) => {
                        eprintln!("[bcm-app] strategy_worker fetch_klines failed for {sym}: {err}");
                        let recently_logged = {
                            let logs = state.strategy_logs.read().await;
                            logs.iter()
                                .take(8)
                                .any(|l| l.symbol == sym && l.level == "WARN" && l.message.contains("K线获取失败"))
                        };
                        if !recently_logged {
                            state
                                .append_strategy_log(
                                    "WARN",
                                    &sym,
                                    format!("K线获取失败，跳过本轮策略评估: {err}"),
                                )
                                .await;
                            *changed = true;
                        }
                        if has_open_pos {
                            if let Some(price) = fresh_ws_symbol_price(state, &sym_upper, now_ms).await {
                                let sym_changed = process_realtime_risk_price_only(
                                    state,
                                    futures_client,
                                    &sym,
                                    price,
                                    cfg,
                                    tn_creds,
                                    None,
                                    now_ms,
                                    Some(start_epoch),
                                )
                                .await;
                                if sym_changed {
                                    *changed = true;
                                    if state.paper_portfolio.read().await.kill_switch_triggered {
                                        return Ok(true);
                                    }
                                }
                            }
                        }
                        return Ok(false);
                    }
                };
                if state.strategy_epoch.load(Ordering::SeqCst) != start_epoch {
                    return Err(());
                }
                let sym_changed = process_symbol_bars_with_exposures(
                    state,
                    futures_client,
                    &sym,
                    &bars,
                    cfg,
                    ai_key,
                    tn_creds,
                    None,
                    bar_now_ms,
                    true,
                    allow_new_entries,
                    Some(start_epoch),
                    untracked_tn_exposures,
                )
                .await;
                if sym_changed {
                    *changed = true;
                    if !epoch_stale(state, Some(start_epoch)) {
                        persist_strategy_state_with_log(
                            state,
                            &sym,
                            "单标的策略状态即时写盘失败",
                        )
                        .await;
                    }
                    if state.paper_portfolio.read().await.kill_switch_triggered {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    // Phase 1: Run all open-position symbols concurrently so hard stop-loss & 2R protection
    // execute immediately without being blocked by slow fetches on other symbols.
    let mut stop_cycle = false;
    if !open_plan.is_empty() {
        let mut fetch_set: tokio::task::JoinSet<SymbolPrefetch> = tokio::task::JoinSet::new();
        for (sym, allow_new_entries, untracked_warn) in open_plan {
            if state.strategy_epoch.load(Ordering::SeqCst) != start_epoch {
                fetch_set.abort_all();
                return;
            }
            if untracked_warn && log_untracked_if_needed(state, &sym).await {
                changed = true;
            }
            let sym_upper = sym.to_ascii_uppercase();
            let bar_still_forming =
                last_bar_map.get(&sym_upper).is_some_and(|&last_closed_open_ms| {
                    now_ms
                        < last_closed_open_ms
                            .saturating_add(iv_ms.saturating_mul(2))
                            .saturating_sub(1_500)
                });
            fetch_set.spawn(fetch_symbol_data(
                state.clone(),
                cycle_futures_client.clone(),
                sym,
                cfg.interval.clone(),
                allow_new_entries,
                true,
                bar_still_forming,
                now_ms,
            ));
        }
        loop {
            let Some(join_res) = run_until_strategy_epoch_change(
                state,
                Some(start_epoch),
                fetch_set.join_next(),
            )
            .await
            else {
                fetch_set.abort_all();
                return;
            };
            let Some(res) = join_res else {
                break;
            };
            let Ok(prefetched) = res else {
                continue;
            };
            if state.strategy_epoch.load(Ordering::SeqCst) != start_epoch {
                fetch_set.abort_all();
                return;
            }
            if let SymbolPrefetch::RealtimePrice {
                sym,
                live_price: None,
                ..
            } = prefetched
            {
                fetch_set.spawn(fetch_symbol_data(
                    state.clone(),
                    cycle_futures_client.clone(),
                    sym,
                    cfg.interval.clone(),
                    false,
                    true,
                    false,
                    now_ms,
                ));
                continue;
            }
            match apply_prefetched_symbol(
                state,
                &cycle_futures_client,
                &cfg,
                ai_key.as_deref().map(String::as_str),
                tn_creds.as_ref().map(|(k, s)| (k.as_str(), s.as_str())),
                &open_syms_set,
                &untracked_tn_exposures,
                now_ms,
                start_epoch,
                prefetched,
                &mut changed,
            )
            .await
            {
                Ok(true) => {
                    fetch_set.abort_all();
                    stop_cycle = true;
                    break;
                }
                Ok(false) => {}
                Err(()) => {
                    fetch_set.abort_all();
                    return;
                }
            }
            if cfg.mode == ExecutionMode::BinanceTestnet
                && state.strategy_testnet_rate_limited.load(Ordering::SeqCst)
            {
                state
                    .append_strategy_log(
                        "WARN",
                        "TESTNET",
                        "检测到 Testnet HTTP 418/429 限流，本轮中止剩余标的下发以防触发封禁".into(),
                    )
                    .await;
                changed = true;
                fetch_set.abort_all();
                stop_cycle = true;
                break;
            }
        }
    }

    // Phase 2: Evaluate symbols without open positions in plan order with bounded fetch timeout & epoch preemption.
    if !stop_cycle {
        for (sym, allow_new_entries, untracked_warn) in entry_plan {
            if state.strategy_epoch.load(Ordering::SeqCst) != start_epoch {
                return;
            }
            if untracked_warn && log_untracked_if_needed(state, &sym).await {
                changed = true;
            }
            let sym_upper = sym.to_ascii_uppercase();
            let bar_still_forming =
                last_bar_map.get(&sym_upper).is_some_and(|&last_closed_open_ms| {
                    now_ms
                        < last_closed_open_ms
                            .saturating_add(iv_ms.saturating_mul(2))
                            .saturating_sub(1_500)
                });
            if bar_still_forming {
                continue;
            }
            let Some(prefetched) = run_until_strategy_epoch_change(
                state,
                Some(start_epoch),
                fetch_symbol_data(
                    state.clone(),
                    cycle_futures_client.clone(),
                    sym,
                    cfg.interval.clone(),
                    allow_new_entries,
                    false,
                    false,
                    now_ms,
                ),
            )
            .await
            else {
                return;
            };
            match apply_prefetched_symbol(
                state,
                &cycle_futures_client,
                &cfg,
                ai_key.as_deref().map(String::as_str),
                tn_creds.as_ref().map(|(k, s)| (k.as_str(), s.as_str())),
                &open_syms_set,
                &untracked_tn_exposures,
                now_ms,
                start_epoch,
                prefetched,
                &mut changed,
            )
            .await
            {
                Ok(true) => break,
                Ok(false) => {}
                Err(()) => return,
            }
            if cfg.mode == ExecutionMode::BinanceTestnet
                && state.strategy_testnet_rate_limited.load(Ordering::SeqCst)
            {
                state
                    .append_strategy_log(
                        "WARN",
                        "TESTNET",
                        "检测到 Testnet HTTP 418/429 限流，本轮中止剩余标的下发以防触发封禁".into(),
                    )
                    .await;
                changed = true;
                break;
            }
        }
    }

    if state.strategy_epoch.load(Ordering::SeqCst) != start_epoch {
        return;
    }
    {
        let _op_guard = state.strategy_op_lock.lock().await;
        if state.strategy_epoch.load(Ordering::SeqCst) != start_epoch {
            return;
        }
        let mut paper = state.paper_portfolio.write().await;
        let min_keep_ts_ms = now_ms.saturating_sub(iv_ms.saturating_mul(2).max(120_000));
        if paper.prune_stale_dynamic_bar_symbols(&effective_symbols, min_keep_ts_ms) > 0 {
            changed = true;
        }
    }
    if changed {
        persist_strategy_state_with_log(
            state,
            "SYSTEM",
            "策略状态写盘失败（重启后可能丢失最新状态）",
        )
        .await;
        emit_strategy_state_if_present(app, state).await;
    }
}

fn interval_duration_ms(interval: &str) -> i64 {
    match interval.trim() {
        "1m" => 60_000,
        "5m" => 300_000,
        "15m" => 900_000,
        "1h" => 3_600_000,
        "4h" => 14_400_000,
        "1d" => 86_400_000,
        _ => 900_000,
    }
}

async fn fresh_ws_symbol_price(
    state: &AppCoreState,
    sym_upper: &str,
    _now_ms: i64,
) -> Option<f64> {
    {
        let mp = state.latest_mark_prices.read().await;
        let mp_recv = state.latest_mark_price_received_at.read().await;
        if let Some(&(price, _ts)) = mp.get(sym_upper) {
            let is_fresh = mp_recv
                .get(sym_upper)
                .is_some_and(|inst| inst.elapsed() <= Duration::from_secs(15));
            if price.is_finite() && price > 0.0 && is_fresh {
                return Some(price);
            }
        }
    }
    let ticks = state.latest_ticks.read().await;
    let tick_recv = state.latest_tick_received_at.read().await;
    let is_fresh = tick_recv
        .get(sym_upper)
        .is_some_and(|inst| inst.elapsed() <= Duration::from_secs(15));
    if !is_fresh {
        return None;
    }
    ticks
        .get(sym_upper)
        .filter(|t| t.last_price.is_finite() && t.last_price > 0.0)
        .map(|t| t.last_price)
}

#[allow(clippy::too_many_arguments)]
async fn process_realtime_risk_price_only(
    state: &Arc<AppCoreState>,
    futures_client: &FuturesMarketClient,
    sym: &str,
    live_price: f64,
    cfg: &StrategyConfig,
    tn_creds: Option<(&str, &str)>,
    testnet_base_url: Option<&str>,
    now_ms: i64,
    expected_epoch: Option<u64>,
) -> bool {
    let Some(spec) = run_until_strategy_epoch_change(
        state,
        expected_epoch,
        futures_client.get_or_fetch_spec(sym),
    )
    .await
    else {
        return false;
    };
    if epoch_stale(state, expected_epoch) {
        return false;
    }
    let last_bar_ts = {
        let paper = state.paper_portfolio.read().await;
        paper
            .last_bar_open_time_ms
            .get(&sym.to_ascii_uppercase())
            .copied()
            .unwrap_or(0)
    };
    let bar_failed_partial_2r = cfg.mode == ExecutionMode::BinanceTestnet
        && !state.is_sandbox()
        && should_skip_failed_testnet_bar_action(state, sym, "partial2r", last_bar_ts).await;
    let (
        existing_pos,
        prev_available_margin,
        prev_unpnl_in_avail,
        prev_day_bucket,
        rt_msg,
        other_closed_syms,
    ) = {
        let _op_guard = state.strategy_op_lock.lock().await;
        if epoch_stale(state, expected_epoch) {
            return false;
        }
        let mut paper = state.paper_portfolio.write().await;
        let open_before: Vec<String> = paper.open_positions.iter().map(|p| p.symbol.clone()).collect();
        let pos = paper
            .open_positions
            .iter()
            .find(|p| p.symbol.eq_ignore_ascii_case(sym))
            .cloned();
        let avail = paper.available_margin_usdt;
        let unpnl = paper.testnet_unpnl_in_avail;
        let day_before = paper.last_day_bucket;
        let msg = paper.check_realtime_risk_with_spec_opts(
            sym,
            live_price,
            cfg,
            Some(&spec),
            !bar_failed_partial_2r,
            now_ms,
        );
        let others: Vec<String> = open_before
            .into_iter()
            .filter(|s| {
                !s.eq_ignore_ascii_case(sym)
                    && !paper.open_positions.iter().any(|p| p.symbol.eq_ignore_ascii_case(s))
            })
            .collect();
        (pos, avail, unpnl, day_before, msg, others)
    };
    if let Some(msg) = rt_msg {
        if epoch_stale(state, expected_epoch) {
            return false;
        }
        state.append_strategy_log("INFO", sym, msg).await;
        maybe_sync_testnet(
            state,
            futures_client,
            cfg,
            tn_creds,
            testnet_base_url,
            sym,
            existing_pos.as_ref(),
            prev_available_margin,
            prev_unpnl_in_avail,
            last_bar_ts,
            now_ms,
            expected_epoch,
        )
        .await;
        maybe_sync_closed_other_symbols_to_testnet(
            state,
            futures_client,
            cfg,
            tn_creds,
            testnet_base_url,
            &other_closed_syms,
            expected_epoch,
        )
        .await;
        rollover_testnet_day_after_sync(state, cfg, now_ms, expected_epoch).await;
        return true;
    }
    if !other_closed_syms.is_empty() {
        maybe_sync_closed_other_symbols_to_testnet(
            state,
            futures_client,
            cfg,
            tn_creds,
            testnet_base_url,
            &other_closed_syms,
            expected_epoch,
        )
        .await;
        rollover_testnet_day_after_sync(state, cfg, now_ms, expected_epoch).await;
        return true;
    }
    state.paper_portfolio.read().await.last_day_bucket != prev_day_bucket
}

async fn rollover_testnet_day_after_sync(
    state: &Arc<AppCoreState>,
    cfg: &StrategyConfig,
    now_ms: i64,
    expected_epoch: Option<u64>,
) {
    if cfg.mode != ExecutionMode::BinanceTestnet
        || now_ms <= 0
        || epoch_stale(state, expected_epoch)
    {
        return;
    }
    let _op_guard = state.strategy_op_lock.lock().await;
    if epoch_stale(state, expected_epoch) {
        return;
    }
    let mut paper = state.paper_portfolio.write().await;
    paper.rollover_day_if_needed(now_ms / 86_400_000);
}

fn epoch_stale(state: &Arc<AppCoreState>, expected_epoch: Option<u64>) -> bool {
    expected_epoch.is_some_and(|e| state.strategy_epoch.load(Ordering::SeqCst) != e)
}

async fn should_abort_testnet_sync(state: &Arc<AppCoreState>, expected_epoch: Option<u64>) -> bool {
    epoch_stale(state, expected_epoch) || state.paper_portfolio.read().await.kill_switch_triggered
}

#[allow(clippy::too_many_arguments)]
async fn maybe_sync_testnet(
    state: &Arc<AppCoreState>,
    futures_client: &FuturesMarketClient,
    cfg: &StrategyConfig,
    tn_creds: Option<(&str, &str)>,
    testnet_base_url: Option<&str>,
    sym: &str,
    prev_pos: Option<&AutoPosition>,
    prev_available_margin: f64,
    prev_unpnl_in_avail: f64,
    last_bar_ts: i64,
    now_ms: i64,
    expected_epoch: Option<u64>,
) {
    if should_abort_testnet_sync(state, expected_epoch).await {
        return;
    }
    if cfg.mode != ExecutionMode::BinanceTestnet || state.is_sandbox() {
        return;
    }
    let Some((k, s)) = tn_creds else {
        return;
    };
    let Some(spec) = run_until_strategy_epoch_change(
        state,
        expected_epoch,
        futures_client.get_or_fetch_spec(sym),
    )
    .await
    else {
        return;
    };
    if should_abort_testnet_sync(state, expected_epoch).await {
        return;
    }
    let proxy_mode = state
        .get_settings_sync()
        .map(|s| s.proxy_mode)
        .unwrap_or_default();
    match TestnetExecutor::new_with_proxy_async(testnet_base_url, &proxy_mode).await {
        Ok(exec) => {
            sync_paper_action_to_testnet_with_epoch_and_unpnl(
                state,
                &exec,
                k,
                s,
                sym,
                prev_pos,
                prev_available_margin,
                prev_unpnl_in_avail,
                &spec,
                last_bar_ts,
                now_ms,
                expected_epoch,
            )
            .await;
        }
        Err(err) => {
            state
                .append_strategy_log(
                    "ERROR",
                    sym,
                    format!("Testnet 执行器初始化失败: {err}"),
                )
                .await;
            if prev_pos.is_some() && !epoch_stale(state, expected_epoch) {
                let _op_guard = state.strategy_op_lock.lock().await;
                if !epoch_stale(state, expected_epoch) {
                    let mut paper = state.paper_portfolio.write().await;
                    if !paper
                        .open_positions
                        .iter()
                        .any(|p| p.symbol.eq_ignore_ascii_case(sym))
                    {
                        paper.queue_pending_testnet_closes([sym]);
                    }
                }
            }
        }
    }
}

pub(crate) fn build_monitor_plan(
    cfg_symbols: &[String],
    open_position_symbols: &[String],
    untracked_tn_syms: &HashSet<String>,
) -> Vec<(String, bool, bool)> {
    let mut seen_syms = HashSet::new();
    let mut plan = Vec::new();
    for raw in cfg_symbols {
        let upper = raw.trim().to_ascii_uppercase();
        if upper.is_empty() || !seen_syms.insert(upper.clone()) {
            continue;
        }
        let untracked = untracked_tn_syms.contains(&upper);
        plan.push((upper, !untracked, untracked));
    }
    for raw in open_position_symbols {
        let upper = raw.trim().to_ascii_uppercase();
        if upper.is_empty() || !seen_syms.insert(upper.clone()) {
            continue;
        }
        plan.push((upper, false, false));
    }
    plan
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn reconcile_testnet_portfolio_with_epoch(
    state: &Arc<AppCoreState>,
    exec: &TestnetExecutor,
    api_key: &str,
    api_secret: &str,
    now_ms: i64,
    expected_epoch: Option<u64>,
) -> Result<(bool, HashSet<String>), String> {
    let (changed, untracked, _) = reconcile_testnet_portfolio_with_exposures(
        state,
        exec,
        api_key,
        api_secret,
        now_ms,
        expected_epoch,
    )
    .await?;
    Ok((changed, untracked))
}

pub(crate) async fn reconcile_testnet_portfolio_with_exposures(
    state: &Arc<AppCoreState>,
    exec: &TestnetExecutor,
    api_key: &str,
    api_secret: &str,
    now_ms: i64,
    expected_epoch: Option<u64>,
) -> Result<(bool, HashSet<String>, Vec<bcm_strategy::OpenExposureSnapshot>), String> {
    let (avail_res, pos_res) = tokio::join!(
        exec.fetch_usdt_balance_info(api_key, api_secret),
        exec.fetch_open_positions(api_key, api_secret)
    );
    let tn_balance = avail_res?;
    let tn_positions = pos_res?;

    if epoch_stale(state, expected_epoch) {
        return Ok((false, HashSet::new(), Vec::new()));
    }
    struct DisappearedPos {
        sym: String,
        side: bcm_core::PositionSideLabel,
        opened_at_ms: i64,
    }
    struct Partial2RCandidate {
        sym: String,
        side: bcm_core::PositionSideLabel,
        opened_at_ms: i64,
        entry_price: f64,
        initial_stop: f64,
    }
    let (disappeared, partial_candidates) = {
        let paper = state.paper_portfolio.read().await;
        let disappeared: Vec<DisappearedPos> = paper
            .open_positions
            .iter()
            .filter(|pos| {
                !tn_positions
                    .iter()
                    .any(|tp| tp.symbol.eq_ignore_ascii_case(&pos.symbol) && tp.side == pos.side)
            })
            .map(|pos| DisappearedPos {
                sym: pos.symbol.clone(),
                side: pos.side,
                opened_at_ms: pos.opened_at_ms,
            })
            .collect();
        let partial_candidates: Vec<Partial2RCandidate> = paper
            .open_positions
            .iter()
            .filter_map(|pos| {
                if pos.partial_taken || !pos.qty.is_finite() || pos.qty <= 0.0 {
                    return None;
                }
                let tp = tn_positions.iter().find(|tp| {
                    tp.symbol.eq_ignore_ascii_case(&pos.symbol) && tp.side == pos.side
                })?;
                if tp.qty.is_finite()
                    && tp.qty > 0.0
                    && pos.qty > tp.qty + 1e-9
                    && tp.qty <= pos.qty * 0.75
                {
                    Some(Partial2RCandidate {
                        sym: pos.symbol.clone(),
                        side: pos.side,
                        opened_at_ms: pos.opened_at_ms,
                        entry_price: pos.entry_price,
                        initial_stop: pos.effective_initial_stop(),
                    })
                } else {
                    None
                }
            })
            .collect();
        (disappeared, partial_candidates)
    };
    let mut closed_fill_prices: HashMap<String, f64> = HashMap::new();
    for item in disappeared {
        if epoch_stale(state, expected_epoch) {
            return Ok((false, HashSet::new(), Vec::new()));
        }
        if let Ok(Some(fill_px)) = exec
            .fetch_recent_close_fill_price(
                api_key,
                api_secret,
                &item.sym,
                item.side,
                item.opened_at_ms,
            )
            .await
        {
            if fill_px.is_finite() && fill_px > 0.0 {
                closed_fill_prices.insert(item.sym.to_ascii_uppercase(), fill_px);
            }
        }
    }
    let mut partial_2r_evidence: HashMap<String, Option<f64>> = HashMap::new();
    for cand in partial_candidates {
        if epoch_stale(state, expected_epoch) {
            return Ok((false, HashSet::new(), Vec::new()));
        }
        let stop_at_be = match exec
            .fetch_protective_stop_price(api_key, api_secret, &cand.sym, cand.side)
            .await
        {
            Ok(Some(stop_px)) if stop_px.is_finite() && stop_px > 0.0 => {
                let is_be = match cand.side {
                    bcm_core::PositionSideLabel::Long => stop_px >= cand.entry_price - 1e-9,
                    bcm_core::PositionSideLabel::Short => stop_px <= cand.entry_price + 1e-9,
                };
                is_be.then_some(stop_px)
            }
            _ => None,
        };
        if let Some(stop_px) = stop_at_be {
            partial_2r_evidence.insert(cand.sym.to_ascii_uppercase(), Some(stop_px));
            continue;
        }
        if let Ok(Some(fill_px)) = exec
            .fetch_recent_close_fill_price(
                api_key,
                api_secret,
                &cand.sym,
                cand.side,
                cand.opened_at_ms,
            )
            .await
        {
            let target_2r = bcm_strategy::compute_2r_target(
                cand.side,
                cand.entry_price,
                cand.initial_stop,
            );
            let reached_2r = fill_px.is_finite()
                && fill_px > 0.0
                && match cand.side {
                    bcm_core::PositionSideLabel::Long => fill_px >= target_2r - 1e-9,
                    bcm_core::PositionSideLabel::Short => fill_px <= target_2r + 1e-9,
                };
            if reached_2r {
                partial_2r_evidence.insert(cand.sym.to_ascii_uppercase(), None);
            }
        }
    }
    if epoch_stale(state, expected_epoch) {
        return Ok((false, HashSet::new(), Vec::new()));
    }
    let (changed, sync_logs, untracked_syms, untracked_exposures) = {
        let _op_guard = state.strategy_op_lock.lock().await;
        if epoch_stale(state, expected_epoch) {
            return Ok((false, HashSet::new(), Vec::new()));
        }
        let cfg_snap = state.strategy_config.read().await.clone();
        let mut paper = state.paper_portfolio.write().await;
        let (mut changed, mut logs) = paper.sync_testnet_account_with_info_and_evidence(
            tn_balance,
            &tn_positions,
            &closed_fill_prices,
            &partial_2r_evidence,
            now_ms,
        );
        if cfg_snap.mode == ExecutionMode::BinanceTestnet
            && !paper.kill_switch_triggered
            && paper.circuit_breaker_reason.is_none()
        {
            if let Some(reason) = bcm_strategy::RiskGuard::check_daily_breaker(
                paper.equity_usdt,
                paper.daily_anchor_equity_usdt,
                &cfg_snap.risk,
            ) {
                paper.trigger_circuit_breaker(reason.clone());
                logs.push(reason);
                changed = true;
            }
        }
        let open_tn_syms: HashSet<String> = tn_positions
            .iter()
            .map(|tp| tp.symbol.to_ascii_uppercase())
            .collect();
        let before_pending_len = paper.pending_testnet_closes.len();
        paper
            .pending_testnet_closes
            .retain(|s| open_tn_syms.contains(&s.to_ascii_uppercase()));
        if paper.pending_testnet_closes.len() != before_pending_len {
            changed = true;
        }
        let tracked: HashSet<String> = paper
            .open_positions
            .iter()
            .map(|p| p.symbol.to_ascii_uppercase())
            .collect();
        let untracked: HashSet<String> = tn_positions
            .iter()
            .map(|tp| tp.symbol.to_ascii_uppercase())
            .filter(|s| !tracked.contains(s))
            .collect();
        let untracked_exposures: Vec<bcm_strategy::OpenExposureSnapshot> = tn_positions
            .iter()
            .filter(|tp| !tracked.contains(&tp.symbol.to_ascii_uppercase()))
            .map(|tp| bcm_strategy::OpenExposureSnapshot {
                side: tp.side,
                notional_usdt: (tp.qty.abs() * tp.mark_price.max(tp.entry_price)).abs(),
            })
            .collect();
        (changed, logs, untracked, untracked_exposures)
    };

    for msg in sync_logs {
        state.append_strategy_log("WARN", "TESTNET", msg).await;
    }
    Ok((changed, untracked_syms, untracked_exposures))
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn process_symbol_bars(
    state: &Arc<AppCoreState>,
    futures_client: &FuturesMarketClient,
    sym: &str,
    bars: &[KlineBar],
    cfg: &StrategyConfig,
    ai_key: Option<&str>,
    tn_creds: Option<(&str, &str)>,
    testnet_base_url: Option<&str>,
    now_ms: i64,
) -> bool {
    process_symbol_bars_with_options(
        state,
        futures_client,
        sym,
        bars,
        cfg,
        ai_key,
        tn_creds,
        testnet_base_url,
        now_ms,
        false,
        true,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn process_symbol_bars_with_options(
    state: &Arc<AppCoreState>,
    futures_client: &FuturesMarketClient,
    sym: &str,
    bars: &[KlineBar],
    cfg: &StrategyConfig,
    ai_key: Option<&str>,
    tn_creds: Option<(&str, &str)>,
    testnet_base_url: Option<&str>,
    now_ms: i64,
    skip_testnet_reconcile: bool,
    allow_new_entries: bool,
    expected_epoch: Option<u64>,
) -> bool {
    process_symbol_bars_with_exposures(
        state,
        futures_client,
        sym,
        bars,
        cfg,
        ai_key,
        tn_creds,
        testnet_base_url,
        now_ms,
        skip_testnet_reconcile,
        allow_new_entries,
        expected_epoch,
        &[],
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn process_symbol_bars_with_exposures(
    state: &Arc<AppCoreState>,
    futures_client: &FuturesMarketClient,
    sym: &str,
    bars: &[KlineBar],
    cfg: &StrategyConfig,
    ai_key: Option<&str>,
    tn_creds: Option<(&str, &str)>,
    testnet_base_url: Option<&str>,
    now_ms: i64,
    skip_testnet_reconcile: bool,
    allow_new_entries: bool,
    expected_epoch: Option<u64>,
    external_exposures: &[bcm_strategy::OpenExposureSnapshot],
) -> bool {
    let min_closed_bars = if cfg.preset == StrategyPreset::LiquiditySweepStructure {
        22
    } else {
        54
    };
    if bars.len() < min_closed_bars {
        return false;
    }

    let mut reconciled_dirty = false;
    let mut effective_allow_new_entries = allow_new_entries;
    let mut merged_external_exposures: Vec<bcm_strategy::OpenExposureSnapshot> =
        external_exposures.to_vec();
    if !skip_testnet_reconcile
        && cfg.mode == ExecutionMode::BinanceTestnet
        && !state.is_sandbox()
    {
        if let Some((k, s)) = tn_creds {
            let proxy_mode = state
                .get_settings_sync()
                .map(|s| s.proxy_mode)
                .unwrap_or_default();
            match TestnetExecutor::new_with_proxy_async(testnet_base_url, &proxy_mode).await {
                Ok(exec) => match reconcile_testnet_portfolio_with_exposures(
                    state,
                    &exec,
                    k,
                    s,
                    now_ms,
                    expected_epoch,
                )
                .await
                {
                    Ok((rec_changed, untracked, exposures)) => {
                        reconciled_dirty = rec_changed;
                        if untracked.contains(&sym.to_ascii_uppercase()) {
                            effective_allow_new_entries = false;
                        }
                        if !exposures.is_empty() {
                            merged_external_exposures = exposures;
                        }
                    }
                    Err(err) => {
                        state
                            .append_strategy_log(
                                "ERROR",
                                sym,
                                format!("Testnet 对账失败，跳过本轮操作: {err}"),
                            )
                            .await;
                        return false;
                    }
                },
                Err(err) => {
                    state
                        .append_strategy_log("ERROR", sym, format!("Testnet 执行器初始化失败: {err}"))
                        .await;
                    return false;
                }
            }
        }
    }

    // Evaluate strictly up to the last closed candle (respecting close_time_ms <= now_ms) to prevent intrabar repainting
    let last_is_closed = bars
        .last()
        .is_some_and(|b| b.is_closed && b.close_time_ms <= now_ms);
    let closed_bars = if last_is_closed {
        bars
    } else {
        &bars[..bars.len() - 1]
    };
    if closed_bars.len() < min_closed_bars {
        return reconciled_dirty;
    }
    let last_bar_ts = closed_bars.last().map(|b| b.open_time_ms).unwrap_or(0);
    let latest_price = bars.last().map(|b| b.close).unwrap_or(0.0);

    let Some(spec) = run_until_strategy_epoch_change(
        state,
        expected_epoch,
        futures_client.get_or_fetch_spec(sym),
    )
    .await
    else {
        return reconciled_dirty;
    };
    if expected_epoch.is_some_and(|e| state.strategy_epoch.load(Ordering::SeqCst) != e) {
        return reconciled_dirty;
    }
    let bar_failed_entry = cfg.mode == ExecutionMode::BinanceTestnet
        && !state.is_sandbox()
        && should_skip_failed_testnet_bar_action(state, sym, "entry", last_bar_ts).await;
    let bar_failed_partial_2r = cfg.mode == ExecutionMode::BinanceTestnet
        && !state.is_sandbox()
        && should_skip_failed_testnet_bar_action(state, sym, "partial2r", last_bar_ts).await;
    let (
        existing_pos,
        prev_available_margin,
        prev_unpnl_in_avail,
        prev_day_bucket,
        already_processed,
        rt_msg_if_processed,
        rt_others_if_processed,
    ) = {
        let _op_guard = state.strategy_op_lock.lock().await;
        if epoch_stale(state, expected_epoch) {
            return reconciled_dirty;
        }
        let mut paper = state.paper_portfolio.write().await;
        let open_before: Vec<String> = paper.open_positions.iter().map(|p| p.symbol.clone()).collect();
        let pos = paper
            .open_positions
            .iter()
            .find(|p| p.symbol.eq_ignore_ascii_case(sym))
            .cloned();
        let avail = paper.available_margin_usdt;
        let unpnl = paper.testnet_unpnl_in_avail;
        let day_before = paper.last_day_bucket;
        let processed = paper.has_processed_bar(sym, last_bar_ts);
        let rt_msg = if processed {
            paper.check_realtime_risk_with_spec_opts(
                sym,
                latest_price,
                cfg,
                Some(&spec),
                !bar_failed_partial_2r,
                now_ms,
            )
        } else {
            None
        };
        let others: Vec<String> = open_before
            .into_iter()
            .filter(|s| {
                !s.eq_ignore_ascii_case(sym)
                    && !paper.open_positions.iter().any(|p| p.symbol.eq_ignore_ascii_case(s))
            })
            .collect();
        (pos, avail, unpnl, day_before, processed, rt_msg, others)
    };

    if already_processed {
        if let Some(msg) = rt_msg_if_processed {
            if epoch_stale(state, expected_epoch) {
                return reconciled_dirty;
            }
            state.append_strategy_log("INFO", sym, msg).await;
            maybe_sync_testnet(
                state,
                futures_client,
                cfg,
                tn_creds,
                testnet_base_url,
                sym,
                existing_pos.as_ref(),
                prev_available_margin,
                prev_unpnl_in_avail,
                last_bar_ts,
                now_ms,
                expected_epoch,
            )
            .await;
            maybe_sync_closed_other_symbols_to_testnet(
                state,
                futures_client,
                cfg,
                tn_creds,
                testnet_base_url,
                &rt_others_if_processed,
                expected_epoch,
            )
            .await;
            rollover_testnet_day_after_sync(state, cfg, now_ms, expected_epoch).await;
            return true;
        }
        if !rt_others_if_processed.is_empty() {
            maybe_sync_closed_other_symbols_to_testnet(
                state,
                futures_client,
                cfg,
                tn_creds,
                testnet_base_url,
                &rt_others_if_processed,
                expected_epoch,
            )
            .await;
            rollover_testnet_day_after_sync(state, cfg, now_ms, expected_epoch).await;
            return true;
        }
        let day_rolled = state.paper_portfolio.read().await.last_day_bucket != prev_day_bucket;
        return reconciled_dirty || day_rolled;
    }

    // Prevent 30s retry storms on the same closed candle after a Testnet open/stop failure
    if bar_failed_entry && existing_pos.is_none() {
        return reconciled_dirty;
    }

    let mut risk_mult = 1.0_f64;
    let should_run_signal_gate =
        (cfg.ai_filter.enabled || cfg.preset == StrategyPreset::LiquiditySweepStructure)
            && effective_allow_new_entries;
    if should_run_signal_gate {
        let last_closed_close = closed_bars.last().map(|b| b.close).unwrap_or(latest_price);
        let unrealized_r = existing_pos
            .as_ref()
            .map(|p| {
                let r_dist = (p.entry_price - p.effective_initial_stop())
                    .abs()
                    .max(p.entry_price.abs() * 1e-12)
                    .max(1e-18);
                match p.side {
                    bcm_core::PositionSideLabel::Long => (last_closed_close - p.entry_price) / r_dist,
                    bcm_core::PositionSideLabel::Short => (p.entry_price - last_closed_close) / r_dist,
                }
            })
            .unwrap_or(0.0);
        let sig = evaluate_signal_at_with_mode(
            cfg.preset,
            closed_bars,
            closed_bars.len() - 1,
            existing_pos.as_ref().map(|p| p.side),
            existing_pos.as_ref().and_then(|p| p.entry_mode),
            unrealized_r,
            existing_pos.as_ref().map(|p| p.pyramid_count).unwrap_or(0),
            Some(&cfg.event_catalyst),
        );
        if matches!(
            sig.action,
            SignalAction::OpenLong | SignalAction::OpenShort | SignalAction::AddPyramid
        ) {
            let proxy_mode = state
                .get_settings_sync()
                .map(|s| s.proxy_mode)
                .unwrap_or_default();
            let deriv_client = state.derivatives_client().await;
            let Some((micro_res, okx_opt)) = run_until_strategy_epoch_change(
                state,
                expected_epoch,
                async {
                    tokio::join!(
                        state.get_or_fetch_strategy_microstructure_with_client(&deriv_client, sym),
                        fetch_okx_swap_funding_rate_pct(sym, &proxy_mode),
                    )
                },
            )
            .await
            else {
                return reconciled_dirty;
            };
            let micro_ctx = match micro_res {
                Ok(raw) => {
                    if !raw.degraded_warnings.is_empty() {
                        state
                            .append_strategy_log(
                                "WARN",
                                sym,
                                format!(
                                    "衍生品部分子接口不可用，已降级保留可用数据执行筹码风控: {}",
                                    raw.degraded_warnings.join("；")
                                ),
                            )
                            .await;
                    }
                    Some(build_microstructure_context_from_raw(&raw, okx_opt))
                }
                Err(err) => {
                    state
                        .append_strategy_log(
                            "WARN",
                            sym,
                            format!(
                                "衍生品微结构接口拉取失败，降级{}继续风控: {err}",
                                if okx_opt.is_some() {
                                    "仅保留 OKX 跨所费率"
                                } else {
                                    "无衍生品微结构数据"
                                }
                            ),
                        )
                        .await;
                    okx_opt.map(|okx_fr| MarketMicrostructureContext {
                        funding_rate_pct: f64::NAN,
                        basis_pct: f64::NAN,
                        current_oi_usdt: f64::NAN,
                        oi_change_1h_pct: f64::NAN,
                        oi_change_4h_pct: f64::NAN,
                        top_trader_long_pct: f64::NAN,
                        top_trader_ls_ratio: f64::NAN,
                        taker_bs_ratio: f64::NAN,
                        okx_funding_rate_pct: Some(okx_fr),
                    })
                }
            };

            let Some(verdict) = run_until_strategy_epoch_change(
                state,
                expected_epoch,
                evaluate_with_ai_full_context_with_proxy(
                    &cfg.ai_filter,
                    ai_key,
                    sym,
                    cfg.preset,
                    &sig,
                    latest_price,
                    Some(&cfg.event_catalyst),
                    micro_ctx.as_ref(),
                    &proxy_mode,
                ),
            )
            .await
            else {
                return reconciled_dirty;
            };
            if epoch_stale(state, expected_epoch) {
                return reconciled_dirty;
            }
            let is_zero_token_rule =
                !cfg.ai_filter.enabled || verdict.reason.starts_with("0-Token");
            match verdict.decision {
                AiDecision::Reject => {
                    // Block new entries / pyramid adds while still running step_bar_with_options
                    // so day rollover, last_regime, SL/TP/2R checks, and daily breaker still execute.
                    effective_allow_new_entries = false;
                    let action_zh = if sig.action == SignalAction::AddPyramid {
                        "加仓"
                    } else {
                        "开仓"
                    };
                    let msg = if is_zero_token_rule {
                        format!("0-Token 筹码风控拦截{action_zh}: {}", verdict.reason)
                    } else {
                        format!(
                            "AI 过滤拦截{action_zh} ({}): {}",
                            cfg.ai_filter.model, verdict.reason
                        )
                    };
                    state.append_strategy_log("INFO", sym, msg).await;
                }
                AiDecision::ReduceHalf => {
                    risk_mult = 0.5;
                    let level = if verdict.used_fallback { "WARN" } else { "INFO" };
                    let msg = if is_zero_token_rule {
                        format!("0-Token 筹码风控建议减半仓位: {}", verdict.reason)
                    } else {
                        format!(
                            "AI 过滤建议减半仓位 ({}): {}",
                            cfg.ai_filter.model, verdict.reason
                        )
                    };
                    state.append_strategy_log(level, sym, msg).await;
                }
                AiDecision::Allow => {
                    if verdict.used_fallback
                        && should_log_ai_fallback_warn(state, &verdict.reason)
                    {
                        let action_zh = if sig.action == SignalAction::AddPyramid {
                            "加仓"
                        } else {
                            "开仓"
                        };
                        state
                            .append_strategy_log(
                                "WARN",
                                sym,
                                format!(
                                    "AI 过滤异常降级放行{} ({}): {}",
                                    action_zh, cfg.ai_filter.model, verdict.reason
                                ),
                            )
                            .await;
                    }
                }
            }
        }
    }

    if expected_epoch.is_some_and(|e| state.strategy_epoch.load(Ordering::SeqCst) != e) {
        return reconciled_dirty;
    }
    let mut state_dirty = true;
    let (step_msg, step_other_closed) = {
        let _op_guard = state.strategy_op_lock.lock().await;
        let mut paper = state.paper_portfolio.write().await;
        if epoch_stale(state, expected_epoch) {
            return reconciled_dirty;
        }
        let open_before: Vec<String> = paper.open_positions.iter().map(|p| p.symbol.clone()).collect();
        let msg = paper.step_bar_with_external_exposures(
            sym,
            closed_bars,
            cfg,
            Some(&spec),
            risk_mult,
            now_ms,
            effective_allow_new_entries,
            &merged_external_exposures,
        );
        let others: Vec<String> = open_before
            .into_iter()
            .filter(|s| {
                !s.eq_ignore_ascii_case(sym)
                    && !paper.open_positions.iter().any(|p| p.symbol.eq_ignore_ascii_case(s))
            })
            .collect();
        (msg, others)
    };

    let had_step_msg = step_msg.is_some();
    if let Some(msg) = step_msg {
        if cfg.mode == ExecutionMode::BinanceTestnet
            && !state.is_sandbox()
            && existing_pos.is_none()
            && should_abort_testnet_sync(state, expected_epoch).await
        {
            let _op_guard = state.strategy_op_lock.lock().await;
            let mut paper = state.paper_portfolio.write().await;
            paper.rollback_unfilled_open(sym);
            return reconciled_dirty;
        }
        state.append_strategy_log("INFO", sym, msg).await;
        maybe_sync_testnet(
            state,
            futures_client,
            cfg,
            tn_creds,
            testnet_base_url,
            sym,
            existing_pos.as_ref(),
            prev_available_margin,
            prev_unpnl_in_avail,
            last_bar_ts,
            now_ms,
            expected_epoch,
        )
        .await;
    }
    if !step_other_closed.is_empty() {
        maybe_sync_closed_other_symbols_to_testnet(
            state,
            futures_client,
            cfg,
            tn_creds,
            testnet_base_url,
            &step_other_closed,
            expected_epoch,
        )
        .await;
    }
    if had_step_msg || !step_other_closed.is_empty() {
        rollover_testnet_day_after_sync(state, cfg, now_ms, expected_epoch).await;
    }
    if had_step_msg
        && cfg.mode == ExecutionMode::BinanceTestnet
        && !state.is_sandbox()
        && !epoch_stale(state, expected_epoch)
    {
        persist_strategy_state_with_log(state, sym, "Testnet 同步后策略状态写盘失败").await;
    }

    if !should_abort_testnet_sync(state, expected_epoch).await {
        let allow_rt_2r = !(cfg.mode == ExecutionMode::BinanceTestnet
            && !state.is_sandbox()
            && should_skip_failed_testnet_bar_action(state, sym, "partial2r", last_bar_ts).await);
        let (mid_pos, mid_avail, mid_unpnl, rt_msg, rt_others) = {
            let _op_guard = state.strategy_op_lock.lock().await;
            if epoch_stale(state, expected_epoch) {
                return reconciled_dirty || state_dirty;
            }
            let mut paper = state.paper_portfolio.write().await;
            let open_before: Vec<String> = paper.open_positions.iter().map(|p| p.symbol.clone()).collect();
            let pos = paper
                .open_positions
                .iter()
                .find(|p| p.symbol.eq_ignore_ascii_case(sym))
                .cloned();
            let avail = paper.available_margin_usdt;
            let unpnl = paper.testnet_unpnl_in_avail;
            let rt_msg = paper.check_realtime_risk_with_spec_opts(
                sym,
                latest_price,
                cfg,
                Some(&spec),
                allow_rt_2r,
                now_ms,
            );
            let others: Vec<String> = open_before
                .into_iter()
                .filter(|s| {
                    !s.eq_ignore_ascii_case(sym)
                        && !paper.open_positions.iter().any(|p| p.symbol.eq_ignore_ascii_case(s))
                })
                .collect();
            (pos, avail, unpnl, rt_msg, others)
        };
        let had_rt_msg = rt_msg.is_some();
        if let Some(msg) = rt_msg {
            state_dirty = true;
            state.append_strategy_log("INFO", sym, msg).await;
            maybe_sync_testnet(
                state,
                futures_client,
                cfg,
                tn_creds,
                testnet_base_url,
                sym,
                mid_pos.as_ref(),
                mid_avail,
                mid_unpnl,
                last_bar_ts,
                now_ms,
                expected_epoch,
            )
            .await;
        }
        if !rt_others.is_empty() {
            state_dirty = true;
            maybe_sync_closed_other_symbols_to_testnet(
                state,
                futures_client,
                cfg,
                tn_creds,
                testnet_base_url,
                &rt_others,
                expected_epoch,
            )
            .await;
        }
        if had_rt_msg || !rt_others.is_empty() {
            rollover_testnet_day_after_sync(state, cfg, now_ms, expected_epoch).await;
        }
    }

    state_dirty
}

fn failed_bar_key(sym: &str, action: &str) -> String {
    format!("{}:{action}", sym.to_ascii_uppercase())
}

pub(crate) async fn should_skip_failed_testnet_bar_action(
    state: &Arc<AppCoreState>,
    sym: &str,
    action: &str,
    bar_open_time_ms: i64,
) -> bool {
    if bar_open_time_ms <= 0 {
        return false;
    }
    let guard = state.testnet_failed_bar_guard.read().await;
    guard.get(&failed_bar_key(sym, action)) == Some(&bar_open_time_ms)
}

async fn mark_failed_testnet_bar_action(
    state: &Arc<AppCoreState>,
    sym: &str,
    action: &str,
    bar_open_time_ms: i64,
) {
    if bar_open_time_ms <= 0 {
        return;
    }
    const MAX_TESTNET_FAILED_BAR_ENTRIES: usize = 256;
    let key = failed_bar_key(sym, action);
    let mut guard = state.testnet_failed_bar_guard.write().await;
    if guard.len() >= MAX_TESTNET_FAILED_BAR_ENTRIES && !guard.contains_key(&key) {
        if let Some(oldest_key) = guard
            .iter()
            .min_by_key(|(_, ts)| **ts)
            .map(|(k, _)| k.clone())
        {
            guard.remove(&oldest_key);
        }
    }
    guard.insert(key, bar_open_time_ms);
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn should_skip_failed_testnet_bar(
    state: &Arc<AppCoreState>,
    sym: &str,
    bar_open_time_ms: i64,
) -> bool {
    should_skip_failed_testnet_bar_action(state, sym, "entry", bar_open_time_ms).await
}

#[allow(clippy::too_many_arguments)]
async fn maybe_sync_closed_other_symbols_to_testnet(
    state: &Arc<AppCoreState>,
    futures_client: &FuturesMarketClient,
    cfg: &StrategyConfig,
    tn_creds: Option<(&str, &str)>,
    testnet_base_url: Option<&str>,
    other_syms: &[String],
    expected_epoch: Option<u64>,
) {
    if other_syms.is_empty() || should_abort_testnet_sync(state, expected_epoch).await {
        return;
    }
    if cfg.mode != ExecutionMode::BinanceTestnet || state.is_sandbox() {
        return;
    }
    let Some((k, s)) = tn_creds else {
        return;
    };
    let mut specs = HashMap::new();
    for other in other_syms {
        specs.insert(
            other.to_ascii_uppercase(),
            futures_client.get_or_fetch_spec(other).await,
        );
    }
    if should_abort_testnet_sync(state, expected_epoch).await {
        return;
    }
    let proxy_mode = state
        .get_settings_sync()
        .map(|s| s.proxy_mode)
        .unwrap_or_default();
    match TestnetExecutor::new_with_proxy_async(testnet_base_url, &proxy_mode).await {
        Ok(exec) => {
            let Some(close_res) = run_until_strategy_epoch_change(
                state,
                expected_epoch,
                exec.close_symbols_detailed(k, s, other_syms, &specs),
            )
            .await
            else {
                return;
            };
            match close_res {
                Ok(actions) => {
                    for act in actions {
                        state.append_strategy_log("INFO", "SYSTEM", act).await;
                    }
                    if !epoch_stale(state, expected_epoch) {
                        let _op_guard = state.strategy_op_lock.lock().await;
                        if !epoch_stale(state, expected_epoch) {
                            let mut paper = state.paper_portfolio.write().await;
                            paper.remove_pending_testnet_closes(other_syms);
                        }
                    }
                }
                Err(err) => {
                    if is_testnet_rate_limit_msg(&err.message) {
                        state
                            .strategy_testnet_rate_limited
                            .store(true, Ordering::SeqCst);
                    }
                    for act in err.actions {
                        state.append_strategy_log("INFO", "SYSTEM", act).await;
                    }
                    state
                        .append_strategy_log(
                            "ERROR",
                            "SYSTEM",
                            format!("Testnet 组合熔断联动平仓同步失败: {}", err.message),
                        )
                        .await;
                    if !epoch_stale(state, expected_epoch) {
                        let _op_guard = state.strategy_op_lock.lock().await;
                        if !epoch_stale(state, expected_epoch) {
                            let mut paper = state.paper_portfolio.write().await;
                            let failed_syms: Vec<String> = if err.failed_symbols.is_empty() {
                                other_syms.to_vec()
                            } else {
                                err.failed_symbols
                            };
                            let failed_set: HashSet<String> = failed_syms
                                .iter()
                                .map(|sym| sym.trim().to_ascii_uppercase())
                                .collect();
                            let succeeded_syms: Vec<String> = other_syms
                                .iter()
                                .filter(|sym| !failed_set.contains(&sym.trim().to_ascii_uppercase()))
                                .cloned()
                                .collect();
                            paper.remove_pending_testnet_closes(&succeeded_syms);
                            paper.queue_pending_testnet_closes(&failed_syms);
                            let safe_err = bcm_core::sanitize_error_for_ui(&err.message);
                            paper.trigger_persistent_circuit_breaker(format!(
                                "Testnet 组合平仓同步失败，请核对测试网持仓: {safe_err}"
                            ));
                        }
                    }
                }
            }
        }
        Err(err) => {
            state
                .append_strategy_log(
                    "ERROR",
                    "SYSTEM",
                    format!("Testnet 执行器初始化失败（组合联动平仓）: {err}"),
                )
                .await;
            if !epoch_stale(state, expected_epoch) {
                let _op_guard = state.strategy_op_lock.lock().await;
                if !epoch_stale(state, expected_epoch) {
                    let mut paper = state.paper_portfolio.write().await;
                    paper.queue_pending_testnet_closes(other_syms);
                    let safe_err = bcm_core::sanitize_error_for_ui(&err);
                    paper.trigger_persistent_circuit_breaker(format!(
                        "Testnet 组合平仓同步失败，请核对测试网持仓: {safe_err}"
                    ));
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_testnet_order_failure(
    state: &Arc<AppCoreState>,
    sym: &str,
    action: &str,
    err: TestnetOrderError,
    prev_pos: Option<&AutoPosition>,
    prev_available_margin: f64,
    prev_unpnl_in_avail: f64,
    after_pos: &AutoPosition,
    bar_open_time_ms: i64,
    now_ms: i64,
    expected_epoch: Option<u64>,
) {
    handle_testnet_order_failure_inner(
        state,
        sym,
        action,
        err,
        prev_pos,
        prev_available_margin,
        prev_unpnl_in_avail,
        after_pos,
        bar_open_time_ms,
        now_ms,
        expected_epoch,
        false,
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn handle_testnet_order_failure_inner(
    state: &Arc<AppCoreState>,
    sym: &str,
    action: &str,
    err: TestnetOrderError,
    prev_pos: Option<&AutoPosition>,
    prev_available_margin: f64,
    prev_unpnl_in_avail: f64,
    after_pos: &AutoPosition,
    bar_open_time_ms: i64,
    now_ms: i64,
    expected_epoch: Option<u64>,
    preserve_2r_trade: bool,
) {
    let err_str = err.to_string();
    if is_testnet_rate_limit_msg(&err_str) {
        state
            .strategy_testnet_rate_limited
            .store(true, Ordering::SeqCst);
    }
    state
        .append_strategy_log("ERROR", sym, format!("Testnet 下单失败: {err_str}"))
        .await;
    if epoch_stale(state, expected_epoch) {
        state
            .append_strategy_log(
                "WARN",
                sym,
                "配置或账户状态已重置，跳过 Testnet 失败回滚写回以防覆盖新状态".into(),
            )
            .await;
        return;
    }
    match err {
        TestnetOrderError::InvalidInput(_) | TestnetOrderError::EntryRejected(_) => {
            mark_failed_testnet_bar_action(state, sym, action, bar_open_time_ms).await;
            {
                let _op_guard = state.strategy_op_lock.lock().await;
                if epoch_stale(state, expected_epoch) {
                    return;
                }
                let mut paper = state.paper_portfolio.write().await;
                if let Some(prev) = prev_pos {
                    if preserve_2r_trade {
                        paper.restore_position_snapshot_preserving_2r_with_unpnl(
                            prev,
                            prev_available_margin,
                            prev_unpnl_in_avail,
                        );
                    } else {
                        paper.restore_position_snapshot_with_unpnl(
                            prev,
                            prev_available_margin,
                            prev_unpnl_in_avail,
                            now_ms,
                        );
                    }
                } else {
                    paper.rollback_unfilled_open(sym);
                }
            }
            state
                .append_strategy_log(
                    "WARN",
                    sym,
                    "Testnet 下单未成交，已回滚模拟盘该步变动以保持持仓一致".into(),
                )
                .await;
        }
        TestnetOrderError::PartialReduceIncomplete { .. } => {
            let partial_fill = err.partial_reduce_fill();
            mark_failed_testnet_bar_action(state, sym, action, bar_open_time_ms).await;
            if let (Some(prev), Some((exec_qty, avg_px))) = (prev_pos, partial_fill) {
                {
                    let _op_guard = state.strategy_op_lock.lock().await;
                    if epoch_stale(state, expected_epoch) {
                        return;
                    }
                    let spec = bcm_core::default_symbol_trade_spec(sym);
                    let mut paper = state.paper_portfolio.write().await;
                    paper.apply_testnet_2r_reduce_fill(
                        sym,
                        prev,
                        prev_available_margin,
                        prev_unpnl_in_avail,
                        exec_qty,
                        avg_px,
                        &spec,
                        now_ms,
                    );
                    if let Some(p) = paper
                        .open_positions
                        .iter_mut()
                        .find(|p| p.symbol.eq_ignore_ascii_case(sym))
                    {
                        // Original protective STOP_MARKET remains active on Testnet until updated
                        p.stop_price = prev.stop_price;
                    }
                }
                persist_strategy_state_with_log(
                    state,
                    sym,
                    "Testnet 分片减仓部分成交状态写盘失败",
                )
                .await;
            }
        }
        TestnetOrderError::StopRejectedCompensated { close_avg_price, .. } => {
            mark_failed_testnet_bar_action(state, sym, action, bar_open_time_ms).await;
            let exact_exit_px = close_avg_price
                .as_deref()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|&p| p.is_finite() && p > 0.0);
            let fallback_px = if after_pos.mark_price.is_finite() && after_pos.mark_price > 0.0 {
                after_pos.mark_price
            } else {
                after_pos.entry_price
            };
            {
                let _op_guard = state.strategy_op_lock.lock().await;
                if epoch_stale(state, expected_epoch) {
                    return;
                }
                let mut paper = state.paper_portfolio.write().await;
                if let Some(exact_px) = exact_exit_px {
                    paper.close_symbol_position_exact_fill(
                        sym,
                        exact_px,
                        "Testnet 止损挂单失败并已补偿平仓",
                        now_ms,
                    );
                } else {
                    paper.close_symbol_position(
                        sym,
                        fallback_px,
                        "Testnet 止损挂单失败并已补偿平仓",
                        now_ms,
                    );
                }
            }
            state
                .append_strategy_log(
                    "WARN",
                    sym,
                    "Testnet 止损失败并已对该标的补偿平仓，模拟盘已同步平仓".into(),
                )
                .await;
        }
        TestnetOrderError::StopRejectedCompensationFailed { .. } => {
            {
                let _op_guard = state.strategy_op_lock.lock().await;
                if epoch_stale(state, expected_epoch) {
                    return;
                }
                let mut cfg_w = state.strategy_config.write().await;
                let mut paper = state.paper_portfolio.write().await;
                paper.kill_switch_triggered = true;
                paper.trigger_persistent_circuit_breaker(format!(
                    "Testnet {sym} 止损挂单与补偿平仓均失败，已紧急熔断停止自动托管"
                ));
                cfg_w.auto_enabled = false;
            }
            state
                .append_strategy_log(
                    "ERROR",
                    "SYSTEM",
                    format!(
                        "紧急熔断：Testnet {sym} 存在无止损裸奔持仓且补偿平仓失败，已停止自动托管，请立即人工检查平仓"
                    ),
                )
                .await;
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn sync_paper_action_to_testnet(
    state: &Arc<AppCoreState>,
    exec: &TestnetExecutor,
    api_key: &str,
    api_secret: &str,
    sym: &str,
    prev_pos: Option<&AutoPosition>,
    prev_available_margin: f64,
    spec: &SymbolTradeSpec,
    bar_open_time_ms: i64,
    now_ms: i64,
) {
    sync_paper_action_to_testnet_with_epoch(
        state,
        exec,
        api_key,
        api_secret,
        sym,
        prev_pos,
        prev_available_margin,
        spec,
        bar_open_time_ms,
        now_ms,
        None,
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn sync_paper_action_to_testnet_with_epoch(
    state: &Arc<AppCoreState>,
    exec: &TestnetExecutor,
    api_key: &str,
    api_secret: &str,
    sym: &str,
    prev_pos: Option<&AutoPosition>,
    prev_available_margin: f64,
    spec: &SymbolTradeSpec,
    bar_open_time_ms: i64,
    now_ms: i64,
    expected_epoch: Option<u64>,
) {
    let prev_unpnl = state.paper_portfolio.read().await.testnet_unpnl_in_avail;
    sync_paper_action_to_testnet_with_epoch_and_unpnl(
        state,
        exec,
        api_key,
        api_secret,
        sym,
        prev_pos,
        prev_available_margin,
        prev_unpnl,
        spec,
        bar_open_time_ms,
        now_ms,
        expected_epoch,
    )
    .await;
}

async fn log_testnet_tp_warning(
    state: &Arc<AppCoreState>,
    sym: &str,
    receipt: &TestnetOrderReceipt,
) {
    if let Some(ref tp_err) = receipt.tp_error {
        let id_ctx = if receipt.entry_order_id > 0 {
            format!("entryOrderId={}", receipt.entry_order_id)
        } else {
            format!(
                "stopId={}",
                receipt
                    .stop_order_id
                    .map_or_else(|| "-".into(), |id| id.to_string())
            )
        };
        state
            .append_strategy_log(
                "WARN",
                sym,
                format!(
                    "Testnet 止盈挂单(TAKE_PROFIT_MARKET)失败，持仓仍受硬止损保护 ({id_ctx}): {tp_err}"
                ),
            )
            .await;
    }
}

fn tp_prices_differ(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (None, None) => false,
        (Some(x), Some(y)) => (x - y).abs() > x.abs().max(y.abs()).min(1.0) * 1e-9,
        _ => true,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn sync_paper_action_to_testnet_with_epoch_and_unpnl(
    state: &Arc<AppCoreState>,
    exec: &TestnetExecutor,
    api_key: &str,
    api_secret: &str,
    sym: &str,
    prev_pos: Option<&AutoPosition>,
    prev_available_margin: f64,
    prev_unpnl_in_avail: f64,
    spec: &SymbolTradeSpec,
    bar_open_time_ms: i64,
    now_ms: i64,
    expected_epoch: Option<u64>,
) {
    let after_pos = {
        let _op_guard = state.strategy_op_lock.lock().await;
        if should_abort_testnet_sync(state, expected_epoch).await {
            return;
        }
        let paper = state.paper_portfolio.read().await;
        paper
            .open_positions
            .iter()
            .find(|p| p.symbol.eq_ignore_ascii_case(sym))
            .cloned()
    };

    match (prev_pos, after_pos) {
        (None, Some(pos)) => {
            let target_lev = pos.leverage.max(1);
            let Some(lev_res) = run_until_strategy_epoch_change(
                state,
                expected_epoch,
                exec.set_leverage(api_key, api_secret, sym, target_lev),
            )
            .await
            else {
                return;
            };
            let actual_lev = match lev_res {
                Ok(lev) => lev,
                Err(err) => {
                    handle_testnet_order_failure(
                        state,
                        sym,
                        "entry",
                        TestnetOrderError::EntryRejected(format!(
                            "同步杠杆 {target_lev}x 失败: {err}"
                        )),
                        None,
                        prev_available_margin,
                        prev_unpnl_in_avail,
                        &pos,
                        bar_open_time_ms,
                        now_ms,
                        expected_epoch,
                    )
                    .await;
                    return;
                }
            };
            if should_abort_testnet_sync(state, expected_epoch).await {
                return;
            }
            let cid = format!("bcm_{}_{}", sym.to_lowercase(), now_ms);
            let Some(place_res) = run_until_strategy_epoch_change(
                state,
                expected_epoch,
                exec.place_market_order_with_stop(
                    api_key,
                    api_secret,
                    &TestnetOrderRequest {
                        symbol: sym,
                        side: pos.side,
                        qty: pos.qty,
                        stop_price: pos.stop_price,
                        take_profit_price: pos.take_profit_price,
                        client_order_id: &cid,
                        spec: Some(spec),
                        reference_price: Some(pos.mark_price),
                    },
                ),
            )
            .await
            else {
                return;
            };
            match place_res {
                Ok(r) => {
                    if epoch_stale(state, expected_epoch) {
                        state
                            .append_strategy_log(
                                "WARN",
                                sym,
                                format!(
                                    "配置或账本在下单期间已变更，跳过 Testnet 开仓成交写回 (orderId={})",
                                    r.entry_order_id
                                ),
                            )
                            .await;
                        return;
                    }
                    let (protection_adjusted, adj_pos_opt, adj_avail, adj_unpnl) = {
                        let _op_guard = state.strategy_op_lock.lock().await;
                        if epoch_stale(state, expected_epoch) {
                            return;
                        }
                        let mut paper = state.paper_portfolio.write().await;
                        let adjusted = paper.apply_testnet_open_fill(
                            sym,
                            r.executed_qty,
                            r.avg_price,
                            actual_lev,
                        );
                        let adj_pos = paper
                            .open_positions
                            .iter()
                            .find(|p| p.symbol.eq_ignore_ascii_case(sym))
                            .cloned();
                        (
                            adjusted,
                            adj_pos,
                            paper.available_margin_usdt,
                            paper.testnet_unpnl_in_avail,
                        )
                    };
                    state
                        .append_strategy_log(
                            "INFO",
                            sym,
                            format!(
                                "Testnet 实盘模拟单成交: orderId={}, stopId={}, qty={}, avgPrice={}, lev={}x",
                                r.entry_order_id,
                                r.stop_order_id.map_or_else(|| "-".into(), |id| id.to_string()),
                                r.executed_qty,
                                bcm_core::format_smart_price(r.avg_price, None, Some(sym)),
                                actual_lev
                            ),
                        )
                        .await;
                    log_testnet_tp_warning(state, sym, &r).await;
                    if protection_adjusted {
                        if let Some(adj_pos) = adj_pos_opt {
                            if !should_abort_testnet_sync(state, expected_epoch).await {
                                let cid_adj = format!("bcm_adj_{}_{}", sym.to_lowercase(), now_ms);
                                let Some(adj_res) = run_until_strategy_epoch_change(
                                    state,
                                    expected_epoch,
                                    exec.replace_protective_stop(
                                        api_key,
                                        api_secret,
                                        &TestnetOrderRequest {
                                            symbol: sym,
                                            side: adj_pos.side,
                                            qty: adj_pos.qty,
                                            stop_price: adj_pos.stop_price,
                                            take_profit_price: adj_pos.take_profit_price,
                                            client_order_id: &cid_adj,
                                            spec: Some(spec),
                                            reference_price: None,
                                        },
                                    ),
                                )
                                .await
                                else {
                                    return;
                                };
                                match adj_res {
                                    Ok(r_adj) => {
                                        state
                                            .append_strategy_log(
                                                "INFO",
                                                sym,
                                                format!(
                                                    "按成交均价滑点校准 Testnet 止损/止盈挂单: stopId={}, stopPrice={}",
                                                    r_adj.stop_order_id.map_or_else(|| "-".into(), |id| id.to_string()),
                                                    bcm_core::format_smart_price(adj_pos.stop_price, None, Some(sym))
                                                ),
                                            )
                                            .await;
                                        log_testnet_tp_warning(state, sym, &r_adj).await;
                                    }
                                    Err(err) => {
                                        handle_testnet_order_failure(
                                            state,
                                            sym,
                                            "stop",
                                            err,
                                            Some(&adj_pos),
                                            adj_avail,
                                            adj_unpnl,
                                            &adj_pos,
                                            bar_open_time_ms,
                                            now_ms,
                                            expected_epoch,
                                        )
                                        .await;
                                    }
                                }
                            }
                        }
                    }
                }
                Err(err) => {
                    handle_testnet_order_failure(
                        state,
                        sym,
                        "entry",
                        err,
                        None,
                        prev_available_margin,
                        prev_unpnl_in_avail,
                        &pos,
                        bar_open_time_ms,
                        now_ms,
                        expected_epoch,
                    )
                    .await;
                }
            }
        }
        (Some(prev), Some(after))
            if !prev.partial_taken && after.partial_taken && after.pyramid_count > prev.pyramid_count =>
        {
            if let Some((half_qty, rem_qty)) = compute_partial_2r_split(prev.qty, spec) {
                // Same-bar 2R partial reduce + pyramid add: execute both legs sequentially instead of net diff!
                let cid_2r = format!("bcm_2r_{}_{}", sym.to_lowercase(), now_ms);
                let Some(res_2r) = run_until_strategy_epoch_change(
                    state,
                    expected_epoch,
                    exec.reduce_position_with_stop(
                        api_key,
                        api_secret,
                        &TestnetOrderRequest {
                            symbol: sym,
                            side: after.side,
                            qty: half_qty,
                            stop_price: after.stop_price,
                            take_profit_price: after.take_profit_price,
                            client_order_id: &cid_2r,
                            spec: Some(spec),
                            reference_price: None,
                        },
                        rem_qty,
                    ),
                )
                .await
                else {
                    return;
                };
                match res_2r {
                    Ok(r_2r) => {
                        if epoch_stale(state, expected_epoch) {
                            return;
                        }
                        let (post_2r_prev_opt, post_2r_avail, post_2r_unpnl) = {
                            let _op_guard = state.strategy_op_lock.lock().await;
                            if epoch_stale(state, expected_epoch) {
                                return;
                            }
                            let mut paper = state.paper_portfolio.write().await;
                            paper.apply_testnet_2r_reduce_fill(
                                sym,
                                prev,
                                prev_available_margin,
                                prev_unpnl_in_avail,
                                r_2r.executed_qty,
                                r_2r.avg_price,
                                spec,
                                now_ms,
                            );
                            (
                                paper
                                    .open_positions
                                    .iter()
                                    .find(|p| p.symbol.eq_ignore_ascii_case(sym))
                                    .cloned(),
                                paper.available_margin_usdt,
                                paper.testnet_unpnl_in_avail,
                            )
                        };
                        persist_strategy_state_with_log(
                            state,
                            sym,
                            "Testnet 2R 减半成交写盘失败",
                        )
                        .await;
                        state
                            .append_strategy_log(
                                "INFO",
                                sym,
                                format!(
                                    "Testnet 同柱 2R 减半平仓成交: orderId={}, reduceQty={}, avgPrice={}",
                                    r_2r.entry_order_id,
                                    r_2r.executed_qty,
                                    bcm_core::format_smart_price(r_2r.avg_price, None, Some(sym))
                                ),
                            )
                            .await;
                        log_testnet_tp_warning(state, sym, &r_2r).await;
                        let Some(post_2r_prev) = post_2r_prev_opt else {
                            return;
                        };
                        let actual_rem = post_2r_prev.qty;
                        let add_qty = ((after.qty - actual_rem).max(0.0) * 1e10).round() / 1e10;
                        if add_qty > 1e-9 && !should_abort_testnet_sync(state, expected_epoch).await {
                            let target_lev = after.leverage.max(1);
                            let Some(lev_res) = run_until_strategy_epoch_change(
                                state,
                                expected_epoch,
                                exec.set_leverage(api_key, api_secret, sym, target_lev),
                            )
                            .await
                            else {
                                return;
                            };
                            let actual_lev = match lev_res {
                                Ok(lev) => lev,
                                Err(err) => {
                                    handle_testnet_order_failure_inner(
                                        state,
                                        sym,
                                        "entry",
                                        TestnetOrderError::EntryRejected(format!(
                                            "同步杠杆 {target_lev}x 失败: {err}"
                                        )),
                                        Some(&post_2r_prev),
                                        post_2r_avail,
                                        post_2r_unpnl,
                                        &after,
                                        bar_open_time_ms,
                                        now_ms,
                                        expected_epoch,
                                        true,
                                    )
                                    .await;
                                    return;
                                }
                            };
                            if should_abort_testnet_sync(state, expected_epoch).await {
                                return;
                            }
                            let cid_pyr = format!("bcm_pyr_{}_{}", sym.to_lowercase(), now_ms);
                            let Some(pyr_res) = run_until_strategy_epoch_change(
                                state,
                                expected_epoch,
                                exec.place_pyramid_add_with_stop(
                                    api_key,
                                    api_secret,
                                    &TestnetOrderRequest {
                                        symbol: sym,
                                        side: after.side,
                                        qty: add_qty,
                                        stop_price: after.stop_price,
                                        take_profit_price: after.take_profit_price,
                                        client_order_id: &cid_pyr,
                                        spec: Some(spec),
                                        reference_price: Some(after.mark_price),
                                    },
                                    actual_rem,
                                ),
                            )
                            .await
                            else {
                                return;
                            };
                            match pyr_res {
                                Ok(r_pyr) => {
                                    if !epoch_stale(state, expected_epoch) {
                                        let _op_guard = state.strategy_op_lock.lock().await;
                                        if !epoch_stale(state, expected_epoch) {
                                            let mut paper = state.paper_portfolio.write().await;
                                            paper.apply_testnet_pyramid_fill(
                                                sym,
                                                &post_2r_prev,
                                                post_2r_avail,
                                                r_pyr.executed_qty,
                                                r_pyr.avg_price,
                                                actual_lev,
                                                spec,
                                            );
                                            if let Some(p) = paper
                                                .open_positions
                                                .iter_mut()
                                                .find(|p| p.symbol.eq_ignore_ascii_case(sym))
                                            {
                                                p.partial_taken = true;
                                                p.pyramid_count = after.pyramid_count;
                                                p.stop_price = after.stop_price;
                                                p.take_profit_price = after.take_profit_price;
                                            }
                                            paper.refresh_all_cross_liq_prices();
                                        }
                                    }
                                    state
                                        .append_strategy_log(
                                            "INFO",
                                            sym,
                                            format!(
                                                "Testnet 同柱加码成交: orderId={}, addQty={}, avgPrice={}",
                                                r_pyr.entry_order_id,
                                                r_pyr.executed_qty,
                                                bcm_core::format_smart_price(r_pyr.avg_price, None, Some(sym))
                                            ),
                                        )
                                        .await;
                                    log_testnet_tp_warning(state, sym, &r_pyr).await;
                                }
                                Err(err) => {
                                    handle_testnet_order_failure_inner(
                                        state,
                                        sym,
                                        "entry",
                                        err,
                                        Some(&post_2r_prev),
                                        post_2r_avail,
                                        post_2r_unpnl,
                                        &after,
                                        bar_open_time_ms,
                                        now_ms,
                                        expected_epoch,
                                        true,
                                    )
                                    .await;
                                }
                            }
                        }
                    }
                    Err(err) => {
                        handle_testnet_order_failure(
                            state,
                            sym,
                            "partial2r",
                            err,
                            Some(prev),
                            prev_available_margin,
                            prev_unpnl_in_avail,
                            &after,
                            bar_open_time_ms,
                            now_ms,
                            expected_epoch,
                        )
                        .await;
                    }
                }
            } else {
                // Position < 2 * eff_min_qty: paper skipped 2R partial close and set partial_taken=true;
                // proceed directly with pyramid add + stop/TP sync without emitting an illegal < min_qty reduce.
                let add_qty = ((after.qty - prev.qty).max(0.0) * 1e10).round() / 1e10;
                if add_qty > 1e-9 && !should_abort_testnet_sync(state, expected_epoch).await {
                    let target_lev = after.leverage.max(1);
                    let Some(lev_res) = run_until_strategy_epoch_change(
                        state,
                        expected_epoch,
                        exec.set_leverage(api_key, api_secret, sym, target_lev),
                    )
                    .await
                    else {
                        return;
                    };
                    let actual_lev = match lev_res {
                        Ok(lev) => lev,
                        Err(err) => {
                            handle_testnet_order_failure(
                                state,
                                sym,
                                "entry",
                                TestnetOrderError::EntryRejected(format!(
                                    "同步杠杆 {target_lev}x 失败: {err}"
                                )),
                                Some(prev),
                                prev_available_margin,
                                prev_unpnl_in_avail,
                                &after,
                                bar_open_time_ms,
                                now_ms,
                                expected_epoch,
                            )
                            .await;
                            return;
                        }
                    };
                    if should_abort_testnet_sync(state, expected_epoch).await {
                        return;
                    }
                    let cid_pyr = format!("bcm_pyr_{}_{}", sym.to_lowercase(), now_ms);
                    let Some(pyr_res) = run_until_strategy_epoch_change(
                        state,
                        expected_epoch,
                        exec.place_pyramid_add_with_stop(
                            api_key,
                            api_secret,
                            &TestnetOrderRequest {
                                symbol: sym,
                                side: after.side,
                                qty: add_qty,
                                stop_price: after.stop_price,
                                take_profit_price: after.take_profit_price,
                                client_order_id: &cid_pyr,
                                spec: Some(spec),
                                reference_price: Some(after.mark_price),
                            },
                            prev.qty,
                        ),
                    )
                    .await
                    else {
                        return;
                    };
                    match pyr_res {
                        Ok(r_pyr) => {
                            if !epoch_stale(state, expected_epoch) {
                                let _op_guard = state.strategy_op_lock.lock().await;
                                if !epoch_stale(state, expected_epoch) {
                                    let mut paper = state.paper_portfolio.write().await;
                                    paper.apply_testnet_pyramid_fill(
                                        sym,
                                        prev,
                                        prev_available_margin,
                                        r_pyr.executed_qty,
                                        r_pyr.avg_price,
                                        actual_lev,
                                        spec,
                                    );
                                    if let Some(p) = paper
                                        .open_positions
                                        .iter_mut()
                                        .find(|p| p.symbol.eq_ignore_ascii_case(sym))
                                    {
                                        p.partial_taken = true;
                                        p.pyramid_count = after.pyramid_count;
                                        p.stop_price = after.stop_price;
                                        p.take_profit_price = after.take_profit_price;
                                    }
                                    paper.refresh_all_cross_liq_prices();
                                }
                            }
                            state
                                .append_strategy_log(
                                    "INFO",
                                    sym,
                                    format!(
                                        "Testnet 同柱 2R 保本（不可拆单）+ 加码成交: orderId={}, addQty={}, avgPrice={}",
                                        r_pyr.entry_order_id,
                                        r_pyr.executed_qty,
                                        bcm_core::format_smart_price(r_pyr.avg_price, None, Some(sym))
                                    ),
                                )
                                .await;
                            log_testnet_tp_warning(state, sym, &r_pyr).await;
                        }
                        Err(err) => {
                            handle_testnet_order_failure(
                                state,
                                sym,
                                "entry",
                                err,
                                Some(prev),
                                prev_available_margin,
                                prev_unpnl_in_avail,
                                &after,
                                bar_open_time_ms,
                                now_ms,
                                expected_epoch,
                            )
                            .await;
                        }
                    }
                } else {
                    let cid = format!("bcm_sl_{}_{}", sym.to_lowercase(), now_ms);
                    let Some(stop_res) = run_until_strategy_epoch_change(
                        state,
                        expected_epoch,
                        exec.replace_protective_stop(
                            api_key,
                            api_secret,
                            &TestnetOrderRequest {
                                symbol: sym,
                                side: after.side,
                                qty: after.qty,
                                stop_price: after.stop_price,
                                take_profit_price: after.take_profit_price,
                                client_order_id: &cid,
                                spec: Some(spec),
                                reference_price: None,
                            },
                        ),
                    )
                    .await
                    else {
                        return;
                    };
                    if let Err(err) = stop_res {
                        handle_testnet_order_failure(
                            state,
                            sym,
                            "stop",
                            err,
                            Some(prev),
                            prev_available_margin,
                            prev_unpnl_in_avail,
                            &after,
                            bar_open_time_ms,
                            now_ms,
                            expected_epoch,
                        )
                        .await;
                    }
                }
            }
        }
        (Some(prev), Some(after)) if after.qty > prev.qty + 1e-9 => {
            let target_lev = after.leverage.max(1);
            let Some(lev_res) = run_until_strategy_epoch_change(
                state,
                expected_epoch,
                exec.set_leverage(api_key, api_secret, sym, target_lev),
            )
            .await
            else {
                return;
            };
            let actual_lev = match lev_res {
                Ok(lev) => lev,
                Err(err) => {
                    handle_testnet_order_failure(
                        state,
                        sym,
                        "entry",
                        TestnetOrderError::EntryRejected(format!(
                            "同步杠杆 {target_lev}x 失败: {err}"
                        )),
                        Some(prev),
                        prev_available_margin,
                        prev_unpnl_in_avail,
                        &after,
                        bar_open_time_ms,
                        now_ms,
                        expected_epoch,
                    )
                    .await;
                    return;
                }
            };
            if should_abort_testnet_sync(state, expected_epoch).await {
                return;
            }
            let add_qty = ((after.qty - prev.qty).max(0.0) * 1e10).round() / 1e10;
            let cid = format!("bcm_pyr_{}_{}", sym.to_lowercase(), now_ms);
            let Some(pyr_res) = run_until_strategy_epoch_change(
                state,
                expected_epoch,
                exec.place_pyramid_add_with_stop(
                    api_key,
                    api_secret,
                    &TestnetOrderRequest {
                        symbol: sym,
                        side: after.side,
                        qty: add_qty,
                        stop_price: after.stop_price,
                        take_profit_price: after.take_profit_price,
                        client_order_id: &cid,
                        spec: Some(spec),
                        reference_price: Some(after.mark_price),
                    },
                    prev.qty,
                ),
            )
            .await
            else {
                return;
            };
            match pyr_res {
                Ok(r) => {
                    if epoch_stale(state, expected_epoch) {
                        state
                            .append_strategy_log(
                                "WARN",
                                sym,
                                format!(
                                    "配置或账本在加码期间已变更，跳过 Testnet 加码成交写回 (orderId={})",
                                    r.entry_order_id
                                ),
                            )
                            .await;
                        return;
                    }
                    {
                        let _op_guard = state.strategy_op_lock.lock().await;
                        if epoch_stale(state, expected_epoch) {
                            return;
                        }
                        let mut paper = state.paper_portfolio.write().await;
                        paper.apply_testnet_pyramid_fill(
                            sym,
                            prev,
                            prev_available_margin,
                            r.executed_qty,
                            r.avg_price,
                            actual_lev,
                            spec,
                        );
                    }
                    state
                        .append_strategy_log(
                            "INFO",
                            sym,
                            format!(
                                "Testnet 加码成交并更新硬止损: orderId={}, stopId={}, addQty={}, avgPrice={}, lev={}x",
                                r.entry_order_id,
                                r.stop_order_id.map_or_else(|| "-".into(), |id| id.to_string()),
                                r.executed_qty,
                                bcm_core::format_smart_price(r.avg_price, None, Some(sym)),
                                actual_lev
                            ),
                        )
                        .await;
                    log_testnet_tp_warning(state, sym, &r).await;
                }
                Err(err) => {
                    handle_testnet_order_failure(
                        state,
                        sym,
                        "entry",
                        err,
                        Some(prev),
                        prev_available_margin,
                        prev_unpnl_in_avail,
                        &after,
                        bar_open_time_ms,
                        now_ms,
                        expected_epoch,
                    )
                    .await;
                }
            }
        }
        (Some(prev), Some(after)) if after.qty + 1e-9 < prev.qty => {
            let reduce_qty = ((prev.qty - after.qty).max(0.0) * 1e10).round() / 1e10;
            let cid = format!("bcm_2r_{}_{}", sym.to_lowercase(), now_ms);
            let Some(reduce_res) = run_until_strategy_epoch_change(
                state,
                expected_epoch,
                exec.reduce_position_with_stop(
                    api_key,
                    api_secret,
                    &TestnetOrderRequest {
                        symbol: sym,
                        side: after.side,
                        qty: reduce_qty,
                        stop_price: after.stop_price,
                        take_profit_price: after.take_profit_price,
                        client_order_id: &cid,
                        spec: Some(spec),
                        reference_price: None,
                    },
                    after.qty,
                ),
            )
            .await
            else {
                return;
            };
            match reduce_res {
                Ok(r) => {
                    if !epoch_stale(state, expected_epoch) {
                        {
                            let _op_guard = state.strategy_op_lock.lock().await;
                            if !epoch_stale(state, expected_epoch) {
                                let mut paper = state.paper_portfolio.write().await;
                                paper.apply_testnet_2r_reduce_fill(
                                    sym,
                                    prev,
                                    prev_available_margin,
                                    prev_unpnl_in_avail,
                                    r.executed_qty,
                                    r.avg_price,
                                    spec,
                                    now_ms,
                                );
                            }
                        }
                        persist_strategy_state_with_log(
                            state,
                            sym,
                            "Testnet 2R 减半成交写盘失败",
                        )
                        .await;
                    }
                    state
                        .append_strategy_log(
                            "INFO",
                            sym,
                            format!(
                                "Testnet 2R 减半平仓并更新保本止损: orderId={}, stopId={}, reduceQty={}, avgPrice={}",
                                r.entry_order_id,
                                r.stop_order_id.map_or_else(|| "-".into(), |id| id.to_string()),
                                r.executed_qty,
                                bcm_core::format_smart_price(r.avg_price, None, Some(sym))
                            ),
                        )
                        .await;
                    log_testnet_tp_warning(state, sym, &r).await;
                }
                Err(err) => {
                    handle_testnet_order_failure(
                        state,
                        sym,
                        "partial2r",
                        err,
                        Some(prev),
                        prev_available_margin,
                        prev_unpnl_in_avail,
                        &after,
                        bar_open_time_ms,
                        now_ms,
                        expected_epoch,
                    )
                    .await;
                }
            }
        }
        (Some(prev), Some(after))
            if (after.stop_price - prev.stop_price).abs()
                > after.stop_price.abs().max(prev.stop_price.abs()).min(1.0) * 1e-9
                || tp_prices_differ(prev.take_profit_price, after.take_profit_price) =>
        {
            let cid = format!("bcm_sl_{}_{}", sym.to_lowercase(), now_ms);
            let Some(stop_res) = run_until_strategy_epoch_change(
                state,
                expected_epoch,
                exec.replace_protective_stop(
                    api_key,
                    api_secret,
                    &TestnetOrderRequest {
                        symbol: sym,
                        side: after.side,
                        qty: after.qty,
                        stop_price: after.stop_price,
                        take_profit_price: after.take_profit_price,
                        client_order_id: &cid,
                        spec: Some(spec),
                        reference_price: None,
                    },
                ),
            )
            .await
            else {
                return;
            };
            match stop_res {
                Ok(r) => {
                    state
                        .append_strategy_log(
                            "INFO",
                            sym,
                            format!(
                                "Testnet 保护止损已更新: stopId={}, stopPrice={}",
                                r.stop_order_id.map_or_else(|| "-".into(), |id| id.to_string()),
                                bcm_core::format_smart_price(after.stop_price, None, Some(sym))
                            ),
                        )
                        .await;
                    log_testnet_tp_warning(state, sym, &r).await;
                }
                Err(err) => {
                    handle_testnet_order_failure(
                        state,
                        sym,
                        "stop",
                        err,
                        Some(prev),
                        prev_available_margin,
                        prev_unpnl_in_avail,
                        &after,
                        bar_open_time_ms,
                        now_ms,
                        expected_epoch,
                    )
                    .await;
                }
            }
        }
        (Some(prev), None) => {
            let mut specs = HashMap::new();
            specs.insert(sym.to_ascii_uppercase(), spec.clone());
            let Some(close_res) = run_until_strategy_epoch_change(
                state,
                expected_epoch,
                exec.close_symbol_side_with_fills(api_key, api_secret, sym, Some(prev.side), &specs),
            )
            .await
            else {
                return;
            };
            match close_res {
                Ok((actions, fills)) => {
                    for act in actions {
                        state.append_strategy_log("INFO", sym, act).await;
                    }
                    if let Some(fill) = fills
                        .into_iter()
                        .find(|f| f.avg_price.is_finite() && f.avg_price > 0.0)
                    {
                        if !epoch_stale(state, expected_epoch) {
                            let _op_guard = state.strategy_op_lock.lock().await;
                            if !epoch_stale(state, expected_epoch) {
                                let mut paper = state.paper_portfolio.write().await;
                                paper.apply_testnet_close_fill(sym, prev, fill.avg_price, now_ms);
                            }
                        }
                    }
                }
                Err(err) => {
                    if is_testnet_rate_limit_msg(&err.message) {
                        state
                            .strategy_testnet_rate_limited
                            .store(true, Ordering::SeqCst);
                    }
                    for act in err.actions {
                        state.append_strategy_log("INFO", sym, act).await;
                    }
                    state
                        .append_strategy_log(
                            "ERROR",
                            sym,
                            format!(
                                "Testnet 平仓同步失败，已加入待重试平仓队列（不波及其他持仓）: {}",
                                err.message
                            ),
                        )
                        .await;
                    if !epoch_stale(state, expected_epoch) {
                        let _op_guard = state.strategy_op_lock.lock().await;
                        if !epoch_stale(state, expected_epoch) {
                            let mut paper = state.paper_portfolio.write().await;
                            let upper = sym.to_ascii_uppercase();
                            if !paper.pending_testnet_closes.contains(&upper) {
                                paper.pending_testnet_closes.push(upper);
                            }
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

fn should_emit_meme_mtm_update(
    dirty: bool,
    prev_err: Option<&str>,
    next_err: Option<&str>,
) -> bool {
    dirty || prev_err != next_err || next_err.is_some()
}

pub async fn run_meme_radar_cycle(app: &AppHandle, state: &Arc<AppCoreState>) -> Option<Duration> {
    run_meme_radar_cycle_with_urls(Some(app), state, None, None, None).await
}

async fn log_missing_meme_mtm_if_needed(state: &Arc<AppCoreState>, missing_keys: &[String]) {
    if missing_keys.is_empty() {
        return;
    }
    let recently_logged = {
        let logs = state.strategy_logs.read().await;
        logs.iter()
            .take(8)
            .any(|l| l.symbol == "MEME" && l.message.contains("MTM 价格暂缺"))
    };
    if !recently_logged {
        let preview: Vec<&str> = missing_keys.iter().take(3).map(String::as_str).collect();
        state
            .append_strategy_log(
                "WARN",
                "MEME",
                format!(
                    "部分金狗持仓 MTM 价格暂缺（{} 个: {}），本轮维持上次已知估值，请留意流动性或限流状态",
                    missing_keys.len(),
                    preview.join(", ")
                ),
            )
            .await;
    }
}

pub(crate) async fn run_meme_radar_cycle_with_urls(
    app: Option<&AppHandle>,
    state: &Arc<AppCoreState>,
    dex_base: Option<&str>,
    rugcheck_base: Option<&str>,
    goplus_base: Option<&str>,
) -> Option<Duration> {
    if state.is_sandbox() {
        return None;
    }
    let start_epoch = state.meme_epoch.load(Ordering::SeqCst);
    let start_scan_seq = state.meme_scan_seq.load(Ordering::SeqCst);
    let cfg = state.meme_sniper_config.read().await.clone().sanitize();
    let price_pairs = state.meme_open_price_pairs().await;
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let proxy_mode = state
        .get_settings_sync()
        .map(|s| s.proxy_mode)
        .unwrap_or_default();

    if !cfg.auto_scan_enabled {
        if price_pairs.is_empty() {
            return None;
        }
        let price_report = match dex_base {
            Some(base) => {
                fetch_token_prices_usd_with_report_and_proxy(&price_pairs, base, &proxy_mode).await
            }
            None => fetch_token_prices_usd_with_report_proxy(&price_pairs, &proxy_mode).await,
        };
        if state.meme_epoch.load(Ordering::SeqCst) != start_epoch {
            return None;
        }
        if let Some(ref price_err) = price_report.error {
            let recently_logged = {
                let logs = state.strategy_logs.read().await;
                logs.iter()
                    .take(8)
                    .any(|l| l.symbol == "MEME" && l.message.contains("MTM 链上报价异常"))
            };
            if !recently_logged {
                state
                    .append_strategy_log(
                        "WARN",
                        "MEME",
                        format!("金狗持仓 MTM 链上报价异常: {price_err}"),
                    )
                    .await;
            }
        }
        log_missing_meme_mtm_if_needed(state, &price_report.missing_keys).await;
        let sanitized_err = price_report
            .error
            .as_deref()
            .map(bcm_core::sanitize_error_for_ui);
        let (apply_res, should_emit) = {
            let _cycle_guard = state.meme_cycle_lock.lock().await;
            if state.meme_epoch.load(Ordering::SeqCst) != start_epoch {
                return None;
            }
            let prev_err = state.meme_last_error.read().await.clone();
            if state.meme_scan_seq.load(Ordering::SeqCst) == start_scan_seq {
                *state.meme_last_error.write().await = sanitized_err.clone();
            }
            let res = state
                .apply_meme_mtm_only_outcome(price_report.prices, now_ms, Some(start_epoch))
                .await;
            let emit_needed = match &res {
                Ok(dirty) => should_emit_meme_mtm_update(
                    *dirty,
                    prev_err.as_deref(),
                    sanitized_err.as_deref(),
                ),
                Err(_) => false,
            };
            (res, emit_needed)
        };
        match apply_res {
            Ok(_) => {
                if should_emit {
                    if let Some(handle) = app {
                        let snapshot = state.get_meme_radar_dashboard_state().await;
                        let _ = handle.emit("meme-radar-updated", &snapshot);
                    }
                }
            }
            Err(err) => {
                eprintln!("[bcm-app] meme_radar_cycle mtm-only error: {err}");
                bcm_storage::log_event(
                    bcm_storage::LogLevel::Error,
                    "meme_radar",
                    &format!("mtm-only cycle error: {err}"),
                );
            }
        }
        if let Some(secs) = price_report.rate_limited_retry_secs {
            state
                .append_strategy_log(
                    "WARN",
                    "MEME",
                    format!("DexScreener 持仓估价触发 HTTP 429 限流，扫链后台退避 {secs}s"),
                )
                .await;
            return Some(Duration::from_secs(secs));
        }
        return None;
    }

    let price_report = if price_pairs.is_empty() {
        MtmPriceFetchResult::default()
    } else {
        match dex_base {
            Some(base) => {
                fetch_token_prices_usd_with_report_and_proxy(&price_pairs, base, &proxy_mode).await
            }
            None => fetch_token_prices_usd_with_report_proxy(&price_pairs, &proxy_mode).await,
        }
    };
    if let Some(secs) = price_report.rate_limited_retry_secs {
        {
            let _cycle_guard = state.meme_cycle_lock.lock().await;
            if state.meme_epoch.load(Ordering::SeqCst) == start_epoch
                && state.meme_scan_seq.load(Ordering::SeqCst) == start_scan_seq
            {
                let _ = state
                    .apply_meme_mtm_only_outcome(price_report.prices, now_ms, Some(start_epoch))
                    .await;
                if let Some(ref price_err) = price_report.error {
                    *state.meme_last_error.write().await =
                        Some(bcm_core::sanitize_error_for_ui(price_err));
                }
            }
        }
        if let Some(handle) = app {
            let snapshot = state.get_meme_radar_dashboard_state().await;
            let _ = handle.emit("meme-radar-updated", &snapshot);
        }
        state
            .append_strategy_log(
                "WARN",
                "MEME",
                format!("DexScreener 持仓估价触发 HTTP 429 限流，跳过本轮扫链并退避 {secs}s"),
            )
            .await;
        return Some(Duration::from_secs(secs));
    }
    let scan_outcome = match (dex_base, rugcheck_base, goplus_base) {
        (Some(d), Some(r), Some(g)) => {
            scan_golden_dogs_with_report_and_proxy(cfg.chain, &cfg, now_ms, d, r, g, &proxy_mode)
                .await
        }
        _ => scan_golden_dogs_with_report_proxy(cfg.chain, &cfg, now_ms, &proxy_mode).await,
    };
    if state.meme_epoch.load(Ordering::SeqCst) != start_epoch {
        return None;
    }
    if let Some(ref price_err) = price_report.error {
        let recently_logged = {
            let logs = state.strategy_logs.read().await;
            logs.iter()
                .take(8)
                .any(|l| l.symbol == "MEME" && l.message.contains("MTM 链上报价异常"))
        };
        if !recently_logged {
            state
                .append_strategy_log(
                    "WARN",
                    "MEME",
                    format!("金狗持仓 MTM 链上报价异常: {price_err}"),
                )
                .await;
        }
    }
    let mut missing_keys = price_report.missing_keys;
    if let Ok(ref cands) = scan_outcome.result {
        missing_keys.retain(|k| {
            !cands.iter().any(|c| {
                c.price_usd.is_finite()
                    && c.price_usd > 0.0
                    && chain_address_key(&c.chain, &c.token_address) == *k
            })
        });
    }
    log_missing_meme_mtm_if_needed(state, &missing_keys).await;

    {
        let _cycle_guard = state.meme_cycle_lock.lock().await;
        if state.meme_epoch.load(Ordering::SeqCst) != start_epoch
            || state.meme_scan_seq.load(Ordering::SeqCst) != start_scan_seq
        {
            return None;
        }
        if let Err(err) = state
            .apply_meme_scan_outcome(
                &cfg,
                scan_outcome.result,
                price_report.prices,
                now_ms,
                Some(start_epoch),
            )
            .await
        {
            eprintln!("[bcm-app] meme_radar_cycle outcome error: {err}");
            bcm_storage::log_event(
                bcm_storage::LogLevel::Error,
                "meme_radar",
                &format!("outcome cycle error: {err}"),
            );
        } else if let Some(price_err) = price_report.error {
            *state.meme_last_error.write().await = Some(bcm_core::sanitize_error_for_ui(&price_err));
        }
    }
    if let Some(handle) = app {
        let snapshot = state.get_meme_radar_dashboard_state().await;
        let _ = handle.emit("meme-radar-updated", &snapshot);
    }
    let backoff_secs = [
        price_report.rate_limited_retry_secs,
        scan_outcome.rate_limited_retry_secs,
    ]
    .into_iter()
    .flatten()
    .max();
    if let Some(secs) = backoff_secs {
        state
            .append_strategy_log(
                "WARN",
                "MEME",
                format!("DexScreener 扫链触发 HTTP 429 限流，后台轮询已退避 {secs}s"),
            )
            .await;
    }
    backoff_secs.map(Duration::from_secs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bcm_core::{default_symbol_trade_spec, PositionSideLabel};
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn sample_position(symbol: &str) -> AutoPosition {
        AutoPosition {
            symbol: symbol.into(),
            side: PositionSideLabel::Long,
            qty: 0.05,
            entry_price: 50_000.0,
            mark_price: 50_100.0,
            initial_stop: 49_000.0,
            stop_price: 49_000.0,
            take_profit_price: None,
            liquidation_price: 40_000.0,
            leverage: 5,
            margin_used_usdt: 500.0,
            unrealized_pnl_usdt: 5.0,
            pyramid_count: 0,
            partial_taken: false,
            opened_at_ms: 1_000,
            entry_fee_usdt: 0.0,
            opened_bar_open_time_ms: None,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn test_worker_stop_market_failure_compensates_logs_error_and_syncs_paper() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let (status, body) = if line.contains("type=STOP_MARKET") {
                        ("400 Bad Request", r#"{"code":-2021,"msg":"Order would immediately trigger."}"#)
                    } else if line.contains("reduceOnly=true") {
                        ("200 OK", r#"{"orderId":5002,"executedQty":"0.05","avgPrice":"50000"}"#)
                    } else {
                        ("200 OK", r#"{"orderId":5001,"status":"FILLED","executedQty":"0.05","avgPrice":"50000"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.available_margin_usdt = 498.75;
            paper.open_positions.push(sample_position("BTCUSDT"));
            paper.refresh_equity();
        }
        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let spec = default_symbol_trade_spec("BTCUSDT");

        sync_paper_action_to_testnet(
            &state, &exec, "k", "s", "BTCUSDT", None, 1_000.0, &spec, 900_000, 2_000,
        )
        .await;

        let paper = state.paper_portfolio.read().await;
        assert!(paper.open_positions.is_empty(), "paper position must be flattened after compensated stop failure");
        assert!(!paper.kill_switch_triggered);
        drop(paper);

        // Same closed bar timestamp must now be guarded against 30s retry loops
        assert!(should_skip_failed_testnet_bar(&state, "BTCUSDT", 900_000).await);
        assert!(!should_skip_failed_testnet_bar(&state, "BTCUSDT", 1_800_000).await);

        let logs = state.strategy_logs.read().await;
        assert!(logs.iter().any(|l| l.level == "ERROR" && l.message.contains("Testnet 下单失败")));
        assert!(logs.iter().any(|l| l.level == "WARN" && l.message.contains("补偿平仓")));

        let recorded = requests.lock().unwrap();
        assert!(recorded.iter().any(|l| l.contains("symbol=BTCUSDT") && l.contains("reduceOnly=true")));
    }

    #[tokio::test]
    async fn test_worker_stop_and_compensation_failure_triggers_kill_switch_and_stops_auto() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();

                    let (status, body) = if line.contains("type=STOP_MARKET") {
                        ("400 Bad Request", r#"{"code":-1111,"msg":"bad stop"}"#)
                    } else if line.contains("reduceOnly=true") {
                        ("500 Internal Server Error", r#"{"code":-1000,"msg":"close failed"}"#)
                    } else {
                        ("200 OK", r#"{"orderId":5101,"status":"FILLED","executedQty":"0.05","avgPrice":"50000"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        {
            let mut cfg = state.strategy_config.write().await;
            cfg.auto_enabled = true;
            cfg.mode = ExecutionMode::BinanceTestnet;
        }
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.available_margin_usdt = 498.75;
            paper.open_positions.push(sample_position("BTCUSDT"));
            paper.refresh_equity();
        }
        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let spec = default_symbol_trade_spec("BTCUSDT");

        sync_paper_action_to_testnet(
            &state, &exec, "k", "s", "BTCUSDT", None, 1_000.0, &spec, 900_000, 3_000,
        )
        .await;

        assert!(state.paper_portfolio.read().await.kill_switch_triggered);
        assert!(state.paper_portfolio.read().await.circuit_breaker_reason.is_some());
        assert!(!state.strategy_config.read().await.auto_enabled);
        let logs = state.strategy_logs.read().await;
        assert!(logs.iter().any(|l| l.level == "ERROR" && l.message.contains("紧急熔断")));
    }

    #[tokio::test]
    async fn test_worker_entry_rejection_rolls_back_paper_open_cleanly() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let body = r#"{"code":-2019,"msg":"Margin is insufficient."}"#;
                    let resp = format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.available_margin_usdt = 498.75; // 1000 - 500 - 1.25 open_fee
            paper.open_positions.push(sample_position("BTCUSDT"));
            paper.refresh_equity();
        }
        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let spec = default_symbol_trade_spec("BTCUSDT");

        sync_paper_action_to_testnet(
            &state, &exec, "k", "s", "BTCUSDT", None, 1_000.0, &spec, 900_000, 4_000,
        )
        .await;

        let paper = state.paper_portfolio.read().await;
        assert!(paper.open_positions.is_empty());
        assert!(paper.closed_trades.is_empty(), "unfilled entry rollback must not create a phantom trade");
        assert!((paper.available_margin_usdt - 1_000.0).abs() < 1e-6);
        drop(paper);
        assert!(should_skip_failed_testnet_bar(&state, "BTCUSDT", 900_000).await);
    }

    #[tokio::test]
    async fn test_worker_pyramid_add_syncs_testnet_and_rolls_back_on_entry_rejection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let (status, body) = if line.contains("newClientOrderId=bcm_pyr_btcusdt_6000") {
                        ("400 Bad Request", r#"{"code":-2019,"msg":"Margin is insufficient."}"#)
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        ("200 OK", r#"{"code":200,"msg":"success"}"#)
                    } else {
                        ("200 OK", r#"{"orderId":7001,"status":"FILLED","executedQty":"0.03","avgPrice":"51000"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        let prev = sample_position("BTCUSDT");
        let mut after = prev.clone();
        after.qty = 0.08;
        after.stop_price = 50_000.0;
        after.margin_used_usdt = 800.0;
        after.pyramid_count = 1;

        {
            let mut paper = state.paper_portfolio.write().await;
            paper.available_margin_usdt = 198.0;
            paper.open_positions.push(after.clone());
            paper.refresh_equity();
        }
        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let spec = default_symbol_trade_spec("BTCUSDT");

        // 1. Add-on succeeds: sends 0.03 add-on + cancels old stop + places new STOP_MARKET @ 50000
        sync_paper_action_to_testnet(
            &state, &exec, "k", "s", "BTCUSDT", Some(&prev), 498.75, &spec, 900_000, 5_000,
        )
        .await;
        {
            let recorded = requests.lock().unwrap();
            assert!(recorded.iter().any(|l| l.contains("quantity=0.030") && l.contains("type=MARKET")));
            assert!(recorded.iter().any(|l| l.contains("DELETE /fapi/v1/allOpenOrders") && l.contains("symbol=BTCUSDT")));
            assert!(recorded.iter().any(|l| l.contains("type=STOP_MARKET") && l.contains("stopPrice=50000.0")));
        }

        // 2. If pyramid add-on is rejected, Paper rolls back cleanly to `prev` snapshot
        sync_paper_action_to_testnet(
            &state, &exec, "k", "s", "BTCUSDT", Some(&prev), 498.75, &spec, 1_800_000, 6_000,
        )
        .await;
        let paper = state.paper_portfolio.read().await;
        assert_eq!(paper.open_positions.len(), 1);
        assert!((paper.open_positions[0].qty - 0.05).abs() < 1e-9);
        assert!((paper.available_margin_usdt - 498.75).abs() < 1e-6);
    }

    #[tokio::test]
    async fn test_worker_single_symbol_close_does_not_close_other_testnet_positions() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let body = if line.contains("/fapi/v2/positionRisk") {
                        r#"[
                            {"symbol":"BTCUSDT","positionAmt":"0.05","entryPrice":"50000","markPrice":"50200","unRealizedProfit":"10.0","leverage":"5"},
                            {"symbol":"ETHUSDT","positionAmt":"1.50","entryPrice":"2500","markPrice":"2520","unRealizedProfit":"30.0","leverage":"5"}
                        ]"#
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        r#"{"code":200,"msg":"success"}"#
                    } else {
                        r#"{"orderId":6001,"executedQty":"0.05","avgPrice":"50200"}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        // Paper already closed BTCUSDT (so prev_pos=Some, after_pos=None), while ETHUSDT remains open
        let prev_btc = sample_position("BTCUSDT");
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.open_positions.push(sample_position("ETHUSDT"));
        }
        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let spec = default_symbol_trade_spec("BTCUSDT");

        sync_paper_action_to_testnet(
            &state, &exec, "k", "s", "BTCUSDT", Some(&prev_btc), 500.0, &spec, 900_000, 5_000,
        )
        .await;

        let recorded = requests.lock().unwrap();
        assert!(recorded.iter().any(|l| l.contains("DELETE /fapi/v1/allOpenOrders") && l.contains("symbol=BTCUSDT")));
        assert!(recorded.iter().any(|l| l.contains("POST /fapi/v1/order") && l.contains("symbol=BTCUSDT") && l.contains("reduceOnly=true")));
        assert!(
            !recorded.iter().any(|l| l.contains("ETHUSDT")),
            "single-symbol close must NEVER cancel or close ETHUSDT: {recorded:?}"
        );
    }

    fn make_bar(open_time_ms: i64, open: f64, high: f64, low: f64, close: f64) -> KlineBar {
        KlineBar {
            open_time_ms,
            close_time_ms: open_time_ms + 899_999,
            open,
            high,
            low,
            close,
            volume: 1_000.0,
            quote_volume: 100_000.0,
            is_closed: true,
        }
    }

    #[tokio::test]
    async fn test_worker_process_symbol_bars_prevents_same_bar_wick_loop_and_monitors_live_price() {
        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        *state.paper_portfolio.write().await = bcm_strategy::PaperPortfolio::new(1_000.0, 0);
        let fc = state.futures_client().await;
        let mut cfg = StrategyConfig {
            auto_enabled: true,
            preset: bcm_strategy::StrategyPreset::TrendBreakout,
            ..Default::default()
        };
        cfg.symbols = vec!["SOLUSDT".into()];

        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        // Closed breakout bar with deep lower wick (low=105.0, close=121.0)
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 105.0, 121.0));
        // Forming live candle at index 56 (currently at 122.0)
        bars.push(make_bar(56 * 900_000, 121.0, 122.2, 120.8, 122.0));

        // Poll 1: opens Long on closed bar 55, updates mark_price to live 122.0
        let c1 = process_symbol_bars(
            &state,
            &fc,
            "SOLUSDT",
            &bars,
            &cfg,
            None,
            None,
            None,
            56 * 900_000 + 5_000,
        )
        .await;
        assert!(c1);
        {
            let paper = state.paper_portfolio.read().await;
            assert_eq!(paper.open_positions.len(), 1);
            assert!((paper.open_positions[0].mark_price - 122.0).abs() < 1e-6);
            assert!(paper.open_positions[0].stop_price > 105.0);
        }

        // Poll 2 (30s later, same closed bar 55, live price moved to 122.5): must NOT re-open or wick-stop
        bars.last_mut().unwrap().close = 122.5;
        let c2 = process_symbol_bars(
            &state,
            &fc,
            "SOLUSDT",
            &bars,
            &cfg,
            None,
            None,
            None,
            56 * 900_000 + 35_000,
        )
        .await;
        assert!(!c2);

        // Poll 2b: simulate midnight rollover on same bar with sharp spike -> anchor stays at day-0 close (122.5),
        // then dropping back to 122.0 does not falsely trip breaker, while a genuine drop triggers SL.
        let midnight_ms = 86_400_000 + 5_000;
        bars.last_mut().unwrap().close = 122.5;
        let c_mid = process_symbol_bars(
            &state,
            &fc,
            "SOLUSDT",
            &bars,
            &cfg,
            None,
            None,
            None,
            midnight_ms,
        )
        .await;
        assert!(c_mid, "day rollover must mark state dirty for persistence");
        {
            let paper = state.paper_portfolio.read().await;
            assert_eq!(paper.open_positions.len(), 1);
            assert!(paper.closed_trades.is_empty());
            assert!((paper.open_positions[0].mark_price - 122.5).abs() < 1e-6);
        }

        // Poll 3 (same closed bar 55, live price actually drops below stop_price): real-time SL triggers
        let stop_px = state.paper_portfolio.read().await.open_positions[0].stop_price;
        bars.last_mut().unwrap().close = stop_px - 0.5;
        let c3 = process_symbol_bars(
            &state,
            &fc,
            "SOLUSDT",
            &bars,
            &cfg,
            None,
            None,
            None,
            midnight_ms + 30_000,
        )
        .await;
        assert!(c3);
        let paper = state.paper_portfolio.read().await;
        assert!(paper.open_positions.is_empty());
        assert_eq!(paper.closed_trades.len(), 1);
        assert!(paper.closed_trades[0].close_reason.contains("实时触发硬止损"));
    }

    #[tokio::test]
    async fn test_worker_2r_partial_reduce_syncs_testnet_and_rolls_back_on_rejection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let (status, body) = if line.contains("newClientOrderId=bcm_2r_btcusdt_9000") {
                        ("400 Bad Request", r#"{"code":-2022,"msg":"ReduceOnly Order is rejected."}"#)
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        ("200 OK", r#"{"code":200,"msg":"success"}"#)
                    } else if line.contains("type=STOP_MARKET") {
                        ("200 OK", r#"{"orderId":9002}"#)
                    } else {
                        ("200 OK", r#"{"orderId":9001,"status":"FILLED","executedQty":"0.025","avgPrice":"52000"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        let prev = sample_position("BTCUSDT");
        let mut after = prev.clone();
        after.qty = 0.025;
        after.stop_price = 50_000.0;
        after.margin_used_usdt = 250.0;
        after.partial_taken = true;

        let partial_trade = bcm_strategy::SimulatedTrade {
            id: "paper-8000-1".into(),
            symbol: "BTCUSDT".into(),
            side: PositionSideLabel::Long,
            entry_price: 50_000.0,
            exit_price: 51_984.4,
            qty: 0.025,
            leverage: 5,
            pnl_usdt: 48.3,
            pnl_pct: 19.3,
            fee_usdt: 1.3,
            close_reason: "2R 减半保本".into(),
            opened_at_ms: 1_000,
            closed_at_ms: 8_000,
        };
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.available_margin_usdt = 797.0;
            paper.open_positions.push(after.clone());
            paper.closed_trades.insert(0, partial_trade);
            paper.refresh_equity();
        }
        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let spec = default_symbol_trade_spec("BTCUSDT");

        // 1. 2R partial reduce succeeds -> sends reduceOnly=true 0.025 + replaces STOP_MARKET @ 50000
        sync_paper_action_to_testnet(
            &state, &exec, "k", "s", "BTCUSDT", Some(&prev), 498.75, &spec, 900_000, 8_000,
        )
        .await;
        {
            let recorded = requests.lock().unwrap();
            assert!(recorded.iter().any(|l| l.contains("quantity=0.025") && l.contains("reduceOnly=true")));
            assert!(recorded.iter().any(|l| l.contains("DELETE /fapi/v1/allOpenOrders")));
            assert!(recorded.iter().any(|l| l.contains("type=STOP_MARKET") && l.contains("stopPrice=50000.0")));
        }

        // 2. If 2R reduceOnly is rejected on Testnet -> rolls back open_positions, margin, AND drops phantom 2R closed trade
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.closed_trades[0].closed_at_ms = 9_000;
        }
        sync_paper_action_to_testnet(
            &state, &exec, "k", "s", "BTCUSDT", Some(&prev), 498.75, &spec, 1_800_000, 9_000,
        )
        .await;
        let paper = state.paper_portfolio.read().await;
        assert_eq!(paper.open_positions.len(), 1);
        assert!((paper.open_positions[0].qty - 0.05).abs() < 1e-9);
        assert!(!paper.open_positions[0].partial_taken);
        assert!((paper.available_margin_usdt - 498.75).abs() < 1e-6);
        assert!(paper.closed_trades.is_empty(), "rejected Testnet 2R reduce must drop phantom closed_trade");
    }

    #[tokio::test]
    async fn test_worker_2r_large_qty_precision_and_no_retry_storm_after_rejection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let (status, body) = if line.contains("/fapi/v2/balance") {
                        ("200 OK", r#"[{"asset":"USDT","balance":"990.8","availableBalance":"800.0"}]"#)
                    } else if line.contains("/fapi/v2/positionRisk") {
                        ("200 OK", r#"[{"symbol":"SOLUSDT","positionAmt":"10.0","entryPrice":"95.4","markPrice":"95.4","unRealizedProfit":"0.0","leverage":"5"}]"#)
                    } else if line.contains("symbol=SOLUSDT") && line.contains("reduceOnly=true") {
                        ("400 Bad Request", r#"{"code":-2022,"msg":"ReduceOnly Order is rejected."}"#)
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        ("200 OK", r#"{"code":200,"msg":"success"}"#)
                    } else if line.contains("type=STOP_MARKET") {
                        ("200 OK", r#"{"orderId":9102}"#)
                    } else {
                        ("200 OK", r#"{"orderId":9101,"status":"FILLED","executedQty":"64.00","avgPrice":"180"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        // 1. Exact IEEE-754 subtraction: 128.01 - 64.01 must send quantity=64.00 (not 63.99)
        let mut prev = sample_position("ETHUSDT");
        prev.qty = 128.01;
        let mut after = prev.clone();
        after.qty = 64.01;
        after.stop_price = 50_000.0;
        after.partial_taken = true;
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.open_positions.push(after);
        }
        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let centi_spec = SymbolTradeSpec {
            symbol: "ETHUSDT".into(),
            base_asset: "ETH".into(),
            quote_asset: "USDT".into(),
            tick_size: 0.01,
            step_size: 0.01,
            min_qty: 0.01,
            min_notional: 5.0,
            price_precision: 2,
            quantity_precision: 2,
            ..Default::default()
        };
        sync_paper_action_to_testnet(
            &state, &exec, "k", "s", "ETHUSDT", Some(&prev), 500.0, &centi_spec, 900_000, 10_000,
        )
        .await;
        {
            let recorded = requests.lock().unwrap();
            assert!(
                recorded.iter().any(|l| l.contains("symbol=ETHUSDT") && l.contains("quantity=64.00")),
                "128.01 - 64.01 must send exact quantity=64.00 without IEEE-754 step loss: {recorded:?}"
            );
        }

        // 2. When 2R reduceOnly fails on Testnet, process_symbol_bars must NOT double-attempt in the same cycle
        //    and must NOT retry 2R on the next 30s tick for the same bar
        requests.lock().unwrap().clear();
        let fc = state.futures_client().await;
        let mut cfg = StrategyConfig {
            auto_enabled: true,
            mode: ExecutionMode::BinanceTestnet,
            preset: bcm_strategy::StrategyPreset::MeanReversion,
            risk: bcm_strategy::StrategyRiskConfig {
                daily_max_drawdown_pct: 25.0,
                ..Default::default()
            },
            ..Default::default()
        };
        cfg.symbols = vec!["SOLUSDT".into()];
        let mut bars = Vec::new();
        for i in 0..55 {
            let p = 100.0 + ((i % 4) as f64) * 0.15;
            bars.push(make_bar(i * 900_000, p - 0.1, p + 0.3, p - 0.3, p));
        }
        bars.push(make_bar(55 * 900_000, 100.2, 100.3, 96.0, 96.2));
        bars.push(make_bar(56 * 900_000, 96.2, 96.4, 93.0, 93.2));
        bars.push(make_bar(57 * 900_000, 93.2, 95.6, 92.8, 95.4));
        // Seed open position directly as of bar 57 (skipping Testnet open)
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.open_positions.clear();
            paper.closed_trades.clear();
            paper.available_margin_usdt = 800.0;
            paper.open_positions.push(AutoPosition {
                symbol: "SOLUSDT".into(),
                side: PositionSideLabel::Long,
                qty: 10.0,
                entry_price: 95.4,
                mark_price: 95.4,
                initial_stop: 92.0,
                stop_price: 92.0,
                take_profit_price: Some(110.0),
                liquidation_price: 75.0,
                leverage: 5,
                margin_used_usdt: 190.8,
                unrealized_pnl_usdt: 0.0,
                pyramid_count: 0,
                partial_taken: false,
                opened_at_ms: 57 * 900_000 + 1_000,
                entry_fee_usdt: 0.48,
                opened_bar_open_time_ms: Some(57 * 900_000),
                ..Default::default()
            });
            paper.mark_bar_processed("SOLUSDT", 57 * 900_000);
            paper.refresh_equity();
        }
        // Bar 58 closed hits 2R (target_2r = 95.4 + 2 * 3.4 = 102.2); forming bar 59 also above 2R
        bars.push(make_bar(58 * 900_000, 95.4, 102.5, 95.0, 102.3));
        bars.push(make_bar(59 * 900_000, 102.3, 102.6, 102.0, 102.4));

        let base_url = format!("http://{addr}");
        let _ = process_symbol_bars(
            &state,
            &fc,
            "SOLUSDT",
            &bars,
            &cfg,
            None,
            Some(("k", "s")),
            Some(&base_url),
            59 * 900_000 + 1_000,
        )
        .await;
        // Subsequent 30s tick on the same bar 58 (forming bar 59 still > 2R)
        let _ = process_symbol_bars(
            &state,
            &fc,
            "SOLUSDT",
            &bars,
            &cfg,
            None,
            Some(("k", "s")),
            Some(&base_url),
            59 * 900_000 + 31_000,
        )
        .await;

        let sol_attempts = requests
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.contains("symbol=SOLUSDT") && l.contains("reduceOnly=true"))
            .count();
        assert_eq!(
            sol_attempts, 1,
            "rejected 2R reduceOnly must attempt Testnet at most ONCE per bar (no same-cycle double attempt or 30s retry storm)"
        );
    }

    #[tokio::test]
    async fn test_worker_testnet_syncs_leverage_constrains_qty_and_writes_back_actual_fill() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let body = if line.contains("/fapi/v2/balance") {
                        r#"[{"asset":"USDT","balance":"200.0","availableBalance":"200.0"}]"#
                    } else if line.contains("/fapi/v2/positionRisk") {
                        r#"[]"#
                    } else if line.contains("POST /fapi/v1/leverage") {
                        r#"{"leverage":7,"symbol":"SOLUSDT"}"#
                    } else if line.contains("type=STOP_MARKET") {
                        r#"{"orderId":8002}"#
                    } else {
                        r#"{"orderId":8001,"status":"FILLED","executedQty":"5.4","avgPrice":"121.85"}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        *state.paper_portfolio.write().await = bcm_strategy::PaperPortfolio::new(100_000.0, 0);
        let fc = state.futures_client().await;
        let cfg = StrategyConfig {
            auto_enabled: true,
            mode: ExecutionMode::BinanceTestnet,
            preset: bcm_strategy::StrategyPreset::TrendBreakout,
            symbols: vec!["SOLUSDT".into()],
            risk: bcm_strategy::StrategyRiskConfig {
                max_leverage: 7,
                risk_per_trade_pct: 5.0,
                initial_capital_usdt: 100_000.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));
        bars.push(make_bar(56 * 900_000, 121.0, 122.0, 120.8, 121.85));

        let tn_url = format!("http://{addr}");
        let dirty = process_symbol_bars(
            &state,
            &fc,
            "SOLUSDT",
            &bars,
            &cfg,
            None,
            Some(("tn_k", "tn_s")),
            Some(&tn_url),
            56 * 900_000 + 2_000,
        )
        .await;
        assert!(dirty);

        {
            let recorded = requests.lock().unwrap();
            assert!(
                recorded.iter().any(|l| l.starts_with("POST /fapi/v1/leverage?") && l.contains("symbol=SOLUSDT") && l.contains("leverage=7")),
                "must sync leverage via POST /fapi/v1/leverage before market entry: {recorded:?}"
            );
            let entry_req = recorded
                .iter()
                .find(|l| l.starts_with("POST /fapi/v1/order?") && l.contains("type=MARKET"))
                .expect("market entry request");
            let qty_val: f64 = entry_req
                .split('&')
                .find_map(|kv| kv.strip_prefix("quantity="))
                .and_then(|s| s.split_whitespace().next())
                .and_then(|s| s.parse().ok())
                .expect("quantity param");
            assert!(
                qty_val < 12.0,
                "qty ({qty_val}) must be constrained by Testnet 200U balance, not 100k paper capital"
            );
        }

        let paper = state.paper_portfolio.read().await;
        assert_eq!(paper.open_positions.len(), 1);
        let pos = &paper.open_positions[0];
        assert!((pos.qty - 5.4).abs() < 1e-6, "must write back executedQty=5.4, got {}", pos.qty);
        assert!((pos.entry_price - 121.85).abs() < 1e-6, "must write back avgPrice=121.85, got {}", pos.entry_price);
        assert_eq!(pos.leverage, 7);
    }

    #[tokio::test]
    async fn test_worker_testnet_reconcile_cleans_externally_closed_position_and_blocks_pyramid() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let body = if line.contains("/fapi/v2/balance") {
                        r#"[{"asset":"USDT","balance":"1050.0","availableBalance":"1050.0"}]"#
                    } else if line.contains("/fapi/v2/positionRisk") {
                        r#"[]"#
                    } else {
                        r#"{"orderId":9001}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.available_margin_usdt = 500.0;
            paper.testnet_balance_synced = true;
            paper.daily_anchor_equity_usdt = 1_000.0;
            paper.open_positions.push(sample_position("SOLUSDT"));
            paper.open_positions[0].entry_price = 110.0;
            paper.open_positions[0].initial_stop = 105.0;
            paper.open_positions[0].stop_price = 105.0;
            paper.open_positions[0].opened_bar_open_time_ms = Some(54 * 900_000);
            paper.refresh_equity();
        }
        let fc = state.futures_client().await;
        let cfg = StrategyConfig {
            auto_enabled: true,
            mode: ExecutionMode::BinanceTestnet,
            preset: bcm_strategy::StrategyPreset::CompoundRollingExp,
            symbols: vec!["SOLUSDT".into()],
            ..Default::default()
        };

        let mut bars = Vec::new();
        for i in 0..56 {
            let p = 100.0 + (i as f64) * 0.5;
            bars.push(make_bar(i * 900_000, p - 0.2, p + 0.5, p - 0.4, p + 0.3));
        }
        bars.push(make_bar(56 * 900_000, 127.0, 128.0, 126.5, 127.5));

        let tn_url = format!("http://{addr}");
        let dirty = process_symbol_bars(
            &state,
            &fc,
            "SOLUSDT",
            &bars,
            &cfg,
            None,
            Some(("tn_k", "tn_s")),
            Some(&tn_url),
            56 * 900_000 + 5_000,
        )
        .await;
        assert!(dirty);

        {
            let recorded = requests.lock().unwrap();
            assert!(
                !recorded.iter().any(|l| l.contains("POST /fapi/v1/order")),
                "reconciled flat Testnet position must NEVER send AddPyramid order: {recorded:?}"
            );
        }
        let paper = state.paper_portfolio.read().await;
        assert!(paper.open_positions.is_empty());
        assert_eq!(paper.closed_trades.len(), 1);
        assert!(paper.closed_trades[0].close_reason.contains("Testnet 持仓已平仓"));
    }

    #[test]
    fn test_worker_build_monitor_plan_retains_orphan_open_positions_as_exit_only() {
        let cfg_syms = vec!["BTCUSDT".to_string(), "ethusdt".to_string()];
        let open_syms = vec!["SOLUSDT".to_string(), "ETHUSDT".to_string()];
        let mut untracked = HashSet::new();
        untracked.insert("BTCUSDT".to_string());

        let plan = build_monitor_plan(&cfg_syms, &open_syms, &untracked);
        assert_eq!(
            plan,
            vec![
                ("BTCUSDT".to_string(), false, true),
                ("ETHUSDT".to_string(), true, false),
                ("SOLUSDT".to_string(), false, false),
            ]
        );
    }

    #[tokio::test]
    async fn test_worker_aborts_stale_epoch_without_placing_testnet_order_or_mutating_portfolio() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let req_log = requests.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let line = String::from_utf8_lossy(&buf[..n])
                        .lines()
                        .next()
                        .unwrap_or("")
                        .to_string();
                    log.lock().unwrap().push(line);
                    let body = r#"{"orderId":1}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        let stale_epoch = state.strategy_epoch.load(Ordering::SeqCst);
        let _ = state.reset_paper_portfolio_sync(2_500.0).await.expect("reset");
        assert!(state.strategy_epoch.load(Ordering::SeqCst) > stale_epoch);

        let fc = state.futures_client().await;
        let cfg = StrategyConfig {
            auto_enabled: true,
            mode: ExecutionMode::BinanceTestnet,
            preset: bcm_strategy::StrategyPreset::TrendBreakout,
            symbols: vec!["BTCUSDT".into()],
            ..Default::default()
        };
        let mut bars = Vec::new();
        for i in 0..56 {
            let p = 100.0 + (i as f64) * 0.4;
            bars.push(make_bar(i * 900_000, p - 0.2, p + 0.5, p - 0.3, p + 0.3));
        }
        bars.push(make_bar(56 * 900_000, 121.0, 125.0, 120.5, 124.5));

        let tn_url = format!("http://{addr}");
        let dirty = process_symbol_bars_with_options(
            &state,
            &fc,
            "BTCUSDT",
            &bars,
            &cfg,
            None,
            Some(("tn_k", "tn_s")),
            Some(&tn_url),
            56 * 900_000 + 5_000,
            true,
            true,
            Some(stale_epoch),
        )
        .await;
        assert!(!dirty);
        assert!(state.paper_portfolio.read().await.open_positions.is_empty());
        assert!(requests.lock().unwrap().is_empty());

        // Stale epoch directly on sync_paper_action_to_testnet_with_epoch also aborts HTTP orders
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.open_positions.push(sample_position("BTCUSDT"));
        }
        let exec = TestnetExecutor::new(Some(&tn_url)).expect("exec");
        let spec = default_symbol_trade_spec("BTCUSDT");
        sync_paper_action_to_testnet_with_epoch(
            &state,
            &exec,
            "tn_k",
            "tn_s",
            "BTCUSDT",
            None,
            2_500.0,
            &spec,
            55 * 900_000,
            56 * 900_000,
            Some(stale_epoch),
        )
        .await;
        assert!(
            requests.lock().unwrap().is_empty(),
            "stale epoch must prevent any Testnet HTTP call"
        );

        // #265: strategy_op_lock serializes in-flight worker sync against kill switch without race
        let guard = state.strategy_op_lock.lock().await;
        let state_bg = state.clone();
        let exec_bg = TestnetExecutor::new(Some(&tn_url)).expect("exec");
        let spec_bg = spec.clone();
        let curr_epoch = state.strategy_epoch.load(Ordering::SeqCst);
        let worker_fut = tokio::spawn(async move {
            sync_paper_action_to_testnet_with_epoch(
                &state_bg,
                &exec_bg,
                "tn_k",
                "tn_s",
                "BTCUSDT",
                None,
                2_500.0,
                &spec_bg,
                57 * 900_000,
                58 * 900_000,
                Some(curr_epoch),
            )
            .await;
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(
            !worker_fut.is_finished(),
            "worker sync must wait for strategy_op_lock"
        );
        // Simulate kill switch advancing strategy_epoch before releasing strategy_op_lock
        state.strategy_epoch.fetch_add(1, Ordering::SeqCst);
        drop(guard);
        worker_fut.await.expect("worker join");
        assert!(
            requests.lock().unwrap().is_empty(),
            "worker resumed after kill switch must abort via incremented strategy_epoch"
        );
    }

    #[tokio::test]
    async fn test_strategy_cycle_stops_and_logs_when_testnet_secret_decryption_fails() {
        use bcm_storage::{SecretCipher, Storage, StorageError};

        struct TestnetDecryptFailCipher;
        impl SecretCipher for TestnetDecryptFailCipher {
            fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, StorageError> {
                Ok(plaintext.to_vec())
            }
            fn open(&self, _ciphertext: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>, StorageError> {
                Err(StorageError::SecretDecryptFailed)
            }
        }

        let storage = Arc::new(
            Storage::open_in_memory(Arc::new(TestnetDecryptFailCipher)).expect("in-memory"),
        );
        storage
            .set_secret("binance_testnet_api_key", "tn-key")
            .expect("seed key");
        storage
            .set_secret("binance_testnet_api_secret", "tn-sec")
            .expect("seed sec");

        let state = Arc::new(AppCoreState::from_storage(storage).expect("from_storage"));
        {
            let mut cfg = state.strategy_config.write().await;
            cfg.auto_enabled = true;
            cfg.mode = ExecutionMode::BinanceTestnet;
        }

        run_strategy_cycle_inner(None, &state).await;

        let dash = state.get_strategy_dashboard_state().await;
        assert!(
            dash.logs
                .iter()
                .any(|l| l.level == "ERROR" && l.message.contains("无法解密")),
            "expected ERROR log about Testnet secret decryption failure, got: {:?}",
            dash.logs
        );
        assert!(
            !dash.logs.iter().any(|l| l.message.contains("尚未配置")),
            "must NOT misreport decrypt error as missing secret"
        );
    }

    #[tokio::test]
    async fn test_strategy_cycle_persists_per_symbol_immediately_without_waiting_full_loop() {
        use bcm_binance::EndpointPool;
        use bcm_core::ProxyMode;
        use bcm_storage::{platform_cipher_for_db, Storage};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("strategy_per_sym.sqlite3");
        let storage = Arc::new(
            Storage::open(&db_path, platform_cipher_for_db(&db_path).expect("cipher"))
                .expect("open disk storage"),
        );
        let state = Arc::new(AppCoreState::from_storage(storage).expect("from_storage"));

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let state_hook = state.clone();

        // Build 60 valid Binance kline rows: [openTime, open, high, low, close, vol, closeTime, qVol, ...]
        let mut rows = Vec::new();
        for i in 0..60_i64 {
            let p = 100.0 + (i as f64) * 0.4;
            let open_ms = i * 60_000;
            let close_ms = open_ms + 59_999;
            rows.push(format!(
                r#"[{open_ms},"{:.2}","{:.2}","{:.2}","{:.2}","1000.0",{close_ms},"100000.0",10,"500.0","50000.0","0"]"#,
                p - 0.1,
                p + 0.2,
                p - 0.2,
                p
            ));
        }
        let klines_body = format!("[{}]", rows.join(","));

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let k_body = klines_body.clone();
                let st = state_hook.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let body = if first_line.contains("exchangeInfo") {
                        r#"{"symbols":[{"symbol":"BTCUSDT","pricePrecision":2,"quantityPrecision":3,"filters":[{"filterType":"LOT_SIZE","minQty":"0.001","stepSize":"0.001"},{"filterType":"MIN_NOTIONAL","notional":"5"}]}]}"#.to_string()
                    } else if first_line.contains("symbol=ETHUSDT") {
                        // Simulate interruption/reset while processing the 2nd symbol so the cycle aborts before loop end
                        st.strategy_epoch.fetch_add(1, Ordering::SeqCst);
                        "[]".to_string()
                    } else {
                        k_body
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let mock_pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("mock pool"),
        );
        *state.endpoint_pool.write().await = mock_pool;
        {
            let mut c = state.strategy_config.write().await;
            c.auto_enabled = true;
            c.symbols = vec!["BTCUSDT".into(), "ETHUSDT".into()];
        }

        assert!(
            state
                .active_storage()
                .load_strategy_state()
                .expect("load initial")
                .is_none(),
            "strategy_state table starts empty"
        );

        run_strategy_cycle_inner(None, &state).await;

        let persisted = state
            .active_storage()
            .load_strategy_state()
            .expect("load after cycle")
            .expect("BTCUSDT must be persisted immediately even though ETHUSDT aborted mid-loop");
        assert!(
            persisted.1.contains("BTCUSDT"),
            "persisted portfolio must record BTCUSDT bar progress: {}",
            persisted.1
        );
    }

    #[tokio::test]
    async fn test_ai_reject_runs_day_rollover_and_breaker_and_evaluates_add_pyramid_and_isolates_failed_bar() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let ai_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let ai_calls_srv = ai_calls.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let calls = ai_calls_srv.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    calls.fetch_add(1, Ordering::SeqCst);
                    let body = r#"{"choices":[{"message":{"content":"{\"decision\":\"Reject\",\"confidence\":0.9,\"reason\":\"测试拦截\"}"}}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });
        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        let fc = state.futures_client().await;
        let cfg = StrategyConfig {
            preset: bcm_strategy::StrategyPreset::CompoundRollingExp,
            ai_filter: bcm_strategy::AiFilterConfig {
                enabled: true,
                endpoint_url: format!("http://{addr}/v1/chat/completions"),
                model: "test-model".into(),
                timeout_secs: 2,
            },
            ..Default::default()
        };

        // 1) Construct trending bars that trigger AddPyramid when holding a +2R position
        let mut bars = Vec::new();
        for i in 0..56_i64 {
            let open_ms = i * 900_000;
            let base = 100.0 + (i as f64) * 0.2;
            bars.push(make_bar(open_ms, base, base + 0.4, base - 0.3, base + 0.2));
        }
        // Closed bar 55 spikes strongly above Donchian & +1.5R to trigger AddPyramid
        bars[55].high = 130.0;
        bars[55].close = 128.0;
        // Forming bar 56
        bars.push(make_bar(56 * 900_000, 128.0, 128.5, 127.5, 128.0));

        {
            let mut paper = state.paper_portfolio.write().await;
            paper.last_day_bucket = 0;
            paper.available_margin_usdt = 800.0;
            paper.open_positions.push(AutoPosition {
                symbol: "BTCUSDT".into(),
                side: PositionSideLabel::Long,
                qty: 0.1,
                entry_price: 110.0,
                mark_price: 128.0,
                initial_stop: 105.0,
                stop_price: 105.0,
                take_profit_price: None,
                liquidation_price: 50.0,
                leverage: 5,
                margin_used_usdt: 200.0,
                unrealized_pnl_usdt: 1.8,
                pyramid_count: 0,
                partial_taken: false,
                opened_at_ms: 1_000,
                entry_fee_usdt: 0.1,
                opened_bar_open_time_ms: Some(1_000),
                ..Default::default()
            });
            paper.refresh_equity();
        }

        // Day 2 timestamp: AI Reject on AddPyramid must NOT skip day rollover or updating last_regime
        let day2_ms = 2 * 86_400_000 + 5_000;
        let _ = process_symbol_bars(
            &state,
            &fc,
            "BTCUSDT",
            &bars,
            &cfg,
            Some("sk-test"),
            None,
            None,
            day2_ms,
        )
        .await;
        assert!(
            ai_calls.load(Ordering::SeqCst) >= 1,
            "AddPyramid signal must invoke AI filter"
        );
        {
            let paper = state.paper_portfolio.read().await;
            assert_eq!(
                paper.open_positions[0].pyramid_count, 0,
                "AI Reject must block AddPyramid"
            );
            assert_eq!(
                paper.last_day_bucket, 2,
                "AI Reject must NOT skip rollover_day_if_needed"
            );
        }

        // 2) Verify failed AddPyramid / entry bar guard does NOT block 2R partial TP on the same bar
        mark_failed_testnet_bar_action(&state, "BTCUSDT", "entry", 55 * 900_000).await;
        assert!(
            !should_skip_failed_testnet_bar_action(&state, "BTCUSDT", "partial2r", 55 * 900_000).await,
            "entry/pyramid failure must NOT block 2R partial TP"
        );
    }

    #[tokio::test]
    async fn test_meme_radar_mtm_runs_when_auto_scan_disabled() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        let sol_mint = "MockMintSo1ana11111111111111111111111111111";
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let body = if line.contains("/tokens/v1/solana/") {
                        format!(
                            r#"[{{"chainId":"solana","baseToken":{{"address":"{sol_mint}","symbol":"SOLM","name":"SolMeme"}},"priceUsd":"0.0025","liquidity":{{"usd":50000.0}}}}]"#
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

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        {
            let mut cfg = state.meme_sniper_config.write().await;
            cfg.auto_scan_enabled = false;
            cfg.double_take_half = true;
            cfg.stop_loss_pct = 20.0;
        }
        {
            let mut mp = state.meme_sniper_portfolio.write().await;
            mp.open_positions.push(bcm_strategy::PaperMemePosition {
                id: "pos-meme-1".into(),
                chain: "solana".into(),
                token_address: sol_mint.into(),
                symbol: "SOLM".into(),
                name: "SolMeme".into(),
                entry_price_usd: 0.001,
                current_price_usd: 0.001,
                qty: 20_000.0,
                cost_usdt: 20.0,
                realized_usdt: 0.0,
                doubled_principal_out: false,
                quad_take_profit_done: false,
                peak_price_usd: 0.001,
                stop_loss_price_usd: 0.0008,
                buy_tax_pct: 0.0,
                sell_tax_pct: 0.0,
                unrealized_pnl_usdt: 0.0,
                unrealized_pnl_pct: 0.0,
                dex_url: "https://dexscreener.com/solana/mock".into(),
                opened_at_ms: 1_000,
            });
            mp.recompute_equity();
        }

        let base = format!("http://{addr}");
        run_meme_radar_cycle_with_urls(None, &state, Some(&base), Some(&base), Some(&base)).await;

        {
            let recorded = requests.lock().unwrap();
            assert!(
                recorded.iter().any(|r| r.contains("/tokens/v1/solana/")),
                "expected MTM price lookup even with auto_scan_enabled=false: {recorded:?}"
            );
            assert!(
                !recorded.iter().any(|r| r.contains("/token-boosts/")),
                "must NOT scan new boosts when auto_scan_enabled=false: {recorded:?}"
            );
        }

        let mp = state.meme_sniper_portfolio.read().await;
        assert_eq!(mp.open_positions.len(), 1);
        assert!(
            mp.open_positions[0].doubled_principal_out,
            "expected 2x principal out to fire when auto_scan_enabled=false"
        );
        assert!((mp.open_positions[0].current_price_usd - 0.0025).abs() < 1e-9);
    }

    #[tokio::test]
    async fn test_worker_single_symbol_close_failure_queues_retry_without_global_circuit_breaker() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let body = r#"{"code":-1000,"msg":"close failed temporarily"}"#;
                    let resp = format!(
                        "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        {
            let mut cfg = state.strategy_config.write().await;
            cfg.auto_enabled = true;
            cfg.mode = ExecutionMode::BinanceTestnet;
        }
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.available_margin_usdt = 1_000.0;
            // Only ETHUSDT remains open after BTCUSDT was closed locally in PaperPortfolio
            paper.open_positions.push(sample_position("ETHUSDT"));
            paper.refresh_equity();
        }

        let prev_btc = sample_position("BTCUSDT");
        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let spec = default_symbol_trade_spec("BTCUSDT");

        sync_paper_action_to_testnet(
            &state,
            &exec,
            "k",
            "s",
            "BTCUSDT",
            Some(&prev_btc),
            1_000.0,
            &spec,
            900_000,
            3_000,
        )
        .await;

        assert!(state.strategy_config.read().await.auto_enabled);
        let paper = state.paper_portfolio.read().await;
        assert!(!paper.kill_switch_triggered);
        assert!(paper.circuit_breaker_reason.is_none());
        assert_eq!(paper.pending_testnet_closes, vec!["BTCUSDT".to_string()]);
        assert!(
            paper.open_positions.iter().any(|p| p.symbol == "ETHUSDT"),
            "other open positions must remain untouched"
        );
    }

    #[tokio::test]
    async fn test_worker_closed_bar_respects_close_time_le_now_and_same_bar_2r_pyramid_sync() {
        // Part A: close_time_ms > now_ms must NOT evaluate the unclosed candle even if is_closed == true
        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        let fc = state.futures_client().await;
        let cfg = StrategyConfig {
            auto_enabled: true,
            mode: ExecutionMode::Paper,
            preset: bcm_strategy::StrategyPreset::TrendBreakout,
            symbols: vec!["BTCUSDT".into()],
            ..Default::default()
        };
        let mut bars = Vec::new();
        for i in 0..54 {
            bars.push(KlineBar {
                open_time_ms: i * 900_000,
                close_time_ms: (i + 1) * 900_000 - 1,
                open: 100.0,
                high: 101.0,
                low: 99.0,
                close: 100.5,
                volume: 100.0,
                quote_volume: 10_000.0,
                is_closed: true,
            });
        }
        let future_close_ts = 54 * 900_000 + 5_000;
        bars[53].close_time_ms = future_close_ts;
        let dirty_early = process_symbol_bars(
            &state,
            &fc,
            "BTCUSDT",
            &bars,
            &cfg,
            None,
            None,
            None,
            future_close_ts - 1_000,
        )
        .await;
        assert!(!dirty_early, "bar with close_time_ms > now_ms must be treated as unclosed");
        assert!(
            !state.paper_portfolio.read().await.has_processed_bar("BTCUSDT", 53 * 900_000),
            "unclosed bar timestamp must not be marked processed"
        );

        let dirty_ready = process_symbol_bars(
            &state,
            &fc,
            "BTCUSDT",
            &bars,
            &cfg,
            None,
            None,
            None,
            future_close_ts,
        )
        .await;
        assert!(dirty_ready);
        assert!(
            state.paper_portfolio.read().await.has_processed_bar("BTCUSDT", 53 * 900_000),
            "bar with close_time_ms <= now_ms must be processed"
        );

        // Part B: same-bar 2R partial reduce + pyramid add sequentially dispatches BOTH orders + TAKE_PROFIT_MARKET
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let body = if line.contains("POST /fapi/v1/leverage") {
                        r#"{"leverage":5,"symbol":"BTCUSDT"}"#
                    } else if line.contains("type=STOP_MARKET") {
                        r#"{"orderId":9102}"#
                    } else if line.contains("type=TAKE_PROFIT_MARKET") {
                        r#"{"orderId":9103}"#
                    } else if line.contains("reduceOnly=true") {
                        r#"{"orderId":9101,"status":"FILLED","executedQty":"0.050","avgPrice":"11000.0"}"#
                    } else {
                        r#"{"orderId":9104,"status":"FILLED","executedQty":"0.030","avgPrice":"11000.0"}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state2 = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        {
            let mut cfg2 = state2.strategy_config.write().await;
            cfg2.auto_enabled = true;
            cfg2.mode = ExecutionMode::BinanceTestnet;
        }
        let mut prev_pos = sample_position("BTCUSDT");
        prev_pos.entry_price = 10_000.0;
        prev_pos.mark_price = 11_000.0;
        prev_pos.initial_stop = 9_000.0;
        prev_pos.stop_price = 9_000.0;
        prev_pos.qty = 0.100;
        prev_pos.leverage = 5;
        prev_pos.margin_used_usdt = 200.0;
        prev_pos.partial_taken = false;
        prev_pos.pyramid_count = 0;

        let mut after_pos = prev_pos.clone();
        after_pos.partial_taken = true;
        after_pos.pyramid_count = 1;
        after_pos.stop_price = 10_050.0;
        after_pos.qty = 0.080; // 0.100 - 0.050 (2R) + 0.030 (pyramid)
        after_pos.take_profit_price = Some(13_000.0);

        {
            let mut paper = state2.paper_portfolio.write().await;
            paper.available_margin_usdt = 1_000.0;
            paper.open_positions.push(after_pos);
            paper.refresh_equity();
        }
        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let spec = default_symbol_trade_spec("BTCUSDT");

        sync_paper_action_to_testnet(
            &state2,
            &exec,
            "k",
            "s",
            "BTCUSDT",
            Some(&prev_pos),
            100.0,
            &spec,
            900_000,
            5_000,
        )
        .await;

        let recorded = requests.lock().unwrap();
        let reduce_idx = recorded
            .iter()
            .position(|l| l.contains("newClientOrderId=bcm_2r_"))
            .expect("expected 2R reduce request");
        let pyr_idx = recorded
            .iter()
            .position(|l| l.contains("newClientOrderId=bcm_pyr_"))
            .expect("expected sequential pyramid request");
        assert!(reduce_idx < pyr_idx, "2R reduce must precede pyramid add: {recorded:?}");
        assert!(
            recorded.iter().any(|l| l.contains("type=TAKE_PROFIT_MARKET")),
            "expected TAKE_PROFIT_MARKET order placement when take_profit_price is Some: {recorded:?}"
        );
    }

    #[tokio::test]
    async fn test_testnet_2r_reduce_writes_back_actual_fill_to_paper_355() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();

                    let body = if line.contains("GET /fapi/v1/positionSide/dual") {
                        r#"{"dualSidePosition":false}"#
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        r#"{"code":200,"msg":"success"}"#
                    } else if line.contains("type=STOP_MARKET") {
                        r#"{"orderId":9202}"#
                    } else if line.contains("type=TAKE_PROFIT_MARKET") {
                        r#"{"orderId":9203}"#
                    } else if line.contains("reduceOnly=true") {
                        // Actual Testnet partial fill differs from tentative paper estimate (0.048 @ 112.5 vs 0.050 @ 110.0)
                        r#"{"orderId":9201,"status":"FILLED","executedQty":"0.048","avgPrice":"112.5"}"#
                    } else {
                        r#"{"orderId":9204,"status":"FILLED","executedQty":"0.048","avgPrice":"112.5"}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        {
            let mut cfg = state.strategy_config.write().await;
            cfg.auto_enabled = true;
            cfg.mode = ExecutionMode::BinanceTestnet;
        }
        let mut prev_pos = sample_position("BTCUSDT");
        prev_pos.entry_price = 100.0;
        prev_pos.mark_price = 110.0;
        prev_pos.initial_stop = 95.0;
        prev_pos.stop_price = 95.0;
        prev_pos.qty = 0.100;
        prev_pos.leverage = 5;
        prev_pos.margin_used_usdt = 2.0;
        prev_pos.entry_fee_usdt = 0.005;
        prev_pos.partial_taken = false;

        let mut after_pos = prev_pos.clone();
        after_pos.qty = 0.050;
        after_pos.margin_used_usdt = 1.0;
        after_pos.entry_fee_usdt = 0.0025;
        after_pos.partial_taken = true;
        after_pos.stop_price = 100.1;

        {
            let mut paper = state.paper_portfolio.write().await;
            paper.available_margin_usdt = 100.0;
            paper.open_positions.push(after_pos);
            paper.closed_trades.insert(
                0,
                bcm_strategy::SimulatedTrade {
                    id: "paper-1".into(),
                    symbol: "BTCUSDT".into(),
                    side: bcm_core::PositionSideLabel::Long,
                    entry_price: 100.0,
                    exit_price: 110.0,
                    qty: 0.050,
                    leverage: 5,
                    pnl_usdt: 0.49,
                    pnl_pct: 49.0,
                    fee_usdt: 0.005,
                    close_reason: "2R 减半保本".into(),
                    opened_at_ms: 1_000,
                    closed_at_ms: 5_000,
                },
            );
            paper.refresh_equity();
        }
        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let spec = default_symbol_trade_spec("BTCUSDT");

        sync_paper_action_to_testnet(
            &state,
            &exec,
            "k",
            "s",
            "BTCUSDT",
            Some(&prev_pos),
            102.0,
            &spec,
            900_000,
            5_000,
        )
        .await;

        let paper = state.paper_portfolio.read().await;
        assert!(
            (paper.open_positions[0].qty - 0.052).abs() < 1e-6,
            "remaining qty must reflect actual Testnet executedQty 0.048 (0.100 - 0.048 = 0.052), got {}",
            paper.open_positions[0].qty
        );
        assert!(
            (paper.closed_trades[0].exit_price - 112.5).abs() < 1e-6
                && (paper.closed_trades[0].qty - 0.048).abs() < 1e-6,
            "2R closed trade must reflect actual Testnet fill 0.048 @ 112.5, got {:?}",
            paper.closed_trades[0]
        );
    }

    #[tokio::test]
    async fn test_sync_paper_action_logs_tp_warning_when_take_profit_rejected() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("");
                    let (status, body) = if line.contains("/fapi/v1/positionSide/dual") {
                        ("200 OK", r#"{"dualSidePosition":false}"#)
                    } else if line.contains("/fapi/v1/leverage") {
                        ("200 OK", r#"{"leverage":5}"#)
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        ("200 OK", r#"{"code":200,"msg":"success"}"#)
                    } else if line.contains("type=TAKE_PROFIT_MARKET") {
                        ("400 Bad Request", r#"{"code":-2021,"msg":"Order would immediately trigger"}"#)
                    } else if line.contains("type=STOP_MARKET") {
                        ("200 OK", r#"{"orderId":9302}"#)
                    } else {
                        ("200 OK", r#"{"orderId":9301,"status":"FILLED","executedQty":"0.05","avgPrice":"10000.0"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        {
            let mut cfg = state.strategy_config.write().await;
            cfg.auto_enabled = true;
            cfg.mode = ExecutionMode::BinanceTestnet;
        }
        let mut after_pos = sample_position("BTCUSDT");
        after_pos.entry_price = 10_000.0;
        after_pos.mark_price = 10_000.0;
        after_pos.initial_stop = 9_500.0;
        after_pos.stop_price = 9_500.0;
        after_pos.take_profit_price = Some(11_500.0);
        after_pos.qty = 0.05;
        after_pos.margin_used_usdt = 100.0;
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.available_margin_usdt = 1_000.0;
            paper.open_positions.push(after_pos);
            paper.refresh_equity();
        }
        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let spec = default_symbol_trade_spec("BTCUSDT");

        sync_paper_action_to_testnet(
            &state,
            &exec,
            "k",
            "s",
            "BTCUSDT",
            None,
            0.0,
            &spec,
            900_000,
            5_000,
        )
        .await;

        let logs = state.strategy_logs.read().await;
        assert!(
            logs.iter().any(|entry| {
                entry.level == "WARN"
                    && entry.message.contains("止盈挂单")
                    && entry.message.contains("-2021")
            }),
            "rejected TAKE_PROFIT_MARKET must record a WARN strategy log, got: {:?}",
            logs.iter().map(|l| (&l.level, &l.message)).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn test_replace_protective_stop_logs_tp_warning_when_take_profit_rejected() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("");
                    let (status, body) = if line.contains("/fapi/v1/positionSide/dual") {
                        ("200 OK", r#"{"dualSidePosition":false}"#)
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        ("200 OK", r#"{"code":200,"msg":"success"}"#)
                    } else if line.contains("type=TAKE_PROFIT_MARKET") {
                        ("400 Bad Request", r#"{"code":-2021,"msg":"Order would immediately trigger"}"#)
                    } else {
                        ("200 OK", r#"{"orderId":9502}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        {
            let mut cfg = state.strategy_config.write().await;
            cfg.auto_enabled = true;
            cfg.mode = ExecutionMode::BinanceTestnet;
        }
        let mut prev_pos = sample_position("BTCUSDT");
        prev_pos.entry_price = 100.0;
        prev_pos.mark_price = 104.0;
        prev_pos.stop_price = 95.0;
        prev_pos.take_profit_price = Some(115.0);
        prev_pos.qty = 0.05;

        let mut after_pos = prev_pos.clone();
        after_pos.stop_price = 100.5;
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.available_margin_usdt = 100.0;
            paper.open_positions.push(after_pos);
            paper.refresh_equity();
        }
        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let spec = default_symbol_trade_spec("BTCUSDT");

        sync_paper_action_to_testnet(
            &state,
            &exec,
            "k",
            "s",
            "BTCUSDT",
            Some(&prev_pos),
            100.0,
            &spec,
            900_000,
            5_000,
        )
        .await;

        let logs = state.strategy_logs.read().await;
        assert!(
            logs.iter().any(|entry| {
                entry.level == "WARN"
                    && entry.message.contains("止盈挂单")
                    && entry.message.contains("stopId=9502")
                    && entry.message.contains("-2021")
            }),
            "stop-replacement rejected TAKE_PROFIT_MARKET must record WARN strategy log, got: {:?}",
            logs.iter().map(|l| (&l.level, &l.message)).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn test_issue_428_testnet_log_preserves_sub_cent_price() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let body = if first.contains("/fapi/v1/openAlgoOrders")
                        || first.contains("/fapi/v1/openOrders")
                    {
                        "[]".to_string()
                    } else if first.contains("DELETE ") {
                        r#"{"orderId":1}"#.to_string()
                    } else {
                        r#"{"orderId":9505,"algoId":9505,"status":"FILLED","executedQty":"10000","avgPrice":"0.0036852"}"#.to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));
        {
            let mut cfg = state.strategy_config.write().await;
            cfg.mode = ExecutionMode::BinanceTestnet;
        }
        let mut prev_pos = sample_position("1000PEPEUSDT");
        prev_pos.entry_price = 0.0035;
        prev_pos.mark_price = 0.0037;
        prev_pos.stop_price = 0.0033;
        prev_pos.take_profit_price = None;
        prev_pos.qty = 10_000.0;

        let mut after_pos = prev_pos.clone();
        after_pos.stop_price = 0.0036852;
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.available_margin_usdt = 100.0;
            paper.open_positions.push(after_pos);
            paper.refresh_equity();
        }
        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let spec = default_symbol_trade_spec("1000PEPEUSDT");
        sync_paper_action_to_testnet(
            &state,
            &exec,
            "k",
            "s",
            "1000PEPEUSDT",
            Some(&prev_pos),
            100.0,
            &spec,
            900_000,
            5_000,
        )
        .await;

        let logs = state.strategy_logs.read().await;
        assert!(
            logs.iter()
                .any(|entry| entry.message.contains("stopPrice=0.0036852")),
            "1000PEPEUSDT Testnet stopPrice log must preserve 7-decimal precision, got: {:?}",
            logs.iter().map(|l| &l.message).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn test_portfolio_breaker_sync_partial_failure_queues_failed_only_and_locks_across_midnight_483() {
        use std::sync::atomic::AtomicBool;

        let fail_sol = Arc::new(AtomicBool::new(true));
        let fail_sol_srv = fail_sol.clone();
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let fail_flag = fail_sol_srv.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    let body_str = raw.split("\r\n\r\n").nth(1).unwrap_or("");
                    let req_all = format!("{line}\n{body_str}");

                    let (status, body) = if line.contains("/fapi/v2/balance") {
                        ("200 OK", r#"[{"asset":"USDT","balance":"1000.0","availableBalance":"900.0","crossUnPnl":"0.0"}]"#.to_string())
                    } else if line.contains("/fapi/v2/positionRisk") {
                        if fail_flag.load(Ordering::SeqCst) {
                            ("200 OK", r#"[
                                {"symbol":"ETHUSDT","positionAmt":"0.5","entryPrice":"2500","markPrice":"2480","unRealizedProfit":"-10.0","leverage":"5"},
                                {"symbol":"SOLUSDT","positionAmt":"2.0","entryPrice":"150","markPrice":"145","unRealizedProfit":"-10.0","leverage":"5"}
                            ]"#.to_string())
                        } else {
                            ("200 OK", r#"[
                                {"symbol":"SOLUSDT","positionAmt":"2.0","entryPrice":"150","markPrice":"145","unRealizedProfit":"-10.0","leverage":"5"}
                            ]"#.to_string())
                        }
                    } else if line.contains("/fapi/v1/positionSide/dual") {
                        ("200 OK", r#"{"dualSidePosition":false}"#.to_string())
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        ("200 OK", r#"{"code":200,"msg":"success"}"#.to_string())
                    } else if line.contains("POST /fapi/v1/order") {
                        if req_all.contains("symbol=SOLUSDT") && fail_flag.load(Ordering::SeqCst) {
                            ("500 Internal Server Error", r#"{"code":-1000,"msg":"sol close failed"}"#.to_string())
                        } else {
                            ("200 OK", r#"{"orderId":7101,"executedQty":"1.0","avgPrice":"145"}"#.to_string())
                        }
                    } else {
                        ("200 OK", "[]".to_string())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        let fc = state.futures_client().await;
        let cfg = StrategyConfig {
            auto_enabled: true,
            mode: ExecutionMode::BinanceTestnet,
            symbols: vec!["BTCUSDT".into()],
            ..Default::default()
        };
        *state.strategy_config.write().await = cfg.clone();

        let base = format!("http://{addr}");
        let other_syms = vec!["ETHUSDT".to_string(), "SOLUSDT".to_string()];
        maybe_sync_closed_other_symbols_to_testnet(
            &state,
            &fc,
            &cfg,
            Some(("k", "s")),
            Some(&base),
            &other_syms,
            None,
        )
        .await;

        {
            let mut paper = state.paper_portfolio.write().await;
            assert_eq!(
                paper.pending_testnet_closes,
                vec!["SOLUSDT".to_string()],
                "only failed symbol SOLUSDT must be queued for retry; ETHUSDT succeeded"
            );
            assert!(
                paper.circuit_breaker_reason.is_some(),
                "must trigger persistent fault circuit breaker"
            );
            // Cross UTC midnight: fault breaker must remain locked
            let next_day_ms = (paper.last_day_bucket + 1) * 86_400_000 + 5_000;
            let _ = paper.check_realtime_risk("BTCUSDT", 50_000.0, &cfg, next_day_ms);
            assert!(
                paper.circuit_breaker_reason.is_some(),
                "fault breaker must remain locked across UTC midnight"
            );
        }

        // Now allow SOLUSDT close to succeed and verify retry_pending_testnet_closes_with_exec clears SOLUSDT
        // followed by reconcile_testnet_portfolio_with_epoch.
        fail_sol.store(false, Ordering::SeqCst);
        let exec = TestnetExecutor::new(Some(&base)).expect("exec");
        let mut untracked = HashSet::from(["SOLUSDT".to_string(), "BTCUSDT".to_string()]);
        let retried = retry_pending_testnet_closes_with_exec(
            &state,
            &exec,
            "k",
            "s",
            &mut untracked,
            None,
        )
        .await;
        assert!(retried, "retry helper must report queue update on success");
        assert!(
            !untracked.contains("SOLUSDT") && untracked.contains("BTCUSDT"),
            "retry helper must clear only closed symbol from untracked_tn_syms: {untracked:?}"
        );
        let (_, post_retry_untracked) = reconcile_testnet_portfolio_with_epoch(
            &state,
            &exec,
            "k",
            "s",
            10_000,
            None,
        )
        .await
        .expect("reconcile after retry");
        assert!(post_retry_untracked.contains("SOLUSDT") || !post_retry_untracked.contains("ETHUSDT"));
        {
            let mut paper = state.paper_portfolio.write().await;
            assert!(
                paper.pending_testnet_closes.is_empty(),
                "retry helper must remove SOLUSDT after close succeeds: {:?}",
                paper.pending_testnet_closes
            );
            let day2_ms = (paper.last_day_bucket + 2) * 86_400_000 + 5_000;
            let _ = paper.check_realtime_risk("BTCUSDT", 50_000.0, &cfg, day2_ms);
            assert!(
                paper.circuit_breaker_reason.is_some(),
                "manual-check fault breaker must stay locked across midnight even after queue drains"
            );
        }
    }

    #[tokio::test]
    async fn test_bar_still_forming_2r_partial_persists_immediately_on_mid_loop_abort_483() {
        use bcm_binance::EndpointPool;
        use bcm_core::ProxyMode;
        use bcm_storage::{platform_cipher_for_db, Storage};

        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("forming_2r_abort.sqlite3");
        let storage = Arc::new(
            Storage::open(&db_path, platform_cipher_for_db(&db_path).expect("cipher"))
                .expect("open disk storage"),
        );
        let state = Arc::new(AppCoreState::from_storage(storage.clone()).expect("from_storage"));

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let state_hook = state.clone();
        let abort_eth = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let abort_eth_srv = abort_eth.clone();

        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(1_700_000_000_000);
        let bar_open_ms = now_ms - 60_000;
        let bar_close_ms = bar_open_ms + 899_999;

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let st = state_hook.clone();
                let abort_flag = abort_eth_srv.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let body = if first_line.contains("exchangeInfo") {
                        r#"{"symbols":[{"symbol":"BTCUSDT","pricePrecision":2,"quantityPrecision":3,"filters":[{"filterType":"LOT_SIZE","minQty":"0.001","stepSize":"0.001"},{"filterType":"MIN_NOTIONAL","notional":"5"}]}]}"#.to_string()
                    } else if first_line.contains("symbol=ETHUSDT") {
                        if abort_flag.load(Ordering::SeqCst) {
                            st.strategy_epoch.fetch_add(1, Ordering::SeqCst);
                        }
                        "[]".to_string()
                    } else {
                        // Latest forming candle price = 52500 (>= 2R target 52000 for entry=50000, stop=49000)
                        format!(
                            r#"[[{bar_open_ms},"50100.00","52600.00","50000.00","52500.00","1000.0",{bar_close_ms},"50000000.0",10,"500.0","25000000.0","0"]]"#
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

        let mock_pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("mock pool"),
        );
        *state.endpoint_pool.write().await = mock_pool;
        {
            let mut c = state.strategy_config.write().await;
            c.auto_enabled = true;
            c.interval = "15m".into();
            c.symbols = vec!["BTCUSDT".into(), "ETHUSDT".into()];
        }
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.last_day_bucket = now_ms / 86_400_000;
            let mut pos = sample_position("BTCUSDT");
            pos.qty = 0.04;
            pos.margin_used_usdt = 400.0;
            pos.opened_at_ms = now_ms - 120_000;
            pos.last_funding_bucket = Some(now_ms / (8 * 3_600_000));
            paper.available_margin_usdt = 600.0;
            paper.open_positions.push(pos);
            paper.last_bar_open_time_ms.insert("BTCUSDT".into(), bar_open_ms);
            paper.refresh_equity();
        }

        run_strategy_cycle_inner(None, &state).await;

        let persisted = storage
            .load_strategy_state()
            .expect("load after forming 2R")
            .expect("bar_still_forming 2R partial must persist immediately before ETHUSDT aborts loop");
        let saved_paper: bcm_strategy::PaperPortfolio =
            serde_json::from_str(&persisted.1).expect("deserialize persisted paper");
        assert_eq!(saved_paper.open_positions.len(), 1);
        assert!(saved_paper.open_positions[0].partial_taken, "partial_taken must be persisted");
        assert!(
            (saved_paper.open_positions[0].qty - 0.02).abs() < 1e-9,
            "qty must be halved once to 0.02, got {}",
            saved_paper.open_positions[0].qty
        );
        assert_eq!(saved_paper.closed_trades.len(), 1);

        // Simulate restart from disk and run another forming-bar cycle: must NOT double-halve
        abort_eth.store(false, Ordering::SeqCst);
        let storage2 = Arc::new(
            Storage::open(&db_path, platform_cipher_for_db(&db_path).expect("cipher2"))
                .expect("reopen storage"),
        );
        let state2 = Arc::new(AppCoreState::from_storage(storage2).expect("rehydrate state"));
        *state2.endpoint_pool.write().await = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("mock pool2"),
        );
        run_strategy_cycle_inner(None, &state2).await;

        let paper2 = state2.paper_portfolio.read().await;
        assert_eq!(paper2.open_positions.len(), 1);
        assert!(
            (paper2.open_positions[0].qty - 0.02).abs() < 1e-9,
            "restarted cycle must NOT halve 2R position a second time, got {}",
            paper2.open_positions[0].qty
        );
        assert_eq!(paper2.closed_trades.len(), 1);
    }

    #[tokio::test]
    async fn test_fresh_ws_symbol_price_immune_to_os_clock_behind_binance_server() {
        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        // Simulate OS clock 1 hour behind Binance server event_time_ms, and tick received 25s ago (stale!)
        {
            let mut ticks = state.latest_ticks.write().await;
            ticks.insert(
                "BTCUSDT".into(),
                bcm_core::TickerTick {
                    symbol: "BTCUSDT".into(),
                    last_price: 99_000.0,
                    open_price: 98_000.0,
                    high_price: 99_500.0,
                    low_price: 97_500.0,
                    quote_volume: 1_000_000.0,
                    event_time_ms: now_ms + 3_600_000,
                },
            );
            let mut recv = state.latest_tick_received_at.write().await;
            recv.insert(
                "BTCUSDT".into(),
                std::time::Instant::now() - Duration::from_secs(25),
            );
        }
        assert!(
            fresh_ws_symbol_price(&state, "BTCUSDT", now_ms).await.is_none(),
            "25s-stale WS tick must return None even when OS clock is 1h behind Binance server time"
        );

        // Fresh tick (received just now) with server event_time_ms 1h ahead MUST still be accepted
        state
            .record_ticker_batch(vec![bcm_core::TickerTick {
                symbol: "BTCUSDT".into(),
                last_price: 99_123.0,
                open_price: 98_000.0,
                high_price: 99_500.0,
                low_price: 97_500.0,
                quote_volume: 1_000_000.0,
                event_time_ms: now_ms + 3_600_000,
            }])
            .await;
        assert_eq!(
            fresh_ws_symbol_price(&state, "BTCUSDT", now_ms).await,
            Some(99_123.0)
        );
    }

    #[tokio::test]
    async fn test_kline_failure_falls_back_to_fresh_ws_stop_loss_and_meme_429_propagates_backoff() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let req = String::from_utf8_lossy(&buf);
                    let resp = if req.contains("/fapi/v1/time") {
                        let now_ms = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap()
                            .as_millis();
                        let body = format!(r#"{{"serverTime":{now_ms}}}"#);
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                    } else {
                        let body = r#"{"code":-1003,"msg":"Too many requests"}"#;
                        format!(
                            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 5\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                    };
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.available_margin_usdt = 498.75;
            paper.open_positions.push(sample_position("BTCUSDT"));
            paper.refresh_equity();
        }
        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let spec = default_symbol_trade_spec("BTCUSDT");

        assert!(!state.strategy_testnet_rate_limited.load(Ordering::SeqCst));
        sync_paper_action_to_testnet(
            &state, &exec, "k", "s", "BTCUSDT", None, 1_000.0, &spec, 900_000, 4_000,
        )
        .await;
        assert!(
            state.strategy_testnet_rate_limited.load(Ordering::SeqCst),
            "Testnet HTTP 429 must flip strategy_testnet_rate_limited so the cycle aborts remaining symbols"
        );
    }

    #[tokio::test]
    async fn test_issue_484_reconcile_uses_user_trades_fill_and_entry_slippage_replaces_tp() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let body = if line.contains("/fapi/v2/balance") {
                        r#"[{"asset":"USDT","balance":"1060.0","availableBalance":"1060.0","crossUnPnl":"0.0"}]"#
                    } else if line.contains("/fapi/v2/positionRisk") {
                        "[]"
                    } else if line.contains("/fapi/v1/userTrades") {
                        r#"[{"id":10,"orderId":888,"side":"SELL","positionSide":"BOTH","price":"52000.0","qty":"0.05","realizedPnl":"100.0","time":5000}]"#
                    } else if line.contains("/fapi/v1/leverage") {
                        r#"{"leverage":5}"#
                    } else if line.contains("/fapi/v1/positionSide/dual") {
                        r#"{"dualSidePosition":false}"#
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        r#"{"code":200,"msg":"success"}"#
                    } else if line.contains("type=STOP_MARKET") {
                        r#"{"orderId":6002}"#
                    } else if line.contains("type=TAKE_PROFIT_MARKET") {
                        r#"{"orderId":6003}"#
                    } else {
                        r#"{"orderId":6001,"status":"FILLED","executedQty":"0.05","avgPrice":"51500.0"}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");

        // Part 1: Passive close reconciliation must record exact userTrades exit_price (52_000.0) without double slippage
        {
            let mut paper = state.paper_portfolio.write().await;
            let mut pos = sample_position("BTCUSDT");
            pos.mark_price = 50_100.0;
            pos.opened_at_ms = 1_000;
            paper.open_positions.push(pos);
        }
        let (changed, _) =
            reconcile_testnet_portfolio_with_epoch(&state, &exec, "k", "s", 6_000, None)
                .await
                .expect("reconcile");
        assert!(changed);
        {
            let paper = state.paper_portfolio.read().await;
            assert!(paper.open_positions.is_empty());
            assert_eq!(paper.closed_trades.len(), 1);
            assert!(
                (paper.closed_trades[0].exit_price - 52_000.0).abs() < 1e-6,
                "passive close must use exact userTrades fill price 52000.0, got {}",
                paper.closed_trades[0].exit_price
            );
        }

        // Part 2: Entry slippage widening |entry - initial_stop| so target_2r > old TP must recalibrate and replace TP order
        {
            let mut paper = state.paper_portfolio.write().await;
            let mut pos = sample_position("BTCUSDT");
            pos.entry_price = 50_000.0;
            pos.mark_price = 50_000.0;
            pos.initial_stop = 49_000.0;
            pos.stop_price = 49_000.0;
            pos.take_profit_price = Some(53_000.0);
            paper.open_positions.push(pos);
            paper.available_margin_usdt = 500.0;
            paper.refresh_equity();
        }
        let spec = default_symbol_trade_spec("BTCUSDT");
        sync_paper_action_to_testnet(
            &state, &exec, "k", "s", "BTCUSDT", None, 1_000.0, &spec, 900_000, 7_000,
        )
        .await;
        let recorded = requests.lock().unwrap();
        let tp_count = recorded
            .iter()
            .filter(|l| l.contains("type=TAKE_PROFIT_MARKET"))
            .count();
        assert!(
            tp_count >= 2,
            "entry slippage crossing 2R/TP must re-place recalibrated TAKE_PROFIT_MARKET (count={tp_count}): {recorded:?}"
        );
    }

    #[tokio::test]
    async fn test_issue_517_kill_switch_preempts_slow_testnet_http_without_blocking() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let tn_url = format!("http://{addr}");
        let cancel_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let cancel_hits_c = cancel_hits.clone();

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let ch = cancel_hits_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let first_line = req.lines().next().unwrap_or("");
                    if first_line.contains("/fapi/v1/leverage") {
                        // Simulate slow/hung Testnet HTTP on worker open
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        return;
                    }
                    if first_line.contains("/fapi/v1/allOpenOrders") {
                        ch.fetch_add(1, Ordering::SeqCst);
                    }
                    let body = if first_line.contains("/fapi/v2/positionRisk") {
                        "[]"
                    } else {
                        r#"{"code":200,"msg":"success"}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));
        state
            .active_storage()
            .set_secret("binance_testnet_api_key", "tn_k")
            .expect("key");
        state
            .active_storage()
            .set_secret("binance_testnet_api_secret", "tn_s")
            .expect("sec");
        {
            let mut cfg = state.strategy_config.write().await;
            cfg.mode = ExecutionMode::BinanceTestnet;
            cfg.auto_enabled = true;
            cfg.symbols = vec!["BTCUSDT".into()];
        }
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.open_positions.push(sample_position("BTCUSDT"));
        }

        // Pre-warm TestnetExecutor proxy pool and specs cache so test measures lock/preemption latency.
        let exec = TestnetExecutor::new_with_proxy_async(Some(&tn_url), &bcm_core::ProxyMode::DirectFirstAuto)
            .await
            .expect("exec");
        let spec = default_symbol_trade_spec("BTCUSDT");
        state
            .futures_specs_cache
            .write()
            .await
            .insert("BTCUSDT".into(), spec.clone());
        let worker_state = state.clone();
        let start_epoch = state.strategy_epoch.load(Ordering::SeqCst);
        let worker_task = tokio::spawn(async move {
            sync_paper_action_to_testnet_with_epoch(
                &worker_state,
                &exec,
                "tn_k",
                "tn_s",
                "BTCUSDT",
                None,
                2_500.0,
                &spec,
                900_000,
                1_000_000,
                Some(start_epoch),
            )
            .await;
        });

        // Give worker time to enter slow /fapi/v1/leverage HTTP call
        tokio::time::sleep(Duration::from_millis(80)).await;

        let started = std::time::Instant::now();
        let ks_state = state
            .trigger_strategy_kill_switch_with_testnet_url(Some(&tn_url))
            .await
            .expect("kill switch must succeed promptly");
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_millis(800),
            "Kill Switch must NOT block on worker's 5s Testnet HTTP (took {elapsed:?})"
        );
        assert!(ks_state.portfolio.kill_switch_triggered);
        assert!(!ks_state.config.auto_enabled);
        assert!(
            cancel_hits.load(Ordering::SeqCst) >= 1,
            "Kill Switch must send Testnet emergency close/cancel"
        );
        // Worker task must abort promptly via strategy_epoch_notify rather than sleeping 5s
        tokio::time::timeout(Duration::from_millis(500), worker_task)
            .await
            .expect("worker must abort promptly on strategy_epoch_notify")
            .expect("worker join");
    }

    #[tokio::test]
    async fn test_issue_517_slow_symbol_fetch_does_not_block_open_position_stop_loss() {
        use bcm_binance::EndpointPool;
        use bcm_core::ProxyMode;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(1_796_450_000_000);

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let first_line = req.lines().next().unwrap_or("");
                    if first_line.contains("symbol=BTCUSDT") {
                        // Slow symbol without open position sleeps 3s
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        return;
                    }
                    let body = if first_line.contains("/fapi/v1/time") {
                        format!(r#"{{"serverTime":{now_ms}}}"#)
                    } else if first_line.contains("/fapi/v1/exchangeInfo") {
                        r#"{"symbols":[{"symbol":"ETHUSDT","baseAsset":"ETH","quoteAsset":"USDT","pricePrecision":2,"quantityPrecision":3,"filters":[{"filterType":"PRICE_FILTER","tickSize":"0.01"},{"filterType":"LOT_SIZE","stepSize":"0.001","minQty":"0.001"},{"filterType":"MIN_NOTIONAL","notional":"5"}]}]}"#.to_string()
                    } else if first_line.contains("/fapi/v1/klines") {
                        // 2 candles showing ETH price dropped below stop_price (1900 < 1950)
                        let t0 = now_ms - 120_000;
                        let t1 = now_ms - 60_000;
                        format!(
                            r#"[[{t0},"2000","2010","1990","2000","10",{},"100",10,"5","50","0"],[{t1},"2000","2000","1890","1900","10",{},"100",10,"5","50","0"]]"#,
                            t0 + 59_999,
                            t1 + 59_999
                        )
                    } else {
                        "{}".to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));
        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(5),
            )
            .expect("pool"),
        );
        *state.endpoint_pool.write().await = pool;
        {
            let mut cfg = state.strategy_config.write().await;
            cfg.mode = ExecutionMode::Paper;
            cfg.auto_enabled = true;
            cfg.interval = "15m".into();
            cfg.symbols = vec!["BTCUSDT".into(), "ETHUSDT".into()];
        }
        {
            let mut paper = state.paper_portfolio.write().await;
            // Forming bar for both symbols so ETHUSDT uses fast 2-candle / price check
            paper.last_bar_open_time_ms.insert("BTCUSDT".into(), now_ms - 10_000);
            paper.last_bar_open_time_ms.insert("ETHUSDT".into(), now_ms - 10_000);
            let mut eth_pos = sample_position("ETHUSDT");
            eth_pos.entry_price = 2_000.0;
            eth_pos.mark_price = 2_000.0;
            eth_pos.initial_stop = 1_950.0;
            eth_pos.stop_price = 1_950.0;
            eth_pos.liquidation_price = 1_600.0;
            paper.open_positions.push(eth_pos);
        }

        // Note: BTCUSDT has forming bar & no position so it's skipped anyway;
        // test BOTH: force BTCUSDT to NOT have last_bar_open_time_ms so BTCUSDT actually enters 3s slow fetch!
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.last_bar_open_time_ms.remove("BTCUSDT");
        }

        let cycle_state = state.clone();
        let cycle_task = tokio::spawn(async move {
            run_strategy_cycle_inner(None, &cycle_state).await;
        });

        // Wait up to 800ms: ETHUSDT stop-loss MUST execute even while BTCUSDT fetch is still hung for 3s!
        let deadline = tokio::time::Instant::now() + Duration::from_millis(800);
        let mut eth_closed = false;
        while tokio::time::Instant::now() < deadline {
            if state.paper_portfolio.read().await.open_positions.is_empty() {
                eth_closed = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            eth_closed,
            "ETHUSDT open-position stop-loss must trigger promptly (<800ms) without waiting on BTCUSDT 3s slow klines"
        );
        state.bump_strategy_epoch();
        tokio::time::timeout(Duration::from_millis(400), cycle_task)
            .await
            .expect("cycle aborts promptly on epoch bump")
            .expect("cycle join");
    }

    #[tokio::test]
    async fn test_issue_517_manual_meme_scan_does_not_block_on_slow_background_scan() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let slow_once = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let slow_once_c = slow_once.clone();

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let s_flag = slow_once_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let first_line = req.lines().next().unwrap_or("");
                    if first_line.contains("/token-boosts/") && s_flag.swap(false, Ordering::SeqCst) {
                        // First scan (background cycle) stalls for 3s
                        tokio::time::sleep(Duration::from_secs(3)).await;
                    }
                    let body = "[]";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));
        {
            let mut cfg = state.meme_sniper_config.write().await;
            cfg.auto_scan_enabled = true;
        }
        let base = format!("http://{addr}");
        let bg_state = state.clone();
        let bg_base = base.clone();
        let bg_task = tokio::spawn(async move {
            run_meme_radar_cycle_with_urls(None, &bg_state, Some(&bg_base), Some(&bg_base), Some(&bg_base)).await;
        });

        tokio::time::sleep(Duration::from_millis(80)).await;
        let started = std::time::Instant::now();
        let _ = state
            .scan_golden_dogs_now_with_urls(Some(&base), Some(&base), Some(&base))
            .await
            .expect("manual scan ok");
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(800),
            "manual scan must NOT block on background meme scan HTTP (took {elapsed:?})"
        );
        let _ = bg_task.await;
    }

    #[tokio::test]
    async fn test_issue486_ai_filter_fallback_allow_logs_throttled_warn() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let body = r#"{"error":"upstream failed"}"#;
                    let resp = format!(
                        "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        *state.paper_portfolio.write().await = bcm_strategy::PaperPortfolio::new(1_000.0, 0);
        {
            let mut specs = state.futures_specs_cache.write().await;
            for s in ["BTCUSDT", "ETHUSDT", "SOLUSDT"] {
                specs.insert(s.into(), default_symbol_trade_spec(s));
            }
        }
        let fc = state.futures_client().await;
        let mut cfg = StrategyConfig {
            auto_enabled: true,
            preset: bcm_strategy::StrategyPreset::TrendBreakout,
            symbols: vec!["BTCUSDT".into(), "ETHUSDT".into(), "SOLUSDT".into()],
            ai_filter: bcm_strategy::AiFilterConfig {
                enabled: true,
                endpoint_url: format!("http://{addr}/v1/chat/completions"),
                model: "test-model".into(),
                timeout_secs: 2,
            },
            ..Default::default()
        };

        let mut bars = Vec::new();
        for i in 0..55 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 105.0, 121.0));
        bars.push(make_bar(56 * 900_000, 121.0, 122.2, 120.8, 122.0));

        // 1) Missing AI API Key triggers fallback Allow -> must log WARN once and throttle identical 2nd symbol
        let _ = process_symbol_bars(&state, &fc, "BTCUSDT", &bars, &cfg, None, None, None, 56 * 900_000 + 5_000).await;
        let _ = process_symbol_bars(&state, &fc, "ETHUSDT", &bars, &cfg, None, None, None, 56 * 900_000 + 5_000).await;

        let missing_key_warns: Vec<_> = {
            let logs = state.strategy_logs.read().await;
            logs.iter()
                .filter(|l| l.level == "WARN" && l.message.contains("AI 过滤") && l.message.contains("未配置 AI API Key"))
                .cloned()
                .collect()
        };
        assert_eq!(
            missing_key_warns.len(),
            1,
            "missing-key AI fallback Allow must emit 1 throttled WARN log across symbols, got: {missing_key_warns:?}"
        );

        // 2) Different fallback reason (HTTP 500 with key present) must emit a new WARN log immediately
        cfg.risk.max_open_positions = 5;
        let _ = process_symbol_bars(&state, &fc, "SOLUSDT", &bars, &cfg, Some("sk-test"), None, None, 56 * 900_000 + 6_000).await;
        let http500_warns: Vec<_> = {
            let logs = state.strategy_logs.read().await;
            logs.iter()
                .filter(|l| l.level == "WARN" && l.message.contains("AI 过滤") && l.message.contains("HTTP 500"))
                .cloned()
                .collect()
        };
        assert_eq!(
            http500_warns.len(),
            1,
            "distinct HTTP 500 fallback reason must log immediately, got: {http500_warns:?}"
        );
    }

    #[tokio::test]
    async fn test_issue_550_mark_failed_testnet_bar_action_bounded() {
        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        for idx in 0..300 {
            mark_failed_testnet_bar_action(&state, &format!("SYM{idx}USDT"), "entry", 900_000 + idx)
                .await;
        }
        let guard = state.testnet_failed_bar_guard.read().await;
        assert!(
            guard.len() <= 256,
            "testnet_failed_bar_guard must stay bounded at <= 256 entries, got {}",
            guard.len()
        );
    }

    #[tokio::test]
    async fn test_issue_599_degraded_subendpoint_still_runs_zero_token_veto_and_logs_without_model_name() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let fut_next = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0)
                + 3_600_000;
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    if first.contains("/futures/data/topLongShortPositionRatio")
                        || first.contains("/futures/data/takerlongshortRatio")
                    {
                        let body = r#"{"code":-1121,"msg":"Invalid symbol."}"#;
                        let resp = format!(
                            "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = s.write_all(resp.as_bytes()).await;
                        return;
                    }
                    let body = if first.contains("/fapi/v1/premiumIndex") {
                        format!(
                            r#"{{"symbol":"ALTUSDT","markPrice":"10.0","indexPrice":"10.05","lastFundingRate":"-0.003","nextFundingTime":{fut_next}}}"#
                        )
                    } else if first.contains("/fapi/v1/openInterest") {
                        r#"{"symbol":"ALTUSDT","openInterest":"500000"}"#.to_string()
                    } else if first.contains("/futures/data/openInterestHist") {
                        r#"[{"symbol":"ALTUSDT","sumOpenInterest":"500000","sumOpenInterestValue":"5000000","timestamp":1796453400000}]"#.to_string()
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

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        {
            let pool = Arc::new(
                bcm_binance::EndpointPool::new(
                    vec![format!("http://{addr}")],
                    bcm_core::ProxyMode::DirectFirstAuto,
                    Duration::from_secs(2),
                )
                .unwrap(),
            );
            *state.endpoint_pool.write().await = pool;
        }
        *state.paper_portfolio.write().await = bcm_strategy::PaperPortfolio::new(1_000.0, 0);
        {
            let mut specs = state.futures_specs_cache.write().await;
            specs.insert("ALTUSDT".into(), default_symbol_trade_spec("ALTUSDT"));
        }
        let fc = state.futures_client().await;
        let cfg = StrategyConfig {
            auto_enabled: true,
            preset: bcm_strategy::StrategyPreset::LiquiditySweepStructure,
            symbols: vec!["ALTUSDT".into()],
            ai_filter: bcm_strategy::AiFilterConfig {
                enabled: false,
                model: "gpt-4o-mini".into(),
                ..Default::default()
            },
            ..Default::default()
        };

        // Construct bars triggering LiquiditySweepStructure OpenShort (sweep above prev_high 101.5 and close back below)
        let mut bars = Vec::new();
        for i in 0..60 {
            let base = 100.0 + ((i % 4) as f64 - 1.5) * 0.4;
            let mut b = make_bar(i * 900_000, base, 101.5, base - 1.0, base - 0.1);
            b.volume = 100.0;
            bars.push(b);
        }
        let mut sweep_high = make_bar(60 * 900_000, 101.2, 103.0, 100.6, 100.9);
        sweep_high.volume = 180.0;
        bars.push(sweep_high);
        // Trailing forming bar (closed_bars = &bars[..61])
        bars.push(make_bar(61 * 900_000, 100.9, 101.0, 100.5, 100.8));

        let _ = process_symbol_bars(
            &state,
            &fc,
            "ALTUSDT",
            &bars,
            &cfg,
            None,
            None,
            None,
            61 * 900_000 + 5_000,
        )
        .await;

        assert!(
            state.paper_portfolio.read().await.open_positions.is_empty(),
            "degraded -0.30% funding squeeze must still block OpenShort even when topLS/taker return 400"
        );
        let logs = state.strategy_logs.read().await;
        assert!(
            logs.iter()
                .any(|l| l.level == "WARN" && l.message.contains("衍生品部分子接口不可用")),
            "expected WARN log for degraded sub-endpoints, got: {:?}",
            *logs
        );
        let veto_log = logs
            .iter()
            .find(|l| l.message.contains("0-Token 筹码风控拦截"))
            .expect("expected 0-Token rule interception log");
        assert!(
            !veto_log.message.contains("gpt-4o-mini") && !veto_log.message.contains("AI 过滤拦截"),
            "when ai_filter.enabled=false, log must not blame AI model: {}",
            veto_log.message
        );
    }

    #[tokio::test]
    async fn test_issue_599_liquidity_sweep_executes_with_22_closed_bars_in_live_worker() {
        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        *state.paper_portfolio.write().await = bcm_strategy::PaperPortfolio::new(1_000.0, 0);
        {
            let mut specs = state.futures_specs_cache.write().await;
            specs.insert("NEWUSDT".into(), default_symbol_trade_spec("NEWUSDT"));
        }
        let fc = state.futures_client().await;
        let cfg = StrategyConfig {
            auto_enabled: true,
            preset: bcm_strategy::StrategyPreset::LiquiditySweepStructure,
            symbols: vec!["NEWUSDT".into()],
            ai_filter: bcm_strategy::AiFilterConfig {
                enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };

        // 22 closed bars (indices 0..21) + 1 forming bar => closed_bars.len() == 22 (< 54)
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
        bars.push(make_bar(22 * 900_000, 99.3, 99.5, 99.1, 99.4));

        let changed = process_symbol_bars(
            &state,
            &fc,
            "NEWUSDT",
            &bars,
            &cfg,
            None,
            None,
            None,
            22 * 900_000 + 5_000,
        )
        .await;
        assert!(changed, "LiquiditySweepStructure must process 22 closed bars without waiting for 54");
        let paper = state.paper_portfolio.read().await;
        assert_eq!(paper.open_positions.len(), 1);
        assert_eq!(paper.open_positions[0].symbol, "NEWUSDT");
    }

    #[tokio::test]
    async fn test_issue605_non_splittable_same_bar_2r_pyramid_and_leverage_err() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();
        let fail_lev = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let fail_lev_c = fail_lev.clone();

        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                let fl = fail_lev_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());

                    let (status, body) = if line.contains("/fapi/v1/positionSide/dual") {
                        ("200 OK", r#"{"dualSidePosition":false}"#)
                    } else if line.contains("/fapi/v1/leverage") {
                        if fl.load(Ordering::SeqCst) {
                            ("400 Bad Request", r#"{"code":-4028,"msg":"Leverage invalid"}"#)
                        } else {
                            ("200 OK", r#"{"leverage":5}"#)
                        }
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        ("200 OK", r#"{"code":200,"msg":"success"}"#)
                    } else if line.contains("type=STOP_MARKET") {
                        ("200 OK", r#"{"orderId":9102}"#)
                    } else if line.contains("type=TAKE_PROFIT_MARKET") {
                        ("200 OK", r#"{"orderId":9103}"#)
                    } else if line.contains("reduceOnly=true") {
                        ("200 OK", r#"{"orderId":9104,"status":"FILLED","executedQty":"0.002","avgPrice":"52000"}"#)
                    } else {
                        ("200 OK", r#"{"orderId":9101,"status":"FILLED","executedQty":"0.001","avgPrice":"52000"}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");
        let spec = bcm_core::SymbolTradeSpec {
            step_size: 0.001,
            min_qty: 0.001,
            min_notional: 5.0,
            ..default_symbol_trade_spec("BTCUSDT")
        };

        // Case 1: Non-splittable prev.qty = 0.001 (< 2 * min_qty = 0.002) with !prev.partial_taken && after.partial_taken && after.pyramid_count > prev.pyramid_count
        let mut prev_small = sample_position("BTCUSDT");
        prev_small.qty = 0.001;
        prev_small.entry_price = 50_000.0;
        prev_small.mark_price = 52_000.0;
        prev_small.initial_stop = 49_000.0;
        prev_small.stop_price = 49_000.0;
        prev_small.partial_taken = false;
        prev_small.pyramid_count = 0;

        let mut after_small = prev_small.clone();
        after_small.partial_taken = true;
        after_small.stop_price = 50_050.0;
        after_small.qty = 0.002;
        after_small.pyramid_count = 1;
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.open_positions.clear();
            paper.open_positions.push(after_small.clone());
        }
        sync_paper_action_to_testnet(
            &state, &exec, "k", "s", "BTCUSDT", Some(&prev_small), 900.0, &spec, 900_000, 10_000,
        )
        .await;
        {
            {
                let recorded = requests.lock().unwrap();
                assert!(
                    !recorded.iter().any(|l| l.contains("reduceOnly=true")),
                    "non-splittable same-bar 2R+pyramid must NOT emit reduceOnly order: {recorded:?}"
                );
                assert!(
                    recorded.iter().any(|l| l.contains("POST /fapi/v1/order") && l.contains("quantity=0.001") && !l.contains("reduceOnly=true")),
                    "non-splittable same-bar 2R+pyramid must place pyramid add order: {recorded:?}"
                );
            }
            let paper = state.paper_portfolio.read().await;
            assert!(paper.open_positions[0].partial_taken);
            assert_eq!(paper.open_positions[0].pyramid_count, 1);
            assert!((paper.open_positions[0].qty - 0.002).abs() < 1e-9);
        }

        // Case 2: Splittable prev.qty = 0.004 same-bar 2R + pyramid where set_leverage fails -> must abort pyramid add and preserve 2R trade
        requests.lock().unwrap().clear();
        fail_lev.store(true, Ordering::SeqCst);
        let mut prev_big = sample_position("BTCUSDT");
        prev_big.qty = 0.004;
        prev_big.entry_price = 50_000.0;
        prev_big.mark_price = 52_000.0;
        prev_big.initial_stop = 49_000.0;
        prev_big.stop_price = 49_000.0;
        prev_big.partial_taken = false;
        prev_big.pyramid_count = 0;

        let mut after_big = prev_big.clone();
        after_big.partial_taken = true;
        after_big.stop_price = 50_050.0;
        after_big.qty = 0.003;
        after_big.pyramid_count = 1;
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.open_positions.clear();
            paper.open_positions.push(after_big.clone());
            paper.closed_trades.clear();
        }
        sync_paper_action_to_testnet(
            &state, &exec, "k", "s", "BTCUSDT", Some(&prev_big), 900.0, &spec, 900_000, 12_000,
        )
        .await;
        {
            {
                let recorded = requests.lock().unwrap();
                assert!(
                    recorded.iter().any(|l| l.contains("reduceOnly=true")),
                    "splittable 2R must still execute reduceOnly: {recorded:?}"
                );
                assert!(
                    !recorded.iter().any(|l| l.contains("POST /fapi/v1/order") && l.contains("type=MARKET") && !l.contains("reduceOnly=true")),
                    "set_leverage failure must abort pyramid market order: {recorded:?}"
                );
            }
            let paper = state.paper_portfolio.read().await;
            assert_eq!(paper.closed_trades.len(), 1, "2R partial trade must be preserved on pyramid leverage failure");
            assert!((paper.open_positions[0].qty - 0.002).abs() < 1e-9);
            assert!(paper.open_positions[0].partial_taken);
        }
        srv.abort();
    }

    #[tokio::test]
    async fn test_issue605_already_processed_realtime_risk_respects_strategy_op_lock() {
        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        state
            .futures_specs_cache
            .write()
            .await
            .insert("BTCUSDT".into(), default_symbol_trade_spec("BTCUSDT"));
        let fc = state.futures_client().await;
        let cfg = StrategyConfig::default();
        let mut bars = Vec::new();
        for i in 0..56 {
            bars.push(make_bar(i * 900_000, 100.0, 101.0, 99.0, 100.0));
        }
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.mark_bar_processed("BTCUSDT", 55 * 900_000);
            paper.open_positions.push(sample_position("BTCUSDT"));
        }
        // Hold strategy_op_lock; already_processed realtime risk must wait for it instead of racing!
        let guard = state.strategy_op_lock.lock().await;
        let state_c = state.clone();
        let fc_c = fc.clone();
        let bars_c = bars.clone();
        let cfg_c = cfg.clone();
        let handle = tokio::spawn(async move {
            process_symbol_bars(&state_c, &fc_c, "BTCUSDT", &bars_c, &cfg_c, None, None, None, 56 * 900_000 + 5_000).await
        });
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(
            !handle.is_finished(),
            "already_processed realtime risk must wait on strategy_op_lock"
        );
        drop(guard);
        let _ = tokio::time::timeout(Duration::from_secs(3), handle)
            .await
            .expect("worker must finish once lock released")
            .expect("join");
    }

    #[tokio::test]
    async fn test_issue605_and_606_reconcile_infers_2r_and_triggers_daily_breaker_and_exact_close_price() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let phase = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let phase_c = phase.clone();

        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let p = phase_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    let ph = p.load(Ordering::SeqCst);

                    let body = if line.contains("/fapi/v1/positionSide/dual") {
                        r#"{"dualSidePosition":false}"#
                    } else if line.contains("/fapi/v2/balance") {
                        if ph == 0 {
                            r#"[{"asset":"USDT","balance":"1100.0","availableBalance":"850.0","crossUnPnl":"100.0"}]"#
                        } else {
                            // Phase 1: Testnet SL closed all positions at -10% daily drawdown (anchor 1200 -> 1080)
                            r#"[{"asset":"USDT","balance":"1080.0","availableBalance":"1080.0","crossUnPnl":"0.0"}]"#
                        }
                    } else if line.contains("/fapi/v2/positionRisk") {
                        if ph == 0 || ph == 2 {
                            r#"[{"symbol":"BTCUSDT","positionAmt":"0.05","positionSide":"BOTH","entryPrice":"50000","markPrice":"52000","unRealizedProfit":"100","leverage":"5"}]"#
                        } else {
                            "[]"
                        }
                    } else if line.contains("/fapi/v1/openOrders") {
                        if ph == 0 {
                            r#"[{"orderId":8801,"symbol":"BTCUSDT","side":"SELL","positionSide":"BOTH","type":"STOP_MARKET","stopPrice":"50050.0"}]"#
                        } else {
                            "[]"
                        }
                    } else if line.contains("/fapi/v1/userTrades") {
                        if ph == 0 {
                            "[]"
                        } else {
                            r#"[{"id":22,"orderId":8809,"side":"SELL","positionSide":"BOTH","price":"48900.0","qty":"0.05","time":15000}]"#
                        }
                    } else if line.contains("DELETE /fapi/v1/allOpenOrders") {
                        r#"{"code":200,"msg":"success"}"#
                    } else {
                        r#"{"orderId":8810,"status":"FILLED","executedQty":"0.05","avgPrice":"51234.5"}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::BinanceTestnet,
                ..Default::default()
            })
            .await
            .expect("set testnet");
        let exec = TestnetExecutor::new(Some(&format!("http://{addr}"))).expect("exec");

        // Phase 0 (#605 Item 3): crash before persist after 2R reduce -> local qty=0.1, partial_taken=false; Testnet qty=0.05 + STOP_MARKET @ 50050
        {
            let mut paper = state.paper_portfolio.write().await;
            let mut pos = sample_position("BTCUSDT");
            pos.qty = 0.1;
            pos.entry_price = 50_000.0;
            pos.initial_stop = 49_000.0;
            pos.stop_price = 49_000.0;
            pos.partial_taken = false;
            pos.opened_at_ms = 1_000;
            paper.open_positions.push(pos);
            paper.testnet_balance_synced = true;
            paper.daily_anchor_equity_usdt = 1_200.0;
        }
        let (changed0, _) =
            reconcile_testnet_portfolio_with_epoch(&state, &exec, "k", "s", 10_000, None)
                .await
                .expect("reconcile phase 0");
        assert!(changed0);
        {
            let paper = state.paper_portfolio.read().await;
            let p = &paper.open_positions[0];
            assert!(
                p.partial_taken,
                "reconcile must infer partial_taken=true when Testnet qty halved and STOP_MARKET moved to breakeven"
            );
            assert!(p.stop_price >= 50_000.0);
            assert!((p.qty - 0.05).abs() < 1e-9);
        }

        // Phase 0b (Review #3): manual partial reduction at a loss (no breakeven stop and userTrades < target_2r) must NOT infer partial_taken=true
        phase.store(2, Ordering::SeqCst);
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.open_positions.clear();
            let mut pos = sample_position("BTCUSDT");
            pos.qty = 0.1;
            pos.entry_price = 50_000.0;
            pos.initial_stop = 49_000.0;
            pos.stop_price = 49_000.0;
            pos.partial_taken = false;
            pos.opened_at_ms = 1_000;
            paper.open_positions.push(pos);
        }
        let _ = reconcile_testnet_portfolio_with_epoch(&state, &exec, "k", "s", 12_000, None)
            .await
            .expect("reconcile phase 0b");
        {
            let paper = state.paper_portfolio.read().await;
            let p = &paper.open_positions[0];
            assert!(
                !p.partial_taken,
                "manual loss reduction (< target_2r without breakeven stop) must NOT infer partial_taken=true"
            );
            assert!((p.stop_price - 49_000.0).abs() < 1e-9);
            assert!((p.qty - 0.05).abs() < 1e-9);
        }

        // Phase 1 (#606 Item 3d): Testnet SL closes remaining position at -10% drawdown -> reconcile must immediately arm daily breaker
        phase.store(1, Ordering::SeqCst);
        let (changed1, _) =
            reconcile_testnet_portfolio_with_epoch(&state, &exec, "k", "s", 20_000, None)
                .await
                .expect("reconcile phase 1");
        assert!(changed1);
        {
            let paper = state.paper_portfolio.read().await;
            assert!(
                paper.circuit_breaker_reason.is_some(),
                "reconcile after Testnet passive close with -10% drawdown must immediately trigger daily circuit breaker"
            );
        }

        // Phase 2 (#606 Item 3b): (Some(prev), None) full close writes back Testnet actual avgPrice (51234.5)
        phase.store(0, Ordering::SeqCst);
        let prev = sample_position("BTCUSDT");
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.circuit_breaker_reason = None;
            paper.open_positions.clear();
            paper.closed_trades.clear();
            paper.open_positions.push(prev.clone());
            paper.close_symbol_position("BTCUSDT", 50_100.0, "触发硬止损", 30_000);
        }
        let spec = default_symbol_trade_spec("BTCUSDT");
        sync_paper_action_to_testnet(
            &state, &exec, "k", "s", "BTCUSDT", Some(&prev), 900.0, &spec, 900_000, 30_000,
        )
        .await;
        {
            let paper = state.paper_portfolio.read().await;
            assert!(
                (paper.closed_trades[0].exit_price - 51_234.5).abs() < 1e-6,
                "full close must write back Testnet actual avgPrice 51234.5, got {}",
                paper.closed_trades[0].exit_price
            );
        }

        // Phase 3 (#606 Item 3c): PartialReduceIncomplete in worker must deduct chunk 0 executed_qty (50) instead of rolling back full qty (160)
        let listener_chunk = TcpListener::bind("127.0.0.1:0").await.expect("bind chunk");
        let addr_chunk = listener_chunk.local_addr().expect("addr chunk");
        let chunk_seq = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let chunk_seq_c = chunk_seq.clone();
        let srv_chunk = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener_chunk.accept().await {
                let cs = chunk_seq_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    let (status, body) = if line.contains("/fapi/v1/positionSide/dual") {
                        ("200 OK", r#"{"dualSidePosition":false}"#)
                    } else if line.contains("POST /fapi/v1/order") {
                        let i = cs.fetch_add(1, Ordering::SeqCst);
                        if i == 0 {
                            ("200 OK", r#"{"orderId":8891,"status":"FILLED","executedQty":"50","avgPrice":"1.25"}"#)
                        } else {
                            ("400 Bad Request", r#"{"code":-1003,"msg":"too many orders"}"#)
                        }
                    } else {
                        ("200 OK", "{}")
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });
        let exec_chunk = TestnetExecutor::new(Some(&format!("http://{addr_chunk}"))).expect("exec chunk");
        let doge_spec = bcm_core::SymbolTradeSpec {
            step_size: 1.0,
            min_qty: 1.0,
            max_qty: Some(50.0),
            market_max_qty: Some(50.0),
            min_notional: 5.0,
            tick_size: 0.0001,
            ..default_symbol_trade_spec("DOGEUSDT")
        };
        let mut doge_prev = sample_position("DOGEUSDT");
        doge_prev.qty = 160.0;
        doge_prev.entry_price = 1.0;
        doge_prev.mark_price = 1.25;
        doge_prev.initial_stop = 0.9;
        doge_prev.stop_price = 0.9;
        doge_prev.partial_taken = false;
        let mut doge_after = doge_prev.clone();
        doge_after.qty = 80.0;
        doge_after.partial_taken = true;
        doge_after.stop_price = 1.005;
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.open_positions.clear();
            paper.closed_trades.clear();
            paper.open_positions.push(doge_after);
        }
        sync_paper_action_to_testnet(
            &state, &exec_chunk, "k", "s", "DOGEUSDT", Some(&doge_prev), 900.0, &doge_spec, 900_000, 40_000,
        )
        .await;
        {
            let paper = state.paper_portfolio.read().await;
            assert_eq!(paper.open_positions.len(), 1);
            assert!(
                (paper.open_positions[0].qty - 110.0).abs() < 1e-9,
                "PartialReduceIncomplete must deduct executed chunk (160 - 50 = 110), got {}",
                paper.open_positions[0].qty
            );
            assert!(paper.open_positions[0].partial_taken);
            assert!((paper.open_positions[0].stop_price - 0.9).abs() < 1e-9);
            assert_eq!(paper.closed_trades.len(), 1);
            assert!((paper.closed_trades[0].qty - 50.0).abs() < 1e-9);
        }
        srv_chunk.abort();
        srv.abort();
    }

    #[tokio::test]
    async fn test_issue_547_paper_without_ai_skips_strategy_secret_decryption() {
        use bcm_storage::{SecretCipher, Storage, StorageError};

        struct CountingCipher(Arc<std::sync::atomic::AtomicUsize>);
        impl SecretCipher for CountingCipher {
            fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, StorageError> {
                Ok(plaintext.to_vec())
            }
            fn open(&self, ciphertext: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>, StorageError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(zeroize::Zeroizing::new(ciphertext.to_vec()))
            }
        }

        let open_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let storage = Arc::new(
            Storage::open_in_memory(Arc::new(CountingCipher(open_calls.clone())))
                .expect("in-memory"),
        );
        storage.set_secret("ai_filter_api_key", "ai-k").expect("seed");
        storage
            .set_secret("binance_testnet_api_key", "tn-k")
            .expect("seed");
        storage
            .set_secret("binance_testnet_api_secret", "tn-s")
            .expect("seed");

        let state = Arc::new(AppCoreState::from_storage(storage).expect("from_storage"));
        {
            let mut cfg = state.strategy_config.write().await;
            cfg.auto_enabled = true;
            cfg.mode = ExecutionMode::Paper;
            cfg.ai_filter.enabled = false;
            cfg.symbols.clear();
        }
        open_calls.store(0, Ordering::SeqCst);
        run_strategy_cycle_inner(None, &state).await;
        assert_eq!(
            open_calls.load(Ordering::SeqCst),
            0,
            "Paper mode with AI filter disabled must not decrypt AI or Testnet secrets"
        );
    }

    #[tokio::test]
    async fn test_issue_607_mtm_error_sanitize_recovery_emit_and_429_skip_scan() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hit_boosts = Arc::new(AtomicUsize::new(0));
        let hit_boosts_srv = hit_boosts.clone();
        let mtm_429 = Arc::new(AtomicBool::new(true));
        let mtm_429_srv = mtm_429.clone();

        let srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let hb = hit_boosts_srv.clone();
                let m429 = mtm_429_srv.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    if first_line.contains("/token-boosts/") || first_line.contains("/token-profiles/") {
                        hb.fetch_add(1, Ordering::SeqCst);
                        let resp = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]";
                        let _ = sock.write_all(resp.as_bytes()).await;
                    } else if m429.load(Ordering::SeqCst) {
                        let resp = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 33\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                        let _ = sock.write_all(resp.as_bytes()).await;
                    } else {
                        let body = r#"[{"chainId":"solana","pairAddress":"P1","baseToken":{"address":"So11111111111111111111111111111111111111112","symbol":"SOLM","name":"SolMeme"},"priceUsd":"0.001","liquidity":{"usd":50000}}]"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    }
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("mem"));
        {
            let mut cfg = state.meme_sniper_config.write().await;
            cfg.auto_scan_enabled = true;
        }
        {
            let mut mp = state.meme_sniper_portfolio.write().await;
            mp.open_positions.push(bcm_strategy::PaperMemePosition {
                id: "pos-607".into(),
                chain: "solana".into(),
                token_address: "So11111111111111111111111111111111111111112".into(),
                symbol: "SOLM".into(),
                name: "SolMeme".into(),
                entry_price_usd: 0.001,
                current_price_usd: 0.001,
                qty: 20_000.0,
                cost_usdt: 20.0,
                realized_usdt: 0.0,
                doubled_principal_out: false,
                quad_take_profit_done: false,
                peak_price_usd: 0.001,
                stop_loss_price_usd: 0.0005,
                buy_tax_pct: 0.0,
                sell_tax_pct: 0.0,
                unrealized_pnl_usdt: 0.0,
                unrealized_pnl_pct: 0.0,
                dex_url: String::new(),
                opened_at_ms: 1_000,
            });
            mp.recompute_equity();
        }

        let base = format!("http://{addr}");
        let backoff = run_meme_radar_cycle_with_urls(
            None,
            &state,
            Some(&base),
            Some(&base),
            Some(&base),
        )
        .await;
        assert_eq!(backoff, Some(Duration::from_secs(33)));
        assert_eq!(
            hit_boosts.load(Ordering::SeqCst),
            0,
            "MTM 429 must skip scan_golden_dogs on the same DexScreener domain"
        );

        // Verify recovery from Some(error) -> None triggers UI update emit even when dirty=false
        assert!(should_emit_meme_mtm_update(false, Some("old err"), None));
        assert!(!should_emit_meme_mtm_update(false, None, None));

        srv.abort();
    }

    #[tokio::test]
    async fn test_issue_603_worker_respects_external_testnet_exposures() {
        let state = Arc::new(AppCoreState::new_in_memory().expect("mem"));
        let fc = state.futures_client().await;
        let mut bars = Vec::new();
        for i in 0..55_i64 {
            let wave = if i % 3 == 0 { -0.7 } else { 0.35 };
            let p = 100.0 + (i as f64) * 0.25 + wave;
            bars.push(make_bar(i * 900_000, p - 0.3, p + 0.6, p - 0.6, p));
        }
        bars.push(make_bar(55 * 900_000, 114.5, 121.5, 114.2, 121.0));

        let mut cfg = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::TrendBreakout,
            risk: bcm_strategy::StrategyRiskConfig {
                max_open_positions: 3,
                max_same_side_positions: 1,
                max_portfolio_exposure_pct: 500.0,
                ..Default::default()
            },
            ..Default::default()
        };
        cfg.symbols = vec!["SOLUSDT".into()];
        let external = [bcm_strategy::OpenExposureSnapshot {
            side: bcm_core::PositionSideLabel::Long,
            notional_usdt: 350.0,
        }];
        let _ = process_symbol_bars_with_exposures(
            &state,
            &fc,
            "SOLUSDT",
            &bars,
            &cfg,
            None,
            None,
            None,
            55 * 900_000 + 1_000,
            true,
            true,
            None,
            &external,
        )
        .await;
        assert!(
            state.paper_portfolio.read().await.open_positions.is_empty(),
            "external same-side exposure should prevent opening a correlated long in paper portfolio"
        );
    }
}
