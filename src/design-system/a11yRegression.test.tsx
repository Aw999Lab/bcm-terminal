import { useState } from 'react';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { defaultBridge } from '../bridge/client';
import { DEMO_SQUARE_POSTS } from '../bridge/demoFixtures';
import type {
  AppSettings,
  BcmBridge,
  DerivativesOverview,
  PositionComparisonReport,
  TraderFullSnapshot,
  WatchedSquareCreatorRecord,
  WatchedTraderRecord,
} from '../bridge/types';
import { AnomalyRadarView } from '../features/anomaly-radar/AnomalyRadarView';
import { CopyTradingView } from '../features/copy-trading/CopyTradingView';
import { LeadTraderDetailView } from '../features/copy-trading/LeadTraderDetailView';
import { FuturesWorkspaceView } from '../features/futures/FuturesWorkspaceView';
import { NotificationAndNetDrawer } from '../features/settings/NotificationAndNetDrawer';
import { SquareView } from '../features/square/SquareView';
import { AutoStrategyView } from '../features/strategy/AutoStrategyView';
import { trapFocusKeyDown, tryFocusSearchInput } from './a11y';
import { HelpTip } from './HelpTip';
import './tokens.css';

const TEST_SETTINGS: AppSettings = {
  theme: 'Dark',
  proxy_mode: { kind: 'direct_first_auto' },
  phone_cooldown_secs: 300,
  tts_enabled: false,
  popup_enabled: false,
  feishu_enabled: false,
  wechat_pushplus_enabled: false,
  wxpusher_enabled: false,
  voice_phone_provider: 'PushPlusVoice',
  voice_phone_enabled: false,
  personal_readonly_api_enabled: true,
};

function makeSnapshot(pid = '5108371059752839168', nickname = '测试带单员'): TraderFullSnapshot {
  return {
    portfolio_id: pid,
    nickname,
    avatar_url: null,
    status: 'Active',
    position_show: true,
    time_range: '30D',
    current_copy_count: 100,
    max_copy_count: 200,
    total_copy_count: 300,
    close_lead_count: 1,
    aum_usdt: 100000,
    copy_aum_usdt: 80000,
    margin_balance_usdt: 20000,
    copier_pnl_usdt: 5000,
    profit_sharing_rate: 10,
    min_copy_usdt: 100,
    roi_30d: 35,
    pnl_30d: 12000,
    mdd_30d: 8.5,
    win_rate_30d: 72,
    sharp_ratio: 1.9,
    win_orders: 9,
    total_orders: 12,
    tags: [],
    roi_curve: [
      { timestamp_ms: 1, value: 0 },
      { timestamp_ms: 2, value: 35 },
    ],
    coin_preferences: [{ asset: 'BTC', ratio_pct: 100 }],
    leverage_summary: {
      static_wallet_usdt: 20000,
      dynamic_equity_usdt: 21000,
      total_notional_usdt: 42000,
      total_unrealized_pnl_usdt: 1000,
      nominal_leverage: 2.1,
      effective_leverage: 2.0,
    },
    positions: [
      {
        symbol: 'ETHUSDT',
        side: 'Long',
        qty: 2,
        entry_price: 3000,
        mark_price: 3100,
        unrealized_pnl: 200,
        roe_pct: 6.67,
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
}

function makeDerivativesOverview(): DerivativesOverview {
  const startMs = new Date(2026, 11, 8, 10, 0, 0).getTime();
  return {
    symbol: 'BTCUSDT',
    period: '5m',
    mark_price: 96000,
    index_price: 95990,
    funding_rate_pct: 0.01,
    funding_interval_hours: 8,
    annualized_pct: 10.95,
    next_funding_time_ms: startMs + 8 * 3_600_000,
    current_oi_usdt: 20_200_000_000,
    oi_change_5m_pct: 0.45,
    oi_change_1h_pct: 1.8,
    top_trader_long_pct: 60,
    top_trader_short_pct: 40,
    top_trader_ls_ratio: 1.5,
    taker_buy_pct: 55,
    taker_sell_pct: 45,
    taker_bs_ratio: 1.22,
    liq_long_1h_usdt: 0,
    liq_short_1h_usdt: 0,
    oi_series: [
      { timestamp_ms: startMs, open_interest_qty: 197_916, open_interest_usdt: 19_000_000_000, change_pct: 0 },
      { timestamp_ms: startMs + 3_600_000, open_interest_qty: 204_166, open_interest_usdt: 19_600_000_000, change_pct: 3.16 },
      { timestamp_ms: startMs + 7_200_000, open_interest_qty: 210_416, open_interest_usdt: 20_200_000_000, change_pct: 3.06 },
    ],
    top_ls_series: [],
    taker_vol_series: [],
    liquidation_bands: [],
    funding_top_positive: [],
    funding_top_negative: [],
    recent_liquidations: [],
    coinglass_api_enhanced: false,
    fetched_at_ms: startMs + 7_200_000,
  };
}

describe('Accessibility & keyboard navigation (#255)', () => {
  it('removes duplicate native title on HelpTip and links aria-describedby to tooltip id', async () => {
    const user = userEvent.setup();
    render(<HelpTip label="名义杠杆" text="按保证金与合约名义价值计算的杠杆倍数" />);

    const btn = screen.getByRole('button', { name: '解释：名义杠杆' });
    expect(btn).not.toHaveAttribute('title');
    expect(btn).not.toHaveAttribute('aria-describedby');

    await user.click(btn);
    const tip = screen.getByRole('tooltip');
    expect(tip.id).toBeTruthy();
    expect(btn).toHaveAttribute('aria-describedby', tip.id);
  });

  it('traps Tab focus inside NotificationAndNetDrawer, moves focus in on open, restores focus on close, and supports ARIA tablist', async () => {
    const user = userEvent.setup();
    function DrawerHarness() {
      const [open, setOpen] = useState(false);
      return (
        <div>
          <button type="button" onClick={() => setOpen(true)}>
            打开设置抽屉
          </button>
          <button type="button">底层页面按钮</button>
          <NotificationAndNetDrawer
            open={open}
            initialTab="notify"
            onClose={() => setOpen(false)}
            settings={TEST_SETTINGS}
            onSaveSettings={vi.fn().mockResolvedValue(undefined)}
            bridge={defaultBridge}
            initialEndpoints={[]}
            onEndpointsUpdated={vi.fn()}
          />
        </div>
      );
    }

    render(<DrawerHarness />);
    const trigger = screen.getByRole('button', { name: '打开设置抽屉' });
    const backgroundBtn = screen.getByRole('button', { name: '底层页面按钮' });
    trigger.focus();
    await user.click(trigger);

    const dialog = screen.getByRole('dialog', { name: '通知与网络配置抽屉' });
    expect(dialog.contains(document.activeElement)).toBe(true);

    const tablist = within(dialog).getByRole('tablist');
    const notifyTab = within(tablist).getByRole('tab', { name: '通知与电话' });
    const netTab = within(tablist).getByRole('tab', { name: '免梯网络' });
    expect(notifyTab).toHaveAttribute('aria-selected', 'true');
    expect(netTab).toHaveAttribute('aria-selected', 'false');

    notifyTab.focus();
    await user.keyboard('{ArrowRight}');
    expect(netTab).toHaveFocus();
    expect(netTab).toHaveAttribute('aria-selected', 'true');

    // Focus trap: Tab cycling and boundary wrap-around stay inside dialog
    for (let i = 0; i < 8; i += 1) {
      await user.tab();
      expect(dialog.contains(document.activeElement)).toBe(true);
      expect(backgroundBtn).not.toHaveFocus();
    }
    const closeBtn = within(dialog).getByRole('button', { name: '关闭' });
    closeBtn.focus();
    await user.tab({ shift: true });
    expect(dialog.contains(document.activeElement)).toBe(true);
    expect(backgroundBtn).not.toHaveFocus();

    await user.keyboard('{Escape}');
    expect(screen.queryByRole('dialog', { name: '通知与网络配置抽屉' })).not.toBeInTheDocument();
    expect(trigger).toHaveFocus();
  }, 15_000);

  it('makes FuturesWorkspaceView bottom & middle tabs ARIA tablists and watched/personal rows keyboard-activatable', async () => {
    const user = userEvent.setup();
    const onChangeSymbol = vi.fn();
    const onChangeBenchmarkTrader = vi.fn();
    const watched: WatchedTraderRecord[] = [
      {
        portfolio_id: 'pid-1',
        nickname: '带单甲',
        avatar_url: null,
        tier: 'VipSubSecond',
        alerts_enabled: true,
        phone_call_enabled: false,
        added_at_ms: 1796425200000,
      },
    ];
    const deviationReport: PositionComparisonReport = {
      trader_portfolio_id: 'pid-1',
      trader_nickname: '带单甲',
      copy_ratio: 1,
      personal_margin_balance_usdt: 1000,
      trader_margin_balance_usdt: 20000,
      personal_effective_leverage: 1.5,
      trader_effective_leverage: 2.0,
      matched_count: 0,
      warning_count: 1,
      rows: [
        {
          symbol: 'SOLUSDT',
          side: 'Long',
          status: 'MissingCopy',
          trader_qty: 10,
          trader_notional_usdt: 1500,
          trader_weight_pct: 25,
          trader_entry_price: 150,
          personal_qty: 0,
          personal_notional_usdt: 0,
          personal_weight_pct: 0,
          personal_entry_price: null,
          weight_diff_pct: -25,
          entry_slippage_pct: null,
          summary: '漏跟缺口',
        },
      ],
      computed_at_ms: 1796425200000,
    };
    const bridge: BcmBridge = {
      ...defaultBridge,
      comparePersonalWithTrader: vi.fn().mockResolvedValue(deviationReport),
    };

    function FuturesHarness() {
      const [bottomTab, setBottomTab] = useState<'alerts' | 'watched_positions' | 'personal_compare'>(
        'watched_positions',
      );
      return (
        <FuturesWorkspaceView
          bridge={bridge}
          settings={TEST_SETTINGS}
          activeSymbol="BTCUSDT"
          onChangeSymbol={onChangeSymbol}
          alertHistory={[]}
          watchedTraders={watched}
          traderSnapshots={{ 'pid-1': makeSnapshot('pid-1', '带单甲') }}
          benchmarkTraderId="pid-1"
          onChangeBenchmarkTrader={onChangeBenchmarkTrader}
          elfAnomalies={[]}
          btcDerivatives={makeDerivativesOverview()}
          onBtcDerivativesLoaded={vi.fn()}
          bottomTab={bottomTab}
          onChangeBottomTab={setBottomTab}
          onNavigateCopy={vi.fn()}
          onNavigateData={vi.fn()}
          onOpenDrawer={vi.fn()}
        />
      );
    }

    render(<FuturesHarness />);

    const watchedTab = screen.getByRole('tab', { name: /监控带单持仓/ });
    const alertsTab = screen.getByRole('tab', { name: /最近信号与电话触发日志/ });
    const compareTab = screen.getByRole('tab', { name: /个人仓位对照/ });
    expect(watchedTab).toHaveAttribute('aria-selected', 'true');

    // Keyboard activation on watched position row uses native button trigger (no tr[tabindex="0"] wrapping HelpTip)
    const watchedTrigger = screen.getByRole('button', { name: '切换至 ETHUSDT 并对标 带单甲' });
    expect(watchedTrigger.closest('tr')).not.toHaveAttribute('tabindex');
    watchedTrigger.focus();
    await user.keyboard('{Enter}');
    expect(onChangeSymbol).toHaveBeenCalledWith('ETHUSDT');
    expect(onChangeBenchmarkTrader).toHaveBeenCalledWith('pid-1');

    // Switch bottom tabs with ArrowRight -> alerts -> personal_compare
    watchedTab.focus();
    await user.keyboard('{ArrowRight}');
    expect(alertsTab).toHaveAttribute('aria-selected', 'true');
    await user.keyboard('{ArrowRight}');
    expect(compareTab).toHaveAttribute('aria-selected', 'true');

    const compareRow = await screen.findByLabelText('切换至 SOLUSDT 合约图');
    expect(compareRow).toHaveAttribute('tabindex', '0');
    compareRow.focus();
    await user.keyboard(' ');
    expect(onChangeSymbol).toHaveBeenCalledWith('SOLUSDT');

    // Middle [市场异动 | 最新成交] tablist
    const anomalyTab = screen.getByRole('tab', { name: '市场异动' });
    const tradesTab = screen.getByRole('tab', { name: '最新成交' });
    expect(anomalyTab).toHaveAttribute('aria-selected', 'true');
    anomalyTab.focus();
    await user.keyboard('{ArrowRight}');
    expect(tradesTab).toHaveAttribute('aria-selected', 'true');
  });

  it('makes AutoStrategyView comparison rows keyboard-selectable via Enter and Space', async () => {
    const user = userEvent.setup();
    const baseState = await defaultBridge.getStrategyState();
    const reports = await defaultBridge.compareStrategyPresets('BTCUSDT', '1h');
    const repA = reports[0];
    const repB = reports[1];
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue(baseState),
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
    };

    render(
      <AutoStrategyView
        bridge={bridge}
        initialCache={{
          state: null,
          secretStatus: null,
          reports: [repA, repB],
          selectedReportPreset: repA.preset,
          btSymbol: 'BTCUSDT',
          btInterval: '1h',
        }}
      />,
    );

    const rowB = await screen.findByLabelText(`查看 ${repB.preset_label} 策略曲线与模拟成交`);
    expect(rowB).toHaveAttribute('tabindex', '0');
    rowB.focus();
    await user.keyboard('{Enter}');
    expect(
      screen.getByText((text) => text.includes(`资金曲线预览 · ${repB.preset_label}`)),
    ).toBeInTheDocument();

    const rowA = screen.getByLabelText(`查看 ${repA.preset_label} 策略曲线与模拟成交`);
    rowA.focus();
    await user.keyboard(' ');
    expect(
      screen.getByText((text) => text.includes(`资金曲线预览 · ${repA.preset_label}`)),
    ).toBeInTheDocument();
  });

  it('exposes ARIA tablists and keyboard navigation across CopyTradingView, LeadTraderDetailView, AnomalyRadarView, and SquareView', async () => {
    const user = userEvent.setup();
    const snap = makeSnapshot('pid-9', '键盘带单员');
    const copyBridge = {
      ...defaultBridge,
      queryCopyLobby: vi.fn().mockResolvedValue({ total: 0, items: [] }),
      getTraderSnapshot: vi.fn().mockResolvedValue(snap),
    } as unknown as BcmBridge;

    const { unmount: unmountCopy } = render(
      <CopyTradingView
        bridge={copyBridge}
        watched={[
          {
            portfolio_id: 'pid-9',
            nickname: '键盘带单员',
            avatar_url: null,
            tier: 'StandardSilent',
            alerts_enabled: true,
            phone_call_enabled: false,
            added_at_ms: 1,
          },
        ]}
        cachedSnapshots={{ 'pid-9': snap }}
        onRefreshWatched={vi.fn()}
        onCacheSnapshot={vi.fn()}
        onSelectTraderForFutures={vi.fn()}
      />,
    );

    const allTab = screen.getByRole('tab', { name: '全部公域项目' });
    const watchedTab = screen.getByRole('tab', { name: '我的监控 (1)' });
    allTab.focus();
    await user.keyboard('{ArrowRight}');
    expect(watchedTab).toHaveAttribute('aria-selected', 'true');
    const traderLinkBtn = await screen.findByRole('button', { name: '键盘带单员 →' });
    expect(traderLinkBtn.tagName).toBe('BUTTON');
    unmountCopy();

    const { unmount: unmountDetail } = render(
      <LeadTraderDetailView
        snapshot={snap}
        timeRange="30D"
        onChangeTimeRange={vi.fn()}
        watchedRecord={undefined}
        onUpsertWatch={vi.fn().mockResolvedValue(undefined)}
        onRemoveWatch={vi.fn().mockResolvedValue(undefined)}
        onBack={vi.fn()}
        onJumpToFuturesChart={vi.fn()}
      />,
    );
    const posTab = screen.getByRole('tab', { name: /仓位 \(1/ });
    const tlTab = screen.getByRole('tab', { name: /操作时间线/ });
    posTab.focus();
    await user.keyboard('{ArrowRight}');
    expect(tlTab).toHaveAttribute('aria-selected', 'true');
    unmountDetail();

    const overview = makeDerivativesOverview();
    const radarBridge: BcmBridge = {
      ...defaultBridge,
      getDerivativesOverview: vi.fn().mockResolvedValue(overview),
      onDerivativesOverviewUpdated: vi.fn().mockResolvedValue(() => {}),
    };
    const { unmount: unmountRadar } = render(
      <AnomalyRadarView
        bridge={radarBridge}
        activeSymbol="BTCUSDT"
        elfItems={[]}
        liveLiqs={[]}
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
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        initialBtcOverview={overview}
      />,
    );

    const oiChart = await screen.findByLabelText('合约持仓量 (OI) 趋势图');
    await waitFor(() => expect(radarBridge.getDerivativesOverview).toHaveBeenCalled());
    expect(oiChart).toHaveAttribute('tabindex', '0');
    oiChart.focus();
    await user.keyboard('{ArrowRight}');
    expect(screen.getByRole('status')).toHaveTextContent('$19.00B');
    await user.keyboard('{ArrowRight}');
    expect(screen.getByRole('status')).toHaveTextContent('$19.60B');

    const dashTab = screen.getByRole('tab', { name: '衍生品与短线精灵同屏' });
    const rulesTab = screen.getByRole('tab', { name: /电话预警与异动阈值/ });
    dashTab.focus();
    await user.keyboard('{ArrowRight}');
    expect(rulesTab).toHaveAttribute('aria-selected', 'true');
    unmountRadar();

    render(
      <SquareView
        bridge={{
          ...defaultBridge,
          querySquareFeed: vi.fn().mockResolvedValue({ posts: [], has_more: false }),
          listWatchedSquareCreators: vi.fn().mockResolvedValue([]),
          listSquareBookmarks: vi.fn().mockResolvedValue([]),
        }}
        watchedCreators={[]}
        bookmarks={[]}
        cachedPosts={[]}
        liveNewPosts={[]}
        onRefreshWatchedCreators={vi.fn()}
        onRefreshBookmarks={vi.fn()}
        onJumpToFuturesChart={vi.fn()}
      />,
    );
    const desktopTablist = await screen.findByRole('tablist', { name: '币安广场导航分区' });
    const discoverTab = within(desktopTablist).getByRole('tab', { name: '发现' });
    const newsTab = within(desktopTablist).getByRole('tab', { name: '新闻' });
    expect(discoverTab).toHaveAttribute('aria-selected', 'true');
    expect(newsTab).toHaveAttribute('aria-selected', 'false');

    discoverTab.focus();
    await user.keyboard('{ArrowDown}');
    expect(within(desktopTablist).getByRole('tab', { name: /监控博主/ })).toHaveAttribute(
      'aria-selected',
      'true',
    );

    const mobileTablist = document.querySelector('.sq-mobile-tabs') as HTMLElement;
    expect(mobileTablist).toHaveAttribute('role', 'tablist');
    const mobileTabs = mobileTablist.querySelectorAll('[role="tab"]');
    expect(mobileTabs).toHaveLength(4);
    expect(mobileTabs[1]).toHaveAttribute('aria-selected', 'true');
  }, 15_000);

  it('ignores hidden/display-none search inputs in tryFocusSearchInput so Ctrl+K and / are not swallowed (#491)', () => {
    const wrapper = document.createElement('div');
    wrapper.style.display = 'none';
    const hiddenInput = document.createElement('input');
    wrapper.appendChild(hiddenInput);
    document.body.appendChild(wrapper);
    try {
      const evCtrlK = new KeyboardEvent('keydown', { key: 'k', ctrlKey: true, cancelable: true });
      expect(tryFocusSearchInput(evCtrlK, hiddenInput)).toBe(false);
      expect(evCtrlK.defaultPrevented).toBe(false);
      expect(hiddenInput).not.toHaveFocus();

      const evSlash = new KeyboardEvent('keydown', { key: '/', cancelable: true });
      expect(tryFocusSearchInput(evSlash, hiddenInput)).toBe(false);
      expect(evSlash.defaultPrevented).toBe(false);
    } finally {
      wrapper.remove();
    }
  });

  it('traps Shift+Tab and Tab when focus rests on the modal container itself (#489)', () => {
    const outer = document.createElement('button');
    outer.textContent = '外部按钮';
    const dialog = document.createElement('div');
    dialog.tabIndex = -1;
    const first = document.createElement('button');
    first.textContent = '首个';
    const last = document.createElement('button');
    last.textContent = '末个';
    dialog.append(first, last);
    document.body.append(outer, dialog);
    try {
      dialog.focus();
      expect(document.activeElement).toBe(dialog);

      const shiftTab = new KeyboardEvent('keydown', {
        key: 'Tab',
        shiftKey: true,
        bubbles: true,
        cancelable: true,
      });
      trapFocusKeyDown(shiftTab, dialog);
      expect(shiftTab.defaultPrevented).toBe(true);
      expect(document.activeElement).toBe(last);

      dialog.focus();
      const fwdTab = new KeyboardEvent('keydown', {
        key: 'Tab',
        bubbles: true,
        cancelable: true,
      });
      trapFocusKeyDown(fwdTab, dialog);
      expect(fwdTab.defaultPrevented).toBe(true);
      expect(document.activeElement).toBe(first);
    } finally {
      outer.remove();
      dialog.remove();
    }
  });

  it('manages focus and Escape precedence for NotificationAndNetDrawer update confirmation alertdialog (#489)', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    const onInstallUpdate = vi.fn().mockResolvedValue(undefined);
    function UpdateDrawerHarness() {
      const [open, setOpen] = useState(true);
      return (
        <NotificationAndNetDrawer
          open={open}
          initialTab="update"
          onClose={() => {
            onClose();
            setOpen(false);
          }}
          settings={TEST_SETTINGS}
          onSaveSettings={vi.fn().mockResolvedValue(undefined)}
          bridge={defaultBridge}
          initialEndpoints={[]}
          onEndpointsUpdated={vi.fn()}
          updateInfo={{
            supported: true,
            current_version: '0.5.29',
            latest_version: '0.5.30',
            update_available: true,
            release_notes: '修复焦点问题',
            published_at: null,
            release_url: 'https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.30',
          }}
          onInstallUpdate={onInstallUpdate}
        />
      );
    }

    render(<UpdateDrawerHarness />);
    const drawer = await screen.findByRole('dialog', { name: '通知与网络配置抽屉' });
    const installBtn = within(drawer).getByRole('button', { name: '立即在线更新并重启' });
    installBtn.focus();
    await user.click(installBtn);

    const confirmBox = await within(drawer).findByRole('alertdialog', { name: '确认安装更新' });
    expect(confirmBox.contains(document.activeElement)).toBe(true);

    // Tab stays trapped inside the alertdialog while open
    await user.tab();
    expect(confirmBox.contains(document.activeElement)).toBe(true);
    await user.tab({ shift: true });
    expect(confirmBox.contains(document.activeElement)).toBe(true);

    // First Escape closes only the confirm alertdialog, keeps drawer open, and restores focus
    await user.keyboard('{Escape}');
    expect(within(drawer).queryByRole('alertdialog', { name: '确认安装更新' })).not.toBeInTheDocument();
    expect(screen.getByRole('dialog', { name: '通知与网络配置抽屉' })).toBeInTheDocument();
    expect(onClose).not.toHaveBeenCalled();
    expect(within(drawer).getByRole('button', { name: '立即在线更新并重启' })).toHaveFocus();

    // Reopen and cancel -> restores focus to trigger button
    await user.click(within(drawer).getByRole('button', { name: '立即在线更新并重启' }));
    const confirmBox2 = await within(drawer).findByRole('alertdialog', { name: '确认安装更新' });
    await user.click(within(confirmBox2).getByRole('button', { name: '取消' }));
    expect(within(drawer).getByRole('button', { name: '立即在线更新并重启' })).toHaveFocus();

    // Confirm install -> keeps focus inside drawer (not dropped to document.body)
    await user.click(within(drawer).getByRole('button', { name: '立即在线更新并重启' }));
    const confirmBox3 = await within(drawer).findByRole('alertdialog', { name: '确认安装更新' });
    await user.click(within(confirmBox3).getByRole('button', { name: '确认下载并安装' }));
    expect(onInstallUpdate).toHaveBeenCalledTimes(1);
    expect(drawer.contains(document.activeElement)).toBe(true);
    expect(document.activeElement).not.toBe(document.body);

    // Second Escape when no alertdialog is open closes the drawer
    await user.keyboard('{Escape}');
    expect(onClose).toHaveBeenCalledTimes(1);
  }, 15_000);

  it('keeps focus in CopyTradingView after confirming unwatch and restores focus across list/detail transitions (#489)', async () => {
    const user = userEvent.setup();
    const snap = makeSnapshot('5108371059752839168', '焦点测试带单员');
    const lobbyItem = {
      portfolio_id: snap.portfolio_id,
      nickname: snap.nickname,
      avatar_url: null,
      current_copy_count: 100,
      max_copy_count: 200,
      roi: 35,
      pnl: 12000,
      aum: 100000,
      mdd: 8.5,
      sharp_ratio: 1.9,
      win_rate: 72,
      tags: [],
      sparkline: [
        { timestamp_ms: 1, value: 0 },
        { timestamp_ms: 2, value: 35 },
      ],
    };
    function CopyHarness() {
      const [watched, setWatched] = useState<WatchedTraderRecord[]>([
        {
          portfolio_id: snap.portfolio_id,
          nickname: snap.nickname,
          avatar_url: null,
          tier: 'StandardSilent',
          alerts_enabled: true,
          phone_call_enabled: false,
          added_at_ms: 1,
        },
      ]);
      const copyBridge = {
        ...defaultBridge,
        queryCopyLobby: vi.fn().mockResolvedValue({ total: 1, items: [lobbyItem] }),
        getTraderSnapshot: vi.fn().mockResolvedValue(snap),
        removeWatchedTrader: vi.fn().mockImplementation(async (pid: string) => {
          const next = watched.filter((w) => w.portfolio_id !== pid);
          setWatched(next);
          return next;
        }),
      } as unknown as BcmBridge;
      return (
        <CopyTradingView
          bridge={copyBridge}
          watched={watched}
          cachedSnapshots={{ [snap.portfolio_id]: snap }}
          onRefreshWatched={setWatched}
          onCacheSnapshot={vi.fn()}
          onSelectTraderForFutures={vi.fn()}
        />
      );
    }

    render(<CopyHarness />);
    const unwatchBtn = await screen.findByRole('button', {
      name: `已监控 ${snap.nickname}，点击取消监控`,
    });
    await user.click(unwatchBtn);
    const confirmRemoveBtn = await screen.findByRole('button', {
      name: `确认移除 ${snap.nickname}`,
    });
    await user.click(confirmRemoveBtn);

    const rejoinBtn = await screen.findByRole('button', { name: `加入监控 ${snap.nickname}` });
    await waitFor(() => {
      expect(document.activeElement).toBe(rejoinBtn);
    });

    const detailBtn = screen.getByRole('button', { name: `穿透详情 ${snap.nickname}` });
    await user.click(detailBtn);
    const backBtn = await screen.findByTestId('ct-back-to-list');
    await waitFor(() => {
      expect(document.activeElement).toBe(backBtn);
    });

    await user.click(backBtn);
    const restoredDetailBtn = await screen.findByRole('button', {
      name: `穿透详情 ${snap.nickname}`,
    });
    await waitFor(() => {
      expect(document.activeElement).toBe(restoredDetailBtn);
    });
  }, 15_000);

  it('moves focus to back button on SquareView post detail open and restores feed card focus on return (#489)', async () => {
    const user = userEvent.setup();
    const post = {
      ...DEMO_SQUARE_POSTS[0],
      id: 'sq-focus-489',
      author_id: 'author-489',
      author_name: '广场焦点博主',
      author_avatar: null,
      author_verified: true,
      username: 'sqfocus',
      title: '焦点返回测试帖',
      body: '测试进入详情页后聚焦返回按钮，返回后聚焦帖子卡片。',
      published_at_sec: 1796425200,
      comment_count: 2,
      like_count: 10,
      quote_count: 1,
      view_count: 100,
      is_long_article: false,
      images: [],
    };
    const sqBridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed: vi.fn().mockResolvedValue({ posts: [post], has_more: false }),
      getSquareComments: vi.fn().mockResolvedValue({ comments: [], has_more: false }),
      listWatchedSquareCreators: vi.fn().mockResolvedValue([]),
      listSquareBookmarks: vi.fn().mockResolvedValue([]),
    };

    render(
      <SquareView
        bridge={sqBridge}
        watchedCreators={[]}
        bookmarks={[]}
        cachedPosts={[]}
        liveNewPosts={[]}
        onRefreshWatchedCreators={vi.fn()}
        onRefreshBookmarks={vi.fn()}
        onJumpToFuturesChart={vi.fn()}
      />,
    );

    const openDetailTrigger = await screen.findByRole('button', {
      name: `查看评论 (${post.comment_count})`,
    });
    openDetailTrigger.focus();
    await user.keyboard('{Enter}');

    const backBtn = await screen.findByRole('button', { name: '← 返回广场' });
    await waitFor(() => {
      expect(document.activeElement).toBe(backBtn);
    });

    await user.click(backBtn);
    const restoredTrigger = await screen.findByRole('button', {
      name: `查看评论 (${post.comment_count})`,
    });
    await waitFor(() => {
      expect(document.activeElement).toBe(restoredTrigger);
    });
  }, 15_000);

  it('keeps focus inside sibling unwatch/remove controls across CopyTradingView watched table, LeadTraderDetailView, and SquareView sidebar (#489)', async () => {
    const user = userEvent.setup();
    const snap = makeSnapshot('5108371059752839168', '监控表格带单员');
    function SiblingCopyHarness() {
      const [watched, setWatched] = useState<WatchedTraderRecord[]>([
        {
          portfolio_id: snap.portfolio_id,
          nickname: snap.nickname,
          avatar_url: null,
          tier: 'StandardSilent',
          alerts_enabled: true,
          phone_call_enabled: false,
          added_at_ms: 1,
        },
      ]);
      const bridge = {
        ...defaultBridge,
        queryCopyLobby: vi.fn().mockResolvedValue({ total: 0, items: [] }),
        getTraderSnapshot: vi.fn().mockResolvedValue(snap),
        upsertWatchedTrader: vi.fn().mockImplementation(async (rec: WatchedTraderRecord) => {
          const next = [rec];
          setWatched(next);
          return next;
        }),
        removeWatchedTrader: vi.fn().mockImplementation(async (pid: string) => {
          const next = watched.filter((w) => w.portfolio_id !== pid);
          setWatched(next);
          return next;
        }),
      } as unknown as BcmBridge;
      return (
        <CopyTradingView
          bridge={bridge}
          watched={watched}
          cachedSnapshots={{ [snap.portfolio_id]: snap }}
          onRefreshWatched={setWatched}
          onCacheSnapshot={vi.fn()}
          onSelectTraderForFutures={vi.fn()}
        />
      );
    }

    const { unmount: unmountCopy } = render(<SiblingCopyHarness />);
    await user.click(screen.getByRole('tab', { name: '我的监控 (1)' }));
    await user.click(await screen.findByRole('button', { name: `取消监控 ${snap.nickname}` }));
    await user.click(await screen.findByRole('button', { name: `确认移除 ${snap.nickname}` }));
    const goPickBtn = await screen.findByRole('button', { name: '去公域榜单挑选' });
    await waitFor(() => {
      expect(document.activeElement).toBe(goPickBtn);
    });
    unmountCopy();

    function DetailWatchHarness() {
      const [rec, setRec] = useState<WatchedTraderRecord | undefined>(undefined);
      return (
        <LeadTraderDetailView
          snapshot={snap}
          timeRange="30D"
          onChangeTimeRange={vi.fn()}
          watchedRecord={rec}
          onUpsertWatch={async (tier, phone) => {
            setRec({
              portfolio_id: snap.portfolio_id,
              nickname: snap.nickname,
              avatar_url: null,
              tier,
              alerts_enabled: true,
              phone_call_enabled: phone,
              added_at_ms: 1,
            });
          }}
          onRemoveWatch={async () => {
            setRec(undefined);
          }}
          onBack={vi.fn()}
          onJumpToFuturesChart={vi.fn()}
        />
      );
    }
    const { unmount: unmountDetail } = render(<DetailWatchHarness />);
    await user.click(screen.getByRole('button', { name: '加入重点监控 (1s)' }));
    const tierBtn = await screen.findByRole('button', { name: '重点监控中 (1s)' });
    await waitFor(() => {
      expect(document.activeElement).toBe(tierBtn);
    });
    await user.click(screen.getByRole('button', { name: '取消监控' }));
    await user.click(screen.getByRole('button', { name: '确认移除' }));
    const rejoinBtn = await screen.findByRole('button', { name: '加入重点监控 (1s)' });
    await waitFor(() => {
      expect(document.activeElement).toBe(rejoinBtn);
    });
    unmountDetail();

    function SquareSidebarHarness() {
      const [creators, setCreators] = useState<WatchedSquareCreatorRecord[]>([
        {
          author_id: 'sq-creator-1',
          author_name: '作者一号',
          username: '',
          avatar_url: null,
          alerts_enabled: true,
          phone_call_enabled: false,
          last_seen_post_id: null,
          last_seen_post_ts: 0,
          added_at_ms: 1,
        },
      ]);
      const sqBridge: BcmBridge = {
        ...defaultBridge,
        querySquareFeed: vi.fn().mockResolvedValue({ posts: [], has_more: false }),
        listWatchedSquareCreators: vi.fn().mockResolvedValue(creators),
        listSquareBookmarks: vi.fn().mockResolvedValue([]),
        removeWatchedSquareCreator: vi.fn().mockImplementation(async (aid: string) => {
          const next = creators.filter((c) => c.author_id !== aid);
          setCreators(next);
          return next;
        }),
      };
      return (
        <SquareView
          bridge={sqBridge}
          watchedCreators={creators}
          bookmarks={[]}
          cachedPosts={[]}
          liveNewPosts={[]}
          onRefreshWatchedCreators={setCreators}
          onRefreshBookmarks={vi.fn()}
          onJumpToFuturesChart={vi.fn()}
        />
      );
    }
    render(<SquareSidebarHarness />);
    await user.click(await screen.findByRole('button', { name: /移除监控博主/ }));
    await user.click(await screen.findByRole('button', { name: /确认移除监控博主/ }));
    const manualInput = await screen.findByLabelText('广场作者 ID 或用户名');
    await waitFor(() => {
      expect(document.activeElement).toBe(manualInput);
    });
  }, 15_000);

  it('removes nested-interactive role="button" from cards, deduplicates table row Tab stops, and exposes landmarks, aria-pressed, aria-current, contextual labels, and % slider labels (#492)', async () => {
    const snap = makeSnapshot('pid-492', '无障碍测试员');
    const copyBridge = {
      ...defaultBridge,
      queryCopyLobby: vi.fn().mockResolvedValue({
        total: 1,
        items: [
          {
            portfolio_id: 'pid-492',
            nickname: '无障碍测试员',
            avatar_url: null,
            status: 'Active',
            position_show: true,
            current_copy_count: 10,
            max_copy_count: 100,
            aum: 50000,
            roi: 25,
            pnl: 5000,
            mdd: 5,
            sharp_ratio: 2.1,
            win_rate: 70,
            tags: [],
            sparkline: [],
          },
        ],
      }),
      getTraderSnapshot: vi.fn().mockResolvedValue(snap),
    } as unknown as BcmBridge;

    const { container: ctContainer, unmount: unmountCt } = render(
      <CopyTradingView
        bridge={copyBridge}
        watched={[]}
        cachedSnapshots={{}}
        onRefreshWatched={vi.fn()}
        onCacheSnapshot={vi.fn()}
        onSelectTraderForFutures={vi.fn()}
      />,
    );
    await screen.findByText('无障碍测试员');
    expect(ctContainer.querySelector('main.ct-container')).toBeInTheDocument();
    expect(within(ctContainer).getByRole('heading', { level: 1 })).toBeInTheDocument();
    const ctCard = ctContainer.querySelector('.ct-card') as HTMLElement;
    expect(ctCard).not.toHaveAttribute('role', 'button');
    expect(ctCard).not.toHaveAttribute('tabindex');
    unmountCt();

    const overview = makeDerivativesOverview();
    overview.funding_top_positive = [
      {
        symbol: 'BTCUSDT',
        funding_rate_pct: 0.05,
        funding_interval_hours: 8,
        mark_price: 96000,
        index_price: 95990,
        annualized_pct: 54.75,
        next_funding_time_ms: 1796428800000,
      },
    ];
    const radarBridge: BcmBridge = {
      ...defaultBridge,
      getDerivativesOverview: vi.fn().mockResolvedValue(overview),
      onDerivativesOverviewUpdated: vi.fn().mockResolvedValue(() => {}),
    };
    const { container: arContainer, unmount: unmountAr } = render(
      <AnomalyRadarView
        bridge={radarBridge}
        activeSymbol="BTCUSDT"
        elfItems={[
          {
            id: 'elf-492',
            symbol: 'SOLUSDT',
            kind: 'RapidPump',
            is_bullish: true,
            headline: 'SOLUSDT 急速拉升',
            detail: '1m +3.2%',
            price: 180,
            delta_pct: 3.2,
            notional_usdt: 200000,
            phone_triggered: false,
            timestamp_ms: 1796425200000,
          },
        ]}
        liveLiqs={[
          {
            symbol: 'ETHUSDT',
            side: 'SELL',
            price: 3200,
            qty: 100,
            notional_usdt: 320000,
            timestamp_ms: 1796425200000,
          },
        ]}
        rules={[
          {
            id: 'rule-492',
            symbol: 'DOGEUSDT',
            condition: 'CrossAbove',
            target_price: 0.45,
            note: '',
            phone_call_enabled: false,
            one_shot: true,
            enabled: true,
            triggered_at_ms: null,
            created_at_ms: 1796425200000,
          },
        ]}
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
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        initialBtcOverview={overview}
      />,
    );
    await waitFor(() => expect(radarBridge.getDerivativesOverview).toHaveBeenCalled());
    expect(arContainer.querySelector('main.ar-container')).toBeInTheDocument();
    expect(within(arContainer).getByRole('heading', { level: 1 })).toBeInTheDocument();
    const elfCard = arContainer.querySelector('.ar-elf-card-clickable') as HTMLElement;
    expect(elfCard).not.toHaveAttribute('role', 'button');
    expect(elfCard).not.toHaveAttribute('tabindex');
    const fundingSymBtn = within(arContainer).getByRole('button', { name: '切换雷达至 BTCUSDT' });
    expect(fundingSymBtn.closest('tr')).not.toHaveAttribute('tabindex');
    const liqSymBtn = within(arContainer).getByRole('button', { name: '切换雷达至 ETHUSDT' });
    expect(liqSymBtn.closest('tr')).not.toHaveAttribute('tabindex');
    unmountAr();

    const { container: fwContainer, unmount: unmountFw } = render(
      <FuturesWorkspaceView
        bridge={defaultBridge}
        settings={TEST_SETTINGS}
        activeSymbol="BTCUSDT"
        onChangeSymbol={vi.fn()}
        alertHistory={[]}
        watchedTraders={[]}
        traderSnapshots={{}}
        benchmarkTraderId={null}
        onChangeBenchmarkTrader={vi.fn()}
        elfAnomalies={[]}
        btcDerivatives={makeDerivativesOverview()}
        onBtcDerivativesLoaded={vi.fn()}
        bottomTab="watched_positions"
        onChangeBottomTab={vi.fn()}
        onNavigateCopy={vi.fn()}
        onNavigateData={vi.fn()}
        onOpenDrawer={vi.fn()}
      />,
    );
    expect(within(fwContainer).getByRole('heading', { level: 1 })).toBeInTheDocument();
    expect(within(fwContainer).getByRole('button', { name: '跟单比例 25%' })).toBeInTheDocument();
    expect(within(fwContainer).getByRole('button', { name: '跟单比例 100%' })).toBeInTheDocument();
    unmountFw();

    const { container: sqContainer, unmount: unmountSq } = render(
      <SquareView
        bridge={{
          ...defaultBridge,
          querySquareFeed: vi.fn().mockResolvedValue({
            posts: [
              {
                id: 'post-492',
                card_type: 'BUZZ_SHORT',
                is_long_article: false,
                title: null,
                body: '测试广场正文 $BTC',
                author_id: 'uid-492',
                username: 'tester492',
                author_name: '广场测试员',
                author_avatar: null,
                author_verified: false,
                published_at_sec: 1796425200,
                like_count: 1,
                comment_count: 2,
                quote_count: 0,
                view_count: 100,
                images: [],
                coin_tags: [],
                futures_shares: [],
                quoted_post: null,
                link_url: null,
              },
            ],
            has_more: false,
          }),
          listWatchedSquareCreators: vi.fn().mockResolvedValue([]),
          listSquareBookmarks: vi.fn().mockResolvedValue([]),
        }}
        watchedCreators={[
          {
            author_id: 'uid-watch-1',
            username: 'w1',
            author_name: '已监控作者A',
            avatar_url: null,
            alerts_enabled: true,
            phone_call_enabled: false,
            last_seen_post_id: null,
            last_seen_post_ts: 0,
            added_at_ms: 1,
          },
        ]}
        bookmarks={[]}
        cachedPosts={[]}
        liveNewPosts={[]}
        onRefreshWatchedCreators={vi.fn()}
        onRefreshBookmarks={vi.fn()}
        onJumpToFuturesChart={vi.fn()}
      />,
    );
    await within(sqContainer).findByText(/测试广场正文/);
    expect(within(sqContainer).getByRole('heading', { level: 1 })).toBeInTheDocument();
    const article = sqContainer.querySelector('article.sq-post-card') as HTMLElement;
    expect(article).not.toHaveAttribute('role', 'button');
    expect(article).not.toHaveAttribute('tabindex');
    expect(within(sqContainer).getAllByRole('button', { name: /监控博主 广场测试员/ }).length).toBeGreaterThanOrEqual(1);
    expect(within(sqContainer).getByRole('button', { name: /移除监控博主 已监控作者A/ })).toBeInTheDocument();
    const allCoinChips = within(sqContainer).getAllByRole('button', { name: '全部' });
    expect(allCoinChips[0]).toHaveAttribute('aria-pressed', 'true');
    unmountSq();

    const baseStrategyState = await defaultBridge.getStrategyState();
    const strategyReports = await defaultBridge.compareStrategyPresets('BTCUSDT', '1h');
    const { container: asContainer, unmount: unmountAs } = render(
      <AutoStrategyView
        bridge={{
          ...defaultBridge,
          getStrategyState: vi.fn().mockResolvedValue(baseStrategyState),
          getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
        }}
        initialCache={{
          state: null,
          secretStatus: null,
          reports: strategyReports.slice(0, 2),
          selectedReportPreset: strategyReports[0].preset,
          btSymbol: 'BTCUSDT',
          btInterval: '1h',
        }}
      />,
    );
    expect(asContainer.querySelector('main.as-container')).toBeInTheDocument();
    const activeRow = await within(asContainer).findByLabelText(
      `查看 ${strategyReports[0].preset_label} 策略曲线与模拟成交`,
    );
    expect(activeRow).toHaveAttribute('aria-current', 'true');
    unmountAs();
  }, 15_000);
});
