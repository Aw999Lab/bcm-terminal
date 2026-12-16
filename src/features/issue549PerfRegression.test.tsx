import { Profiler, StrictMode, useState } from 'react';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { defaultBridge } from '../bridge/client';
import { createCoalescedBridge, invalidateCoalescedBridge } from '../bridge/requestCoalescer';
import type {
  AnomalyRuleConfig,
  BcmBridge,
  DerivativesOverview,
  ElfAnomalyItem,
  EndpointHealth,
  FuturesMarkPriceUpdate,
  SecretStatus,
} from '../bridge/types';
import { AnomalyRadarView } from './anomaly-radar/AnomalyRadarView';
import { FuturesWorkspaceView } from './futures/FuturesWorkspaceView';
import { NotificationAndNetDrawer } from './settings/NotificationAndNetDrawer';
import { createAnomalyStore } from '../stores/anomalyStore';
import { createTickerStore } from '../stores/tickerStore';
import * as copySizing from './futures/copySizing';
import * as symbolParser from '../utils/symbolInput';

const DEFAULT_RULE_CONFIG: AnomalyRuleConfig = {
  rapid_move_1m_pct: 2.2,
  rapid_move_5m_pct: 4.0,
  volume_surge_mult: 3.5,
  whale_trade_usdt: 350_000,
  single_liq_usdt: 100_000,
  cascade_liq_60s_usdt: 500_000,
  extreme_funding_pct: 0.08,
  oi_surge_5m_pct: 2.0,
  symbol_cooldown_secs: 300,
  phone_on_rapid_move: true,
  phone_on_liquidation_cascade: true,
  phone_on_oi_funding: false,
};

function makeOverview(overrides: Partial<DerivativesOverview> = {}): DerivativesOverview {
  return {
    symbol: 'BTCUSDT',
    period: '5m',
    mark_price: 96_000,
    index_price: 95_980,
    funding_rate_pct: 0.01,
    funding_interval_hours: 8,
    annualized_pct: 10.95,
    next_funding_time_ms: Date.now() + 3_600_000,
    current_oi_usdt: 8_200_000_000,
    oi_change_5m_pct: 1.2,
    oi_change_1h_pct: 2.4,
    top_trader_long_pct: 55,
    top_trader_short_pct: 45,
    top_trader_ls_ratio: 1.1,
    taker_buy_pct: 52,
    taker_sell_pct: 48,
    taker_bs_ratio: 1.08,
    liq_long_1h_usdt: 100_000,
    liq_short_1h_usdt: 50_000,
    oi_series: [],
    top_ls_series: [],
    taker_vol_series: [],
    liquidation_bands: [],
    funding_top_positive: [],
    funding_top_negative: [],
    recent_liquidations: [],
    coinglass_api_enhanced: false,
    fetched_at_ms: Date.now() - 10_000,
    ...overrides,
  };
}

describe('Issue #549 Frontend Render & Bridge Coalescing Regressions', () => {
  it('makes createCoalescedBridge idempotent so double-wrapping does not isolate invalidateCoalescedBridge', async () => {
    let resolveFirst!: (val: DerivativesOverview) => void;
    let callCount = 0;
    const rawBridge: BcmBridge = {
      ...defaultBridge,
      getDerivativesOverview: vi.fn().mockImplementation(() => {
        callCount += 1;
        if (callCount === 1) {
          return new Promise<DerivativesOverview>((resolve) => {
            resolveFirst = resolve;
          });
        }
        return Promise.resolve(makeOverview({ mark_price: 99_999 }));
      }),
    };

    const once = createCoalescedBridge(rawBridge);
    const twice = createCoalescedBridge(once);
    expect(twice).toBe(once);
    expect(createCoalescedBridge(defaultBridge)).toBe(defaultBridge);

    const p1 = twice.getDerivativesOverview('BTCUSDT', '5m');
    expect(callCount).toBe(1);

    // Single invalidation must clear the sole inflight map so the next call hits rawBridge
    invalidateCoalescedBridge(twice);
    const secondRes = await twice.getDerivativesOverview('BTCUSDT', '5m');
    expect(callCount).toBe(2);
    expect(secondRes.mark_price).toBe(99_999);

    resolveFirst(makeOverview({ mark_price: 95_000 }));
    const firstRes = await p1;
    expect(firstRes.mark_price).toBe(95_000);
  });

  it('prevents overlapping 45s getEndpointHealth polls when in-flight and discards stale out-of-order responses', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let hidden = false;
    const origHiddenDesc = Object.getOwnPropertyDescriptor(document, 'hidden');
    Object.defineProperty(document, 'hidden', {
      configurable: true,
      get: () => hidden,
    });

    try {
      const baseEps = await defaultBridge.getEndpointHealth();
      let callIdx = 0;
      let resolveSlowPoll: ((eps: EndpointHealth[]) => void) | null = null;
      const getEndpointHealth = vi.fn().mockImplementation(() => {
        callIdx += 1;
        if (callIdx === 1) {
          return Promise.resolve(baseEps);
        }
        if (callIdx === 2) {
          return new Promise<EndpointHealth[]>((resolve) => {
            resolveSlowPoll = resolve;
          });
        }
        return Promise.resolve(
          baseEps.map((e) => ({ ...e, ok: true, latency_ms: 42 })),
        );
      });

      const bridge: BcmBridge = {
        ...defaultBridge,
        getEndpointHealth,
      };

      render(<App bridge={bridge} />);
      await waitFor(() => {
        expect(getEndpointHealth).toHaveBeenCalledTimes(1);
      });

      // First 45s tick launches poll #2 which stays pending
      await act(async () => {
        await vi.advanceTimersByTimeAsync(45_000);
      });
      expect(getEndpointHealth).toHaveBeenCalledTimes(2);

      // Second 45s tick while poll #2 is STILL in-flight must NOT launch an overlapping poll #3
      await act(async () => {
        await vi.advanceTimersByTimeAsync(45_000);
      });
      expect(getEndpointHealth).toHaveBeenCalledTimes(2);

      // Trigger online resync (#3) while poll #2 is still in-flight -> poll #3 gets a newer seq
      await act(async () => {
        window.dispatchEvent(new Event('online'));
        await Promise.resolve();
      });
      expect(getEndpointHealth).toHaveBeenCalledTimes(3);
      await waitFor(() => {
        expect(document.body.textContent).toContain('42ms');
      });

      // Now stale poll #2 resolves with old latency -> must be discarded and NOT overwrite 42ms
      await act(async () => {
        resolveSlowPoll?.(
          baseEps.map((e) => ({ ...e, ok: true, latency_ms: 987 })),
        );
        await Promise.resolve();
      });
      expect(document.body.textContent).toContain('42ms');
      expect(document.body.textContent).not.toContain('987ms');

      // After slow poll #2 settles, periodic 45s polling resumes normally
      await act(async () => {
        await vi.advanceTimersByTimeAsync(45_000);
      });
      expect(getEndpointHealth).toHaveBeenCalledTimes(4);
    } finally {
      if (origHiddenDesc) {
        Object.defineProperty(document, 'hidden', origHiddenDesc);
      }
      vi.useRealTimers();
    }
  }, 15000);

  it('keeps memoized views stable when App receives background elf/snapshot pushes', async () => {
    const user = userEvent.setup();
    let elfCb: ((item: ElfAnomalyItem) => void) | null = null;
    const bridge: BcmBridge = {
      ...defaultBridge,
      onElfAnomalyEvent: vi.fn().mockImplementation(async (cb) => {
        elfCb = cb;
        return () => {};
      }),
    };

    render(<App bridge={bridge} />);
    await screen.findByText(/BINANCE/);

    // Switch to SquareView (memoized, does NOT depend on elfAnomalies)
    await user.click(screen.getByRole('button', { name: '广场' }));
    expect(await screen.findByText('币安广场')).toBeInTheDocument();

    const feedSpy = vi.spyOn(bridge, 'querySquareFeed');
    const callsBefore = feedSpy.mock.calls.length;

    // Push an unrelated elf anomaly event into App root -> SquareView must not re-render or refetch
    const mapSpy = vi.spyOn(symbolParser, 'mapSymbolToUsdmChart');
    const mapCallsBefore = mapSpy.mock.calls.length;
    act(() => {
      elfCb?.({
        id: 'elf-push-1',
        kind: 'RapidPump',
        symbol: 'ETHUSDT',
        is_bullish: true,
        headline: 'ETHUSDT 急涨',
        detail: '+3.2%',
        price: 3500,
        delta_pct: 3.2,
        notional_usdt: null,
        phone_triggered: false,
        timestamp_ms: Date.now(),
      });
    });

    expect(feedSpy.mock.calls.length).toBe(callsBefore);
    expect(mapSpy.mock.calls.length).toBe(mapCallsBefore);
    mapSpy.mockRestore();
  }, 15000);

  it('does not spin 3s root commits in FuturesWorkspaceView when idle/hidden and isolates canvas mousemove hover from root/memo columns', async () => {
    const [settings, initialTicks, baseOv, baseMarket] = await Promise.all([
      defaultBridge.getSettings(),
      defaultBridge.getInitialTicks(),
      defaultBridge.getDerivativesOverview('BTCUSDT', '5m'),
      defaultBridge.getFuturesMarketSnapshot('BTCUSDT', '15m'),
    ]);
    vi.useFakeTimers();
    let hidden = false;
    const origHiddenDesc = Object.getOwnPropertyDescriptor(document, 'hidden');
    Object.defineProperty(document, 'hidden', {
      configurable: true,
      get: () => hidden,
    });

    const sizerSpy = vi.spyOn(copySizing, 'calculateCopySizing');
    const commits: { phase: string; time: number }[] = [];
    try {
      const tickerStore = createTickerStore();
      tickerStore.setInitial(initialTicks);

      let markCb: ((mp: FuturesMarkPriceUpdate) => void) | null = null;
      const bridge: BcmBridge = {
        ...defaultBridge,
        getDerivativesOverview: vi.fn().mockResolvedValue(baseOv),
        getFuturesMarketSnapshot: vi.fn().mockResolvedValue(baseMarket),
        onFuturesMarkPriceUpdate: vi.fn().mockImplementation(async (cb) => {
          markCb = cb;
          return () => {};
        }),
      };

      const { container } = render(
        <Profiler
          id="futures-perf"
          onRender={(_id, phase, _ad, _bd, _st, commitTime) => {
            commits.push({ phase, time: Math.round(commitTime) });
          }}
        >
          <FuturesWorkspaceView
            bridge={bridge}
            settings={settings}
            activeSymbol="BTCUSDT"
            onChangeSymbol={vi.fn()}
            tickerStore={tickerStore}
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
          />
        </Profiler>,
      );

      await act(async () => {
        await vi.advanceTimersByTimeAsync(1_000);
      });
      expect(screen.getByRole('application', { name: /K 线图/ })).toBeInTheDocument();
      expect(container.querySelector('.ohlc-overlay')).toBeInTheDocument();
      expect(document.body.textContent).toContain('+0.0185%');

      await act(async () => {
        await vi.advanceTimersByTimeAsync(3_000);
      });
      // 1. With no liveMarkState, advancing 9s (3 x 3s staleTimerId ticks before 15s derivatives poll) must trigger 0 commits
      const stepResults: { stepIdx: number; added: typeof commits }[] = [];
      for (const [stepIdx, stepMs] of [3_000, 3_000, 3_000].entries()) {
        const beforeStep = commits.length;
        await act(async () => {
          await vi.advanceTimersByTimeAsync(stepMs);
        });
        const added = commits.slice(beforeStep);
        if (added.length > 0) {
          stepResults.push({ stepIdx, added });
        }
      }
      expect(stepResults).toEqual([]);

      // 2. When hidden, advancing 30s (10 x 3s ticks + 2 x 15s derivatives ticks) must trigger 0 commits
      hidden = true;
      const commitsHiddenBefore = commits.length;
      await act(async () => {
        await vi.advanceTimersByTimeAsync(30_000);
      });
      expect(commits.length).toBe(commitsHiddenBefore);
      hidden = false;

      // 3. Push a mark price update, expire after >5s, then verify subsequent 12s while hidden causes 0 commits
      act(() => {
        markCb?.({
          symbol: 'BTCUSDT',
          mark_price: 97_777,
          index_price: 97_770,
          funding_rate_pct: 0.01,
          next_funding_time_ms: Date.now() + 3_600_000,
          event_time_ms: Date.now(),
        });
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(6_000);
      });
      expect(document.body.textContent).not.toContain('97,777');
      const commitsAfterExpired = commits.length;
      await act(async () => {
        await vi.advanceTimersByTimeAsync(6_000);
      });
      expect(commits.length).toBe(commitsAfterExpired);
      hidden = true;
      await act(async () => {
        await vi.advanceTimersByTimeAsync(15_000);
      });
      expect(commits.length).toBe(commitsAfterExpired);
      hidden = false;

      // 4. Mouse hover across chart candles updates OHLC HUD without triggering calculateCopySizing or root commits
      const chartEl = screen.getByRole('application', { name: /K 线图/ });
      const canvasEl = chartEl.querySelector('canvas')!;
      vi.spyOn(canvasEl, 'getBoundingClientRect').mockReturnValue({
        x: 0,
        y: 0,
        left: 0,
        top: 0,
        right: 760,
        bottom: 400,
        width: 760,
        height: 400,
        toJSON: () => ({}),
      });
      const ohlcEl = container.querySelector('.ohlc-overlay')!;
      const initialHudText = ohlcEl.textContent;
      const sizerCallsBeforeHover = sizerSpy.mock.calls.length;

      act(() => {
        fireEvent.mouseMove(chartEl, { clientX: 80, clientY: 160 });
      });
      expect(ohlcEl.textContent).not.toBe(initialHudText);
      expect(sizerSpy.mock.calls.length).toBe(sizerCallsBeforeHover);

      act(() => {
        fireEvent.mouseMove(chartEl, { clientX: 82, clientY: 220 });
      });
      // Vertical hover move on same candle must not recompute sizer
      expect(sizerSpy.mock.calls.length).toBe(sizerCallsBeforeHover);

      act(() => {
        fireEvent.mouseLeave(chartEl);
      });
      expect(ohlcEl.textContent).toBe(initialHudText);
      expect(sizerSpy.mock.calls.length).toBe(sizerCallsBeforeHover);
    } finally {
      sizerSpy.mockRestore();
      if (origHiddenDesc) {
        Object.defineProperty(document, 'hidden', origHiddenDesc);
      }
      vi.useRealTimers();
    }
  }, 15000);

  it('isolates AnomalyRadarView 120 elf cards from liquidation stream updates and keeps StrictMode accumulation pure', async () => {
    const now = Date.now();
    const overview = makeOverview({
      symbol: 'BTCUSDT',
      liq_long_1h_usdt: 100_000,
      liq_short_1h_usdt: 50_000,
      fetched_at_ms: now - 10_000,
    });
    const store = createAnomalyStore();
    store.setWsStatus({
      connected: true,
      using_proxy: false,
      active_endpoint: 'fstream.binance.com',
      last_error: null,
      last_frame_at_ms: now,
      connected_at_ms: now - 5_000,
      last_liq_at_ms: null,
      total_frames: 1,
      total_liq_events: 0,
      dropped_events: 0,
    });

    const elfItems: ElfAnomalyItem[] = Array.from({ length: 120 }, (_, i) => ({
      id: `elf-${i}`,
      kind: 'RapidPump',
      symbol: i === 0 ? 'BTCUSDT' : `SYM${i}USDT`,
      is_bullish: i % 2 === 0,
      headline: `异动卡片 ${i}`,
      detail: `详情 ${i}`,
      price: 100 + i,
      delta_pct: 3.1,
      notional_usdt: null,
      phone_triggered: false,
      timestamp_ms: now - i * 1_000,
    }));

    const bridge: BcmBridge = {
      ...defaultBridge,
      getDerivativesOverview: vi.fn().mockResolvedValue(overview),
      onDerivativesOverviewUpdated: vi.fn().mockResolvedValue(() => {}),
    };

    const { container } = render(
      <StrictMode>
        <AnomalyRadarView
          bridge={bridge}
          activeSymbol="BTCUSDT"
          elfItems={elfItems}
          anomalyStore={store}
          rules={[]}
          ruleConfig={DEFAULT_RULE_CONFIG}
          voicePhoneEnabled={false}
          onOpenSettingsDrawer={vi.fn()}
          onRefreshRules={vi.fn()}
          onRefreshConfig={vi.fn()}
          initialBtcOverview={overview}
        />
      </StrictMode>,
    );

    expect(await screen.findByText('BTCUSDT 合约持仓量 (OI)')).toBeInTheDocument();
    expect(container.querySelectorAll('.ar-elf-card')).toHaveLength(120);

    const mapSpy = vi.spyOn(symbolParser, 'mapSymbolToUsdmChart');
    const callsBeforeLiq = mapSpy.mock.calls.length;

    // Push a non-BTC liquidation tick -> only MemoLiq1hSummaryCards + MemoLiveLiquidationsCard update;
    // 120 elf cards (240 mapSymbolToUsdmChart calls per elf list render) must NOT re-render!
    act(() => {
      store.pushLiquidation({
        symbol: 'BTCUSDT',
        side: 'SELL',
        price: 96_000,
        qty: 1,
        notional_usdt: 150_000,
        timestamp_ms: Date.now(),
      });
    });

    // Under StrictMode, pure useMemo must sum 100k + 150k = $250.0K (never double-counted)
    expect(await screen.findByText('$250.0K')).toBeInTheDocument();
    // MemoLiveLiquidationsCard renders 1 liq row (1 mapSymbolToUsdmChart call when onJumpToFuturesChart is unset -> 0 calls)
    // vs 240+ calls if the 120 elf cards had re-rendered.
    expect(mapSpy.mock.calls.length - callsBeforeLiq).toBeLessThan(10);
    mapSpy.mockRestore();
  }, 15000);

  it('does not re-trigger or cancel NotificationAndNetDrawer secret status effect when onSecretStatusChange updates parent props', async () => {
    const settings = await defaultBridge.getSettings();
    const endpoints = await defaultBridge.getEndpointHealth();
    const secretPayload: SecretStatus = {
      ...(await defaultBridge.getSecretStatus()),
      undecryptable_keys: [],
    };
    const getSecretStatus = vi.fn().mockResolvedValue(secretPayload);
    let resolveMobileStatus!: (val: {
      supported: boolean;
      postNotificationsGranted: boolean;
      foregroundServiceActive: boolean;
      ignoringBatteryOptimizations: boolean;
      sdkInt: number;
    }) => void;
    const getMobileMonitoringStatus = vi.fn().mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveMobileStatus = resolve;
        }),
    );

    const bridge: BcmBridge = {
      ...defaultBridge,
      getSecretStatus,
      getMobileMonitoringStatus,
    };

    function DrawerHost() {
      const [status, setStatus] = useState<SecretStatus | null>(null);
      const [updatedAt, setUpdatedAt] = useState(0);
      return (
        <NotificationAndNetDrawer
          open={true}
          initialTab="notify"
          bridge={bridge}
          settings={settings}
          settingsReady={true}
          initialEndpoints={endpoints}
          initialSecretStatus={status}
          initialSecretStatusUpdatedAtMs={updatedAt}
          onSecretStatusChange={(st) => {
            setStatus(st);
            setUpdatedAt(Date.now());
          }}
          onClose={vi.fn()}
          onSaveSettings={vi.fn().mockResolvedValue(undefined)}
        />
      );
    }

    render(<DrawerHost />);

    await waitFor(() => {
      expect(getSecretStatus).toHaveBeenCalledTimes(1);
      expect(getMobileMonitoringStatus).toHaveBeenCalledTimes(1);
    });

    // Resolve slow mobile monitoring status AFTER getSecretStatus triggered parent state update
    await act(async () => {
      resolveMobileStatus({
        supported: true,
        postNotificationsGranted: false,
        foregroundServiceActive: false,
        ignoringBatteryOptimizations: false,
        sdkInt: 34,
      });
      await Promise.resolve();
    });

    expect(getSecretStatus).toHaveBeenCalledTimes(1);
    expect(getMobileMonitoringStatus).toHaveBeenCalledTimes(1);
    // Slow mobile status must not have been cancelled by effect re-run
    expect(await screen.findByText(/安卓通知权限与后台持续监控/)).toBeInTheDocument();
  }, 15000);

  it('does not double-count historical anomalyStore liquidations when overview loads from cache/initial fallback (#549 L0)', async () => {
    const now = Date.now();
    const overview = makeOverview({
      symbol: 'BTCUSDT',
      liq_long_1h_usdt: 100_000,
      liq_short_1h_usdt: 50_000,
      recent_liquidations: [],
      fetched_at_ms: now - 5_000,
    });
    const store = createAnomalyStore();
    store.setWsStatus({
      connected: true,
      using_proxy: false,
      active_endpoint: 'fstream.binance.com',
      last_error: null,
      last_frame_at_ms: now,
      connected_at_ms: now - 30_000,
      last_liq_at_ms: now - 10_000,
      total_frames: 5,
      total_liq_events: 1,
      dropped_events: 0,
    });
    // Historical liquidation already counted into overview.liq_long_1h_usdt (timestamp <= fetched_at_ms)
    store.pushLiquidation({
      symbol: 'BTCUSDT',
      side: 'SELL',
      price: 96_000,
      qty: 1,
      notional_usdt: 80_000,
      timestamp_ms: now - 10_000,
    });

    const bridge: BcmBridge = {
      ...defaultBridge,
      getDerivativesOverview: vi.fn().mockResolvedValue(overview),
      onDerivativesOverviewUpdated: vi.fn().mockResolvedValue(() => {}),
    };

    render(
      <AnomalyRadarView
        bridge={bridge}
        activeSymbol="BTCUSDT"
        elfItems={[]}
        anomalyStore={store}
        rules={[]}
        ruleConfig={DEFAULT_RULE_CONFIG}
        voicePhoneEnabled={false}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        initialBtcOverview={overview}
        initialBtcOverviewUpdatedAtMs={now - 5_000}
        getCachedDerivatives={() => ({ overview, updatedAtMs: now - 5_000 })}
      />,
    );

    expect(await screen.findByText('BTCUSDT 合约持仓量 (OI)')).toBeInTheDocument();
    // Must show $100.0K baseline, NOT $180.0K double-count
    expect(screen.getByText('$100.0K')).toBeInTheDocument();
    expect(screen.queryByText('$180.0K')).not.toBeInTheDocument();

    // Subsequent newer liquidation after fetched_at_ms must be added once ($100K + $25K = $125.0K)
    act(() => {
      store.pushLiquidation({
        symbol: 'BTCUSDT',
        side: 'SELL',
        price: 96_100,
        qty: 0.26,
        notional_usdt: 25_000,
        timestamp_ms: now,
      });
    });
    expect(await screen.findByText('$125.0K')).toBeInTheDocument();
  }, 15000);
});
