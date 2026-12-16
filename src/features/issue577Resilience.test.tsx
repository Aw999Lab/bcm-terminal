import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { defaultBridge } from '../bridge/client';
import type { BcmBridge, FuturesWsStatus } from '../bridge/types';
import { FuturesWorkspaceView } from './futures/FuturesWorkspaceView';
import { NotificationAndNetDrawer } from './settings/NotificationAndNetDrawer';
import { AutoStrategyView } from './strategy/AutoStrategyView';
import { MemeRadarTab } from './strategy/MemeRadarTab';

describe('Issue #577 weak-network resilience, stale indicators & online recovery', () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('stops orderbook skeleton when initial snapshot fails and recovers on retry', async () => {
    const baseSettings = await defaultBridge.getSettings();
    const baseSnap = await defaultBridge.getFuturesMarketSnapshot('BTCUSDT', '15m');
    const getFuturesMarketSnapshot = vi
      .fn()
      .mockRejectedValueOnce(new Error('ERR_INTERNET_DISCONNECTED'))
      .mockResolvedValue(baseSnap);

    const bridge: BcmBridge = {
      ...defaultBridge,
      getFuturesMarketSnapshot,
    };

    const { container } = render(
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

    const obError = await screen.findByTestId('orderbook-error-state');
    expect(obError).toHaveTextContent(/盘口|网络|离线/);
    expect(screen.queryByText(/等待 BTCUSDT 实时盘口深度/)).not.toBeInTheDocument();

    const obCol = container.querySelector('.mid-ob-col');
    expect(obCol).not.toBeNull();
    expect(obCol?.querySelectorAll('.ct-skeleton-line').length ?? 0).toBe(0);
    expect(obCol?.querySelectorAll('[aria-busy="true"]').length ?? 0).toBe(0);

    fireEvent.click(within(obError).getByRole('button', { name: '重试盘口' }));

    await waitFor(() => {
      expect(screen.queryByTestId('orderbook-error-state')).not.toBeInTheDocument();
      expect(obCol?.querySelectorAll('.ob-bar').length ?? 0).toBeGreaterThan(0);
    });
  });

  it('does not fall back to infinite skeleton if cacheEpoch advances and reload fails after prior load', async () => {
    const baseSettings = await defaultBridge.getSettings();
    const baseSnap = await defaultBridge.getFuturesMarketSnapshot('BTCUSDT', '15m');
    const getFuturesMarketSnapshot = vi
      .fn()
      .mockResolvedValueOnce(baseSnap)
      .mockRejectedValueOnce(new Error('ERR_PROXY_CONNECTION_FAILED'));

    const bridge: BcmBridge = {
      ...defaultBridge,
      getFuturesMarketSnapshot,
    };

    const { container, rerender } = render(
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
        cacheEpoch={0}
        onNavigateCopy={vi.fn()}
        onNavigateData={vi.fn()}
        onOpenDrawer={vi.fn()}
      />,
    );

    const obCol = container.querySelector('.mid-ob-col');
    await waitFor(() => {
      expect(obCol?.querySelectorAll('.ob-bar').length ?? 0).toBeGreaterThan(0);
    });

    // Proxy switch clears book and bumps cacheEpoch while new proxy fails
    rerender(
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
        cacheEpoch={1}
        onNavigateCopy={vi.fn()}
        onNavigateData={vi.fn()}
        onOpenDrawer={vi.fn()}
      />,
    );

    const obError = await screen.findByTestId('orderbook-error-state');
    expect(obError).toHaveTextContent(/代理连接或握手失败/);
    expect(obCol?.querySelectorAll('.ct-skeleton-line').length ?? 0).toBe(0);
    expect(obCol?.querySelectorAll('[aria-busy="true"]').length ?? 0).toBe(0);
  });

  it('shows WS stale/reconnecting badge and translated last_error in header price & orderbook, and reacts to subscribeFuturesMarket rejection', async () => {
    const baseSettings = await defaultBridge.getSettings();
    let statusCb: ((st: FuturesWsStatus) => void) | undefined;

    const bridge: BcmBridge = {
      ...defaultBridge,
      subscribeFuturesMarket: vi.fn().mockRejectedValueOnce(new Error('ECONNREFUSED')),
      getFuturesWsStatus: vi.fn().mockResolvedValue({
        symbol: 'BTCUSDT',
        interval: '15m',
        connected: false,
        reconnecting: true,
        using_proxy: false,
        active_endpoint: 'wss://fstream.binance.com',
        last_error: 'ETIMEDOUT',
        connected_at_ms: null,
        last_frame_at_ms: null,
        reconnect_count: 2,
      }),
      onFuturesWsStatus: vi.fn().mockImplementation(async (cb) => {
        statusCb = cb;
        return () => {};
      }),
    };

    const { container } = render(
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

    const priceHeader = container.querySelector('.sym-header-price') as HTMLElement | null;
    expect(priceHeader).not.toBeNull();

    await waitFor(() => {
      expect(within(priceHeader!).getByTestId('futures-price-stale-badge')).toBeInTheDocument();
      expect(screen.getByTestId('orderbook-ws-status-banner')).toHaveTextContent(/网络请求超时|无法建立网络连接/);
    });

    // Clear via live connected status
    act(() => {
      statusCb?.({
        symbol: 'BTCUSDT',
        interval: '15m',
        connected: true,
        reconnecting: false,
        using_proxy: false,
        active_endpoint: 'wss://fstream.binance.com',
        last_error: null,
        connected_at_ms: Date.now(),
        last_frame_at_ms: Date.now(),
        reconnect_count: 2,
        dropped_frames: 0,
        resync_seq: 0,
      });
    });

    await waitFor(() => {
      expect(within(priceHeader!).queryByTestId('futures-price-stale-badge')).not.toBeInTheDocument();
      expect(screen.queryByTestId('orderbook-ws-status-banner')).not.toBeInTheDocument();
    });
  });

  it('refreshes futures derivatives immediately on cacheEpoch and onlineResyncSeq bump', async () => {
    const baseSettings = await defaultBridge.getSettings();
    const baseDeriv = await defaultBridge.getDerivativesOverview('BTCUSDT', '5m');
    const getDerivativesOverview = vi.fn().mockResolvedValue(baseDeriv);
    const bridge: BcmBridge = {
      ...defaultBridge,
      getDerivativesOverview,
    };

    const { rerender } = render(
      <FuturesWorkspaceView
        bridge={bridge}
        settings={baseSettings}
        activeSymbol="ETHUSDT"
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
        cacheEpoch={0}
        onlineResyncSeq={0}
        onNavigateCopy={vi.fn()}
        onNavigateData={vi.fn()}
        onOpenDrawer={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(getDerivativesOverview).toHaveBeenCalledTimes(1);
    });

    rerender(
      <FuturesWorkspaceView
        bridge={bridge}
        settings={baseSettings}
        activeSymbol="ETHUSDT"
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
        cacheEpoch={1}
        onlineResyncSeq={0}
        onNavigateCopy={vi.fn()}
        onNavigateData={vi.fn()}
        onOpenDrawer={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(getDerivativesOverview).toHaveBeenCalledTimes(2);
    });

    rerender(
      <FuturesWorkspaceView
        bridge={bridge}
        settings={baseSettings}
        activeSymbol="ETHUSDT"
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
        cacheEpoch={1}
        onlineResyncSeq={1}
        onNavigateCopy={vi.fn()}
        onNavigateData={vi.fn()}
        onOpenDrawer={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(getDerivativesOverview).toHaveBeenCalledTimes(3);
    });
  });

  it('propagates cacheEpoch from AutoStrategyView to MemeRadarTab and surfaces onMemeRadarUpdated failure', async () => {
    const user = userEvent.setup();
    const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const baseMeme = await defaultBridge.getMemeRadarState();
    const getMemeRadarState = vi.fn().mockResolvedValue(baseMeme);
    const bridge: BcmBridge = {
      ...defaultBridge,
      getMemeRadarState,
      onMemeRadarUpdated: vi.fn().mockRejectedValue(new Error('meme event bus failed')),
    };

    try {
      const { rerender } = render(
        <AutoStrategyView
          bridge={bridge}
          cacheEpoch={0}
          proxyMode={{ kind: 'direct_first_auto' }}
        />,
      );

      await user.click(screen.getByRole('tab', { name: /链上 P 小将/ }));

      await waitFor(() => {
        expect(getMemeRadarState).toHaveBeenCalledTimes(1);
        expect(screen.getByRole('alert')).toHaveTextContent(/金狗雷达实时推送订阅失败/);
      });

      rerender(
        <AutoStrategyView
          bridge={bridge}
          cacheEpoch={1}
          proxyMode={{ kind: 'direct_first_auto' }}
        />,
      );

      await waitFor(() => {
        expect(getMemeRadarState.mock.calls.length).toBeGreaterThanOrEqual(2);
      });

      // Also verify direct MemeRadarTab prop
      getMemeRadarState.mockClear();
      const { rerender: rerenderTab } = render(
        <MemeRadarTab bridge={bridge} cacheEpoch={0} proxyMode={{ kind: 'direct_first_auto' }} />,
      );
      await waitFor(() => {
        expect(getMemeRadarState).toHaveBeenCalledTimes(1);
      });
      rerenderTab(
        <MemeRadarTab bridge={bridge} cacheEpoch={2} proxyMode={{ kind: 'direct_first_auto' }} />,
      );
      await waitFor(() => {
        expect(getMemeRadarState).toHaveBeenCalledTimes(2);
      });
    } finally {
      warnSpy.mockRestore();
    }
  });

  it('guards NotificationAndNetDrawer handleProbe against close/reopen races', async () => {
    const user = userEvent.setup();
    const settings = await defaultBridge.getSettings();
    const secrets = await defaultBridge.getSecretStatus();
    const endpoints = await defaultBridge.getEndpointHealth();

    let rejectProbe!: (err: Error) => void;
    const probeEndpoints = vi.fn().mockImplementation(
      () =>
        new Promise((_, reject) => {
          rejectProbe = reject;
        }),
    );

    const bridge: BcmBridge = {
      ...defaultBridge,
      probeEndpoints,
    };

    const { rerender } = render(
      <NotificationAndNetDrawer
        open={true}
        initialTab="network"
        bridge={bridge}
        settings={settings}
        settingsReady={true}
        initialEndpoints={endpoints}
        initialSecretStatus={secrets}
        onClose={vi.fn()}
        onSaveSettings={vi.fn().mockResolvedValue(undefined)}
      />,
    );

    const probeBtn = await screen.findByRole('button', { name: /(?:立即|重新)测速/ });
    await user.click(probeBtn);
    expect(probeEndpoints).toHaveBeenCalledTimes(1);

    // Close and reopen drawer while probe #1 is still in-flight
    rerender(
      <NotificationAndNetDrawer
        open={false}
        initialTab="network"
        bridge={bridge}
        settings={settings}
        settingsReady={true}
        initialEndpoints={endpoints}
        initialSecretStatus={secrets}
        onClose={vi.fn()}
        onSaveSettings={vi.fn().mockResolvedValue(undefined)}
      />,
    );
    rerender(
      <NotificationAndNetDrawer
        open={true}
        initialTab="network"
        bridge={bridge}
        settings={settings}
        settingsReady={true}
        initialEndpoints={endpoints}
        initialSecretStatus={secrets}
        onClose={vi.fn()}
        onSaveSettings={vi.fn().mockResolvedValue(undefined)}
      />,
    );

    // Reopened drawer must have enabled probe button immediately
    const reopenedProbeBtn = await screen.findByRole('button', { name: /(?:立即|重新)测速/ });
    expect(reopenedProbeBtn).not.toBeDisabled();

    // Reject stale probe #1 -> must NOT write stale failure feedback into reopened drawer
    await act(async () => {
      rejectProbe(new Error('ETIMEDOUT'));
      await Promise.resolve();
    });

    expect(screen.queryByText(/节点测速失败/)).not.toBeInTheDocument();
  });

  it('tracks offline state, surfaces global listen failure, and resyncs btcDerivatives/anomalyWsStatus/failed checkAppUpdate on online', async () => {
    const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const baseOv = await defaultBridge.getDerivativesOverview('BTCUSDT', '5m');
    const getDerivativesOverview = vi.fn().mockResolvedValue(baseOv);
    const getAnomalyWsStatus = vi.fn().mockResolvedValue({
      connected: true,
      reconnecting: false,
      active_endpoint: 'wss://fstream.binance.com',
      last_error: null,
      reconnect_count: 0,
      last_frame_at_ms: Date.now(),
    });
    const checkAppUpdate = vi
      .fn()
      .mockRejectedValueOnce(new Error('ERR_INTERNET_DISCONNECTED'))
      .mockResolvedValue({
        current_version: '0.5.30',
        latest_version: '0.5.30',
        update_available: false,
        release_notes: '',
        download_url: null,
        published_at: null,
      });

    const bridge: BcmBridge = {
      ...defaultBridge,
      getDerivativesOverview,
      getAnomalyWsStatus,
      checkAppUpdate,
      onTickerBatch: vi.fn().mockRejectedValue(new Error('ticker listen failed')),
    };

    try {
      render(<App bridge={bridge} />);

      await waitFor(() => {
        expect(checkAppUpdate).toHaveBeenCalledTimes(1);
        expect(getAnomalyWsStatus).toHaveBeenCalledTimes(1);
        expect(screen.getByTestId('ws-subscribe-warning-banner')).toHaveTextContent(/实时行情推送/);
      });

      const derivCallsBeforeOnline = getDerivativesOverview.mock.calls.length;

      act(() => {
        window.dispatchEvent(new Event('offline'));
      });
      expect(await screen.findByTestId('network-offline-banner')).toHaveTextContent(/离线/);

      await act(async () => {
        window.dispatchEvent(new Event('online'));
      });

      await waitFor(() => {
        expect(screen.queryByTestId('network-offline-banner')).not.toBeInTheDocument();
        expect(getDerivativesOverview.mock.calls.length).toBeGreaterThan(derivCallsBeforeOnline);
        expect(getAnomalyWsStatus.mock.calls.length).toBeGreaterThanOrEqual(2);
        expect(checkAppUpdate.mock.calls.length).toBeGreaterThanOrEqual(2);
      });
    } finally {
      warnSpy.mockRestore();
    }
  }, 15000);
});
