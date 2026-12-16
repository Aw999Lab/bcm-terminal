import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { defaultBridge } from '../bridge/client';
import type { BcmBridge } from '../bridge/types';
import { createTickerStore } from '../stores/tickerStore';
import { CopyTradingView } from './copy-trading/CopyTradingView';
import { FuturesWorkspaceView } from './futures/FuturesWorkspaceView';
import { SquareView } from './square/SquareView';
import { AutoStrategyView } from './strategy/AutoStrategyView';

describe('Issue #370 full-terminal keyboard workflow', () => {
  it('supports Alt+1~6 section switching, Alt+, settings drawer toggle, ? shortcut help modal, and IME/input guards in App', async () => {
    const user = userEvent.setup();
    render(<App bridge={defaultBridge} />);

    // Starts on futures
    expect(await screen.findByLabelText('我的参考本金')).toBeInTheDocument();

    // Alt+2 -> copy trading
    fireEvent.keyDown(window, { key: '2', code: 'Digit2', altKey: true });
    expect(await screen.findByLabelText('搜索交易员昵称或粘贴带单主页链接或 ID')).toBeInTheDocument();

    // Alt+3 -> data & anomaly
    fireEvent.keyDown(window, { key: '3', code: 'Digit3', altKey: true });
    expect(await screen.findByLabelText('自定义合约代码')).toBeInTheDocument();

    // Alt+4 -> square
    fireEvent.keyDown(window, { key: '4', code: 'Digit4', altKey: true });
    expect(await screen.findByLabelText('筛选广场动态')).toBeInTheDocument();

    // Alt+5 -> academy
    fireEvent.keyDown(window, { key: '5', code: 'Digit5', altKey: true });
    expect(await screen.findByRole('heading', { name: /零基础系统学院|交易学院/ })).toBeInTheDocument();

    // Alt+6 -> strategy
    fireEvent.keyDown(window, { key: '6', code: 'Digit6', altKey: true });
    expect(await screen.findByLabelText('回测合约标的')).toBeInTheDocument();

    // IME composing & editable input focus must NOT hijack Alt+1 or ?
    const btSymbolInput = screen.getByLabelText('回测合约标的');
    btSymbolInput.focus();
    fireEvent.keyDown(btSymbolInput, { key: '1', code: 'Digit1', altKey: true, isComposing: true });
    expect(screen.getByLabelText('回测合约标的')).toBeInTheDocument();
    fireEvent.keyDown(btSymbolInput, { key: '1', code: 'Digit1', altKey: true });
    expect(screen.getByLabelText('回测合约标的')).toBeInTheDocument();
    btSymbolInput.blur();

    // macOS Option+1 sends key='¡' with code='Digit1'
    fireEvent.keyDown(window, { key: '¡', code: 'Digit1', altKey: true });
    expect(await screen.findByLabelText('我的参考本金')).toBeInTheDocument();

    // Alt+, toggles Settings drawer open and closed
    fireEvent.keyDown(window, { key: ',', code: 'Comma', altKey: true });
    expect(await screen.findByRole('dialog')).toBeInTheDocument();
    fireEvent.keyDown(window, { key: ',', code: 'Comma', altKey: true });
    await waitFor(() => {
      expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    });

    // ? opens shortcut cheat-sheet dialog; Escape closes it
    fireEvent.keyDown(window, { key: '?', shiftKey: true });
    const helpDialog = await screen.findByRole('dialog', { name: '全终端键盘快捷键速查' });
    expect(helpDialog).toHaveTextContent('Alt + 1~6');
    expect(helpDialog).toHaveTextContent('Alt + ,');
    await user.keyboard('{Escape}');
    await waitFor(() => {
      expect(screen.queryByRole('dialog', { name: '全终端键盘快捷键速查' })).not.toBeInTheDocument();
    });
  }, 15000);

  it('supports Alt+ArrowLeft to return from CopyTradingView and SquareView detail views', async () => {
    const user = userEvent.setup();
    const copyBridge: BcmBridge = {
      ...defaultBridge,
      queryCopyLobby: vi.fn().mockResolvedValue({
        items: [
          {
            portfolio_id: 'pid-370',
            nickname: '键盘返回测试员',
            avatar_url: null,
            current_copy_count: 10,
            max_copy_count: 100,
            roi: 20,
            pnl: 1000,
            aum: 10_000,
            mdd: 4,
            win_rate: 60,
            sharp_ratio: 1.8,
            tags: [],
            sparkline: [],
          },
        ],
        total: 1,
      }),
      getTraderSnapshot: vi.fn().mockResolvedValue({
        portfolio_id: 'pid-370',
        nickname: '键盘返回测试员',
        avatar_url: null,
        status: 'Active',
        position_show: true,
        time_range: '30D',
        current_copy_count: 10,
        max_copy_count: 100,
        total_copy_count: 20,
        close_lead_count: 10,
        aum_usdt: 10_000,
        copy_aum_usdt: 5_000,
        margin_balance_usdt: 5_000,
        copier_pnl_usdt: 200,
        profit_sharing_rate: 0.1,
        min_copy_usdt: 10,
        roi_30d: 20,
        pnl_30d: 1000,
        mdd_30d: 4,
        win_rate_30d: 60,
        sharp_ratio: 1.8,
        win_orders: 6,
        total_orders: 10,
        tags: [],
        roi_curve: [],
        coin_preferences: [],
        leverage_summary: {
          static_wallet_usdt: 5000,
          dynamic_equity_usdt: 5000,
          total_notional_usdt: 5000,
          total_unrealized_pnl_usdt: 0,
          nominal_leverage: 1,
          effective_leverage: 1,
        },
        positions: [],
        timeline: [],
        recent_orders: [],
        position_history: [],
        fetched_at_ms: 1_796_450_000_000,
      }),
    };

    const { unmount } = render(
      <CopyTradingView
        bridge={copyBridge}
        watched={[]}
        cachedSnapshots={{}}
        onRefreshWatched={vi.fn()}
        onCacheSnapshot={vi.fn()}
        onSelectTraderForFutures={vi.fn()}
      />,
    );
    await user.click(await screen.findByRole('button', { name: '穿透详情 键盘返回测试员' }));
    await screen.findByTestId('ct-back-to-list');

    fireEvent.keyDown(window, { key: 'ArrowLeft', altKey: true });
    await waitFor(() => {
      expect(screen.queryByTestId('ct-back-to-list')).not.toBeInTheDocument();
    });
    unmount();

    const sqBridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [
          {
            id: 'sq-370',
            card_type: 'BUZZ_SHORT',
            is_long_article: false,
            title: null,
            body: '广场 Alt+ArrowLeft 测试帖子',
            author_id: 'a-370',
            username: 'sq370',
            author_name: '广场作者',
            author_avatar: null,
            author_verified: false,
            published_at_sec: 1796425200,
            like_count: 1,
            comment_count: 0,
            quote_count: 0,
            view_count: 10,
            images: [],
            coin_tags: [],
            quoted_post: null,
            source_url: 'https://www.binance.com/zh-CN/square/post/sq-370',
          },
        ],
        has_more: false,
        resolved_page_index: 1,
      }),
      getSquareComments: vi.fn().mockResolvedValue({ comments: [], has_more: false }),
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
        onCachePosts={vi.fn()}
        onJumpToFuturesChart={vi.fn()}
      />,
    );

    await user.click(await screen.findByText('广场 Alt+ArrowLeft 测试帖子'));
    expect(await screen.findByRole('button', { name: '← 返回广场' })).toBeInTheDocument();

    fireEvent.keyDown(window, { key: 'ArrowLeft', altKey: true });
    await waitFor(() => {
      expect(screen.queryByRole('button', { name: '← 返回广场' })).not.toBeInTheDocument();
    });
  }, 15000);

  it('triggers AutoStrategyView backtest comparison when pressing Enter inside btSymbol input', async () => {
    const baseState = await defaultBridge.getStrategyState();
    const compareStrategyPresets = vi.fn().mockResolvedValue([]);
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue(baseState),
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
      compareStrategyPresets,
    };

    render(<AutoStrategyView bridge={bridge} />);
    const symbolInput = await screen.findByLabelText('回测合约标的');
    fireEvent.change(symbolInput, { target: { value: 'ETHUSDT' } });
    fireEvent.keyDown(symbolInput, { key: 'Enter' });

    await waitFor(() => {
      expect(compareStrategyPresets).toHaveBeenCalledWith(
        'ETHUSDT',
        expect.any(String),
        expect.any(Number),
        expect.any(Object),
        expect.any(Object),
      );
    });
  });

  it('supports clicking/Enter on orderbook & trade rows to copy price and ArrowUp/ArrowDown stepping on capital & stopLoss inputs', async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });

    const tickerStore = createTickerStore();
    tickerStore.setInitial([
      {
        symbol: 'BTCUSDT',
        last_price: 96_000,
        open_price: 95_000,
        high_price: 97_000,
        low_price: 94_000,
        quote_volume: 1_000_000_000,
        event_time_ms: 1_796_450_000_000,
      },
    ]);
    const baseMarket = await defaultBridge.getFuturesMarketSnapshot('BTCUSDT', '15m');
    const bridge: BcmBridge = {
      ...defaultBridge,
      getFuturesMarketSnapshot: vi.fn().mockResolvedValue({
        ...baseMarket,
        symbol: 'BTCUSDT',
        depth: {
          symbol: 'BTCUSDT',
          asks: [{ price: 96_001.5, qty: 2.5 }],
          bids: [{ price: 95_998.5, qty: 3.2 }],
          updated_at_ms: Date.now(),
        },
        recent_trades: [
          {
            id: 101,
            symbol: 'BTCUSDT',
            price: 96_000.5,
            qty: 0.5,
            is_buyer_maker: false,
            timestamp_ms: 1_796_450_000_000,
          },
        ],
      }),
    };

    render(
      <FuturesWorkspaceView
        bridge={bridge}
        settings={{
          theme: 'Dark',
          proxy_mode: { kind: 'direct_first_auto' },
          phone_cooldown_secs: 300,
          tts_enabled: true,
          popup_enabled: false,
          feishu_enabled: false,
          wechat_pushplus_enabled: false,
          wxpusher_enabled: false,
          voice_phone_provider: 'PushPlusVoice',
          voice_phone_enabled: false,
          personal_readonly_api_enabled: false,
          ntfy_enabled: false,
          alert_sound_mode: 'chime_and_voice',
        }}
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
        bottomTab="watched_positions"
        onChangeBottomTab={vi.fn()}
        onNavigateCopy={vi.fn()}
        onNavigateData={vi.fn()}
        onOpenDrawer={vi.fn()}
        tickerStore={tickerStore}
      />,
    );

    // 1) Orderbook ask row keyboard Enter copies price and shows feedback
    const askRow = await screen.findByRole('button', { name: /复制卖盘价格 96,001\.5/ });
    askRow.focus();
    fireEvent.keyDown(askRow, { key: 'Enter' });
    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith('96,001.5');
    });
    expect(await screen.findByText(/已复制 96,001\.5/)).toBeInTheDocument();

    // 2) Switch to 最新成交 tab and click trade row to copy price
    await user.click(screen.getByRole('tab', { name: '最新成交' }));
    const tradeRow = await screen.findByRole('button', { name: /复制最新成交价格 96,000\.5/ });
    await user.click(tradeRow);
    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith('96,000.5');
    });

    // 3) Capital & Stop-Loss inputs support ArrowUp / ArrowDown stepping
    const capInput = screen.getByLabelText('我的参考本金') as HTMLInputElement;
    fireEvent.change(capInput, { target: { value: '1000' } });
    fireEvent.keyDown(capInput, { key: 'ArrowUp' });
    expect(capInput.value).toBe('1100');
    fireEvent.keyDown(capInput, { key: 'ArrowDown' });
    expect(capInput.value).toBe('1000');

    const slInput = screen.getByLabelText('止损幅度假设') as HTMLInputElement;
    fireEvent.change(slInput, { target: { value: '2' } });
    fireEvent.keyDown(slInput, { key: 'ArrowUp' });
    expect(slInput.value).toBe('2.5');
    fireEvent.keyDown(slInput, { key: 'ArrowDown' });
    expect(slInput.value).toBe('2');
  }, 15000);
});
