import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { createCoalescedBridge } from '../bridge/requestCoalescer';
import { defaultBridge } from '../bridge/client';
import type { BcmBridge, FuturesWsStatus, KlineBar } from '../bridge/types';
import { CopyTradingView } from './copy-trading/CopyTradingView';
import { FuturesWorkspaceView } from './futures/FuturesWorkspaceView';
import { NotificationAndNetDrawer } from './settings/NotificationAndNetDrawer';
import { AutoStrategyView } from './strategy/AutoStrategyView';

function makeBar(openTimeMs: number, close: number): KlineBar {
  return {
    open_time_ms: openTimeMs,
    open: close - 10,
    high: close + 20,
    low: close - 20,
    close,
    volume: 100,
    quote_volume: 100 * close,
    close_time_ms: openTimeMs + 60_000,
    is_closed: true,
  };
}

describe('issues #459 & #462 resilience regressions', () => {
  it('renders fallback GitHub Releases button when updateInfo is null + updateError is present, and avoids false "已自动检测新版" when up-to-date on unsupported env', async () => {
    const user = userEvent.setup();
    const baseSettings = await defaultBridge.getSettings();
    const openExternalUrl = vi.fn().mockResolvedValue(undefined);
    const bridge: BcmBridge = { ...defaultBridge, openExternalUrl };

    const { rerender } = render(
      <NotificationAndNetDrawer
        open
        initialTab="update"
        onClose={vi.fn()}
        settings={baseSettings}
        settingsReady
        onSaveSettings={vi.fn(async () => {})}
        bridge={bridge}
        updateInfo={null}
        updateError="网络超时，无法检查更新"
      />,
    );

    const dlBtn = screen.getByRole('button', { name: '前往 GitHub Releases 下载' });
    await user.click(dlBtn);
    expect(openExternalUrl).toHaveBeenCalledWith(
      'https://github.com/Aw999Lab/bcm-terminal/releases/latest',
    );

    rerender(
      <NotificationAndNetDrawer
        open
        initialTab="update"
        onClose={vi.fn()}
        settings={baseSettings}
        settingsReady
        onSaveSettings={vi.fn(async () => {})}
        bridge={bridge}
        updateInfo={{
          supported: false,
          update_available: false,
          current_version: '0.5.29',
          latest_version: null,
          release_notes: null,
          published_at: null,
          release_url: 'https://github.com/Aw999Lab/bcm-terminal/releases/latest',
        }}
        updateError={null}
      />,
    );
    expect(screen.queryByText(/已自动检测新版/)).toBeNull();
    expect(screen.getByText(/当前已是最新版本/)).toBeInTheDocument();
  });

  it('syncs updated initialEndpoints after drawer reopens even after a manual probe', async () => {
    const user = userEvent.setup();
    const baseSettings = await defaultBridge.getSettings();
    const probeEndpoints = vi.fn().mockResolvedValue([
      {
        base_url: 'https://fapi.binance.com',
        healthy: true,
        via_proxy: false,
        latency_ms: 42,
        last_error: null,
      },
    ]);
    const bridge: BcmBridge = { ...defaultBridge, probeEndpoints };
    const initialEps = [
      {
        base_url: 'https://fapi.binance.com',
        healthy: true,
        via_proxy: false,
        latency_ms: 10,
        last_error: null,
      },
    ];

    const { rerender } = render(
      <NotificationAndNetDrawer
        open
        initialTab="network"
        onClose={vi.fn()}
        settings={baseSettings}
        settingsReady
        onSaveSettings={vi.fn(async () => {})}
        bridge={bridge}
        initialEndpoints={initialEps}
      />,
    );

    await user.click(screen.getByRole('button', { name: '立即测速' }));
    await waitFor(() => expect(screen.getByText('42 ms')).toBeInTheDocument());

    // Close drawer, then reopen with fresh background poll endpoints
    rerender(
      <NotificationAndNetDrawer
        open={false}
        initialTab="network"
        onClose={vi.fn()}
        settings={baseSettings}
        settingsReady
        onSaveSettings={vi.fn(async () => {})}
        bridge={bridge}
        initialEndpoints={initialEps}
      />,
    );
    rerender(
      <NotificationAndNetDrawer
        open
        initialTab="network"
        onClose={vi.fn()}
        settings={baseSettings}
        settingsReady
        onSaveSettings={vi.fn(async () => {})}
        bridge={bridge}
        initialEndpoints={[
          {
            base_url: 'https://fapi.binance.com',
            healthy: true,
            via_proxy: true,
            latency_ms: 99,
            last_error: null,
          },
        ]}
      />,
    );

    expect(screen.getByText('99 ms')).toBeInTheDocument();
  });

  it('shows a retry button in AutoStrategyView top error alert when initial getStrategyState rejects', async () => {
    const user = userEvent.setup();
    const baseState = await defaultBridge.getStrategyState();
    const getStrategyState = vi
      .fn()
      .mockRejectedValueOnce(new Error('network timeout'))
      .mockResolvedValueOnce(baseState);
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState,
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
    };

    render(
      <AutoStrategyView
        bridge={bridge}
        onOpenNetworkSettings={vi.fn()}
      />,
    );

    const topAlert = await waitFor(() => {
      const alerts = screen.getAllByRole('alert');
      expect(alerts.length).toBeGreaterThan(0);
      return alerts[0];
    });
    const retryBtn = within(topAlert).getByRole('button', { name: /重试/ });
    await user.click(retryBtn);
    await waitFor(() => expect(getStrategyState).toHaveBeenCalledTimes(2));
    await waitFor(() => {
      expect(screen.queryByText(/加载策略与风控状态失败/)).toBeNull();
    });
  });

  it('never leaves CopyTradingView load-more button stuck after filter switch while pagination is in flight', async () => {
    const user = userEvent.setup();
    let resolvePage2!: (val: Awaited<ReturnType<BcmBridge['queryCopyLobby']>>) => void;
    const basePage = await defaultBridge.queryCopyLobby({
      page_number: 1,
      page_size: 20,
      time_range: '30D',
      data_type: 'PNL',
      nickname: '',
      hide_full: false,
    });
    const queryCopyLobby = vi.fn().mockImplementation((q) => {
      if (q.page_number === 2) {
        return new Promise((resolve) => {
          resolvePage2 = resolve;
        });
      }
      return Promise.resolve({ ...basePage, total: Math.max(basePage.total, basePage.items.length + 10) });
    });
    const bridge: BcmBridge = { ...defaultBridge, queryCopyLobby };

    render(
      <CopyTradingView
        bridge={bridge}
        watched={[]}
        cachedSnapshots={{}}
        onRefreshWatched={vi.fn()}
        onCacheSnapshot={vi.fn()}
        onSelectTraderForFutures={vi.fn()}
      />,
    );

    const loadMoreBtn = await screen.findByRole('button', { name: /加载更多带单员/ });
    await user.click(loadMoreBtn);
    expect(screen.getByRole('button', { name: '加载更多中...' })).toBeDisabled();

    // Switch filter before page 2 resolves, then resolve stale page 2
    await user.selectOptions(screen.getByLabelText('时间范围'), '7D');
    await act(async () => {
      resolvePage2({ total: basePage.total, items: [] });
    });

    await waitFor(() => {
      expect(screen.getByRole('button', { name: /加载更多带单员/ })).toBeEnabled();
    });
  });

  it('invalidates in-flight coalesced requests when saveSettings is called', async () => {
    let resolveFirst!: (val: Awaited<ReturnType<BcmBridge['getDerivativesOverview']>>) => void;
    const baseOv = await defaultBridge.getDerivativesOverview('BTCUSDT', '5m');
    const getDerivativesOverview = vi
      .fn()
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveFirst = resolve;
          }),
      )
      .mockResolvedValueOnce({ ...baseOv, mark_price: 99999 });
    const saveSettings = vi.fn().mockResolvedValue(undefined);
    const coalesced = createCoalescedBridge({
      ...defaultBridge,
      getDerivativesOverview,
      saveSettings,
    });

    const p1 = coalesced.getDerivativesOverview('BTCUSDT', '5m');
    await coalesced.saveSettings(await defaultBridge.getSettings());
    const p2 = coalesced.getDerivativesOverview('BTCUSDT', '5m');

    expect(p2).not.toBe(p1);
    const res2 = await p2;
    expect(res2.mark_price).toBe(99999);
    resolveFirst(baseOv);
    await p1;
  });

  it('keeps FuturesWorkspaceView reconnect banner visible on trades tab, checks !st.connected, and preserves newer WS kline over slow REST', async () => {
    const user = userEvent.setup();
    const baseSettings = await defaultBridge.getSettings();
    const baseSnap = await defaultBridge.getFuturesMarketSnapshot('BTCUSDT', '15m');
    let klineCb: ((u: { symbol: string; interval: string; bar: KlineBar }) => void) | undefined;
    let statusCb: ((st: FuturesWsStatus) => void) | undefined;
    let resolveSnap!: (s: typeof baseSnap) => void;
    let snapCallCount = 0;

    const bridge: BcmBridge = {
      ...defaultBridge,
      getFuturesMarketSnapshot: vi.fn().mockImplementation(() => {
        snapCallCount += 1;
        if (snapCallCount === 1) {
          return Promise.resolve({
            ...baseSnap,
            klines: [makeBar(1_000_000, 95_000)],
          });
        }
        return new Promise((resolve) => {
          resolveSnap = resolve;
        });
      }),
      getFuturesWsStatus: vi.fn().mockResolvedValue({
        symbol: 'BTCUSDT',
        interval: '15m',
        connected: false,
        reconnecting: false,
        using_proxy: false,
        active_endpoint: 'wss://fstream.binance.com',
        last_error: null,
        connected_at_ms: null,
        last_frame_at_ms: null,
        reconnect_count: 0,
      }),
      onFuturesKlineUpdate: vi.fn().mockImplementation(async (cb) => {
        klineCb = cb;
        return () => {};
      }),
      onFuturesWsStatus: vi.fn().mockImplementation(async (cb) => {
        statusCb = cb;
        return () => {};
      }),
    };

    render(
      <FuturesWorkspaceView
        bridge={bridge}
        settings={baseSettings}
        activeSymbol="BTCUSDT"
        onChangeSymbol={vi.fn()}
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

    // 1) Even when reconnecting=false, connected=false must show banner immediately
    await waitFor(() => {
      expect(screen.getByText('行情已暂停/重连中')).toBeInTheDocument();
    });

    // 2) Banner must remain visible when switching to 最新成交 tab
    await user.click(screen.getByRole('tab', { name: '最新成交' }));
    expect(screen.getByText('行情已暂停/重连中')).toBeInTheDocument();

    // 3) Frozen last_frame_at_ms on connected status must NOT falsely clear stale/reconnecting if frame is stale
    act(() => {
      statusCb?.({
        symbol: 'BTCUSDT',
        interval: '15m',
        connected: true,
        reconnecting: false,
        using_proxy: false,
        active_endpoint: 'wss://fstream.binance.com',
        last_error: null,
        connected_at_ms: 1000,
        last_frame_at_ms: Date.now() - 30_000,
        reconnect_count: 0,
        dropped_frames: 0,
        resync_seq: 0,
      });
    });

    // 4) Trigger force refresh (in-flight), push newer WS bar, then resolve slow older REST
    await user.click(screen.getByRole('button', { name: '重拉行情' }));
    act(() => {
      klineCb?.({
        symbol: 'BTCUSDT',
        interval: '15m',
        bar: makeBar(2_000_000, 99_123),
      });
    });
    await act(async () => {
      resolveSnap({
        ...baseSnap,
        klines: [makeBar(1_000_000, 94_000)],
      });
    });

    // Latest bar close price must stay 99,123 (not regressed to 94,000)
    await waitFor(() => {
      expect(document.body.textContent).toContain('99,123');
    });
  }, 15000);

  it('shows fetching status for backgroundCheckingUpdate while keeping manual check button interactive', async () => {
    const user = userEvent.setup();
    const baseSettings = await defaultBridge.getSettings();
    const onCheckUpdate = vi.fn();

    render(
      <NotificationAndNetDrawer
        open
        initialTab="update"
        onClose={vi.fn()}
        settings={baseSettings}
        settingsReady
        onSaveSettings={vi.fn(async () => {})}
        bridge={defaultBridge}
        updateInfo={null}
        updateError={null}
        checkingUpdate={false}
        backgroundCheckingUpdate
        onCheckUpdate={onCheckUpdate}
      />,
    );

    expect(screen.getByText('正在获取 GitHub Releases 最新安全版本信息...')).toBeInTheDocument();
    const checkBtn = screen.getByRole('button', { name: '检查更新' });
    expect(checkBtn).toBeEnabled();
    await user.click(checkBtn);
    expect(onCheckUpdate).toHaveBeenCalledTimes(1);
  });

  it('expires stale live mark price after LIVE_MARK_STALE_MS even when REST derivatives polling stops updating', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      const baseSettings = await defaultBridge.getSettings();
      const baseOv = await defaultBridge.getDerivativesOverview('BTCUSDT', '5m');
      let markCb:
        | ((mp: { symbol: string; mark_price: number; index_price: number | null; funding_rate_pct: number | null; next_funding_time_ms: number | null; event_time_ms: number }) => void)
        | undefined;
      let derivCalls = 0;

      const bridge: BcmBridge = {
        ...defaultBridge,
        getDerivativesOverview: vi.fn().mockImplementation(async () => {
          derivCalls += 1;
          if (derivCalls === 1) {
            return { ...baseOv, mark_price: 95_000 };
          }
          throw new Error('REST derivatives temporarily unavailable');
        }),
        onFuturesMarkPriceUpdate: vi.fn().mockImplementation(async (cb) => {
          markCb = cb;
          return () => {};
        }),
      };

      render(
        <FuturesWorkspaceView
          bridge={bridge}
          settings={baseSettings}
          activeSymbol="BTCUSDT"
          onChangeSymbol={vi.fn()}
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
        expect(document.body.textContent).toContain('95,000');
      });

      act(() => {
        markCb?.({
          symbol: 'BTCUSDT',
          mark_price: 98_888,
          index_price: 98_880,
          funding_rate_pct: 0.01,
          next_funding_time_ms: Date.now() + 3_600_000,
          event_time_ms: Date.now(),
        });
      });

      await waitFor(() => {
        expect(document.body.textContent).toContain('98,888');
      });

      // Advance past LIVE_MARK_STALE_MS (5000ms) so the 3s staleTimerId updates liveMarkNowMs
      await act(async () => {
        await vi.advanceTimersByTimeAsync(6_500);
      });

    await waitFor(() => {
      expect(screen.queryByText('98,888')).toBeNull();
      expect(document.body.textContent).toContain('95,000');
    });
  } finally {
    vi.useRealTimers();
  }
}, 15000);

  it('re-fetches failed trader detail in CopyTradingView when cacheEpoch advances', async () => {
    const user = userEvent.setup();
    const basePage = await defaultBridge.queryCopyLobby({
      page_number: 1,
      page_size: 20,
      time_range: '30D',
      data_type: 'PNL',
      nickname: '',
      hide_full: false,
    });
    const firstTrader = basePage.items[0];
    const validSnap = await defaultBridge.getTraderSnapshot(firstTrader.portfolio_id, '30D');
    const getTraderSnapshot = vi
      .fn()
      .mockRejectedValueOnce(new Error('network timeout'))
      .mockResolvedValueOnce(validSnap);
    const onCacheSnapshot = vi.fn();
    const bridge: BcmBridge = { ...defaultBridge, getTraderSnapshot };

    const { rerender } = render(
      <CopyTradingView
        bridge={bridge}
        watched={[]}
        cachedSnapshots={{}}
        cacheEpoch={0}
        onRefreshWatched={vi.fn()}
        onCacheSnapshot={onCacheSnapshot}
        onSelectTraderForFutures={vi.fn()}
      />,
    );

    const cardBtn = await screen.findByRole('button', {
      name: new RegExp(firstTrader.nickname),
    });
    await user.click(cardBtn);

    await waitFor(() => {
      expect(getTraderSnapshot).toHaveBeenCalledTimes(1);
    });

    rerender(
      <CopyTradingView
        bridge={bridge}
        watched={[]}
        cachedSnapshots={{}}
        cacheEpoch={1}
        onRefreshWatched={vi.fn()}
        onCacheSnapshot={onCacheSnapshot}
        onSelectTraderForFutures={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(getTraderSnapshot).toHaveBeenCalledTimes(2);
      expect(onCacheSnapshot).toHaveBeenCalledWith(validSnap);
    });
  }, 15000);

  it('preserves live WS tailBar update when delayed onFuturesMarketBackfill resolves', async () => {
    const baseSettings = await defaultBridge.getSettings();
    const baseSnap = await defaultBridge.getFuturesMarketSnapshot('BTCUSDT', '15m');
    let klineCb: ((u: { symbol: string; interval: string; bar: KlineBar }) => void) | undefined;
    let backfillCb: ((s: typeof baseSnap) => void) | undefined;

    const bridge: BcmBridge = {
      ...defaultBridge,
      getFuturesMarketSnapshot: vi.fn().mockResolvedValue({
        ...baseSnap,
        klines: [makeBar(1_000_000, 95_000)],
      }),
      onFuturesKlineUpdate: vi.fn().mockImplementation(async (cb) => {
        klineCb = cb;
        return () => {};
      }),
      onFuturesMarketBackfill: vi.fn().mockImplementation(async (cb) => {
        backfillCb = cb;
        return () => {};
      }),
    };

    render(
      <FuturesWorkspaceView
        bridge={bridge}
        settings={baseSettings}
        activeSymbol="BTCUSDT"
        onChangeSymbol={vi.fn()}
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
      expect(document.body.textContent).toContain('95,000');
    });

    // Live WS pushes fresher update on active tailBar while backfill REST is still in flight
    act(() => {
      klineCb?.({
        symbol: 'BTCUSDT',
        interval: '15m',
        bar: makeBar(2_000_000, 99_456),
      });
    });

    await waitFor(() => {
      expect(document.body.textContent).toContain('99,456');
    });

    // Stale backfill payload resolves afterward with older price on same tail open_time_ms
    act(() => {
      backfillCb?.({
        ...baseSnap,
        klines: [makeBar(1_000_000, 95_000), makeBar(2_000_000, 94_111)],
      });
    });

    await waitFor(() => {
      expect(document.body.textContent).toContain('99,456');
      expect(document.body.textContent).not.toContain('94,111');
    });
  }, 15000);
});
