import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { defaultBridge } from '../bridge/client';
import type {
  AnomalyRuleConfig,
  AppSettings,
  BcmBridge,
  DerivativesOverview,
  PositionComparisonReport,
  SecretStatus,
  SquarePost,
} from '../bridge/types';
import { createAnomalyStore } from '../stores/anomalyStore';
import { AnomalyRadarView } from './anomaly-radar/AnomalyRadarView';
import { PersonalComparePanel } from './futures/PersonalComparePanel';
import { NotificationAndNetDrawer } from './settings/NotificationAndNetDrawer';
import { SquareView } from './square/SquareView';

const BASE_SETTINGS: AppSettings = {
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
};

const EMPTY_SECRETS: SecretStatus = {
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
  feishu_webhook_masked: '未配置',
  pushplus_token_masked: '未配置',
  wxpusher_app_token_masked: '未配置',
  wxpusher_uid_masked: '未配置',
  miaotixing_id_masked: '未配置',
  ntfy_topic_url_masked: '未配置',
  coinglass_api_key_masked: '未配置',
  binance_readonly_api_key_masked: '未配置',
  binance_readonly_api_secret_masked: '未配置',
  binance_testnet_api_key_masked: '未配置',
  binance_testnet_api_secret_masked: '未配置',
  ai_filter_api_key_masked: '未配置',
  secret_storage_backend: '测试加密库',
};

function makeAppBridge(overrides: Partial<BcmBridge> = {}): BcmBridge {
  return {
    ...defaultBridge,
    getSettings: vi.fn().mockResolvedValue(BASE_SETTINGS),
    saveSettings: vi.fn().mockResolvedValue(undefined),
    getSecretStatus: vi.fn().mockResolvedValue(EMPTY_SECRETS),
    saveSecret: vi.fn().mockResolvedValue(undefined),
    testChannel: vi.fn().mockResolvedValue({ ok: true, message: '通道测试已发送' }),
    testCoinGlassApiKey: vi.fn().mockResolvedValue({
      ok: true,
      message: 'CoinGlass 接口连通正常，已获取 120 个币种的 1 小时全网爆仓数据',
    }),
    probeEndpoints: vi.fn().mockResolvedValue([
      { base_url: 'https://fapi.binance.com', latency_ms: 18, healthy: true, via_proxy: false, last_error: null },
      { base_url: 'https://www.binance.com', latency_ms: 24, healthy: true, via_proxy: false, last_error: null },
    ]),
    getEndpointHealth: vi.fn().mockResolvedValue([
      { base_url: 'https://fapi.binance.com', latency_ms: 18, healthy: true, via_proxy: false, last_error: null },
      { base_url: 'https://www.binance.com', latency_ms: 24, healthy: true, via_proxy: false, last_error: null },
    ]),
    listAlerts: vi.fn().mockResolvedValue([]),
    listWatchedTraders: vi.fn().mockResolvedValue([]),
    getCachedTraderSnapshots: vi.fn().mockResolvedValue([]),
    listPriceAlertRules: vi.fn().mockResolvedValue([]),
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
    listWatchedSquareCreators: vi.fn().mockResolvedValue([]),
    listSquareBookmarks: vi.fn().mockResolvedValue([]),
    listCachedSquarePosts: vi.fn().mockResolvedValue([]),
    getFuturesMarketSnapshot: vi.fn().mockResolvedValue({
      symbol: 'BTCUSDT',
      interval: '15m',
      last_price: 96_000,
      mark_price: 96_010,
      index_price: 95_995,
      funding_rate_pct: 0.01,
      funding_interval_hours: 8,
      next_funding_time_ms: Date.now() + 3600_000,
      price_change_pct: 1.5,
      high_24h: 97_000,
      low_24h: 94_000,
      volume_24h: 10_000,
      quote_volume_24h: 960_000_000,
      klines: [],
      depth: { symbol: 'BTCUSDT', bids: [], asks: [], updated_at_ms: Date.now() },
      recent_trades: [],
      spec: {
        symbol: 'BTCUSDT',
        price_precision: 1,
        quantity_precision: 3,
        tick_size: 0.1,
        step_size: 0.001,
        min_qty: 0.001,
        min_notional: 5,
      },
      fetched_at_ms: Date.now(),
    }),
    getDerivativesOverview: vi.fn().mockResolvedValue({
      symbol: 'BTCUSDT',
      period: '5m',
      mark_price: 96_000,
      index_price: 95_995,
      funding_rate_pct: 0.01,
      funding_interval_hours: 8,
      annualized_pct: 10.95,
      next_funding_time_ms: Date.now() + 3600_000,
      current_oi_usdt: 20_000_000_000,
      oi_change_5m_pct: 0.2,
      oi_change_1h_pct: 1.1,
      top_trader_long_pct: 55,
      top_trader_short_pct: 45,
      top_trader_ls_ratio: 1.22,
      taker_buy_pct: 52,
      taker_sell_pct: 48,
      taker_bs_ratio: 1.08,
      liq_long_1h_usdt: 100_000,
      liq_short_1h_usdt: 80_000,
      oi_series: [],
      top_ls_series: [],
      taker_vol_series: [],
      liquidation_bands: [],
      funding_top_positive: [],
      funding_top_negative: [],
      recent_liquidations: [],
      coinglass_api_enhanced: false,
      fetched_at_ms: Date.now(),
    }),
    queryCopyLobby: vi.fn().mockResolvedValue({
      list: [],
      total: 0,
      page_number: 1,
      page_size: 20,
      used_endpoint: 'https://www.binance.com',
    }),
    querySquareFeed: vi.fn().mockResolvedValue({
      posts: [],
      has_more: false,
      used_endpoint: 'https://www.binance.com',
    }),
    onTickerBatch: vi.fn().mockResolvedValue(() => {}),
    onAlertEvent: vi.fn().mockResolvedValue(() => {}),
    onAlertToastSilentUpdate: vi.fn().mockResolvedValue(() => {}),
    onTraderSnapshotUpdated: vi.fn().mockResolvedValue(() => {}),
    onElfAnomalyEvent: vi.fn().mockResolvedValue(() => {}),
    onLiquidationTick: vi.fn().mockResolvedValue(() => {}),
    onDerivativesOverviewUpdated: vi.fn().mockResolvedValue(() => {}),
    onFuturesKlineUpdate: vi.fn().mockResolvedValue(() => {}),
    onFuturesDepthUpdate: vi.fn().mockResolvedValue(() => {}),
    onFuturesTradeTick: vi.fn().mockResolvedValue(() => {}),
    onFuturesMarkPriceUpdate: vi.fn().mockResolvedValue(() => {}),
    onSquareNewPost: vi.fn().mockResolvedValue(() => {}),
    onAppUpdateProgress: vi.fn().mockResolvedValue(() => {}),
    checkAppUpdate: vi.fn().mockResolvedValue({
      supported: false,
      update_available: false,
      current_version: '0.5.29',
      latest_version: null,
      release_notes: null,
      published_at: null,
      release_url: 'https://github.com/Aw999Lab/bcm-terminal/releases/latest',
    }),
    getRuntimeProfile: vi.fn().mockResolvedValue({
      profile: null,
      sandbox: false,
      has_alert_overlay: false,
      app_version: '0.5.29',
      db_degraded: false,
    }),
    ...overrides,
  };
}

describe('Issues #447 & #478 regression guards', () => {
  it('aligns PersonalComparePanel diff color with status, renders MarginUnavailable, isolated/liqPrice, and extreme low-margin leverage risk (#478)', () => {
    const report: PositionComparisonReport = {
      trader_portfolio_id: '5108371059752839168',
      trader_nickname: '鎏渊',
      copy_ratio: 1,
      personal_margin_balance_usdt: 0.005,
      trader_margin_balance_usdt: 100_000,
      personal_effective_leverage: null,
      trader_effective_leverage: 3.5,
      matched_count: 1,
      warning_count: 1,
      computed_at_ms: Date.now(),
      rows: [
        {
          symbol: 'BTCUSDT',
          side: 'Long',
          status: 'Matched',
          trader_qty: 1,
          trader_notional_usdt: 100_000,
          trader_weight_pct: 100,
          trader_entry_price: 95_000,
          personal_qty: 0.1,
          personal_notional_usdt: 10_000,
          personal_weight_pct: 110,
          personal_entry_price: 95_100,
          weight_diff_pct: 10.0,
          entry_slippage_pct: 0.1,
          summary: '仓位占比与带单员等比目标基本对齐',
          personal_isolated: true,
          personal_liquidation_price: 88_500,
        },
        {
          symbol: 'ETHUSDT',
          side: 'Long',
          status: 'MissingCopy',
          trader_qty: 1,
          trader_notional_usdt: 2_000,
          trader_weight_pct: 2,
          trader_entry_price: 3_000,
          personal_qty: 0,
          personal_notional_usdt: 0,
          personal_weight_pct: 0,
          personal_entry_price: null,
          weight_diff_pct: -2.0,
          entry_slippage_pct: null,
          summary: '漏跟缺口',
        },
        {
          symbol: 'SOLUSDT',
          side: 'Short',
          status: 'MarginUnavailable',
          trader_qty: 10,
          trader_notional_usdt: 2_000,
          trader_weight_pct: 0,
          trader_entry_price: 200,
          personal_qty: 5,
          personal_notional_usdt: 1_000,
          personal_weight_pct: 0,
          personal_entry_price: 200,
          weight_diff_pct: 0,
          entry_slippage_pct: 0,
          summary: '带单员保证金余额不足或已穿仓，无法核对等比目标占比',
          personal_isolated: false,
        },
      ],
    };

    render(
      <PersonalComparePanel
        personalReadonlyApiEnabled={true}
        comparisonReport={report}
        compareError={null}
        comparingPersonal={false}
        hasTargetComparePid={true}
        activeBenchNickname="鎏渊"
        copyRatio={1}
        onRunPersonalComparison={vi.fn()}
        onChangeSymbol={vi.fn()}
        onOpenDrawer={vi.fn()}
      />,
    );

    // 1. Matched row with +10.0% (within 15% relative tolerance) must be green var(--color-Buy), NOT red var(--color-Sell)
    const matchedDiff = screen.getByText('+10.0%');
    expect(matchedDiff).toHaveStyle({ color: 'var(--color-Buy)' });

    // 2. MissingCopy row with -2.0% must NEVER be green var(--color-Buy)
    const missingDiff = screen.getByText('-2.0%');
    expect(missingDiff).not.toHaveStyle({ color: 'var(--color-Buy)' });

    // 3. MarginUnavailable renders neutral/amber badge, NOT 超配重仓
    expect(screen.getByText('净值待核对')).toBeInTheDocument();
    expect(screen.queryByText('超配重仓')).not.toBeInTheDocument();

    // 4. isolated & liquidation_price rendered
    expect(screen.getByText(/逐仓.*88,500/)).toBeInTheDocument();
    expect(screen.getByText(/全仓/)).toBeInTheDocument();

    // 5. Extreme low-margin with active personal positions shows high-risk warning instead of '--'
    expect(screen.getByText(/极高风险/)).toBeInTheDocument();
  });

  it('auto-enables channel switch on save, syncs sound checkbox/preview disablement, adds CoinGlass test & /fapi/v2/* scope notice (#447, #478)', async () => {
    const user = userEvent.setup();
    const onSaveSettings = vi.fn().mockResolvedValue(undefined);
    const saveSecret = vi.fn().mockResolvedValue(undefined);
    const testCoinGlassApiKey = vi.fn().mockResolvedValue({
      ok: true,
      message: 'CoinGlass 接口连通正常，已获取 120 个币种的 1 小时全网爆仓数据',
    });
    let currentSecrets: SecretStatus = { ...EMPTY_SECRETS };
    const bridge = makeAppBridge({
      saveSecret: vi.fn().mockImplementation(async (k: string, v: string) => {
        await saveSecret(k, v);
        if (k === 'feishu_webhook' && v) {
          currentSecrets = { ...currentSecrets, has_feishu_webhook: true, feishu_webhook_masked: 'https://****hook' };
        }
        if (k === 'coinglass_api_key' && v) {
          currentSecrets = { ...currentSecrets, has_coinglass_api_key: true, coinglass_api_key_masked: 'cg_****99' };
        }
      }),
      getSecretStatus: vi.fn().mockImplementation(async () => currentSecrets),
      testCoinGlassApiKey,
    });

    const { rerender } = render(
      <NotificationAndNetDrawer
        open={true}
        initialTab="notify"
        onClose={vi.fn()}
        settings={BASE_SETTINGS}
        settingsReady={true}
        onSaveSettings={onSaveSettings}
        bridge={bridge}
      />,
    );

    // 1) Saving Feishu webhook auto-enables feishu_enabled
    await user.type(screen.getByLabelText('飞书 Webhook 地址'), 'https://open.feishu.cn/open-apis/bot/v2/hook/abc123');
    await user.click(screen.getByRole('button', { name: '保存飞书配置' }));
    await waitFor(() => {
      expect(onSaveSettings).toHaveBeenCalledWith(expect.objectContaining({ feishu_enabled: true }));
    });

    // 2) Voice test button hint does not contradict disabled state
    expect(screen.queryByText(/开启开关后即可拨打测试电话/)).not.toBeInTheDocument();

    // 3) Sound checkbox aria-label aligns with 声音与语音播报 and disables preview when off
    const soundCheckbox = screen.getByRole('checkbox', { name: /声音与语音播报/ });
    expect(soundCheckbox).toBeChecked();
    await user.click(soundCheckbox);
    rerender(
      <NotificationAndNetDrawer
        open={true}
        initialTab="notify"
        onClose={vi.fn()}
        settings={{ ...BASE_SETTINGS, tts_enabled: false }}
        settingsReady={true}
        onSaveSettings={onSaveSettings}
        bridge={bridge}
      />,
    );
    expect(screen.getByLabelText('声音提醒模式')).toBeDisabled();
    expect(screen.getByRole('button', { name: '试听声音' })).toBeDisabled();

    // 4) CoinGlass API Key test button
    const cgTestBtn = screen.getByRole('button', { name: '测试 CoinGlass 连通' });
    expect(cgTestBtn).toBeDisabled();
    await user.type(screen.getByLabelText('CoinGlass API Key'), 'cg_test_secret_1234');
    await user.click(screen.getByRole('button', { name: '保存 CoinGlass 密钥' }));
    await waitFor(() => {
      expect(cgTestBtn).toBeEnabled();
    });
    await user.click(cgTestBtn);
    expect(testCoinGlassApiKey).toHaveBeenCalled();
    expect(await screen.findByText(/CoinGlass 接口连通正常/)).toBeInTheDocument();

    // 5) Read-only API tab removes raw GET jargon and clarifies main futures account vs copy sub-account
    await user.click(screen.getByRole('tab', { name: '只读 API 对照' }));
    expect(screen.queryByText(/只读 GET 查询接口/)).not.toBeInTheDocument();
    expect(screen.getByText(/主 U 本位合约账户.*不包含币安官方跟单子账户/)).toBeInTheDocument();
  }, 15000);

  it('warns on !popupEnabled in AnomalyRadarView & SquareView with one-click enable and provides threshold HelpTips + reset (#447)', async () => {
    const user = userEvent.setup();
    const onEnablePopup = vi.fn().mockResolvedValue(undefined);
    const saveAnomalyRuleConfig = vi.fn().mockImplementation(async (c: AnomalyRuleConfig) => c);
    const onRefreshConfig = vi.fn();

    const overview: DerivativesOverview = {
      symbol: 'BTCUSDT',
      period: '5m',
      mark_price: 96_000,
      index_price: 95_990,
      funding_rate_pct: 0.01,
      funding_interval_hours: 8,
      annualized_pct: 10.95,
      next_funding_time_ms: Date.now() + 3600_000,
      current_oi_usdt: 20_000_000_000,
      oi_change_5m_pct: 0.4,
      oi_change_1h_pct: 1.2,
      top_trader_long_pct: 55,
      top_trader_short_pct: 45,
      top_trader_ls_ratio: 1.22,
      taker_buy_pct: 52,
      taker_sell_pct: 48,
      taker_bs_ratio: 1.08,
      liq_long_1h_usdt: 500_000,
      liq_short_1h_usdt: 400_000,
      oi_series: [],
      top_ls_series: [],
      taker_vol_series: [],
      liquidation_bands: [],
      funding_top_positive: [],
      funding_top_negative: [],
      recent_liquidations: [],
      coinglass_api_enhanced: true,
      fetched_at_ms: Date.now(),
    };

    const bridge = makeAppBridge({
      getDerivativesOverview: vi.fn().mockResolvedValue(overview),
      saveAnomalyRuleConfig,
    });

    const { unmount } = render(
      <AnomalyRadarView
        bridge={bridge}
        activeSymbol="BTCUSDT"
        elfItems={[]}
        anomalyStore={createAnomalyStore()}
        rules={[]}
        ruleConfig={{
          rapid_move_1m_pct: 5.5,
          rapid_move_5m_pct: 9.0,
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
        }}
        voicePhoneEnabled={false}
        popupEnabled={false}
        onEnablePopup={onEnablePopup}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={onRefreshConfig}
        initialBtcOverview={overview}
      />,
    );

    expect(await screen.findAllByText('CoinGlass 汇总')).toHaveLength(2);
    expect(screen.queryByText('CG增强')).not.toBeInTheDocument();

    await user.click(screen.getByRole('tab', { name: /电话预警与异动阈值/ }));
    expect(screen.queryByText(/规则触发时仅本机弹窗与语音播报/)).not.toBeInTheDocument();
    expect(screen.getByText(/桌面弹窗当前.*未开启/)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '一键开启桌面弹窗' }));
    expect(onEnablePopup).toHaveBeenCalled();

    // Verify threshold HelpTips + Chinese 秒 label + reset defaults
    expect(screen.getByRole('textbox', { name: '同币种防骚扰冷却时间 (秒)' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '解释：1m 急涨急跌幅度 (%)' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '恢复默认阈值' }));
    expect(saveAnomalyRuleConfig).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '确认恢复默认' }));
    await waitFor(() => {
      expect(saveAnomalyRuleConfig).toHaveBeenCalledWith(
        expect.objectContaining({ rapid_move_1m_pct: 2.2, rapid_move_5m_pct: 4.0 }),
      );
    });
    unmount();

    const samplePost: SquarePost = {
      id: 'p1',
      card_type: 'BUZZ',
      is_long_article: false,
      author_id: 'creator_1',
      username: 'alpha_trader',
      author_name: 'Alpha 交易员',
      author_avatar: null,
      author_verified: true,
      author_verification_type: 1,
      title: 'BTC 突破观察',
      body: '关注 #BTCUSDT 支撑位',
      images: [],
      coin_tags: [{ code: 'BTC', futures_symbol: 'BTCUSDT', price_change_pct: 1.5, price: null, logo_url: null }],
      hashtags: ['BTCUSDT'],
      futures_share: null,
      quote_post: null,
      published_at_sec: Math.floor(Date.now() / 1000) - 60,
      like_count: 10,
      comment_count: 0,
      quote_count: 0,
      share_count: 0,
      view_count: 100,
      web_link: 'https://www.binance.com/zh-CN/square/post/1',
    };
    const sqBridge = makeAppBridge({
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [samplePost],
        has_more: false,
        used_endpoint: 'https://www.binance.com',
      }),
      upsertWatchedSquareCreator: vi.fn().mockImplementation(async (rec) => [rec]),
    });

    render(
      <SquareView
        bridge={sqBridge}
        watchedCreators={[]}
        bookmarks={[]}
        cachedPosts={[samplePost]}
        liveNewPosts={[]}
        popupEnabled={false}
        onEnablePopup={onEnablePopup}
        onRefreshWatchedCreators={vi.fn()}
        onRefreshBookmarks={vi.fn()}
        onCachePosts={vi.fn()}
        onJumpToFuturesChart={vi.fn()}
      />,
    );

    await user.click(await screen.findByRole('button', { name: /\+ 监控博主/ }));
    expect(screen.queryByText(/新帖将自动弹窗提醒/)).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '已监控新帖弹窗' })).not.toBeInTheDocument();

    // Also test manual creator add in SquareView when !popupEnabled
    await user.type(screen.getByLabelText('广场作者 ID 或用户名'), 'alpha_trader');
    await user.click(screen.getByRole('button', { name: '添加监控博主' }));
    expect(await screen.findByText(/桌面弹窗当前未开启，新帖暂仅写入列表/)).toBeInTheDocument();
  }, 15000);

  it('invalidates 15s personal comparison cache when readonly API settings or secrets change (#478) and exposes global network entry + localized browser preview (#447)', async () => {
    const user = userEvent.setup();
    const previewStatus = await defaultBridge.getSecretStatus();
    expect(previewStatus.secret_storage_backend).toBe('浏览器预览模式');

    let savedSettings = { ...BASE_SETTINGS, personal_readonly_api_enabled: true };
    let savedSecrets: SecretStatus = {
      ...EMPTY_SECRETS,
      has_binance_readonly_api_key: true,
      has_binance_readonly_api_secret: true,
      binance_readonly_api_key_masked: 'key_****1111',
      binance_readonly_api_secret_masked: 'sec_****1111',
    };
    const compareSpy = vi.fn().mockResolvedValue({
      trader_portfolio_id: '5108371059752839168',
      trader_nickname: '鎏渊',
      copy_ratio: 1,
      personal_margin_balance_usdt: 10_000,
      trader_margin_balance_usdt: 100_000,
      personal_effective_leverage: 1.0,
      trader_effective_leverage: 2.0,
      matched_count: 0,
      warning_count: 0,
      rows: [],
      computed_at_ms: Date.now(),
    });

    const bridge = makeAppBridge({
      getSettings: vi.fn().mockImplementation(async () => savedSettings),
      saveSettings: vi.fn().mockImplementation(async (s) => {
        savedSettings = s;
      }),
      getSecretStatus: vi.fn().mockImplementation(async () => savedSecrets),
      saveSecret: vi.fn().mockImplementation(async (k, v) => {
        if (k === 'binance_readonly_api_key' && v) {
          savedSecrets = { ...savedSecrets, binance_readonly_api_key_masked: 'key_****2222' };
        }
      }),
      listWatchedTraders: vi.fn().mockResolvedValue([
        {
          portfolio_id: '5108371059752839168',
          nickname: '鎏渊',
          tier: 'Standard',
          alerts_enabled: true,
          added_at_ms: Date.now(),
        },
      ]),
      comparePersonalWithTrader: compareSpy,
    });

    render(<App bridge={bridge} />);

    // Gear label covers all 4 tabs; footer uses 秒
    const gearBtn = await screen.findByRole('button', { name: /系统设置.*网络.*API.*更新/ });
    expect(gearBtn).toBeInTheDocument();
    expect(screen.getByText(/冷却锁:\s*300\s*秒/)).toBeInTheDocument();

    // Open personal_compare tab -> fetches once
    await user.click(await screen.findByRole('tab', { name: /个人仓位对照/ }));
    await waitFor(() => {
      expect(compareSpy).toHaveBeenCalledTimes(1);
    });

    // Update readonly API Key in drawer -> 15s cache must be invalidated and re-fetched
    await user.click(gearBtn);
    const drawer = await screen.findByRole('dialog', { name: '通知与网络配置抽屉' });
    await user.click(within(drawer).getByRole('tab', { name: '只读 API 对照' }));
    await user.type(within(drawer).getByLabelText('Binance 只读 API Key'), 'new_readonly_key_2222');
    await user.click(within(drawer).getByRole('button', { name: '保存只读 API 密钥' }));
    await user.click(within(drawer).getByRole('button', { name: '关闭' }));

    await waitFor(() => {
      expect(compareSpy).toHaveBeenCalledTimes(2);
    });

    // Switch to 跟单交易 -> global network entry remains visible in topbar and opens 免梯网络 tab
    await user.click(screen.getByRole('button', { name: '跟单交易' }));
    const headerNetBtn = await screen.findByRole('button', { name: /网络状态：/ });
    await user.click(headerNetBtn);
    const netDrawer = await screen.findByRole('dialog', { name: '通知与网络配置抽屉' });
    expect(within(netDrawer).getByRole('tab', { name: '免梯网络' })).toHaveAttribute('aria-selected', 'true');
  }, 15000);

  it('shows speechSynthesis fallback hint in NotificationAndNetDrawer for voice_only when unsupported (#505)', async () => {
    const prevDescriptor = Object.getOwnPropertyDescriptor(window, 'speechSynthesis');
    delete (window as { speechSynthesis?: unknown }).speechSynthesis;
    const bridge = makeAppBridge();

    try {
      render(
        <NotificationAndNetDrawer
          open={true}
          initialTab="notify"
          onClose={vi.fn()}
          settings={{ ...BASE_SETTINGS, tts_enabled: true, alert_sound_mode: 'voice_only' }}
          settingsReady={true}
          onSaveSettings={vi.fn().mockResolvedValue(undefined)}
          bridge={bridge}
        />,
      );

      expect(
        await screen.findByRole('option', { name: /仅自然人声播报（当前系统不支持，将自动回退提示音）/ }),
      ).toBeInTheDocument();
      expect(
        screen.getByTestId('speech-synthesis-unsupported-hint'),
      ).toHaveTextContent(/自动回退为清脆提示音/);
      await waitFor(() => {
        expect(bridge.getSecretStatus).toHaveBeenCalled();
      });
    } finally {
      if (prevDescriptor) {
        Object.defineProperty(window, 'speechSynthesis', prevDescriptor);
      }
    }
  });

  it('replaces undefined --color-Bg on android-keepalive-card, removes inline opacity on disabled channel buttons, and applies .num on update progress (#561)', async () => {
    const bridge = makeAppBridge({
      getMobileMonitoringStatus: vi.fn().mockResolvedValue({
        supported: true,
        sdkInt: 34,
        postNotificationsGranted: false,
        batteryOptimizationIgnored: false,
        foregroundServiceRunning: false,
      }),
    });

    const { rerender } = render(
      <NotificationAndNetDrawer
        open={true}
        initialTab="notify"
        onClose={vi.fn()}
        settings={{ ...BASE_SETTINGS, tts_enabled: false }}
        settingsReady={true}
        onSaveSettings={vi.fn().mockResolvedValue(undefined)}
        bridge={bridge}
      />,
    );

    const keepaliveCard = await screen.findByTestId('android-keepalive-card');
    expect(keepaliveCard).toHaveStyle({ background: 'var(--color-BasicBg)' });
    expect(keepaliveCard.style.background).not.toContain('--color-Bg');

    const disabledBtnNames = [
      '拨打测试电话',
      '发送微信测试',
      '试听声音',
      '发送飞书测试',
      '发送 WxPusher 测试',
      '发送安卓强提醒测试',
      '测试 CoinGlass 连通',
    ];
    for (const name of disabledBtnNames) {
      const btn = screen.getByRole('button', { name });
      expect(btn).toBeDisabled();
      expect(btn.style.opacity).toBe('');
    }

    rerender(
      <NotificationAndNetDrawer
        open={true}
        initialTab="update"
        onClose={vi.fn()}
        settings={{ ...BASE_SETTINGS, tts_enabled: false }}
        settingsReady={true}
        onSaveSettings={vi.fn().mockResolvedValue(undefined)}
        bridge={bridge}
        installingUpdate={true}
        updateProgress={{
          downloaded_bytes: 5 * 1024 * 1024,
          total_bytes: 10 * 1024 * 1024,
          percent: 50,
        }}
      />,
    );

    const progressText = await screen.findByText(/50% · 5\.0 MB \/ 10\.0 MB/);
    expect(progressText).toHaveClass('num');
  });
});
