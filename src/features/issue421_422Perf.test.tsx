/// <reference types="vite/client" />
import { Profiler } from 'react';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { defaultBridge } from '../bridge/client';
import { createCoalescedBridge } from '../bridge/requestCoalescer';
import type { BcmBridge, SquarePost } from '../bridge/types';
import { AutoStrategyView } from './strategy/AutoStrategyView';
import { SquareView } from './square/SquareView';
import signalToastSrc from '../windows/alert-overlay/SignalToast.tsx?raw';
import autoStrategySrc from './strategy/AutoStrategyView.tsx?raw';
import copyTradingSrc from './copy-trading/CopyTradingView.tsx?raw';
import tokensCss from '../design-system/tokens.css?raw';

function makePostWithImages(id: string, imgUrls: string[]): SquarePost {
  return {
    id,
    card_type: 'BUZZ_SHORT',
    is_long_article: false,
    title: null,
    body: `帖子 ${id}`,
    author_id: `a-${id}`,
    username: `u_${id}`,
    author_name: `博主_${id}`,
    author_avatar: null,
    author_verified: false,
    author_verification_type: 0,
    published_at_sec: 1796538000,
    images: imgUrls,
    coin_tags: [],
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

describe('Performance & Bundle Split Regressions (#421, #422)', () => {
  it('pauses 45s endpoint health polling when hidden and skips re-render on identical snapshots (#421)', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let hidden = false;
    const origDesc = Object.getOwnPropertyDescriptor(document, 'hidden');
    Object.defineProperty(document, 'hidden', {
      configurable: true,
      get: () => hidden,
    });

    try {
      const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
      const baseEps = await defaultBridge.getEndpointHealth();
      const getEndpointHealth = vi.fn().mockImplementation(async () =>
        baseEps.map((e) => ({ ...e })),
      );
      const bridge: BcmBridge = { ...defaultBridge, getEndpointHealth };
      const commits: string[] = [];

      render(
        <Profiler
          id="app-ep-test"
          onRender={(_id, phase) => {
            commits.push(phase);
          }}
        >
          <App bridge={bridge} />
        </Profiler>,
      );

      await waitFor(() => {
        expect(getEndpointHealth).toHaveBeenCalledTimes(1);
      });
      // Switch to 学院 so FuturesWorkspaceView's 15s derivatives polling does not drive unrelated App commits
      await user.click(screen.getByRole('button', { name: '学院' }));
      expect(await screen.findByText('币安合约跟单实战交易学院')).toBeInTheDocument();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(100);
      });

      // Hidden: advancing 50s must trigger 0 background endpoint polls
      hidden = true;
      await act(async () => {
        await vi.advanceTimersByTimeAsync(50_000);
      });
      expect(getEndpointHealth).toHaveBeenCalledTimes(1);

      // Visible with identical endpoint payload: poll fires, but React tree does not commit a redundant re-render
      hidden = false;
      const commitsBeforePoll = commits.length;
      await act(async () => {
        await vi.advanceTimersByTimeAsync(45_000);
      });
      expect(getEndpointHealth).toHaveBeenCalledTimes(2);
      expect(commits.length).toBe(commitsBeforePoll);
    } finally {
      if (origDesc) {
        Object.defineProperty(document, 'hidden', origDesc);
      } else {
        delete (document as { hidden?: boolean }).hidden;
      }
      vi.useRealTimers();
    }
  }, 15000);

  it('skips duplicate listCachedSquarePosts when empty and avoids 12-way IPC storm on short focus resume (#421)', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    try {
      const listCachedSquarePosts = vi.fn().mockResolvedValue([]);
      const listSquareBookmarks = vi.fn().mockResolvedValue([]);
      const getCachedCopyLobby = vi.fn().mockResolvedValue(null);
      const getCachedTraderSnapshots = vi.fn().mockResolvedValue([]);
      const getFuturesMarketSnapshot = vi.fn().mockImplementation((sym, tf) =>
        defaultBridge.getFuturesMarketSnapshot(sym, tf),
      );
      const bridge: BcmBridge = {
        ...defaultBridge,
        listCachedSquarePosts,
        listSquareBookmarks,
        getCachedCopyLobby,
        getCachedTraderSnapshots,
        getFuturesMarketSnapshot,
      };

      render(<App bridge={bridge} />);
      await waitFor(() => {
        expect(listCachedSquarePosts).toHaveBeenCalledTimes(1);
      });

      // First visit to 广场 checks SQLite once in case pre-warm populated it, then subsequent switches reuse bootstrapped empty state
      await user.click(screen.getByRole('button', { name: '广场' }));
      expect(await screen.findByText(/币安广场/)).toBeInTheDocument();
      const afterFirstSquareVisit = listCachedSquarePosts.mock.calls.length;
      await user.click(screen.getByRole('button', { name: '合约' }));
      await user.click(screen.getByRole('button', { name: '广场' }));
      expect(await screen.findByText(/币安广场/)).toBeInTheDocument();
      expect(listCachedSquarePosts).toHaveBeenCalledTimes(afterFirstSquareVisit);

      // Short focus resume after 15s (not offline->online) must NOT replay all 12 startup IPCs
      await act(async () => {
        await vi.advanceTimersByTimeAsync(15_000);
        window.dispatchEvent(new Event('focus'));
      });
      expect(listSquareBookmarks).toHaveBeenCalledTimes(1);
      expect(getCachedCopyLobby).toHaveBeenCalledTimes(1);
      expect(getCachedTraderSnapshots).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  }, 15000);

  it('coalesces concurrent getSecretStatus IPC calls and caches AnomalyRadar non-5m & MemeRadarTab state (#421)', async () => {
    const user = userEvent.setup();
    const getSecretStatus = vi.fn().mockImplementation(async () => {
      await new Promise((r) => setTimeout(r, 20));
      return defaultBridge.getSecretStatus();
    });
    const getMemeRadarState = vi.fn().mockImplementation(() => defaultBridge.getMemeRadarState());
    const getDerivativesOverview = vi.fn().mockImplementation((sym, per) =>
      defaultBridge.getDerivativesOverview(sym, per),
    );

    const rawBridge: BcmBridge = {
      ...defaultBridge,
      getSecretStatus,
      getMemeRadarState,
      getDerivativesOverview,
    };
    const coalesced = createCoalescedBridge(rawBridge);

    // 1) Concurrent getSecretStatus coalesced to 1 underlying IPC
    const [s1, s2] = await Promise.all([coalesced.getSecretStatus(), coalesced.getSecretStatus()]);
    expect(s1).toEqual(s2);
    expect(getSecretStatus).toHaveBeenCalledTimes(1);

    // 2) AnomalyRadarView caches non-5m (15m) period across section switches within TTL
    const { unmount: unmountApp } = render(<App bridge={rawBridge} />);
    await user.click(await screen.findByRole('button', { name: '数据与异动' }));
    expect(await screen.findByText('BTCUSDT 合约持仓量 (OI)')).toBeInTheDocument();
    await user.click(screen.getByRole('tab', { name: '15m' }));
    await waitFor(() => {
      expect(getDerivativesOverview).toHaveBeenCalledWith('BTCUSDT', '15m');
    });
    const calls15mAfterSwitch = getDerivativesOverview.mock.calls.filter(
      ([, per]) => per === '15m',
    ).length;
    await user.click(screen.getByRole('button', { name: '合约' }));
    await user.click(screen.getByRole('button', { name: '数据与异动' }));
    expect(await screen.findByText('BTCUSDT 合约持仓量 (OI)')).toBeInTheDocument();
    expect(
      getDerivativesOverview.mock.calls.filter(([, per]) => per === '15m').length,
    ).toBe(calls15mAfterSwitch);
    unmountApp();

    // 3) AutoStrategyView caches MemeRadarTab state across sub-tab switches
    render(<AutoStrategyView bridge={rawBridge} />);
    await user.click(await screen.findByRole('tab', { name: /链上 P 小将/ }));
    expect(await screen.findByText(/1\. 扫链筛选条件与模拟资金管理/)).toBeInTheDocument();
    expect(getMemeRadarState).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole('tab', { name: /合约量化/ }));
    await user.click(screen.getByRole('tab', { name: /链上 P 小将/ }));
    expect(await screen.findByText(/1\. 扫链筛选条件与模拟资金管理/)).toBeInTheDocument();
    expect(getMemeRadarState).toHaveBeenCalledTimes(1);
  }, 20000);

  it('caps SquareView failedImgUrls at 200 entries so long sessions stay bounded (#421)', async () => {
    const user = userEvent.setup();
    const posts = Array.from({ length: 60 }, (_, p) =>
      makePostWithImages(`img-${p}`, [
        `https://public.bnbstatic.com/img-${p}-0.png`,
        `https://public.bnbstatic.com/img-${p}-1.png`,
        `https://public.bnbstatic.com/img-${p}-2.png`,
        `https://public.bnbstatic.com/img-${p}-3.png`,
      ]),
    );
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
    expect(imgs.length).toBe(240);
    act(() => {
      for (const img of imgs) {
        fireEvent.error(img);
      }
    });
    // Because failedImgUrls is capped at 200, the oldest 40 failed URLs are evicted and remain rendered
    const remainingImgs = screen.queryAllByRole('img', { name: /配图/ });
    expect(remainingImgs.length).toBe(40);
  }, 15000);

  it('isolates #alert-overlay from heavy priceFormat/icons, lazy-loads sub-views, and splits feature CSS (#422)', () => {
    expect(signalToastSrc).not.toContain('priceFormat');
    expect(signalToastSrc).not.toContain("from '../../design-system/icons'");
    expect(autoStrategySrc).not.toMatch(/^import\s+\{[^}]*MemeRadarTab[^}]*\}\s+from\s+['"]\.\/MemeRadarTab['"]/m);
    expect(autoStrategySrc).toMatch(/lazyWithRetry/);
    expect(copyTradingSrc).not.toMatch(/^import\s+\{[^}]*LeadTraderDetailView[^}]*\}\s+from\s+['"]\.\/LeadTraderDetailView['"]/m);
    expect(copyTradingSrc).toMatch(/lazyWithRetry/);

    // Route-specific CSS blocks must be split out of global tokens.css
    expect(tokensCss).not.toContain('.ct-hero {');
    expect(tokensCss).not.toContain('.ar-kpi-grid {');
    expect(tokensCss).not.toContain('.sq-shell {');
    expect(tokensCss).not.toContain('.ac-reader {');
    expect(tokensCss).not.toContain('.as-container {');

    // Shared layout/header rules moved back into tokens.css must stay present
    expect(tokensCss).toContain('.ct-select {');
    expect(tokensCss).toContain('.ct-skeleton-line {');
    expect(tokensCss).toContain('@media (max-width: 420px)');
    expect(tokensCss).toContain('@media (max-height: 760px) and (min-width: 768px)');
    expect(autoStrategySrc).toContain('cacheEpoch');
  });
});
