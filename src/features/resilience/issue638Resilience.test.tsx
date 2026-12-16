import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type {
  BacktestReport,
  BcmBridge,
  LobbyPage,
  MemeRadarDashboardState,
  WatchedTraderRecord,
} from '../../bridge/types';

let explodePersonalCompare = false;
let explodeMemeRadar = false;
let explodeLeadDetail = false;
let explodeFuturesWorkspace = false;

vi.mock('../futures/PersonalComparePanel', async () => {
  const actual = await vi.importActual<typeof import('../futures/PersonalComparePanel')>(
    '../futures/PersonalComparePanel',
  );
  return {
    ...actual,
    PersonalComparePanel: (props: Parameters<typeof actual.PersonalComparePanel>[0]) => {
      if (explodePersonalCompare) {
        throw new Error('模拟 PersonalComparePanel 渲染异常');
      }
      return <actual.PersonalComparePanel {...props} />;
    },
  };
});

vi.mock('../strategy/MemeRadarTab', async () => {
  const actual = await vi.importActual<typeof import('../strategy/MemeRadarTab')>(
    '../strategy/MemeRadarTab',
  );
  return {
    ...actual,
    MemeRadarTab: (props: Parameters<typeof actual.MemeRadarTab>[0]) => {
      if (explodeMemeRadar) {
        throw new Error('模拟 MemeRadarTab 渲染异常');
      }
      return <actual.MemeRadarTab {...props} />;
    },
  };
});

vi.mock('../copy-trading/LeadTraderDetailView', async () => {
  const actual = await vi.importActual<typeof import('../copy-trading/LeadTraderDetailView')>(
    '../copy-trading/LeadTraderDetailView',
  );
  return {
    ...actual,
    LeadTraderDetailView: (props: Parameters<typeof actual.LeadTraderDetailView>[0]) => {
      if (explodeLeadDetail) {
        throw new Error('模拟 LeadTraderDetailView 渲染异常');
      }
      return <actual.LeadTraderDetailView {...props} />;
    },
  };
});

vi.mock('../futures/FuturesWorkspaceView', async () => {
  const actual = await vi.importActual<typeof import('../futures/FuturesWorkspaceView')>(
    '../futures/FuturesWorkspaceView',
  );
  return {
    ...actual,
    FuturesWorkspaceView: (props: Parameters<typeof actual.FuturesWorkspaceView>[0]) => {
      if (explodeFuturesWorkspace) {
        throw new Error('模拟 FuturesWorkspaceView 渲染异常');
      }
      return <actual.FuturesWorkspaceView {...props} />;
    },
  };
});

import { App } from '../../App';
import { defaultBridge } from '../../bridge/client';
import { createTickerStore } from '../../stores/tickerStore';
import { AutoStrategyView } from '../strategy/AutoStrategyView';
import { CopyTradingView } from '../copy-trading/CopyTradingView';
import { FuturesWorkspaceView } from '../futures/FuturesWorkspaceView';
import { COPY_SIZER_STORAGE_KEY } from '../futures/copySizing';

function createDeferred<T>() {
  let resolve!: (val: T) => void;
  let reject!: (err: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeMockBridge(overrides: Partial<BcmBridge> = {}): BcmBridge {
  return {
    ...defaultBridge,
    getSettings: vi.fn().mockResolvedValue({
      theme: 'Dark',
      proxy_mode: { kind: 'direct_first_auto' },
      phone_cooldown_secs: 300,
      tts_enabled: true,
      popup_enabled: false,
      feishu_enabled: false,
      wechat_pushplus_enabled: true,
      wxpusher_enabled: false,
      voice_phone_provider: 'PushPlusVoice',
      voice_phone_enabled: true,
      personal_readonly_api_enabled: false,
    }),
    getRuntimeProfile: vi.fn().mockResolvedValue({
      profile: null,
      sandbox: false,
      has_alert_overlay: false,
      app_version: '0.5.30',
      db_degraded: false,
    }),
    checkAppUpdate: vi.fn().mockResolvedValue({
      supported: true,
      update_available: false,
      current_version: '0.5.30',
      latest_version: null,
      release_notes: null,
      published_at: null,
      release_url: 'https://github.com/Aw999Lab/bcm-terminal/releases',
    }),
    listWatchedTraders: vi.fn().mockResolvedValue([]),
    listAlerts: vi.fn().mockResolvedValue([]),
    listPriceAlertRules: vi.fn().mockResolvedValue([]),
    getInitialTicks: vi.fn().mockResolvedValue([]),
    getEndpointHealth: vi.fn().mockResolvedValue([]),
    getCachedTraderSnapshots: vi.fn().mockResolvedValue([]),
    listElfAnomalies: vi.fn().mockResolvedValue([]),
    listWatchedSquareCreators: vi.fn().mockResolvedValue([]),
    listSquareBookmarks: vi.fn().mockResolvedValue([]),
    listCachedSquarePosts: vi.fn().mockResolvedValue([]),
    getCachedCopyLobby: vi.fn().mockResolvedValue(null),
    subscribeFuturesMarket: vi.fn().mockResolvedValue(undefined),
    onTickerBatch: vi.fn().mockResolvedValue(() => {}),
    onAlertEvent: vi.fn().mockResolvedValue(() => {}),
    onAlertToastSilentUpdate: vi.fn().mockResolvedValue(() => {}),
    onTraderSnapshotUpdated: vi.fn().mockResolvedValue(() => {}),
    onElfAnomalyEvent: vi.fn().mockResolvedValue(() => {}),
    onLiquidationTick: vi.fn().mockResolvedValue(() => {}),
    onAnomalyWsStatus: vi.fn().mockResolvedValue(() => {}),
    onDerivativesOverviewUpdated: vi.fn().mockResolvedValue(() => {}),
    onSquareNewPost: vi.fn().mockResolvedValue(() => {}),
    onAppUpdateProgress: vi.fn().mockResolvedValue(() => {}),
    onFuturesKlineUpdate: vi.fn().mockResolvedValue(() => {}),
    onFuturesDepthUpdate: vi.fn().mockResolvedValue(() => {}),
    onFuturesTradeTick: vi.fn().mockResolvedValue(() => {}),
    onFuturesMarkPriceUpdate: vi.fn().mockResolvedValue(() => {}),
    ...overrides,
  };
}

describe('Issue #638 ErrorBoundary reset, subpanel isolation & unmounted rejection recovery', () => {
  afterEach(() => {
    explodePersonalCompare = false;
    explodeMemeRadar = false;
    explodeLeadDetail = false;
    explodeFuturesWorkspace = false;
    window.localStorage.clear();
    vi.restoreAllMocks();
  });

  it('recovers FuturesWorkspaceView ErrorBoundary via onReset & page cache clear without crashing TickerTapeBar', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});
    explodeFuturesWorkspace = true;
    window.localStorage.setItem(COPY_SIZER_STORAGE_KEY, '{"capitalInput":"broken"}');

    const bridge = makeMockBridge();
    render(<App bridge={bridge} />);

    const boundary = await screen.findByTestId('page-error-boundary');
    expect(boundary).toHaveTextContent('合约图表工作台加载异常');

    // TickerTapeBar remains alive above the failed workspace
    expect(screen.getByRole('button', { name: /BTCUSDT/ })).toBeInTheDocument();

    explodeFuturesWorkspace = false;
    fireEvent.click(within(boundary).getByRole('button', { name: '清理视图缓存并重试' }));

    await waitFor(
      () => {
        expect(screen.queryByTestId('page-error-boundary')).not.toBeInTheDocument();
        expect(window.localStorage.getItem(COPY_SIZER_STORAGE_KEY)).toBeNull();
      },
      { timeout: 5000 },
    );
  }, 15000);

  it('isolates LazyPersonalComparePanel crash inside FuturesWorkspaceView and recovers independently', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});
    const user = userEvent.setup();
    const settings = await defaultBridge.getSettings();
    const snap = await defaultBridge.getFuturesMarketSnapshot('BTCUSDT', '15m');
    const deriv = await defaultBridge.getDerivativesOverview('BTCUSDT', '5m');
    const bridge = makeMockBridge({
      getFuturesMarketSnapshot: vi.fn().mockResolvedValue(snap),
      getDerivativesOverview: vi.fn().mockResolvedValue(deriv),
    });

    explodePersonalCompare = true;
    render(
      <FuturesWorkspaceView
        bridge={bridge}
        settings={settings}
        activeSymbol="BTCUSDT"
        onChangeSymbol={vi.fn()}
        tickerStore={createTickerStore()}
        alertHistory={[]}
        watchedTraders={[]}
        traderSnapshots={{}}
        benchmarkTraderId={null}
        onChangeBenchmarkTrader={vi.fn()}
        elfAnomalies={[]}
        btcDerivatives={deriv}
        onBtcDerivativesLoaded={vi.fn()}
        bottomTab="personal_compare"
        onChangeBottomTab={vi.fn()}
        onNavigateCopy={vi.fn()}
        onNavigateData={vi.fn()}
        onOpenDrawer={vi.fn()}
      />,
    );

    const subBoundary = await screen.findByTestId('page-error-boundary');
    expect(subBoundary).toHaveTextContent('个人仓位对照面板加载异常');

    // Main FuturesWorkspaceView tabs & controls remain intact
    expect(screen.getByRole('tab', { name: /监控带单持仓/ })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: /最近信号与电话触发日志/ })).toBeInTheDocument();

    explodePersonalCompare = false;
    await user.click(within(subBoundary).getByRole('button', { name: '重试恢复' }));

    expect(await screen.findByText('个人只读 API 仓位对照默认关闭')).toBeInTheDocument();
  }, 15000);

  it('isolates LazyMemeRadarTab crash inside AutoStrategyView while keeping quant controls & Kill Switch intact', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});
    const user = userEvent.setup();
    const bridge = makeMockBridge();

    explodeMemeRadar = true;
    render(<AutoStrategyView bridge={bridge} />);

    await user.click(await screen.findByRole('tab', { name: /链上 P 小将/ }));
    const subBoundary = await screen.findByTestId('page-error-boundary');
    expect(subBoundary).toHaveTextContent('链上金狗雷达加载异常');

    // Quant tab stays accessible
    await user.click(screen.getByRole('tab', { name: '合约量化 & 事件驱动' }));
    expect(await screen.findByRole('button', { name: '紧急一键全平' })).toBeInTheDocument();

    // Switch back to meme tab and recover via 重试恢复
    await user.click(screen.getByRole('tab', { name: /链上 P 小将/ }));
    explodeMemeRadar = false;
    await user.click(within(await screen.findByTestId('page-error-boundary')).getByRole('button', { name: '重试恢复' }));
    expect(await screen.findByText('1. 扫链筛选条件与模拟资金管理')).toBeInTheDocument();
  }, 15000);

  it('isolates LazyLeadTraderDetailView crash inside CopyTradingView and allows return to lobby or retry', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});
    const user = userEvent.setup();
    const lobbyPage: LobbyPage = {
      total: 1,
      items: [
        {
          portfolio_id: '5108371059752839168',
          nickname: '稳健领航员',
          avatar_url: null,
          roi: 45.2,
          pnl: 12000,
          win_rate: 72,
          mdd: 8.5,
          aum: 100000,
          sharp_ratio: 1.8,
          current_copy_count: 10,
          max_copy_count: 100,
          tags: [],
          sparkline: [],
        },
      ],
    };
    const snap = await defaultBridge.getTraderSnapshot('5108371059752839168', '30D');
    const bridge = makeMockBridge({
      queryCopyLobby: vi.fn().mockResolvedValue(lobbyPage),
      getTraderSnapshot: vi.fn().mockResolvedValue(snap),
    });

    explodeLeadDetail = true;
    render(
      <CopyTradingView
        bridge={bridge}
        watched={[]}
        cachedSnapshots={{ [snap.portfolio_id]: snap }}
        onRefreshWatched={vi.fn()}
        onCacheSnapshot={vi.fn()}
        onSelectTraderForFutures={vi.fn()}
      />,
    );

    await user.click(await screen.findByRole('button', { name: /^穿透详情/ }));
    const subBoundary = await screen.findByTestId('page-error-boundary');
    expect(subBoundary).toHaveTextContent('带单员详情面板加载异常');

    // Return to lobby works cleanly
    await user.click(within(subBoundary).getByRole('button', { name: '返回带单列表' }));
    expect(await screen.findByText('稳健领航员')).toBeInTheDocument();

    // Re-enter while still crashing, then recover via 重试恢复
    await user.click(screen.getByRole('button', { name: /^穿透详情/ }));
    const subBoundaryAgain = await screen.findByTestId('page-error-boundary');
    explodeLeadDetail = false;
    await user.click(within(subBoundaryAgain).getByRole('button', { name: '重试恢复' }));
    expect(await screen.findByRole('button', { name: '加入重点监控 (1s)' })).toBeInTheDocument();
  }, 15000);

  it('persists AutoStrategyView unmounted compareStrategyPresets rejection and supports retry on return', async () => {
    const user = userEvent.setup();
    const deferredBacktest = createDeferred<BacktestReport[]>();
    const successReports = await defaultBridge.compareStrategyPresets('BTCUSDT', '15m', 500);
    const compareStrategyPresets = vi
      .fn()
      .mockImplementationOnce(() => deferredBacktest.promise)
      .mockResolvedValueOnce(successReports);

    const bridge = makeMockBridge({ compareStrategyPresets });
    render(<App bridge={bridge} />);

    const nav = screen.getByRole('navigation', { name: '主导航' });
    await user.click(within(nav).getByRole('button', { name: 'AI 策略' }));
    await user.click(await screen.findByRole('button', { name: '拉取币安实盘 K 线并对比 6 套策略' }));

    // Switch away within 1s before backtest rejects
    await user.click(within(nav).getByRole('button', { name: '学院' }));
    await act(async () => {
      deferredBacktest.reject(new Error('429 rate limited during backtest'));
      await Promise.resolve();
    });

    // Switch back to AI 策略 -> must show failure reason and retry CTA
    await user.click(within(nav).getByRole('button', { name: 'AI 策略' }));
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(/回测拉取失败/);
    expect(alert).toHaveTextContent(/BTCUSDT/);
    const retryBtn = within(alert).getByRole('button', { name: '重试回测' });

    await user.click(retryBtn);
    expect(await screen.findByText(/已完成 BTCUSDT \(15m\)/)).toBeInTheDocument();
    expect(compareStrategyPresets).toHaveBeenCalledTimes(2);
  }, 15000);

  it('persists MemeRadarTab unmounted scanGoldenDogsNow rejection and supports retry on return', async () => {
    const user = userEvent.setup();
    const deferredScan = createDeferred<MemeRadarDashboardState>();
    const baseMeme = await defaultBridge.getMemeRadarState();
    const scanGoldenDogsNow = vi
      .fn()
      .mockImplementationOnce(() => deferredScan.promise)
      .mockResolvedValueOnce(baseMeme);

    const bridge = makeMockBridge({ scanGoldenDogsNow });
    render(<App bridge={bridge} />);

    const nav = screen.getByRole('navigation', { name: '主导航' });
    await user.click(within(nav).getByRole('button', { name: 'AI 策略' }));
    await user.click(await screen.findByRole('tab', { name: /链上 P 小将/ }));
    await user.click(await screen.findByRole('button', { name: '立即扫链' }));

    // Switch away to 学院 before scan rejects
    await user.click(within(nav).getByRole('button', { name: '学院' }));
    await act(async () => {
      deferredScan.reject(new Error('dexscreener timeout'));
      await Promise.resolve();
    });

    // Switch back to AI 策略 -> 链上 P 小将 -> must show scan error and retry CTA
    await user.click(within(nav).getByRole('button', { name: 'AI 策略' }));
    await user.click(await screen.findByRole('tab', { name: /链上 P 小将/ }));
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(/链上扫链失败/);
    await user.click(within(alert).getByRole('button', { name: '重试扫链' }));
    expect(await screen.findByText(/扫链完成/)).toBeInTheDocument();
  }, 15000);

  it('isolates stale unmounted backtest rejection and recovers unmounted Kill Switch failure on return', async () => {
    const user = userEvent.setup();
    const btcDeferred = createDeferred<BacktestReport[]>();
    const ethReports = (await defaultBridge.compareStrategyPresets('ETHUSDT', '15m', 500)).map(
      (r) => ({ ...r, total_return_pct: 66.66 }),
    );
    const compareStrategyPresets = vi.fn().mockImplementation((sym: string) => {
      if (sym === 'ETHUSDT') return Promise.resolve(ethReports);
      return btcDeferred.promise;
    });
    const baseStrategyState = await defaultBridge.getStrategyState();
    const deferredKill = createDeferred<typeof baseStrategyState>();
    const triggerStrategyKillSwitch = vi
      .fn()
      .mockImplementationOnce(() => deferredKill.promise)
      .mockResolvedValueOnce({
        ...baseStrategyState,
        config: { ...baseStrategyState.config, auto_enabled: false },
        portfolio: { ...baseStrategyState.portfolio, kill_switch_triggered: true },
      });

    const bridge = makeMockBridge({ compareStrategyPresets, triggerStrategyKillSwitch });
    render(<App bridge={bridge} />);

    const nav = screen.getByRole('navigation', { name: '主导航' });
    await user.click(within(nav).getByRole('button', { name: 'AI 策略' }));
    await user.click(await screen.findByRole('button', { name: '拉取币安实盘 K 线并对比 6 套策略' }));

    // Rapid switch away and back, then start newer ETHUSDT backtest
    await user.click(within(nav).getByRole('button', { name: '学院' }));
    await user.click(within(nav).getByRole('button', { name: 'AI 策略' }));
    const symInput = await screen.findByDisplayValue('BTCUSDT');
    await user.clear(symInput);
    await user.type(symInput, 'ETHUSDT');
    await user.click(screen.getByRole('button', { name: '拉取币安实盘 K 线并对比 6 套策略' }));
    expect((await screen.findAllByText('+66.66%')).length).toBeGreaterThanOrEqual(1);

    // Late rejection of stale BTC ticket must NOT surface error banner or overwrite ETH results
    await act(async () => {
      btcDeferred.reject(new Error('stale btc failure'));
      await Promise.resolve();
    });
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    expect(screen.getAllByText('+66.66%').length).toBeGreaterThanOrEqual(1);

    // Trigger Kill Switch and switch away before it rejects
    await user.click(screen.getByRole('button', { name: '紧急一键全平' }));
    await user.click(screen.getByRole('button', { name: '确认一键全平' }));
    await user.click(within(nav).getByRole('button', { name: '学院' }));
    await act(async () => {
      deferredKill.reject(new Error('testnet timeout'));
      await Promise.resolve();
    });

    await user.click(within(nav).getByRole('button', { name: 'AI 策略' }));
    const killAlert = await screen.findByRole('alert');
    expect(killAlert).toHaveTextContent(/网络请求超时/);
    await user.click(within(killAlert).getByRole('button', { name: '重试一键全平' }));
    expect(await screen.findByText(/已触发紧急一键全平/)).toBeInTheDocument();
  }, 15000);

  it('persists CopyTradingView watched-tab inline tier mutation rejection and switches back to watched tab with retry', async () => {
    const user = userEvent.setup();
    const initialWatched: WatchedTraderRecord = {
      portfolio_id: '5108371059752839168',
      nickname: '档位测试带单员',
      avatar_url: null,
      tier: 'StandardSilent',
      alerts_enabled: true,
      phone_call_enabled: false,
      added_at_ms: 1000,
    };
    const deferredTier = createDeferred<WatchedTraderRecord[]>();
    const upsertWatchedTrader = vi
      .fn()
      .mockImplementationOnce(() => deferredTier.promise)
      .mockResolvedValueOnce([{ ...initialWatched, tier: 'VipSubSecond' }]);

    const bridge = makeMockBridge({
      listWatchedTraders: vi.fn().mockResolvedValue([initialWatched]),
      queryCopyLobby: vi.fn().mockResolvedValue({ total: 0, items: [] }),
      upsertWatchedTrader,
    });
    render(<App bridge={bridge} />);

    const nav = screen.getByRole('navigation', { name: '主导航' });
    await user.click(within(nav).getByRole('button', { name: '跟单交易' }));
    await user.click(await screen.findByRole('tab', { name: '我的监控 (1)' }));
    await user.click(await screen.findByRole('button', { name: '观察池 (15s)' }));

    // Switch away to 学院 before inline tier toggle rejects
    await user.click(within(nav).getByRole('button', { name: '学院' }));
    await act(async () => {
      deferredTier.reject(new Error('db write failed'));
      await Promise.resolve();
    });

    // Switch back to 跟单交易 -> auto-restores 我的监控 tab, displays failure & retry CTA
    await user.click(within(nav).getByRole('button', { name: '跟单交易' }));
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(/监控操作失败/);
    expect(alert).toHaveTextContent(/db write failed/i);

    await user.click(within(alert).getByRole('button', { name: '重试操作' }));
    expect(await screen.findByRole('button', { name: '重点 (1s)' })).toBeInTheDocument();
  }, 15000);

  it('persists CopyTradingView unmounted watch/tier mutation rejections across tab switch and supports retry', async () => {
    const user = userEvent.setup();
    const card = {
      portfolio_id: '5108371059752839168',
      nickname: '跨页测试带单员',
      avatar_url: null,
      roi: 32.5,
      pnl: 8500,
      win_rate: 68,
      mdd: 9.2,
      aum: 50000,
      sharp_ratio: 1.6,
      current_copy_count: 5,
      max_copy_count: 100,
      tags: [],
      sparkline: [],
    };
    const deferredUpsert = createDeferred<WatchedTraderRecord[]>();
    const watchedRec: WatchedTraderRecord = {
      portfolio_id: card.portfolio_id,
      nickname: card.nickname,
      avatar_url: null,
      tier: 'StandardSilent',
      alerts_enabled: true,
      phone_call_enabled: false,
      added_at_ms: 1000,
    };
    const upsertWatchedTrader = vi
      .fn()
      .mockImplementationOnce(() => deferredUpsert.promise)
      .mockResolvedValueOnce([watchedRec]);

    const bridge = makeMockBridge({
      queryCopyLobby: vi.fn().mockResolvedValue({ total: 1, items: [card] }),
      upsertWatchedTrader,
    });
    render(<App bridge={bridge} />);

    const nav = screen.getByRole('navigation', { name: '主导航' });
    await user.click(within(nav).getByRole('button', { name: '跟单交易' }));
    await user.click(await screen.findByRole('button', { name: /加入监控/ }));

    // Switch to 合约 before upsert rejects
    await user.click(within(nav).getByRole('button', { name: '合约' }));
    await act(async () => {
      deferredUpsert.reject(new Error('sqlite busy lock'));
      await Promise.resolve();
    });

    // Switch back to 跟单交易 -> must show action failure banner & retry CTA
    await user.click(within(nav).getByRole('button', { name: '跟单交易' }));
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(/监控操作失败/);
    expect(alert).toHaveTextContent(/sqlite busy lock/i);

    await user.click(within(alert).getByRole('button', { name: '重试操作' }));
    await waitFor(() => {
      expect(screen.getByRole('tab', { name: '我的监控 (1)' })).toBeInTheDocument();
    });
    expect(upsertWatchedTrader).toHaveBeenCalledTimes(2);
  }, 15000);

  it('surfaces detail-view watch rejection in lobby when returning before reject and blocks stale unmounted overwrite', async () => {
    const user = userEvent.setup();
    const cardA = {
      portfolio_id: '5108371059752839168',
      nickname: '带单员甲',
      avatar_url: null,
      roi: 30,
      pnl: 5000,
      win_rate: 65,
      mdd: 10,
      aum: 40000,
      sharp_ratio: 1.5,
      current_copy_count: 5,
      max_copy_count: 100,
      tags: [],
      sparkline: [],
    };
    const cardB = {
      ...cardA,
      portfolio_id: '5108371059752839169',
      nickname: '带单员乙',
    };
    const snapA = await defaultBridge.getTraderSnapshot(cardA.portfolio_id, '30D');
    const detailDeferred = createDeferred<WatchedTraderRecord[]>();
    const staleDeferred = createDeferred<WatchedTraderRecord[]>();
    const watchedB: WatchedTraderRecord = {
      portfolio_id: cardB.portfolio_id,
      nickname: cardB.nickname,
      avatar_url: null,
      tier: 'StandardSilent',
      alerts_enabled: true,
      phone_call_enabled: false,
      added_at_ms: 2000,
    };
    const watchedA: WatchedTraderRecord = {
      portfolio_id: cardA.portfolio_id,
      nickname: cardA.nickname,
      avatar_url: null,
      tier: 'VipSubSecond',
      alerts_enabled: true,
      phone_call_enabled: true,
      added_at_ms: 1000,
    };

    const upsertWatchedTrader = vi
      .fn()
      .mockImplementationOnce(() => detailDeferred.promise)
      .mockImplementationOnce(() => staleDeferred.promise)
      .mockResolvedValueOnce([watchedB]);

    const bridge = makeMockBridge({
      queryCopyLobby: vi.fn().mockResolvedValue({ total: 2, items: [cardA, cardB] }),
      getTraderSnapshot: vi.fn().mockResolvedValue(snapA),
      upsertWatchedTrader,
    });
    render(<App bridge={bridge} />);

    const nav = screen.getByRole('navigation', { name: '主导航' });
    await user.click(within(nav).getByRole('button', { name: '跟单交易' }));
    await user.click(await screen.findByRole('button', { name: '穿透详情 带单员甲' }));
    await user.click(await screen.findByRole('button', { name: '加入重点监控 (1s)' }));

    // Return to lobby while detail watch mutation is still in flight, then reject
    await user.click(screen.getByTestId('ct-back-to-list'));
    await act(async () => {
      detailDeferred.reject(new Error('detail watch failed'));
      await Promise.resolve();
    });
    const lobbyAlert = await screen.findByRole('alert');
    expect(lobbyAlert).toHaveTextContent(/监控操作失败/);
    expect(lobbyAlert).toHaveTextContent(/detail watch failed/i);

    // Now test stale unmounted onRefreshWatched race: start A, unmount, remount, finish B, then late A resolves
    await user.click(screen.getByRole('button', { name: '加入监控 带单员甲' }));
    await user.click(within(nav).getByRole('button', { name: '学院' }));
    await user.click(within(nav).getByRole('button', { name: '跟单交易' }));
    await user.click(await screen.findByRole('button', { name: '加入监控 带单员乙' }));
    await waitFor(() => {
      expect(screen.getByRole('tab', { name: '我的监控 (1)' })).toBeInTheDocument();
    });

    await act(async () => {
      staleDeferred.resolve([watchedA]);
      await Promise.resolve();
    });

    await user.click(screen.getByRole('tab', { name: '我的监控 (1)' }));
    expect(await screen.findByText('带单员乙')).toBeInTheDocument();
    expect(screen.queryByText('带单员甲')).not.toBeInTheDocument();
  }, 15000);
});
