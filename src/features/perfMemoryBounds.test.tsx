import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { defaultBridge } from '../bridge/client';
import { createCoalescedBridge } from '../bridge/requestCoalescer';
import type { BcmBridge, SquarePost, TraderFullSnapshot, WatchedTraderRecord } from '../bridge/types';
import { FuturesWorkspaceView } from './futures/FuturesWorkspaceView';
import { createTickerStore } from '../stores/tickerStore';

function makeTraderSnapshotFixture(
  portfolioId: string,
  nickname: string,
  fetchedAtMs: number,
): TraderFullSnapshot {
  return {
    portfolio_id: portfolioId,
    nickname,
    avatar_url: null,
    status: 'Active',
    position_show: false,
    time_range: '30D',
    current_copy_count: 120,
    max_copy_count: 300,
    total_copy_count: 500,
    close_lead_count: 1,
    aum_usdt: 420000,
    copy_aum_usdt: 260000,
    margin_balance_usdt: 160000,
    copier_pnl_usdt: 52000,
    profit_sharing_rate: 10,
    min_copy_usdt: 100,
    roi_30d: 88.5,
    pnl_30d: 45000,
    mdd_30d: 12.3,
    win_rate_30d: 72.5,
    sharp_ratio: 2.1,
    win_orders: 14,
    total_orders: 19,
    tags: [],
    roi_curve: [
      { timestamp_ms: 1796000000000, value: 0 },
      { timestamp_ms: 1796425200000, value: 88.5 },
    ],
    coin_preferences: [{ asset: 'BTC', ratio_pct: 100 }],
    leverage_summary: {
      static_wallet_usdt: 120000,
      dynamic_equity_usdt: 160000,
      total_notional_usdt: 640000,
      total_unrealized_pnl_usdt: 4000,
      nominal_leverage: 5.33,
      effective_leverage: 4.0,
    },
    positions: [],
    timeline: [],
    recent_orders: [],
    position_history: [],
    fetched_at_ms: fetchedAtMs,
  };
}

function makeSquarePost(id: string): SquarePost {
  return {
    id,
    card_type: 'BUZZ_SHORT',
    is_long_article: false,
    title: null,
    body: `广场动态 ${id} $BTC`,
    author_id: `author-${id}`,
    username: `user_${id}`,
    author_name: `博主_${id}`,
    author_avatar: null,
    author_verified: false,
    author_verification_type: 0,
    published_at_sec: 1796538000,
    images: [],
    coin_tags: [{ code: 'BTC', futures_symbol: 'BTCUSDT', price: null, price_change_pct: null, logo_url: null }],
    hashtags: [],
    futures_share: null,
    quote_post: null,
    like_count: 1,
    comment_count: 0,
    quote_count: 0,
    share_count: 0,
    view_count: 10,
    web_link: null,
  };
}

describe('Performance coalescing, tab TTL reuse, background pause, and memory bounds (#277, #279)', () => {
  it('coalesces startup getDerivativesOverview("BTCUSDT", "5m") into a single call', async () => {
    const baseOv = await defaultBridge.getDerivativesOverview('BTCUSDT', '5m');
    const getDerivativesOverview = vi.fn().mockResolvedValue(baseOv);
    const bridge: BcmBridge = {
      ...defaultBridge,
      getDerivativesOverview,
    };

    render(<App bridge={bridge} />);
    await waitFor(() => {
      expect(screen.getAllByText(/96,420\.5/).length).toBeGreaterThan(0);
    });

    expect(getDerivativesOverview).toHaveBeenCalledTimes(1);
    expect(getDerivativesOverview).toHaveBeenCalledWith('BTCUSDT', '5m');

    // Coalesced bridge forwards force=true bypassing in-flight coalescing while keeping 2-arg calls clean (#601)
    const getDerivativesMock = vi.fn().mockResolvedValue(baseOv);
    const coalesced = createCoalescedBridge({
      ...defaultBridge,
      getDerivativesOverview: getDerivativesMock,
    });
    await Promise.all([
      coalesced.getDerivativesOverview('ETHUSDT', '5m'),
      coalesced.getDerivativesOverview('ETHUSDT', '5m'),
    ]);
    expect(getDerivativesMock).toHaveBeenCalledTimes(1);
    expect(getDerivativesMock).toHaveBeenCalledWith('ETHUSDT', '5m');

    await coalesced.getDerivativesOverview('ETHUSDT', '5m', true);
    expect(getDerivativesMock).toHaveBeenCalledTimes(2);
    expect(getDerivativesMock).toHaveBeenLastCalledWith('ETHUSDT', '5m', true);
  });

  it('skips redundant refetches when switching back to Square, CopyTrading, AnomalyRadar, and AutoStrategy within TTL', async () => {
    const user = userEvent.setup();
    const baseOv = await defaultBridge.getDerivativesOverview('BTCUSDT', '5m');
    const getDerivativesOverview = vi.fn().mockResolvedValue(baseOv);
    const querySquareFeed = vi.fn().mockResolvedValue({
      posts: [makeSquarePost('sq-ttl-1')],
      has_more: false,
      fetched_at_ms: Date.now(),
    });
    const listCachedSquarePosts = vi.fn().mockResolvedValue([makeSquarePost('sq-cached-1')]);
    const lobbyPage = await defaultBridge.queryCopyLobby({
      page_number: 1,
      page_size: 20,
      time_range: '30D',
      data_type: 'PNL',
      nickname: '',
      hide_full: false,
    });
    const queryCopyLobby = vi.fn().mockResolvedValue(lobbyPage);
    const baseStrategyState = await defaultBridge.getStrategyState();
    const getStrategyState = vi.fn().mockResolvedValue(baseStrategyState);
    const baseSecrets = await defaultBridge.getSecretStatus();
    const getSecretStatus = vi.fn().mockResolvedValue(baseSecrets);

    const bridge: BcmBridge = {
      ...defaultBridge,
      getDerivativesOverview,
      querySquareFeed,
      listCachedSquarePosts,
      queryCopyLobby,
      getStrategyState,
      getSecretStatus,
    };

    render(<App bridge={bridge} />);
    await waitFor(() => {
      expect(getDerivativesOverview).toHaveBeenCalledTimes(1);
    });

    // 1) Visit 数据与异动 -> uses fresh BTCUSDT overview without re-fetching
    await user.click(screen.getByRole('button', { name: '数据与异动' }));
    expect(await screen.findByText('BTCUSDT 合约持仓量 (OI)')).toBeInTheDocument();
    expect(getDerivativesOverview).toHaveBeenCalledTimes(1);

    // 2) Visit 广场 -> fetches page 1 once; switch away and back -> skips duplicate querySquareFeed & listCachedSquarePosts
    await user.click(screen.getByRole('button', { name: '广场' }));
    expect(await screen.findByText(/广场动态 sq-ttl-1/)).toBeInTheDocument();
    expect(querySquareFeed).toHaveBeenCalledTimes(1);
    expect(listCachedSquarePosts).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole('button', { name: '合约' }));
    await user.click(screen.getByRole('button', { name: '广场' }));
    expect(await screen.findByText(/广场动态 sq-ttl-1/)).toBeInTheDocument();
    expect(querySquareFeed).toHaveBeenCalledTimes(1);
    expect(listCachedSquarePosts).toHaveBeenCalledTimes(1);

    // 3) Visit 跟单交易 -> fetches default lobby once; switch away and back -> skips duplicate queryCopyLobby
    await user.click(screen.getByRole('button', { name: '跟单交易' }));
    expect(await screen.findByText('合约跟单交易')).toBeInTheDocument();
    await waitFor(() => {
      expect(queryCopyLobby).toHaveBeenCalledTimes(1);
    });
    await user.click(screen.getByRole('button', { name: '合约' }));
    await user.click(screen.getByRole('button', { name: '跟单交易' }));
    expect(await screen.findByText('合约跟单交易')).toBeInTheDocument();
    expect(queryCopyLobby).toHaveBeenCalledTimes(1);

    // 4) Visit AI 策略 -> fetches state & secrets once; switch away and back -> skips duplicate calls
    await user.click(screen.getByRole('button', { name: 'AI 策略' }));
    expect(await screen.findByText(/AI 量化回测 · 模拟盘 · 币安测试网 \(Testnet\) 自动托管/)).toBeInTheDocument();
    await waitFor(() => {
      expect(getStrategyState).toHaveBeenCalledTimes(1);
      expect(getSecretStatus).toHaveBeenCalledTimes(1);
    });
    await user.click(screen.getByRole('button', { name: '合约' }));
    await user.click(screen.getByRole('button', { name: 'AI 策略' }));
    expect(await screen.findByText(/AI 量化回测 · 模拟盘 · 币安测试网 \(Testnet\) 自动托管/)).toBeInTheDocument();
    expect(getStrategyState).toHaveBeenCalledTimes(1);
    expect(getSecretStatus).toHaveBeenCalledTimes(1);
  }, 30000);

  it('pauses 15s derivatives polling while document.hidden is true and resumes on visibilitychange', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let hidden = false;
    const origDesc = Object.getOwnPropertyDescriptor(document, 'hidden');
    Object.defineProperty(document, 'hidden', {
      configurable: true,
      get: () => hidden,
    });

    try {
      const store = createTickerStore();
      const settings = await defaultBridge.getSettings();
      const baseOv = await defaultBridge.getDerivativesOverview('BTCUSDT', '5m');
      const getDerivativesOverview = vi.fn().mockResolvedValue(baseOv);
      const bridge: BcmBridge = {
        ...defaultBridge,
        getDerivativesOverview,
      };

      render(
        <FuturesWorkspaceView
          bridge={bridge}
          settings={settings}
          activeSymbol="BTCUSDT"
          onChangeSymbol={vi.fn()}
          tickerStore={store}
          alertHistory={[]}
          watchedTraders={[]}
          traderSnapshots={{}}
          benchmarkTraderId={null}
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

      await waitFor(() => {
        expect(getDerivativesOverview).toHaveBeenCalledTimes(1);
      });

      // Hide window and advance 45s -> 0 background polls should fire
      hidden = true;
      await act(async () => {
        document.dispatchEvent(new Event('visibilitychange'));
        await vi.advanceTimersByTimeAsync(45_000);
      });
      expect(getDerivativesOverview).toHaveBeenCalledTimes(1);

      // Restore visibility -> immediately refreshes stale derivatives
      hidden = false;
      await act(async () => {
        document.dispatchEvent(new Event('visibilitychange'));
      });
      await waitFor(() => {
        expect(getDerivativesOverview).toHaveBeenCalledTimes(2);
      });
    } finally {
      if (origDesc) {
        Object.defineProperty(document, 'hidden', origDesc);
      } else {
        delete (document as { hidden?: boolean }).hidden;
      }
      vi.useRealTimers();
    }
  }, 15000);

  it('caps SquareView feedPosts pagination and browser preview strategy logs', async () => {
    const user = userEvent.setup();
    let pageCall = 0;
    const querySquareFeed = vi.fn().mockImplementation(async () => {
      pageCall += 1;
      const posts = Array.from({ length: 100 }, (_, i) => makeSquarePost(`p-${pageCall}-${i}`));
      return { posts, has_more: true, fetched_at_ms: Date.now() };
    });

    const bridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed,
    };

    render(<App bridge={bridge} />);
    await user.click(screen.getByRole('button', { name: '广场' }));
    expect(await screen.findByText(/广场动态 p-1-0/)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '加载更多动态' }));
    await waitFor(() => {
      expect(querySquareFeed).toHaveBeenCalledTimes(2);
    });
    expect(document.querySelectorAll('.sq-post-card').length).toBeLessThanOrEqual(160);
    expect(screen.queryByRole('button', { name: '加载更多动态' })).not.toBeInTheDocument();

    // Browser preview strategy logs must stay capped at 120 entries across repeated mutations
    const baseSt = await defaultBridge.triggerStrategyKillSwitch();
    let latestLogsLen = baseSt.logs.length;
    for (let i = 0; i < 130; i += 1) {
      const updated = await defaultBridge.resetPaperPortfolio(1000 + i);
      latestLogsLen = updated.logs.length;
    }
    expect(latestLogsLen).toBeLessThanOrEqual(120);
  }, 15000);

  it('invalidates frontend TTL caches when proxy_mode changes so tab switches fetch fresh data', async () => {
    const user = userEvent.setup();
    const baseOv = await defaultBridge.getDerivativesOverview('BTCUSDT', '5m');
    const getDerivativesOverview = vi.fn().mockResolvedValue(baseOv);
    const querySquareFeed = vi.fn().mockResolvedValue({
      posts: [makeSquarePost('sq-proxy-1')],
      has_more: false,
      fetched_at_ms: Date.now(),
    });
    const lobbyPage = await defaultBridge.queryCopyLobby({
      page_number: 1,
      page_size: 20,
      time_range: '30D',
      data_type: 'PNL',
      nickname: '',
      hide_full: false,
    });
    const queryCopyLobby = vi.fn().mockResolvedValue(lobbyPage);

    const bridge: BcmBridge = {
      ...defaultBridge,
      getDerivativesOverview,
      querySquareFeed,
      queryCopyLobby,
    };

    render(<App bridge={bridge} />);
    await waitFor(() => {
      expect(getDerivativesOverview).toHaveBeenCalledTimes(1);
    });

    // Populate Square and CopyTrading TTL caches
    await user.click(screen.getByRole('button', { name: '广场' }));
    expect(await screen.findByText(/广场动态 sq-proxy-1/)).toBeInTheDocument();
    expect(querySquareFeed).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole('button', { name: '跟单交易' }));
    expect(await screen.findByText('合约跟单交易')).toBeInTheDocument();
    await waitFor(() => {
      expect(queryCopyLobby).toHaveBeenCalledTimes(1);
    });

    // Switch proxy_mode in Notification & Network drawer
    await user.click(screen.getByRole('button', { name: /系统设置.*网络/ }));
    await user.click(await screen.findByRole('tab', { name: '免梯网络' }));
    const drawer = screen.getByRole('dialog', { name: '通知与网络配置抽屉' });
    await user.click(within(drawer).getByLabelText('跟随本机系统代理'));
    await waitFor(() => {
      expect(within(drawer).queryByText('切换重测中...')).not.toBeInTheDocument();
    });
    await user.click(within(drawer).getByRole('button', { name: '关闭' }));

    // Revisit 广场, 跟单交易, 数据与异动 -> all must bypass pre-switch TTL and fetch fresh data
    await user.click(screen.getByRole('button', { name: '广场' }));
    await waitFor(() => {
      expect(querySquareFeed).toHaveBeenCalledTimes(2);
    });

    await user.click(screen.getByRole('button', { name: '跟单交易' }));
    await waitFor(() => {
      expect(queryCopyLobby).toHaveBeenCalledTimes(2);
    });

    await user.click(screen.getByRole('button', { name: '数据与异动' }));
    await waitFor(() => {
      expect(getDerivativesOverview).toHaveBeenCalledTimes(2);
    });

    // Also verify when switching proxy_mode while SquareView is actively mounted
    // (including when on Watched subtab so unmount cannot overwrite invalidation)
    await user.click(screen.getByRole('button', { name: '广场' }));
    const [watchedTab] = await screen.findAllByRole('tab', { name: /^监控博主/ });
    await user.click(watchedTab);
    await user.click(screen.getByRole('button', { name: /系统设置.*网络/ }));
    await user.click(await screen.findByRole('tab', { name: '免梯网络' }));
    const drawer2 = screen.getByRole('dialog', { name: '通知与网络配置抽屉' });
    await user.click(within(drawer2).getByLabelText(/免梯直连优先/));
    await waitFor(() => {
      expect(within(drawer2).queryByText('切换重测中...')).not.toBeInTheDocument();
    });
    await user.click(within(drawer2).getByRole('button', { name: '关闭' }));
    // Switch away so SquareView unmounts, then return & open 发现 -> must refetch (not reuse old feedFetchedAtMs)
    await user.click(screen.getByRole('button', { name: '合约' }));
    await user.click(screen.getByRole('button', { name: '广场' }));
    const [discoverTab] = await screen.findAllByRole('tab', { name: /^发现$/ });
    await user.click(discoverTab);
    await waitFor(() => {
      expect(querySquareFeed).toHaveBeenCalledTimes(3);
    });
  }, 30000);

  it('keeps LeadTraderDetailView mounted and restores watch buttons after clicking 取消监控 (#393)', async () => {
    const user = userEvent.setup();
    let watchedState: WatchedTraderRecord[] = [];
    const targetPid = '5108371059752839393';
    const snap = makeTraderSnapshotFixture(targetPid, '稳健复利393', 1_796_500_000_000);

    const removeWatchedTrader = vi.fn().mockImplementation(async (pid: string) => {
      watchedState = watchedState.filter((w) => w.portfolio_id !== pid);
      return [...watchedState];
    });
    const upsertWatchedTrader = vi.fn().mockImplementation(async (rec: WatchedTraderRecord) => {
      watchedState = [...watchedState.filter((w) => w.portfolio_id !== rec.portfolio_id), rec];
      return [...watchedState];
    });

    const bridge: BcmBridge = {
      ...defaultBridge,
      listWatchedTraders: vi.fn().mockImplementation(async () => [...watchedState]),
      getCachedTraderSnapshots: vi.fn().mockResolvedValue([]),
      queryCopyLobby: vi.fn().mockResolvedValue({
        total: 1,
        items: [
          {
            portfolio_id: targetPid,
            nickname: '稳健复利393',
            avatar_url: null,
            current_copy_count: 120,
            max_copy_count: 300,
            roi: 88.5,
            pnl: 45000,
            aum: 420000,
            mdd: 12.3,
            win_rate: 72.5,
            sharp_ratio: 2.1,
            tags: [],
            sparkline: [
              { timestamp_ms: 1796000000000, value: 0 },
              { timestamp_ms: 1796425200000, value: 88.5 },
            ],
          },
        ],
      }),
      getTraderSnapshot: vi.fn().mockResolvedValue(snap),
      upsertWatchedTrader,
      removeWatchedTrader,
    };

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '跟单交易' }));
    await user.click(await screen.findByText('稳健复利393'));
    expect(await screen.findByText('项目表现')).toBeInTheDocument();

    // Watch as 观察池 -> button switches to 取消监控
    await user.click(screen.getByRole('button', { name: '观察池' }));
    const unwatchBtn = await screen.findByRole('button', { name: '取消监控' });

    // Click 取消监控 -> 确认移除 while staying on LeadTraderDetailView -> must NOT evict snapshot or stick on loading text
    await user.click(unwatchBtn);
    expect(removeWatchedTrader).not.toHaveBeenCalled();
    await user.click(await screen.findByRole('button', { name: '确认移除' }));
    await waitFor(() => {
      expect(removeWatchedTrader).toHaveBeenCalledWith(targetPid);
    });
    expect(await screen.findByRole('button', { name: '观察池' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '加入重点监控 (1s)' })).toBeInTheDocument();
    expect(screen.getByText('项目表现')).toBeInTheDocument();
    expect(screen.queryByText(/正在穿透回放近 60 天成交与历史仓位记录/)).not.toBeInTheDocument();

    // Detail page remains interactive: switch tab and re-watch
    await user.click(screen.getByRole('tab', { name: /操作时间线/ }));
    await user.click(screen.getByRole('button', { name: '观察池' }));
    expect(await screen.findByRole('button', { name: '取消监控' })).toBeInTheDocument();
  }, 20000);

  it('exempts active LeadTraderDetailView selectedId from unwatched LRU eviction even above 8 unwatched entries (#393)', async () => {
    const user = userEvent.setup();
    const targetPid = '5108371059752839394';
    const olderTargetSnap = makeTraderSnapshotFixture(targetPid, '老快照带单员', 1_000_000_000_000);
    const newerUnwatchedSnaps = Array.from({ length: 9 }, (_, idx) =>
      makeTraderSnapshotFixture(
        `unwatched-newer-${idx}`,
        `未监控新快照-${idx}`,
        2_000_000_000_000 + idx * 1000,
      ),
    );
    let watchedState: WatchedTraderRecord[] = [
      {
        portfolio_id: targetPid,
        nickname: '老快照带单员',
        avatar_url: null,
        tier: 'StandardSilent',
        alerts_enabled: true,
        phone_call_enabled: false,
        added_at_ms: 1_000_000_000_000,
      },
    ];

    const removeWatchedTrader = vi.fn().mockImplementation(async (pid: string) => {
      watchedState = watchedState.filter((w) => w.portfolio_id !== pid);
      return [...watchedState];
    });

    const bridge: BcmBridge = {
      ...defaultBridge,
      listWatchedTraders: vi.fn().mockImplementation(async () => [...watchedState]),
      getCachedTraderSnapshots: vi
        .fn()
        .mockResolvedValue([olderTargetSnap, ...newerUnwatchedSnaps]),
      getTraderSnapshot: vi.fn().mockResolvedValue(olderTargetSnap),
      removeWatchedTrader,
    };

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '跟单交易' }));
    await user.click(await screen.findByRole('tab', { name: /我的监控 \(1\)/ }));
    await user.click(await screen.findByRole('button', { name: '穿透详情与时间线' }));
    expect(await screen.findByText('项目表现')).toBeInTheDocument();

    const unwatchBtn = await screen.findByRole('button', { name: '取消监控' });
    await user.click(unwatchBtn);
    expect(removeWatchedTrader).not.toHaveBeenCalled();
    await user.click(await screen.findByRole('button', { name: '确认移除' }));
    await waitFor(() => {
      expect(removeWatchedTrader).toHaveBeenCalledWith(targetPid);
    });

    // Even with 9 newer unwatched snapshots in cache, active selectedId must remain mounted!
    expect(await screen.findByRole('button', { name: '观察池' })).toBeInTheDocument();
    expect(screen.getByText('项目表现')).toBeInTheDocument();
    expect(screen.queryByText(/正在穿透回放近 60 天成交与历史仓位记录/)).not.toBeInTheDocument();
  }, 20000);
});
