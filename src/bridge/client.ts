import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { createCoalescedBridge } from './requestCoalescer';
import { normalizeAllowedExternalUrl, validateAllowedExternalUrl } from '../utils/url';
import type {
  AlertEvent,
  AnomalyRuleConfig,
  AppSettings,
  AppUpdateInfo,
  AppUpdateProgress,
  BackupExportOptions,
  BackupExportResult,
  BackupImportMode,
  BackupImportResult,
  BackupPreviewResult,
  BcmBridge,
  ChannelKind,
  DerivativesOverview,
  DiagnosticReport,
  DispatchOutcome,
  ElfAnomalyItem,
  EndpointHealth,
  FeishuAlarmStatus,
  FuturesKlineUpdate,
  FuturesMarketSnapshot,
  FuturesMarkPriceUpdate,
  LiquidationOrderTick,
  LobbyPage,
  LobbyQuery,
  MobileMonitoringStatus,
  OrderBookSnapshot,
  PersonalAccountSnapshot,
  PositionComparisonReport,
  PriceAlertRule,
  PublicTradeTick,
  RuntimeProfileInfo,
  SecretKey,
  SecretStatus,
  SquareCommentsPage,
  SquareFeedPage,
  SquareFeedQuery,
  SquarePost,
  StoredAlertRecord,
  StrategyConfig,
  StrategyDashboardState,
  StrategyPreset,
  TestChannelResult,
  TickerTick,
  TraderFullSnapshot,
  WatchedSquareCreatorRecord,
  WatchedTraderRecord,
} from './types';

function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

/**
 * Subscribe to Tauri desktop window scale factor changes (e.g., dragging across monitors with different DPI).
 */
export async function subscribeWindowScaleChanged(
  cb: (scaleFactor: number) => void,
): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  try {
    return await getCurrentWindow().onScaleChanged(({ payload }) => {
      if (Number.isFinite(payload?.scaleFactor) && payload.scaleFactor > 0) {
        cb(payload.scaleFactor);
      }
    });
  } catch {
    return () => {};
  }
}

let demoFixturesPromise: Promise<typeof import('./demoFixtures')> | null = null;
function loadDemoFixtures(): Promise<typeof import('./demoFixtures')> {
  if (!demoFixturesPromise) {
    demoFixturesPromise = import('./demoFixtures');
  }
  return demoFixturesPromise;
}

const FALLBACK_SETTINGS: AppSettings = {
  theme: 'Dark',
  proxy_mode: { kind: 'direct_first_auto' },
  phone_cooldown_secs: 300,
  tts_enabled: true,
  popup_enabled: false,
  feishu_enabled: false,
  wechat_pushplus_enabled: false,
  wxpusher_enabled: false,
  voice_phone_provider: 'PushPlusVoice',
  voice_phone_enabled: false,
  personal_readonly_api_enabled: false,
  ntfy_enabled: false,
  alert_sound_mode: 'chime_and_voice',
  android_bg_keepalive_enabled: false,
  global_phone_cooldown_secs: 60,
  text_cooldown_secs: 30,
  dnd_enabled: false,
  dnd_start_minute: 23 * 60,
  dnd_end_minute: 7 * 60,
  dnd_allow_priority: false,
  feishu_continuous_alarm_enabled: false,
  feishu_alarm_interval_secs: 15,
};

let localSettings: AppSettings = { ...FALLBACK_SETTINGS };
let localFeishuAlarmStatus: FeishuAlarmStatus = {
  active: false,
  alarm_id: '',
  title: '',
  summary: '',
  symbol: null,
  ring_count: 0,
  interval_secs: 15,
  merged_count: 0,
  started_at_ms: 0,
  last_sent_at_ms: null,
  last_error: null,
};
const localFeishuAlarmListeners = new Set<(status: FeishuAlarmStatus) => void>();

function notifyLocalFeishuAlarmListeners() {
  const snap = { ...localFeishuAlarmStatus };
  for (const cb of localFeishuAlarmListeners) {
    cb(snap);
  }
}
const MAX_LOCAL_STRATEGY_LOGS = 120;

function prependLocalStrategyLog(
  logs: StrategyDashboardState['logs'],
  entry: StrategyDashboardState['logs'][number],
): StrategyDashboardState['logs'] {
  return [entry, ...logs].slice(0, MAX_LOCAL_STRATEGY_LOGS);
}

const rawDefaultBridge: BcmBridge = {
  async getSettings() {
    if (isTauriRuntime()) {
      return invoke<AppSettings>('get_settings');
    }
    return { ...localSettings };
  },

  async getOverlayTheme() {
    if (isTauriRuntime()) {
      return invoke<import('./types').ThemeMode>('get_overlay_theme');
    }
    return localSettings.theme;
  },

  async getOverlayPendingAlerts() {
    if (isTauriRuntime()) {
      return invoke<AlertEvent[]>('get_overlay_pending_alerts');
    }
    return [];
  },

  async onAlertOverlaySync(cb: (alerts: AlertEvent[]) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<AlertEvent[]>('alert-overlay-sync', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async onAlertOverlayFallback(cb: (ev: AlertEvent) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<AlertEvent>('alert-overlay-fallback', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async saveSettings(settings: AppSettings) {
    if (isTauriRuntime()) {
      await invoke('save_settings', { settings });
    }
    localSettings = { ...settings };
  },

  async resetCorruptSettingsAndUnlock() {
    if (isTauriRuntime()) {
      const next = await invoke<AppSettings>('reset_corrupt_settings_and_unlock');
      localSettings = { ...next };
      return next;
    }
    localSettings = { ...FALLBACK_SETTINGS };
    return { ...FALLBACK_SETTINGS };
  },

  async onSettingsUpdated(cb: (settings: AppSettings) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<AppSettings>('settings-updated', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async saveSecret(key: SecretKey, value: string) {
    if (isTauriRuntime()) {
      await invoke('save_secret', { key, value });
    }
  },

  async saveSecretsBatch(entries: import('./types').SecretBatchEntry[]) {
    if (isTauriRuntime()) {
      await invoke('save_secrets_batch', { entries });
    }
  },

  async getSecretStatus() {
    if (isTauriRuntime()) {
      return invoke<SecretStatus>('get_secret_status');
    }
    return {
      has_feishu_webhook: false,
      has_pushplus_token: false,
      has_wxpusher_app_token: false,
      has_wxpusher_uid: false,
      has_miaotixing_id: false,
      has_ntfy_topic_url: false,
      has_coinglass_api_key: false,
      has_binance_readonly_api_key: false,
      has_binance_readonly_api_secret: false,
      has_binance_testnet_api_key: false,
      has_binance_testnet_api_secret: false,
      has_ai_filter_api_key: false,
      feishu_webhook_masked: '<empty>',
      pushplus_token_masked: '<empty>',
      wxpusher_app_token_masked: '<empty>',
      wxpusher_uid_masked: '<empty>',
      miaotixing_id_masked: '<empty>',
      ntfy_topic_url_masked: '<empty>',
      coinglass_api_key_masked: '<empty>',
      binance_readonly_api_key_masked: '<empty>',
      binance_readonly_api_secret_masked: '<empty>',
      binance_testnet_api_key_masked: '<empty>',
      binance_testnet_api_secret_masked: '<empty>',
      ai_filter_api_key_masked: '<empty>',
      secret_storage_backend: '浏览器预览模式',
    };
  },

  async testChannel(kind: ChannelKind) {
    if (isTauriRuntime()) {
      return invoke<TestChannelResult>('test_channel', { kind });
    }
    const { formatChannelLabelZh } = await import('./formatZh');
    return {
      ok: true,
      message: `[浏览器预览模式] 已模拟触发 ${formatChannelLabelZh(kind)}`,
    };
  },

  async testCoinGlassApiKey() {
    if (isTauriRuntime()) {
      return invoke<TestChannelResult>('test_coinglass_api_key');
    }
    return {
      ok: true,
      message: '[浏览器预览模式] CoinGlass 接口连通正常（模拟验证）',
    };
  },

  async probeEndpoints() {
    if (isTauriRuntime()) {
      return invoke<EndpointHealth[]>('probe_endpoints');
    }
    return [
      {
        base_url: 'https://fapi.binance.com',
        latency_ms: 16,
        healthy: true,
        via_proxy: false,
        last_error: null,
      },
      {
        base_url: 'https://www.binance.com',
        latency_ms: 28,
        healthy: true,
        via_proxy: false,
        last_error: null,
      },
    ];
  },

  async getEndpointHealth() {
    if (isTauriRuntime()) {
      return invoke<EndpointHealth[]>('get_endpoint_health');
    }
    return this.probeEndpoints();
  },

  async listAlerts(limit: number) {
    if (isTauriRuntime()) {
      return invoke<StoredAlertRecord[]>('list_alerts', { limit });
    }
    const { buildDemoAlertRecords } = await loadDemoFixtures();
    return buildDemoAlertRecords().slice(0, limit);
  },

  async triggerDemoAlert() {
    if (isTauriRuntime()) {
      return invoke<DispatchOutcome>('trigger_demo_alert');
    }
    return {
      delivered: [],
      skipped_cooldown: [],
      errors: [],
    };
  },

  async dismissOverlay(alertId?: string, jumpSymbol?: string) {
    if (isTauriRuntime()) {
      await invoke('dismiss_alert_overlay', {
        ...(alertId ? { alertId } : {}),
        ...(jumpSymbol ? { jumpSymbol } : {}),
      });
    }
  },

  async onOverlayJumpSymbol(cb: (symbol: string) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<string>('overlay-jump-symbol', (ev) => {
        if (typeof ev.payload === 'string' && ev.payload.trim()) {
          cb(ev.payload.trim().toUpperCase());
        }
      });
      return unlisten;
    }
    return () => {};
  },

  async getFeishuAlarmStatus() {
    if (isTauriRuntime()) {
      return invoke<FeishuAlarmStatus>('get_feishu_alarm_status');
    }
    return { ...localFeishuAlarmStatus };
  },

  async stopFeishuAlarm() {
    if (isTauriRuntime()) {
      return invoke<FeishuAlarmStatus>('stop_feishu_alarm');
    }
    localFeishuAlarmStatus = {
      ...localFeishuAlarmStatus,
      active: false,
    };
    notifyLocalFeishuAlarmListeners();
    return { ...localFeishuAlarmStatus };
  },

  async testFeishuAlarm() {
    if (isTauriRuntime()) {
      return invoke<FeishuAlarmStatus>('test_feishu_alarm');
    }
    const now = Date.now();
    localFeishuAlarmStatus = {
      active: true,
      alarm_id: `preview-alarm-${now}`,
      title: '[预览演示] BTCUSDT 带单员操作 / 持仓异动连响闹钟',
      summary: '请在主窗口顶部横幅或悬浮窗点击停止闹钟。',
      symbol: 'BTCUSDT',
      ring_count: 1,
      interval_secs: localSettings.feishu_alarm_interval_secs ?? 15,
      merged_count: 1,
      started_at_ms: now,
      last_sent_at_ms: now,
      last_error: null,
    };
    notifyLocalFeishuAlarmListeners();
    return { ...localFeishuAlarmStatus };
  },

  async onFeishuAlarmState(cb: (status: FeishuAlarmStatus) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<FeishuAlarmStatus>('feishu-alarm-state', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    localFeishuAlarmListeners.add(cb);
    return () => {
      localFeishuAlarmListeners.delete(cb);
    };
  },

  async getInitialTicks() {
    if (isTauriRuntime()) {
      return invoke<TickerTick[]>('get_initial_ticks');
    }
    const { buildDemoTicks } = await loadDemoFixtures();
    return buildDemoTicks();
  },

  async onTickerBatch(cb: (ticks: TickerTick[]) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<TickerTick[]>('ticker-batch', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async onAlertEvent(cb: (ev: AlertEvent) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<AlertEvent>('alert-event', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async onAlertToastSilentUpdate(cb: (ev: AlertEvent) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<AlertEvent>('alert-toast-silent-update', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async queryCopyLobby(query: LobbyQuery, force?: boolean) {
    if (isTauriRuntime()) {
      return invoke<LobbyPage>(
        'query_copy_lobby',
        force ? { query, force } : { query },
      );
    }
    const [{ buildDemoLobbyPage }, { sortLobbyCards }] = await Promise.all([
      loadDemoFixtures(),
      import('../features/copy-trading/lobbySort'),
    ]);
    const page = buildDemoLobbyPage();
    const kw = query.nickname?.trim().toLowerCase();
    let items = page.items;
    if (query.hide_full) {
      items = items.filter((c) => c.current_copy_count < c.max_copy_count);
    }
    if (kw) {
      items = items.filter(
        (c) => c.nickname.toLowerCase().includes(kw) || c.portfolio_id.includes(kw),
      );
    }
    items = sortLobbyCards(items, query.data_type);
    return { total: items.length, items };
  },

  async getCachedCopyLobby() {
    if (isTauriRuntime()) {
      return invoke<LobbyPage | null>('get_cached_copy_lobby');
    }
    return null;
  },

  async getTraderSnapshot(portfolioId: string, timeRange = '30D') {
    if (isTauriRuntime()) {
      return invoke<TraderFullSnapshot>('get_trader_snapshot', {
        portfolioId,
        timeRange,
      });
    }
    const { buildDemoTraderSnapshot } = await loadDemoFixtures();
    return buildDemoTraderSnapshot(portfolioId, timeRange);
  },

  async getCachedTraderSnapshots() {
    if (isTauriRuntime()) {
      return invoke<TraderFullSnapshot[]>('get_cached_trader_snapshots');
    }
    const { buildDemoTraderSnapshots } = await loadDemoFixtures();
    return Object.values(buildDemoTraderSnapshots());
  },

  async listWatchedTraders() {
    if (isTauriRuntime()) {
      return invoke<WatchedTraderRecord[]>('list_watched_traders');
    }
    const { buildDemoWatchedTraders } = await loadDemoFixtures();
    return buildDemoWatchedTraders();
  },

  async upsertWatchedTrader(record: WatchedTraderRecord) {
    if (isTauriRuntime()) {
      return invoke<WatchedTraderRecord[]>('upsert_watched_trader', { record });
    }
    return [record];
  },

  async removeWatchedTrader(portfolioId: string) {
    if (isTauriRuntime()) {
      return invoke<WatchedTraderRecord[]>('remove_watched_trader', { portfolioId });
    }
    return [];
  },

  async onTraderSnapshotUpdated(cb: (snap: TraderFullSnapshot) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<TraderFullSnapshot>('trader-snapshot-updated', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async onTraderPositionsDelta(cb: (delta: import('./types').TraderPositionsDelta) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<import('./types').TraderPositionsDelta>(
        'trader-positions-delta',
        (ev) => {
          cb(ev.payload);
        },
      );
      return unlisten;
    }
    return () => {};
  },

  async getDerivativesOverview(symbol: string, period = '5m', force = false) {
    if (isTauriRuntime()) {
      return invoke<DerivativesOverview>('get_derivatives_overview', { symbol, period, force });
    }
    const { buildDemoDerivativesOverview } = await loadDemoFixtures();
    return buildDemoDerivativesOverview(symbol, period);
  },

  async listElfAnomalies(limit: number) {
    if (isTauriRuntime()) {
      return invoke<ElfAnomalyItem[]>('list_elf_anomalies', { limit });
    }
    const { buildDemoElfAnomalies } = await loadDemoFixtures();
    return buildDemoElfAnomalies().slice(0, limit);
  },

  async getAnomalyRuleConfig() {
    if (isTauriRuntime()) {
      return invoke<AnomalyRuleConfig>('get_anomaly_rule_config');
    }
    return {
      rapid_move_1m_pct: 2.2,
      rapid_move_5m_pct: 4.0,
      volume_surge_mult: 3.5,
      whale_trade_usdt: 500_000,
      single_liq_usdt: 100_000,
      cascade_liq_60s_usdt: 500_000,
      extreme_funding_pct: 0.1,
      oi_surge_5m_pct: 3.0,
      symbol_cooldown_secs: 300,
      phone_on_rapid_move: true,
      phone_on_liquidation_cascade: true,
      phone_on_oi_funding: false,
    };
  },

  async getAnomalyWsStatus() {
    if (isTauriRuntime()) {
      return invoke<import('./types').AnomalyWsStatus>('get_anomaly_ws_status');
    }
    const now = Date.now();
    return {
      connected: true,
      active_endpoint: 'fstream.binance.com/market',
      using_proxy: false,
      last_error: null,
      connected_at_ms: now - 60_000,
      last_frame_at_ms: now - 1_000,
      last_liq_at_ms: now - 15_000,
      total_frames: 120,
      total_liq_events: 4,
      dropped_events: 0,
    };
  },

  async saveAnomalyRuleConfig(config: AnomalyRuleConfig) {
    if (isTauriRuntime()) {
      return invoke<AnomalyRuleConfig>('save_anomaly_rule_config', { config });
    }
    return config;
  },

  async resetCorruptAnomalyConfigAndUnlock() {
    if (isTauriRuntime()) {
      return invoke<AnomalyRuleConfig>('reset_corrupt_anomaly_config_and_unlock');
    }
    return {
      rapid_move_1m_pct: 2.2,
      rapid_move_5m_pct: 4.0,
      volume_surge_mult: 3.5,
      whale_trade_usdt: 500_000,
      single_liq_usdt: 100_000,
      cascade_liq_60s_usdt: 500_000,
      extreme_funding_pct: 0.1,
      oi_surge_5m_pct: 3.0,
      symbol_cooldown_secs: 300,
      phone_on_rapid_move: true,
      phone_on_liquidation_cascade: true,
      phone_on_oi_funding: false,
    };
  },

  async listPriceAlertRules() {
    if (isTauriRuntime()) {
      return invoke<PriceAlertRule[]>('list_price_alert_rules');
    }
    const { buildDemoPriceRules } = await loadDemoFixtures();
    return buildDemoPriceRules();
  },

  async upsertPriceAlertRule(rule: PriceAlertRule) {
    if (isTauriRuntime()) {
      return invoke<PriceAlertRule[]>('upsert_price_alert_rule', { rule });
    }
    return [rule];
  },

  async deletePriceAlertRule(id: string) {
    if (isTauriRuntime()) {
      return invoke<PriceAlertRule[]>('delete_price_alert_rule', { id });
    }
    return [];
  },

  async onElfAnomalyEvent(cb: (item: ElfAnomalyItem) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<ElfAnomalyItem>('elf-anomaly-event', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async onLiquidationTick(cb: (tick: LiquidationOrderTick) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<LiquidationOrderTick>('liquidation-tick', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async onAnomalyWsStatus(cb: (status: import('./types').AnomalyWsStatus) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<import('./types').AnomalyWsStatus>('anomaly-ws-status', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async onDerivativesOverviewUpdated(cb: (ov: DerivativesOverview) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<DerivativesOverview>('derivatives-overview-updated', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async onPollerSyncStatus(cb: (status: import('./types').PollerSyncStatus) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<import('./types').PollerSyncStatus>('poller-sync-status', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async getFuturesMarketSnapshot(symbol: string, interval: string) {
    if (isTauriRuntime()) {
      return invoke<FuturesMarketSnapshot>('get_futures_market_snapshot', {
        symbol,
        interval,
      });
    }
    const { buildDemoFuturesSnapshot } = await loadDemoFixtures();
    return buildDemoFuturesSnapshot(symbol, interval);
  },

  async getFuturesWsStatus() {
    if (isTauriRuntime()) {
      return invoke<import('./types').FuturesWsStatus>('get_futures_ws_status');
    }
    const now = Date.now();
    return {
      symbol: 'BTCUSDT',
      interval: '15m',
      connected: true,
      reconnecting: false,
      using_proxy: false,
      active_endpoint: 'fstream.binance.com/market',
      last_error: null,
      connected_at_ms: now - 30_000,
      last_frame_at_ms: now - 500,
      reconnect_count: 0,
      dropped_frames: 0,
      resync_seq: 0,
    };
  },

  async subscribeFuturesMarket(symbol: string, interval: string) {
    if (isTauriRuntime()) {
      await invoke('subscribe_futures_market', { symbol, interval });
    }
  },

  async onFuturesKlineUpdate(cb: (upd: FuturesKlineUpdate) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<FuturesKlineUpdate>('futures-kline-update', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async onFuturesDepthUpdate(cb: (ob: OrderBookSnapshot) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<OrderBookSnapshot>('futures-depth-update', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async onFuturesTradeTick(cb: (tr: PublicTradeTick) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<PublicTradeTick>('futures-trade-tick', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async onFuturesMarkPriceUpdate(cb: (upd: FuturesMarkPriceUpdate) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<FuturesMarkPriceUpdate>('futures-mark-price-update', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async onFuturesWsStatus(cb: (status: import('./types').FuturesWsStatus) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<import('./types').FuturesWsStatus>('futures-ws-status', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async onFuturesMarketBackfill(cb: (snap: FuturesMarketSnapshot) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<FuturesMarketSnapshot>('futures-market-backfill', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async onFuturesMarketBackfillError(
    cb: (err: import('./types').FuturesMarketBackfillError) => void,
  ) {
    if (isTauriRuntime()) {
      const unlisten = await listen<import('./types').FuturesMarketBackfillError>(
        'futures-market-backfill-error',
        (ev) => {
          cb(ev.payload);
        },
      );
      return unlisten;
    }
    return () => {};
  },

  async querySquareFeed(query: SquareFeedQuery, force?: boolean) {
    if (isTauriRuntime()) {
      return invoke<SquareFeedPage>(
        'query_square_feed',
        force ? { query, force: true } : { query },
      );
    }
    void force;
    const { buildDemoSquareFeed } = await loadDemoFixtures();
    const page = buildDemoSquareFeed();
    if (query.tab === 'Discover' && query.coin) {
      const { postMatchesSquareCoin } = await import('../features/square/squareCoinFilter');
      return {
        ...page,
        posts: page.posts.filter((p) => postMatchesSquareCoin(p, query.coin!)),
        has_more: false,
      };
    }
    return page;
  },

  async getSquareComments(postId: string, pageIndex: number, pageSize: number) {
    if (isTauriRuntime()) {
      return invoke<SquareCommentsPage>('get_square_comments', {
        postId,
        pageIndex,
        pageSize,
      });
    }
    void pageIndex;
    void pageSize;
    const { buildDemoSquareComments } = await loadDemoFixtures();
    return buildDemoSquareComments(postId);
  },

  get fetchTrustedMediaImage() {
    if (!isTauriRuntime()) {
      return undefined;
    }
    return (url: string) => invoke<string>('fetch_trusted_media_image', { url });
  },

  async listWatchedSquareCreators() {
    if (isTauriRuntime()) {
      return invoke<WatchedSquareCreatorRecord[]>('list_watched_square_creators');
    }
    const { buildDemoWatchedCreators } = await loadDemoFixtures();
    return buildDemoWatchedCreators();
  },

  async upsertWatchedSquareCreator(record: WatchedSquareCreatorRecord) {
    if (isTauriRuntime()) {
      return invoke<WatchedSquareCreatorRecord[]>('upsert_watched_square_creator', { record });
    }
    return [record];
  },

  async removeWatchedSquareCreator(authorId: string) {
    if (isTauriRuntime()) {
      return invoke<WatchedSquareCreatorRecord[]>('remove_watched_square_creator', { authorId });
    }
    return [];
  },

  async listSquareBookmarks() {
    if (isTauriRuntime()) {
      return invoke<SquarePost[]>('list_square_bookmarks');
    }
    return [];
  },

  async toggleSquareBookmark(post: SquarePost) {
    if (isTauriRuntime()) {
      return invoke<SquarePost[]>('toggle_square_bookmark', { post });
    }
    return [post];
  },

  async listCachedSquarePosts(limit: number) {
    if (isTauriRuntime()) {
      return invoke<SquarePost[]>('list_cached_square_posts', { limit });
    }
    return [];
  },

  async onSquareNewPost(cb: (post: SquarePost) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<SquarePost>('square-new-post', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async getPersonalAccountSnapshot() {
    if (isTauriRuntime()) {
      return invoke<PersonalAccountSnapshot>('get_personal_account_snapshot');
    }
    throw new Error('个人只读 API 仓位对照仅在桌面/Android 客户端加密沙盒内运行');
  },

  async comparePersonalWithTrader(portfolioId: string, copyRatio: number, timeRange = '30D') {
    if (isTauriRuntime()) {
      return invoke<PositionComparisonReport>('compare_personal_with_trader', {
        portfolioId,
        copyRatio,
        timeRange,
      });
    }
    throw new Error('个人只读 API 仓位对照仅在桌面/Android 客户端加密沙盒内运行');
  },

  async checkAppUpdate() {
    if (isTauriRuntime()) {
      return invoke<AppUpdateInfo>('check_app_update');
    }
    return {
      supported: false,
      update_available: false,
      current_version: '',
      latest_version: null,
      release_notes: null,
      published_at: null,
      release_url: 'https://github.com/Aw999Lab/bcm-terminal/releases/latest',
    };
  },

  async installAppUpdate() {
    if (isTauriRuntime()) {
      return invoke<boolean>('install_app_update');
    }
    return false;
  },

  async onAppUpdateProgress(cb: (progress: AppUpdateProgress) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<AppUpdateProgress>('app-update-progress', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async getRuntimeProfile() {
    if (isTauriRuntime()) {
      return invoke<RuntimeProfileInfo>('get_runtime_profile');
    }
    return {
      profile: null,
      sandbox: false,
      has_alert_overlay: false,
      app_version: '',
      db_degraded: false,
    };
  },

  async retryOpenPersistentDb() {
    if (isTauriRuntime()) {
      return invoke<RuntimeProfileInfo>('retry_open_persistent_db');
    }
    return {
      profile: null,
      sandbox: false,
      has_alert_overlay: false,
      app_version: '',
      db_degraded: false,
    };
  },

  async getStrategyState() {
    if (isTauriRuntime()) {
      return invoke<StrategyDashboardState>('get_strategy_state');
    }
    const st = await getOrInitLocalStrategyState();
    return structuredClone(st);
  },

  async saveStrategyConfig(config: StrategyConfig) {
    if (isTauriRuntime()) {
      return invoke<StrategyDashboardState>('save_strategy_config', { config });
    }
    const baseState = await getOrInitLocalStrategyState();
    if (baseState.config.mode !== config.mode && baseState.portfolio.open_positions.length > 0) {
      throw new Error('当前仍有未平仓位，切换执行模式前请先点击「紧急一键全平」平仓后再切换');
    }
    if (config.auto_enabled && baseState.portfolio.kill_switch_triggered) {
      throw new Error('模拟盘已触发熔断/Kill Switch，请先重置模拟盘解除熔断后再开启自动托管');
    }
    const clampNum = (v: number, min: number, max: number, fallback: number) =>
      Number.isFinite(v) ? Math.min(max, Math.max(min, v)) : fallback;
    const normalizedSymbols = config.symbols
      .map((s) => s.trim().toUpperCase())
      .filter(Boolean);
    const safeConfig: StrategyConfig = {
      ...structuredClone(config),
      dynamic_radar_enabled: config.dynamic_radar_enabled ?? true,
      symbols: normalizedSymbols.length > 0 ? normalizedSymbols : [...baseState.config.symbols],
      risk: {
        ...config.risk,
        risk_per_trade_pct: clampNum(config.risk.risk_per_trade_pct, 0.25, 5, 1),
        max_leverage: Math.round(clampNum(config.risk.max_leverage, 1, 20, 5)),
        daily_max_drawdown_pct: clampNum(config.risk.daily_max_drawdown_pct, 1, 25, 3),
        max_open_positions: Math.round(clampNum(config.risk.max_open_positions, 1, 5, 2)),
        initial_capital_usdt: clampNum(config.risk.initial_capital_usdt, 10, 10_000_000, 1000),
        max_portfolio_exposure_pct: clampNum(config.risk.max_portfolio_exposure_pct, 50, 1500, 500),
        max_same_side_positions: Math.round(clampNum(config.risk.max_same_side_positions, 1, 5, 2)),
      },
    };
    localStrategyState = {
      ...baseState,
      config: safeConfig,
      logs: prependLocalStrategyLog(baseState.logs, {
        timestamp_ms: Date.now(),
        level: 'INFO',
        symbol: 'SYSTEM',
        message: `[浏览器预览] 已更新策略配置 (${safeConfig.preset})`,
      }),
    };
    return structuredClone(localStrategyState);
  },

  async runStrategyBacktest(
    symbol: string,
    interval: string,
    preset: StrategyPreset,
    limit = 500,
    risk?: import('./types').StrategyRiskConfig,
    eventCatalyst?: import('./types').EventCatalystConfig,
    costMultiplier?: number,
    walkForward?: boolean,
  ) {
    if (isTauriRuntime()) {
      return invoke<import('./types').BacktestReport>('run_strategy_backtest', {
        symbol,
        interval,
        preset,
        limit,
        ...(risk ? { risk } : {}),
        ...(eventCatalyst ? { eventCatalyst } : {}),
        ...(costMultiplier !== undefined ? { costMultiplier } : {}),
        ...(walkForward !== undefined ? { walkForward } : {}),
      });
    }
    const { buildDemoBacktestReport } = await loadDemoFixtures();
    return buildDemoBacktestReport(
      symbol,
      interval,
      preset,
      limit,
      risk ?? localStrategyState?.config.risk,
      eventCatalyst ?? localStrategyState?.config.event_catalyst,
      costMultiplier,
      walkForward,
    );
  },

  async compareStrategyPresets(
    symbol: string,
    interval: string,
    limit = 500,
    risk?: import('./types').StrategyRiskConfig,
    eventCatalyst?: import('./types').EventCatalystConfig,
    costMultiplier?: number,
    walkForward?: boolean,
  ) {
    if (isTauriRuntime()) {
      return invoke<import('./types').BacktestReport[]>('compare_strategy_presets', {
        symbol,
        interval,
        limit,
        ...(risk ? { risk } : {}),
        ...(eventCatalyst ? { eventCatalyst } : {}),
        ...(costMultiplier !== undefined ? { costMultiplier } : {}),
        ...(walkForward !== undefined ? { walkForward } : {}),
      });
    }
    const { buildDemoBacktestReport } = await loadDemoFixtures();
    const presets: StrategyPreset[] = [
      'RegimeAdaptive',
      'TrendBreakout',
      'MeanReversion',
      'CompoundRollingExp',
      'EventDrivenAoying',
      'LiquiditySweepStructure',
    ];
    const effectiveRisk = risk ?? localStrategyState?.config.risk;
    const effectiveEvent = eventCatalyst ?? localStrategyState?.config.event_catalyst;
    return presets.map((p) =>
      buildDemoBacktestReport(symbol, interval, p, limit, effectiveRisk, effectiveEvent, costMultiplier, walkForward),
    );
  },

  async resetPaperPortfolio(initialCapitalUsdt: number) {
    const safeCap = Number.isFinite(initialCapitalUsdt)
      ? Math.min(10_000_000, Math.max(10, initialCapitalUsdt))
      : 1000;
    if (isTauriRuntime()) {
      return invoke<StrategyDashboardState>('reset_paper_portfolio', { initialCapitalUsdt: safeCap });
    }
    const baseState = await getOrInitLocalStrategyState();
    if (baseState.config.mode === 'BinanceTestnet' && baseState.config.auto_enabled) {
      throw new Error(
        '当前处于币安测试网 (Testnet) 自动托管运行中，禁止直接重置基准；请先点击「仅保存配置 / 停止托管」或「紧急一键全平」停机后再重置',
      );
    }
    if (baseState.portfolio.open_positions.length > 0) {
      const syms = baseState.portfolio.open_positions.map((p) => p.symbol).join('、');
      throw new Error(
        `当前仍有 ${baseState.portfolio.open_positions.length} 个未平仓位（${syms}），禁止直接重置；请先点击「紧急一键全平」平仓后再重置`,
      );
    }
    localStrategyState = {
      ...baseState,
      config: {
        ...baseState.config,
        risk: { ...baseState.config.risk, initial_capital_usdt: safeCap },
      },
      portfolio: {
        ...baseState.portfolio,
        initial_capital_usdt: safeCap,
        available_margin_usdt: safeCap,
        equity_usdt: safeCap,
        daily_anchor_equity_usdt: safeCap,
        circuit_breaker_reason: null,
        kill_switch_triggered: false,
        open_positions: [],
        closed_trades: [],
      },
      logs: prependLocalStrategyLog(baseState.logs, {
        timestamp_ms: Date.now(),
        level: 'INFO',
        symbol: 'SYSTEM',
        message: `[浏览器预览] 模拟盘本金已重置为 ${safeCap} USDT，熔断锁已解除`,
      }),
    };
    return structuredClone(localStrategyState);
  },

  async triggerStrategyKillSwitch() {
    if (isTauriRuntime()) {
      return invoke<StrategyDashboardState>('trigger_strategy_kill_switch');
    }
    const baseState = await getOrInitLocalStrategyState();
    localStrategyState = {
      ...baseState,
      config: { ...baseState.config, auto_enabled: false },
      portfolio: {
        ...baseState.portfolio,
        available_margin_usdt: baseState.portfolio.equity_usdt,
        kill_switch_triggered: true,
        open_positions: [],
      },
      logs: prependLocalStrategyLog(baseState.logs, {
        timestamp_ms: Date.now(),
        level: 'WARN',
        symbol: 'RISK',
        message: '[浏览器预览] 已触发 Kill Switch 紧急全平并暂停自动托管',
      }),
    };
    return structuredClone(localStrategyState);
  },

  async testTestnetConnection() {
    if (isTauriRuntime()) {
      return invoke<TestChannelResult>('test_testnet_connection');
    }
    return {
      ok: true,
      message: '[浏览器预览模式] Binance Futures Testnet 模拟连通正常 (5000.00 USDT)',
    };
  },

  async onStrategyStateUpdated(cb: (state: StrategyDashboardState) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<StrategyDashboardState>('strategy-state-updated', (ev) => {
        cb(ev.payload);
      });
      return unlisten;
    }
    return () => {};
  },

  async getMemeRadarState() {
    if (isTauriRuntime()) {
      return invoke<import('./types').MemeRadarDashboardState>('get_meme_radar_state');
    }
    const st = await getOrInitLocalMemeState();
    return structuredClone(st);
  },

  async saveMemeSniperConfig(config: import('./types').MemeSniperConfig) {
    if (isTauriRuntime()) {
      return invoke<import('./types').MemeRadarDashboardState>('save_meme_sniper_config', {
        config,
      });
    }
    const base = await getOrInitLocalMemeState();
    localMemeState = {
      ...base,
      config: structuredClone(config),
      last_error: null,
    };
    return structuredClone(localMemeState);
  },

  async scanGoldenDogsNow() {
    if (isTauriRuntime()) {
      return invoke<import('./types').MemeRadarDashboardState>('scan_golden_dogs_now');
    }
    const base = await getOrInitLocalMemeState();
    localMemeState = {
      ...base,
      last_scan_ms: Date.now(),
      last_error: null,
    };
    return structuredClone(localMemeState);
  },

  async paperSnipeGoldenDog(tokenAddress: string, chain?: string) {
    if (isTauriRuntime()) {
      return invoke<import('./types').MemeRadarDashboardState>('paper_snipe_golden_dog', {
        tokenAddress,
        chain: chain ?? null,
      });
    }
    const base = await getOrInitLocalMemeState();
    localMemeState = applyLocalMemePaperSnipe(base, tokenAddress, chain);
    return structuredClone(localMemeState);
  },

  async closePaperMemePosition(positionId: string) {
    if (isTauriRuntime()) {
      return invoke<import('./types').MemeRadarDashboardState>('close_paper_meme_position', {
        positionId,
      });
    }
    const base = await getOrInitLocalMemeState();
    localMemeState = applyLocalMemePaperClose(base, positionId);
    return structuredClone(localMemeState);
  },

  async resetPaperMemePortfolio(initialCapitalUsdt: number) {
    const safeCap = Number.isFinite(initialCapitalUsdt)
      ? Math.min(1_000_000, Math.max(20, initialCapitalUsdt))
      : 500;
    if (isTauriRuntime()) {
      return invoke<import('./types').MemeRadarDashboardState>('reset_paper_meme_portfolio', {
        initialCapitalUsdt: safeCap,
      });
    }
    const base = await getOrInitLocalMemeState();
    localMemeState = {
      ...base,
      last_error: null,
      config: { ...base.config, initial_capital_usdt: safeCap },
      portfolio: {
        initial_capital_usdt: safeCap,
        cash_usdt: safeCap,
        equity_usdt: safeCap,
        realized_pnl_usdt: 0,
        open_positions: [],
        closed_trades: [],
      },
    };
    return structuredClone(localMemeState);
  },

  async onMemeRadarUpdated(cb: (state: import('./types').MemeRadarDashboardState) => void) {
    if (isTauriRuntime()) {
      const unlisten = await listen<import('./types').MemeRadarDashboardState>(
        'meme-radar-updated',
        (ev) => {
          cb(ev.payload);
        },
      );
      return unlisten;
    }
    return () => {};
  },

  async openExternalUrl(url: string) {
    const validated = validateAllowedExternalUrl(url);
    if (!validated.ok) {
      throw new Error(validated.error);
    }
    if (isTauriRuntime()) {
      await invoke<void>('open_external_url', { url: validated.url });
    }
  },

  async getMobileMonitoringStatus(): Promise<MobileMonitoringStatus> {
    if (isTauriRuntime()) {
      return invoke<MobileMonitoringStatus>('get_mobile_monitoring_status');
    }
    return {
      supported: false,
      postNotificationsGranted: true,
      foregroundServiceActive: false,
      ignoringBatteryOptimizations: true,
      sdkInt: 0,
    };
  },

  async requestMobileNotificationPermission(): Promise<MobileMonitoringStatus> {
    if (isTauriRuntime()) {
      return invoke<MobileMonitoringStatus>('request_mobile_notification_permission');
    }
    return {
      supported: false,
      postNotificationsGranted: true,
      foregroundServiceActive: false,
      ignoringBatteryOptimizations: true,
      sdkInt: 0,
    };
  },

  async setMobileBackgroundService(enabled: boolean): Promise<MobileMonitoringStatus> {
    if (isTauriRuntime()) {
      return invoke<MobileMonitoringStatus>('set_mobile_background_service', { enabled });
    }
    localSettings = { ...localSettings, android_bg_keepalive_enabled: enabled };
    return {
      supported: false,
      postNotificationsGranted: true,
      foregroundServiceActive: false,
      ignoringBatteryOptimizations: true,
      sdkInt: 0,
    };
  },

  async openMobileBatteryOptimizationSettings(): Promise<MobileMonitoringStatus> {
    if (isTauriRuntime()) {
      return invoke<MobileMonitoringStatus>('open_mobile_battery_optimization_settings');
    }
    return {
      supported: false,
      postNotificationsGranted: true,
      foregroundServiceActive: false,
      ignoringBatteryOptimizations: true,
      sdkInt: 0,
    };
  },

  async openMobileNotificationSettings(): Promise<MobileMonitoringStatus> {
    if (isTauriRuntime()) {
      return invoke<MobileMonitoringStatus>('open_mobile_notification_settings');
    }
    return {
      supported: false,
      postNotificationsGranted: true,
      foregroundServiceActive: false,
      ignoringBatteryOptimizations: true,
      sdkInt: 0,
    };
  },

  async onMobileMonitoringStatus(cb: (status: MobileMonitoringStatus) => void) {
    if (isTauriRuntime()) {
      return listen<MobileMonitoringStatus>('mobile-monitoring-status', (ev) => {
        cb(ev.payload);
      });
    }
    return () => {};
  },

  async onAndroidNotificationStatus(
    cb: (status: import('./types').AndroidNotificationStatusEvent) => void,
  ) {
    if (isTauriRuntime()) {
      return listen<import('./types').AndroidNotificationStatusEvent>(
        'android-notification-status',
        (ev) => {
          cb(ev.payload);
        },
      );
    }
    return () => {};
  },

  async exportConfigBackup(options: BackupExportOptions): Promise<BackupExportResult> {
    if (isTauriRuntime()) {
      return invoke<BackupExportResult>('export_config_backup', { options });
    }
    const nowMs = Date.now();
    const summary = {
      has_settings: options.include_settings,
      has_anomaly_config: options.include_anomaly,
      watched_traders_count: 0,
      price_alert_rules_count: 0,
      watched_square_creators_count: 0,
      square_bookmarks_count: 0,
      has_strategy_state: options.include_strategy,
      has_meme_sniper_state: options.include_strategy,
      secrets_count: 0,
      has_academy_progress: Boolean(options.local_prefs.academy_completed_json),
      has_copy_sizer_prefs: Boolean(options.local_prefs.futures_copy_sizer_json),
    };
    const payloadJson = JSON.stringify({
      includes_secrets: false,
      settings: options.include_settings ? localSettings : null,
      local_prefs: options.local_prefs,
    });
    const payloadB64 = btoa(unescape(encodeURIComponent(payloadJson)));
    const content = JSON.stringify(
      {
        magic: 'BCM-BACKUP-V1',
        format_version: 1,
        app_version: '0.5.37',
        exported_at_ms: nowMs,
        encrypted: false,
        summary,
        payload_b64: payloadB64,
      },
      null,
      2,
    );
    return {
      filename: `bcm-terminal-backup-preview-${nowMs}.bcmbackup`,
      content,
      encrypted: false,
      summary,
    };
  },

  async previewConfigBackup(
    backupContent: string,
    passphrase?: string | null,
  ): Promise<BackupPreviewResult> {
    if (isTauriRuntime()) {
      return invoke<BackupPreviewResult>('preview_config_backup', {
        backupContent,
        passphrase: passphrase ?? null,
      });
    }
    const env = JSON.parse(backupContent) as {
      magic?: string;
      format_version?: number;
      app_version?: string;
      exported_at_ms?: number;
      encrypted?: boolean;
      summary?: BackupPreviewResult['summary'];
    };
    if (env.magic !== 'BCM-BACKUP-V1') {
      throw new Error('不是有效的 BCM Terminal 备份文件（魔数不匹配）');
    }
    return {
      format_version: env.format_version ?? 1,
      app_version: env.app_version ?? '0.5.37',
      exported_at_ms: env.exported_at_ms ?? Date.now(),
      encrypted: Boolean(env.encrypted),
      locked: Boolean(env.encrypted && !passphrase?.trim()),
      summary: env.summary ?? {
        has_settings: false,
        has_anomaly_config: false,
        watched_traders_count: 0,
        price_alert_rules_count: 0,
        watched_square_creators_count: 0,
        square_bookmarks_count: 0,
        has_strategy_state: false,
        has_meme_sniper_state: false,
        secrets_count: 0,
        has_academy_progress: false,
        has_copy_sizer_prefs: false,
      },
      secret_keys: [],
    };
  },

  async importConfigBackup(
    backupContent: string,
    passphrase: string | null | undefined,
    mode: BackupImportMode,
  ): Promise<BackupImportResult> {
    if (isTauriRuntime()) {
      return invoke<BackupImportResult>('import_config_backup', {
        backupContent,
        passphrase: passphrase ?? null,
        mode,
      });
    }
    const env = JSON.parse(backupContent) as {
      magic?: string;
      app_version?: string;
      encrypted?: boolean;
      summary?: BackupImportResult['summary'];
      payload_b64?: string;
    };
    if (env.magic !== 'BCM-BACKUP-V1' || !env.payload_b64) {
      throw new Error('不是有效的 BCM Terminal 备份文件');
    }
    if (env.encrypted) {
      throw new Error('口令加密备份请在桌面/Android 原生客户端内导入解密');
    }
    const payload = JSON.parse(decodeURIComponent(escape(atob(env.payload_b64)))) as {
      settings?: AppSettings | null;
      local_prefs?: BackupImportResult['local_prefs'];
    };
    if (payload.settings && mode === 'replace') {
      localSettings = { ...payload.settings };
    }
    return {
      mode,
      app_version: env.app_version ?? '0.5.37',
      summary: env.summary ?? {
        has_settings: Boolean(payload.settings),
        has_anomaly_config: false,
        watched_traders_count: 0,
        price_alert_rules_count: 0,
        watched_square_creators_count: 0,
        square_bookmarks_count: 0,
        has_strategy_state: false,
        has_meme_sniper_state: false,
        secrets_count: 0,
        has_academy_progress: Boolean(payload.local_prefs?.academy_completed_json),
        has_copy_sizer_prefs: Boolean(payload.local_prefs?.futures_copy_sizer_json),
      },
      imported_secrets_count: 0,
      local_prefs: payload.local_prefs ?? {
        academy_completed_json: null,
        futures_copy_sizer_json: null,
      },
      proxy_reset_to_direct: false,
    };
  },

  async exportDiagnosticReport(): Promise<DiagnosticReport> {
    if (isTauriRuntime()) {
      return invoke<DiagnosticReport>('export_diagnostic_report');
    }
    const nowMs = Date.now();
    return {
      filename: `bcm-terminal-diagnostics-preview-${nowMs}.md`,
      generated_at_ms: nowMs,
      app_version: '0.5.37',
      platform: 'browser-preview',
      runtime_profile: 'preview',
      db_degraded: false,
      worker_panic_count: 0,
      recent_logs_count: 0,
      markdown_text: '# BCM Terminal 脱敏诊断报告（浏览器预览模式）\n\n- 当前运行于浏览器预览沙盒，无本地 SQLite 与代理网络。',
    };
  },

  async exportTradeReview(
    kind: import('./types').TradeReviewExportKind,
    format: import('./types').TradeReviewExportFormat,
    backtestTrades?: import('./types').SimulatedTrade[],
  ): Promise<import('./types').TradeReviewExportResult> {
    if (isTauriRuntime()) {
      return invoke<import('./types').TradeReviewExportResult>('export_trade_review', {
        kind,
        format,
        ...(backtestTrades ? { backtestTrades } : {}),
      });
    }
    const stamp = Math.floor(Date.now() / 1000);
    const baseState = await getOrInitLocalStrategyState();
    const rows =
      kind === 'StrategyClosedTrades'
        ? baseState.portfolio.closed_trades
        : kind === 'BacktestTrades'
          ? (backtestTrades ?? [])
          : [];
    if (format === 'Json') {
      return {
        filename: `bcm-${kind.toLowerCase()}-${stamp}.json`,
        mime_type: 'application/json;charset=utf-8',
        content: JSON.stringify({ kind, record_count: rows.length, records: rows }, null, 2),
        record_count: rows.length,
      };
    }
    const sanitizeCsvCell = (raw: unknown): string => {
      const s = String(raw ?? '');
      const trimmed = s.trimStart();
      const first = trimmed.charAt(0);
      const isNegativeNumber =
        first === '-' && trimmed.length > 1 && Number.isFinite(Number(trimmed));
      const safe =
        trimmed.length > 0 &&
        !isNegativeNumber &&
        (first === '=' ||
          first === '+' ||
          first === '-' ||
          first === '@' ||
          first === '\t' ||
          first === '\r')
          ? `'${s}`
          : s;
      return `"${safe.replace(/"/g, '""')}"`;
    };
    const header = '\uFEFFid,symbol,side,pnl_usdt,pnl_pct,close_reason';
    const csvLines = [
      header,
      ...rows.map(
        (r) =>
          `${sanitizeCsvCell(r.id)},${sanitizeCsvCell(r.symbol)},${sanitizeCsvCell(r.side)},${r.pnl_usdt},${r.pnl_pct},${sanitizeCsvCell(r.close_reason || '')}`,
      ),
    ];
    return {
      filename: `bcm-${kind.toLowerCase()}-${stamp}.csv`,
      mime_type: 'text/csv;charset=utf-8',
      content: csvLines.join('\n'),
      record_count: rows.length,
    };
  },
};

export const defaultBridge: BcmBridge = createCoalescedBridge(rawDefaultBridge);

let localMemeState: import('./types').MemeRadarDashboardState | null = null;
let localMemeInitPromise: Promise<import('./types').MemeRadarDashboardState> | null = null;

function clampMemeTaxPct(raw: unknown): number {
  return typeof raw === 'number' && Number.isFinite(raw) ? Math.min(99, Math.max(0, raw)) : 0;
}

function computeMemePositionMarkValue(pos: {
  qty: number;
  current_price_usd: number;
  sell_tax_pct?: number;
}): number {
  const sellTaxPct = clampMemeTaxPct(pos.sell_tax_pct);
  const sellMult = Math.max(0, 1 - sellTaxPct / 100);
  const raw = pos.qty * pos.current_price_usd * sellMult;
  return Number.isFinite(raw) && raw > 0 ? raw : 0;
}

/** Browser preview fallback for Meme paper snipe aligned with Rust `onchain.rs` 99% tax clamp & equity conservation. */
export function applyLocalMemePaperSnipe(
  base: import('./types').MemeRadarDashboardState,
  tokenAddress: string,
  chain?: string,
): import('./types').MemeRadarDashboardState {
  const normAddr = (addr: string, c: string) =>
    c.trim().toLowerCase() === 'solana' ? addr.trim() : addr.trim().toLowerCase();
  const reqChain = chain?.trim().toLowerCase();
  const cand = base.candidates.find((c) => {
    const cChain = c.chain.trim().toLowerCase();
    if (reqChain && cChain !== reqChain) return false;
    return normAddr(c.token_address, cChain) === normAddr(tokenAddress, cChain);
  });
  if (!cand) {
    throw new Error('未在当前雷达列表中找到该代币');
  }
  if (!cand.audit.passed) {
    throw new Error(`${cand.symbol} 未通过链上安全审计，严禁模拟冲狗`);
  }
  if (base.portfolio.open_positions.length >= base.config.max_open_dogs) {
    throw new Error(`已达到最大同时持仓上限 (${base.config.max_open_dogs})`);
  }
  if (
    base.portfolio.open_positions.some(
      (p) =>
        p.chain.trim().toLowerCase() === cand.chain.trim().toLowerCase() &&
        normAddr(p.token_address, p.chain) === normAddr(cand.token_address, cand.chain),
    )
  ) {
    throw new Error(`${cand.symbol} 已在持仓中，跳过重复冲狗`);
  }
  if (!Number.isFinite(cand.price_usd) || cand.price_usd <= 0) {
    throw new Error('代币价格无效，无法开仓');
  }
  const spend = base.config.budget_per_snipe_usdt;
  const totalDebit = spend + 0.25;
  if (base.portfolio.cash_usdt < totalDebit) {
    throw new Error('模拟可用资金不足');
  }
  const buyTaxPct = clampMemeTaxPct(cand.audit.buy_tax_pct);
  const sellTaxPct = clampMemeTaxPct(cand.audit.sell_tax_pct);
  const fillPrice = cand.price_usd * 1.015;
  const qty = (spend * (1 - buyTaxPct / 100)) / fillPrice;
  const posMarkValue = computeMemePositionMarkValue({
    qty,
    current_price_usd: cand.price_usd,
    sell_tax_pct: sellTaxPct,
  });
  const pos: import('./types').PaperMemePosition = {
    id: `meme-${Date.now()}`,
    chain: cand.chain,
    token_address: cand.token_address,
    symbol: cand.symbol,
    name: cand.name,
    entry_price_usd: fillPrice,
    current_price_usd: cand.price_usd,
    qty,
    cost_usdt: totalDebit,
    realized_usdt: 0,
    doubled_principal_out: false,
    quad_take_profit_done: false,
    peak_price_usd: Math.max(fillPrice, cand.price_usd),
    stop_loss_price_usd: fillPrice * (1 - base.config.stop_loss_pct / 100),
    buy_tax_pct: buyTaxPct,
    sell_tax_pct: sellTaxPct,
    unrealized_pnl_usdt: posMarkValue - totalDebit,
    unrealized_pnl_pct: ((posMarkValue - totalDebit) / totalDebit) * 100,
    dex_url: normalizeAllowedExternalUrl(cand.dex_url) ?? '',
    opened_at_ms: Date.now(),
  };
  const nextPositions = [...base.portfolio.open_positions, pos];
  const nextCash = base.portfolio.cash_usdt - totalDebit;
  const openVal = nextPositions.reduce((sum, p) => sum + computeMemePositionMarkValue(p), 0);
  return {
    ...base,
    last_error: null,
    portfolio: {
      ...base.portfolio,
      cash_usdt: nextCash,
      equity_usdt: nextCash + openVal,
      open_positions: nextPositions,
    },
  };
}

/** Browser preview fallback for closing a Meme paper position aligned with Rust `onchain.rs`. */
export function applyLocalMemePaperClose(
  base: import('./types').MemeRadarDashboardState,
  positionId: string,
): import('./types').MemeRadarDashboardState {
  const pos = base.portfolio.open_positions.find((p) => p.id === positionId);
  if (!pos) {
    throw new Error('未找到对应模拟持仓');
  }
  const sellTaxMult = Math.max(0, 1 - clampMemeTaxPct(pos.sell_tax_pct) / 100);
  const netProceeds = Math.max(0, pos.qty * pos.current_price_usd * sellTaxMult * 0.985 - 0.25);
  const totalOut = pos.realized_usdt + netProceeds;
  const pnl = totalOut - pos.cost_usdt;
  const closed: import('./types').ClosedMemeTrade = {
    id: pos.id,
    chain: pos.chain,
    symbol: pos.symbol,
    entry_price_usd: pos.entry_price_usd,
    exit_price_usd: pos.current_price_usd,
    cost_usdt: pos.cost_usdt,
    pnl_usdt: pnl,
    pnl_pct: pos.cost_usdt > 0 ? (pnl / pos.cost_usdt) * 100 : 0,
    close_reason: '手动模拟卖出',
    opened_at_ms: pos.opened_at_ms,
    closed_at_ms: Date.now(),
  };
  const nextOpen = base.portfolio.open_positions.filter((p) => p.id !== positionId);
  const nextCash = base.portfolio.cash_usdt + netProceeds;
  const openVal = nextOpen.reduce((sum, p) => sum + computeMemePositionMarkValue(p), 0);
  return {
    ...base,
    last_error: null,
    portfolio: {
      ...base.portfolio,
      cash_usdt: nextCash,
      equity_usdt: nextCash + openVal,
      realized_pnl_usdt: base.portfolio.realized_pnl_usdt + pnl,
      open_positions: nextOpen,
      closed_trades: [closed, ...base.portfolio.closed_trades],
    },
  };
}

async function getOrInitLocalMemeState(): Promise<import('./types').MemeRadarDashboardState> {
  if (localMemeState) {
    return localMemeState;
  }
  if (!localMemeInitPromise) {
    localMemeInitPromise = loadDemoFixtures()
      .then(({ buildDemoMemeRadarState }) => {
        if (!localMemeState) {
          localMemeState = buildDemoMemeRadarState();
        }
        return localMemeState;
      })
      .finally(() => {
        localMemeInitPromise = null;
      });
  }
  return localMemeInitPromise;
}

let localStrategyState: StrategyDashboardState | null = null;
let localStrategyInitPromise: Promise<StrategyDashboardState> | null = null;

async function getOrInitLocalStrategyState(): Promise<StrategyDashboardState> {
  if (localStrategyState) {
    return localStrategyState;
  }
  if (!localStrategyInitPromise) {
    localStrategyInitPromise = loadDemoFixtures()
      .then(({ buildDemoStrategyState }) => {
        if (!localStrategyState) {
          localStrategyState = buildDemoStrategyState();
        }
        return localStrategyState;
      })
      .finally(() => {
        localStrategyInitPromise = null;
      });
  }
  return localStrategyInitPromise;
}
