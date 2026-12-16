import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { defaultBridge } from '../../bridge/client';
import {
  buildDemoDerivativesOverview,
  buildDemoFuturesSnapshot,
} from '../../bridge/demoFixtures';
import type { BcmBridge, TraderFullSnapshot } from '../../bridge/types';
import { createTickerStore } from '../../stores/tickerStore';
import { FuturesWorkspaceView, isValidKlineBar } from './FuturesWorkspaceView';

const BASE_SETTINGS = {
  theme: 'Dark' as const,
  proxy_mode: { kind: 'direct_first_auto' as const },
  phone_cooldown_secs: 300,
  tts_enabled: false,
  popup_enabled: false,
  feishu_enabled: false,
  wechat_pushplus_enabled: false,
  wxpusher_enabled: false,
  voice_phone_provider: 'PushPlusVoice' as const,
  voice_phone_enabled: false,
  personal_readonly_api_enabled: true,
};

describe('Futures precision, cumulative depth, and negative-zero formatting (#292)', () => {
  it('keeps sub-cent demo fixture kline, depth, and liquidation band precision for 1000PEPEUSDT (#292)', () => {
    const snap = buildDemoFuturesSnapshot('1000PEPEUSDT', '15m');
    expect(snap.klines.length).toBeGreaterThan(10);
    const uniqueCloses = new Set(snap.klines.map((k) => k.close));
    expect(uniqueCloses.size).toBeGreaterThan(5);
    expect(snap.klines[0].close).toBeGreaterThan(0);
    expect(snap.klines[0].close).toBeLessThan(0.1);
    expect(snap.depth.asks[0].price).toBeGreaterThan(0);
    expect(snap.depth.bids[0].price).toBeGreaterThan(0);
    expect(snap.depth.asks[0].price).not.toBe(snap.depth.bids[0].price);

    const ov = buildDemoDerivativesOverview('1000PEPEUSDT');
    expect(ov.index_price).toBeGreaterThan(0);
    expect(ov.index_price).toBeLessThan(0.1);
    expect(ov.liquidation_bands[0].center_price).toBeGreaterThan(0);
    expect(ov.liquidation_bands[0].center_price).not.toBe(ov.liquidation_bands[1].center_price);
  });

  it('preserves full quantity_precision on orderbook cumulative total, sub-cent watched positions, personal compare qty, and avoids -0 / $-0 (#292)', async () => {
    const user = userEvent.setup();
    const snap = buildDemoFuturesSnapshot('BTCUSDT', '15m');
    snap.depth.asks = [{ price: 96500.1, qty: 0.004, total: 0.004 }];
    snap.depth.bids = [{ price: 96499.9, qty: 0.007, total: 0.007 }];

    const traderSnap: TraderFullSnapshot = {
      portfolio_id: 'pid-1',
      nickname: '带单甲',
      avatar_url: null,
      status: 'Active',
      position_show: true,
      time_range: '30D',
      current_copy_count: 10,
      max_copy_count: 100,
      total_copy_count: 20,
      close_lead_count: 0,
      aum_usdt: 100000,
      copy_aum_usdt: 50000,
      margin_balance_usdt: -0.1,
      copier_pnl_usdt: 0,
      profit_sharing_rate: 10,
      min_copy_usdt: 100,
      roi_30d: 10,
      pnl_30d: 100,
      win_rate_30d: 60,
      mdd_30d: 5,
      sharp_ratio: 1.5,
      win_orders: 6,
      total_orders: 10,
      roi_curve: [],
      coin_preferences: [],
      tags: [],
      leverage_summary: {
        static_wallet_usdt: 1000,
        dynamic_equity_usdt: 1000,
        total_notional_usdt: 2000,
        total_unrealized_pnl_usdt: 0,
        nominal_leverage: 2,
        effective_leverage: 2,
      },
      positions: [
        {
          symbol: 'NEIROUSDT',
          side: 'Long',
          qty: 12000,
          entry_price: 0.00025,
          mark_price: 0.00028,
          unrealized_pnl: -0.001,
          roe_pct: -0.001,
          leverage: 10,
          leverage_inferred: false,
          is_hidden_penetrated: false,
        },
      ],
      recent_orders: [],
      timeline: [],
      position_history: [],
      fetched_at_ms: Date.now(),
    };

    const bridge: BcmBridge = {
      ...defaultBridge,
      getFuturesMarketSnapshot: vi.fn().mockResolvedValue(snap),
      comparePersonalWithTrader: vi.fn().mockResolvedValue({
        trader_portfolio_id: 'pid-1',
        trader_nickname: '带单甲',
        copy_ratio: 0.5,
        personal_margin_balance_usdt: -0.1,
        trader_margin_balance_usdt: -0.2,
        personal_effective_leverage: 1.5,
        trader_effective_leverage: 2.0,
        matched_count: 1,
        warning_count: 0,
        rows: [
          {
            symbol: 'BTCUSDT',
            side: 'Long',
            status: 'Matched',
            trader_qty: 0.0004,
            trader_weight_pct: 5,
            personal_qty: 0.0004,
            personal_weight_pct: 5,
            weight_diff_pct: -0.001,
            entry_slippage_pct: -0.001,
            summary: '仓位一致',
          },
        ],
      }),
    };

    const { container } = render(
      <FuturesWorkspaceView
        bridge={bridge}
        settings={BASE_SETTINGS}
        activeSymbol="BTCUSDT"
        onChangeSymbol={vi.fn()}
        interval="15m"
        onChangeInterval={vi.fn()}
        tickerStore={createTickerStore()}
        alertHistory={[]}
        watchedTraders={[
          {
            portfolio_id: 'pid-1',
            nickname: '带单甲',
            avatar_url: null,
            tier: 'VipSubSecond',
            alerts_enabled: true,
            phone_call_enabled: false,
            added_at_ms: Date.now(),
          },
        ]}
        traderSnapshots={{ 'pid-1': traderSnap }}
        benchmarkTraderId="pid-1"
        onChangeBenchmarkTrader={vi.fn()}
        elfAnomalies={[]}
        btcDerivatives={null}
        onBtcDerivativesLoaded={vi.fn()}
        bottomTab="watched_positions"
        onChangeBottomTab={vi.fn()}
        onNavigateCopy={vi.fn()}
        onNavigateData={vi.fn()}
        onOpenDrawer={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(bridge.getFuturesMarketSnapshot).toHaveBeenCalled();
    });

    // 1) Orderbook cumulative total keeps 3 decimals matching row.qty (0.004 / 0.007, never 0.00)
    expect(await screen.findAllByText('0.004')).toHaveLength(2);
    expect(screen.getAllByText('0.007')).toHaveLength(2);

    // 2) Watched position NEIROUSDT keeps full precision & avoids -0.00
    expect(screen.getByText('0.0002500')).toBeInTheDocument();
    expect(screen.getByText('0.0002800')).toBeInTheDocument();
    expect(container.textContent).not.toContain('-0.00');
    expect(container.textContent).not.toContain('$-0');

    // 3) Copy sizer stop_loss_pct = 0 shows 0 USDT instead of -0 USDT
    const slInput = screen.getByLabelText(/止损幅度假设/);
    await user.clear(slInput);
    await user.type(slInput, '0');
    expect(container.textContent).not.toContain('-0 USDT');
    expect(screen.getByText(/0 USDT \(占本金 0\.00%\)/)).toBeInTheDocument();
  });

  it('preserves tiny BTC quantity and $0 formatting in personal_compare tab (#292)', async () => {
    const snap = buildDemoFuturesSnapshot('BTCUSDT', '15m');
    const bridge: BcmBridge = {
      ...defaultBridge,
      getFuturesMarketSnapshot: vi.fn().mockResolvedValue(snap),
      comparePersonalWithTrader: vi.fn().mockResolvedValue({
        trader_portfolio_id: 'pid-1',
        trader_nickname: '带单甲',
        copy_ratio: 0.5,
        personal_margin_balance_usdt: -0.1,
        trader_margin_balance_usdt: -0.2,
        personal_effective_leverage: 1.5,
        trader_effective_leverage: 2.0,
        matched_count: 1,
        warning_count: 0,
        rows: [
          {
            symbol: 'BTCUSDT',
            side: 'Long',
            status: 'Matched',
            trader_qty: 0.0004,
            trader_weight_pct: 5,
            personal_qty: 0.0004,
            personal_weight_pct: 5,
            weight_diff_pct: -0.001,
            entry_slippage_pct: -0.001,
            summary: '仓位一致',
          },
        ],
      }),
    };

    const { container } = render(
      <FuturesWorkspaceView
        bridge={bridge}
        settings={BASE_SETTINGS}
        activeSymbol="BTCUSDT"
        onChangeSymbol={vi.fn()}
        interval="15m"
        onChangeInterval={vi.fn()}
        tickerStore={createTickerStore()}
        alertHistory={[]}
        watchedTraders={[
          {
            portfolio_id: 'pid-1',
            nickname: '带单甲',
            avatar_url: null,
            tier: 'VipSubSecond',
            alerts_enabled: true,
            phone_call_enabled: false,
            added_at_ms: Date.now(),
          },
        ]}
        traderSnapshots={{}}
        benchmarkTraderId="pid-1"
        onChangeBenchmarkTrader={vi.fn()}
        elfAnomalies={[]}
        btcDerivatives={null}
        onBtcDerivativesLoaded={vi.fn()}
        bottomTab="personal_compare"
        onChangeBottomTab={vi.fn()}
        onNavigateCopy={vi.fn()}
        onNavigateData={vi.fn()}
        onOpenDrawer={vi.fn()}
      />,
    );

    const matches = await screen.findAllByText(/0\.0004 \(5\.0%\)/);
    expect(matches.length).toBe(2);
    expect(container.textContent).not.toContain('$-0');
    expect(container.textContent).not.toContain('-0.00%');
    expect(within(container).queryByText(/0\.000 \(5\.0%\)/)).toBeNull();
  });

  it('auto-widens fallback sub-cent price precision and shows 高危 (∞) for house-money benchmark in copy sizer (#292)', async () => {
    const snap = buildDemoFuturesSnapshot('MICROCOINUSDT', '15m');
    snap.klines = snap.klines.map((k) => ({
      ...k,
      open: 0.000182,
      high: 0.00019,
      low: 0.00018,
      close: 0.000185,
    }));
    snap.depth.asks = [{ price: 0.000186, qty: 0.004, total: 0.004 }];
    snap.depth.bids = [{ price: 0.000184, qty: 0.005, total: 0.005 }];

    const houseMoneyTrader: TraderFullSnapshot = {
      portfolio_id: 'pid-inf',
      nickname: '浮盈高手',
      avatar_url: null,
      status: 'Active',
      position_show: true,
      time_range: '30D',
      current_copy_count: 10,
      max_copy_count: 100,
      total_copy_count: 20,
      close_lead_count: 0,
      aum_usdt: 100000,
      copy_aum_usdt: 50000,
      margin_balance_usdt: 0,
      copier_pnl_usdt: 0,
      profit_sharing_rate: 10,
      min_copy_usdt: 100,
      roi_30d: 88,
      pnl_30d: 1000,
      win_rate_30d: 60,
      mdd_30d: 5,
      sharp_ratio: 1.5,
      win_orders: 6,
      total_orders: 10,
      roi_curve: [],
      coin_preferences: [],
      tags: [],
      leverage_summary: {
        static_wallet_usdt: 0,
        dynamic_equity_usdt: 0,
        total_notional_usdt: 50000,
        total_unrealized_pnl_usdt: 1000,
        nominal_leverage: null,
        effective_leverage: null,
      },
      positions: [
        {
          symbol: 'ETHUSDT',
          side: 'Long',
          qty: 10,
          entry_price: 3500,
          mark_price: 3600,
          unrealized_pnl: 1000,
          roe_pct: 20,
          leverage: 10,
          leverage_inferred: false,
          is_hidden_penetrated: false,
        },
      ],
      recent_orders: [],
      timeline: [],
      position_history: [],
      fetched_at_ms: Date.now(),
    };

    const bridge: BcmBridge = {
      ...defaultBridge,
      getFuturesMarketSnapshot: vi.fn().mockResolvedValue(snap),
    };

    render(
      <FuturesWorkspaceView
        bridge={bridge}
        settings={BASE_SETTINGS}
        activeSymbol="MICROCOINUSDT"
        onChangeSymbol={vi.fn()}
        interval="15m"
        onChangeInterval={vi.fn()}
        tickerStore={createTickerStore()}
        alertHistory={[]}
        watchedTraders={[
          {
            portfolio_id: 'pid-inf',
            nickname: '浮盈高手',
            avatar_url: null,
            tier: 'VipSubSecond',
            alerts_enabled: true,
            phone_call_enabled: false,
            added_at_ms: Date.now(),
          },
        ]}
        traderSnapshots={{ 'pid-inf': houseMoneyTrader }}
        benchmarkTraderId="pid-inf"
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

    expect((await screen.findAllByText('0.0001850')).length).toBeGreaterThanOrEqual(1);
    expect(screen.getAllByText('0.0001860').length).toBeGreaterThanOrEqual(1);
    expect(screen.getAllByText('0.0040').length).toBe(2);
    expect(screen.getByText('高危 (∞)')).toHaveStyle({ color: 'var(--color-Sell)' });
    expect(screen.queryByText(/0\.00x \(当前空仓，暂不开仓\)/)).toBeNull();
  });

  it('rejects kline bars with non-positive or >8.64e15 timestamps in isValidKlineBar (#633)', () => {
    const validBar = {
      open_time_ms: 1_796_450_000_000,
      open: 90_000,
      high: 91_000,
      low: 89_500,
      close: 90_500,
      volume: 100,
      close_time_ms: 1_796_450_900_000,
      quote_volume: 9_050_000,
      is_closed: true,
    };
    expect(isValidKlineBar(validBar)).toBe(true);
    expect(isValidKlineBar({ ...validBar, open_time_ms: 0 })).toBe(false);
    expect(isValidKlineBar({ ...validBar, open_time_ms: -100 })).toBe(false);
    expect(isValidKlineBar({ ...validBar, open_time_ms: 9e15 })).toBe(false);
    expect(isValidKlineBar({ ...validBar, open_time_ms: Number.NaN })).toBe(false);
  });
});
