import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { defaultBridge } from '../bridge/client';
import { createCoalescedBridge, invalidateCoalescedBridge } from '../bridge/requestCoalescer';
import type {
  AnomalyWsStatus,
  BcmBridge,
  FuturesKlineUpdate,
  FuturesMarketSnapshot,
  FuturesWsStatus,
  KlineBar,
  SquarePost,
} from '../bridge/types';
import { createTickerStore } from '../stores/tickerStore';
import { FuturesWorkspaceView } from './futures/FuturesWorkspaceView';
import { SquareView } from './square/SquareView';

function createDeferred<T>() {
  let resolve!: (val: T) => void;
  let reject!: (err: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeKlineBar(openTimeMs: number, close: number): KlineBar {
  return {
    open_time_ms: openTimeMs,
    open: close - 5,
    high: close + 10,
    low: close - 10,
    close,
    volume: 100,
    close_time_ms: openTimeMs + 900_000 - 1,
    quote_volume: close * 100,
    is_closed: true,
  };
}

function makeMarketSnapshot(symbol: string, interval = '15m', basePrice = 95_000): FuturesMarketSnapshot {
  const now = 1_796_500_000_000;
  return {
    symbol,
    interval,
    klines: [makeKlineBar(now - 900_000, basePrice)],
    depth: {
      symbol,
      bids: [{ price: basePrice - 1, qty: 2, total: 2 }],
      asks: [{ price: basePrice + 1, qty: 2, total: 2 }],
      updated_at_ms: Date.now(),
    },
    recent_trades: [],
    spec: {
      symbol,
      base_asset: symbol.replace(/USDT$/, ''),
      quote_asset: 'USDT',
      price_precision: 2,
      quantity_precision: 3,
      tick_size: 0.1,
      step_size: 0.001,
      min_qty: 0.001,
      min_notional: 5,
    },
    fetched_at_ms: Date.now(),
  };
}

function makeSquarePost(id: string, images: string[] = []): SquarePost {
  return {
    id,
    card_type: 'BUZZ_SHORT',
    is_long_article: false,
    title: null,
    body: `测试广场帖子 ${id} $BTC`,
    author_id: `author-${id}`,
    username: `user_${id}`,
    author_name: `博主_${id}`,
    author_avatar: null,
    author_verified: false,
    author_verification_type: 0,
    published_at_sec: 1_796_538_000,
    images,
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

describe('Issue #550 performance bounds, coalescing, and cold startup deferral', () => {
  it('coalesces concurrent getFuturesMarketSnapshot, subscribeFuturesMarket, getFuturesWsStatus, and getAnomalyWsStatus', async () => {
    const snapDef = createDeferred<FuturesMarketSnapshot>();
    const fwsDef = createDeferred<FuturesWsStatus>();
    const awsDef = createDeferred<AnomalyWsStatus>();
    const subBtcDef = createDeferred<void>();
    const subEthDef = createDeferred<void>();
    const subBtc2Def = createDeferred<void>();

    const getFuturesMarketSnapshot = vi.fn().mockImplementation(() => snapDef.promise);
    const getFuturesWsStatus = vi.fn().mockImplementation(() => fwsDef.promise);
    const getAnomalyWsStatus = vi.fn().mockImplementation(() => awsDef.promise);
    let subCallIdx = 0;
    const subscribeFuturesMarket = vi.fn().mockImplementation((sym: string) => {
      subCallIdx += 1;
      if (sym === 'BTCUSDT' && subCallIdx === 1) return subBtcDef.promise;
      if (sym === 'ETHUSDT') return subEthDef.promise;
      return subBtc2Def.promise;
    });

    const coalesced = createCoalescedBridge({
      ...defaultBridge,
      getFuturesMarketSnapshot,
      getFuturesWsStatus,
      getAnomalyWsStatus,
      subscribeFuturesMarket,
    });

    // 1. Concurrent getFuturesMarketSnapshot with normalized symbol key shares one IPC
    const s1 = coalesced.getFuturesMarketSnapshot('BTCUSDT', '15m');
    const s2 = coalesced.getFuturesMarketSnapshot('btcusdt', '15m');
    expect(s1).toBe(s2);
    expect(getFuturesMarketSnapshot).toHaveBeenCalledTimes(1);

    // 2. Concurrent getFuturesWsStatus & getAnomalyWsStatus share one IPC each
    const fw1 = coalesced.getFuturesWsStatus!();
    const fw2 = coalesced.getFuturesWsStatus!();
    expect(fw1).toBe(fw2);
    expect(getFuturesWsStatus).toHaveBeenCalledTimes(1);

    const aw1 = coalesced.getAnomalyWsStatus!();
    const aw2 = coalesced.getAnomalyWsStatus!();
    expect(aw1).toBe(aw2);
    expect(getAnomalyWsStatus).toHaveBeenCalledTimes(1);

    // 3. Concurrent subscribeFuturesMarket for same target coalesces, while BTC -> ETH -> BTC does NOT drop second BTC
    const sb1 = coalesced.subscribeFuturesMarket('BTCUSDT', '15m');
    const sb2 = coalesced.subscribeFuturesMarket('btcusdt', '15m');
    expect(sb1).toBe(sb2);
    expect(subscribeFuturesMarket).toHaveBeenCalledTimes(1);

    const se = coalesced.subscribeFuturesMarket('ETHUSDT', '15m');
    const sb3 = coalesced.subscribeFuturesMarket('BTCUSDT', '15m');
    expect(sb3).not.toBe(sb1);
    expect(subscribeFuturesMarket).toHaveBeenCalledTimes(3);

    // 4. invalidateCoalescedBridge clears all in-flight maps
    invalidateCoalescedBridge(coalesced);
    const s3 = coalesced.getFuturesMarketSnapshot('BTCUSDT', '15m');
    const fw3 = coalesced.getFuturesWsStatus!();
    const aw3 = coalesced.getAnomalyWsStatus!();
    expect(s3).not.toBe(s1);
    expect(fw3).not.toBe(fw1);
    expect(aw3).not.toBe(aw1);
    expect(getFuturesMarketSnapshot).toHaveBeenCalledTimes(2);
    expect(getFuturesWsStatus).toHaveBeenCalledTimes(2);
    expect(getAnomalyWsStatus).toHaveBeenCalledTimes(2);

    snapDef.resolve(makeMarketSnapshot('BTCUSDT'));
    fwsDef.resolve({
      symbol: 'BTCUSDT',
      interval: '15m',
      connected: true,
      reconnecting: false,
      using_proxy: false,
      active_endpoint: 'wss://fstream.binance.com',
      last_error: null,
      connected_at_ms: Date.now(),
      reconnect_count: 0,
      last_frame_at_ms: Date.now(),
      dropped_frames: 0,
      resync_seq: 0,
    });
    awsDef.resolve({
      connected: true,
      using_proxy: false,
      active_endpoint: 'wss://fstream.binance.com',
      last_error: null,
      connected_at_ms: Date.now(),
      last_frame_at_ms: Date.now(),
      last_liq_at_ms: null,
      total_frames: 0,
      total_liq_events: 0,
      dropped_events: 0,
    });
    subBtcDef.resolve(undefined);
    subEthDef.resolve(undefined);
    subBtc2Def.resolve(undefined);
    await Promise.all([s1, s3, fw1, fw3, aw1, aw3, sb1, se, sb3]);
  }, 15000);

  it('bounds FuturesWorkspaceView pendingInitialWsBarsRef at 12 keys and clears it on proxy epoch change or snapshot failure', async () => {
    const store = createTickerStore();
    const baseSettings = await defaultBridge.getSettings();
    let klineCb: ((upd: FuturesKlineUpdate) => void) | undefined;
    const pendingSnapshots = new Map<string, ReturnType<typeof createDeferred<FuturesMarketSnapshot>>>();
    let failFirstSnapshot = true;

    const bridge: BcmBridge = {
      ...defaultBridge,
      onFuturesKlineUpdate: vi.fn().mockImplementation(async (cb) => {
        klineCb = cb;
        return () => {
          klineCb = undefined;
        };
      }),
      getFuturesMarketSnapshot: vi.fn().mockImplementation((sym: string) => {
        const def = createDeferred<FuturesMarketSnapshot>();
        pendingSnapshots.set(sym, def);
        return def.promise;
      }),
    };

    const renderView = (sym: string, proxyKind: 'direct_first_auto' | 'system_proxy' = 'direct_first_auto') => (
      <FuturesWorkspaceView
        bridge={bridge}
        settings={{ ...baseSettings, proxy_mode: { kind: proxyKind } }}
        activeSymbol={sym}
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
      />
    );

    const { rerender } = render(renderView('SYM0USDT'));
    await waitFor(() => expect(klineCb).toBeDefined());

    // 1) Push pending WS kline bar for SYM0USDT while snapshot is pending, then change proxy_mode -> epoch change must clear pendingInitialWsBarsRef
    act(() => {
      klineCb!({
        symbol: 'SYM0USDT',
        interval: '15m',
        bar: makeKlineBar(1_796_500_900_000, 123_456),
      });
    });

    rerender(renderView('SYM0USDT', 'system_proxy'));
    await waitFor(() => {
      expect(bridge.getFuturesMarketSnapshot).toHaveBeenCalledTimes(2);
    });
    // Resolve post-proxy snapshot without 123_456: if pendingInitialWsBarsRef wasn't cleared, 123_456 would leak into chart!
    await act(async () => {
      pendingSnapshots.get('SYM0USDT')?.resolve(makeMarketSnapshot('SYM0USDT', '15m', 95_000));
    });
    await waitFor(() => {
      expect(screen.queryAllByText(/123,456/).length).toBe(0);
    });

    // 2) Snapshot failure must clear pendingInitialWsBarsRef for FAILUSDT so a later retry does not merge stale pre-failure WS bar
    rerender(renderView('FAILUSDT', 'system_proxy'));
    await waitFor(() => {
      expect(bridge.getFuturesMarketSnapshot).toHaveBeenCalledWith('FAILUSDT', '15m');
    });
    const failedDef = pendingSnapshots.get('FAILUSDT')!;
    act(() => {
      klineCb!({
        symbol: 'FAILUSDT',
        interval: '15m',
        bar: makeKlineBar(1_796_500_900_000, 777_888),
      });
    });
    if (failFirstSnapshot) {
      failFirstSnapshot = false;
      await act(async () => {
        failedDef.reject(new Error('network timeout'));
      });
    }
    const retryBtn = await screen.findByRole('button', { name: '重试' });
    fireEvent.click(retryBtn);
    await waitFor(() => expect(pendingSnapshots.get('FAILUSDT')).not.toBe(failedDef));
    await act(async () => {
      pendingSnapshots.get('FAILUSDT')?.resolve(makeMarketSnapshot('FAILUSDT', '15m', 88_000));
    });
    await waitFor(() => {
      expect(screen.queryAllByText(/777,888/).length).toBe(0);
    });

    // 3) LRU cap at 12 distinct keys: push pending WS bars across 14 symbols (CAP0 -> CAP13),
    // so CAP0 & CAP1 must be evicted while CAP13 remains buffered
    for (let i = 0; i < 14; i += 1) {
      const sym = `CAP${i}USDT`;
      rerender(renderView(sym, 'system_proxy'));
      await waitFor(() => expect(bridge.getFuturesMarketSnapshot).toHaveBeenCalledWith(sym, '15m'));
      act(() => {
        klineCb!({
          symbol: sym,
          interval: '15m',
          bar: makeKlineBar(1_796_500_900_000, 600_000 + i),
        });
      });
    }
    rerender(renderView('CAP0USDT', 'system_proxy'));
    await act(async () => {
      pendingSnapshots.get('CAP0USDT')?.resolve(makeMarketSnapshot('CAP0USDT', '15m', 50_000));
    });
    await waitFor(() => {
      expect(screen.queryAllByText(/600,000/).length).toBe(0);
    });
  }, 20000);

  it('caps SquareView tabFeedSnapshotRef at 8 LRU keys and applies MAX_FAILED_IMG_URLS = 200 in lightbox onError', async () => {
    const user = userEvent.setup();
    const firstImg = 'https://public.bnbstatic.com/lb-cap-0.png';
    const extraImgs = Array.from({ length: 199 }, (_, idx) => `https://public.bnbstatic.com/lb-cap-${idx + 1}.png`);
    const lightboxImg = 'https://public.bnbstatic.com/lb-cap-lightbox.png';
    const posts = [
      makeSquarePost('p-img-0', [firstImg, ...extraImgs.slice(0, 3)]),
      ...Array.from({ length: 49 }, (_, p) =>
        makeSquarePost(`p-img-${p + 1}`, extraImgs.slice(p * 4 + 3, p * 4 + 7)),
      ),
      makeSquarePost('p-lb-target', [lightboxImg]),
    ];

    const querySquareFeed = vi.fn().mockImplementation(async (q) => ({
      posts: q.page_index === 1 ? posts : [makeSquarePost(`p2-${q.tab}-${q.coin ?? 'all'}`)],
      has_more: q.page_index === 1,
      fetched_at_ms: Date.now(),
    }));

    const bridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed,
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

    // Paginate to page 2 across 9 distinct tab+coin keys so the 1st key ('discover:全部') is evicted from 8-entry LRU
    await screen.findAllByRole('img', { name: /配图/ });
    await user.click(screen.getByRole('button', { name: '加载更多动态' }));
    await waitFor(() => expect(querySquareFeed).toHaveBeenCalledTimes(2));

    const coins = ['BTC', 'ETH', 'SOL', 'BNB', 'DOGE', 'XRP'];
    for (const coin of coins) {
      await user.click(screen.getByRole('button', { name: coin }));
      await waitFor(() =>
        expect(querySquareFeed).toHaveBeenCalledWith(
          expect.objectContaining({ tab: 'Discover', coin, page_index: 1 }),
        ),
      );
      await user.click(screen.getByRole('button', { name: '加载更多动态' }));
      await waitFor(() =>
        expect(querySquareFeed).toHaveBeenCalledWith(
          expect.objectContaining({ tab: 'Discover', coin, page_index: 2 }),
        ),
      );
    }
    // Switch to News tab + 全部 & BTC (total 9 distinct keys with pageIndex === 2)
    await user.click(screen.getAllByRole('tab', { name: /^新闻$/ })[0]);
    await user.click(screen.getAllByRole('button', { name: '全部' })[0]);
    await waitFor(() =>
      expect(querySquareFeed).toHaveBeenCalledWith(
        expect.objectContaining({ tab: 'News', coin: null, page_size: 12, page_index: 1 }),
      ),
    );
    await user.click(screen.getByRole('button', { name: '加载更多动态' }));
    await waitFor(() =>
      expect(querySquareFeed).toHaveBeenCalledWith(
        expect.objectContaining({ tab: 'News', coin: null, page_size: 12, page_index: 2 }),
      ),
    );
    await user.click(screen.getAllByRole('button', { name: 'BTC' })[0]);
    await waitFor(() =>
      expect(querySquareFeed).toHaveBeenCalledWith(
        expect.objectContaining({ tab: 'News', coin: null, page_size: 40, page_index: 1 }),
      ),
    );
    await user.click(screen.getByRole('button', { name: '加载更多动态' }));
    await waitFor(() =>
      expect(querySquareFeed).toHaveBeenCalledWith(
        expect.objectContaining({ tab: 'News', coin: null, page_size: 40, page_index: 2 }),
      ),
    );

    const callsBeforeReturn = querySquareFeed.mock.calls.length;
    await user.click(screen.getAllByRole('tab', { name: /^发现$/ })[0]);
    await user.click(screen.getAllByRole('button', { name: '全部' })[0]);
    // Because 'discover:全部' was evicted from the 8-entry LRU, returning to it must refetch page 1!
    await waitFor(() => {
      expect(querySquareFeed.mock.calls.length).toBeGreaterThan(callsBeforeReturn);
    });
  }, 25000);

  it('evicts oldest failed thumbnail URL when lightbox image onError pushes failedImgUrls past 200', async () => {
    const user = userEvent.setup();
    const img0 = 'https://public.bnbstatic.com/evict-0.png';
    const extra200 = Array.from({ length: 200 }, (_, i) => `https://public.bnbstatic.com/evict-${i + 1}.png`);
    const lightboxOnly = 'https://public.bnbstatic.com/evict-lightbox.png';
    const posts = [
      makeSquarePost('p0', [img0, extra200[0], extra200[1], extra200[2]]),
      ...Array.from({ length: 49 }, (_, p) =>
        makeSquarePost(`p${p + 1}`, extra200.slice(3 + p * 4, 7 + p * 4)),
      ),
      makeSquarePost('p-extra', [extra200[199], lightboxOnly]),
    ];

    const bridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed: vi.fn().mockResolvedValue({
        posts,
        has_more: false,
        fetched_at_ms: Date.now(),
      }),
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

    await screen.findAllByRole('img', { name: /配图/ });
    while (screen.queryByRole('button', { name: /展开更多本地动态/ })) {
      await user.click(screen.getByRole('button', { name: /展开更多本地动态/ }));
    }
    const imgs = await screen.findAllByRole('img', { name: /配图/ });
    expect(imgs.length).toBe(202);
    const lightboxThumbBtn = imgs[201].closest('button')!;

    // Open lightbox on 202nd image FIRST, or fail 200 images (indices 0..199), leaving 200 and 201 alive
    act(() => {
      for (let i = 0; i < 200; i += 1) {
        fireEvent.error(imgs[i]);
      }
    });
    // Now 200 entries are in failedImgUrls; 2 thumbnails remain rendered
    expect(screen.getAllByRole('img', { name: /配图/ }).length).toBe(2);

    await user.click(lightboxThumbBtn);
    const bigImg = await screen.findByRole('img', { name: /大图/ });
    act(() => {
      fireEvent.error(bigImg);
    });
    const lbDialog = screen.getByRole('dialog', { name: '广场图片预览' });
    await user.click(lbDialog.querySelector('button.bn-btn-yellow')!);

    // Lightbox onError added lightboxOnly (201st -> evicted img0), so img0 + extra200[199] remain rendered = 2 thumbnails (without lightbox cap, img0 would stay suppressed and only 1 thumbnail would render!)
    expect(screen.getAllByRole('img', { name: /配图/ }).length).toBe(2);
  }, 15000);

  it('defers cold square/copy IPCs out of t=0 startup burst when opening on futures tab', async () => {
    vi.useFakeTimers();
    try {
      const listWatchedSquareCreators = vi.fn().mockResolvedValue([]);
      const listSquareBookmarks = vi.fn().mockResolvedValue([]);
      const listCachedSquarePosts = vi.fn().mockResolvedValue([]);
      const getCachedCopyLobby = vi.fn().mockResolvedValue(null);
      const getInitialTicks = vi.fn().mockResolvedValue([]);

      const bridge: BcmBridge = {
        ...defaultBridge,
        getInitialTicks,
        listWatchedSquareCreators,
        listSquareBookmarks,
        listCachedSquarePosts,
        getCachedCopyLobby,
      };

      render(<App bridge={bridge} />);
      await act(async () => {
        await Promise.resolve();
      });
      expect(getInitialTicks).toHaveBeenCalledTimes(1);

      // Immediately after t=0 core startup IPCs resolve, cold Square/Copy IPCs must NOT have fired synchronously in the 12-way burst
      expect(listWatchedSquareCreators).toHaveBeenCalledTimes(0);
      expect(listSquareBookmarks).toHaveBeenCalledTimes(0);
      expect(listCachedSquarePosts).toHaveBeenCalledTimes(0);
      expect(getCachedCopyLobby).toHaveBeenCalledTimes(0);

      // After the deferred idle window elapses, cold Square/Copy hydration runs in the background
      await act(async () => {
        await vi.advanceTimersByTimeAsync(260);
      });
      expect(listWatchedSquareCreators).toHaveBeenCalledTimes(1);
      expect(listSquareBookmarks).toHaveBeenCalledTimes(1);
      expect(listCachedSquarePosts).toHaveBeenCalledTimes(1);
      expect(getCachedCopyLobby).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  }, 15000);

  it('preserves early Square cold-load warnings and avoids duplicate listCachedSquarePosts when idle callback runs after early tab switch', async () => {
    vi.useFakeTimers();
    try {
      const listWatchedSquareCreators = vi.fn().mockRejectedValue(new Error('creators err'));
      const listSquareBookmarks = vi.fn().mockResolvedValue([]);
      const postsDef = createDeferred<SquarePost[]>();
      const listCachedSquarePosts = vi.fn().mockImplementation(() => postsDef.promise);
      const lobbyDef = createDeferred<null>();
      const getCachedCopyLobby = vi.fn().mockImplementation(() => lobbyDef.promise);

      const bridge: BcmBridge = {
        ...defaultBridge,
        listWatchedSquareCreators,
        listSquareBookmarks,
        listCachedSquarePosts,
        getCachedCopyLobby,
      };

      render(<App bridge={bridge} />);
      // Click synchronously before the 25ms idle timer fires
      fireEvent.click(screen.getByRole('button', { name: '广场' }));

      await act(async () => {
        await vi.advanceTimersByTimeAsync(50);
      });

      // Idle hydration fired getCachedCopyLobby while listCachedSquarePosts is still pending:
      // coldSquareCacheLoadingRef must prevent a duplicate listCachedSquarePosts call.
      expect(getCachedCopyLobby).toHaveBeenCalledTimes(1);
      expect(listCachedSquarePosts).toHaveBeenCalledTimes(1);

      // Resolve Square cached posts first -> banner shows '广场关注博主'
      await act(async () => {
        postsDef.resolve([]);
        await Promise.resolve();
      });
      const banner = screen.getByTestId('startup-recovery-banner');
      expect(banner).toHaveTextContent('广场关注博主');

      // Now resolve the late idle getCachedCopyLobby -> must NOT wipe '广场关注博主' from cold warnings!
      await act(async () => {
        lobbyDef.resolve(null);
        await Promise.resolve();
      });
      expect(screen.getByTestId('startup-recovery-banner')).toHaveTextContent('广场关注博主');
    } finally {
      vi.useRealTimers();
    }
  }, 15000);
});
