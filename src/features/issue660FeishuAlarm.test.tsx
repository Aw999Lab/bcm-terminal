import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { AppSettings, BcmBridge, FeishuAlarmStatus, SecretStatus } from '../bridge/types';
import { App } from '../App';
import { AlertOverlayApp } from '../windows/alert-overlay/AlertOverlayApp';
import { NotificationAndNetDrawer } from './settings/NotificationAndNetDrawer';

function makeSettings(overrides: Partial<AppSettings> = {}): AppSettings {
  return {
    theme: 'Dark',
    proxy_mode: { kind: 'direct_first_auto' },
    phone_cooldown_secs: 300,
    tts_enabled: true,
    popup_enabled: false,
    feishu_enabled: true,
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
    ...overrides,
  };
}

function makeSecretStatus(hasFeishu = true): SecretStatus {
  return {
    has_feishu_webhook: hasFeishu,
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
    feishu_webhook_masked: hasFeishu ? 'http****test' : '<empty>',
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
    secret_storage_backend: 'test-backend',
  };
}

function makeBaseBridge(overrides: Partial<BcmBridge> = {}): BcmBridge {
  return {
    getSettings: vi.fn().mockResolvedValue(makeSettings()),
    saveSettings: vi.fn().mockResolvedValue(undefined),
    saveSecret: vi.fn().mockResolvedValue(undefined),
    saveSecretsBatch: vi.fn().mockResolvedValue(undefined),
    getSecretStatus: vi.fn().mockResolvedValue(makeSecretStatus(true)),
    testChannel: vi.fn().mockResolvedValue({ ok: true, message: 'ok' }),
    probeEndpoints: vi.fn().mockResolvedValue([]),
    getEndpointHealth: vi.fn().mockResolvedValue([]),
    listAlerts: vi.fn().mockResolvedValue([]),
    triggerDemoAlert: vi.fn().mockResolvedValue({ delivered: [], skipped_cooldown: [], errors: [] }),
    dismissOverlay: vi.fn().mockResolvedValue(undefined),
    getInitialTicks: vi.fn().mockResolvedValue([]),
    onTickerBatch: vi.fn().mockResolvedValue(() => {}),
    onAlertEvent: vi.fn().mockResolvedValue(() => {}),
    onAlertToastSilentUpdate: vi.fn().mockResolvedValue(() => {}),
    queryCopyLobby: vi.fn().mockResolvedValue({ total: 0, page: 1, page_size: 20, items: [] }),
    getCachedCopyLobby: vi.fn().mockResolvedValue(null),
    getTraderSnapshot: vi.fn().mockResolvedValue(null),
    getCachedTraderSnapshots: vi.fn().mockResolvedValue([]),
    listWatchedTraders: vi.fn().mockResolvedValue([]),
    upsertWatchedTrader: vi.fn().mockResolvedValue([]),
    removeWatchedTrader: vi.fn().mockResolvedValue([]),
    onTraderSnapshotUpdated: vi.fn().mockResolvedValue(() => {}),
    getDerivativesOverview: vi.fn().mockResolvedValue(null),
    listElfAnomalies: vi.fn().mockResolvedValue([]),
    getAnomalyRuleConfig: vi.fn().mockResolvedValue({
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
    }),
    saveAnomalyRuleConfig: vi.fn().mockImplementation(async (c) => c),
    listPriceAlertRules: vi.fn().mockResolvedValue([]),
    upsertPriceAlertRule: vi.fn().mockResolvedValue([]),
    deletePriceAlertRule: vi.fn().mockResolvedValue([]),
    onElfAnomalyEvent: vi.fn().mockResolvedValue(() => {}),
    onLiquidationTick: vi.fn().mockResolvedValue(() => {}),
    onDerivativesOverviewUpdated: vi.fn().mockResolvedValue(() => {}),
    getFuturesMarketSnapshot: vi.fn().mockResolvedValue({
      symbol: 'BTCUSDT',
      interval: '15m',
      klines: [],
      orderbook: { symbol: 'BTCUSDT', asks: [], bids: [], updated_at_ms: 0 },
      recent_trades: [],
      mark_price: 95000,
      index_price: 95000,
      funding_rate: 0.0001,
      next_funding_time_ms: 0,
      fetched_at_ms: 0,
    }),
    subscribeFuturesMarket: vi.fn().mockResolvedValue(undefined),
    onFuturesKlineUpdate: vi.fn().mockResolvedValue(() => {}),
    onFuturesDepthUpdate: vi.fn().mockResolvedValue(() => {}),
    onFuturesTradeTick: vi.fn().mockResolvedValue(() => {}),
    onFuturesMarkPriceUpdate: vi.fn().mockResolvedValue(() => {}),
    querySquareFeed: vi.fn().mockResolvedValue({ items: [], total: 0, has_more: false, next_cursor: null }),
    getSquareComments: vi.fn().mockResolvedValue({ items: [], total: 0, has_more: false }),
    fetchTrustedMediaImage: vi.fn().mockResolvedValue(''),
    listWatchedSquareCreators: vi.fn().mockResolvedValue([]),
    upsertWatchedSquareCreator: vi.fn().mockResolvedValue([]),
    removeWatchedSquareCreator: vi.fn().mockResolvedValue([]),
    listSquareBookmarks: vi.fn().mockResolvedValue([]),
    toggleSquareBookmark: vi.fn().mockResolvedValue([]),
    listCachedSquarePosts: vi.fn().mockResolvedValue([]),
    onSquareNewPost: vi.fn().mockResolvedValue(() => {}),
    getPersonalAccountSnapshot: vi.fn().mockResolvedValue(null),
    comparePersonalWithTrader: vi.fn().mockResolvedValue(null),
    getStrategyState: vi.fn().mockResolvedValue(null),
    saveStrategyConfig: vi.fn().mockResolvedValue(null),
    runStrategyBacktest: vi.fn().mockResolvedValue(null),
    compareStrategyPresets: vi.fn().mockResolvedValue([]),
    resetPaperPortfolio: vi.fn().mockResolvedValue(null),
    triggerStrategyKillSwitch: vi.fn().mockResolvedValue(null),
    testTestnetConnection: vi.fn().mockResolvedValue({ ok: true, message: 'ok' }),
    onStrategyStateUpdated: vi.fn().mockResolvedValue(() => {}),
    onMemeRadarUpdated: vi.fn().mockResolvedValue(() => {}),
    getMemeRadarState: vi.fn().mockResolvedValue(null),
    saveMemeSniperConfig: vi.fn().mockResolvedValue(null),
    scanGoldenDogsNow: vi.fn().mockResolvedValue(null),
    paperSnipeGoldenDog: vi.fn().mockResolvedValue(null),
    closePaperMemePosition: vi.fn().mockResolvedValue(null),
    resetPaperMemePortfolio: vi.fn().mockResolvedValue(null),
    getRuntimeProfile: vi.fn().mockResolvedValue({
      profile: null,
      sandbox: false,
      app_version: '0.5.37',
      startup_warnings: [],
      db_degraded: false,
      db_error_summary: null,
      settings_persistence_locked: false,
      custom_proxy_secret_locked: false,
      anomaly_cfg_persistence_locked: false,
      strategy_persistence_locked: false,
      meme_persistence_locked: false,
      newer_schema_locked: false,
      has_alert_overlay: true,
    }),
    checkAppUpdate: vi.fn().mockResolvedValue({
      current_version: '0.5.37',
      latest_version: '0.5.37',
      update_available: false,
      release_notes_zh: '',
      release_url: '',
      published_at: null,
      using_system_updater: false,
    }),
    installAppUpdate: vi.fn().mockResolvedValue(false),
    onAppUpdateProgress: vi.fn().mockResolvedValue(() => {}),
    openExternalUrl: vi.fn().mockResolvedValue(undefined),
    getFeishuAlarmStatus: vi.fn().mockResolvedValue({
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
    }),
    stopFeishuAlarm: vi.fn().mockResolvedValue({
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
    }),
    testFeishuAlarm: vi.fn().mockResolvedValue({
      active: true,
      alarm_id: 'alarm-demo-1',
      title: '演示闹钟',
      summary: '演示内容',
      symbol: 'BTCUSDT',
      ring_count: 1,
      interval_secs: 15,
      merged_count: 1,
      started_at_ms: 1_000,
      last_sent_at_ms: 1_000,
      last_error: null,
    }),
    onFeishuAlarmState: vi.fn().mockResolvedValue(() => {}),
    ...overrides,
  };
}

describe('Issue #660 Feishu continuous alarm settings, top banner, and overlay stop controls', () => {
  beforeEach(() => {
    window.localStorage.clear();
  });

  it('persists Feishu continuous alarm toggle and clamped interval (5-300s) and resets defaults in NotificationAndNetDrawer', async () => {
    const user = userEvent.setup();
    let currentSettings = makeSettings();
    const saveSettings = vi.fn().mockImplementation(async (next: AppSettings) => {
      currentSettings = next;
    });
    const bridge = makeBaseBridge({
      saveSettings,
    });
    const onSaveSettings = vi.fn().mockImplementation(async (next: AppSettings) => {
      await saveSettings(next);
    });

    const { rerender } = render(
      <NotificationAndNetDrawer
        open
        initialTab="notify"
        onClose={() => {}}
        settings={currentSettings}
        onSaveSettings={onSaveSettings}
        bridge={bridge}
        initialSecretStatus={makeSecretStatus(true)}
      />,
    );

    const alarmToggle = screen.getByRole('checkbox', { name: /飞书持续连响闹钟/ }) as HTMLInputElement;
    expect(alarmToggle.checked).toBe(false);
    await user.click(alarmToggle);

    await waitFor(() => {
      expect(onSaveSettings).toHaveBeenCalledWith(
        expect.objectContaining({ feishu_continuous_alarm_enabled: true }),
      );
    });

    rerender(
      <NotificationAndNetDrawer
        open
        initialTab="notify"
        onClose={() => {}}
        settings={currentSettings}
        onSaveSettings={onSaveSettings}
        bridge={bridge}
        initialSecretStatus={makeSecretStatus(true)}
      />,
    );

    const intervalInput = screen.getByLabelText('飞书连响间隔秒数') as HTMLInputElement;
    expect(intervalInput.value).toBe('15');
    fireEvent.change(intervalInput, { target: { value: '2' } });
    fireEvent.blur(intervalInput);

    await waitFor(() => {
      expect(intervalInput.value).toBe('5');
      expect(onSaveSettings).toHaveBeenCalledWith(
        expect.objectContaining({ feishu_alarm_interval_secs: 5 }),
      );
    });

    await user.click(screen.getByRole('button', { name: '测试飞书连响闹钟' }));
    await waitFor(() => expect(bridge.testFeishuAlarm).toHaveBeenCalledTimes(1));

    await user.click(screen.getByRole('button', { name: '恢复默认防骚扰参数' }));
    await waitFor(() => {
      expect(onSaveSettings).toHaveBeenLastCalledWith(
        expect.objectContaining({
          feishu_continuous_alarm_enabled: false,
          feishu_alarm_interval_secs: 15,
        }),
      );
    });
  }, 15000);

  it('renders main window top alarm banner when active and stops alarm on click', async () => {
    const user = userEvent.setup();
    let alarmCb: ((st: FeishuAlarmStatus) => void) | undefined;
    const stopFeishuAlarm = vi.fn().mockResolvedValue({
      active: false,
      alarm_id: 'a-1',
      title: '',
      summary: '',
      symbol: null,
      ring_count: 2,
      interval_secs: 15,
      merged_count: 1,
      started_at_ms: 1000,
      last_sent_at_ms: 16000,
      last_error: null,
    });
    const bridge = makeBaseBridge({
      stopFeishuAlarm,
      onFeishuAlarmState: vi.fn().mockImplementation(async (cb) => {
        alarmCb = cb;
        return () => {};
      }),
    });

    render(<App bridge={bridge} />);
    await waitFor(() => expect(alarmCb).toBeDefined());
    expect(screen.queryByTestId('feishu-alarm-banner')).toBeNull();

    await act(async () => {
      alarmCb!({
        active: true,
        alarm_id: 'a-1',
        title: '[鎏渊] NVDAUSDT 1m 急速拉升 +3.20%',
        summary: '关联带单员持仓：鎏渊(多 100.0000 · 浮盈 +360.00U/+25.0%)',
        symbol: 'NVDAUSDT',
        ring_count: 2,
        interval_secs: 15,
        merged_count: 1,
        started_at_ms: 1000,
        last_sent_at_ms: 16000,
        last_error: null,
      });
    });

    const banner = await screen.findByTestId('feishu-alarm-banner');
    expect(banner).toHaveTextContent('第 2 次');
    expect(banner).toHaveTextContent('NVDAUSDT');

    await user.click(screen.getByTestId('top-banner-stop-alarm-btn'));
    await waitFor(() => expect(stopFeishuAlarm).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(screen.queryByTestId('feishu-alarm-banner')).toBeNull());
  }, 15000);

  it('renders stop alarm button in AlertOverlayApp when alarm is active and stops on click', async () => {
    const user = userEvent.setup();
    const stopFeishuAlarm = vi.fn().mockResolvedValue({
      active: false,
      alarm_id: 'a-ov',
      title: '',
      summary: '',
      symbol: null,
      ring_count: 1,
      interval_secs: 15,
      merged_count: 1,
      started_at_ms: 1000,
      last_sent_at_ms: 1000,
      last_error: null,
    });
    const bridge = makeBaseBridge({
      getOverlayTheme: vi.fn().mockResolvedValue('Dark'),
      getOverlayPendingAlerts: vi.fn().mockResolvedValue([]),
      getFeishuAlarmStatus: vi.fn().mockResolvedValue({
        active: true,
        alarm_id: 'a-ov',
        title: '[鎏渊] BTCUSDT 平多反手开空 3.0000',
        summary: '原多单 2.0000 已平仓',
        symbol: 'BTCUSDT',
        ring_count: 3,
        interval_secs: 15,
        merged_count: 1,
        started_at_ms: 1000,
        last_sent_at_ms: 31000,
        last_error: null,
      }),
      stopFeishuAlarm,
    });

    render(<AlertOverlayApp bridge={bridge} />);
    const stopBtn = await screen.findByTestId('overlay-stop-alarm-btn');
    expect(screen.getByTestId('signal-toast-title')).toHaveTextContent('平多反手开空');
    await user.click(stopBtn);
    await waitFor(() => expect(stopFeishuAlarm).toHaveBeenCalledTimes(1));
  }, 15000);
});
