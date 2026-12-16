import { Profiler } from 'react';
import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { defaultBridge } from '../bridge/client';
import type {
  AnomalyWsStatus,
  BcmBridge,
  LiquidationOrderTick,
  PriceAlertRule,
  TraderFullSnapshot,
} from '../bridge/types';
import '../design-system/tokens.css';
import { AnomalyRadarView } from './anomaly-radar/AnomalyRadarView';
import { CopyTradingView } from './copy-trading/CopyTradingView';
import { LeadTraderDetailView } from './copy-trading/LeadTraderDetailView';
import { FuturesWorkspaceView } from './futures/FuturesWorkspaceView';
import { computeChartPlotGeometry, layoutLiquidationBandOverlays } from './futures/liqOverlayLayout';
import { SquareView } from './square/SquareView';
import { AutoStrategyView } from './strategy/AutoStrategyView';
import { createTickerStore } from '../stores/tickerStore';
import { SignalToast } from '../windows/alert-overlay/SignalToast';

describe('Bundle regression tests (#276, #294, #304, #268, #287, #323)', () => {
  it('(#276) isolates high-frequency liquidation ticks & WS status from App root commits', async () => {
    let liqCb: ((t: LiquidationOrderTick) => void) | null = null;
    let wsCb: ((s: AnomalyWsStatus) => void) | null = null;
    const bridge: BcmBridge = {
      ...defaultBridge,
      onLiquidationTick: vi.fn().mockImplementation((cb) => {
        liqCb = cb;
        return Promise.resolve(() => {});
      }),
      onAnomalyWsStatus: vi.fn().mockImplementation((cb) => {
        wsCb = cb;
        return Promise.resolve(() => {});
      }),
    };
    const rootCommits: string[] = [];
    render(
      <Profiler
        id="app-liq-isolation"
        onRender={(_id, phase) => {
          rootCommits.push(phase);
        }}
      >
        <App bridge={bridge} />
      </Profiler>,
    );

    await waitFor(
      () => {
        expect(screen.getAllByText(/96,420\.5/).length).toBeGreaterThan(0);
      },
      { timeout: 5000 },
    );
    await act(async () => {
      await new Promise((r) => setTimeout(r, 80));
    });
    const baseline = rootCommits.length;

    await act(async () => {
      for (let i = 0; i < 8; i += 1) {
        liqCb?.({
          symbol: 'BTCUSDT',
          side: 'SELL',
          price: 96000 + i,
          qty: 2,
          notional_usdt: 192000,
          timestamp_ms: 1_800_000_000_000 + i * 100,
        });
        wsCb?.({
          connected: true,
          active_endpoint: 'wss://fstream.binance.com',
          using_proxy: false,
          last_error: null,
          connected_at_ms: 1_800_000_000_000,
          last_frame_at_ms: 1_800_000_000_000 + i * 100,
          last_liq_at_ms: 1_800_000_000_000 + i * 100,
          total_frames: i + 1,
          total_liq_events: i + 1,
          dropped_events: 0,
        });
      }
    });

    expect(rootCommits.length).toBe(baseline);
  }, 15000);

  it('(#294, #268) defines .bn-badge-tag, .ct-error-banner, .ar-form-two-col, avoids --color-Bg, calibrates WCAG AA --color-TertiaryText, keeps orderbook on 1024px, and removes emoji', async () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    expect(css).not.toContain('--color-Bg');
    expect(css).toContain('.bn-badge-tag');
    expect(css).toContain('.ct-error-banner');
    expect(css).toContain('.ar-form-two-col');
    expect(css).not.toMatch(/@media\s*\(max-width:\s*1180px\)[\s\S]*?\.mid-ob-col\s*\{\s*display:\s*none/s);
    expect(css).toMatch(/@media\s*\(max-width:\s*767px\)[\s\S]*?\.bn-signal-toast\s*\{[^}]*bottom:\s*calc\(68px \+ env\(safe-area-inset-bottom\)\)\s*!important/s);

    // Calibrated WCAG AA tertiary text tokens
    expect(css).toMatch(/--color-TertiaryText:\s*#96a0ad;/i);
    expect(css).toMatch(/\[data-theme='light'\][\s\S]*?--color-TertiaryText:\s*#5e6673;/i);

    render(<AutoStrategyView bridge={defaultBridge} />);
    await waitFor(() => {
      expect(screen.getByText(/AI 量化回测/)).toBeInTheDocument();
    });
    expect(document.body.textContent).not.toContain('⚠️');
  });

  it('(#287) fits 100x liquidation pill amount cleanly on 390px mobile plotW (~280px) without right-edge clipping', () => {
    const plotW = 280;
    const { candlePlotW } = computeChartPlotGeometry(plotW);
    const priceToY = (p: number) => (p > 47000 ? 100 : 200);
    const bands = [
      {
        leverage_tier: 100,
        is_short_liquidation: false,
        band_low: 46800,
        band_high: 46950,
        center_price: 46875,
        intensity_usdt: 134_350_000,
        intensity_pct: 85,
        label: '100x 多单强平磁吸带',
      },
    ];
    const formatCompactUsd = (v: number) => `${(v / 1_000_000).toFixed(2)}M`;
    const { pills } = layoutLiquidationBandOverlays({
      bands,
      candlePlotW,
      plotW,
      topPad: 42,
      plotBot: 300,
      priceToY,
      hoverY: null,
      isLight: false,
      formatCompactUsd,
    });

    expect(pills).toHaveLength(1);
    expect(pills[0].text).toContain('100x多');
    expect(pills[0].text).toContain('$');
    expect(pills[0].x + pills[0].w).toBeLessThanOrEqual(plotW - 4);
    expect(pills[0].x).toBeGreaterThanOrEqual(candlePlotW + 4);
  });

  it('(#323, #287) displays reference price & quick-fill in price alert form, warns when global voice is off, preserves paused rule count, and prevents orphan (?) wrap', async () => {
    const user = userEvent.setup();
    const store = createTickerStore();
    store.setInitial([
      {
        symbol: 'DOGEUSDT',
        last_price: 0.1852,
        open_price: 0.18,
        high_price: 0.19,
        low_price: 0.17,
        quote_volume: 100_000_000,
        event_time_ms: 1_800_000_000_000,
      },
      {
        symbol: '1000PEPEUSDT',
        last_price: 0.0000123,
        open_price: 0.000012,
        high_price: 0.000013,
        low_price: 0.000011,
        quote_volume: 100_000_000,
        event_time_ms: 1_800_000_000_000,
      },
    ]);
    const rules: PriceAlertRule[] = [
      {
        id: 'r1',
        symbol: 'BTCUSDT',
        condition: 'CrossAbove',
        target_price: 123456.78,
        note: '突破',
        phone_call_enabled: true,
        one_shot: true,
        enabled: false,
        created_at_ms: 1_800_000_000_000,
        triggered_at_ms: null,
      },
    ];
    const cfg = await defaultBridge.getAnomalyRuleConfig();

    render(
      <AnomalyRadarView
        bridge={defaultBridge}
        activeSymbol="BTCUSDT"
        onChangeSymbol={vi.fn()}
        elfItems={[]}
        liveLiqs={[]}
        rules={rules}
        ruleConfig={cfg}
        voicePhoneEnabled={false}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        tickerStore={store}
      />,
    );

    // #287: HelpTip for OI stays inside nowrap group with (OI)
    const oiTipBtn = await screen.findByRole('button', { name: '解释：合约持仓量 (OI)' });
    expect(oiTipBtn.parentElement?.parentElement).toHaveStyle({ whiteSpace: 'nowrap' });

    // #323: Tab badge shows 0/1 instead of 0 when paused rules exist
    const rulesTab = screen.getByRole('tab', { name: /电话预警与异动阈值 \(0\/1\)/ });
    await user.click(rulesTab);

    // #323: Global voice disabled warning in list instead of bright 直呼开启
    expect(screen.queryByText('直呼开启')).not.toBeInTheDocument();
    expect(screen.getByText(/全局未开/)).toBeInTheDocument();

    // #323: Selected rule symbol reference price + quick-fill
    const symInput = screen.getByLabelText('预警合约代码');
    await user.clear(symInput);
    await user.type(symInput, 'DOGEUSDT');
    expect(await screen.findByText(/当前参考价/)).toBeInTheDocument();
    expect(screen.getByText(/0\.1852/)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '填入现价' }));
    expect((screen.getByLabelText('预警目标价格') as HTMLInputElement).value).toBe('0.1852');

    // Micro-price quick-fill avoids scientific notation
    await user.clear(symInput);
    await user.type(symInput, '1000PEPEUSDT');
    await user.click(screen.getByRole('button', { name: '填入现价' }));
    expect((screen.getByLabelText('预警目标价格') as HTMLInputElement).value).toBe('0.0000123');
  }, 15000);

  it('(#304, #268) supports SignalToast jump, responsive sizing, LeadTraderDetailView symbol jump & CopyTradingView watch confirm/feedback', async () => {
    const user = userEvent.setup();
    const jumpSpy = vi.fn();
    const { container } = render(
      <SignalToast
        event={{
          id: 'sig-304',
          category: 'TraderAction',
          severity: 'Important',
          cooldown_key: 'test:SOLUSDT',
          title: 'SOLUSDT 开多',
          summary: '测试跳转',
          symbol: 'SOLUSDT',
          timestamp_ms: 1_800_000_000_000,
        }}
        onJumpToSymbol={jumpSpy}
      />,
    );
    const toastEl = container.querySelector('[role="alert"]') as HTMLElement;
    expect(toastEl.className).toContain('bn-signal-toast');
    await user.click(screen.getByRole('button', { name: /查看 SOLUSDT K线/ }));
    expect(jumpSpy).toHaveBeenCalledWith('SOLUSDT');

    // LeadTraderDetailView symbol click jumps to that specific symbol
    const snap: TraderFullSnapshot = await defaultBridge.getTraderSnapshot('5108371059752839168', '30D');
    const detailJumpSpy = vi.fn();
    render(
      <LeadTraderDetailView
        snapshot={snap}
        timeRange="30D"
        watchedRecord={undefined}
        onChangeTimeRange={vi.fn()}
        onUpsertWatch={vi.fn()}
        onRemoveWatch={vi.fn()}
        onBack={vi.fn()}
        onJumpToFuturesChart={detailJumpSpy}
      />,
    );
    const firstSym = snap.positions[0]?.symbol;
    if (firstSym) {
      const symBtn = screen.getAllByRole('button', { name: new RegExp(firstSym) })[0];
      await user.click(symBtn);
      expect(detailJumpSpy).toHaveBeenCalledWith(firstSym);
    }

    // CopyTradingView: clicking 已监控 asks confirmation before calling removeWatchedTrader
    const removeSpy = vi.fn().mockResolvedValue([]);
    const lobbyPage = await defaultBridge.queryCopyLobby({
      page_number: 1,
      page_size: 20,
      time_range: '30D',
      data_type: 'PNL',
      nickname: '',
      hide_full: false,
    });
    const firstPid = lobbyPage.items[0].portfolio_id;
    render(
      <CopyTradingView
        bridge={{ ...defaultBridge, removeWatchedTrader: removeSpy }}
        watched={[
          {
            portfolio_id: firstPid,
            nickname: lobbyPage.items[0].nickname,
            avatar_url: null,
            tier: 'StandardSilent',
            alerts_enabled: true,
            phone_call_enabled: false,
            added_at_ms: 1_800_000_000_000,
          },
        ]}
        cachedSnapshots={{}}
        onRefreshWatched={vi.fn()}
        onCacheSnapshot={vi.fn()}
        onSelectTraderForFutures={vi.fn()}
      />,
    );
    const watchedBtn = await screen.findByRole('button', { name: /^已监控/ });
    await user.click(watchedBtn);
    expect(removeSpy).not.toHaveBeenCalled();
    const cancelBtn = await screen.findByRole('button', { name: /^取消移除/ });
    expect(cancelBtn).toHaveFocus();
    await user.keyboard('{Escape}');
    const restoredWatchedBtn = await screen.findByRole('button', { name: /^已监控/ });
    expect(restoredWatchedBtn).toHaveFocus();
    await user.click(restoredWatchedBtn);
    const confirmBtn = await screen.findByRole('button', { name: /^确认移除/ });
    await user.click(confirmBtn);
    expect(removeSpy).toHaveBeenCalledWith(firstPid);
  }, 15000);

  it('(#276, #304) isolates 12.5Hz Futures trade ticks to live tail canvas, enables DrawBarIcons controls, avoids .bn-tiny-btn on static sizer tags, and guards Square text selection', async () => {
    const user = userEvent.setup();
    const fillRectCalls: { x: number; y: number; w: number; h: number; fillStyle: string }[] = [];
    let currentFillStyle = '#000000';
    const ctx = {
      get fillStyle() {
        return currentFillStyle;
      },
      set fillStyle(val: string) {
        currentFillStyle = val;
      },
      strokeStyle: '#000000',
      lineWidth: 1,
      font: '11px Arial',
      textBaseline: 'alphabetic',
      clearRect: vi.fn(),
      fillRect(x: number, y: number, w: number, h: number) {
        fillRectCalls.push({ x, y, w, h, fillStyle: currentFillStyle });
      },
      strokeRect: vi.fn(),
      beginPath: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      stroke: vi.fn(),
      fill: vi.fn(),
      save: vi.fn(),
      restore: vi.fn(),
      setLineDash: vi.fn(),
      roundRect: vi.fn(),
      measureText: (t: string) => ({ width: t.length * 6 }),
      fillText: vi.fn(),
    };
    const getContextSpy = vi
      .spyOn(HTMLCanvasElement.prototype, 'getContext')
      .mockImplementation((id: string) => (id === '2d' ? (ctx as unknown as CanvasRenderingContext2D) : null));

    try {
      let tradeCb: ((tr: import('../bridge/types').PublicTradeTick) => void) | null = null;
      const bridge: BcmBridge = {
        ...defaultBridge,
        onFuturesTradeTick: vi.fn().mockImplementation((cb) => {
          tradeCb = cb;
          return Promise.resolve(() => {});
        }),
      };
      const settings = await bridge.getSettings();
      render(
        <FuturesWorkspaceView
          bridge={bridge}
          settings={settings}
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

      const countCandleRects = () =>
        fillRectCalls.filter(
          (r) =>
            (r.fillStyle === '#0ECB81' || r.fillStyle === '#F6465D') &&
            r.w >= 2 &&
            r.w <= 14 &&
            r.x < 688,
        ).length;

      await waitFor(() => {
        expect(countCandleRects()).toBeGreaterThan(10);
      });

      // Wait for initial tailEnvelope effect to settle
      await act(async () => {
        await new Promise((r) => setTimeout(r, 120));
      });
      fillRectCalls.length = 0;

      // Push live trade tick within existing candle bounds -> only 1 live tail candle redraws (not 79+ historical candles)
      await act(async () => {
        tradeCb?.({
          id: 9991,
          symbol: 'BTCUSDT',
          price: 96425,
          qty: 0.25,
          is_buyer_maker: false,
          timestamp_ms: Date.now() + 60_000,
        });
        await new Promise((r) => setTimeout(r, 140));
      });
      expect(countCandleRects()).toBeLessThanOrEqual(2);

      // #304: Interactive DrawBarIcons toggle
      const crosshairBtn = screen.getByRole('button', { name: '切换十字准星' });
      expect(crosshairBtn).toHaveAttribute('aria-pressed', 'true');
      await user.click(crosshairBtn);
      expect(crosshairBtn).toHaveAttribute('aria-pressed', 'false');

      // #304: Static sizer tags use micro-badge, not .bn-tiny-btn
      expect(screen.getByText('演示估算 · 1.00x').className).toContain('micro-badge');
      expect(screen.getByText('演示估算 · 1.00x').className).not.toContain('bn-tiny-btn');
    } finally {
      getContextSpy.mockRestore();
    }

    // #304: SquareView post card skips navigation when text is selected
    const getSelSpy = vi
      .spyOn(window, 'getSelection')
      .mockReturnValue({ toString: () => '选中的文本' } as Selection);
    try {
      const feed = await defaultBridge.querySquareFeed({ tab: 'Discover', page_index: 1, page_size: 10, coin: null });
      render(
        <SquareView
          bridge={defaultBridge}
          watchedCreators={[]}
          bookmarks={[]}
          cachedPosts={[]}
          liveNewPosts={[]}
          onRefreshWatchedCreators={vi.fn()}
          onRefreshBookmarks={vi.fn()}
          onJumpToFuturesChart={vi.fn()}
        />,
      );
      await screen.findAllByText(feed.posts[0].author_name);
      const card = document.querySelector('.sq-post-card') as HTMLElement;
      await user.click(card);
      expect(screen.queryByRole('button', { name: '← 返回广场' })).not.toBeInTheDocument();
    } finally {
      getSelSpy.mockRestore();
    }
  }, 15000);
});
