import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { defaultBridge } from '../bridge/client';
import { buildDemoStrategyState } from '../bridge/demoFixtures';
import type {
  AlertEvent,
  BacktestReport,
  BcmBridge,
  RuntimeProfileInfo,
  TraderFullSnapshot,
} from '../bridge/types';
import { HelpTip } from '../design-system/HelpTip';
import { handleTablistKeyDown } from '../design-system/a11y';
import { AnomalyRadarView } from './anomaly-radar/AnomalyRadarView';
import { CopyTradingView } from './copy-trading/CopyTradingView';
import { LeadTraderDetailView } from './copy-trading/LeadTraderDetailView';
import { FuturesWorkspaceView } from './futures/FuturesWorkspaceView';
import { NotificationAndNetDrawer } from './settings/NotificationAndNetDrawer';
import { AutoStrategyView } from './strategy/AutoStrategyView';

function makeRuntimeProfile(overrides: Partial<RuntimeProfileInfo> = {}): RuntimeProfileInfo {
  return {
    profile: null,
    sandbox: false,
    has_alert_overlay: false,
    db_degraded: false,
    db_error_summary: undefined,
    app_version: '0.5.24',
    ...overrides,
  };
}

function makeTestBridge(overrides: Partial<BcmBridge> = {}): BcmBridge {
  return {
    ...defaultBridge,
    getRuntimeProfile: vi.fn().mockResolvedValue(makeRuntimeProfile()),
    getSettings: vi.fn().mockResolvedValue({
      theme: 'Dark',
      proxy_mode: { kind: 'direct_first_auto' },
      phone_cooldown_secs: 300,
      tts_enabled: false,
      popup_enabled: true,
      feishu_enabled: false,
      wechat_pushplus_enabled: false,
      wxpusher_enabled: false,
      voice_phone_provider: 'PushPlusVoice',
      voice_phone_enabled: false,
      personal_readonly_api_enabled: false,
    }),
    getSecretStatus: vi.fn().mockResolvedValue({
      has_feishu_webhook: false,
      has_pushplus_token: false,
      has_wxpusher_app_token: false,
      has_wxpusher_uid: false,
      has_miaotixing_id: false,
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
      coinglass_api_key_masked: '<empty>',
      binance_readonly_api_key_masked: '<empty>',
      binance_readonly_api_secret_masked: '<empty>',
      binance_testnet_api_key_masked: '<empty>',
      binance_testnet_api_secret_masked: '<empty>',
      ai_filter_api_key_masked: '<empty>',
      secret_storage_backend: 'Windows DPAPI',
    }),
    getEndpointHealth: vi.fn().mockResolvedValue([]),
    probeEndpoints: vi.fn().mockResolvedValue([]),
    getInitialTicks: vi.fn().mockResolvedValue([
      {
        symbol: 'BTCUSDT',
        last_price: 95000,
        open_price: 94000,
        high_price: 96000,
        low_price: 93000,
        quote_volume: 1000000000,
        event_time_ms: 1796425200000,
      },
    ]),
    onTickerBatch: vi.fn().mockResolvedValue(() => {}),
    subscribeFuturesMarket: vi.fn().mockResolvedValue(undefined),
    getFuturesWsStatus: vi.fn().mockResolvedValue({
      symbol: 'BTCUSDT',
      connected: true,
      reconnecting: false,
      attempt: 0,
      last_event_ms: 1796425200000,
      last_error: null,
      via_proxy: false,
    }),
    getAnomalyWsStatus: vi.fn().mockResolvedValue({
      connected: true,
      reconnecting: false,
      attempt: 0,
      last_event_ms: 1796425200000,
      last_error: null,
      via_proxy: false,
    }),
    getCachedCopyLobby: vi.fn().mockResolvedValue(null),
    queryCopyLobby: vi.fn().mockResolvedValue({ total: 0, items: [] }),
    listWatchedTraders: vi.fn().mockResolvedValue([]),
    listAlerts: vi.fn().mockResolvedValue([]),
    listPriceAlertRules: vi.fn().mockResolvedValue([]),
    listElfAnomalies: vi.fn().mockResolvedValue([]),
    getAnomalyRuleConfig: vi.fn().mockResolvedValue({
      rapid_move_1m_pct: 2.2,
      rapid_move_5m_pct: 4.0,
      volume_surge_mult: 3.5,
      whale_trade_usdt: 500_000,
      single_liq_usdt: 200_000,
      cascade_liq_60s_usdt: 500_000,
      extreme_funding_pct: 0.1,
      oi_surge_5m_pct: 3.0,
      symbol_cooldown_secs: 300,
      phone_on_rapid_move: false,
      phone_on_liquidation_cascade: false,
      phone_on_oi_funding: false,
    }),
    listWatchedSquareCreators: vi.fn().mockResolvedValue([]),
    listSquareBookmarks: vi.fn().mockResolvedValue([]),
    getFuturesMarketSnapshot: vi.fn().mockResolvedValue({
      symbol: 'BTCUSDT',
      interval: '15m',
      spec: {
        symbol: 'BTCUSDT',
        base_asset: 'BTC',
        quote_asset: 'USDT',
        tick_size: 0.1,
        step_size: 0.001,
        min_qty: 0.001,
        min_notional: 50,
        price_precision: 1,
        quantity_precision: 3,
      },
      mark_price: 95000,
      index_price: 94990,
      funding_rate: 0.0001,
      next_funding_time_ms: 1796428800000,
      klines: [],
      depth: { symbol: 'BTCUSDT', bids: [], asks: [], updated_at_ms: 1796425200000 },
      recent_trades: [],
    }),
    getDerivativesOverview: vi.fn().mockResolvedValue({
      symbol: 'BTCUSDT',
      period: '5m',
      mark_price: 95000,
      index_price: 94990,
      funding_rate_pct: 0.01,
      funding_interval_hours: 8,
      annualized_pct: 10.95,
      next_funding_time_ms: 1796428800000,
      current_oi_usdt: 5000000000,
      oi_change_5m_pct: 0.5,
      oi_change_1h_pct: 4.17,
      top_trader_long_pct: 55,
      top_trader_short_pct: 45,
      top_trader_ls_ratio: 1.22,
      taker_buy_pct: 52,
      taker_sell_pct: 48,
      taker_bs_ratio: 1.08,
      liq_long_1h_usdt: 0,
      liq_short_1h_usdt: 0,
      oi_series: [
        { timestamp_ms: 1796420000000, open_interest_qty: 50000, open_interest_usdt: 4800000000, change_pct: 0.5 },
        { timestamp_ms: 1796420300000, open_interest_qty: 52000, open_interest_usdt: 5000000000, change_pct: 4.17 },
      ],
      top_ls_series: [],
      taker_vol_series: [],
      liquidation_bands: [],
      funding_top_positive: [],
      funding_top_negative: [],
      recent_liquidations: [],
      coinglass_api_enhanced: false,
      fetched_at_ms: 1796420300000,
    }),
    onAlertEvent: vi.fn().mockResolvedValue(() => {}),
    onAlertToastSilentUpdate: vi.fn().mockResolvedValue(() => {}),
    onSettingsUpdated: vi.fn().mockResolvedValue(() => {}),
    onPollerSyncStatus: vi.fn().mockResolvedValue(() => {}),
    onTraderSnapshotUpdated: vi.fn().mockResolvedValue(() => {}),
    onTraderPositionsDelta: vi.fn().mockResolvedValue(() => {}),
    onFuturesMarkPriceUpdate: vi.fn().mockResolvedValue(() => {}),
    onFuturesWsStatus: vi.fn().mockResolvedValue(() => {}),
    onAnomalyWsStatus: vi.fn().mockResolvedValue(() => {}),
    onElfAnomalyEvent: vi.fn().mockResolvedValue(() => {}),
    onSquareNewPost: vi.fn().mockResolvedValue(() => {}),
    ...overrides,
  };
}

describe('Issues #367 & #368 regressions: responsive SVGs, IME/modifier guards, slider arrows & modal layering', () => {
  afterEach(() => {
    document.documentElement.classList.remove('bn-drawer-open');
    vi.restoreAllMocks();
  });

  it('expands DualZoneRoiChart left margin for 5-digit ROI, adds round linecaps & non-scaling strokes (#367)', () => {
    const snap: TraderFullSnapshot = {
      portfolio_id: 'p-roi',
      nickname: '高倍率选手',
      avatar_url: null,
      status: 'Active',
      position_show: true,
      time_range: '30D',
      current_copy_count: 10,
      max_copy_count: 100,
      total_copy_count: 20,
      close_lead_count: 0,
      aum_usdt: 100000,
      copy_aum_usdt: 50000,
      margin_balance_usdt: 20000,
      copier_pnl_usdt: 5000,
      profit_sharing_rate: 10,
      min_copy_usdt: 100,
      roi_30d: 12345.6,
      pnl_30d: 100000,
      mdd_30d: 5.0,
      win_rate_30d: 75.0,
      sharp_ratio: 2.5,
      win_orders: 15,
      total_orders: 20,
      tags: [],
      roi_curve: [
        { timestamp_ms: 1, value: -1234.5 },
        { timestamp_ms: 2, value: 12345.6 },
      ],
      coin_preferences: [],
      leverage_summary: {
        static_wallet_usdt: 20000,
        dynamic_equity_usdt: 20000,
        total_notional_usdt: 0,
        total_unrealized_pnl_usdt: 0,
        nominal_leverage: 0,
        effective_leverage: 0,
      },
      positions: [],
      timeline: [],
      recent_orders: [],
      position_history: [],
      fetched_at_ms: 1796425200000,
    };

    const { container } = render(
      <LeadTraderDetailView
        snapshot={snap}
        timeRange="30D"
        onChangeTimeRange={vi.fn()}
        watchedRecord={undefined}
        onUpsertWatch={vi.fn()}
        onRemoveWatch={vi.fn()}
        onBack={vi.fn()}
        onJumpToFuturesChart={vi.fn()}
      />,
    );

    const svg = container.querySelector('svg[viewBox="0 0 720 216"]');
    expect(svg).not.toBeNull();
    const curveLine = svg!.querySelector('line[stroke-width="2.2"]');
    expect(curveLine).not.toBeNull();
    expect(curveLine!.getAttribute('stroke-linecap')).toBe('round');
    expect(curveLine!.getAttribute('vector-effect')).toBe('non-scaling-stroke');
    const x1 = Number(curveLine!.getAttribute('x1') ?? '0');
    expect(x1).toBeGreaterThan(58);
  });

  it('renders single-point backtest equity curve as visible horizontal polyline with preserveAspectRatio="none" (#367)', async () => {
    const singlePointReport: BacktestReport = {
      preset: 'RegimeAdaptive',
      preset_label: '趋势自适应',
      symbol: 'BTCUSDT',
      interval: '15m',
      bar_count: 100,
      initial_capital_usdt: 1000,
      final_equity_usdt: 1000,
      total_return_pct: 0,
      max_drawdown_pct: 0,
      win_rate_pct: 0,
      profit_factor: 0,
      sharpe_ratio: 0,
      total_trades: 0,
      liquidation_count: 0,
      high_risk: false,
      trades: [],
      cost_multiplier: 1,
      equity_curve: [{ timestamp_ms: 1796425200000, equity_usdt: 1000, drawdown_pct: 0 }],
    };

    const bridge = makeTestBridge({
      getStrategyState: vi.fn().mockResolvedValue(buildDemoStrategyState()),
    });

    const { container } = render(
      <AutoStrategyView
        bridge={bridge}
        initialCache={{
          state: null,
          secretStatus: null,
          btSymbol: 'BTCUSDT',
          btInterval: '15m',
          btLimit: 500,
          reports: [singlePointReport],
          lastBacktestRisk: null,
          selectedReportPreset: 'RegimeAdaptive',
        }}
      />,
    );

    const polyline = await waitFor(() => {
      const el = container.querySelector('svg[viewBox="0 0 320 84"] polyline');
      expect(el).not.toBeNull();
      return el!;
    });
    const svg = polyline.closest('svg')!;
    expect(svg.getAttribute('preserveAspectRatio')).toBe('none');
    expect(polyline.getAttribute('vector-effect')).toBe('non-scaling-stroke');
    const pts = (polyline.getAttribute('points') ?? '').trim().split(/\s+/);
    expect(pts.length).toBeGreaterThanOrEqual(2);
  });

  it('allows OiMiniAreaChart tooltip wrapping without ellipsis clipping and stops Escape propagation (#367, #368)', async () => {
    const user = userEvent.setup();
    const bridge = makeTestBridge();
    const parentEscapeSpy = vi.fn();

    render(
      <div onKeyDown={(e) => { if (e.key === 'Escape') parentEscapeSpy(); }}>
        <AnomalyRadarView
          bridge={bridge}
          elfItems={[]}
          rules={[]}
          ruleConfig={{
            rapid_move_1m_pct: 2.2,
            rapid_move_5m_pct: 4.0,
            volume_surge_mult: 3.5,
            whale_trade_usdt: 500_000,
            single_liq_usdt: 200_000,
            cascade_liq_60s_usdt: 500_000,
            extreme_funding_pct: 0.1,
            oi_surge_5m_pct: 3.0,
            symbol_cooldown_secs: 300,
            phone_on_rapid_move: false,
            phone_on_liquidation_cascade: false,
            phone_on_oi_funding: false,
          }}
          voicePhoneEnabled={false}
          activeSymbol="BTCUSDT"
          onOpenSettingsDrawer={vi.fn()}
          onJumpToFuturesChart={vi.fn()}
          onRefreshRules={vi.fn()}
          onRefreshConfig={vi.fn()}
        />
      </div>,
    );

    const oiChart = await screen.findByLabelText('合约持仓量 (OI) 趋势图');
    await waitFor(() => expect(bridge.getDerivativesOverview).toHaveBeenCalled());
    oiChart.focus();
    await user.keyboard('{ArrowRight}');

    const tooltip = screen.getByRole('status');
    expect(tooltip.style.whiteSpace).toBe('normal');
    expect(tooltip.style.textOverflow).not.toBe('ellipsis');

    await user.keyboard('{Escape}');
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
    expect(parentEscapeSpy).not.toHaveBeenCalled();
  }, 15_000);

  it('blocks IME composing and Alt/Ctrl/Meta modifier keys across drawer, inputs, HelpTip, and tablists (#368)', async () => {
    const onClose = vi.fn();
    const onSaveSettings = vi.fn().mockResolvedValue(undefined);
    const bridge = makeTestBridge();

    render(
      <div>
        <HelpTip label="测试术语" text="说明内容" />
        <NotificationAndNetDrawer
          open={true}
          initialTab="network"
          onClose={onClose}
          settings={{
            theme: 'Dark',
            proxy_mode: { kind: 'custom_proxy', url: 'http://127.0.0.1:7890' },
            phone_cooldown_secs: 300,
            tts_enabled: false,
            popup_enabled: false,
            feishu_enabled: false,
            wechat_pushplus_enabled: false,
            wxpusher_enabled: false,
            voice_phone_provider: 'PushPlusVoice',
            voice_phone_enabled: false,
            personal_readonly_api_enabled: false,
          }}
          settingsReady={true}
          settingsLoadError={null}
          onRetryLoadSettings={vi.fn()}
          onUnlockDefaultSettings={vi.fn()}
          dbDegraded={false}
          dbErrorSummary={null}
          onRetryOpenDb={vi.fn()}
          onSaveSettings={onSaveSettings}
          bridge={bridge}
          initialEndpoints={[]}
          onEndpointsUpdated={vi.fn()}
          onProxySwitchingChange={vi.fn()}
          updateInfo={null}
          appVersion="0.5.24"
          checkingUpdate={false}
          installingUpdate={false}
          updateProgress={null}
          updateError={null}
          updateNotice={null}
          ignoredUpdateVersion={null}
          onIgnoreUpdateVersion={vi.fn()}
          onClearIgnoredUpdateVersion={vi.fn()}
          onCheckUpdate={vi.fn()}
          onInstallUpdate={vi.fn()}
        />
      </div>,
    );

    const proxyInput = screen.getByLabelText('自定义代理地址');
    fireEvent.keyDown(proxyInput, { key: 'Enter', isComposing: true, keyCode: 229 });
    expect(onSaveSettings).not.toHaveBeenCalled();

    fireEvent.keyDown(window, { key: 'Escape', isComposing: true, keyCode: 229 });
    expect(onClose).not.toHaveBeenCalled();

    // Alt+ArrowLeft on tablist must NOT hijack browser navigation
    const tabClick = vi.fn();
    const { container: tabContainer } = render(
      <div role="tablist" onKeyDown={handleTablistKeyDown}>
        <button role="tab" type="button" onClick={tabClick}>A</button>
        <button role="tab" type="button" onClick={tabClick}>B</button>
      </div>,
    );
    const tabs = within(tabContainer).getAllByRole('tab');
    tabs[0].focus();
    fireEvent.keyDown(tabs[0], { key: 'ArrowRight', altKey: true });
    expect(tabClick).not.toHaveBeenCalled();

    // CopyTradingView search input Enter during IME composition must not navigate
    const onOpenDetail = vi.fn().mockResolvedValue({
      portfolio_id: '5108371059752839168',
      nickname: 'test',
      avatar_url: null,
      status: 'Active',
      position_show: true,
      time_range: '30D',
      current_copy_count: 0,
      max_copy_count: 100,
      total_copy_count: 0,
      close_lead_count: 0,
      aum_usdt: 0,
      copy_aum_usdt: 0,
      margin_balance_usdt: 0,
      copier_pnl_usdt: 0,
      profit_sharing_rate: 0,
      min_copy_usdt: 0,
      roi_30d: 0,
      pnl_30d: 0,
      mdd_30d: 0,
      win_rate_30d: 0,
      sharp_ratio: null,
      win_orders: 0,
      total_orders: 0,
      tags: [],
      roi_curve: [],
      coin_preferences: [],
      leverage_summary: {
        static_wallet_usdt: 0,
        dynamic_equity_usdt: 0,
        total_notional_usdt: 0,
        total_unrealized_pnl_usdt: 0,
        nominal_leverage: 0,
        effective_leverage: 0,
      },
      positions: [],
      timeline: [],
      recent_orders: [],
      position_history: [],
      fetched_at_ms: 1796425200000,
    });
    const ctBridge = makeTestBridge({ getTraderSnapshot: onOpenDetail });
    render(
      <CopyTradingView
        bridge={ctBridge}
        watched={[]}
        cachedSnapshots={{}}
        onRefreshWatched={vi.fn()}
        onCacheSnapshot={vi.fn()}
        onSelectTraderForFutures={vi.fn()}
      />,
    );
    const searchInput = screen.getByLabelText('搜索交易员昵称或粘贴带单主页链接或 ID');
    fireEvent.change(searchInput, { target: { value: '5108371059752839168' } });
    fireEvent.keyDown(searchInput, { key: 'Enter', isComposing: true, keyCode: 229 });
    expect(onOpenDetail).not.toHaveBeenCalled();
  });

  it('handles .d-stop copy-ratio slider arrows without panning K-line, supports SignalToast Escape, and hides background + closes drawer on K-line jump (#368)', async () => {
    const user = userEvent.setup();
    let alertCb: ((ev: AlertEvent) => void) | undefined;
    const bridge = makeTestBridge({
      onAlertEvent: vi.fn().mockImplementation(async (cb) => {
        alertCb = cb;
        return () => {};
      }),
    });

    const { container } = render(<App bridge={bridge} />);
    await waitFor(() => expect(alertCb).toBeDefined());

    // 1. Copy-ratio slider button responds to ArrowRight without breaking
    const stop05 = await screen.findByRole('button', { name: '跟单比例 50%' });
    stop05.focus();
    await user.keyboard('{ArrowRight}');
    expect(screen.getByRole('button', { name: '跟单比例 75%' })).toHaveFocus();
    expect(screen.getByRole('button', { name: '跟单比例 75%' })).toHaveClass('active');

    // 2. SignalToast renders above drawer backdrop (zIndex >= 120) and dismisses on Escape
    alertCb!({
      id: 'sig-368',
      category: 'TraderAction',
      severity: 'CriticalPhone',
      cooldown_key: 'sig-368',
      title: '开仓 BTCUSDT',
      summary: '多单测试信号',
      symbol: 'BTCUSDT',
      timestamp_ms: 1796425200000,
    });
    const toast = await screen.findByRole('alert');
    expect(Number(toast.style.zIndex || 0)).toBeGreaterThanOrEqual(120);

    await user.keyboard('{Escape}');
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();

    // 3. Re-emit toast, then open drawer -> main shell is aria-hidden while toast remains Tab-reachable and jump closes drawer
    alertCb!({
      id: 'sig-368-2',
      category: 'TraderAction',
      severity: 'CriticalPhone',
      cooldown_key: 'sig-368-2',
      title: '开仓 ETHUSDT',
      summary: '多单测试信号2',
      symbol: 'ETHUSDT',
      timestamp_ms: 1796425200000,
    });
    await screen.findByRole('alert');

    const settingsBtn = screen.getByRole('button', { name: '系统设置（通知、网络代理、只读 API 与版本更新）' });
    await user.click(settingsBtn);
    const dialog = await screen.findByRole('dialog');
    const shell = container.querySelector('.bn-app-shell');
    expect(shell).toHaveAttribute('aria-hidden', 'true');

    // Shift+Tab from the drawer's first focusable element wraps cleanly into SignalToast
    const closeBtn = within(dialog).getByRole('button', { name: '关闭' });
    closeBtn.focus();
    await user.tab({ shift: true });
    const jumpBtn = screen.getByRole('button', { name: '查看 ETHUSDT K线 →' });
    expect(document.activeElement).toBe(jumpBtn);

    // 4. Clicking SignalToast jump closes open drawer as well
    await user.click(jumpBtn);
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(shell).not.toHaveAttribute('aria-hidden', 'true');
  }, 15_000);

  it('displays 张 unit and computes COIN-M benchmark effective leverage from $100 face value in FuturesWorkspaceView', async () => {
    const coinMSnap: TraderFullSnapshot = {
      portfolio_id: 'coinm_trader_1',
      nickname: '币本位测试员',
      avatar_url: null,
      status: 'Active',
      position_show: true,
      time_range: '30D',
      current_copy_count: 10,
      max_copy_count: 100,
      total_copy_count: 20,
      close_lead_count: 0,
      aum_usdt: 10_000,
      copy_aum_usdt: 10_000,
      margin_balance_usdt: 10_000,
      copier_pnl_usdt: 0,
      profit_sharing_rate: 10,
      min_copy_usdt: 100,
      roi_30d: 12,
      pnl_30d: 1_200,
      mdd_30d: 5,
      win_rate_30d: 60,
      sharp_ratio: 1,
      win_orders: 12,
      total_orders: 20,
      tags: [],
      roi_curve: [],
      coin_preferences: [],
      leverage_summary: {
        static_wallet_usdt: 10_000,
        dynamic_equity_usdt: 10_000,
        total_notional_usdt: 10_000,
        total_unrealized_pnl_usdt: 0,
        nominal_leverage: 1,
        effective_leverage: 1,
      },
      positions: [
        {
          symbol: 'BTCUSD_PERP',
          side: 'Long',
          qty: 100,
          entry_price: 80_000,
          mark_price: 80_000,
          unrealized_pnl: 0,
          roe_pct: 0,
          leverage: 10,
          leverage_inferred: false,
          is_hidden_penetrated: false,
        },
      ],
      timeline: [],
      recent_orders: [],
      position_history: [],
      fetched_at_ms: 1796425200000,
    };
    const bridge = makeTestBridge();
    const settings = await bridge.getSettings();
    const tickMap = {
      BTCUSD_PERP: {
        symbol: 'BTCUSD_PERP',
        last_price: 80_000,
        open_price: 80_000,
        high_price: 81_000,
        low_price: 79_000,
        quote_volume: 10_000_000,
        event_time_ms: 1796425200000,
      },
    };

    render(
      <FuturesWorkspaceView
        bridge={bridge}
        settings={settings}
        activeSymbol="BTCUSD_PERP"
        onChangeSymbol={vi.fn()}
        tickMap={tickMap}
        alertHistory={[]}
        watchedTraders={[
          {
            portfolio_id: 'coinm_trader_1',
            nickname: '币本位测试员',
            avatar_url: null,
            tier: 'VipSubSecond',
            alerts_enabled: true,
            phone_call_enabled: false,
            added_at_ms: 1796425200000,
          },
        ]}
        traderSnapshots={{ coinm_trader_1: coinMSnap }}
        benchmarkTraderId="coinm_trader_1"
        onChangeBenchmarkTrader={vi.fn()}
        elfAnomalies={[]}
        btcDerivatives={null}
        onBtcDerivativesLoaded={vi.fn()}
        bottomTab="alerts"
        onChangeBottomTab={vi.fn()}
        onNavigateCopy={vi.fn()}
        onNavigateData={vi.fn()}
        onOpenDrawer={vi.fn()}
      />,
    );

    expect(screen.getByText('BTCUSD_PERP 等比跟单仓位计算器')).toBeInTheDocument();
    expect(screen.getByText(/合约精度: 步长 1 张 · 最小额 100 USD/)).toBeInTheDocument();
    // Benchmark trader holds 100 BTCUSD_PERP contracts ($10,000 face) on $10,000 margin => 本币等效杠杆 1.00x (NOT 800.00x!)
    expect(screen.getByText('1.00x')).toBeInTheDocument();
    expect(screen.getByText(/^\d+\s+张$/)).toBeInTheDocument();
    const sizerCol = document.querySelector('.futures-workspace > .copy-sizer-col');
    expect(sizerCol).toBeInTheDocument();
    expect(sizerCol).toHaveTextContent('BTCUSD_PERP 等比跟单仓位计算器');
  });
});
