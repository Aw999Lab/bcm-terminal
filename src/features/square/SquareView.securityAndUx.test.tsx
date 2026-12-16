import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { defaultBridge } from '../../bridge/client';
import { DEMO_SQUARE_POSTS } from '../../bridge/demoFixtures';
import type { BcmBridge, SquarePost, WatchedSquareCreatorRecord } from '../../bridge/types';
import { createTickerStore } from '../../stores/tickerStore';
import { SquareView } from './SquareView';

const BTC_POST_1: SquarePost = {
  ...DEMO_SQUARE_POSTS[0],
  id: 'sq-btc-1',
  author_id: 'uid-btc-1',
  username: 'btc_alpha',
  author_name: 'BTC观测站',
  body: '$BTC 日线级别放量突破，附带 K 线图与恶意链接过滤测试',
  images: [
    'https://public.bnbstatic.com/image/kline-btc.png',
    'javascript:alert(1)',
    'http://insecure.example/leak.png',
    'data:image/svg+xml;base64,PHN2Zz4=',
  ],
  coin_tags: [
    {
      code: 'BTC',
      futures_symbol: 'BTCUSDT',
      price: '96000',
      price_change_pct: 9.2,
      logo_url: null,
    },
    {
      code: 'MYCOIN',
      futures_symbol: 'MYCOINUSDT',
      price: '1.23',
      price_change_pct: -2.4,
      logo_url: null,
    },
  ],
};

const BTC_POST_2: SquarePost = {
  ...DEMO_SQUARE_POSTS[1],
  id: 'sq-btc-2',
  author_id: 'uid-btc-2',
  username: 'btc_beta',
  author_name: '趋势猎手',
  body: '$BTC 回踩支撑位观察',
  images: [],
  coin_tags: [
    {
      code: 'BTC',
      futures_symbol: 'BTCUSDT',
      price: '95500',
      price_change_pct: 5.55,
      logo_url: null,
    },
  ],
};

const ETH_NEWS_POST: SquarePost = {
  ...DEMO_SQUARE_POSTS[2],
  id: 'sq-eth-news',
  author_id: 'uid-news-1',
  username: 'binance_news',
  author_name: '币安快讯',
  title: '美联储议息与 $ETH 生态动态',
  body: 'OpenAI 与以太坊 $ETH 市场快讯',
  images: [],
  coin_tags: [
    {
      code: 'ETH',
      futures_symbol: 'ETHUSDT',
      price: '3600',
      price_change_pct: 1.8,
      logo_url: null,
    },
  ],
};

describe('SquareView security, detail images, cross-tab coin filter, live ticker override & mobile UX (#273, #325, #326, #327, #330)', () => {
  it('filters unsafe image URLs, enforces no-referrer, and renders uncropped detail media container (#273, #325)', async () => {
    const user = userEvent.setup();
    const bridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [BTC_POST_1],
        has_more: false,
        fetched_at_ms: 1,
      }),
      getSquareComments: vi.fn().mockResolvedValue({
        post_id: BTC_POST_1.id,
        comments: [],
        has_more: false,
        page_index: 1,
      }),
    };

    const { container } = render(
      <SquareView
        bridge={bridge}
        watchedCreators={[]}
        bookmarks={[]}
        cachedPosts={[]}
        liveNewPosts={[]}
        onRefreshWatchedCreators={vi.fn()}
        onRefreshBookmarks={vi.fn()}
        onJumpToFuturesChart={vi.fn()}
        proxyMode={{ kind: 'direct_first_auto' }}
      />,
    );

    // Only the single valid https:// image renders in feed card (unsafe schemes stripped)
    const imgs = await screen.findAllByAltText(/配图/);
    expect(imgs).toHaveLength(1);
    expect(imgs[0]).toHaveAttribute('src', 'https://public.bnbstatic.com/image/kline-btc.png');
    expect(imgs[0]).toHaveAttribute('referrerpolicy', 'no-referrer');

    // Open lightbox and verify referrerPolicy="no-referrer"
    await user.click(screen.getByRole('button', { name: '查看大图 1' }));
    const bigImg = await screen.findByAltText('大图 1');
    expect(bigImg).toHaveAttribute('referrerpolicy', 'no-referrer');
    await user.click(screen.getByRole('button', { name: '关闭' }));

    // Open post detail: verify uncropped detail image grid classes are applied
    await user.click(container.querySelector('.sq-post-card')!);
    expect(await screen.findByRole('button', { name: '← 返回广场' })).toBeInTheDocument();
    const detailGrid = container.querySelector('.sq-detail-img-grid.sq-detail-single-img');
    expect(detailGrid).toBeInTheDocument();
    const detailImg = within(detailGrid as HTMLElement).getByAltText('配图 1');
    expect(detailImg).toHaveAttribute('referrerpolicy', 'no-referrer');

    // Broken image error hides the failed image cleanly
    fireEvent.error(detailImg);
    expect(container.querySelector('.sq-detail-img-grid')).not.toBeInTheDocument();
  });

  it('applies selected coin filter consistently across Discover, News, Watched, and Bookmarks tabs (#326)', async () => {
    const user = userEvent.setup();
    const bridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed: vi.fn().mockImplementation(async (q) => {
        if (q.tab === 'News') {
          return { posts: [ETH_NEWS_POST, BTC_POST_2], has_more: false, fetched_at_ms: 2 };
        }
        return { posts: [BTC_POST_1, ETH_NEWS_POST], has_more: false, fetched_at_ms: 1 };
      }),
    };

    render(
      <SquareView
        bridge={bridge}
        watchedCreators={[
          {
            author_id: 'uid-btc-1',
            username: 'btc_alpha',
            author_name: 'BTC观测站',
            avatar_url: null,
            alerts_enabled: true,
            phone_call_enabled: false,
            last_seen_post_id: null,
            last_seen_post_ts: null,
            added_at_ms: 1,
          },
          {
            author_id: 'uid-news-1',
            username: 'binance_news',
            author_name: '币安快讯',
            avatar_url: null,
            alerts_enabled: true,
            phone_call_enabled: false,
            last_seen_post_id: null,
            last_seen_post_ts: null,
            added_at_ms: 1,
          },
        ]}
        bookmarks={[BTC_POST_1, ETH_NEWS_POST]}
        cachedPosts={[BTC_POST_1, ETH_NEWS_POST]}
        liveNewPosts={[]}
        onRefreshWatchedCreators={vi.fn()}
        onRefreshBookmarks={vi.fn()}
        onJumpToFuturesChart={vi.fn()}
        proxyMode={{ kind: 'direct_first_auto' }}
      />,
    );

    const leftNav = screen.getByRole('complementary', { name: '广场导航栏' });
    await user.click(within(leftNav).getByRole('button', { name: 'BTC' }));
    expect(await screen.findByText('发现广场 · $BTC')).toBeInTheDocument();

    // Switch to News: BTC filter stays highlighted, queries expanded window (page_size=40), title reflects · $BTC, and ETH-only news is filtered out
    await user.click(within(leftNav).getByRole('tab', { name: '新闻' }));
    expect(await screen.findByText('币安快讯与长文 · $BTC')).toBeInTheDocument();
    expect(bridge.querySquareFeed).toHaveBeenCalledWith(
      expect.objectContaining({ tab: 'News', page_index: 1, page_size: 40, coin: null }),
    );
    expect(screen.getByText(/回踩支撑位观察/)).toBeInTheDocument();
    expect(screen.queryByText(/美联储议息/)).not.toBeInTheDocument();

    // Clicking ETH while on News stays on News, re-queries page 1 with page_size=40, and updates the filter
    await user.click(within(leftNav).getByRole('button', { name: 'ETH' }));
    expect(await screen.findByText('币安快讯与长文 · $ETH')).toBeInTheDocument();
    expect(screen.getByText(/美联储议息/)).toBeInTheDocument();
    expect(screen.queryByText(/回踩支撑位观察/)).not.toBeInTheDocument();

    // Switch to Watched: ETH filter remains active
    await user.click(within(leftNav).getByRole('tab', { name: /监控博主/ }));
    expect(await screen.findByText('已监控创作者动态 (2) · $ETH')).toBeInTheDocument();
    expect(screen.getByText(/美联储议息/)).toBeInTheDocument();
    expect(screen.queryByText(/日线级别放量突破/)).not.toBeInTheDocument();

    // Switch to Bookmarks: ETH filter remains active
    await user.click(within(leftNav).getByRole('tab', { name: /书签/ }));
    expect(await screen.findByText('本地书签收藏 (2) · $ETH')).toBeInTheDocument();
    expect(screen.getByText(/美联储议息/)).toBeInTheDocument();
    expect(screen.queryByText(/日线级别放量突破/)).not.toBeInTheDocument();
  }, 15000);

  it('overrides stale post coin-tag percentages with live futures tickerStore data and labels unmatched snapshots (#327)', async () => {
    const tickerStore = createTickerStore();
    // open=100, last=104.5 -> +4.50%
    tickerStore.setInitial([
      {
        symbol: 'BTCUSDT',
        last_price: 104.5,
        open_price: 100,
        high_price: 105,
        low_price: 99,
        quote_volume: 1_000_000_000,
        event_time_ms: 1796539000000,
      },
    ]);

    const bridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [BTC_POST_1, BTC_POST_2],
        has_more: false,
        fetched_at_ms: 1,
      }),
    };

    render(
      <SquareView
        bridge={bridge}
        watchedCreators={[]}
        bookmarks={[]}
        cachedPosts={[]}
        liveNewPosts={[]}
        tickerStore={tickerStore}
        onRefreshWatchedCreators={vi.fn()}
        onRefreshBookmarks={vi.fn()}
        onJumpToFuturesChart={vi.fn()}
        proxyMode={{ kind: 'direct_first_auto' }}
      />,
    );

    // Both posts' $BTC tags must unify to +4.50% (overriding 9.2% and 5.55% stale snapshots)
    const btcButtons = await screen.findAllByRole('button', { name: /\$BTC.*K线→/ });
    expect(btcButtons).toHaveLength(2);
    for (const btn of btcButtons) {
      expect(btn).toHaveTextContent('+4.50%');
      expect(btn).not.toHaveTextContent('9.20%');
      expect(btn).not.toHaveTextContent('5.55%');
      expect(btn.title).toContain('实时合约 24h 涨跌');
    }

    // Unmatched coin tag preserves snapshot with explicit snapshot indicator & tooltip
    const myCoinBtn = screen.getByRole('button', { name: /\$MYCOIN.*K线→/ });
    expect(myCoinBtn).toHaveTextContent('-2.40% (快照)');
    expect(myCoinBtn.title).toContain('发帖时快照');

    // Live ticker batch updates reflected automatically
    act(() => {
      tickerStore.applyBatch([
        {
          symbol: 'BTCUSDT',
          last_price: 106.0,
          open_price: 100,
          high_price: 106.5,
          low_price: 99,
          quote_volume: 1_100_000_000,
          event_time_ms: 1796539005000,
        },
      ]);
    });
    await waitFor(() => {
      const updatedButtons = screen.getAllByRole('button', { name: /\$BTC.*K线→/ });
      expect(updatedButtons).toHaveLength(2);
      for (const btn of updatedButtons) {
        expect(btn).toHaveTextContent('+6.00%');
      }
    });
  });

  it('displays explicit "刷新中" loading label instead of "..." on mobile Square refresh button (#330)', async () => {
    let resolveFeed!: (v: { posts: SquarePost[]; has_more: boolean; fetched_at_ms: number }) => void;
    const pending = new Promise<{ posts: SquarePost[]; has_more: boolean; fetched_at_ms: number }>(
      (res) => {
        resolveFeed = res;
      },
    );
    const bridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed: vi.fn().mockReturnValue(pending),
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
        proxyMode={{ kind: 'direct_first_auto' }}
      />,
    );

    const mobileRefreshBtn = await screen.findByRole('button', { name: '刷新广场动态' });
    expect(mobileRefreshBtn).toHaveTextContent('刷新中');
    expect(mobileRefreshBtn.textContent).not.toBe('...');

    await act(async () => {
      resolveFeed({ posts: [], has_more: false, fetched_at_ms: 1 });
    });

    await waitFor(() => {
      expect(mobileRefreshBtn).toHaveTextContent('刷新');
    });
  });

  it('applies tabular-nums (.num) to watched creator last-captured timestamps in sidebar (#295)', async () => {
    const bridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed: vi.fn().mockResolvedValue({ posts: [], has_more: false, fetched_at_ms: 1 }),
    };

    render(
      <SquareView
        bridge={bridge}
        watchedCreators={[
          {
            author_id: 'author-295',
            username: 'monitor_test_295',
            author_name: '监控测试号',
            avatar_url: '',
            alerts_enabled: true,
            phone_call_enabled: false,
            last_seen_post_id: 'post-295',
            last_seen_post_ts: 1_796_539_000_000,
            added_at_ms: 1_796_530_000_000,
          },
        ]}
        bookmarks={[]}
        cachedPosts={[]}
        liveNewPosts={[]}
        onRefreshWatchedCreators={vi.fn()}
        onRefreshBookmarks={vi.fn()}
        onJumpToFuturesChart={vi.fn()}
        proxyMode={{ kind: 'direct_first_auto' }}
      />,
    );

    const capturedLabel = await screen.findByText(/最近捕获 /);
    expect(capturedLabel).toHaveClass('num');
  });

  it('strips repeated leading @, enforces input maxLength/control-char rejection, and caches search index without re-running formatSquareText per keystroke (#397, #391)', async () => {
    const user = userEvent.setup();
    const formatMod = await import('./formatSquareText');
    const formatSpy = vi.spyOn(formatMod, 'formatSquareText');

    const upsertWatchedSquareCreator = vi.fn(async (creator) => [creator]);
    const bridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [BTC_POST_1, ETH_NEWS_POST],
        has_more: false,
        fetched_at_ms: 1,
      }),
      upsertWatchedSquareCreator,
    };

    const { container } = render(
      <SquareView
        bridge={bridge}
        watchedCreators={[]}
        bookmarks={[]}
        cachedPosts={[]}
        liveNewPosts={[]}
        onRefreshWatchedCreators={vi.fn()}
        onRefreshBookmarks={vi.fn()}
        onJumpToFuturesChart={vi.fn()}
        proxyMode={{ kind: 'direct_first_auto' }}
      />,
    );

    expect(container.querySelector('.sq-shell')).toBeInTheDocument();
    await screen.findByText(/日线级别放量突破/);

    const authorInput = screen.getByLabelText('广场作者 ID 或用户名') as HTMLInputElement;
    const nameInput = screen.getByLabelText('广场作者显示昵称') as HTMLInputElement;
    const filterInput = screen.getByLabelText('筛选广场动态') as HTMLInputElement;

    expect(authorInput.maxLength).toBe(256);
    expect(nameInput.maxLength).toBe(64);
    expect(filterInput.maxLength).toBe(120);

    // Multi-@ prefix and control chars are stripped on manual creator submit
    await user.type(authorInput, '  @@@alpha_trader\u0007  ');
    await user.type(nameInput, 'Alpha\u0000主理人');
    await user.click(screen.getByRole('button', { name: '添加监控博主' }));

    await waitFor(() => {
      expect(upsertWatchedSquareCreator).toHaveBeenCalledWith(
        expect.objectContaining({
          author_id: 'alpha_trader',
          username: 'alpha_trader',
          author_name: 'Alpha主理人',
        }),
      );
    });

    // Typing search keywords must NOT synchronously re-run formatSquareText per post per keystroke
    const callsBeforeSearch = formatSpy.mock.calls.length;
    await user.type(filterInput, '以太坊');

    await waitFor(() => {
      expect(screen.getByText(/美联储议息/)).toBeInTheDocument();
      expect(screen.queryByText(/日线级别放量突破/)).not.toBeInTheDocument();
    });
    const callsDuringSearch = formatSpy.mock.calls.length - callsBeforeSearch;
    // Initial render already formatted/cached; incremental keystrokes should not re-parse all post bodies repeatedly
    expect(callsDuringSearch).toBeLessThanOrEqual(4);

    formatSpy.mockRestore();
  }, 15000);

  it('clears stale creator filter when removing watched creator, refreshes watched without wiping multi-page Discover feed, and shows lightbox fallback on broken image (#480)', async () => {
    const user = userEvent.setup();
    let watched: WatchedSquareCreatorRecord[] = [
      {
        author_id: 'uid-btc-1',
        username: 'btc_alpha',
        author_name: 'BTC观测站',
        avatar_url: null,
        alerts_enabled: true,
        phone_call_enabled: false,
        last_seen_post_id: null,
        last_seen_post_ts: null,
        added_at_ms: 1,
      },
      {
        author_id: 'uid-btc-2',
        username: 'btc_beta',
        author_name: '趋势猎手',
        avatar_url: null,
        alerts_enabled: true,
        phone_call_enabled: false,
        last_seen_post_id: null,
        last_seen_post_ts: null,
        added_at_ms: 2,
      },
    ];
    const page2Post: SquarePost = {
      ...BTC_POST_2,
      id: 'sq-discover-p2',
      body: '发现流第二页独有帖子内容',
    };
    const bridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed: vi.fn().mockImplementation(async (q) => {
        if (q.page_index === 2) {
          return { posts: [page2Post], has_more: false, fetched_at_ms: 2 };
        }
        return { posts: [BTC_POST_1, BTC_POST_2], has_more: true, fetched_at_ms: 1 };
      }),
      listCachedSquarePosts: vi.fn().mockResolvedValue([BTC_POST_1, BTC_POST_2]),
      removeWatchedSquareCreator: vi.fn().mockImplementation(async (authorId: string) => {
        watched = watched.filter((c) => c.author_id !== authorId);
        return watched;
      }),
    };

    const React = await import('react');
    const contextHistory: Array<{ pageIndex: number; feedFetchedAtMs?: number }> = [];
    const onContextSpy = vi.fn((ctx) => {
      contextHistory.push({ pageIndex: ctx.pageIndex, feedFetchedAtMs: ctx.feedFetchedAtMs });
    });
    const WrapperWithCtx = () => {
      const [creators, setCreators] = React.useState(watched);
      return (
        <SquareView
          bridge={bridge}
          watchedCreators={creators}
          bookmarks={[]}
          cachedPosts={[BTC_POST_1, BTC_POST_2]}
          liveNewPosts={[]}
          onContextChange={onContextSpy}
          onRefreshWatchedCreators={setCreators}
          onRefreshBookmarks={vi.fn()}
          onJumpToFuturesChart={vi.fn()}
          proxyMode={{ kind: 'direct_first_auto' }}
        />
      );
    };
    render(<WrapperWithCtx />);

    // 1) Load page 2 in Discover
    await screen.findByText(/日线级别放量突破/);
    await user.click(screen.getByRole('button', { name: '加载更多动态' }));
    expect(await screen.findByText(/发现流第二页独有帖子内容/)).toBeInTheDocument();

    // 2) Switch to Watched tab and refresh -> Discover's page-2 post must NOT be wiped
    const leftNav = screen.getByRole('complementary', { name: '广场导航栏' });
    await user.click(within(leftNav).getByRole('tab', { name: /监控/ }));
    await user.click(screen.getByRole('button', { name: '刷新动态' }));
    await waitFor(() => expect(bridge.listCachedSquarePosts).toHaveBeenCalled());

    // 2b) When live querySquareFeed fails on Watched refresh while SQLite cache succeeds, surface error AND keep cached posts
    (bridge.querySquareFeed as ReturnType<typeof vi.fn>).mockRejectedValueOnce(new Error('network timeout'));
    await user.click(screen.getByRole('button', { name: '刷新动态' }));
    expect(await screen.findByText(/拉取广场动态失败：/)).toBeInTheDocument();
    expect(screen.getByText(/回踩支撑位观察/)).toBeInTheDocument();

    // 3) Select creator chip 'BTC观测站', then remove 'BTC观测站' from sidebar -> filter clears and '趋势猎手' post stays visible (no fake blank)
    await user.click(screen.getByRole('button', { name: 'BTC观测站' }));
    expect(screen.queryByText(/回踩支撑位观察/)).not.toBeInTheDocument();
    const removeBtns = screen.getAllByRole('button', { name: /移除监控博主/ });
    await user.click(removeBtns[0]);
    expect(screen.queryByText(/回踩支撑位观察/)).not.toBeInTheDocument();
    await user.click(await screen.findByRole('button', { name: /确认移除监控博主/ }));
    expect(await screen.findByText(/回踩支撑位观察/)).toBeInTheDocument();

    // 4) Switch back to Discover -> page 2 post AND non-zero feedFetchedAtMs are still preserved
    await user.click(within(leftNav).getByRole('tab', { name: '发现' }));
    expect(await screen.findByText(/发现流第二页独有帖子内容/)).toBeInTheDocument();
    await waitFor(() => {
      const last = contextHistory[contextHistory.length - 1];
      expect(last?.pageIndex).toBe(2);
      expect(last?.feedFetchedAtMs ?? 0).toBeGreaterThan(0);
    });

    // 5) Open lightbox and trigger img onError -> graceful fallback renders instead of broken img
    await user.click(screen.getByRole('button', { name: '查看大图 1' }));
    const bigImg = await screen.findByAltText('大图 1');
    fireEvent.error(bigImg);
    expect(screen.queryByAltText('大图 1')).not.toBeInTheDocument();
    expect(await screen.findByText(/图片加载失败/)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '关闭' }));
  }, 15000);

  it('supports Ctrl+K / / filter focus, Escape filter clear, and Escape detail return without breaking lightbox Escape (#491)', async () => {
    const user = userEvent.setup();
    const postWithImage: SquarePost = {
      ...DEMO_SQUARE_POSTS[0],
      id: 'sq-491-detail',
      title: '键盘回归测试帖',
      body: '正文中包含以太坊策略说明。',
      images: ['https://public.bnbstatic.com/test-491.png'],
    };
    const bridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [postWithImage],
        has_more: false,
        fetched_at_ms: 1,
      }),
      getSquareComments: vi.fn().mockResolvedValue({
        comments: [],
        has_more: false,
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
        proxyMode={{ kind: 'direct_first_auto' }}
      />,
    );

    await screen.findByText('键盘回归测试帖');
    const filterInput = screen.getByLabelText('筛选广场动态') as HTMLInputElement;

    // Ctrl+K focuses filter, typing filters, Escape clears + blurs
    fireEvent.keyDown(window, { key: 'k', ctrlKey: true });
    expect(filterInput).toHaveFocus();
    await user.type(filterInput, '不存在的关键词');
    await waitFor(() => {
      expect(screen.queryByText('键盘回归测试帖')).not.toBeInTheDocument();
    });

    await user.keyboard('{Escape}');
    expect(filterInput.value).toBe('');
    expect(filterInput).not.toHaveFocus();
    expect(await screen.findByText('键盘回归测试帖')).toBeInTheDocument();

    // '/' focuses filter when not inside an input
    await user.keyboard('/');
    expect(filterInput).toHaveFocus();
    await user.keyboard('{Escape}');

    // Open post detail -> open lightbox -> first Escape closes lightbox ONLY -> second Escape returns to feed
    await user.click(screen.getByText('键盘回归测试帖'));
    const backBtn = await screen.findByRole('button', { name: '← 返回广场' });

    const thumbBtn = await screen.findByRole('button', { name: '查看大图 1' });
    await user.click(thumbBtn);
    expect(await screen.findByRole('dialog', { name: '广场图片预览' })).toBeInTheDocument();

    fireEvent.keyDown(window, { key: 'Escape' });
    await waitFor(() => {
      expect(screen.queryByRole('dialog', { name: '广场图片预览' })).not.toBeInTheDocument();
    });
    expect(backBtn).toBeInTheDocument();

    fireEvent.keyDown(window, { key: 'Escape' });
    await waitFor(() => {
      expect(screen.queryByRole('button', { name: '← 返回广场' })).not.toBeInTheDocument();
    });
  }, 15000);

  it('applies .num tabular-nums class on live coin tag pills for flicker-free percentage updates (#561)', async () => {
    const tickerStore = createTickerStore();
    tickerStore.setInitial([
      {
        symbol: 'BTCUSDT',
        last_price: 104500,
        open_price: 100000,
        high_price: 105000,
        low_price: 99000,
        quote_volume: 100000000,
        event_time_ms: 1700000000000,
      },
    ]);
    const bridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [BTC_POST_1],
        has_more: false,
        fetched_at_ms: 1700000000000,
      }),
    };

    render(
      <SquareView
        bridge={bridge}
        watchedCreators={[]}
        bookmarks={[]}
        cachedPosts={[]}
        liveNewPosts={[]}
        tickerStore={tickerStore}
        onRefreshWatchedCreators={vi.fn()}
        onRefreshBookmarks={vi.fn()}
        onJumpToFuturesChart={vi.fn()}
        proxyMode={{ kind: 'direct_first_auto' }}
      />,
    );

    const coinBtns = await screen.findAllByRole('button', { name: /\$BTC/ });
    expect(coinBtns.length).toBeGreaterThan(0);
    for (const btn of coinBtns) {
      expect(btn).toHaveClass('micro-badge', 'num');
    }
  });

  it('supports mobile / and Ctrl+K search focus fallback, Esc clear/blur, and isolates non-tab buttons outside role="tablist" (#612)', async () => {
    const user = userEvent.setup();
    const posts: SquarePost[] = [
      {
        ...DEMO_SQUARE_POSTS[0],
        id: 'sq-612-btc',
        title: '比特币突破测试帖',
        body: 'BTC 行情解析',
      },
      {
        ...DEMO_SQUARE_POSTS[0],
        id: 'sq-612-eth',
        title: '以太坊生态测试帖',
        body: 'ETH 升级追踪',
      },
    ];
    const bridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed: vi.fn().mockResolvedValue({
        posts,
        has_more: false,
        fetched_at_ms: 1,
      }),
      listWatchedSquareCreators: vi.fn().mockResolvedValue([]),
      listSquareBookmarks: vi.fn().mockResolvedValue([]),
    };

    const { container } = render(
      <SquareView
        bridge={bridge}
        watchedCreators={[]}
        bookmarks={[]}
        cachedPosts={[]}
        liveNewPosts={[]}
        onRefreshWatchedCreators={vi.fn()}
        onRefreshBookmarks={vi.fn()}
        onJumpToFuturesChart={vi.fn()}
        proxyMode={{ kind: 'direct_first_auto' }}
      />,
    );

    await screen.findByText('比特币突破测试帖');

    // 1) .sq-mobile-tabs role="tablist" must ONLY contain role="tab" elements; action buttons sit outside
    const mobileTablist = container.querySelector('.sq-mobile-tabs') as HTMLElement;
    expect(mobileTablist).toHaveAttribute('role', 'tablist');
    const buttonsInsideTablist = Array.from(mobileTablist.querySelectorAll('button'));
    expect(buttonsInsideTablist).toHaveLength(4);
    for (const btn of buttonsInsideTablist) {
      expect(btn).toHaveAttribute('role', 'tab');
    }
    const mobileFilterBtn = screen.getByRole('button', { name: '展开币种筛选' });
    const mobileRefreshBtn = screen.getByRole('button', { name: '刷新广场动态' });
    expect(mobileTablist.contains(mobileFilterBtn)).toBe(false);
    expect(mobileTablist.contains(mobileRefreshBtn)).toBe(false);

    // 2) Simulate <=767px mobile viewport where .sq-left is display:none and .sq-mobile-tools is visible
    const desktopAside = container.querySelector('.sq-left') as HTMLElement;
    desktopAside.style.display = 'none';

    const mobileSearchInput = screen.getByLabelText('移动端筛选广场动态') as HTMLInputElement;
    expect(mobileSearchInput).toHaveAttribute('aria-keyshortcuts', '/ Control+k Meta+k');

    // '/' focuses mobile search input when desktop sidebar is hidden
    await user.keyboard('/');
    expect(mobileSearchInput).toHaveFocus();

    // Typing filters posts; Esc clears filter and blurs mobile search input
    await user.type(mobileSearchInput, '以太坊');
    await waitFor(() => {
      expect(screen.queryByText('比特币突破测试帖')).not.toBeInTheDocument();
      expect(screen.getByText('以太坊生态测试帖')).toBeInTheDocument();
    });
    await user.keyboard('{Escape}');
    expect(mobileSearchInput.value).toBe('');
    expect(mobileSearchInput).not.toHaveFocus();
    expect(await screen.findByText('比特币突破测试帖')).toBeInTheDocument();

    // Ctrl+K also focuses mobile search input when desktop sidebar is hidden
    fireEvent.keyDown(window, { key: 'k', ctrlKey: true });
    expect(mobileSearchInput).toHaveFocus();
  }, 15000);

  it('loads Square thumbnails, lightbox images, and avatars through Rust proxy IPC and recovers on proxy switch (#628)', async () => {
    const user = userEvent.setup();
    const { clearFrontendMediaProxyCache } = await import('../../utils/mediaProxy');
    clearFrontendMediaProxyCache();

    const thumbPng = 'data:image/png;base64,iVBORw0KGgo=';
    const avatarPng = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUg==';
    let proxyWorking = false;
    const fetchTrustedMediaImage = vi.fn().mockImplementation(async (url: string) => {
      if (!proxyWorking) {
        throw new Error('CustomProxy unreachable');
      }
      return url.includes('avatar') ? avatarPng : thumbPng;
    });

    const postWithProxyMedia: SquarePost = {
      ...BTC_POST_1,
      id: 'sq-628-proxy',
      author_avatar: 'https://public.bnbstatic.com/avatar/628.png',
      images: ['https://public.bnbstatic.com/image/628-chart.png'],
    };

    const bridge: BcmBridge = {
      ...defaultBridge,
      fetchTrustedMediaImage,
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [postWithProxyMedia],
        has_more: false,
        fetched_at_ms: 1,
      }),
    };

    const { rerender } = render(
      <SquareView
        bridge={bridge}
        watchedCreators={[]}
        bookmarks={[]}
        cachedPosts={[]}
        liveNewPosts={[]}
        onRefreshWatchedCreators={vi.fn()}
        onRefreshBookmarks={vi.fn()}
        onJumpToFuturesChart={vi.fn()}
        proxyMode={{ kind: 'custom_proxy', url: 'http://127.0.0.1:1' }}
      />,
    );

    await screen.findAllByText('BTC观测站');
    // 1) Never renders raw https:// URLs in <img>; broken proxy triggers fail-closed fallback
    expect(document.querySelector('img[src^="https://"]')).toBeNull();
    await waitFor(() => {
      expect(fetchTrustedMediaImage).toHaveBeenCalled();
    });
    expect(document.querySelector('img[src^="https://"]')).toBeNull();

    // 2) Switching to a working CustomProxy clears failedImgUrls and loads data: URLs in both thumb & lightbox
    proxyWorking = true;
    rerender(
      <SquareView
        bridge={bridge}
        watchedCreators={[]}
        bookmarks={[]}
        cachedPosts={[]}
        liveNewPosts={[]}
        onRefreshWatchedCreators={vi.fn()}
        onRefreshBookmarks={vi.fn()}
        onJumpToFuturesChart={vi.fn()}
        proxyMode={{ kind: 'custom_proxy', url: 'http://127.0.0.1:7897' }}
      />,
    );

    const thumbImg = (await screen.findByAltText('配图 1')) as HTMLImageElement;
    expect(thumbImg).toHaveAttribute('src', thumbPng);
    expect(document.querySelector('img[src^="https://"]')).toBeNull();

    await user.click(screen.getByRole('button', { name: '查看大图 1' }));
    const bigImg = (await screen.findByAltText('大图 1')) as HTMLImageElement;
    expect(bigImg).toHaveAttribute('src', thumbPng);
  }, 15000);
});
