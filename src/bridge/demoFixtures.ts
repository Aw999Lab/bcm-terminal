import { defaultSymbolTradeSpec } from '../features/futures/copySizing';
import { smartPriceDecimals } from '../utils/priceFormat';
import type {
  BacktestReport,
  DerivativesOverview,
  ElfAnomalyItem,
  FuturesMarketSnapshot,
  LiquidationOrderTick,
  LobbyPage,
  LobbyTraderCard,
  PriceAlertRule,
  SimulatedTrade,
  SparklinePoint,
  SquareCommentsPage,
  SquareFeedPage,
  SquarePost,
  StoredAlertRecord,
  StrategyDashboardState,
  StrategyPreset,
  TickerTick,
  TraderFullSnapshot,
  WatchedSquareCreatorRecord,
  WatchedTraderRecord,
} from './types';

const BASE_NOW = Date.now();

export function buildDemoTicks(now: number = Date.now()): TickerTick[] {
  return [
    {
      symbol: 'BTCUSDT',
      last_price: 96420.5,
      open_price: 92995.0,
      high_price: 96880.0,
      low_price: 92810.0,
      quote_volume: 2_485_000_000,
      event_time_ms: now,
    },
    {
      symbol: 'ETHUSDT',
      last_price: 3620.25,
      open_price: 3498.0,
      high_price: 3668.0,
      low_price: 3472.5,
      quote_volume: 1_120_000_000,
      event_time_ms: now,
    },
    {
      symbol: 'SOLUSDT',
      last_price: 215.4,
      open_price: 204.8,
      high_price: 218.6,
      low_price: 202.1,
      quote_volume: 640_000_000,
      event_time_ms: now,
    },
    {
      symbol: 'BNBUSDT',
      last_price: 668.5,
      open_price: 655.9,
      high_price: 674.0,
      low_price: 651.2,
      quote_volume: 295_000_000,
      event_time_ms: now,
    },
    {
      symbol: 'DOGEUSDT',
      last_price: 0.4182,
      open_price: 0.4261,
      high_price: 0.4315,
      low_price: 0.4095,
      quote_volume: 510_000_000,
      event_time_ms: now,
    },
    {
      symbol: 'XRPUSDT',
      last_price: 2.482,
      open_price: 2.372,
      high_price: 2.519,
      low_price: 2.341,
      quote_volume: 780_000_000,
      event_time_ms: now,
    },
    {
      symbol: 'SUIUSDT',
      last_price: 4.128,
      open_price: 3.867,
      high_price: 4.195,
      low_price: 3.82,
      quote_volume: 340_000_000,
      event_time_ms: now,
    },
  ];
}

export const DEMO_TICKS: TickerTick[] = buildDemoTicks(BASE_NOW);

function makeSparkline(values: number[], now: number = BASE_NOW): SparklinePoint[] {
  return values.map((value, idx) => ({
    timestamp_ms: now - (values.length - idx) * 86_400_000,
    value,
  }));
}

export function buildDemoWatchedTraders(now: number = Date.now()): WatchedTraderRecord[] {
  return [
    {
      portfolio_id: '5108371059752839168',
      nickname: '鎏渊',
      avatar_url: null,
      tier: 'VipSubSecond',
      alerts_enabled: true,
      phone_call_enabled: true,
      added_at_ms: now - 86_400_000 * 12,
    },
    {
      portfolio_id: '5075281354358777856',
      nickname: '熬鹰资本',
      avatar_url: null,
      tier: 'VipSubSecond',
      alerts_enabled: true,
      phone_call_enabled: true,
      added_at_ms: now - 86_400_000 * 9,
    },
    {
      portfolio_id: '5220353268400908033',
      nickname: '首席操盘手',
      avatar_url: null,
      tier: 'StandardSilent',
      alerts_enabled: true,
      phone_call_enabled: false,
      added_at_ms: now - 86_400_000 * 5,
    },
  ];
}

export const DEMO_WATCHED_TRADERS: WatchedTraderRecord[] = buildDemoWatchedTraders(BASE_NOW);

const LIUYUAN_ROI_VALUES = [-4.2, -1.5, 6.8, 14.2, 11.9, 24.5, 38.0, 52.4, 48.1, 74.6, 102.3, 134.8, 159.2, 186.42];
const AOYING_ROI_VALUES = [2.1, 8.4, 5.2, 19.6, 31.0, 28.4, 46.2, 63.5, 79.1, 94.0, 112.6, 128.4, 135.0, 142.18];

export function buildDemoLobbyCards(now: number = Date.now()): LobbyTraderCard[] {
  return [
    {
      portfolio_id: '5108371059752839168',
      nickname: '鎏渊',
      avatar_url: null,
      current_copy_count: 1000,
      max_copy_count: 1000,
      roi: 186.42,
      pnl: 428_650.8,
      aum: 2_860_000,
      mdd: 8.45,
      win_rate: 78.6,
      sharp_ratio: 3.42,
      tags: ['隐藏仓位已穿透', 'VIP 1s 轮询', '趋势波段'],
      sparkline: makeSparkline(LIUYUAN_ROI_VALUES, now),
    },
    {
      portfolio_id: '5075281354358777856',
      nickname: '熬鹰资本',
      avatar_url: null,
      current_copy_count: 856,
      max_copy_count: 1000,
      roi: 142.18,
      pnl: 319_420.0,
      aum: 1_945_000,
      mdd: 11.2,
      win_rate: 82.4,
      sharp_ratio: 2.95,
      tags: ['均值回归', '高频接针', 'VIP 1s 轮询'],
      sparkline: makeSparkline(AOYING_ROI_VALUES, now),
    },
    {
      portfolio_id: '5220353268400908033',
      nickname: '首席操盘手',
      avatar_url: null,
      current_copy_count: 642,
      max_copy_count: 800,
      roi: 94.65,
      pnl: 186_230.5,
      aum: 1_320_000,
      mdd: 6.8,
      win_rate: 74.1,
      sharp_ratio: 2.68,
      tags: ['低回撤', '主流币专注'],
      sparkline: makeSparkline([-2.0, 1.4, 7.2, 12.8, 18.5, 22.1, 31.4, 39.8, 47.2, 58.6, 69.4, 78.2, 86.9, 94.65], now),
    },
    {
      portfolio_id: '4794150057005208320',
      nickname: 'Btc星辰',
      avatar_url: null,
      current_copy_count: 518,
      max_copy_count: 700,
      roi: 68.34,
      pnl: 124_890.0,
      aum: 980_000,
      mdd: 9.6,
      win_rate: 71.5,
      sharp_ratio: 2.24,
      tags: ['BTC 专精', '严格止损'],
      sparkline: makeSparkline([1.2, -3.4, 4.8, 9.6, 15.2, 19.8, 24.5, 31.2, 29.4, 41.0, 49.8, 56.2, 62.7, 68.34], now),
    },
  ];
}

export const DEMO_LOBBY_CARDS: LobbyTraderCard[] = buildDemoLobbyCards(BASE_NOW);

export function buildDemoTraderSnapshots(now: number = Date.now()): Record<string, TraderFullSnapshot> {
  return {
    '5108371059752839168': {
      portfolio_id: '5108371059752839168',
      nickname: '鎏渊',
      avatar_url: null,
      status: 'Active',
      position_show: false,
      time_range: '30D',
      current_copy_count: 1000,
      max_copy_count: 1000,
      total_copy_count: 4280,
      close_lead_count: 312,
      aum_usdt: 2_860_000,
      copy_aum_usdt: 2_695_000,
      margin_balance_usdt: 165_000,
      copier_pnl_usdt: 1_284_500,
      profit_sharing_rate: 10,
      min_copy_usdt: 100,
      roi_30d: 186.42,
      pnl_30d: 428_650.8,
      mdd_30d: 8.45,
      win_rate_30d: 78.6,
      sharp_ratio: 3.42,
      win_orders: 245,
      total_orders: 312,
      tags: ['VIP 1s 轮询', '趋势波段'],
      roi_curve: makeSparkline(LIUYUAN_ROI_VALUES, now),
      coin_preferences: [
        { asset: 'BTC', ratio_pct: 62.5 },
        { asset: 'ETH', ratio_pct: 24.0 },
        { asset: 'SOL', ratio_pct: 13.5 },
      ],
      leverage_summary: {
        static_wallet_usdt: 142_800,
        dynamic_equity_usdt: 165_000,
        total_notional_usdt: 1_512_600,
        total_unrealized_pnl_usdt: 22_200,
        nominal_leverage: 10.59,
        effective_leverage: 9.17,
      },
      positions: [
        {
          symbol: 'BTCUSDT',
          side: 'Long',
          qty: 11.5,
          entry_price: 94860.0,
          mark_price: 96420.5,
          unrealized_pnl: 17945.75,
          roe_pct: 32.89,
          leverage: 20,
          leverage_inferred: true,
          is_hidden_penetrated: true,
        },
        {
          symbol: 'ETHUSDT',
          side: 'Long',
          qty: 116.0,
          entry_price: 3583.5,
          mark_price: 3620.25,
          unrealized_pnl: 4263.0,
          roe_pct: 15.38,
          leverage: 15,
          leverage_inferred: true,
          is_hidden_penetrated: true,
        },
      ],
      timeline: [
        {
          id: 'tl-1',
          symbol: 'BTCUSDT',
          side: 'Long',
          action: 'AddPosition',
          start_time_ms: now - 1_200_000,
          end_time_ms: now - 1_191_000,
          fill_count: 4,
          total_qty: 3.5,
          avg_price: 95420.0,
          realized_pnl: 0,
          qty_before: 8.0,
          qty_after: 11.5,
          avg_cost_after: 94860.0,
        },
        {
          id: 'tl-2',
          symbol: 'BTCUSDT',
          side: 'Long',
          action: 'OpenEntry',
          start_time_ms: now - 7_800_000,
          end_time_ms: now - 7_788_000,
          fill_count: 6,
          total_qty: 8.0,
          avg_price: 94615.0,
          realized_pnl: 0,
          qty_before: 0,
          qty_after: 8.0,
          avg_cost_after: 94615.0,
        },
        {
          id: 'tl-3',
          symbol: 'SOLUSDT',
          side: 'Long',
          action: 'FullClose',
          start_time_ms: now - 18_400_000,
          end_time_ms: now - 18_392_000,
          fill_count: 3,
          total_qty: 1200,
          avg_price: 214.8,
          realized_pnl: 11_640.0,
          qty_before: 1200,
          qty_after: 0,
          avg_cost_after: 0,
        },
      ],
      recent_orders: [],
      position_history: [],
      fetched_at_ms: now,
      positions_fetched_at_ms: now,
    },
    '5075281354358777856': {
      portfolio_id: '5075281354358777856',
      nickname: '熬鹰资本',
      avatar_url: null,
      status: 'Active',
      position_show: true,
      time_range: '30D',
      current_copy_count: 856,
      max_copy_count: 1000,
      total_copy_count: 3190,
      close_lead_count: 486,
      aum_usdt: 1_945_000,
      copy_aum_usdt: 1_825_000,
      margin_balance_usdt: 120_000,
      copier_pnl_usdt: 892_100,
      profit_sharing_rate: 10,
      min_copy_usdt: 100,
      roi_30d: 142.18,
      pnl_30d: 319_420.0,
      mdd_30d: 11.2,
      win_rate_30d: 82.4,
      sharp_ratio: 2.95,
      win_orders: 401,
      total_orders: 486,
      tags: ['均值回归', '高频接针'],
      roi_curve: makeSparkline(AOYING_ROI_VALUES, now),
      coin_preferences: [
        { asset: 'BTC', ratio_pct: 54.0 },
        { asset: 'SOL', ratio_pct: 29.5 },
        { asset: 'DOGE', ratio_pct: 16.5 },
      ],
      leverage_summary: {
        static_wallet_usdt: 118_500,
        dynamic_equity_usdt: 120_000,
        total_notional_usdt: 681_600,
        total_unrealized_pnl_usdt: 1_500,
        nominal_leverage: 5.75,
        effective_leverage: 5.68,
      },
      positions: [
        {
          symbol: 'BTCUSDT',
          side: 'Short',
          qty: 4.5,
          entry_price: 96980.0,
          mark_price: 96420.5,
          unrealized_pnl: 2517.75,
          roe_pct: 12.98,
          leverage: 10,
          leverage_inferred: false,
          is_hidden_penetrated: false,
        },
        {
          symbol: 'SOLUSDT',
          side: 'Long',
          qty: 1150,
          entry_price: 211.2,
          mark_price: 215.4,
          unrealized_pnl: 4830.0,
          roe_pct: 19.89,
          leverage: 10,
          leverage_inferred: false,
          is_hidden_penetrated: false,
        },
      ],
      timeline: [
        {
          id: 'tl-ay-1',
          symbol: 'BTCUSDT',
          side: 'Short',
          action: 'OpenEntry',
          start_time_ms: now - 2_400_000,
          end_time_ms: now - 2_395_000,
          fill_count: 2,
          total_qty: 4.5,
          avg_price: 96980.0,
          realized_pnl: 0,
          qty_before: 0,
          qty_after: 4.5,
          avg_cost_after: 96980.0,
        },
      ],
      recent_orders: [],
      position_history: [],
      fetched_at_ms: now,
      positions_fetched_at_ms: now,
    },
  };
}

export function buildDemoTraderSnapshot(
  portfolioId: string,
  timeRange = '30D',
  now: number = Date.now(),
): TraderFullSnapshot {
  const snapshots = buildDemoTraderSnapshots(now);
  const base = snapshots[portfolioId] ?? Object.values(snapshots)[0];
  return { ...base, portfolio_id: portfolioId, time_range: timeRange };
}

export const DEMO_TRADER_SNAPSHOTS: Record<string, TraderFullSnapshot> =
  buildDemoTraderSnapshots(BASE_NOW);

export function buildDemoLobbyPage(now: number = Date.now()): LobbyPage {
  const items = buildDemoLobbyCards(now);
  return {
    total: items.length,
    items,
  };
}

const DEMO_SUBCENT_PRICES: Record<string, number> = {
  '1000PEPEUSDT': 0.0085123,
  '1000SHIBUSDT': 0.02456,
  '1000BONKUSDT': 0.03215,
  '1000FLOKIUSDT': 0.1742,
  '1000LUNCUSDT': 0.1124,
  NEIROUSDT: 0.0002512,
  PEPEUSDT: 0.0000185,
  BONKUSDT: 0.0000321,
  SHIBUSDT: 0.0000246,
  WIFUSDT: 2.345,
};

function resolveDemoReferencePrice(symbol: string): number {
  const cleanSym = symbol.trim().toUpperCase() || 'BTCUSDT';
  const tickMatch = DEMO_TICKS.find((t) => t.symbol === cleanSym);
  if (tickMatch) return tickMatch.last_price;
  return DEMO_SUBCENT_PRICES[cleanSym] ?? 96420.5;
}

function roundToPrecision(val: number, digits: number): number {
  const d = Math.max(0, Math.min(10, Math.floor(digits)));
  return Number(val.toFixed(d));
}

export function buildDemoDerivativesOverview(symbol: string, period = '5m'): DerivativesOverview {
  const now = Date.now();
  const cleanSym = symbol.trim().toUpperCase() || 'BTCUSDT';
  const mark = resolveDemoReferencePrice(cleanSym);
  const priceDigits = Math.max(
    defaultSymbolTradeSpec(cleanSym).price_precision,
    smartPriceDecimals(mark, cleanSym),
  );

  const oiSeries = Array.from({ length: 24 }, (_, idx) => {
    const oiUsdt = 18_400_000_000 + idx * 62_000_000 + Math.sin(idx * 0.7) * 95_000_000;
    return {
      timestamp_ms: now - (24 - idx) * 300_000,
      open_interest_qty: Number((oiUsdt / mark).toFixed(2)),
      open_interest_usdt: Number(oiUsdt.toFixed(0)),
      change_pct: Number((0.18 + Math.sin(idx * 0.6) * 0.42).toFixed(2)),
    };
  });

  const topLsSeries = Array.from({ length: 24 }, (_, idx) => {
    const longPct = 61.5 + Math.sin(idx * 0.45) * 3.2;
    const shortPct = 100 - longPct;
    return {
      timestamp_ms: now - (24 - idx) * 300_000,
      long_account_pct: Number(longPct.toFixed(2)),
      short_account_pct: Number(shortPct.toFixed(2)),
      long_short_ratio: Number((longPct / shortPct).toFixed(3)),
    };
  });

  const takerSeries = Array.from({ length: 24 }, (_, idx) => {
    const buyVol = 92_000_000 + (idx % 5) * 18_500_000;
    const sellVol = 74_000_000 + ((idx + 2) % 4) * 16_200_000;
    return {
      timestamp_ms: now - (24 - idx) * 300_000,
      buy_vol: buyVol,
      sell_vol: sellVol,
      buy_sell_ratio: Number((buyVol / sellVol).toFixed(3)),
    };
  });

  return {
    symbol: cleanSym,
    period,
    mark_price: mark,
    index_price: roundToPrecision(mark * 0.9997, priceDigits),
    funding_rate_pct: 0.0185,
    funding_interval_hours: 8,
    annualized_pct: Number((0.0185 * 3 * 365).toFixed(2)),
    next_funding_time_ms: now + 9_420_000,
    current_oi_usdt: 19_860_000_000,
    oi_change_5m_pct: 1.84,
    oi_change_1h_pct: 4.62,
    top_trader_long_pct: 64.18,
    top_trader_short_pct: 35.82,
    top_trader_ls_ratio: 1.792,
    taker_buy_pct: 56.84,
    taker_sell_pct: 43.16,
    taker_bs_ratio: 1.317,
    liq_long_1h_usdt: 4_280_000,
    liq_short_1h_usdt: 14_920_000,
    oi_series: oiSeries,
    top_ls_series: topLsSeries,
    taker_vol_series: takerSeries,
    liquidation_bands: [
      {
        leverage_tier: 100,
        is_short_liquidation: true,
        band_low: mark * 1.007,
        band_high: mark * 1.0105,
        center_price: roundToPrecision(mark * 1.0088, priceDigits),
        intensity_usdt: 86_400_000,
        intensity_pct: 92,
        label: '100x 空头强平磁吸区',
      },
      {
        leverage_tier: 50,
        is_short_liquidation: true,
        band_low: mark * 1.016,
        band_high: mark * 1.021,
        center_price: roundToPrecision(mark * 1.0185, priceDigits),
        intensity_usdt: 124_800_000,
        intensity_pct: 100,
        label: '50x 空头强平磁吸区',
      },
      {
        leverage_tier: 25,
        is_short_liquidation: true,
        band_low: mark * 1.034,
        band_high: mark * 1.041,
        center_price: roundToPrecision(mark * 1.0375, priceDigits),
        intensity_usdt: 74_200_000,
        intensity_pct: 64,
        label: '25x 空头强平磁吸区',
      },
      {
        leverage_tier: 10,
        is_short_liquidation: true,
        band_low: mark * 1.088,
        band_high: mark * 1.098,
        center_price: roundToPrecision(mark * 1.093, priceDigits),
        intensity_usdt: 41_500_000,
        intensity_pct: 38,
        label: '10x 空头强平磁吸区',
      },
      {
        leverage_tier: 100,
        is_short_liquidation: false,
        band_low: mark * 0.9895,
        band_high: mark * 0.993,
        center_price: roundToPrecision(mark * 0.9912, priceDigits),
        intensity_usdt: 94_600_000,
        intensity_pct: 84,
        label: '100x 多头强平磁吸区',
      },
      {
        leverage_tier: 50,
        is_short_liquidation: false,
        band_low: mark * 0.979,
        band_high: mark * 0.9835,
        center_price: roundToPrecision(mark * 0.9812, priceDigits),
        intensity_usdt: 118_200_000,
        intensity_pct: 96,
        label: '50x 多头强平磁吸区',
      },
      {
        leverage_tier: 25,
        is_short_liquidation: false,
        band_low: mark * 0.958,
        band_high: mark * 0.964,
        center_price: roundToPrecision(mark * 0.961, priceDigits),
        intensity_usdt: 68_900_000,
        intensity_pct: 58,
        label: '25x 多头强平磁吸区',
      },
      {
        leverage_tier: 10,
        is_short_liquidation: false,
        band_low: mark * 0.902,
        band_high: mark * 0.912,
        center_price: roundToPrecision(mark * 0.907, priceDigits),
        intensity_usdt: 36_400_000,
        intensity_pct: 31,
        label: '10x 多头强平磁吸区',
      },
    ],
    funding_top_positive: [
      { symbol: 'SUIUSDT', mark_price: 4.128, index_price: 4.125, funding_rate_pct: 0.0842, annualized_pct: 92.2, funding_interval_hours: 8, next_funding_time_ms: now + 9_420_000 },
      { symbol: 'DOGEUSDT', mark_price: 0.4182, index_price: 0.4179, funding_rate_pct: 0.0615, annualized_pct: 67.3, funding_interval_hours: 8, next_funding_time_ms: now + 9_420_000 },
      { symbol: 'SOLUSDT', mark_price: 215.4, index_price: 215.2, funding_rate_pct: 0.0428, annualized_pct: 46.9, funding_interval_hours: 8, next_funding_time_ms: now + 9_420_000 },
      { symbol: 'XRPUSDT', mark_price: 2.482, index_price: 2.48, funding_rate_pct: 0.0312, annualized_pct: 34.2, funding_interval_hours: 8, next_funding_time_ms: now + 9_420_000 },
    ],
    funding_top_negative: [
      { symbol: 'TRBUSDT', mark_price: 68.45, index_price: 68.62, funding_rate_pct: -0.142, annualized_pct: -311.0, funding_interval_hours: 4, next_funding_time_ms: now + 9_420_000 },
      { symbol: 'BLZUSDT', mark_price: 0.1642, index_price: 0.1648, funding_rate_pct: -0.0985, annualized_pct: -215.7, funding_interval_hours: 4, next_funding_time_ms: now + 9_420_000 },
      { symbol: 'API3USDT', mark_price: 2.185, index_price: 2.189, funding_rate_pct: -0.064, annualized_pct: -70.1, funding_interval_hours: 8, next_funding_time_ms: now + 9_420_000 },
      { symbol: 'ARKUSDT', mark_price: 0.692, index_price: 0.693, funding_rate_pct: -0.0512, annualized_pct: -56.1, funding_interval_hours: 8, next_funding_time_ms: now + 9_420_000 },
    ],
    recent_liquidations: buildDemoLiquidations(now),
    coinglass_api_enhanced: false,
    fetched_at_ms: now,
  };
}

export function buildDemoLiquidations(now: number = Date.now()): LiquidationOrderTick[] {
  return [
    {
      symbol: 'BTCUSDT',
      side: 'BUY',
      price: 96480.0,
      qty: 8.65,
      notional_usdt: 834_552,
      timestamp_ms: now - 35_000,
    },
    {
      symbol: 'ETHUSDT',
      side: 'BUY',
      price: 3628.5,
      qty: 142.0,
      notional_usdt: 515_247,
      timestamp_ms: now - 92_000,
    },
    {
      symbol: 'SOLUSDT',
      side: 'SELL',
      price: 214.1,
      qty: 1680,
      notional_usdt: 359_688,
      timestamp_ms: now - 180_000,
    },
  ];
}

export const DEMO_LIQUIDATIONS: LiquidationOrderTick[] = buildDemoLiquidations(BASE_NOW);

export function buildDemoElfAnomalies(now: number = Date.now()): ElfAnomalyItem[] {
  return [
    {
      id: 'elf-demo-1',
      kind: 'RapidPump',
      symbol: 'BTCUSDT',
      is_bullish: true,
      headline: 'BTCUSDT 1分钟闪电拉升 +2.48%',
      detail: '主动买盘连续扫穿 95,800 ~ 96,420 卖墙，已触发语音电话强提醒',
      price: 96420.5,
      delta_pct: 2.48,
      notional_usdt: 18_420_000,
      phone_triggered: true,
      timestamp_ms: now - 28_000,
    },
    {
      id: 'elf-demo-2',
      kind: 'WhaleTrade',
      symbol: 'BTCUSDT',
      is_bullish: true,
      headline: 'BTCUSDT 巨鲸主动市价买入 $2.68M',
      detail: '单笔聚合吃单 27.82 BTC @ 96,355.0 USDT',
      price: 96355.0,
      delta_pct: null,
      notional_usdt: 2_680_596,
      phone_triggered: false,
      timestamp_ms: now - 64_000,
    },
    {
      id: 'elf-demo-3',
      kind: 'LargeLiquidation',
      symbol: 'BTCUSDT',
      is_bullish: true,
      headline: 'BTCUSDT 60秒空头连环爆仓 $1.92M',
      detail: '突破 96,000 关口引发高倍空单密集强平瀑布',
      price: 96280.0,
      delta_pct: 1.92,
      notional_usdt: 1_924_000,
      phone_triggered: true,
      timestamp_ms: now - 115_000,
    },
    {
      id: 'elf-demo-4',
      kind: 'IntegerBreakout',
      symbol: 'BTCUSDT',
      is_bullish: true,
      headline: 'BTCUSDT 放量突破 $96,000 整数大关',
      detail: '24h 成交额同步放大 3.8 倍，上方 50x 空头清算磁吸区位于 98,200',
      price: 96012.0,
      delta_pct: 3.12,
      notional_usdt: null,
      phone_triggered: false,
      timestamp_ms: now - 210_000,
    },
    {
      id: 'elf-demo-5',
      kind: 'OiSurge',
      symbol: 'SOLUSDT',
      is_bullish: true,
      headline: 'SOLUSDT 5分钟持仓量激增 +3.94%',
      detail: '价格与合约未平仓量同步上行，主力多头主动加仓明显',
      price: 215.4,
      delta_pct: 3.94,
      notional_usdt: 46_800_000,
      phone_triggered: false,
      timestamp_ms: now - 340_000,
    },
  ];
}

export const DEMO_ELF_ANOMALIES: ElfAnomalyItem[] = buildDemoElfAnomalies(BASE_NOW);

export function buildDemoPriceRules(now: number = Date.now()): PriceAlertRule[] {
  return [
    {
      id: 'rule-demo-1',
      symbol: 'BTCUSDT',
      condition: 'CrossAbove',
      target_price: 98000,
      note: '触及 50x 空头清算密集区，注意分批止盈',
      phone_call_enabled: true,
      one_shot: true,
      enabled: true,
      triggered_at_ms: null,
      created_at_ms: now - 3_600_000,
    },
    {
      id: 'rule-demo-2',
      symbol: 'ETHUSDT',
      condition: 'CrossBelow',
      target_price: 3480,
      note: '回踩日内前低支撑接针观察',
      phone_call_enabled: true,
      one_shot: false,
      enabled: true,
      triggered_at_ms: null,
      created_at_ms: now - 7_200_000,
    },
  ];
}

export const DEMO_PRICE_RULES: PriceAlertRule[] = buildDemoPriceRules(BASE_NOW);

export function buildDemoAlertRecords(now: number = Date.now()): StoredAlertRecord[] {
  return [
    {
      event: {
        id: 'al-1',
        category: 'TraderAction',
        severity: 'CriticalPhone',
        cooldown_key: '5108371059752839168:BTCUSDT',
        title: '【VIP 穿透】鎏渊 加仓 BTCUSDT 多单 +3.50 BTC',
        summary: '15s 聚合均价 95,420.0，加仓后总持仓 11.50 BTC（均价 94,860.0，账户有效杠杆 9.17x）',
        symbol: 'BTCUSDT',
        timestamp_ms: now - 1_190_000,
      },
      delivered_channels: ['本机置顶弹窗', '语音播报', '飞书卡片', 'PushPlus 语音电话'],
    },
    {
      event: {
        id: 'al-2',
        category: 'MarketAnomaly',
        severity: 'CriticalPhone',
        cooldown_key: 'BTCUSDT:RapidPump',
        title: 'BTCUSDT 1分钟闪电拉升 +2.48%',
        summary: '现价 96,420.5 USDT，60s 连环爆仓 $1.92M，已触发冷却保护锁（300s）',
        symbol: 'BTCUSDT',
        timestamp_ms: now - 28_000,
      },
      delivered_channels: ['本机置顶弹窗', '飞书卡片'],
    },
  ];
}

export const DEMO_ALERT_RECORDS: StoredAlertRecord[] = buildDemoAlertRecords(BASE_NOW);

export function buildDemoFuturesSnapshot(symbol: string, interval: string): FuturesMarketSnapshot {
  const now = Date.now();
  const cleanSym = symbol.trim().toUpperCase() || 'BTCUSDT';
  const spec = defaultSymbolTradeSpec(cleanSym);
  const targetClose = resolveDemoReferencePrice(cleanSym);
  const priceDigits = Math.max(spec.price_precision, smartPriceDecimals(targetClose, cleanSym));
  const qtyDigits = spec.quantity_precision;
  const qtyScale = targetClose < 1 ? Math.max(100, Math.round(500 / targetClose)) : 1;
  const stepMs =
    interval === '1m'
      ? 60_000
      : interval === '5m'
        ? 300_000
        : interval === '15m'
          ? 900_000
          : interval === '1h'
            ? 3_600_000
            : interval === '4h'
              ? 14_400_000
              : 86_400_000;

  // Deterministic realistic multi-swing candle path ending right at `targetClose`
  const relOffsets = [
    -0.024, -0.022, -0.025, -0.021, -0.018, -0.019, -0.016, -0.013, -0.015, -0.017, -0.014, -0.011,
    -0.009, -0.012, -0.01, -0.007, -0.004, -0.006, -0.008, -0.005, -0.002, -0.004, -0.001, 0.002,
    0.0, -0.003, -0.005, -0.002, 0.001, 0.004, 0.002, -0.001, 0.003, 0.006, 0.004, 0.001,
    -0.002, -0.004, -0.001, 0.003, 0.007, 0.005, 0.008, 0.006, 0.009, 0.007, 0.004, 0.002,
    -0.001, 0.002, 0.005, 0.003, 0.006, 0.009, 0.007, 0.011, 0.008, 0.005, 0.003, 0.006,
    0.004, -0.002, -0.003, 0.0,
  ];

  const klines = relOffsets.map((rel, idx) => {
    const prevRel = idx === 0 ? rel - 0.002 : relOffsets[idx - 1];
    const open = roundToPrecision(targetClose * (1 + prevRel), priceDigits);
    const close = roundToPrecision(targetClose * (1 + rel), priceDigits);
    const bodyMax = Math.max(open, close);
    const bodyMin = Math.min(open, close);
    const wickUp = targetClose * (0.0015 + ((idx * 7) % 5) * 0.0007);
    const wickDn = targetClose * (0.0014 + ((idx * 11) % 5) * 0.0006);
    const high = roundToPrecision(bodyMax + wickUp, priceDigits);
    const low = Math.max(spec.tick_size, roundToPrecision(bodyMin - wickDn, priceDigits));
    const openTime = now - (relOffsets.length - idx) * stepMs;
    const vol = roundToPrecision(
      (85 + ((idx * 29) % 190) + Math.abs(rel - prevRel) * 28_000) * qtyScale,
      qtyDigits,
    );
    return {
      open_time_ms: openTime,
      open,
      high,
      low,
      close,
      volume: vol,
      close_time_ms: openTime + stepMs - 1,
      quote_volume: Number((vol * close).toFixed(2)),
      is_closed: idx < relOffsets.length - 1,
    };
  });

  const tickStep = Math.max(
    spec.tick_size,
    targetClose >= 1000 ? 2.5 : roundToPrecision(targetClose * 0.0005, priceDigits) || spec.tick_size,
  );
  let askAcc = 0;
  const asks = Array.from({ length: 10 }, (_, idx) => {
    const qty = roundToPrecision((0.42 + ((idx * 3) % 7) * 0.68) * qtyScale, qtyDigits);
    askAcc = roundToPrecision(askAcc + qty, qtyDigits);
    return {
      price: roundToPrecision(targetClose + (idx + 1) * tickStep, priceDigits),
      qty,
      total: askAcc,
    };
  });

  let bidAcc = 0;
  const bids = Array.from({ length: 10 }, (_, idx) => {
    const qty = roundToPrecision((0.55 + ((idx * 5) % 8) * 0.72) * qtyScale, qtyDigits);
    bidAcc = roundToPrecision(bidAcc + qty, qtyDigits);
    return {
      price: Math.max(
        spec.tick_size,
        roundToPrecision(targetClose - (idx + 1) * tickStep, priceDigits),
      ),
      qty,
      total: bidAcc,
    };
  });

  const recentTrades = Array.from({ length: 14 }, (_, idx) => ({
    id: 900_100 + idx,
    symbol: cleanSym,
    price: Math.max(
      spec.tick_size,
      roundToPrecision(targetClose + ((idx % 3) - 1) * (tickStep * 0.4), priceDigits),
    ),
    qty: roundToPrecision((0.18 + ((idx * 7) % 11) * 0.24) * qtyScale, qtyDigits),
    is_buyer_maker: idx % 3 === 1,
    timestamp_ms: now - idx * 1_800,
  }));

  return {
    symbol: cleanSym,
    interval,
    spec,
    klines,
    depth: {
      symbol: cleanSym,
      asks,
      bids,
      updated_at_ms: now,
    },
    recent_trades: recentTrades,
    fetched_at_ms: now,
  };
}

export function buildDemoSquarePosts(now: number = Date.now()): SquarePost[] {
  return [
    {
      id: 'sq-1001',
      card_type: 'TEXT',
      is_long_article: true,
      title: 'BTC 突破 96,000 后清算结构拆解：上方 98.2k 空头磁吸区与仓位管理节奏',
      body: '从衍生品盘口结构看，刚才 95,800 一线放量突破触发了约 192 万美元空头连环强平，但全网资金费率仍维持在 0.0185% 温和区间，说明散户尚未出现极端追多拥挤。\n\n当前重点关注两个关键价位：\n1. 上方 98,150 ~ 98,400 为 50x 空头强平密集磁吸带（累计约 1.24 亿美元），短线存在继续向上扫流动性的动力；\n2. 下方 94,850 为日内突破回踩换手区，跌破前维持低倍顺势底仓，严禁在磁吸带附近满仓追高。',
      author_id: 'creator-cfb651430e38',
      username: 'Square-Creator-cfb651430e38',
      author_name: '首席操盘手 · 盘口笔记',
      author_avatar: null,
      author_verified: true,
      author_verification_type: 1,
      published_at_sec: Math.floor((now - 900_000) / 1000),
      images: [],
      coin_tags: [
        {
          code: 'BTC',
          futures_symbol: 'BTCUSDT',
          price: '96420.5',
          price_change_pct: 3.68,
          logo_url: null,
        },
        {
          code: 'ETH',
          futures_symbol: 'ETHUSDT',
          price: '3620.25',
          price_change_pct: 3.44,
          logo_url: null,
        },
      ],
      hashtags: ['#BTC走势分析', '#清算地图', '#仓位管理'],
      futures_share: {
        symbol: 'BTCUSDT',
        position_side: 'LONG',
        leverage: 15,
        entry_price: '94615.0',
        mark_price: '96420.5',
        pnl: '+17,945.75',
        return_rate_pct: 28.62,
      },
      quote_post: null,
      like_count: 428,
      comment_count: 64,
      quote_count: 19,
      share_count: 52,
      view_count: 28_640,
      web_link: null,
    },
    {
      id: 'sq-1002',
      card_type: 'TEXT',
      is_long_article: false,
      title: null,
      body: 'SOL 5分钟合约未平仓量（OI）同步放大 +3.94%，大户多空持仓比维持 1.82 偏多结构。回踩 211 ~ 212 区间承接力度较强，继续按三分仓纪律持有底仓，移动止损上移至成本位上方。',
      author_id: 'creator-liuyuan-alpha',
      username: 'LiuyuanMacro',
      author_name: '鎏渊宏观量化',
      author_avatar: null,
      author_verified: true,
      author_verification_type: 1,
      published_at_sec: Math.floor((now - 2_700_000) / 1000),
      images: [],
      coin_tags: [
        {
          code: 'SOL',
          futures_symbol: 'SOLUSDT',
          price: '215.40',
          price_change_pct: 5.18,
          logo_url: null,
        },
      ],
      hashtags: ['#SOL', '#大户持仓比'],
      futures_share: null,
      quote_post: null,
      like_count: 265,
      comment_count: 38,
      quote_count: 9,
      share_count: 27,
      view_count: 15_920,
      web_link: null,
    },
    {
      id: 'sq-1003',
      card_type: 'TEXT',
      is_long_article: false,
      title: null,
      body: '负费率极端榜注意 TRB（-0.142%）与 API3（-0.064%）：空头拥挤度处于近 7 日高位，结算前 15 分钟谨防逼空插针吃费率双向扫损，右侧未出拐点前切勿逆势猜顶。',
      author_id: 'creator-aoying-desk',
      username: 'AoyingDesk',
      author_name: '熬鹰复盘室',
      author_avatar: null,
      author_verified: false,
      author_verification_type: 0,
      published_at_sec: Math.floor((now - 5_400_000) / 1000),
      images: [],
      coin_tags: [
        {
          code: 'BTC',
          futures_symbol: 'BTCUSDT',
          price: '96420.5',
          price_change_pct: 3.68,
          logo_url: null,
        },
      ],
      hashtags: ['#资金费率', '#风控纪律'],
      futures_share: null,
      quote_post: null,
      like_count: 189,
      comment_count: 24,
      quote_count: 6,
      share_count: 15,
      view_count: 11_340,
      web_link: null,
    },
  ];
}

export const DEMO_SQUARE_POSTS: SquarePost[] = buildDemoSquarePosts(BASE_NOW);

export function buildDemoWatchedCreators(now: number = Date.now()): WatchedSquareCreatorRecord[] {
  return [
    {
      author_id: 'creator-cfb651430e38',
      username: 'Square-Creator-cfb651430e38',
      author_name: '首席操盘手 · 盘口笔记',
      avatar_url: null,
      alerts_enabled: true,
      phone_call_enabled: false,
      last_seen_post_id: 'sq-1001',
      last_seen_post_ts: Math.floor((now - 900_000) / 1000),
      added_at_ms: now - 86_400_000 * 7,
    },
    {
      author_id: 'creator-liuyuan-alpha',
      username: 'LiuyuanMacro',
      author_name: '鎏渊宏观量化',
      avatar_url: null,
      alerts_enabled: true,
      phone_call_enabled: false,
      last_seen_post_id: 'sq-1002',
      last_seen_post_ts: Math.floor((now - 2_700_000) / 1000),
      added_at_ms: now - 86_400_000 * 4,
    },
  ];
}

export const DEMO_WATCHED_CREATORS: WatchedSquareCreatorRecord[] = buildDemoWatchedCreators(BASE_NOW);

export function buildDemoSquareFeed(): SquareFeedPage {
  const now = Date.now();
  return {
    posts: buildDemoSquarePosts(now),
    has_more: false,
    fetched_at_ms: now,
  };
}

export function buildDemoSquareComments(postId: string): SquareCommentsPage {
  const now = Date.now();
  return {
    post_id: postId,
    page_index: 1,
    has_more: false,
    comments: [
      {
        comment_id: 'cmt-1',
        post_id: postId,
        square_uid: 'creator-cfb651430e38',
        nickname: '首席操盘手 · 盘口笔记',
        username: 'Square-Creator-cfb651430e38',
        avatar_url: null,
        verified_type: 1,
        comment: '补充说明：若晚间美盘开盘前先虚破 98.2k 扫完 50x 空头止损又快速收回 97.6k 下方，我会先减半锁住浮盈。',
        like_count: 86,
        reply_count: 5,
        is_author: true,
        is_pinned: true,
        is_ai_reply: false,
        comment_time_label: '10分钟前',
        comment_timestamp_ms: now - 600_000,
        parent_comment_id: null,
        parent_display_name: null,
      },
      {
        comment_id: 'cmt-2',
        post_id: postId,
        square_uid: 'reader-01',
        nickname: '稳健复利Quant',
        username: 'QuantSteady',
        avatar_url: null,
        verified_type: 0,
        comment: '结合 K 线上的清算磁吸带和带单均价线一起看确实直观，不用来回切三个软件了。',
        like_count: 34,
        reply_count: 1,
        is_author: false,
        is_pinned: false,
        is_ai_reply: false,
        comment_time_label: '6分钟前',
        comment_timestamp_ms: now - 360_000,
        parent_comment_id: null,
        parent_display_name: null,
      },
    ],
  };
}

export function buildDemoStrategyState(): StrategyDashboardState {
  const now = Date.now();
  return {
    config: {
      auto_enabled: true,
      mode: 'Paper',
      preset: 'RegimeAdaptive',
      symbols: ['BTCUSDT', 'ETHUSDT', 'SOLUSDT', 'BNBUSDT', 'DOGEUSDT'],
      interval: '15m',
      risk: {
        risk_per_trade_pct: 1.0,
        max_leverage: 5,
        daily_max_drawdown_pct: 3.0,
        max_open_positions: 2,
        initial_capital_usdt: 1000,
        max_portfolio_exposure_pct: 500,
        max_same_side_positions: 2,
      },
      ai_filter: {
        enabled: true,
        endpoint_url: 'https://api.openai.com/v1/chat/completions',
        model: 'gpt-4o-mini',
        timeout_secs: 6,
      },
      event_catalyst: {
        catalyst_note: '',
        bias: 'Neutral',
        pause_before_macro_event: false,
      },
      dynamic_radar_enabled: true,
    },
    portfolio: {
      initial_capital_usdt: 1000,
      available_margin_usdt: 720.5,
      equity_usdt: 1148.6,
      daily_anchor_equity_usdt: 1118.4,
      last_day_bucket: 0,
      circuit_breaker_reason: null,
      kill_switch_triggered: false,
      open_positions: [
        {
          symbol: 'BTCUSDT',
          side: 'Long',
          qty: 0.012,
          entry_price: 95120.0,
          mark_price: 96420.5,
          stop_price: 93850.0,
          take_profit_price: 98200.0,
          liquidation_price: 76980.0,
          leverage: 5,
          margin_used_usdt: 228.29,
          unrealized_pnl_usdt: 15.61,
          pyramid_count: 0,
          partial_taken: true,
          opened_at_ms: now - 5_400_000,
        },
        {
          symbol: 'ETHUSDT',
          side: 'Long',
          qty: 0.28,
          entry_price: 3568.0,
          mark_price: 3620.25,
          stop_price: 3495.0,
          take_profit_price: 3740.0,
          liquidation_price: 2912.0,
          leverage: 5,
          margin_used_usdt: 199.81,
          unrealized_pnl_usdt: 14.63,
          pyramid_count: 0,
          partial_taken: false,
          opened_at_ms: now - 3_600_000,
        },
      ],
      closed_trades: [
        {
          id: 'demo-paper-1',
          symbol: 'BTCUSDT',
          side: 'Long',
          entry_price: 95120.0,
          exit_price: 97660.0,
          qty: 0.012,
          leverage: 5,
          pnl_usdt: 29.32,
          pnl_pct: 12.84,
          fee_usdt: 1.16,
          close_reason: '2R 减半保本',
          opened_at_ms: now - 5_400_000,
          closed_at_ms: now - 1_800_000,
        },
        {
          id: 'demo-paper-2',
          symbol: 'SOLUSDT',
          side: 'Short',
          entry_price: 192.4,
          exit_price: 194.2,
          qty: 3.0,
          leverage: 5,
          pnl_usdt: -5.98,
          pnl_pct: -5.18,
          fee_usdt: 0.58,
          close_reason: '止损离场',
          opened_at_ms: now - 14_400_000,
          closed_at_ms: now - 9_000_000,
        },
      ],
      last_regime: 'Trending',
    },
    logs: [
      {
        timestamp_ms: now - 180_000,
        level: 'INFO',
        symbol: 'BTCUSDT',
        message: '自适应策略识别多头趋势 (ADX 28.4)，开多 0.012 BTC @ 95,120.00，硬止损 93,850.00',
      },
      {
        timestamp_ms: now - 120_000,
        level: 'INFO',
        symbol: 'ETHUSDT',
        message: 'EMA20/50 顺势回踩确认，开多 0.28 ETH @ 3,568.00，单笔止损风险 0.92%',
      },
      {
        timestamp_ms: now - 60_000,
        level: 'INFO',
        symbol: 'RISK',
        message: 'AI 共振过滤通过（顺应多头结构），当前 2/2 仓位运行中，日内净值 +2.70%',
      },
      {
        timestamp_ms: now - 15_000,
        level: 'INFO',
        symbol: 'SYSTEM',
        message: '模拟盘引擎已同步 5 标的 15m 已收盘 K 线，硬风控护栏正常',
      },
    ],
  };
}

interface PresetFixtureSpec {
  label: string;
  retPct: number;
  maxDdPct: number;
  winRatePct: number;
  profitFactor: number;
  sharpe: number;
  totalTrades: number;
  liquidations: number;
  equities: number[];
  samplePnls: Array<{ side: 'Long' | 'Short'; reason: string; pnlUsdt: number; pnlPct: number }>;
}

const PRESET_FIXTURES: Record<StrategyPreset, PresetFixtureSpec> = {
  RegimeAdaptive: {
    label: 'AI 市场状态自适应 (推荐)',
    retPct: 14.8,
    maxDdPct: 4.2,
    winRatePct: 56.2,
    profitFactor: 2.18,
    sharpe: 2.04,
    totalTrades: 16,
    liquidations: 0,
    equities: [1000, 1012, 1004, 1028, 1046, 1039, 1068, 1084, 1072, 1098, 1114, 1129, 1148.0],
    samplePnls: [
      { side: 'Long', reason: '2R移动止盈', pnlUsdt: 42.5, pnlPct: 4.1 },
      { side: 'Short', reason: 'ATR硬止损', pnlUsdt: -12.8, pnlPct: -1.1 },
      { side: 'Long', reason: '趋势追踪平仓', pnlUsdt: 36.2, pnlPct: 3.3 },
      { side: 'Long', reason: '布林上轨止盈', pnlUsdt: 28.4, pnlPct: 2.6 },
      { side: 'Short', reason: '趋势反转平仓', pnlUsdt: 19.6, pnlPct: 1.8 },
      { side: 'Long', reason: 'ATR硬止损', pnlUsdt: -11.4, pnlPct: -1.0 },
    ],
  },
  TrendBreakout: {
    label: '趋势突破跟踪 (低回撤)',
    retPct: 11.2,
    maxDdPct: 3.85,
    winRatePct: 45.0,
    profitFactor: 1.94,
    sharpe: 1.76,
    totalTrades: 20,
    liquidations: 0,
    equities: [1000, 994, 1011, 1005, 1034, 1029, 1052, 1044, 1071, 1086, 1095, 1104, 1112.0],
    samplePnls: [
      { side: 'Long', reason: '2R减半+追踪止盈', pnlUsdt: 48.2, pnlPct: 4.6 },
      { side: 'Long', reason: '2 ATR硬止损', pnlUsdt: -11.9, pnlPct: -1.1 },
      { side: 'Short', reason: '通道破位止盈', pnlUsdt: 33.4, pnlPct: 3.1 },
      { side: 'Long', reason: '2 ATR硬止损', pnlUsdt: -10.5, pnlPct: -1.0 },
      { side: 'Long', reason: '趋势追踪平仓', pnlUsdt: 39.8, pnlPct: 3.7 },
      { side: 'Short', reason: '保本止损', pnlUsdt: 2.1, pnlPct: 0.2 },
    ],
  },
  MeanReversion: {
    label: '均值回归反打 (高胜率)',
    retPct: 8.6,
    maxDdPct: 3.4,
    winRatePct: 66.7,
    profitFactor: 1.72,
    sharpe: 1.58,
    totalTrades: 18,
    liquidations: 0,
    equities: [1000, 1008, 1016, 1011, 1025, 1034, 1029, 1046, 1058, 1054, 1069, 1078, 1086.0],
    samplePnls: [
      { side: 'Long', reason: '布林中轨止盈', pnlUsdt: 18.4, pnlPct: 1.8 },
      { side: 'Short', reason: 'RSI回归止盈', pnlUsdt: 16.9, pnlPct: 1.6 },
      { side: 'Long', reason: '单边暴跌硬止损', pnlUsdt: -14.2, pnlPct: -1.3 },
      { side: 'Short', reason: '布林中轨止盈', pnlUsdt: 21.1, pnlPct: 2.0 },
      { side: 'Long', reason: 'RSI超卖反弹止盈', pnlUsdt: 15.8, pnlPct: 1.5 },
      { side: 'Long', reason: '布林中轨止盈', pnlUsdt: 14.3, pnlPct: 1.4 },
    ],
  },
  CompoundRollingExp: {
    label: '小资金浮盈滚仓实验 (高风险)',
    retPct: -38.4,
    maxDdPct: 49.5,
    winRatePct: 28.0,
    profitFactor: 0.62,
    sharpe: -0.9,
    totalTrades: 25,
    liquidations: 1,
    equities: [1000, 1068, 1142, 1095, 1218, 986, 892, 945, 782, 704, 658, 634, 616.0],
    samplePnls: [
      { side: 'Long', reason: '逆势插针强平', pnlUsdt: -214.5, pnlPct: -24.8 },
      { side: 'Long', reason: '金字塔加仓止盈', pnlUsdt: 96.4, pnlPct: 9.2 },
      { side: 'Short', reason: '滚仓回吐止损', pnlUsdt: -68.2, pnlPct: -7.1 },
      { side: 'Long', reason: '高杠杆强平', pnlUsdt: -118.0, pnlPct: -14.5 },
      { side: 'Short', reason: '滚仓止盈', pnlUsdt: 54.0, pnlPct: 6.4 },
      { side: 'Long', reason: '硬止损', pnlUsdt: -49.5, pnlPct: -5.2 },
    ],
  },
  EventDrivenAoying: {
    label: '事件驱动 · 熬鹰预期差',
    retPct: 18.4,
    maxDdPct: 3.6,
    winRatePct: 62.5,
    profitFactor: 2.42,
    sharpe: 2.31,
    totalTrades: 16,
    liquidations: 0,
    equities: [1000, 1018, 1011, 1044, 1062, 1054, 1091, 1118, 1106, 1138, 1156, 1171, 1184.0],
    samplePnls: [
      { side: 'Long', reason: '预期发酵2R半仓止盈', pnlUsdt: 52.4, pnlPct: 4.9 },
      { side: 'Long', reason: '恐慌插针接针反弹', pnlUsdt: 41.2, pnlPct: 3.8 },
      { side: 'Short', reason: '逻辑破坏(>20%)止损', pnlUsdt: -14.8, pnlPct: -1.3 },
      { side: 'Short', reason: '事件落地利好兑现反打', pnlUsdt: 38.6, pnlPct: 3.5 },
      { side: 'Long', reason: '移损保本离场', pnlUsdt: 4.2, pnlPct: 0.4 },
      { side: 'Long', reason: 'FOMO减仓追踪止盈', pnlUsdt: 34.5, pnlPct: 3.1 },
    ],
  },
  LiquiditySweepStructure: {
    label: '裸K结构 · 流动性扫损 (窄止损高盈亏比)',
    retPct: 21.6,
    maxDdPct: 3.1,
    winRatePct: 54.5,
    profitFactor: 2.68,
    sharpe: 2.48,
    totalTrades: 11,
    liquidations: 0,
    equities: [1000, 991, 1029, 1020, 1068, 1059, 1105, 1142, 1131, 1178, 1169, 1216.0],
    samplePnls: [
      { side: 'Long', reason: '扫低插针收回2.5R止盈', pnlUsdt: 64.0, pnlPct: 5.8 },
      { side: 'Short', reason: '扫高上影回落顺势空', pnlUsdt: 51.5, pnlPct: 4.7 },
      { side: 'Long', reason: '破8根结构低点窄止损', pnlUsdt: -16.2, pnlPct: -1.5 },
      { side: 'Long', reason: '放量突破回踩承接', pnlUsdt: 58.4, pnlPct: 5.2 },
      { side: 'Short', reason: '结构破坏窄止损', pnlUsdt: -14.5, pnlPct: -1.3 },
    ],
  },
};

const INTERVAL_MS_MAP: Record<string, number> = {
  '1m': 60_000,
  '5m': 300_000,
  '15m': 900_000,
  '1h': 3_600_000,
  '4h': 14_400_000,
  '1d': 86_400_000,
};

export function buildDemoBacktestReport(
  symbol: string,
  interval: string,
  preset: StrategyPreset,
  limit = 500,
  risk?: import('./types').StrategyRiskConfig,
  eventCatalyst?: import('./types').EventCatalystConfig,
  costMultiplier = 1,
  walkForward = true,
): BacktestReport {
  const now = Date.now();
  const spec = PRESET_FIXTURES[preset];
  const barCount = Math.min(1500, Math.max(80, Math.round(limit)));
  const stepMs = INTERVAL_MS_MAP[interval] ?? 900_000;
  const spanMs = Math.max(1, barCount - 1) * stepMs;

  const initialCap =
    risk && Number.isFinite(risk.initial_capital_usdt)
      ? Math.min(10_000_000, Math.max(10, risk.initial_capital_usdt))
      : 1000;
  const riskPct =
    risk && Number.isFinite(risk.risk_per_trade_pct)
      ? Math.min(5, Math.max(0.25, risk.risk_per_trade_pct))
      : 1;
  const riskScale = riskPct / 1;
  const capScale = initialCap / 1000;
  const bias = eventCatalyst?.bias ?? 'Neutral';
  const biasReturnMult =
    preset === 'EventDrivenAoying'
      ? bias === 'Bullish'
        ? 1.18
        : bias === 'Bearish'
          ? 0.82
          : 1
      : 1;
  const biasWinAdj =
    preset === 'EventDrivenAoying'
      ? bias === 'Bullish'
        ? 3.5
        : bias === 'Bearish'
          ? -3.5
          : 0
      : 0;
  const retMult = riskScale * biasReturnMult;
  const ddMult = riskScale;

  let peak = initialCap;
  const equity_curve = spec.equities.map((eq, idx) => {
    const baseDelta = eq - 1000;
    const scaledEq = Number((initialCap + baseDelta * capScale * retMult).toFixed(2));
    const safeEq = Math.max(1, scaledEq);
    peak = Math.max(peak, safeEq);
    const dd = peak > 0 ? Number((((peak - safeEq) / peak) * 100).toFixed(2)) : 0;
    const progress = spec.equities.length <= 1 ? 1 : idx / (spec.equities.length - 1);
    return {
      timestamp_ms: Math.round(now - (1 - progress) * spanMs),
      equity_usdt: safeEq,
      drawdown_pct: dd,
    };
  });

  const tradeLev =
    risk && Number.isFinite(risk.max_leverage)
      ? Math.round(Math.min(20, Math.max(1, risk.max_leverage)))
      : preset === 'CompoundRollingExp'
        ? 15
        : 5;

  const trades: SimulatedTrade[] = spec.samplePnls.map((item, idx) => {
    const openedAt = now - (spec.samplePnls.length - idx) * 7_200_000;
    const side =
      preset === 'EventDrivenAoying' && bias !== 'Neutral'
        ? bias === 'Bullish'
          ? 'Long'
          : 'Short'
        : item.side;
    const pnlUsdt = Number((item.pnlUsdt * capScale * retMult).toFixed(2));
    const pnlPct = Number((item.pnlPct * retMult).toFixed(2));
    const dirSign = side === 'Short' ? -1 : 1;
    const priceDelta = pnlUsdt >= 0 ? 680 : -320;
    return {
      id: `${preset}-${idx + 1}`,
      symbol,
      side,
      entry_price: 94800 + idx * 240,
      exit_price: 94800 + idx * 240 + dirSign * priceDelta,
      qty: Number((0.025 * capScale * riskScale).toFixed(4)),
      leverage: tradeLev,
      pnl_usdt: pnlUsdt,
      pnl_pct: pnlPct,
      fee_usdt: Number((1.45 * capScale).toFixed(2)),
      close_reason: item.reason,
      opened_at_ms: openedAt,
      closed_at_ms: openedAt + 2_700_000,
    };
  });

  const safeCostMult =
    Number.isFinite(costMultiplier) && costMultiplier >= 1
      ? Math.min(5, costMultiplier)
      : 1;
  const costDragPct = (safeCostMult - 1) * 1.4;
  const totalReturnPct = Number((spec.retPct * retMult - costDragPct).toFixed(2));
  const maxDrawdownPct = Number(
    Math.min(100, Math.max(0.1, spec.maxDdPct * ddMult + costDragPct * 0.4)).toFixed(2),
  );
  const winRatePct = Number(
    Math.min(100, Math.max(0, spec.winRatePct + biasWinAdj)).toFixed(2),
  );
  const profitFactor = Number(Math.max(0.1, spec.profitFactor * biasReturnMult / safeCostMult ** 0.25).toFixed(2));
  const sharpeRatio = Number((spec.sharpe * biasReturnMult - costDragPct * 0.15).toFixed(2));

  const isBars = Math.floor((barCount * 70) / 100);
  const oosBars = barCount - isBars;
  const wfSummary =
    walkForward && barCount >= 100
      ? {
          split_ratio_pct: 70,
          in_sample: {
            bar_count: isBars,
            initial_capital_usdt: initialCap,
            final_equity_usdt: Number((initialCap * (1 + (totalReturnPct * 0.72) / 100)).toFixed(2)),
            total_return_pct: Number((totalReturnPct * 0.72).toFixed(2)),
            max_drawdown_pct: Number((maxDrawdownPct * 0.85).toFixed(2)),
            win_rate_pct: Number(Math.min(100, winRatePct + 2.5).toFixed(1)),
            profit_factor: Number((profitFactor * 1.08).toFixed(2)),
            sharpe_ratio: Number((sharpeRatio * 1.05).toFixed(2)),
            total_trades: Math.max(1, Math.round(spec.totalTrades * 0.7)),
            liquidation_count: spec.liquidations,
          },
          out_of_sample: {
            bar_count: oosBars,
            initial_capital_usdt: initialCap,
            final_equity_usdt: Number((initialCap * (1 + (totalReturnPct * 0.28) / 100)).toFixed(2)),
            total_return_pct: Number((totalReturnPct * 0.28).toFixed(2)),
            max_drawdown_pct: maxDrawdownPct,
            win_rate_pct: Number(Math.max(0, winRatePct - 3.5).toFixed(1)),
            profit_factor: Number((profitFactor * 0.92).toFixed(2)),
            sharpe_ratio: Number((sharpeRatio * 0.88).toFixed(2)),
            total_trades: Math.max(1, Math.round(spec.totalTrades * 0.3)),
            liquidation_count: 0,
          },
          win_rate_decay_pct: -6.0,
          return_decay_pct: Number((totalReturnPct * -0.44).toFixed(2)),
          drawdown_delta_pct: Number((maxDrawdownPct * 0.15).toFixed(2)),
          profit_factor_ratio: 0.85,
          overfit_warning: preset === 'CompoundRollingExp',
        }
      : undefined;

  return {
    symbol,
    interval,
    preset,
    preset_label: spec.label,
    high_risk: preset === 'CompoundRollingExp',
    bar_count: barCount,
    initial_capital_usdt: initialCap,
    final_equity_usdt: Number((initialCap * (1 + totalReturnPct / 100)).toFixed(2)),
    total_return_pct: totalReturnPct,
    max_drawdown_pct: maxDrawdownPct,
    win_rate_pct: winRatePct,
    profit_factor: profitFactor,
    sharpe_ratio: sharpeRatio,
    total_trades: spec.totalTrades,
    liquidation_count: spec.liquidations,
    equity_curve,
    trades,
    cost_multiplier: safeCostMult,
    ...(wfSummary ? { walk_forward: wfSummary } : {}),
  };
}

export function buildDemoMemeRadarState(): import('./types').MemeRadarDashboardState {
  const now = Date.now();
  return {
    config: {
      auto_scan_enabled: false,
      auto_paper_snipe: false,
      chain: 'All',
      min_liquidity_usd: 15000,
      min_fdv_usd: 30000,
      max_fdv_usd: 15000000,
      min_score: 65,
      budget_per_snipe_usdt: 50,
      double_take_half: true,
      stop_loss_pct: 35,
      max_open_dogs: 5,
      initial_capital_usdt: 500,
    },
    portfolio: {
      initial_capital_usdt: 500,
      cash_usdt: 500,
      equity_usdt: 500,
      realized_pnl_usdt: 0,
      open_positions: [],
      closed_trades: [],
    },
    candidates: [
      {
        chain: 'solana',
        token_address: '7xKpDemoGoldenDogSolMint111111111111111111',
        pair_address: 'pair-golddog-sol',
        symbol: 'GOLDDOG',
        name: 'Golden Dog AI',
        price_usd: 0.0042,
        liquidity_usd: 128000,
        fdv_usd: 940000,
        vol_h1_usd: 460000,
        vol_h24_usd: 2150000,
        price_change_m5_pct: 14.5,
        price_change_h1_pct: 68.2,
        buys_m5: 62,
        sells_m5: 19,
        buys_h1: 580,
        sells_h1: 210,
        pair_age_hours: 1.4,
        score: 88,
        grade: '高潜金狗',
        reasons: ['池子深度适中(12.8万U)', '市值处于早期黄金区间(94万U)', '买盘动能活跃(1h量46万U · 买/卖比2.8)'],
        audit: {
          provider: 'RugCheck',
          is_honeypot: false,
          mintable: false,
          freezable: false,
          buy_tax_pct: 0,
          sell_tax_pct: 0,
          risk_flags: [],
          passed: true,
        },
        dex_url: 'https://dexscreener.com/solana/pair-golddog-sol',
        scanned_at_ms: now,
      },
      {
        chain: 'bsc',
        token_address: '0x4444DemoAlphaBscToken000000000000000044',
        pair_address: 'pair-alpha4-bsc',
        symbol: 'ALPHA4',
        name: 'Four Alpha',
        price_usd: 0.0118,
        liquidity_usd: 64000,
        fdv_usd: 420000,
        vol_h1_usd: 185000,
        vol_h24_usd: 780000,
        price_change_m5_pct: 6.4,
        price_change_h1_pct: 32.0,
        buys_m5: 28,
        sells_m5: 14,
        buys_h1: 245,
        sells_h1: 118,
        pair_age_hours: 2.8,
        score: 74,
        grade: '潜力观察',
        reasons: ['BSC 低税率过审(买0%/卖0%)', '买压占优(买/卖比2.1)'],
        audit: {
          provider: 'GoPlus',
          is_honeypot: false,
          mintable: false,
          freezable: false,
          buy_tax_pct: 0,
          sell_tax_pct: 0,
          risk_flags: [],
          passed: true,
        },
        dex_url: 'https://dexscreener.com/bsc/pair-alpha4-bsc',
        scanned_at_ms: now,
      },
      {
        chain: 'base',
        token_address: '0x9999DemoRugTrapBaseToken0000000000000099',
        pair_address: 'pair-rugtrap-base',
        symbol: 'RUGTRAP',
        name: 'Honeypot Trap',
        price_usd: 0.00085,
        liquidity_usd: 22000,
        fdv_usd: 3800000,
        vol_h1_usd: 92000,
        vol_h24_usd: 210000,
        price_change_m5_pct: 28.0,
        price_change_h1_pct: 190.0,
        buys_m5: 45,
        sells_m5: 0,
        buys_h1: 310,
        sells_h1: 2,
        pair_age_hours: 0.5,
        score: 18,
        grade: '高危禁入',
        reasons: ['貔貅/高税拦截: 不可卖出(貔貅盘); 卖出税率高达 99%'],
        audit: {
          provider: 'GoPlus',
          is_honeypot: true,
          mintable: true,
          freezable: false,
          buy_tax_pct: 5,
          sell_tax_pct: 99,
          risk_flags: ['GoPlus 检测为貔貅盘 (honeypot)', '合约可无限增发 (mintable)', '卖出税率 99.0% > 10%'],
          passed: false,
        },
        dex_url: 'https://dexscreener.com/base/pair-rugtrap-base',
        scanned_at_ms: now,
      },
    ],
    last_scan_ms: now,
    last_error: null,
  };
}
