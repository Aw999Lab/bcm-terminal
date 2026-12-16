import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { defaultBridge } from '../bridge/client';
import type { BcmBridge, DerivativesOverview, RuntimeProfileInfo, SquarePost, TraderFullSnapshot, WatchedTraderRecord } from '../bridge/types';
import tokensCssRaw from '../design-system/tokens.css?raw';
import * as clipboardUtils from '../utils/clipboard';
import { getProfileScopedStorageKey } from '../utils/storageNamespace';
import anomalyRadarCssRaw from './anomaly-radar/anomalyRadar.css?raw';
import { AnomalyRadarView } from './anomaly-radar/AnomalyRadarView';
import copyTradingCssRaw from './copy-trading/copyTrading.css?raw';
import { LeadTraderDetailView } from './copy-trading/LeadTraderDetailView';
import { FuturesWorkspaceView } from './futures/FuturesWorkspaceView';
import squareCssRaw from './square/square.css?raw';
import { SquareView } from './square/SquareView';

function makeTraderSnapshot(portfolioId: string, nickname: string): TraderFullSnapshot {
  return {
    portfolio_id: portfolioId,
    nickname,
    avatar_url: null,
    status: 'Active',
    position_show: true,
    time_range: '30D',
    current_copy_count: 50,
    max_copy_count: 200,
    total_copy_count: 100,
    close_lead_count: 1,
    aum_usdt: 100_000,
    copy_aum_usdt: 80_000,
    margin_balance_usdt: 20_000,
    copier_pnl_usdt: 5_000,
    profit_sharing_rate: 10,
    min_copy_usdt: 100,
    roi_30d: 45,
    pnl_30d: 9_000,
    mdd_30d: 8,
    win_rate_30d: 68,
    sharp_ratio: 1.9,
    win_orders: 12,
    total_orders: 18,
    tags: [],
    roi_curve: [],
    coin_preferences: [{ asset: 'BTC', ratio_pct: 100 }],
    leverage_summary: {
      static_wallet_usdt: 20_000,
      dynamic_equity_usdt: 20_000,
      total_notional_usdt: 60_000,
      total_unrealized_pnl_usdt: 0,
      nominal_leverage: 3,
      effective_leverage: 3,
    },
    positions: [
      {
        symbol: 'BTCUSDT',
        side: 'Long',
        qty: 0.5,
        entry_price: 95_000,
        mark_price: 96_000,
        unrealized_pnl: 500,
        roe_pct: 10,
        leverage: 10,
        leverage_inferred: false,
        is_hidden_penetrated: false,
      },
    ],
    timeline: [],
    recent_orders: [],
    position_history: [],
    fetched_at_ms: Date.now(),
  };
}

function makeDerivativesOverview(): DerivativesOverview {
  const now = Date.now();
  return {
    symbol: 'BTCUSDT',
    period: '5m',
    mark_price: 96_000,
    index_price: 95_990,
    funding_rate_pct: 0.01,
    funding_interval_hours: 8,
    annualized_pct: 10.95,
    next_funding_time_ms: now + 3_600_000,
    current_oi_usdt: 4_800_000_000,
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
    oi_series: [],
    top_ls_series: [],
    taker_vol_series: [],
    liquidation_bands: [],
    funding_top_positive: [
      {
        symbol: 'BTCUSDT',
        funding_rate_pct: 0.05,
        funding_interval_hours: 8,
        mark_price: 96_000,
        index_price: 95_990,
        annualized_pct: 54.75,
        next_funding_time_ms: now + 3_600_000,
      },
    ],
    funding_top_negative: [],
    recent_liquidations: [
      {
        symbol: 'ETHUSDT',
        side: 'SELL',
        price: 3_200,
        qty: 100,
        notional_usdt: 320_000,
        timestamp_ms: now - 1_000,
      },
    ],
    coinglass_api_enhanced: false,
    fetched_at_ms: now,
  };
}

describe('Issue #611 & #571 regression suite', () => {
  afterEach(() => {
    vi.restoreAllMocks();
    vi.useRealTimers();
    window.localStorage?.clear();
  });

  it('(#611-1) removes dead card :focus-visible CSS rules and aligns clickable table rows without dead focus-visible styles', async () => {
    expect(copyTradingCssRaw).not.toContain('.ct-card:focus-visible');
    expect(anomalyRadarCssRaw).not.toContain('.ar-elf-card-clickable:focus-visible');
    expect(squareCssRaw).not.toContain('.sq-post-card:focus-visible');

    expect(tokensCssRaw).toMatch(/\.bn-tbl-row-clickable\s*\{[^}]*cursor:\s*pointer;/s);
    expect(tokensCssRaw).not.toContain('.bn-tbl-row-clickable:focus-visible');

    const overview = makeDerivativesOverview();
    const arBridge: BcmBridge = {
      ...defaultBridge,
      getDerivativesOverview: vi.fn().mockResolvedValue(overview),
      onDerivativesOverviewUpdated: vi.fn().mockResolvedValue(() => {}),
    };
    const { container: arContainer, unmount: unmountAr } = render(
      <AnomalyRadarView
        bridge={arBridge}
        activeSymbol="BTCUSDT"
        elfItems={[]}
        liveLiqs={overview.recent_liquidations}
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
    await waitFor(() => expect(arBridge.getDerivativesOverview).toHaveBeenCalled());
    const fundingRow = within(arContainer)
      .getByRole('button', { name: '切换雷达至 BTCUSDT' })
      .closest('tr');
    const liqRow = within(arContainer)
      .getByRole('button', { name: '切换雷达至 ETHUSDT' })
      .closest('tr');
    expect(fundingRow).toHaveClass('bn-tbl-row-clickable');
    expect(fundingRow).not.toHaveClass('bn-tbl-row-interactive');
    expect(liqRow).toHaveClass('bn-tbl-row-clickable');
    expect(liqRow).not.toHaveClass('bn-tbl-row-interactive');
    unmountAr();

    const snap = makeTraderSnapshot('pid-611', '表格带单员');
    const watched: WatchedTraderRecord[] = [
      {
        portfolio_id: 'pid-611',
        nickname: '表格带单员',
        avatar_url: null,
        tier: 'VipSubSecond',
        alerts_enabled: true,
        phone_call_enabled: false,
        added_at_ms: 1_796_000_000_000,
      },
    ];
    const baseSettings = await defaultBridge.getSettings();
    const { container: fwContainer, unmount: unmountFw } = render(
      <FuturesWorkspaceView
        bridge={defaultBridge}
        settings={baseSettings}
        activeSymbol="BTCUSDT"
        onChangeSymbol={vi.fn()}
        alertHistory={[]}
        watchedTraders={watched}
        traderSnapshots={{ 'pid-611': snap }}
        benchmarkTraderId="pid-611"
        onChangeBenchmarkTrader={vi.fn()}
        elfAnomalies={[]}
        btcDerivatives={overview}
        onBtcDerivativesLoaded={vi.fn()}
        bottomTab="watched_positions"
        onChangeBottomTab={vi.fn()}
        onNavigateCopy={vi.fn()}
        onNavigateData={vi.fn()}
        onOpenDrawer={vi.fn()}
      />,
    );
    const traderSymBtn = await within(fwContainer).findByRole('button', {
      name: '切换至 BTCUSDT 并对标 表格带单员',
    });
    const watchedRow = traderSymBtn.closest('tr');
    expect(watchedRow).toHaveClass('bn-tbl-row-clickable');
    expect(watchedRow).not.toHaveClass('bn-tbl-row-interactive');
    expect(traderSymBtn.style.textOverflow).toBe('ellipsis');
    expect(traderSymBtn.style.padding).toBe('3px 0px');
    unmountFw();
  }, 15_000);

  it('(#611-1b) provides explicit keyboard-accessible 详情 button on non-truncated Square short posts', async () => {
    const user = userEvent.setup();
    const shortPost: SquarePost = {
      id: 'short-post-611',
      card_type: 'BUZZ_SHORT',
      is_long_article: false,
      title: null,
      body: '短帖正文内容，无需折叠。',
      author_id: 'uid-short-611',
      username: 'short611',
      author_name: '短帖作者',
      author_avatar: null,
      author_verified: false,
      author_verification_type: 0,
      published_at_sec: 1_796_425_200,
      like_count: 3,
      comment_count: 0,
      quote_count: 0,
      share_count: 0,
      view_count: 42,
      images: [],
      coin_tags: [],
      hashtags: [],
      futures_share: null,
      quote_post: null,
      web_link: null,
    };
    const bridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed: vi.fn().mockResolvedValue({ posts: [shortPost], has_more: false }),
      getSquareComments: vi.fn().mockResolvedValue({ comments: [], has_more: false }),
      listWatchedSquareCreators: vi.fn().mockResolvedValue([]),
      listSquareBookmarks: vi.fn().mockResolvedValue([]),
    };

    render(
      <SquareView
        bridge={bridge}
        watchedCreators={[]}
        bookmarks={[]}
        cachedPosts={[]}
        liveNewPosts={[]}
        onRefreshWatchedCreators={vi.fn()}
        onRefreshBookmarks={vi.fn()}
        onJumpToFuturesChart={vi.fn()}
      />,
    );

    await screen.findByText('短帖正文内容，无需折叠。');
    const detailBtn = screen.getByRole('button', { name: '查看帖子详情：短帖作者' });
    detailBtn.focus();
    await user.keyboard('{Enter}');
    expect(await screen.findByRole('button', { name: '← 返回广场' })).toBeInTheDocument();
  }, 15_000);

  it('(#611-2) guards FuturesWorkspaceView copy suggested qty against async races and post-unmount updates', async () => {
    let resolveFirst!: (ok: boolean) => void;
    let resolveSecond!: (ok: boolean) => void;
    const copySpy = vi
      .spyOn(clipboardUtils, 'copyTextToClipboard')
      .mockImplementationOnce(() => new Promise<boolean>((r) => { resolveFirst = r; }))
      .mockImplementationOnce(() => new Promise<boolean>((r) => { resolveSecond = r; }))
      .mockImplementationOnce(() => new Promise<boolean>(() => {}));

    const baseSettings = await defaultBridge.getSettings();
    const overview = makeDerivativesOverview();
    const snap = makeTraderSnapshot('pid-copy-race', '算仓对标员');
    const { unmount } = render(
      <FuturesWorkspaceView
        bridge={defaultBridge}
        settings={baseSettings}
        activeSymbol="BTCUSDT"
        onChangeSymbol={vi.fn()}
        alertHistory={[]}
        watchedTraders={[
          {
            portfolio_id: 'pid-copy-race',
            nickname: '算仓对标员',
            avatar_url: null,
            tier: 'VipSubSecond',
            alerts_enabled: true,
            phone_call_enabled: false,
            added_at_ms: 1_796_000_000_000,
          },
        ]}
        traderSnapshots={{ 'pid-copy-race': snap }}
        benchmarkTraderId="pid-copy-race"
        onChangeBenchmarkTrader={vi.fn()}
        elfAnomalies={[]}
        btcDerivatives={overview}
        onBtcDerivativesLoaded={vi.fn()}
        bottomTab="watched_positions"
        onChangeBottomTab={vi.fn()}
        onNavigateCopy={vi.fn()}
        onNavigateData={vi.fn()}
        onOpenDrawer={vi.fn()}
      />,
    );

    const copyBtn = await screen.findByRole('button', { name: '复制建议开仓数量' });
    fireEvent.click(copyBtn);
    fireEvent.click(copyBtn);
    expect(copySpy).toHaveBeenCalledTimes(2);

    // Second request resolves true first
    await act(async () => {
      resolveSecond(true);
    });
    expect(copyBtn).toHaveTextContent('已复制');

    // Stale first request resolves false later: must NOT overwrite newer '已复制' state
    await act(async () => {
      resolveFirst(false);
    });
    expect(copyBtn).toHaveTextContent('已复制');

    // Pending third click unmounted before resolution must not throw or leak
    fireEvent.click(copyBtn);
    unmount();
  }, 15_000);

  it('(#611-3) expands ::after hit areas (>=24px) on tablet (768-1024px) and desktop small buttons without changing visual styles', () => {
    // Base CSS defines ::after hit areas for inline link/footer/timeframe/tiny buttons
    for (const selector of [
      '.bn-footer-btn::after',
      '.ct-trader-link-btn::after',
      '.ar-sym-btn::after',
      '.tf-btn::after',
      '.bn-tiny-btn::after',
    ]) {
      expect(tokensCssRaw, `Expected ${selector} in tokens.css`).toContain(selector);
    }
    expect(squareCssRaw).toContain('.sq-expand-btn::after');

    // Tablet media query (max-width: 1024px) expands .bn-tiny-btn::after, .bn-pill-tab::after, .tf-btn::after
    const tabletMatch = tokensCssRaw.match(/@media\s*\(max-width:\s*1024px\)\s*\{([\s\S]*?)\n\}/);
    expect(tabletMatch).not.toBeNull();
    const tabletCss = tabletMatch?.[1] ?? '';
    expect(tabletCss).toMatch(/\.bn-tiny-btn::after,\s*\.bn-pill-tab::after\s*\{[^}]*inset:\s*-6px\s+0;/s);
    expect(tabletCss).toMatch(/\.tf-btn::after\s*\{[^}]*inset:\s*-8px\s+-2px;/s);
  });

  it('(#571) renders dismissible 10s 3-step onboarding strip on first launch (0 watched) and exposes mobile network entry in header', async () => {
    const user = userEvent.setup();
    const origMatchMedia = window.matchMedia;
    window.matchMedia = vi.fn().mockImplementation((query: string) => ({
      matches: query.includes('max-width: 767px'),
      media: query,
      onchange: null,
      addListener: vi.fn(),
      removeListener: vi.fn(),
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }));

    try {
      const baseSettings = await defaultBridge.getSettings();
      let savedSettings = { ...baseSettings, popup_enabled: false };
      const saveSettings = vi.fn(async (next: typeof baseSettings) => {
        savedSettings = next;
      });
      const bridge: BcmBridge = {
        ...defaultBridge,
        getSettings: vi.fn(async () => savedSettings),
        saveSettings,
        listWatchedTraders: vi.fn().mockResolvedValue([]),
        getCachedTraderSnapshots: vi.fn().mockResolvedValue([]),
        getRuntimeProfile: vi.fn().mockResolvedValue({
          profile: null,
          sandbox: false,
          has_tray: false,
          has_alert_overlay: false,
          app_version: '0.5.37',
          db_degraded: false,
        }),
      };

      render(<App bridge={bridge} />);

      // 1) Mobile header always exposes compact network entry even on Futures tab without error
      const netBtn = await screen.findByRole('button', { name: /网络状态：/ });
      expect(netBtn).toBeInTheDocument();

      // 2) Non-blocking 3-step 10s onboarding strip appears when watchedTraders is empty
      const onboarding = await screen.findByTestId('first-run-onboarding-banner');
      expect(onboarding).toHaveTextContent(/选一位带单员/);
      expect(onboarding).toHaveTextContent(/开启弹窗/);
      expect(onboarding).toHaveTextContent(/回 K 线看叠图与算仓/);

      // One-click enable popup inside onboarding strip
      await user.click(within(onboarding).getByRole('button', { name: '一键开启弹窗提醒' }));
      await waitFor(() => {
        expect(saveSettings).toHaveBeenCalledWith(expect.objectContaining({ popup_enabled: true }));
      });
      expect(await within(onboarding).findByText(/已开启弹窗提醒/)).toBeInTheDocument();

      // Dismiss and verify localStorage persistence
      await user.click(within(onboarding).getByRole('button', { name: '不再提示' }));
      expect(screen.queryByTestId('first-run-onboarding-banner')).not.toBeInTheDocument();
      expect(window.localStorage.getItem('bcm.onboarding_dismissed_v1')).toBe('1');
    } finally {
      window.matchMedia = origMatchMedia;
    }
  }, 15_000);

  it('(#571-auto-dismiss) auto-hides and persists onboarding dismissal once user adds first watched trader', async () => {
    const user = userEvent.setup();
    const snap = makeTraderSnapshot('pid-first-571', '首位监控带单员');
    const lobbyPage = {
      total: 1,
      items: [
        {
          portfolio_id: 'pid-first-571',
          nickname: '首位监控带单员',
          avatar_url: null,
          current_copy_count: 50,
          max_copy_count: 200,
          aum: 100_000,
          roi: 45,
          pnl: 9_000,
          mdd: 8,
          sharp_ratio: 1.9,
          win_rate: 68,
          tags: [],
          sparkline: [],
        },
      ],
    };
    let watchedState: WatchedTraderRecord[] = [];
    const bridge: BcmBridge = {
      ...defaultBridge,
      listWatchedTraders: vi.fn(async () => watchedState),
      getCachedTraderSnapshots: vi.fn().mockResolvedValue([]),
      queryCopyLobby: vi.fn().mockResolvedValue(lobbyPage),
      getTraderSnapshot: vi.fn().mockResolvedValue(snap),
      upsertWatchedTrader: vi.fn(async (rec: WatchedTraderRecord) => {
        watchedState = [rec];
        return watchedState;
      }),
      getRuntimeProfile: vi.fn().mockResolvedValue({
        profile: null,
        sandbox: false,
        has_tray: true,
        has_alert_overlay: false,
        app_version: '0.5.37',
        db_degraded: false,
      }),
    };

    render(<App bridge={bridge} />);
    const onboarding = await screen.findByTestId('first-run-onboarding-banner');
    await user.click(within(onboarding).getByRole('button', { name: '打开跟单大厅' }));

    await user.click(await screen.findByRole('button', { name: '加入监控 首位监控带单员' }));
    await waitFor(() => {
      expect(window.localStorage.getItem('bcm.onboarding_dismissed_v1')).toBe('1');
    });

    await user.click(screen.getByRole('button', { name: /^合约$/ }));
    expect(screen.queryByTestId('first-run-onboarding-banner')).not.toBeInTheDocument();
  }, 15_000);

  it('(#611-siblings & #571-profile-race) keeps Square creator pill overflow off <button>, guards LeadTraderDetailView copy race, and scopes onboarding dismissal to named runtimeProfile', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let resolveCopy1!: (ok: boolean) => void;
    let resolveCopy2!: (ok: boolean) => void;
    vi.spyOn(clipboardUtils, 'copyTextToClipboard')
      .mockImplementationOnce(() => new Promise<boolean>((r) => { resolveCopy1 = r; }))
      .mockImplementationOnce(() => new Promise<boolean>((r) => { resolveCopy2 = r; }));

    const snap = makeTraderSnapshot('pid-detail-race', '详情复制测试员');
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
    const copyPidBtn = screen.getByRole('button', { name: /复制/ });
    fireEvent.click(copyPidBtn);
    await act(async () => {
      resolveCopy1(true);
    });
    expect(copyPidBtn).toHaveTextContent('已复制');

    // Advance 1200ms then click again, resolve 2nd copy true -> 1st timer must NOT clear 2nd copy early
    await act(async () => {
      vi.advanceTimersByTime(1200);
    });
    fireEvent.click(copyPidBtn);
    await act(async () => {
      resolveCopy2(true);
    });
    await act(async () => {
      vi.advanceTimersByTime(700);
    });
    expect(copyPidBtn).toHaveTextContent('已复制');
    unmountDetail();
    vi.useRealTimers();

    // Square creator filter pill puts ellipsis overflow on inner <span>, not <button>
    const sqBridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed: vi.fn().mockResolvedValue({ posts: [], has_more: false }),
      listWatchedSquareCreators: vi.fn().mockResolvedValue([
        {
          author_id: 'uid-pill-1',
          username: 'pill1',
          author_name: '超长监控博主名称_ABCDEFGHIJKLMNOPQRSTUVWXYZ',
          avatar_url: null,
          alerts_enabled: true,
          phone_call_enabled: false,
          last_seen_post_id: null,
          last_seen_post_ts: 0,
          added_at_ms: 1,
        },
      ]),
      listSquareBookmarks: vi.fn().mockResolvedValue([]),
    };
    const { unmount: unmountSq } = render(
      <SquareView
        bridge={sqBridge}
        watchedCreators={[
          {
            author_id: 'uid-pill-1',
            username: 'pill1',
            author_name: '超长监控博主名称_ABCDEFGHIJKLMNOPQRSTUVWXYZ',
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
    const watchedTab = (await screen.findAllByRole('tab', { name: /监控博主/ }))[0];
    fireEvent.click(watchedTab);
    const creatorBtn = await screen.findByRole('button', {
      name: '超长监控博主名称_ABCDEFGHIJKLMNOPQRSTUVWXYZ',
    });
    expect(creatorBtn.style.textOverflow).toBe('ellipsis');
    expect(creatorBtn.style.minWidth).toBe('24px');
    unmountSq();

    // Named runtimeProfile resolving AFTER listWatchedTraders must write to profile-scoped key, never default null key
    let resolveProfile!: (prof: {
      profile: string | null;
      sandbox: boolean;
      has_tray: boolean;
      has_alert_overlay: boolean;
      app_version: string;
      db_degraded: boolean;
    }) => void;
    const raceBridge: BcmBridge = {
      ...defaultBridge,
      listWatchedTraders: vi.fn().mockResolvedValue([
        {
          portfolio_id: 'pid-race-571',
          nickname: '带单员Race',
          avatar_url: null,
          tier: 'VipSubSecond',
          alerts_enabled: true,
          phone_call_enabled: false,
          added_at_ms: 1_796_000_000_000,
        },
      ]),
      getCachedTraderSnapshots: vi.fn().mockResolvedValue([]),
      getRuntimeProfile: vi.fn(
        () =>
          new Promise<RuntimeProfileInfo>((r) => {
            resolveProfile = r;
          }),
      ),
    };
    render(<App bridge={raceBridge} />);
    await waitFor(() => {
      expect(raceBridge.listWatchedTraders).toHaveBeenCalled();
    });
    expect(window.localStorage.getItem('bcm.onboarding_dismissed_v1')).toBeNull();
    await act(async () => {
      resolveProfile({
        profile: 'dogfood',
        sandbox: true,
        has_tray: false,
        has_alert_overlay: false,
        app_version: '0.5.37',
        db_degraded: false,
      });
    });
    await waitFor(() => {
      expect(
        window.localStorage.getItem(getProfileScopedStorageKey('bcm.onboarding_dismissed_v1', 'dogfood')),
      ).toBe('1');
    });
    expect(window.localStorage.getItem('bcm.onboarding_dismissed_v1')).toBeNull();
  }, 15_000);
});
