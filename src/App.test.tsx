import { StrictMode } from 'react';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from './App';
import {
  DEMO_TRADER_SNAPSHOTS,
  buildDemoMemeRadarState,
  buildDemoStrategyState,
} from './bridge/demoFixtures';
import type {
  BcmBridge,
  DerivativesOverview,
  TraderFullSnapshot,
  TraderPositionsDelta,
} from './bridge/types';
import { SquareView } from './features/square/SquareView';
import { AlertOverlayApp } from './windows/alert-overlay/AlertOverlayApp';

function createMockBridge(overrides: Partial<BcmBridge> = {}): BcmBridge {
  let memeState = buildDemoMemeRadarState();
  let tickerListener: ((ticks: Awaited<ReturnType<BcmBridge['getInitialTicks']>>) => void) | null = null;
  let alertListener: ((ev: {
    id: string;
    category: 'TraderAction' | 'MarketAnomaly' | 'SquarePost' | 'SystemTest';
    severity: 'Info' | 'Important' | 'CriticalPhone';
    cooldown_key: string;
    title: string;
    summary: string;
    symbol: string | null;
    timestamp_ms: number;
  }) => void) | null = null;

  return {
    getSettings: vi.fn().mockResolvedValue({
      theme: 'Dark',
      proxy_mode: { kind: 'direct_first_auto' },
      phone_cooldown_secs: 300,
      tts_enabled: true,
      popup_enabled: false,
      feishu_enabled: false,
      wechat_pushplus_enabled: true,
      wxpusher_enabled: false,
      voice_phone_provider: 'PushPlusVoice',
      voice_phone_enabled: true,
      personal_readonly_api_enabled: false,
    }),
    saveSettings: vi.fn().mockResolvedValue(undefined),
    saveSecret: vi.fn().mockResolvedValue(undefined),
    getSecretStatus: vi.fn().mockResolvedValue({
      has_feishu_webhook: false,
      has_pushplus_token: true,
      has_wxpusher_app_token: false,
      has_wxpusher_uid: false,
      has_miaotixing_id: false,
      has_coinglass_api_key: false,
      has_binance_readonly_api_key: false,
      has_binance_readonly_api_secret: false,
      has_binance_testnet_api_key: false,
      has_binance_testnet_api_secret: false,
      has_ai_filter_api_key: false,
      feishu_webhook_masked: '<empty>',
      pushplus_token_masked: 'pp_l****9999',
      wxpusher_app_token_masked: '<empty>',
      wxpusher_uid_masked: '<empty>',
      miaotixing_id_masked: '<empty>',
      coinglass_api_key_masked: '<empty>',
      binance_readonly_api_key_masked: '<empty>',
      binance_readonly_api_secret_masked: '<empty>',
      binance_testnet_api_key_masked: '<empty>',
      binance_testnet_api_secret_masked: '<empty>',
      ai_filter_api_key_masked: '<empty>',
      secret_storage_backend: 'Windows DPAPI (CryptProtectData)',
    }),
    testChannel: vi.fn().mockResolvedValue({
      ok: true,
      message: '语音电话拨号请求已送达运营商通道',
    }),
    probeEndpoints: vi.fn().mockResolvedValue([
      {
        base_url: 'https://fapi.binance.com',
        latency_ms: 14,
        healthy: true,
        via_proxy: false,
        last_error: null,
      },
      {
        base_url: 'https://www.binance.com',
        latency_ms: 29,
        healthy: true,
        via_proxy: false,
        last_error: null,
      },
    ]),
    getEndpointHealth: vi.fn().mockResolvedValue([
      {
        base_url: 'https://fapi.binance.com',
        latency_ms: 14,
        healthy: true,
        via_proxy: false,
        last_error: null,
      },
    ]),
    listAlerts: vi.fn().mockResolvedValue([]),
    triggerDemoAlert: vi.fn().mockResolvedValue({
      delivered: ['VoicePhonePushPlus'],
      skipped_cooldown: [],
      errors: [],
    }),
    dismissOverlay: vi.fn().mockResolvedValue(undefined),
    getInitialTicks: vi.fn().mockResolvedValue([
      {
        symbol: 'BTCUSDT',
        last_price: 96420.5,
        open_price: 93000.0,
        high_price: 96880.0,
        low_price: 93150.0,
        quote_volume: 1_950_000_000,
        event_time_ms: 1_700_000_000_000,
      },
      {
        symbol: 'ETHUSDT',
        last_price: 3620.25,
        open_price: 3500.0,
        high_price: 3660.0,
        low_price: 3480.0,
        quote_volume: 890_000_000,
        event_time_ms: 1_700_000_000_000,
      },
    ]),
    onTickerBatch: vi.fn().mockImplementation((cb) => {
      tickerListener = cb;
      void tickerListener;
      return Promise.resolve(() => {});
    }),
    onAlertEvent: vi.fn().mockImplementation((cb) => {
      alertListener = cb;
      void alertListener;
      return Promise.resolve(() => {});
    }),
    onAlertToastSilentUpdate: vi.fn().mockResolvedValue(() => {}),
    queryCopyLobby: vi.fn().mockResolvedValue({
      total: 9120,
      items: [
        {
          portfolio_id: '5108371059752839168',
          nickname: '鎏渊',
          avatar_url: null,
          current_copy_count: 600,
          max_copy_count: 600,
          roi: 105.44,
          pnl: 1083097.48,
          aum: 2452784.07,
          mdd: 20.21,
          win_rate: 78.18,
          sharp_ratio: 2.43,
          tags: ['Top Performer', 'TradFi'],
          sparkline: [
            { timestamp_ms: 1, value: -13.6 },
            { timestamp_ms: 2, value: 42.5 },
            { timestamp_ms: 3, value: 105.44 },
          ],
        },
      ],
    }),
    getCachedCopyLobby: vi.fn().mockResolvedValue(null),
    getTraderSnapshot: vi.fn().mockResolvedValue({
      portfolio_id: '5108371059752839168',
      nickname: '鎏渊',
      avatar_url: null,
      status: 'Active',
      position_show: false,
      time_range: '30D',
      current_copy_count: 600,
      max_copy_count: 600,
      total_copy_count: 2718,
      close_lead_count: 6,
      aum_usdt: 2452784.07,
      copy_aum_usdt: 1304246.05,
      margin_balance_usdt: 1148538.02,
      copier_pnl_usdt: 1142109.01,
      profit_sharing_rate: 15.0,
      min_copy_usdt: 200.0,
      roi_30d: 105.44,
      pnl_30d: 1083097.48,
      mdd_30d: 20.21,
      win_rate_30d: 78.18,
      sharp_ratio: 2.43,
      win_orders: 9,
      total_orders: 11,
      tags: ['Top Performer', 'TradFi'],
      roi_curve: [
        { timestamp_ms: 1, value: -12.0 },
        { timestamp_ms: 2, value: 105.44 },
      ],
      coin_preferences: [
        { asset: 'BTC', ratio_pct: 60.0 },
        { asset: 'ETH', ratio_pct: 40.0 },
      ],
      leverage_summary: {
        static_wallet_usdt: 1111851.02,
        dynamic_equity_usdt: 1148538.02,
        total_notional_usdt: 5444887.0,
        total_unrealized_pnl_usdt: 36687.0,
        nominal_leverage: 4.9,
        effective_leverage: 4.74,
      },
      positions: [
        {
          symbol: 'BTCUSDT',
          side: 'Long',
          qty: 14.0,
          entry_price: 93800.0,
          mark_price: 96420.5,
          unrealized_pnl: 36687.0,
          roe_pct: 139.6,
          leverage: 50,
          leverage_inferred: true,
          is_hidden_penetrated: true,
        },
      ],
      timeline: [
        {
          id: 'tl-1',
          symbol: 'BTCUSDT',
          side: 'Long',
          action: 'ReduceTakeProfit',
          start_time_ms: 1796425000000,
          end_time_ms: 1796425100000,
          fill_count: 4,
          total_qty: 6.0,
          avg_price: 96350.0,
          realized_pnl: 15300.0,
          qty_before: 20.0,
          qty_after: 14.0,
          avg_cost_after: 93800.0,
        },
      ],
      recent_orders: [],
      position_history: [],
      fetched_at_ms: 1796425200000,
    }),
    getCachedTraderSnapshots: vi.fn().mockResolvedValue([]),
    listWatchedTraders: vi.fn().mockResolvedValue([]),
    upsertWatchedTrader: vi.fn().mockImplementation(async (rec) => [rec]),
    removeWatchedTrader: vi.fn().mockResolvedValue([]),
    onTraderSnapshotUpdated: vi.fn().mockResolvedValue(() => {}),
    getDerivativesOverview: vi.fn().mockResolvedValue({
      symbol: 'BTCUSDT',
      period: '5m',
      mark_price: 96420.5,
      index_price: 96410.0,
      funding_rate_pct: -0.0185,
      funding_interval_hours: 8,
      annualized_pct: -20.2575,
      next_funding_time_ms: 1796457600000,
      current_oi_usdt: 5120000000,
      oi_change_5m_pct: 3.42,
      oi_change_1h_pct: 6.15,
      top_trader_long_pct: 68.17,
      top_trader_short_pct: 31.83,
      top_trader_ls_ratio: 2.14,
      taker_buy_pct: 56.0,
      taker_sell_pct: 44.0,
      taker_bs_ratio: 1.27,
      liq_long_1h_usdt: 1420000,
      liq_short_1h_usdt: 3850000,
      oi_series: [
        { timestamp_ms: 1796453100000, open_interest_qty: 51000, open_interest_usdt: 4950000000, change_pct: 0.0 },
        { timestamp_ms: 1796453400000, open_interest_qty: 53100, open_interest_usdt: 5120000000, change_pct: 3.42 },
      ],
      top_ls_series: [
        { timestamp_ms: 1796453400000, long_account_pct: 68.17, short_account_pct: 31.83, long_short_ratio: 2.14 },
      ],
      taker_vol_series: [
        { timestamp_ms: 1796453400000, buy_vol: 495.7, sell_vol: 389.5, buy_sell_ratio: 1.27 },
      ],
      liquidation_bands: [
        {
          leverage_tier: 50,
          is_short_liquidation: true,
          band_low: 97800,
          band_high: 98120,
          center_price: 97960,
          intensity_usdt: 168000000,
          intensity_pct: 100,
          label: '50x 空单强平磁吸带',
        },
        {
          leverage_tier: 50,
          is_short_liquidation: false,
          band_low: 94750,
          band_high: 95050,
          center_price: 94900,
          intensity_usdt: 215000000,
          intensity_pct: 92,
          label: '50x 多单强平磁吸带',
        },
      ],
      funding_top_positive: [
        { symbol: 'AGTUSDT', mark_price: 0.023, index_price: 0.0229, funding_rate_pct: 0.158, annualized_pct: 173.0, funding_interval_hours: 8, next_funding_time_ms: 1796457600000 },
      ],
      funding_top_negative: [
        { symbol: 'COMPUSDT', mark_price: 12.3, index_price: 12.28, funding_rate_pct: -0.142, annualized_pct: -155.5, funding_interval_hours: 8, next_funding_time_ms: 1796457600000 },
      ],
      recent_liquidations: [
        { symbol: 'BTCUSDT', side: 'BUY', price: 96450, qty: 2.5, notional_usdt: 241125, timestamp_ms: 1796453450000 },
      ],
      coinglass_api_enhanced: false,
      fetched_at_ms: 1796453500000,
    }),
    listElfAnomalies: vi.fn().mockResolvedValue([
      {
        id: 'elf-init-1',
        kind: 'RapidPump',
        symbol: 'BTCUSDT',
        is_bullish: true,
        headline: '[短线精灵] BTCUSDT 1m 急速拉升 +2.68%',
        detail: '最新价 96420.5000 · 短时买盘动能激增',
        price: 96420.5,
        delta_pct: 2.68,
        notional_usdt: null,
        phone_triggered: true,
        timestamp_ms: 1796453480000,
      },
    ]),
    getAnomalyRuleConfig: vi.fn().mockResolvedValue({
      rapid_move_1m_pct: 2.2,
      rapid_move_5m_pct: 4.0,
      volume_surge_mult: 3.5,
      whale_trade_usdt: 500000,
      single_liq_usdt: 100000,
      cascade_liq_60s_usdt: 500000,
      extreme_funding_pct: 0.1,
      oi_surge_5m_pct: 3.0,
      symbol_cooldown_secs: 300,
      phone_on_rapid_move: true,
      phone_on_liquidation_cascade: true,
      phone_on_oi_funding: false,
    }),
    saveAnomalyRuleConfig: vi.fn().mockImplementation(async (cfg) => cfg),
    listPriceAlertRules: vi.fn().mockResolvedValue([]),
    upsertPriceAlertRule: vi.fn().mockImplementation(async (r) => [r]),
    deletePriceAlertRule: vi.fn().mockResolvedValue([]),
    onElfAnomalyEvent: vi.fn().mockResolvedValue(() => {}),
    onLiquidationTick: vi.fn().mockResolvedValue(() => {}),
    onDerivativesOverviewUpdated: vi.fn().mockResolvedValue(() => {}),
    getFuturesMarketSnapshot: vi.fn().mockImplementation(async (symbol: string, interval: string) => {
      const isEth = symbol === 'ETHUSDT';
      const base = isEth ? 3620.25 : 96420.5;
      return {
        symbol,
        interval,
        spec: {
          symbol,
          base_asset: isEth ? 'ETH' : 'BTC',
          quote_asset: 'USDT',
          tick_size: isEth ? 0.01 : 0.1,
          step_size: 0.001,
          min_qty: 0.001,
          min_notional: isEth ? 20 : 100,
          price_precision: isEth ? 2 : 1,
          quantity_precision: 3,
        },
        klines: [
          {
            open_time_ms: 1796450000000,
            open: base * 0.99,
            high: base * 1.005,
            low: base * 0.985,
            close: base * 0.998,
            volume: 1420,
            close_time_ms: 1796450899999,
            quote_volume: 1420 * base,
            is_closed: true,
          },
          {
            open_time_ms: 1796450900000,
            open: base * 0.998,
            high: base * 1.006,
            low: base * 0.994,
            close: base,
            volume: 1850,
            close_time_ms: 1796451799999,
            quote_volume: 1850 * base,
            is_closed: false,
          },
        ],
        depth: {
          symbol,
          asks: [
            { price: base + 1.0, qty: 2.345, total: 2.345 },
            { price: base + 2.0, qty: 4.1, total: 6.445 },
          ],
          bids: [
            { price: base - 1.0, qty: 3.12, total: 3.12 },
            { price: base - 2.0, qty: 5.5, total: 8.62 },
          ],
          updated_at_ms: 1796451800000,
        },
        recent_trades: [
          {
            id: 9001,
            symbol,
            price: base,
            qty: 0.875,
            is_buyer_maker: false,
            timestamp_ms: 1796451800000,
          },
        ],
        fetched_at_ms: 1796451800000,
      };
    }),
    subscribeFuturesMarket: vi.fn().mockResolvedValue(undefined),
    onFuturesKlineUpdate: vi.fn().mockResolvedValue(() => {}),
    onFuturesDepthUpdate: vi.fn().mockResolvedValue(() => {}),
    onFuturesTradeTick: vi.fn().mockResolvedValue(() => {}),
    onFuturesMarkPriceUpdate: vi.fn().mockResolvedValue(() => {}),
    querySquareFeed: vi.fn().mockResolvedValue({
      posts: [
        {
          id: '394922678479415',
          card_type: 'BUZZ_SHORT',
          is_long_article: false,
          title: null,
          body: '公开发文让你 93800 接多 $SOL，目标直指上方空单强平磁吸带！',
          author_id: 'UID_CHIEF_1',
          username: 'ChiefTrader',
          author_name: '首席操盘手',
          author_avatar: null,
          author_verified: true,
          author_verification_type: 2,
          published_at_sec: 1796539000,
          images: ['https://public.bnbstatic.com/chart-1.png'],
          coin_tags: [
            {
              code: 'SOL',
              futures_symbol: 'SOLUSDT',
              price: '215.40',
              price_change_pct: 5.18,
              logo_url: null,
            },
          ],
          hashtags: [],
          futures_share: {
            symbol: 'SOLUSDT',
            position_side: 'LONG',
            leverage: 20,
            entry_price: '204.80',
            mark_price: '215.40',
            pnl: '18420.00',
            return_rate_pct: 103.5,
          },
          quote_post: null,
          like_count: 111,
          comment_count: 27,
          quote_count: 8,
          share_count: 5,
          view_count: 15300,
          web_link: 'https://www.binance.com/zh-CN/square/post/394922678479415',
        },
      ],
      has_more: false,
      fetched_at_ms: 1796539010000,
    }),
    getSquareComments: vi.fn().mockResolvedValue({
      post_id: '394922678479415',
      comments: [
        {
          comment_id: '543668961',
          post_id: '394922678479415',
          square_uid: 'U1',
          nickname: 'Rebirth_',
          username: 'rebirth',
          avatar_url: null,
          verified_type: 0,
          comment: '直播计算 93800 接多是真的稳，已经设好电话提醒！',
          like_count: 12,
          reply_count: 1,
          is_author: false,
          is_pinned: true,
          is_ai_reply: false,
          comment_time_label: '15分钟前',
          comment_timestamp_ms: 1796532927000,
          parent_comment_id: null,
          parent_display_name: null,
        },
      ],
      has_more: false,
      page_index: 1,
    }),
    listWatchedSquareCreators: vi.fn().mockResolvedValue([]),
    upsertWatchedSquareCreator: vi.fn().mockImplementation(async (rec) => [rec]),
    removeWatchedSquareCreator: vi.fn().mockResolvedValue([]),
    listSquareBookmarks: vi.fn().mockResolvedValue([]),
    toggleSquareBookmark: vi.fn().mockImplementation(async (post) => [post]),
    listCachedSquarePosts: vi.fn().mockResolvedValue([]),
    onSquareNewPost: vi.fn().mockResolvedValue(() => {}),
    getPersonalAccountSnapshot: vi.fn().mockResolvedValue({
      wallet_balance_usdt: 10000,
      margin_balance_usdt: 10250,
      available_balance_usdt: 8200,
      unrealized_pnl_usdt: 250,
      total_notional_usdt: 15000,
      effective_leverage: 1.46,
      positions: [
        {
          symbol: 'BTCUSDT',
          side: 'Long',
          qty: 0.15,
          entry_price: 94200,
          mark_price: 96420.5,
          notional_usdt: 14463.08,
          unrealized_pnl: 333.08,
          leverage: 20,
          liquidation_price: 88000,
          isolated: false,
        },
      ],
      fetched_at_ms: 1796539100000,
    }),
    comparePersonalWithTrader: vi.fn().mockResolvedValue({
      trader_portfolio_id: '5108371059752839168',
      trader_nickname: '鎏渊',
      copy_ratio: 0.5,
      personal_margin_balance_usdt: 10250,
      trader_margin_balance_usdt: 1148538.02,
      personal_effective_leverage: 1.46,
      trader_effective_leverage: 4.74,
      matched_count: 1,
      warning_count: 1,
      rows: [
        {
          symbol: 'ETHUSDT',
          side: 'Short',
          status: 'DirectionConflict',
          trader_qty: 0,
          trader_notional_usdt: 0,
          trader_weight_pct: 0,
          trader_entry_price: null,
          personal_qty: 1.5,
          personal_notional_usdt: 5430,
          personal_weight_pct: 52.9,
          personal_entry_price: 3620,
          weight_diff_pct: 52.9,
          entry_slippage_pct: null,
          summary: '与带单员当前方向相反，请立即核对是否漏平或手动逆向开单',
        },
        {
          symbol: 'BTCUSDT',
          side: 'Long',
          status: 'Matched',
          trader_qty: 14.0,
          trader_notional_usdt: 1349887,
          trader_weight_pct: 117.5,
          trader_entry_price: 93800,
          personal_qty: 0.15,
          personal_notional_usdt: 14463.08,
          personal_weight_pct: 141.1,
          personal_entry_price: 94200,
          weight_diff_pct: 2.1,
          entry_slippage_pct: 0.43,
          summary: '仓位占比与带单员等比目标基本对齐',
        },
      ],
      computed_at_ms: 1796539101000,
    }),
    checkAppUpdate: vi.fn().mockResolvedValue({
      supported: true,
      update_available: false,
      current_version: '0.4.5',
      latest_version: null,
      release_notes: null,
      published_at: null,
      release_url: 'https://github.com/Aw999Lab/bcm-terminal/releases/latest',
    }),
    installAppUpdate: vi.fn().mockResolvedValue(false),
    onAppUpdateProgress: vi.fn().mockResolvedValue(() => {}),
    getRuntimeProfile: vi.fn().mockResolvedValue({ profile: null, sandbox: false, has_alert_overlay: false, app_version: '0.5.4', db_degraded: false }),
    getStrategyState: vi.fn().mockResolvedValue({
      config: {
        auto_enabled: false,
        mode: 'Paper',
        preset: 'RegimeAdaptive',
        symbols: ['BTCUSDT', 'ETHUSDT', 'MUUSDT', 'SNDKUSDT', 'CLUSDT'],
        interval: '15m',
        risk: {
          risk_per_trade_pct: 1.0,
          max_leverage: 5,
          daily_max_drawdown_pct: 3.0,
          max_open_positions: 2,
          initial_capital_usdt: 1000,
        },
        ai_filter: {
          enabled: false,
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
        available_margin_usdt: 1000,
        equity_usdt: 1000,
        daily_anchor_equity_usdt: 1000,
        last_day_bucket: 0,
        circuit_breaker_reason: null,
        kill_switch_triggered: false,
        open_positions: [],
        closed_trades: [],
        last_regime: 'Ranging',
      },
      logs: [],
    }),
    saveStrategyConfig: vi.fn().mockImplementation(async (config) => ({
      config,
      portfolio: {
        initial_capital_usdt: config.risk.initial_capital_usdt,
        available_margin_usdt: config.risk.initial_capital_usdt,
        equity_usdt: config.risk.initial_capital_usdt,
        daily_anchor_equity_usdt: config.risk.initial_capital_usdt,
        last_day_bucket: 0,
        circuit_breaker_reason: null,
        kill_switch_triggered: false,
        open_positions: [],
        closed_trades: [],
        last_regime: 'Trending',
      },
      logs: [{ timestamp_ms: 1796540000000, level: 'INFO', symbol: 'SYSTEM', message: '策略配置已更新' }],
    })),
    runStrategyBacktest: vi.fn().mockResolvedValue({
      symbol: 'BTCUSDT',
      interval: '15m',
      preset: 'RegimeAdaptive',
      preset_label: 'AI 市场状态自适应 (推荐)',
      high_risk: false,
      bar_count: 240,
      initial_capital_usdt: 1000,
      final_equity_usdt: 1125,
      total_return_pct: 12.5,
      max_drawdown_pct: 3.8,
      win_rate_pct: 58.0,
      profit_factor: 2.2,
      sharpe_ratio: 2.1,
      total_trades: 12,
      liquidation_count: 0,
      equity_curve: [
        { timestamp_ms: 1, equity_usdt: 1000, drawdown_pct: 0 },
        { timestamp_ms: 2, equity_usdt: 1125, drawdown_pct: 1.5 },
      ],
      trades: [],
    }),
    compareStrategyPresets: vi.fn().mockResolvedValue([
      {
        symbol: 'BTCUSDT',
        interval: '15m',
        preset: 'RegimeAdaptive',
        preset_label: 'AI 市场状态自适应 (推荐)',
        high_risk: false,
        bar_count: 240,
        initial_capital_usdt: 1000,
        final_equity_usdt: 1148,
        total_return_pct: 14.8,
        max_drawdown_pct: 4.1,
        win_rate_pct: 56.2,
        profit_factor: 2.15,
        sharpe_ratio: 2.04,
        total_trades: 16,
        liquidation_count: 0,
        equity_curve: [{ timestamp_ms: 1, equity_usdt: 1000, drawdown_pct: 0 }, { timestamp_ms: 2, equity_usdt: 1148, drawdown_pct: 1.0 }],
        trades: [],
      },
      {
        symbol: 'BTCUSDT',
        interval: '15m',
        preset: 'TrendBreakout',
        preset_label: '趋势突破跟踪 (低回撤)',
        high_risk: false,
        bar_count: 240,
        initial_capital_usdt: 1000,
        final_equity_usdt: 1112,
        total_return_pct: 11.2,
        max_drawdown_pct: 3.5,
        win_rate_pct: 45.0,
        profit_factor: 2.4,
        sharpe_ratio: 1.9,
        total_trades: 10,
        liquidation_count: 0,
        equity_curve: [{ timestamp_ms: 1, equity_usdt: 1000, drawdown_pct: 0 }],
        trades: [],
      },
      {
        symbol: 'BTCUSDT',
        interval: '15m',
        preset: 'MeanReversion',
        preset_label: '均值回归反打 (高胜率)',
        high_risk: false,
        bar_count: 240,
        initial_capital_usdt: 1000,
        final_equity_usdt: 1086,
        total_return_pct: 8.6,
        max_drawdown_pct: 3.1,
        win_rate_pct: 66.7,
        profit_factor: 1.85,
        sharpe_ratio: 1.65,
        total_trades: 18,
        liquidation_count: 0,
        equity_curve: [{ timestamp_ms: 1, equity_usdt: 1000, drawdown_pct: 0 }],
        trades: [],
      },
      {
        symbol: 'BTCUSDT',
        interval: '15m',
        preset: 'CompoundRollingExp',
        preset_label: '小资金浮盈滚仓实验 (高风险)',
        high_risk: true,
        bar_count: 240,
        initial_capital_usdt: 1000,
        final_equity_usdt: 616,
        total_return_pct: -38.4,
        max_drawdown_pct: 49.5,
        win_rate_pct: 28.0,
        profit_factor: 0.62,
        sharpe_ratio: -0.9,
        total_trades: 14,
        liquidation_count: 1,
        equity_curve: [{ timestamp_ms: 1, equity_usdt: 1000, drawdown_pct: 0 }],
        trades: [],
      },
      {
        symbol: 'BTCUSDT',
        interval: '15m',
        preset: 'EventDrivenAoying',
        preset_label: '事件驱动 · 熬鹰预期差 (催化剂+极端情绪)',
        high_risk: false,
        bar_count: 240,
        initial_capital_usdt: 1000,
        final_equity_usdt: 1184,
        total_return_pct: 18.4,
        max_drawdown_pct: 3.6,
        win_rate_pct: 62.5,
        profit_factor: 2.42,
        sharpe_ratio: 2.31,
        total_trades: 16,
        liquidation_count: 0,
        equity_curve: [{ timestamp_ms: 1, equity_usdt: 1000, drawdown_pct: 0 }, { timestamp_ms: 2, equity_usdt: 1184, drawdown_pct: 0.5 }],
        trades: [],
      },
    ]),
    resetPaperPortfolio: vi.fn().mockImplementation(async (cap) => ({
      config: {
        auto_enabled: false,
        mode: 'Paper',
        preset: 'RegimeAdaptive',
        symbols: ['BTCUSDT'],
        interval: '15m',
        risk: {
          risk_per_trade_pct: 1.0,
          max_leverage: 5,
          daily_max_drawdown_pct: 3.0,
          max_open_positions: 2,
          initial_capital_usdt: cap,
        },
        ai_filter: {
          enabled: false,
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
        initial_capital_usdt: cap,
        available_margin_usdt: cap,
        equity_usdt: cap,
        daily_anchor_equity_usdt: cap,
        last_day_bucket: 0,
        circuit_breaker_reason: null,
        kill_switch_triggered: false,
        open_positions: [],
        closed_trades: [],
        last_regime: 'Ranging',
      },
      logs: [],
    })),
    triggerStrategyKillSwitch: vi.fn().mockResolvedValue({
      config: {
        auto_enabled: false,
        mode: 'Paper',
        preset: 'RegimeAdaptive',
        symbols: ['BTCUSDT'],
        interval: '15m',
        risk: {
          risk_per_trade_pct: 1.0,
          max_leverage: 5,
          daily_max_drawdown_pct: 3.0,
          max_open_positions: 2,
          initial_capital_usdt: 1000,
        },
        ai_filter: {
          enabled: false,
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
        available_margin_usdt: 1000,
        equity_usdt: 1000,
        daily_anchor_equity_usdt: 1000,
        last_day_bucket: 0,
        circuit_breaker_reason: null,
        kill_switch_triggered: true,
        open_positions: [],
        closed_trades: [],
        last_regime: 'Ranging',
      },
      logs: [{ timestamp_ms: 1796540001000, level: 'WARN', symbol: 'SYSTEM', message: '触发紧急 Kill Switch' }],
    }),
    testTestnetConnection: vi.fn().mockResolvedValue({
      ok: true,
      message: 'Binance Futures Testnet 连通正常，可用测试保证金 4800.00 USDT',
    }),
    onStrategyStateUpdated: vi.fn().mockResolvedValue(() => {}),
    getMemeRadarState: vi.fn().mockImplementation(async () => structuredClone(memeState)),
    saveMemeSniperConfig: vi.fn().mockImplementation(async (config) => {
      memeState = { ...memeState, config: structuredClone(config) };
      return structuredClone(memeState);
    }),
    scanGoldenDogsNow: vi.fn().mockImplementation(async () => {
      memeState = { ...memeState, last_scan_ms: 1796540005000, last_error: null };
      return structuredClone(memeState);
    }),
    paperSnipeGoldenDog: vi.fn().mockImplementation(async (tokenAddress: string, _chain?: string) => {
      const cand = memeState.candidates.find(
        (c) => c.token_address.toLowerCase() === tokenAddress.toLowerCase(),
      );
      if (!cand) throw new Error('未找到代币');
      if (!cand.audit.passed) throw new Error('未通过安全审计');
      const spend = memeState.config.budget_per_snipe_usdt;
      const pos = {
        id: `meme-mock-${cand.symbol}`,
        chain: cand.chain,
        token_address: cand.token_address,
        symbol: cand.symbol,
        name: cand.name,
        entry_price_usd: cand.price_usd * 1.015,
        current_price_usd: cand.price_usd,
        qty: spend / (cand.price_usd * 1.015),
        cost_usdt: spend + 0.25,
        realized_usdt: 0,
        doubled_principal_out: false,
      quad_take_profit_done: false,
      peak_price_usd: 0,
        stop_loss_price_usd: cand.price_usd * 0.65,
        buy_tax_pct: cand.audit.buy_tax_pct ?? 0,
        sell_tax_pct: cand.audit.sell_tax_pct ?? 0,
        unrealized_pnl_usdt: -0.99,
        unrealized_pnl_pct: -1.97,
        dex_url: cand.dex_url,
        opened_at_ms: 1796540006000,
      };
      memeState = {
        ...memeState,
        last_error: null,
        portfolio: {
          ...memeState.portfolio,
          cash_usdt: memeState.portfolio.cash_usdt - pos.cost_usdt,
          open_positions: [...memeState.portfolio.open_positions, pos],
        },
      };
      return structuredClone(memeState);
    }),
    closePaperMemePosition: vi.fn().mockImplementation(async (positionId: string) => {
      const pos = memeState.portfolio.open_positions.find((p) => p.id === positionId);
      if (!pos) throw new Error('未找到持仓');
      const proceeds = pos.qty * pos.current_price_usd * 0.985 - 0.25;
      const pnl = proceeds - pos.cost_usdt;
      memeState = {
        ...memeState,
        portfolio: {
          ...memeState.portfolio,
          cash_usdt: memeState.portfolio.cash_usdt + proceeds,
          realized_pnl_usdt: memeState.portfolio.realized_pnl_usdt + pnl,
          open_positions: memeState.portfolio.open_positions.filter((p) => p.id !== positionId),
          closed_trades: [
            {
              id: pos.id,
              chain: pos.chain,
              symbol: pos.symbol,
              entry_price_usd: pos.entry_price_usd,
              exit_price_usd: pos.current_price_usd,
              cost_usdt: pos.cost_usdt,
              pnl_usdt: pnl,
              pnl_pct: (pnl / pos.cost_usdt) * 100,
              close_reason: '手动模拟卖出',
              opened_at_ms: pos.opened_at_ms,
              closed_at_ms: 1796540007000,
            },
            ...memeState.portfolio.closed_trades,
          ],
        },
      };
      return structuredClone(memeState);
    }),
    resetPaperMemePortfolio: vi.fn().mockImplementation(async (cap: number) => {
      memeState = {
        ...memeState,
        config: { ...memeState.config, initial_capital_usdt: cap },
        portfolio: {
          initial_capital_usdt: cap,
          cash_usdt: cap,
          equity_usdt: cap,
          realized_pnl_usdt: 0,
          open_positions: [],
          closed_trades: [],
        },
      };
      return structuredClone(memeState);
    }),
    onMemeRadarUpdated: vi.fn().mockResolvedValue(() => {}),
    openExternalUrl: vi.fn().mockResolvedValue(undefined),
    ...overrides,
  };
}

describe('1:1 Binance M1 Shell & Notification/Network Center', () => {
  beforeEach(() => {
    window.localStorage?.removeItem('bcm_futures_copy_sizer_v1');
  });

  it('renders 1:1 Binance navigation tabs, live BTCUSDT ticker tape, and sticky connection status', async () => {
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    expect(screen.getByRole('button', { name: '合约' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '跟单交易' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '数据与异动' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '广场' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '学院' })).toBeInTheDocument();

    await waitFor(() => {
      expect(screen.getAllByText(/96,420\.5/).length).toBeGreaterThan(0);
    });
    expect(screen.getByText(/系统连接稳定/)).toBeInTheDocument();
  });

  it('opens Notification & Network drawer, saves PushPlus token, and dials test voice phone call', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    await user.click(await screen.findByRole('button', { name: /系统设置.*网络/ }));

    const tokenInput = await screen.findByPlaceholderText(/输入 PushPlus Token/);
    await user.clear(tokenInput);
    await user.type(tokenInput, 'pp_live_secret_token_2026');
    await user.click(screen.getByRole('button', { name: '保存 PushPlus 密钥' }));

    expect(bridge.saveSecret).toHaveBeenCalledWith('pushplus_token', 'pp_live_secret_token_2026');

    await user.click(screen.getByRole('button', { name: '拨打测试电话' }));
    expect(bridge.testChannel).toHaveBeenCalledWith('VoicePhonePushPlus');
    expect(await screen.findByText(/语音电话拨号请求已送达运营商通道/)).toBeInTheDocument();
  });

  it('runs network latency diagnostics and renders each Binance endpoint latency in ms', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    await user.click(await screen.findByRole('button', { name: /系统设置.*网络/ }));
    await user.click(await screen.findByRole('tab', { name: '免梯网络' }));
    expect(screen.queryByRole('button', { name: '网络测速诊断' })).not.toBeInTheDocument();
    await user.click(await screen.findByRole('button', { name: '立即测速' }));

    expect(bridge.probeEndpoints).toHaveBeenCalled();
    expect(await screen.findByText('https://fapi.binance.com')).toBeInTheDocument();
    expect(screen.getByText('14 ms')).toBeInTheDocument();
    expect(screen.getByText('29 ms')).toBeInTheDocument();
  });

  it('toggles dark/light theme attribute and persists via saveSettings', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    document.documentElement.setAttribute('data-theme', 'dark');
    render(<App bridge={bridge} />);

    const themeBtn = await screen.findByRole('button', { name: /切换主题/ });
    await waitFor(() => {
      expect(screen.getAllByText(/96,420\.5/).length).toBeGreaterThan(0);
    });
    expect(within(themeBtn).getByTestId('theme-icon-moon')).toBeInTheDocument();
    await user.click(themeBtn);

    await waitFor(() => {
      expect(document.documentElement.getAttribute('data-theme')).toBe('light');
    });
    expect(within(themeBtn).getByTestId('theme-icon-sun')).toBeInTheDocument();
    expect(bridge.saveSettings).toHaveBeenCalledWith(
      expect.objectContaining({ theme: 'Light' }),
    );
  });

  it('switches to 6-tab Binance Mobile bottom bar on < 768px Android viewport', async () => {
    const user = userEvent.setup();
    const origMatchMedia = window.matchMedia;
    window.matchMedia = vi.fn().mockImplementation((query: string) => ({
      matches: query === '(max-width: 767px)',
      media: query,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }));

    try {
      const bridge = createMockBridge();
      render(<App bridge={bridge} />);
      const nav = await screen.findByRole('navigation', { name: '手机端底部导航' });
      expect(within(nav).getByRole('button', { name: '数据与异动' })).toBeInTheDocument();
      expect(within(nav).getByRole('button', { name: '跟单交易' })).toBeInTheDocument();
      expect(within(nav).getByRole('button', { name: '合约' })).toBeInTheDocument();
      const strategyTab = within(nav).getByRole('button', { name: 'AI 策略' });
      expect(strategyTab).toBeInTheDocument();
      expect(within(nav).getByRole('button', { name: '广场' })).toBeInTheDocument();
      expect(within(nav).getByRole('button', { name: '学院' })).toBeInTheDocument();

      await user.click(strategyTab);
      await waitFor(() => {
        expect(document.body.getAttribute('data-section')).toBe('strategy');
      });
    } finally {
      window.matchMedia = origMatchMedia;
    }
  }, 15000);

  it('shows truthful connecting/offline state without fake 96,420.5 prices when ticks are empty and endpoints fail', async () => {
    const bridge = createMockBridge({
      getInitialTicks: vi.fn().mockResolvedValue([]),
      getDerivativesOverview: vi.fn().mockRejectedValue(new Error('offline')),
      getFuturesMarketSnapshot: vi.fn().mockRejectedValue(new Error('offline')),
      getEndpointHealth: vi.fn().mockResolvedValue([
        {
          base_url: 'https://fapi.binance.com',
          latency_ms: null,
          healthy: false,
          via_proxy: false,
          last_error: 'timeout',
        },
      ]),
    } as Partial<BcmBridge>);

    render(<App bridge={bridge} />);

    await waitFor(() => {
      expect(screen.getByText(/网络连接异常/)).toBeInTheDocument();
    });
    expect(screen.queryByText(/96,420\.5/)).not.toBeInTheDocument();
  });

  it('short-circuits main terminal queries when mounted inside #alert-overlay window', async () => {
    const prevHash = window.location.hash;
    window.location.hash = '#alert-overlay';
    try {
      const bridge = createMockBridge();
      render(<AlertOverlayApp bridge={bridge} />);
      expect(await screen.findByRole('alert')).toBeInTheDocument();
      expect(bridge.probeEndpoints).not.toHaveBeenCalled();
      expect(bridge.getInitialTicks).not.toHaveBeenCalled();
      expect(bridge.onTickerBatch).not.toHaveBeenCalled();
    } finally {
      window.location.hash = prevHash;
    }
  });

  it('renders 1:1 Copy-Trading Lobby, opens Lead Trader Detail with penetrated positions & 3-tier leverage, switches to 操作时间线, and adds VIP watch', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    await user.click(await screen.findByRole('button', { name: '跟单交易' }));
    expect(await screen.findByText('鎏渊')).toBeInTheDocument();
    expect(bridge.queryCopyLobby).toHaveBeenCalled();

    // Open 1:1 Lead Trader Detail (384px + 792px layout)
    await user.click(screen.getByText('鎏渊'));
    expect(bridge.getTraderSnapshot).toHaveBeenCalledWith('5108371059752839168', '30D');

    // Verify 3-tier leverage & penetrated hidden position table
    expect(await screen.findByText(/~50x/)).toBeInTheDocument();
    expect(screen.getByText(/4\.90x/)).toBeInTheDocument();
    expect(screen.getByText(/4\.74x/)).toBeInTheDocument();
    expect(screen.getByText(/\+14\.000/)).toBeInTheDocument();

    // Switch to visual Operation Timeline tab
    await user.click(screen.getByRole('tab', { name: /操作时间线/ }));
    expect(await screen.findByText(/合并4笔成交/)).toBeInTheDocument();
    expect(screen.getByText(/\+15,300\.00/)).toBeInTheDocument();

    // Toggle VIP 1s monitoring
    await user.click(screen.getByRole('button', { name: /加入重点监控/ }));
    expect(bridge.upsertWatchedTrader).toHaveBeenCalledWith(
      expect.objectContaining({
        portfolio_id: '5108371059752839168',
        tier: 'VipSubSecond',
      }),
    );
  });

  it('merges 30D poller updates without clobbering 90D detail metrics, renders house-money ∞ leverage, refreshes live alert log, and syncs bottom 监控带单持仓 table', async () => {
    const user = userEvent.setup();
    const hooks: {
      emitSnapshot?: (snap: Awaited<ReturnType<BcmBridge['getTraderSnapshot']>>) => void;
      emitAlert?: (ev: {
        id: string;
        category: 'TraderAction' | 'MarketAnomaly' | 'SquarePost' | 'SystemTest';
        severity: 'Info' | 'Important' | 'CriticalPhone';
        cooldown_key: string;
        title: string;
        summary: string;
        symbol: string | null;
        timestamp_ms: number;
      }) => void;
    } = {};

    const baseBridge = createMockBridge();
    const baseSnap = await baseBridge.getTraderSnapshot('5108371059752839168', '30D');

    const bridge = createMockBridge({
      listWatchedTraders: vi.fn().mockResolvedValue([
        {
          portfolio_id: '5108371059752839168',
          nickname: '鎏渊',
          avatar_url: null,
          tier: 'VipSubSecond',
          alerts_enabled: true,
          phone_call_enabled: true,
          added_at_ms: 1000,
        },
      ]),
      getCachedTraderSnapshots: vi.fn().mockResolvedValue([baseSnap]),
      getTraderSnapshot: vi.fn().mockImplementation(async (_pid: string, range?: string) => {
        if (range === '90D') {
          return {
            ...baseSnap,
            time_range: '90D',
            roi_30d: 888.88,
            leverage_summary: {
              ...baseSnap.leverage_summary,
              nominal_leverage: null,
            },
          };
        }
        return baseSnap;
      }),
      onTraderSnapshotUpdated: vi.fn().mockImplementation((cb) => {
        hooks.emitSnapshot = cb;
        return Promise.resolve(() => {});
      }),
      onAlertEvent: vi.fn().mockImplementation((cb) => {
        hooks.emitAlert = cb;
        return Promise.resolve(() => {});
      }),
      listAlerts: vi
        .fn()
        .mockResolvedValueOnce([])
        .mockResolvedValue([
          {
            event: {
              id: 'live-alert-1',
              category: 'TraderAction',
              severity: 'CriticalPhone',
              cooldown_key: 'trader:p1:BTCUSDT:Long:entry',
              title: '[鎏渊] BTCUSDT 加仓做多 +2.0000',
              summary: '总持仓 14.0000 -> 16.0000',
              symbol: 'BTCUSDT',
              timestamp_ms: 1796426000000,
            },
            delivered_channels: ['VoicePhonePushPlus'],
          },
        ]),
    });

    render(<App bridge={bridge} />);

    // 1) Futures bottom panel has 监控带单持仓 tab showing live penetrated BTCUSDT position
    await user.click(await screen.findByRole('tab', { name: /监控带单持仓/ }));
    expect(await screen.findByText(/\+14\.000/)).toBeInTheDocument();

    // 2) Switch back to alert log tab and verify incoming onAlertEvent refreshes listAlerts live
    await user.click(screen.getByRole('tab', { name: /最近信号与电话触发日志/ }));
    await act(async () => {
      hooks.emitAlert?.({
        id: 'live-alert-1',
        category: 'TraderAction',
        severity: 'CriticalPhone',
        cooldown_key: 'trader:p1:BTCUSDT:Long:entry',
        title: '[鎏渊] BTCUSDT 加仓做多 +2.0000',
        summary: '总持仓 14.0000 -> 16.0000',
        symbol: 'BTCUSDT',
        timestamp_ms: 1796426000000,
      });
    });
    await waitFor(() => {
      expect(screen.getAllByText(/加仓做多 \+2\.0000/).length).toBeGreaterThanOrEqual(1);
    });

    // 3) Open Lead Detail, switch to 90D (888.88% ROI + house-money nominal_leverage = null -> 纯浮盈 (∞))
    await user.click(screen.getByRole('button', { name: '跟单交易' }));
    await user.click(await screen.findByText('鎏渊'));
    const rangeSelects = screen.getAllByDisplayValue('30 天');
    await user.selectOptions(rangeSelects[0], '90D');
    expect(await screen.findByText(/\+888\.88%/)).toBeInTheDocument();
    expect(screen.getByText(/纯浮盈 \(∞\)/)).toBeInTheDocument();

    // 4) Background poller emits a 30D fast update with qty=16.0: positions update to +16.000 WITHOUT clobbering +888.88% 90D ROI!
    await act(async () => {
      hooks.emitSnapshot?.({
        ...baseSnap,
        time_range: '30D',
        roi_30d: 105.44,
        positions: [{ ...baseSnap.positions[0], qty: 16.0 }],
      });
    });
    expect(await screen.findByText(/\+16\.000/)).toBeInTheDocument();
    expect(screen.getByText(/\+888\.88%/)).toBeInTheDocument();
  });

  it('ignores stale out-of-order trader-snapshot-updated events so 操作时间线 & 最新操作记录 counts do not drop on tab switch', async () => {
    const user = userEvent.setup();
    const hooks: {
      emitSnapshot?: (snap: Awaited<ReturnType<BcmBridge['getTraderSnapshot']>>) => void;
    } = {};

    const baseBridge = createMockBridge();
    const baseSnap = await baseBridge.getTraderSnapshot('5108371059752839168', '30D');
    const fullOrders = Array.from({ length: 300 }, (_, i) => ({
      symbol: 'BTCUSDT',
      side: i % 2 === 0 ? 'BUY' : 'SELL',
      position_side: 'LONG',
      executed_qty: 1,
      avg_price: 90000 + i,
      total_pnl: 0,
      order_time_ms: 1796400000000 - i * 600000,
      order_update_time_ms: 1796400000000 - i * 600000,
    }));
    const fullTimeline = Array.from({ length: 146 }, (_, i) => ({
      ...baseSnap.timeline[0],
      id: `tl-${i}`,
      start_time_ms: 1796400000000 - i * 600000,
      end_time_ms: 1796400000000 - i * 600000,
    }));
    const freshSnap = {
      ...baseSnap,
      timeline: fullTimeline,
      recent_orders: fullOrders,
      fetched_at_ms: 2_000_000_000_000,
    };

    const bridge = createMockBridge({
      getTraderSnapshot: vi.fn().mockResolvedValue(freshSnap),
      onTraderSnapshotUpdated: vi.fn().mockImplementation((cb) => {
        hooks.emitSnapshot = cb;
        return Promise.resolve(() => {});
      }),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '跟单交易' }));
    await user.click(await screen.findByText('鎏渊'));

    expect(await screen.findByRole('tab', { name: /操作时间线 \(146\)/ })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: /最新操作记录 \(300\)/ })).toBeInTheDocument();

    // Simulate a stale out-of-order background snapshot arriving with older fetched_at_ms & truncated arrays
    await act(async () => {
      hooks.emitSnapshot?.({
        ...freshSnap,
        timeline: fullTimeline.slice(0, 55),
        recent_orders: fullOrders.slice(0, 100),
        fetched_at_ms: 1_999_999_990_000,
      });
    });

    await user.click(screen.getByRole('tab', { name: /操作时间线/ }));
    expect(screen.getByRole('tab', { name: /操作时间线 \(146\)/ })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: /最新操作记录 \(300\)/ })).toBeInTheDocument();
  }, 15_000);

  it('renders 1:1 数据与异动 (CoinGlass derivatives + 短线精灵), creates custom price phone alert rule, saves anomaly thresholds, and syncs live 市场异动 in 合约 tab', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    // 1) 合约 tab middle column already shows live 短线精灵 item from listElfAnomalies
    expect(await screen.findByText(/1m 急速拉升 \+2\.68%/)).toBeInTheDocument();

    // 2) Navigate to 数据与异动
    await user.click(screen.getByRole('button', { name: '数据与异动' }));
    expect(bridge.getDerivativesOverview).toHaveBeenCalledWith('BTCUSDT', '5m');

    // Verify CoinGlass derivatives metrics, Liquidation Magnet Bands, and Extreme Funding Leaderboard
    expect(await screen.findByText(/50x 空单强平磁吸带/)).toBeInTheDocument();
    expect(screen.getAllByText(/68\.17%/).length).toBeGreaterThanOrEqual(2);
    expect(screen.getByText('AGTUSDT')).toBeInTheDocument();
    expect(screen.getByText('COMPUSDT')).toBeInTheDocument();

    // 3) Switch to 电话预警与异动阈值配置 tab, add a BTCUSDT CrossAbove 98000 phone alert rule, and save thresholds
    await user.click(screen.getByRole('tab', { name: /电话预警与异动阈值/ }));
    const priceInput = screen.getByPlaceholderText(/输入预警目标价/);
    await user.clear(priceInput);
    await user.type(priceInput, '98000');
    await user.click(screen.getByRole('button', { name: '添加点位电话预警' }));

    expect(bridge.upsertPriceAlertRule).toHaveBeenCalledWith(
      expect.objectContaining({
        symbol: 'BTCUSDT',
        condition: 'CrossAbove',
        target_price: 98000,
        phone_call_enabled: true,
      }),
    );

    await user.click(screen.getByRole('button', { name: '保存短线精灵阈值配置' }));
    expect(bridge.saveAnomalyRuleConfig).toHaveBeenCalled();
  });

  it('warns when voice_phone_enabled is false in 电话预警 tab and refreshes rules live on PriceTargetHit', async () => {
    const user = userEvent.setup();
    const hooks: { emitElf?: (item: Awaited<ReturnType<BcmBridge['listElfAnomalies']>>[number]) => void } = {};
    const bridge = createMockBridge({
      getSettings: vi.fn().mockResolvedValue({
        theme: 'Dark',
        proxy_mode: { kind: 'direct_first_auto' },
        phone_cooldown_secs: 300,
        tts_enabled: true,
        popup_enabled: true,
        feishu_enabled: false,
        wechat_pushplus_enabled: true,
        wxpusher_enabled: false,
        voice_phone_provider: 'PushPlusVoice',
        voice_phone_enabled: false,
        personal_readonly_api_enabled: false,
      }),
      listPriceAlertRules: vi
        .fn()
        .mockResolvedValueOnce([
          {
            id: 'r-live-1',
            symbol: 'BTCUSDT',
            condition: 'CrossAbove',
            target_price: 98000,
            note: '',
            phone_call_enabled: true,
            one_shot: true,
            enabled: true,
            triggered_at_ms: null,
            created_at_ms: 1000,
          },
        ])
        .mockResolvedValue([
          {
            id: 'r-live-1',
            symbol: 'BTCUSDT',
            condition: 'CrossAbove',
            target_price: 98000,
            note: '',
            phone_call_enabled: true,
            one_shot: true,
            enabled: false,
            triggered_at_ms: 2000,
            created_at_ms: 1000,
          },
        ]),
      onElfAnomalyEvent: vi.fn().mockImplementation((cb) => {
        hooks.emitElf = cb;
        return Promise.resolve(() => {});
      }),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '数据与异动' }));
    await user.click(await screen.findByRole('tab', { name: /电话预警与异动阈值/ }));

    // Must warn user that global voice_phone_enabled is currently OFF
    expect(await screen.findByText(/全局语音电话直呼当前未开启/)).toBeInTheDocument();
    expect(screen.getByText('监控中')).toBeInTheDocument();

    // Emitting PriceTargetHit refreshes rules list -> row shows 已触发关闭 + 重开 button!
    await act(async () => {
      hooks.emitElf?.({
        id: 'elf-hit-1',
        kind: 'PriceTargetHit',
        symbol: 'BTCUSDT',
        is_bullish: true,
        headline: '[点位预警] BTCUSDT 向上突破 98000',
        detail: '当前成交价 98010',
        price: 98010,
        delta_pct: null,
        notional_usdt: null,
        phone_triggered: false,
        timestamp_ms: 2000,
      });
    });
    expect(await screen.findByText('已触发关闭')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /重开/ })).toBeInTheDocument();
  });

  it('displays tactical notes in price alert table and supports pausing and re-enabling individual rules (#141)', async () => {
    const user = userEvent.setup();
    let ruleStore: Awaited<ReturnType<BcmBridge['listPriceAlertRules']>> = [
      {
        id: 'rule-existing-1',
        symbol: 'BTCUSDT',
        condition: 'CrossAbove',
        target_price: 98500,
        note: '突破前高追多',
        phone_call_enabled: true,
        one_shot: false,
        enabled: true,
        triggered_at_ms: 1500,
        created_at_ms: 1000,
      },
      {
        id: 'rule-empty-note',
        symbol: 'SOLUSDT',
        condition: 'CrossBelow',
        target_price: 180,
        note: '   ',
        phone_call_enabled: false,
        one_shot: true,
        enabled: true,
        triggered_at_ms: null,
        created_at_ms: 900,
      },
    ];
    const bridge = createMockBridge({
      listPriceAlertRules: vi.fn().mockImplementation(async () => [...ruleStore]),
      upsertPriceAlertRule: vi.fn().mockImplementation(async (rule) => {
        const idx = ruleStore.findIndex((item) => item.id === rule.id);
        if (idx >= 0) {
          ruleStore = ruleStore.map((item) => (item.id === rule.id ? rule : item));
        } else {
          ruleStore = [rule, ...ruleStore];
        }
        return [...ruleStore];
      }),
      deletePriceAlertRule: vi.fn().mockImplementation(async (id) => {
        ruleStore = ruleStore.filter((item) => item.id !== id);
        return [...ruleStore];
      }),
    });

    const { container } = render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '数据与异动' }));
    await user.click(await screen.findByRole('tab', { name: /电话预警与异动阈值/ }));

    // Table exposes tactical note column, shows filled note, and shows concise placeholder '--' when note is blank
    const table = container.querySelector('.bn-table-scroll table.bn-tbl') as HTMLTableElement;
    expect(table).toBeTruthy();
    expect(within(table).getByRole('columnheader', { name: '战术备注' })).toBeInTheDocument();
    expect(within(table).getByText('突破前高追多')).toBeInTheDocument();
    const solRow = within(table).getByText('SOLUSDT').closest('tr') as HTMLTableRowElement;
    expect(within(solRow).getByText('--')).toBeInTheDocument();

    // Add a new ETHUSDT rule with tactical note
    const symInput = screen.getByLabelText('预警合约代码');
    await user.clear(symInput);
    await user.type(symInput, 'ETHUSDT');
    await user.selectOptions(screen.getByLabelText('预警触发方向'), 'CrossBelow');
    const priceInput = screen.getByPlaceholderText(/输入预警目标价/);
    await user.clear(priceInput);
    await user.type(priceInput, '1350.25');
    const noteInput = screen.getByPlaceholderText(/如：突破周线追多/);
    await user.clear(noteInput);
    await user.type(noteInput, 'AI用户测试');
    await user.click(screen.getByRole('button', { name: '添加点位电话预警' }));

    const ethRow = (await screen.findByText('AI用户测试')).closest('tr') as HTMLTableRowElement;
    expect(within(ethRow).getByText('ETHUSDT')).toBeInTheDocument();
    expect(within(ethRow).getByText('监控中')).toBeInTheDocument();

    // Pause the ETHUSDT rule -> preserves target price and tactical note, shows 已暂停 and 启用 button
    await user.click(within(ethRow).getByRole('button', { name: /暂停/ }));
    expect(bridge.upsertPriceAlertRule).toHaveBeenLastCalledWith(
      expect.objectContaining({
        symbol: 'ETHUSDT',
        target_price: 1350.25,
        note: 'AI用户测试',
        enabled: false,
      }),
    );
    const pausedEthRow = (await screen.findByText('AI用户测试')).closest('tr') as HTMLTableRowElement;
    expect(within(pausedEthRow).getByText('已暂停')).toBeInTheDocument();
    expect(within(pausedEthRow).getByRole('button', { name: /启用/ })).toBeInTheDocument();

    // Pause the recurring BTCUSDT rule that had previously triggered -> must show 已暂停 (not 已触发关闭)
    const btcRow = screen.getByText('突破前高追多').closest('tr') as HTMLTableRowElement;
    await user.click(within(btcRow).getByRole('button', { name: /暂停/ }));
    const pausedBtcRow = (await screen.findByText('突破前高追多')).closest('tr') as HTMLTableRowElement;
    expect(within(pausedBtcRow).getByText('已暂停')).toBeInTheDocument();
    expect(within(pausedBtcRow).getByRole('button', { name: /启用/ })).toBeInTheDocument();

    // Re-enable ETHUSDT rule -> returns to 监控中 and 暂停 button
    await user.click(within(pausedEthRow).getByRole('button', { name: /启用/ }));
    expect(bridge.upsertPriceAlertRule).toHaveBeenLastCalledWith(
      expect.objectContaining({
        symbol: 'ETHUSDT',
        note: 'AI用户测试',
        enabled: true,
        triggered_at_ms: null,
      }),
    );
    const resumedEthRow = (await screen.findByText('AI用户测试')).closest('tr') as HTMLTableRowElement;
    expect(within(resumedEthRow).getByText('监控中')).toBeInTheDocument();
    expect(within(resumedEthRow).getByRole('button', { name: /暂停/ })).toBeInTheDocument();

    // Error handling when toggling fails
    vi.mocked(bridge.upsertPriceAlertRule).mockRejectedValueOnce(new Error('SQLite busy'));
    await user.click(within(resumedEthRow).getByRole('button', { name: /暂停/ }));
    expect(await screen.findByText(/更新失败：.*SQLite busy/)).toBeInTheDocument();
  }, 15000);

  it('sorts out-of-order live elf-anomaly-event items descending by timestamp and renders StageExtreme bullish/bearish colors accurately', async () => {
    const user = userEvent.setup();
    const hooks: { emitElf?: (item: Awaited<ReturnType<BcmBridge['listElfAnomalies']>>[number]) => void } = {};
    const bridge = createMockBridge({
      listElfAnomalies: vi.fn().mockResolvedValue([]),
      onElfAnomalyEvent: vi.fn().mockImplementation((cb) => {
        hooks.emitElf = cb;
        return Promise.resolve(() => {});
      }),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '数据与异动' }));

    // Emit newer exchange timestamp first, then intermediate funding, then older local-clock timestamp
    await act(async () => {
      hooks.emitElf?.({
        id: 'elf-stage-high',
        kind: 'StageExtreme',
        symbol: 'ETHUSDT',
        is_bullish: true,
        headline: '[短线精灵] ETHUSDT 刷新 24H 阶段新高',
        detail: '突破前高 1517.7000 -> 现价 1518.1000',
        price: 1518.1,
        delta_pct: null,
        notional_usdt: null,
        phone_triggered: false,
        timestamp_ms: 1_765_178_027_000, // 23:13:47
      });
      hooks.emitElf?.({
        id: 'elf-funding',
        kind: 'ExtremeFunding',
        symbol: 'HUTUSDT',
        is_bullish: false,
        headline: '[极端费率] HUTUSDT 资金费率 +0.1369%',
        detail: '正费率极值 · 标记价 58.1900',
        price: 58.19,
        delta_pct: 0.1369,
        notional_usdt: null,
        phone_triggered: false,
        timestamp_ms: 1_765_178_025_000, // 23:13:45
      });
      hooks.emitElf?.({
        id: 'elf-stage-low',
        kind: 'StageExtreme',
        symbol: 'ETHUSDT',
        is_bullish: false,
        headline: '[短线精灵] ETHUSDT 跌破 24H 阶段新低',
        detail: '失守前低 1422.9500 -> 现价 1422.5000',
        price: 1422.5,
        delta_pct: null,
        notional_usdt: null,
        phone_triggered: false,
        timestamp_ms: 1_765_178_024_000, // 23:13:44
      });
      hooks.emitElf?.({
        id: 'elf-int-down',
        kind: 'IntegerBreakout',
        symbol: 'SOLUSDT',
        is_bullish: true,
        headline: '[短线精灵] SOLUSDT 向下失守整数关口 60',
        detail: '最新成交价 59.9800',
        price: 59.98,
        delta_pct: null,
        notional_usdt: null,
        phone_triggered: false,
        timestamp_ms: 1_765_178_023_000, // 23:13:43
      });
      hooks.emitElf?.({
        id: 'elf-pos-funding-stale',
        kind: 'ExtremeFunding',
        symbol: 'DAMDUSDT',
        is_bullish: true,
        headline: '[极端费率] DAMDUSDT 资金费率 +0.2301%',
        detail: '正费率极值 · 多头拥挤谨防洗盘 · 标记价 10.0987',
        price: 10.0987,
        delta_pct: 0.2301,
        notional_usdt: null,
        phone_triggered: false,
        timestamp_ms: 1_765_178_022_000, // 23:13:42
      });
      hooks.emitElf?.({
        id: 'elf-neg-funding-stale',
        kind: 'ExtremeFunding',
        symbol: 'SOMIUSDT',
        is_bullish: false,
        headline: '[极端费率] SOMIUSDT 资金费率 -0.3022%',
        detail: '负费率极值 · 空头拥挤谨防轧空 · 标记价 0.1521',
        price: 0.1521,
        delta_pct: -0.3022,
        notional_usdt: null,
        phone_triggered: false,
        timestamp_ms: 1_765_178_021_000, // 23:13:41
      });
    });

    const lowHeadline = await screen.findByText('[短线精灵] ETHUSDT 跌破 24H 阶段新低');
    const highHeadline = screen.getByText('[短线精灵] ETHUSDT 刷新 24H 阶段新高');
    const fundingHeadline = screen.getByText('[极端费率] HUTUSDT 资金费率 +0.1369%');
    const intDownHeadline = screen.getByText('[短线精灵] SOLUSDT 向下失守整数关口 60');
    const posFundingHeadline = screen.getByText('[极端费率] DAMDUSDT 资金费率 +0.2301%');
    const negFundingHeadline = screen.getByText('[极端费率] SOMIUSDT 资金费率 -0.3022%');

    // Bearish StageExtreme/IntegerBreakout/PositiveExtremeFunding must use Sell red color;
    // Bullish StageExtreme/NegativeExtremeFunding must use Buy green color
    expect(lowHeadline).toHaveStyle({ color: 'var(--color-Sell)' });
    expect(highHeadline).toHaveStyle({ color: 'var(--color-Buy)' });
    expect(fundingHeadline).toHaveStyle({ color: 'var(--color-Sell)' });
    expect(intDownHeadline).toHaveStyle({ color: 'var(--color-Sell)' });
    expect(posFundingHeadline).toHaveStyle({ color: 'var(--color-Sell)' });
    expect(negFundingHeadline).toHaveStyle({ color: 'var(--color-Buy)' });
    expect(intDownHeadline.parentElement?.querySelector('span')).toHaveStyle({
      color: 'var(--color-Sell)',
      background: 'var(--color-DepthSellBg)',
    });
    expect(posFundingHeadline.parentElement?.querySelector('span')).toHaveStyle({
      color: 'var(--color-Sell)',
      background: 'var(--color-DepthSellBg)',
    });
    expect(negFundingHeadline.parentElement?.querySelector('span')).toHaveStyle({
      color: 'var(--color-Buy)',
      background: 'var(--color-DepthBuyBg)',
    });

    // Order in DOM must be strictly descending by timestamp: 23:13:47 -> 23:13:45 -> 23:13:44
    expect(
      highHeadline.compareDocumentPosition(fundingHeadline) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(
      fundingHeadline.compareDocumentPosition(lowHeadline) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
  }, 15000);

  it('supports M4 multi-timeframe K-line (1m-1d), symbol switching, live depth/trades, trader+CoinGlass overlays, and precision-aware copy sizing', async () => {
    const user = userEvent.setup();
    const baseBridge = createMockBridge();
    const baseSnap = await baseBridge.getTraderSnapshot('5108371059752839168', '30D');
    const bridge = createMockBridge({
      listWatchedTraders: vi.fn().mockResolvedValue([
        {
          portfolio_id: '5108371059752839168',
          nickname: '鎏渊',
          avatar_url: null,
          tier: 'VipSubSecond',
          alerts_enabled: true,
          phone_call_enabled: true,
          added_at_ms: 1000,
        },
      ]),
      getCachedTraderSnapshots: vi.fn().mockResolvedValue([baseSnap]),
    });

    render(<App bridge={bridge} />);

    // 1) Initial 15m snapshot loaded and all 6 M4 timeframes are selectable
    await waitFor(() => {
      expect(bridge.getFuturesMarketSnapshot).toHaveBeenCalledWith('BTCUSDT', '15m');
      expect(bridge.subscribeFuturesMarket).toHaveBeenCalledWith('BTCUSDT', '15m');
    });
    for (const tf of ['1m', '5m', '15m', '1h', '4h', '1d']) {
      expect(screen.getByRole('tab', { name: tf })).toBeInTheDocument();
    }
    // Overlays default to OFF; opt in for overlay assertions
    await user.click(screen.getByLabelText('带单员均价与强平线'));
    await user.click(screen.getByLabelText('8档清算磁吸带 (本地估算)'));

    // Switch timeframe to 4h
    await user.click(screen.getByRole('tab', { name: '4h' }));
    await waitFor(() => {
      expect(bridge.getFuturesMarketSnapshot).toHaveBeenCalledWith('BTCUSDT', '4h');
      expect(bridge.subscribeFuturesMarket).toHaveBeenCalledWith('BTCUSDT', '4h');
    });

    // 2) Trader entry + cross-margin liquidation estimate overlay badge (4.74x @ mark 96,420.5 -> 76,384.2) & 8-band legend visible
    expect((await screen.findAllByText(/93,800\.0/)).length).toBeGreaterThanOrEqual(2);
    expect(screen.getAllByText(/76,384\.2/).length).toBeGreaterThanOrEqual(1);
    expect(screen.getAllByText(/50x 空单强平磁吸带/).length).toBeGreaterThan(0);

    // 3) Latest trades tab displays real recent_trades stream
    await user.click(screen.getByRole('tab', { name: '最新成交' }));
    expect(await screen.findByText(/0\.875/)).toBeInTheDocument();

    // 4) Precision-aware proportional copy sizer computes suggested qty & stop-loss risk, and warns below MIN_NOTIONAL
    const capitalInput = screen.getByLabelText('我的参考本金');
    await user.clear(capitalInput);
    await user.type(capitalInput, '100000');
    expect(await screen.findByText('止损风险额')).toBeInTheDocument();
    expect(screen.getByText(/0\.609 BTC/)).toBeInTheDocument();

    await user.clear(capitalInput);
    await user.type(capitalInput, '10');
    expect(await screen.findByText(/低于 BTCUSDT 最小下单要求/)).toBeInTheDocument();

    // 5) Switching symbol to ETHUSDT updates K-line & derivatives stream
    await user.click(screen.getByRole('button', { name: /ETHUSDT/ }));
    await waitFor(() => {
      expect(bridge.getFuturesMarketSnapshot).toHaveBeenCalledWith('ETHUSDT', '4h');
      expect(bridge.getDerivativesOverview).toHaveBeenCalledWith('ETHUSDT', '5m');
    });
  });

  it('renders 1:1 read-only Binance Square (no compose/comment inputs), opens in-app post detail & comments, watches creator, bookmarks, and jumps coin tag to Futures K-line', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    await user.click(await screen.findByRole('button', { name: '广场' }));
    await waitFor(() => {
      expect(bridge.querySquareFeed).toHaveBeenCalledWith(
        expect.objectContaining({ tab: 'Discover', page_index: 1 }),
      );
    });
    expect(await screen.findAllByText('首席操盘手')).not.toHaveLength(0);
    expect(screen.getByText(/93800 接多 \$SOL/)).toBeInTheDocument();

    // Must NOT expose any write/compose post or comment input boxes
    expect(screen.queryByPlaceholderText(/写评论|发布帖子|说点什么/)).not.toBeInTheDocument();

    // Watch creator from post card
    await user.click(screen.getByRole('button', { name: /\+ 监控博主/ }));
    expect(bridge.upsertWatchedSquareCreator).toHaveBeenCalledWith(
      expect.objectContaining({
        author_id: 'UID_CHIEF_1',
        author_name: '首席操盘手',
      }),
    );

    // Bookmark post
    await user.click(screen.getByRole('button', { name: '加入书签收藏' }));
    expect(bridge.toggleSquareBookmark).toHaveBeenCalled();

    // Open in-app post detail & public comments without leaving app
    await user.click(screen.getByRole('button', { name: /查看评论 \(27\)/ }));
    expect(bridge.getSquareComments).toHaveBeenCalledWith('394922678479415', 1, 20);
    expect(await screen.findByText(/直播计算 93800 接多是真的稳/)).toBeInTheDocument();
    expect(screen.getByText('置顶')).toBeInTheDocument();
    expect(screen.getByText(/只读浏览模式/)).toBeInTheDocument();

    // Click $SOL coin tag inside detail view -> jumps straight to 合约 SOLUSDT K-line
    await user.click(screen.getByRole('button', { name: /\$SOL.*K线→/ }));
    await waitFor(() => {
      expect(bridge.getFuturesMarketSnapshot).toHaveBeenCalledWith('SOLUSDT', '15m');
      expect(bridge.subscribeFuturesMarket).toHaveBeenCalledWith('SOLUSDT', '15m');
    });
  });

  it('renders offline 12-lesson Trading Academy, tracks completion, answers quiz, and jumps to practice tab', async () => {
    window.localStorage?.removeItem('bcm_academy_completed_v1');
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    await user.click(await screen.findByRole('button', { name: '学院' }));
    expect(await screen.findByText('币安合约跟单实战交易学院')).toBeInTheDocument();
    expect(screen.getByText(/已完成 0 \/ 12 课/)).toBeInTheDocument();

    // Verify all 12 lessons are rendered in syllabus
    const syllabus = screen.getByRole('complementary', { name: '12 节课程目录' });
    expect(syllabus.querySelectorAll('button').length).toBe(12);

    // Filter by 杠杆三口径 (4 lessons) -> auto-switches reader to lesson 5, answer quiz option B, mark completed
    await user.click(screen.getByRole('tab', { name: '杠杆三口径' }));
    expect(syllabus.querySelectorAll('button').length).toBe(4);
    expect(screen.getByRole('heading', { level: 2, name: /杠杆第一口径/ })).toBeInTheDocument();

    await user.click(within(syllabus).getByText(/杠杆第一口径/));
    await user.click(screen.getByRole('button', { name: '标记本课已学完' }));
    expect(screen.getByText(/已完成 1 \/ 12 课/)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /B\. 3x/ }));
    expect(await screen.findByText(/回答正确：/)).toBeInTheDocument();

    // Jump to practice target
    await user.click(screen.getByRole('button', { name: '去跟单详情看真实有效杠杆' }));
    expect(await screen.findByText('合约跟单交易')).toBeInTheDocument();
  });

  it('keeps personal read-only API OFF by default, saves encrypted keys in drawer, and renders live position deviation comparison', async () => {
    const user = userEvent.setup();
    const baseBridge = createMockBridge();
    const baseSnap = await baseBridge.getTraderSnapshot('5108371059752839168', '30D');
    const bridge = createMockBridge({
      listWatchedTraders: vi.fn().mockResolvedValue([
        {
          portfolio_id: '5108371059752839168',
          nickname: '鎏渊',
          avatar_url: null,
          tier: 'VipSubSecond',
          alerts_enabled: true,
          phone_call_enabled: true,
          added_at_ms: 1000,
        },
      ]),
      getCachedTraderSnapshots: vi.fn().mockResolvedValue([baseSnap]),
    });

    render(<App bridge={bridge} />);

    // 1) Default OFF state in 个人仓位对照 bottom tab
    await user.click(await screen.findByRole('tab', { name: /个人仓位对照 \(未启用\)/ }));
    expect(await screen.findByText('个人只读 API 仓位对照默认关闭')).toBeInTheDocument();

    // 2) Open drawer straight to 只读 API 对照 tab, enable toggle & save encrypted keys
    await user.click(screen.getByRole('button', { name: '配置只读个人 API' }));
    const dialog = await screen.findByRole('dialog', { name: '通知与网络配置抽屉' });
    expect(dialog).toHaveAttribute('aria-modal', 'true');

    await user.click(screen.getByLabelText('启用个人只读 API 仓位对照'));
    expect(bridge.saveSettings).toHaveBeenCalledWith(
      expect.objectContaining({ personal_readonly_api_enabled: true }),
    );

    await user.type(screen.getByPlaceholderText(/输入仅含读取权限的 Binance API Key/), 'bn_ro_key_123456');
    await user.type(screen.getByPlaceholderText(/输入 Binance API Secret/), 'bn_ro_secret_987654');
    await user.click(screen.getByRole('button', { name: '保存只读 API 密钥' }));
    expect(bridge.saveSecret).toHaveBeenCalledWith('binance_readonly_api_key', 'bn_ro_key_123456');
    expect(bridge.saveSecret).toHaveBeenCalledWith('binance_readonly_api_secret', 'bn_ro_secret_987654');

    // Close drawer with Escape key
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();

    // 3) Live comparison report auto-runs and displays DirectionConflict + Matched rows
    await waitFor(() => {
      expect(bridge.comparePersonalWithTrader).toHaveBeenCalledWith('5108371059752839168', 0.5, '30D');
    });
    expect(await screen.findByText('方向相反')).toBeInTheDocument();
    expect(screen.getByText('已对齐')).toBeInTheDocument();
    expect(screen.getByText('+0.43%')).toBeInTheDocument();
  });

  it('supports Android mobile portrait tab switching with aria-current and bottom-sheet drawer dismissal', async () => {
    const origMatchMedia = window.matchMedia;
    window.matchMedia = vi.fn().mockImplementation((query: string) => ({
      matches: query === '(max-width: 767px)',
      media: query,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }));

    try {
      const user = userEvent.setup();
      const bridge = createMockBridge();
      render(<App bridge={bridge} />);
      const nav = await screen.findByRole('navigation', { name: '手机端底部导航' });
      const futuresTab = screen.getByRole('button', { name: '合约' });
      expect(futuresTab).toHaveAttribute('aria-current', 'page');

      const academyTab = screen.getByRole('button', { name: '学院' });
      await user.click(academyTab);
      expect(academyTab).toHaveAttribute('aria-current', 'page');
      expect(nav).toBeInTheDocument();
      expect(await screen.findByText('币安合约跟单实战交易学院')).toBeInTheDocument();
    } finally {
      window.matchMedia = origMatchMedia;
    }
  });

  it('updates displayed futures header price live when onFuturesTradeTick fires without miniTicker', async () => {
    let tradeListener: ((tr: { id: number; symbol: string; price: number; qty: number; is_buyer_maker: boolean; timestamp_ms: number }) => void) | null = null;
    const bridge = createMockBridge({
      getInitialTicks: vi.fn().mockResolvedValue([]),
      onFuturesTradeTick: vi.fn().mockImplementation((cb) => {
        tradeListener = cb;
        return Promise.resolve(() => {});
      }),
    });

    render(<App bridge={bridge} />);
    expect((await screen.findAllByText('96,420.5')).length).toBeGreaterThan(0);

    act(() => {
      tradeListener?.({
        id: 9999,
        symbol: 'BTCUSDT',
        price: 96555.5,
        qty: 0.25,
        is_buyer_maker: false,
        timestamp_ms: 1796451805000,
      });
    });

    expect((await screen.findAllByText('96,555.5')).length).toBeGreaterThan(0);
  });

  it('hides global ticker-tape and futures footer and sets body data-section on non-futures tabs (#42)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    await waitFor(() => {
      expect(document.body.getAttribute('data-section')).toBe('futures');
    });
    expect(document.querySelector('.ticker-tape')).toBeInTheDocument();
    expect(document.querySelector('.bn-footer')).toBeInTheDocument();

    for (const [label, expectedSection] of [
      ['跟单交易', 'copy'],
      ['广场', 'square'],
      ['数据与异动', 'data'],
      ['学院', 'academy'],
    ] as const) {
      await user.click(screen.getByRole('button', { name: label }));
      await waitFor(() => {
        expect(document.body.getAttribute('data-section')).toBe(expectedSection);
      });
      expect(document.querySelector('.ticker-tape')).not.toBeInTheDocument();
      expect(document.querySelector('.bn-footer')).not.toBeInTheDocument();
    }

    await user.click(screen.getByRole('button', { name: '合约' }));
    await waitFor(() => {
      expect(document.body.getAttribute('data-section')).toBe('futures');
    });
    expect(document.querySelector('.ticker-tape')).toBeInTheDocument();
    expect(document.querySelector('.bn-footer')).toBeInTheDocument();
  });

  it('renders copy-trading hero banner, grouped section titles, and card bottom action buttons (#43)', async () => {
    const user = userEvent.setup();
    const baseBridge = createMockBridge();
    const basePage = await baseBridge.queryCopyLobby({
      page_number: 1,
      page_size: 20,
      time_range: '30D',
      data_type: 'PNL',
      nickname: '',
      hide_full: false,
    });
    const baseCard = basePage.items[0];
    const extraCards = ['AlphaOne', 'BetaTwo', 'GammaThree', 'DeltaFour', 'EpsilonFive'].map(
      (nick, idx) => ({
        ...baseCard,
        portfolio_id: `900000000000000000${idx}`,
        nickname: nick,
        pnl: 500_000 - idx * 50_000,
        roi: 80 + idx * 40,
      }),
    );

    const bridge = createMockBridge({
      getCachedCopyLobby: vi.fn().mockResolvedValue(null),
      queryCopyLobby: vi.fn().mockResolvedValue({
        total: extraCards.length,
        items: extraCards,
      }),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '跟单交易' }));

    expect(await screen.findByText('热门带单员直达穿透')).toBeInTheDocument();
    expect(await screen.findByRole('heading', { name: '高盈亏排行（30天）' })).toBeInTheDocument();
    expect(screen.queryByRole('heading', { name: /高收益/ })).not.toBeInTheDocument();

    const detailBtns = screen.getAllByRole('button', { name: /^穿透详情/ });
    const watchBtns = screen.getAllByRole('button', { name: /^加入监控/ });
    expect(detailBtns.length).toBe(5);
    expect(watchBtns.length).toBe(5);

    await user.click(watchBtns[0]);
    expect(bridge.upsertWatchedTrader).toHaveBeenCalledWith(
      expect.objectContaining({
        portfolio_id: '9000000000000000000',
        nickname: 'AlphaOne',
        tier: 'StandardSilent',
        phone_call_enabled: false,
      }),
    );
  });

  it('collapses mobile Square coin filters and marks compact mobile headers for Square and Copy-Trading (#44)', async () => {
    const origMatchMedia = window.matchMedia;
    window.matchMedia = vi.fn().mockImplementation((query: string) => ({
      matches: query === '(max-width: 767px)',
      media: query,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }));

    try {
      const user = userEvent.setup();
      const bridge = createMockBridge();
      render(<App bridge={bridge} />);

      // Navigate to Square via 6-tab mobile bar
      await user.click(await screen.findByRole('button', { name: '广场' }));
      expect(await screen.findByText(/93800 接多 \$SOL/)).toBeInTheDocument();

      // Redundant desktop mid-header carries .sq-mid-header so mobile CSS collapses it
      expect(document.querySelector('.sq-mid-header')).toBeInTheDocument();

      // Mobile coin filters bar is collapsed by default on mobile
      const filterToggle = screen.getByRole('button', { name: '展开币种筛选' });
      expect(filterToggle).toHaveAttribute('aria-expanded', 'false');
      expect(document.querySelector('.sq-mobile-filters.open')).not.toBeInTheDocument();

      // Expanding filter toggle reveals coin chips and filters by BTC
      await user.click(filterToggle);
      expect(filterToggle).toHaveAttribute('aria-expanded', 'true');
      const mobileFilters = document.querySelector('.sq-mobile-filters.open');
      expect(mobileFilters).toBeInTheDocument();
      const btcChip = Array.from(mobileFilters?.querySelectorAll('button') ?? []).find(
        (b) => b.textContent?.trim() === 'BTC',
      );
      expect(btcChip).toBeTruthy();
      await user.click(btcChip!);
      await waitFor(() => {
        expect(bridge.querySquareFeed).toHaveBeenCalledWith(
          expect.objectContaining({ tab: 'Discover', coin: 'BTC' }),
        );
      });

      // Mobile Copy-Trading exposes compact mobile header/tab classes
      await user.click(screen.getByRole('button', { name: '跟单交易' }));
      expect(await screen.findByText('鎏渊')).toBeInTheDocument();
      expect(document.querySelector('.ct-hero-card-head')).toBeInTheDocument();
      expect(document.querySelector('.ct-hero-sub')).toBeInTheDocument();
      expect(document.querySelector('.ct-presets-bar')).toBeInTheDocument();
      expect(document.querySelector('.ct-tabs-bar')).toBeInTheDocument();
    } finally {
      window.matchMedia = origMatchMedia;
    }
  });

  it('allows direct clearing and multi-digit/decimal typing in AnomalyRadar and drawer numeric inputs', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    await user.click(screen.getByRole('button', { name: '数据与异动' }));
    await user.click(await screen.findByRole('tab', { name: /电话预警与异动阈值/ }));

    const rapidMove1mInput = screen.getByLabelText('1m 急涨急跌幅度 (%)');
    await user.clear(rapidMove1mInput);
    expect(rapidMove1mInput).toHaveValue('');
    await user.type(rapidMove1mInput, '0.8');

    const whaleInput = screen.getByLabelText('主力大单成交额门槛 (USDT)');
    await user.clear(whaleInput);
    expect(whaleInput).toHaveValue('');
    await user.type(whaleInput, '250000');

    await user.click(screen.getByRole('button', { name: '保存短线精灵阈值配置' }));
    await waitFor(() => {
      expect(bridge.saveAnomalyRuleConfig).toHaveBeenCalledWith(
        expect.objectContaining({
          rapid_move_1m_pct: 0.8,
          whale_trade_usdt: 250000,
        }),
      );
    });

    await user.click(screen.getByRole('button', { name: '系统设置（通知、网络代理、只读 API 与版本更新）' }));
    const cooldownInput = screen.getByLabelText('同标的防轰炸冷却秒数');
    await user.clear(cooldownInput);
    expect(cooldownInput).toHaveValue('');
    await user.type(cooldownInput, '180');
    await user.tab();

    await waitFor(() => {
      expect(bridge.saveSettings).toHaveBeenCalledWith(
        expect.objectContaining({
          phone_cooldown_secs: 180,
        }),
      );
    });
  });

  it('shows update badge when newer version exists, preserves config note, and installs with progress', async () => {
    const user = userEvent.setup();
    let progressCb: ((p: { downloaded_bytes: number; total_bytes: number | null; percent: number | null }) => void) | null = null;
    const bridge = createMockBridge({
      checkAppUpdate: vi.fn().mockResolvedValue({
        supported: true,
        update_available: true,
        current_version: '0.4.5',
        latest_version: '0.4.6',
        release_notes: '新增合约流动性深度叠图',
        published_at: '2026-12-06T17:00:00Z',
        release_url: 'https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.4.6',
      }),
      onAppUpdateProgress: vi.fn().mockImplementation(async (cb) => {
        progressCb = cb;
        return () => {};
      }),
      installAppUpdate: vi.fn().mockImplementation(() => new Promise(() => {})),
    });

    render(<App bridge={bridge} />);

    const updateBadge = await screen.findByRole('button', { name: '更新 v0.4.6' });
    await user.click(updateBadge);

    expect(await screen.findByText('升级仅替换程序本体，本地配置与数据库完整保留')).toBeInTheDocument();
    expect(screen.getByText('发现新版本 v0.4.6')).toBeInTheDocument();
    expect(screen.getByText('新增合约流动性深度叠图')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '立即在线更新并重启' }));
    await user.click(screen.getByRole('button', { name: '确认下载并安装' }));
    expect(bridge.installAppUpdate).toHaveBeenCalledTimes(1);

    await act(async () => {
      progressCb?.({ downloaded_bytes: 5_242_880, total_bytes: 10_485_760, percent: 50 });
    });

    const bar = await screen.findByRole('progressbar');
    expect(bar).toHaveAttribute('aria-valuenow', '50');
    expect(screen.getByText(/50% · 5\.0 MB \/ 10\.0 MB/)).toBeInTheDocument();
  });

  it('shows 试用分身 micro-badge and skips update check and update badge in sandbox profile', async () => {
    const bridge = createMockBridge({
      getRuntimeProfile: vi.fn().mockResolvedValue({ profile: 'dogfood', sandbox: true, has_alert_overlay: false, app_version: '0.5.4', db_degraded: false }),
      checkAppUpdate: vi.fn().mockResolvedValue({
        supported: true,
        update_available: true,
        current_version: '0.4.5',
        latest_version: '0.4.6',
        release_notes: 'should stay hidden',
        published_at: null,
        release_url: 'https://github.com/Aw999Lab/bcm-terminal/releases/latest',
      }),
    });

    render(<App bridge={bridge} />);

    expect(await screen.findByText('试用分身')).toBeInTheDocument();
    expect(bridge.checkAppUpdate).not.toHaveBeenCalled();
    expect(screen.queryByRole('button', { name: '更新 v0.4.6' })).not.toBeInTheDocument();
  });

  it('structures mobile futures sym-header with non-wrapped pair row, unclipped price nth-child(2), and stats strip (#63)', async () => {
    const origMatchMedia = window.matchMedia;
    window.matchMedia = vi.fn().mockImplementation((query: string) => ({
      matches: query === '(max-width: 767px)',
      media: query,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }));

    try {
      const bridge = createMockBridge();
      render(<App bridge={bridge} />);

      expect((await screen.findAllByText('96,420.5')).length).toBeGreaterThan(0);
      const symHeader = document.querySelector('.sym-header');
      expect(symHeader).toBeInTheDocument();

      const pairRow = symHeader?.querySelector('.sym-header-pair');
      expect(pairRow).toBeInTheDocument();
      expect(pairRow?.querySelector('.micro-badge')?.textContent?.trim()).toBe('永续');
      expect(pairRow?.querySelector('.sym-header-search-input')).toBeInTheDocument();

      // Keep dogfood scenario 01-futures-kline selector `.sym-header > div:nth-child(2) > div:first-child` intact
      const priceNode = symHeader?.querySelector(':scope > div:nth-child(2) > div:first-child');
      expect(priceNode?.textContent?.trim()).toBe('96,420.5');
      expect(symHeader?.querySelector(':scope > div:nth-child(2)')).toHaveClass('sym-header-price');

      const statsStrip = symHeader?.querySelector(':scope > .sym-header-stats');
      expect(statsStrip).toBeInTheDocument();
      expect(statsStrip?.querySelectorAll('.sym-stat').length).toBeGreaterThanOrEqual(4);
    } finally {
      window.matchMedia = origMatchMedia;
    }
  });

  it('formats Markdown links in Square feed, quote card, detail view, and comments without exposing raw URLs (#61)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge({
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [
          {
            id: '395313014141279',
            card_type: 'BUZZ_SHORT',
            is_long_article: false,
            title: null,
            body: 'Two traders, @Athu and [Ivan Labrie]\n(https://www.binance.com/en/square/profile/ivan_labrie) go head-to-head. See [Dec FOMC Briefing](https://www.binance.com/en/square/post/999) for details.',
            author_id: 'official-square',
            username: 'BinanceSquareOfficial',
            author_name: 'Binance Square Official',
            author_avatar: null,
            author_verified: true,
            author_verification_type: 2,
            published_at_sec: 1796535000,
            images: [],
            coin_tags: [],
            hashtags: [],
            futures_share: null,
            quote_post: {
              id: 'q-1',
              author_name: 'MacroDesk',
              author_avatar: null,
              title: null,
              body: 'Quoted take by [MacroDesk](https://www.binance.com/en/square/profile/macrodesk) on rate cut.',
            },
            like_count: 88,
            comment_count: 2,
            quote_count: 4,
            share_count: 3,
            view_count: 5200,
            web_link: 'https://www.binance.com/en/square/post/395313014141279',
          },
        ],
        has_more: false,
        fetched_at_ms: 1796539010000,
      }),
      getSquareComments: vi.fn().mockResolvedValue({
        post_id: '395313014141279',
        comments: [
          {
            comment_id: 'c-61',
            post_id: '395313014141279',
            square_uid: 'U61',
            nickname: 'Observer',
            username: 'observer',
            avatar_url: null,
            verified_type: 0,
            comment: 'Agree with [Ivan Labrie](https://www.binance.com/en/square/profile/ivan_labrie)!',
            like_count: 5,
            reply_count: 0,
            is_author: false,
            is_pinned: false,
            is_ai_reply: false,
            comment_time_label: '5分钟前',
            comment_timestamp_ms: 1796536000000,
            parent_comment_id: null,
            parent_display_name: null,
          },
        ],
        has_more: false,
        page_index: 1,
      }),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '广场' }));

    const card = (await screen.findByText(/Two traders/)).closest('article');
    expect(card).toBeTruthy();
    expect(card?.textContent).toContain('@Ivan Labrie');
    expect(card?.textContent).toContain('Dec FOMC Briefing');
    expect(card?.textContent).toContain('@MacroDesk');
    expect(card?.textContent).not.toContain('https://www.binance.com/');
    expect(card?.textContent).not.toContain('[Ivan Labrie]');

    // Open detail view and verify post body + comments are also formatted
    await user.click(card!);
    expect(await screen.findByRole('button', { name: '← 返回广场' })).toBeInTheDocument();
    const detailArticle = document.querySelector('main.sq-mid article');
    expect(detailArticle?.textContent).toContain('@Ivan Labrie');
    expect(detailArticle?.textContent).not.toContain('https://www.binance.com/');
    const commentText = (await screen.findByText(/Agree with/)).closest('p');
    expect(commentText?.textContent).toContain('@Ivan Labrie');
    expect(commentText?.textContent).not.toContain('https://www.binance.com/');
  });

  it('strips {alpha}(...), {spot}(...), and {future}(...) markup in Square feed and detail view (#150)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge({
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [
          {
            id: '395664768439277',
            card_type: 'BUZZ_SHORT',
            is_long_article: false,
            title: null,
            body: 'do you believe $EVAA will hit again 30$ #EVAA and watch {future}(EDENUSDT)\n{alpha}(560xaa036928c9c0df07d525b55ea8ee690bb5a628c1)\n{spot}(XRPUSDT)',
            author_id: 'UID_KOMAL',
            username: 'komihijabi1',
            author_name: 'Komal hijabi',
            author_avatar: null,
            author_verified: false,
            author_verification_type: 0,
            published_at_sec: 1796535000,
            images: [],
            coin_tags: [
              {
                code: 'EVAA',
                futures_symbol: 'EVAAUSDT',
                price: '0.4541',
                price_change_pct: 6.13,
                logo_url: null,
              },
            ],
            hashtags: [],
            futures_share: null,
            quote_post: null,
            like_count: 10,
            comment_count: 1,
            quote_count: 0,
            share_count: 0,
            view_count: 320,
            web_link: 'https://www.binance.com/en/square/post/395664768439277',
          },
        ],
        has_more: false,
        fetched_at_ms: 1796539010000,
      }),
      getSquareComments: vi.fn().mockResolvedValue({
        post_id: '395664768439277',
        comments: [],
        has_more: false,
        page_index: 1,
      }),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '广场' }));

    const card = (await screen.findByText(/do you believe \$EVAA/)).closest('article');
    expect(card).toBeTruthy();
    expect(card?.textContent).not.toContain('{alpha}');
    expect(card?.textContent).not.toContain('560xaa036928');
    expect(card?.textContent).not.toContain('{spot}');
    expect(card?.textContent).not.toContain('{future}');
    expect(card?.textContent).toContain('$EDEN');

    await user.click(card!);
    expect(await screen.findByRole('button', { name: '← 返回广场' })).toBeInTheDocument();
    const detailArticle = document.querySelector('main.sq-mid article');
    expect(detailArticle?.textContent).toContain('do you believe $EVAA');
    expect(detailArticle?.textContent).toContain('$EDEN');
    expect(detailArticle?.textContent).not.toContain('{alpha}');
    expect(detailArticle?.textContent).not.toContain('560xaa036928');
    expect(detailArticle?.textContent).not.toContain('{spot}');
    expect(detailArticle?.textContent).not.toContain('{future}');
  }, 15000);

  it('seeds AnomalyRadarView immediately with startup btcDerivatives while background refresh is pending', async () => {
    const user = userEvent.setup();
    let callCount = 0;
    const pendingRefresh: { resolve?: (v: DerivativesOverview) => void } = {};
    const baseBridge = createMockBridge();
    const seededOverview = await baseBridge.getDerivativesOverview('BTCUSDT', '5m');

    const bridge = createMockBridge({
      getDerivativesOverview: vi.fn().mockImplementation(() => {
        callCount += 1;
        if (callCount === 1) {
          return Promise.resolve(seededOverview);
        }
        return new Promise<DerivativesOverview>((resolve) => {
          pendingRefresh.resolve = resolve;
        });
      }),
    });

    render(<App bridge={bridge} />);
    await waitFor(() => {
      expect(callCount).toBe(1);
    });

    await user.click(screen.getByRole('button', { name: '数据与异动' }));

    // Fresh startup btcDerivatives seeds BTC OI KPI immediately ($5.12B, not '--') without redundant mount fetch
    const firstKpi = document.querySelector('.ar-kpi-card b');
    expect(firstKpi?.textContent?.trim()).toBe('$5.12B');
    expect(document.querySelector('aside.ar-card.ar-elf-aside .ar-elf-list')).not.toBeNull();

    // Triggering manual refresh keeps cached BTC OI visible while background refresh is pending
    await user.click(screen.getByRole('button', { name: '刷新' }));
    expect(document.querySelector('.ar-kpi-card b')?.textContent?.trim()).toBe('$5.12B');
    pendingRefresh.resolve?.(seededOverview);
    await waitFor(() => {
      expect(callCount).toBe(2);
    });
  });

  it('displays true settlement interval (1h/4h/8h) and annualized funding yield in AnomalyRadarView KPI and leaderboards', async () => {
    const user = userEvent.setup();
    const baseBridge = createMockBridge();
    const baseOverview = await baseBridge.getDerivativesOverview('BTCUSDT', '5m');
    const nmrOverview: DerivativesOverview = {
      ...baseOverview,
      symbol: 'NMRUSDT',
      funding_rate_pct: -1.4638,
      funding_interval_hours: 4,
      annualized_pct: -3205.7,
      funding_top_positive: [
        {
          symbol: 'LYNUSDT',
          mark_price: 0.42,
          index_price: 0.42,
          funding_rate_pct: 0.1533,
          annualized_pct: 335.7,
          funding_interval_hours: 4,
          next_funding_time_ms: 1796457600000,
        },
      ],
      funding_top_negative: [
        {
          symbol: 'NMRUSDT',
          mark_price: 12.5,
          index_price: 12.55,
          funding_rate_pct: -1.4638,
          annualized_pct: -3205.7,
          funding_interval_hours: 4,
          next_funding_time_ms: 1796457600000,
        },
        {
          symbol: 'ACEUSDT',
          mark_price: 0.52,
          index_price: 0.52,
          funding_rate_pct: -0.0455,
          annualized_pct: -398.6,
          funding_interval_hours: 1,
          next_funding_time_ms: 1796457600000,
        },
      ],
    };

    const bridge = createMockBridge({
      getDerivativesOverview: vi.fn().mockImplementation(async (sym: string) => {
        if (sym === 'NMRUSDT') return nmrOverview;
        return baseOverview;
      }),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '数据与异动' }));

    const searchInput = await screen.findByPlaceholderText('合约如 XRPUSDT');
    await user.clear(searchInput);
    await user.type(searchInput, 'NMRUSDT');
    await user.click(screen.getByRole('button', { name: '切换' }));

    expect(await screen.findByText('4h结算')).toBeInTheDocument();
    expect(screen.getByText(/折合年化 -3205\.7%/)).toBeInTheDocument();
    const aceRow = screen.getByText('ACEUSDT').closest('tr');
    const nmrRow = screen
      .getAllByText('NMRUSDT')
      .map((el) => el.closest('tr'))
      .find(Boolean) ?? null;
    const lynRow = screen.getByText('LYNUSDT').closest('tr');
    expect(aceRow?.textContent).toContain('1h');
    expect(nmrRow?.textContent).toContain('4h');
    expect(lynRow?.textContent).toContain('4h');
  }, 15000);

  it('disables SignalToast popup by default while still refreshing alert history on incoming alert-event', async () => {
    const user = userEvent.setup();
    const hooks: { emitAlert?: Parameters<BcmBridge['onAlertEvent']>[0] } = {};
    const bridge = createMockBridge({
      onAlertEvent: vi.fn().mockImplementation(async (cb) => {
        hooks.emitAlert = cb;
        return () => {};
      }),
      listAlerts: vi
        .fn()
        .mockResolvedValueOnce([])
        .mockResolvedValue([
          {
            event: {
              id: 'default-off-1',
              category: 'TraderAction',
              severity: 'Important',
              cooldown_key: 'trader:def:BTCUSDT',
              title: '[鎏渊] BTCUSDT 默认不弹窗验证',
              summary: '仅更新历史日志，不弹出悬浮窗',
              symbol: 'BTCUSDT',
              timestamp_ms: 1796426100000,
            },
            delivered_channels: [],
          },
        ]),
    });

    render(<App bridge={bridge} />);
    await waitFor(() => expect(bridge.getSettings).toHaveBeenCalled());

    await act(async () => {
      hooks.emitAlert?.({
        id: 'default-off-1',
        category: 'TraderAction',
        severity: 'Important',
        cooldown_key: 'trader:def:BTCUSDT',
        title: '[鎏渊] BTCUSDT 默认不弹窗验证',
        summary: '仅更新历史日志，不弹出悬浮窗',
        symbol: 'BTCUSDT',
        timestamp_ms: 1796426100000,
      });
    });

    await user.click(await screen.findByRole('tab', { name: /最近信号与电话触发日志/ }));
    expect(await screen.findByText(/默认不弹窗验证/)).toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '系统设置（通知、网络代理、只读 API 与版本更新）' }));
    const popupToggle = await screen.findByLabelText(/开启桌面信号弹窗/);
    expect(popupToggle).not.toBeChecked();
  });

  it('renders single bottom-right SignalToast when manually enabled in fallback mode and suppresses duplicate in desktop overlay mode', async () => {
    const user = userEvent.setup();
    const fallbackHooks: { emitAlert?: Parameters<BcmBridge['onAlertEvent']>[0] } = {};
    const fallbackBridge = createMockBridge({
      getRuntimeProfile: vi.fn().mockResolvedValue({ profile: null, sandbox: false, has_alert_overlay: false, app_version: '0.5.4', db_degraded: false }),
      onAlertEvent: vi.fn().mockImplementation(async (cb) => {
        fallbackHooks.emitAlert = cb;
        return () => {};
      }),
    });

    const { unmount } = render(<App bridge={fallbackBridge} />);
    await user.click(await screen.findByRole('button', { name: '系统设置（通知、网络代理、只读 API 与版本更新）' }));
    const popupToggle = await screen.findByLabelText(/开启桌面信号弹窗/);
    await user.click(popupToggle);
    await waitFor(() => {
      expect(fallbackBridge.saveSettings).toHaveBeenCalledWith(
        expect.objectContaining({ popup_enabled: true }),
      );
    });

    await act(async () => {
      fallbackHooks.emitAlert?.({
        id: 'opt-in-1',
        category: 'SystemTest',
        severity: 'CriticalPhone',
        cooldown_key: 'demo',
        title: '手动开启单位置弹窗测试',
        summary: '仅右下角出现',
        symbol: 'BTCUSDT',
        timestamp_ms: 1796426200000,
      });
    });

    const toast = await screen.findByRole('alert');
    expect(toast).toHaveStyle({ bottom: '36px', right: '16px' });
    unmount();

    // Desktop mode (has_alert_overlay: true) must NOT render a second in-app toast
    const desktopHooks: { emitAlert?: Parameters<BcmBridge['onAlertEvent']>[0] } = {};
    const desktopBridge = createMockBridge({
      getRuntimeProfile: vi.fn().mockResolvedValue({ profile: null, sandbox: false, has_alert_overlay: true, app_version: '0.5.4', db_degraded: false }),
      getSettings: vi.fn().mockResolvedValue({
        theme: 'Dark',
        proxy_mode: { kind: 'direct_first_auto' },
        phone_cooldown_secs: 300,
        tts_enabled: true,
        popup_enabled: true,
        feishu_enabled: false,
        wechat_pushplus_enabled: false,
        wxpusher_enabled: false,
        voice_phone_provider: 'PushPlusVoice',
        voice_phone_enabled: false,
        personal_readonly_api_enabled: false,
      }),
      onAlertEvent: vi.fn().mockImplementation(async (cb) => {
        desktopHooks.emitAlert = cb;
        return () => {};
      }),
    });

    render(<App bridge={desktopBridge} />);
    await waitFor(() => expect(desktopBridge.getRuntimeProfile).toHaveBeenCalled());
    await act(async () => {
      desktopHooks.emitAlert?.({
        id: 'desktop-no-dup-1',
        category: 'SystemTest',
        severity: 'CriticalPhone',
        cooldown_key: 'demo',
        title: '桌面端仅走独立浮窗',
        summary: '主窗不再重复弹窗',
        symbol: 'BTCUSDT',
        timestamp_ms: 1796426300000,
      });
    });
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('runs 4-strategy comparison backtest, toggles paper auto-trading, tests Testnet API, and triggers Kill Switch', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    await user.click(await screen.findByRole('button', { name: 'AI 策略' }));
    expect(await screen.findByText(/AI 量化回测 · 模拟盘 · 币安测试网 \(Testnet\) 自动托管/)).toBeInTheDocument();

    // 1) Run 6-preset backtest comparison
    await user.click(screen.getByRole('button', { name: '拉取币安实盘 K 线并对比 6 套策略' }));
    expect(bridge.compareStrategyPresets).toHaveBeenCalledWith(
      'BTCUSDT',
      '15m',
      500,
      expect.objectContaining({
        max_leverage: 5,
        risk_per_trade_pct: 1,
        daily_max_drawdown_pct: 3,
      }),
      expect.objectContaining({ bias: 'Neutral' }),
    );
    expect(await screen.findByText('高爆仓风险')).toBeInTheDocument();
    expect(screen.getByText('+14.80%')).toBeInTheDocument();
    expect(screen.getByText('-38.40%')).toBeInTheDocument();

    // 2) Enable Paper auto-execution & trigger emergency Kill Switch
    await user.click(screen.getByRole('button', { name: '开启自动托管' }));
    await waitFor(() => {
      expect(bridge.saveStrategyConfig).toHaveBeenCalledWith(
        expect.objectContaining({ auto_enabled: true, mode: 'Paper' }),
      );
    });
    await user.click(screen.getByRole('button', { name: '紧急一键全平' }));
    expect(bridge.triggerStrategyKillSwitch).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '确认一键全平' }));
    expect(bridge.triggerStrategyKillSwitch).toHaveBeenCalledTimes(1);
    expect(await screen.findByText('已触发紧急熔断')).toBeInTheDocument();

    // 3) Expand Testnet API & AI Filter drawer and save + test Testnet connectivity
    await user.click(screen.getByRole('button', { name: '配置 Testnet API 与 AI 过滤' }));
    await user.type(screen.getByPlaceholderText('输入 Testnet API Key（仅测试网）'), 'tn_key_test_1234');
    await user.type(screen.getByPlaceholderText('输入 Testnet API Secret'), 'tn_sec_test_5678');
    await user.click(screen.getByRole('button', { name: '保存加密密钥' }));
    await waitFor(() => {
      expect(bridge.saveSecret).toHaveBeenCalledWith('binance_testnet_api_key', 'tn_key_test_1234');
      expect(bridge.saveSecret).toHaveBeenCalledWith('binance_testnet_api_secret', 'tn_sec_test_5678');
    });

    await user.click(screen.getByRole('button', { name: '测试 Testnet 连通与余额' }));
    expect(await screen.findByText(/可用测试保证金 4800\.00 USDT/)).toBeInTheDocument();
  }, 15000);

  it('renders cached Square posts immediately on Discover while live feed refreshes, and surfaces errors without hiding cache', async () => {
    const user = userEvent.setup();
    let resolveFeed!: (val: Awaited<ReturnType<BcmBridge['querySquareFeed']>>) => void;
    const pendingFeed = new Promise<Awaited<ReturnType<BcmBridge['querySquareFeed']>>>((resolve) => {
      resolveFeed = resolve;
    });

    const cachedPost = {
      id: 'cached-sq-1',
      card_type: 'BUZZ_SHORT',
      is_long_article: false,
      title: null,
      body: '缓存广场信号 $BTC 关键支撑验证',
      author_id: 'UID_CACHE_1',
      username: 'CachedTrader',
      author_name: '缓存实盘博主',
      author_avatar: null,
      author_verified: false,
      author_verification_type: 0,
      published_at_sec: 1796538000,
      images: [],
      coin_tags: [],
      hashtags: [],
      futures_share: null,
      quote_post: null,
      like_count: 5,
      comment_count: 1,
      quote_count: 0,
      share_count: 0,
      view_count: 100,
      web_link: null,
    };

    const bridge = createMockBridge({
      listCachedSquarePosts: vi.fn().mockResolvedValue([cachedPost]),
      querySquareFeed: vi.fn().mockReturnValueOnce(pendingFeed),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '广场' }));

    // Must show cached Discover card immediately while live querySquareFeed is still pending
    expect(await screen.findByText(/缓存广场信号 \$BTC/)).toBeInTheDocument();
    expect(document.querySelectorAll('.sq-post-card').length).toBe(1);

    // Resolving live feed updates seamlessly
    await act(async () => {
      resolveFeed({
        posts: [
          {
            ...cachedPost,
            id: 'live-sq-2',
            author_name: '实时广场博主',
            body: '最新广场快讯 $ETH 突破前高',
          },
        ],
        has_more: false,
        fetched_at_ms: 1796539020000,
      });
    });

    expect(await screen.findAllByText('实时广场博主')).not.toHaveLength(0);
    expect(screen.getByText(/最新广场快讯 \$ETH/)).toBeInTheDocument();

    // Manual refresh passes force=true
    vi.mocked(bridge.querySquareFeed).mockResolvedValueOnce({
      posts: [
        {
          ...cachedPost,
          id: 'live-sq-2',
          author_name: '实时广场博主',
          body: '最新广场快讯 $ETH 突破前高',
        },
      ],
      has_more: false,
      fetched_at_ms: 1796539025000,
    });
    await user.click(screen.getByRole('button', { name: '刷新动态' }));
    await waitFor(() => {
      expect(bridge.querySquareFeed).toHaveBeenCalledWith(
        expect.objectContaining({ tab: 'Discover', page_index: 1 }),
        true,
      );
    });

    // Switching away and back to Square keeps cached posts visible, and forced refresh error surfaces without hiding cache!
    await user.click(screen.getByRole('button', { name: '合约' }));
    await user.click(screen.getByRole('button', { name: '广场' }));
    expect(screen.getByText(/最新广场快讯 \$ETH/)).toBeInTheDocument();
    vi.mocked(bridge.querySquareFeed).mockRejectedValueOnce(new Error('All endpoints failed'));
    await user.click(screen.getByRole('button', { name: '刷新动态' }));
    expect(await screen.findByText(/拉取广场动态失败：.*全部币安节点均不可用/)).toBeInTheDocument();
    expect(screen.getByText(/最新广场快讯 \$ETH/)).toBeInTheDocument();

    // Switching to News when News rejects must NOT leak stale Discover posts into News
    vi.mocked(bridge.querySquareFeed).mockRejectedValueOnce(new Error('News failed'));
    await user.click(screen.getAllByRole('tab', { name: '新闻' })[0]);
    expect(await screen.findByText(/拉取广场动态失败：.*News failed/)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '重试加载' })).toBeInTheDocument();
    expect(screen.queryByText('当前筛选条件下暂无动态。')).not.toBeInTheDocument();
    expect(screen.queryByText(/最新广场快讯 \$ETH/)).not.toBeInTheDocument();

    // Switching from failed News to Bookmarks or Watched clears stale error and renders empty state
    await user.click(screen.getAllByRole('tab', { name: /书签 \(0\)/ })[0]);
    expect(screen.getByText(/暂无本地收藏的帖子/)).toBeInTheDocument();
    expect(screen.queryByText(/News failed/)).not.toBeInTheDocument();

    await user.click(screen.getAllByRole('tab', { name: /监控博主 \(0\)/ })[0]);
    expect(screen.getByText(/暂无已监控创作者的匹配动态/)).toBeInTheDocument();
    expect(screen.queryByText(/News failed/)).not.toBeInTheDocument();
  });

  it('shows copy-trading loading feedback instead of blank void while pending and supports retry/refresh (#105)', async () => {
    const user = userEvent.setup();
    let resolveLobby!: (v: Awaited<ReturnType<BcmBridge['queryCopyLobby']>>) => void;
    let rejectLobby!: (e: Error) => void;
    const pendingLobby = new Promise<Awaited<ReturnType<BcmBridge['queryCopyLobby']>>>((res) => {
      resolveLobby = res;
    });
    const failingLobby = new Promise<Awaited<ReturnType<BcmBridge['queryCopyLobby']>>>((_, rej) => {
      rejectLobby = rej;
    });

    const bridge = createMockBridge({
      queryCopyLobby: vi
        .fn()
        .mockReturnValueOnce(pendingLobby)
        .mockReturnValueOnce(failingLobby)
        .mockResolvedValueOnce({
          total: 1,
          items: [
            {
              portfolio_id: '5108371059752839168',
              nickname: '鎏渊',
              avatar_url: null,
              current_copy_count: 599,
              max_copy_count: 600,
              roi: 210.5,
              pnl: 320000,
              aum: 1500000,
              mdd: 11.2,
              win_rate: 71.0,
              sharp_ratio: 2.3,
              tags: ['Tradfi'],
              sparkline: [
                { timestamp_ms: 1796000000000, value: 10 },
                { timestamp_ms: 1796086400000, value: 30 },
              ],
            },
          ],
        }),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '跟单交易' }));

    // Pending state with no cache must show explicit loading UI (never blank screen, and never fake .ct-card)
    expect(await screen.findByText(/正在加载公域带单项目/)).toBeInTheDocument();
    expect(document.querySelectorAll('.ct-card').length).toBe(0);

    // Resolve first load and verify refresh button triggers force=true
    await act(async () => {
      resolveLobby({
        total: 1,
        items: [
          {
            portfolio_id: '5108371059752839168',
            nickname: '鎏渊',
            avatar_url: null,
            current_copy_count: 599,
            max_copy_count: 600,
            roi: 210.5,
            pnl: 320000,
            aum: 1500000,
            mdd: 11.2,
            win_rate: 71.0,
            sharp_ratio: 2.3,
            tags: ['Tradfi'],
            sparkline: [],
          },
        ],
      });
    });
    expect(await screen.findByText('鎏渊')).toBeInTheDocument();

    // Force refresh fails -> error banner renders with retry button
    await user.click(screen.getByRole('button', { name: '刷新榜单' }));
    await act(async () => {
      rejectLobby(new Error('All endpoints failed'));
    });
    expect(await screen.findByText(/大厅加载异常：.*全部币安节点均不可用/)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '重新加载' }));
    await waitFor(() => {
      expect(bridge.queryCopyLobby).toHaveBeenLastCalledWith(
        expect.objectContaining({ time_range: '30D', data_type: 'PNL' }),
        true,
      );
    });
    expect(await screen.findByText('鎏渊')).toBeInTheDocument();

    // Switching away and back to Copy-Trading keeps cached default lobby visible, and manual refresh error surfaces without hiding cache
    await user.click(screen.getByRole('button', { name: '合约' }));
    await user.click(screen.getByRole('button', { name: '跟单交易' }));
    expect(screen.getByText('鎏渊')).toBeInTheDocument();
    vi.mocked(bridge.queryCopyLobby).mockRejectedValueOnce(new Error('Lobby offline'));
    await user.click(screen.getByRole('button', { name: '刷新榜单' }));
    expect(await screen.findByText(/大厅加载异常：.*当前网络离线/)).toBeInTheDocument();
    expect(screen.getByText('鎏渊')).toBeInTheDocument();

    // Switching to non-default filter (7D) must NOT leak cached 30D-PNL cards when rejected
    vi.mocked(bridge.queryCopyLobby).mockRejectedValueOnce(new Error('7D failed'));
    await user.selectOptions(screen.getByDisplayValue('30天'), '7D');
    expect(await screen.findByText(/大厅加载异常：.*7D failed/)).toBeInTheDocument();
    expect(screen.queryByText('鎏渊')).not.toBeInTheDocument();

    // Switching back to default 30D when live endpoint legitimately returns empty items must NOT mask empty result with stale cache
    vi.mocked(bridge.queryCopyLobby).mockResolvedValueOnce({ total: 0, items: [] });
    await user.selectOptions(screen.getByDisplayValue('7天'), '30D');
    expect(await screen.findByText('未查询到符合筛选条件的带单项目')).toBeInTheDocument();
    expect(screen.queryByText('鎏渊')).not.toBeInTheDocument();
  }, 15000);

  it('keeps non-default lobby cards visible during manual refresh and lazily hydrates SQLite fallback (#140)', async () => {
    const user = userEvent.setup();
    let resolve7dRefresh!: (v: Awaited<ReturnType<BcmBridge['queryCopyLobby']>>) => void;
    const pending7dRefresh = new Promise<Awaited<ReturnType<BcmBridge['queryCopyLobby']>>>((res) => {
      resolve7dRefresh = res;
    });
    const card7d = {
      portfolio_id: '5075281354358777856',
      nickname: '熬鹰资本',
      avatar_url: null,
      current_copy_count: 300,
      max_copy_count: 500,
      roi: 88.2,
      pnl: 150000,
      aum: 900000,
      mdd: 9.5,
      win_rate: 64.0,
      sharp_ratio: 1.9,
      tags: [],
      sparkline: [],
    };
    const defaultCachedCard = {
      ...card7d,
      portfolio_id: '5108371059752839168',
      nickname: '鎏渊',
    };

    const bridge = createMockBridge({
      // Initial t=0 startup read returns null, simulating prewarm finishing later before CopyTradingView mounts
      getCachedCopyLobby: vi
        .fn()
        .mockResolvedValueOnce(null)
        .mockResolvedValue({ total: 1, items: [defaultCachedCard] }),
      queryCopyLobby: vi
        .fn()
        .mockRejectedValueOnce(new Error('transient rate limit'))
        .mockResolvedValueOnce({ total: 1, items: [card7d] })
        .mockReturnValueOnce(pending7dRefresh),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '跟单交易' }));

    // Even though t=0 getCachedCopyLobby was null, lazy hydration surfaces SQLite fallback when live query fails
    expect(await screen.findByText(/大厅加载异常：.*transient rate limit/)).toBeInTheDocument();
    expect(await screen.findByText('鎏渊')).toBeInTheDocument();

    // Switch to 7D -> loads card7d
    await user.selectOptions(screen.getByDisplayValue('30天'), '7D');
    expect(await screen.findByText('熬鹰资本')).toBeInTheDocument();

    // Manual refresh on non-default 7D must keep existing cards visible instead of flashing blank/skeleton
    await user.click(screen.getByRole('button', { name: '刷新榜单' }));
    expect(screen.getByText('正在同步最新公域带单榜单...')).toBeInTheDocument();
    expect(screen.getByText('熬鹰资本')).toBeInTheDocument();
    expect(document.querySelectorAll('.ct-card').length).toBe(1);

    await act(async () => {
      resolve7dRefresh({ total: 1, items: [card7d] });
    });
    expect(screen.queryByText('正在同步最新公域带单榜单...')).not.toBeInTheDocument();
  }, 15000);

  it('guides zero-config newcomers with empty-state CTAs, honest unlinked copy-sizer state, jargon HelpTips, localized 未配置 labels, and weakened unconfigured channel tests (#84)', async () => {
    const user = userEvent.setup();
    const zeroBridge = createMockBridge({
      getSettings: vi.fn().mockResolvedValue({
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
      }),
      getSecretStatus: vi.fn().mockResolvedValue({
        has_feishu_webhook: false,
        has_pushplus_token: false,
        has_wxpusher_app_token: false,
        has_wxpusher_uid: false,
        has_miaotixing_id: false,
        has_coinglass_api_key: false,
        has_binance_readonly_api_key: false,
        has_binance_readonly_api_secret: false,
        has_binance_testnet_api_key: false,
        has_binance_testnet_api_secret: false,
        has_ai_filter_api_key: false,
        feishu_webhook_masked: '<empty>',
        pushplus_token_masked: '<empty>',
        wxpusher_app_token_masked: '<empty>',
        wxpusher_uid_masked: '<empty>',
        miaotixing_id_masked: '<empty>',
        coinglass_api_key_masked: '<empty>',
        binance_readonly_api_key_masked: '<empty>',
        binance_readonly_api_secret_masked: '<empty>',
        binance_testnet_api_key_masked: '<empty>',
        binance_testnet_api_secret_masked: '<empty>',
        ai_filter_api_key_masked: '<empty>',
        secret_storage_backend: 'Windows DPAPI (CryptProtectData)',
      }),
      listAlerts: vi.fn().mockResolvedValue([]),
      listWatchedTraders: vi.fn().mockResolvedValue([]),
      getCachedTraderSnapshots: vi.fn().mockResolvedValue([]),
    });

    render(<App bridge={zeroBridge} />);

    // 1) Copy sizer without benchmark trader must NOT show misleading green ~0.00x
    await waitFor(() => {
      expect(screen.getAllByText(/96,420\.5/).length).toBeGreaterThan(0);
    });
    expect(screen.queryByText('~0.00x')).not.toBeInTheDocument();
    expect(screen.getByText(/未选带单员 \(按 1\.00x 估算\)/)).toBeInTheDocument();
    expect(screen.getByText(/未对标带单员（演示估算）：当前仅按参考本金/)).toBeInTheDocument();

    // 2) Core jargon HelpTips render concise plain-language tooltips on click without toggling checkboxes
    for (const term of ['语音电话防骚扰锁', '8档清算磁吸带', '纯算仓辅助']) {
      const tipBtn = screen.getByRole('button', { name: `解释：${term}` });
      await user.click(tipBtn);
      expect(await screen.findByRole('tooltip')).toBeInTheDocument();
      await user.click(tipBtn);
    }

    // 3) Empty-state watched_positions tab is active by default and provides one-click jump to CopyTradingView
    expect(screen.getByText('暂未添加监控带单员')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '前往跟单交易添加监控' })).toBeInTheDocument();

    // 4) Empty-state alerts tab provides direct one-click CTAs instead of suggesting test calls first
    await user.click(screen.getByRole('tab', { name: /最近信号与电话触发日志 \(0\)/ }));
    expect(screen.getByRole('button', { name: '前往跟单大厅添加监控' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '打开通知配置' }));
    expect(await screen.findByRole('dialog', { name: '通知与网络配置抽屉' })).toBeInTheDocument();

    // 5) Settings drawer shows Chinese 未配置 instead of <empty>, and weakens unconfigured test phone CTA
    expect(screen.queryByText(/<empty>/)).not.toBeInTheDocument();
    expect(screen.getAllByText(/未配置/).length).toBeGreaterThanOrEqual(4);
    const dialBtn = screen.getByRole('button', { name: '拨打测试电话' });
    expect(dialBtn).toBeDisabled();
    expect(dialBtn).not.toHaveClass('bn-btn-yellow');
    expect(screen.getByText(/请先在上方保存 PushPlus Token/)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '发送微信测试' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '发送飞书测试' })).toBeDisabled();

    // Also verify 只读 API 对照 tab has no <empty>
    await user.click(screen.getByRole('tab', { name: '只读 API 对照' }));
    expect(screen.queryByText(/<empty>/)).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '关闭' }));

    // 6) Empty-state watched_positions tab navigates to CopyTradingView
    await user.click(screen.getByRole('tab', { name: /监控带单持仓 \(0\)/ }));
    await user.click(screen.getByRole('button', { name: '前往跟单交易添加监控' }));
    expect(await screen.findByText('合约跟单交易')).toBeInTheDocument();

    // 7) CopyTradingView exposes 三层真实杠杆 HelpTip
    const levTipBtn = screen.getByRole('button', { name: '解释：三层真实杠杆' });
    await user.click(levTipBtn);
    expect(await screen.findByRole('tooltip')).toHaveTextContent(/有效杠杆/);

    // 8) Sibling AutoStrategyView API panel also displays 未配置 instead of <empty>
    await user.click(screen.getByRole('button', { name: 'AI 策略' }));
    await user.click(await screen.findByRole('button', { name: '配置 Testnet API 与 AI 过滤' }));
    expect(screen.queryByText(/<empty>/)).not.toBeInTheDocument();
  }, 15000);

  it('validates strategy risk and capital draft inputs on clear, 0, negative, and 1e308/1e309 without corrupting state', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    await user.click(await screen.findByRole('button', { name: 'AI 策略' }));
    expect(await screen.findByText(/AI 量化回测 · 模拟盘 · 币安测试网 \(Testnet\) 自动托管/)).toBeInTheDocument();

    const riskInput = screen.getByLabelText(/单笔最大止损风险/) as HTMLInputElement;
    const levInput = screen.getByLabelText(/最大杠杆上限/) as HTMLInputElement;
    const ddInput = screen.getByLabelText(/日内回撤熔断线/) as HTMLInputElement;
    const capInput = screen.getByLabelText('重置模拟盘本金') as HTMLInputElement;

    // Clearing the risk input keeps an empty draft instead of snapping to "0"
    await user.clear(riskInput);
    expect(riskInput.value).toBe('');

    // Entering 1e309 (Infinity) and blurring shows validation error and restores valid value
    fireEvent.change(riskInput, { target: { value: '1e309' } });
    fireEvent.blur(riskInput);
    expect(await screen.findByText(/单笔最大止损风险.*(无效|超出|恢复)/)).toBeInTheDocument();
    expect(riskInput.value).toBe('1');

    // Entering 1e308 into max leverage and blurring clamps/syncs to upper bound 20
    fireEvent.change(levInput, { target: { value: '1e308' } });
    fireEvent.blur(levInput);
    expect(levInput.value).toBe('20');

    // Submitting 0 directly on drawdown without blur intercepts saveStrategyConfig and syncs valid value
    fireEvent.change(ddInput, { target: { value: '0' } });
    await user.click(screen.getByRole('button', { name: '仅保存配置 / 停止托管' }));
    expect(bridge.saveStrategyConfig).not.toHaveBeenCalled();
    expect(ddInput.value).toBe('3');

    // Submitting -500 or 0 or 1e308 on resetCapitalInput intercepts resetPaperPortfolio and syncs input back
    fireEvent.change(capInput, { target: { value: '-500' } });
    await user.click(screen.getByRole('button', { name: '重置模拟盘 / 解除熔断' }));
    expect(bridge.resetPaperPortfolio).not.toHaveBeenCalled();
    expect(capInput.value).toBe('1000');

    fireEvent.change(capInput, { target: { value: '1e308' } });
    await user.click(screen.getByRole('button', { name: '重置模拟盘 / 解除熔断' }));
    expect(bridge.resetPaperPortfolio).not.toHaveBeenCalled();
    expect(capInput.value).toBe('1000');

    // Touch/Android WebView simulation: pointerDown + blur(relatedTarget=null) + click must still intercept invalid input
    const saveBtn = screen.getByRole('button', { name: '仅保存配置 / 停止托管' });
    fireEvent.change(ddInput, { target: { value: '0' } });
    fireEvent.pointerDown(saveBtn);
    fireEvent.blur(ddInput, { relatedTarget: null });
    fireEvent.click(saveBtn);
    expect(bridge.saveStrategyConfig).not.toHaveBeenCalled();
    expect(ddInput.value).toBe('3');

    const resetBtn = screen.getByRole('button', { name: '重置模拟盘 / 解除熔断' });
    fireEvent.change(capInput, { target: { value: '-500' } });
    fireEvent.pointerDown(resetBtn);
    fireEvent.blur(capInput, { relatedTarget: null });
    fireEvent.click(resetBtn);
    expect(bridge.resetPaperPortfolio).not.toHaveBeenCalled();
    expect(capInput.value).toBe('1000');

    // Valid reset capital enters confirmation step then succeeds and syncs input
    fireEvent.change(capInput, { target: { value: '2500' } });
    await user.click(resetBtn);
    expect(bridge.resetPaperPortfolio).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '确认重置' }));
    await waitFor(() => {
      expect(bridge.resetPaperPortfolio).toHaveBeenCalledWith(2500);
    });
    expect(capInput.value).toBe('2500');
  }, 15000);

  it('uses narrow-viewport responsive containers, bn-table-scroll wrappers, and hides raw <empty> placeholders', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    const { container } = render(<App bridge={bridge} />);

    await user.click(await screen.findByRole('button', { name: 'AI 策略' }));
    expect(await screen.findByText(/AI 量化回测 · 模拟盘 · 币安测试网 \(Testnet\) 自动托管/)).toBeInTheDocument();

    expect(container.querySelector('.as-container')).toBeTruthy();
    expect(container.querySelector('.as-portfolio-grid')).toBeTruthy();

    await user.click(screen.getByRole('button', { name: '拉取币安实盘 K 线并对比 6 套策略' }));
    expect(await screen.findByText('高爆仓风险')).toBeInTheDocument();
    expect(container.querySelector('.as-backtest-split')).toBeTruthy();

    // Open Testnet & AI Filter drawer and ensure <empty> is not exposed
    await user.click(screen.getByRole('button', { name: '配置 Testnet API 与 AI 过滤' }));
    expect(screen.queryByText(/<empty>/)).not.toBeInTheDocument();
    expect(screen.getByPlaceholderText('AI 密钥 (未配置)')).toBeInTheDocument();

    // LeadTraderDetailView bottom tables should wrap in .bn-table-scroll
    await user.click(screen.getByRole('button', { name: '跟单交易' }));
    const detailBtn = (await screen.findAllByRole('button', { name: /穿透详情/ }))[0];
    await user.click(detailBtn);
    expect(await screen.findByText(/带单员总览/)).toBeInTheDocument();
    expect(container.querySelector('.bn-table-scroll table.bn-tbl')).toBeTruthy();
  });

  it('falls back to initial avatar on loading/error/default-placeholder and localizes API_KEY_TRADE and trader tags (#99)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    bridge.queryCopyLobby = vi.fn().mockResolvedValue({
      total: 3,
      items: [
        {
          portfolio_id: '5108371059752839168',
          nickname: '鎏渊',
          avatar_url: 'https://public.bnbstatic.com/broken-liuyuan.jpg',
          current_copy_count: 600,
          max_copy_count: 600,
          roi: 913.74,
          pnl: 2157653,
          aum: 1815000,
          mdd: 20.2,
          win_rate: 78.18,
          sharp_ratio: 2.49,
          tags: ['Tradfi'],
          sparkline: [],
        },
        {
          portfolio_id: '5323669014384329216',
          nickname: '云沚',
          avatar_url: 'https://bin.bnbstatic.com/static/content/static-sources/square-default-avatar.png',
          current_copy_count: 238,
          max_copy_count: 300,
          roi: 111.92,
          pnl: 557675,
          aum: 650000,
          mdd: 18.6,
          win_rate: 55.3,
          sharp_ratio: null,
          tags: ['Tradfi'],
          sparkline: [],
        },
        {
          portfolio_id: '5075281354358777856',
          nickname: '熬鹰资本',
          avatar_url: 'https://public.bnbstatic.com/aoying.png',
          current_copy_count: 1000,
          max_copy_count: 1000,
          roi: 20.82,
          pnl: 223179,
          aum: 7324000,
          mdd: 19.7,
          win_rate: 71.4,
          sharp_ratio: 2.56,
          tags: ['Tradfi', 'API_KEY_TRADE', '10x-20x leverage'],
          sparkline: [],
        },
      ],
    });
    const baseSnap = await bridge.getTraderSnapshot('5075281354358777856', '30D');
    bridge.getTraderSnapshot = vi.fn().mockResolvedValue({
      ...baseSnap,
      portfolio_id: '5075281354358777856',
      nickname: '熬鹰资本',
      avatar_url: 'https://public.bnbstatic.com/detail-aoying.png',
      tags: ['10x to 20x leverage', 'TradFi', 'API', 'Top Performer', 'Money Maker', 'API_KEY_TRADE'],
      recent_orders: [
        {
          symbol: 'BTCUSDT',
          side: 'BUY',
          position_side: 'LONG',
          executed_qty: 1.5,
          avg_price: 95000,
          total_pnl: 0,
          order_time_ms: 1796000000000,
          order_update_time_ms: 1796000000000,
        },
      ],
      position_history: [
        {
          symbol: 'BTCUSDT',
          side: 'Long',
          status: 'Partially Closed',
          opened_ms: 1796000000000,
          closed_ms: null,
          avg_cost: 94000,
          avg_close_price: 96000,
          closing_pnl: 3000,
          max_open_interest: 2,
          closed_volume: 1,
          leverage: 20,
          update_time_ms: 1796000100000,
        },
      ],
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '跟单交易' }));
    expect(await screen.findByText('熬鹰资本')).toBeInTheDocument();

    // 1) Localized tags in lobby: API_KEY_TRADE -> API 实盘, Tradfi -> 传统金融合约, 10x-20x leverage -> 10x-20x 杠杆
    expect(screen.queryByText('API_KEY_TRADE')).not.toBeInTheDocument();
    expect(screen.queryByText('Tradfi')).not.toBeInTheDocument();
    expect(screen.queryByText('TradFi')).not.toBeInTheDocument();
    expect(screen.getByText('API 实盘')).toBeInTheDocument();
    expect(screen.getByText('10x-20x 杠杆')).toBeInTheDocument();
    expect(screen.getAllByText('传统金融合约').length).toBe(3);

    // 2) Generic Binance default placeholder URL renders initial fallback directly without hanging <img>
    expect(screen.queryByAltText('云沚')).not.toBeInTheDocument();
    expect(screen.getByText('云')).toBeInTheDocument();

    // 3) Pending remote avatars keep initial fallback visible while loading (no blank black circle)
    expect(screen.getByText('鎏')).toBeInTheDocument();
    expect(screen.getByText('熬')).toBeInTheDocument();

    // 4) Broken remote avatar switches cleanly to fallback and drops broken <img>
    const liuyuanImg = screen.getByAltText('鎏渊');
    fireEvent.error(liuyuanImg);
    expect(screen.queryByAltText('鎏渊')).not.toBeInTheDocument();
    expect(screen.getByText('鎏')).toBeInTheDocument();

    // 5) Successful remote avatar load reveals <img> and hides fallback initial
    const aoyingImg = screen.getByAltText('熬鹰资本');
    fireEvent.load(aoyingImg);
    expect(aoyingImg).toHaveStyle({ opacity: '1' });
    expect(screen.queryByText('熬')).not.toBeInTheDocument();

    // 6) Detail view also localizes tags (deduplicated) and falls back on broken avatar
    const detailBtns = screen.getAllByRole('button', { name: /穿透详情/ });
    await user.click(detailBtns[2]);
    expect(await screen.findByText('带单员总览')).toBeInTheDocument();
    expect(screen.queryByText('API_KEY_TRADE')).not.toBeInTheDocument();
    expect(screen.queryByText('Top Performer')).not.toBeInTheDocument();
    expect(screen.getAllByText('API 实盘')).toHaveLength(1);
    expect(screen.getByText('10x-20x 杠杆')).toBeInTheDocument();
    expect(screen.getByText('绩优带单')).toBeInTheDocument();
    expect(screen.getByText('盈利达人')).toBeInTheDocument();

    expect(screen.getByText('熬')).toBeInTheDocument();
    fireEvent.error(screen.getByAltText('熬鹰资本'));
    expect(screen.queryByAltText('熬鹰资本')).not.toBeInTheDocument();
    expect(screen.getByText('熬')).toBeInTheDocument();

    // 7) Position history & recent order enums in detail tabs are also localized
    await user.click(screen.getByRole('tab', { name: /仓位历史记录/ }));
    expect(screen.getByText('做多')).toBeInTheDocument();
    expect(screen.getByText('部分平仓')).toBeInTheDocument();
    expect(screen.queryByText('Partially Closed')).not.toBeInTheDocument();

    await user.click(screen.getByRole('tab', { name: /最新操作记录/ }));
    expect(screen.getByText('买入 (做多)')).toBeInTheDocument();
    expect(screen.queryByText('BUY (LONG)')).not.toBeInTheDocument();
  });

  it('keeps clear spacing for phone-cooldown HelpTip and unclipped search inputs on Futures, Radar, and Academy (#100)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    // 1. Futures: 语音电话防骚扰锁 label & HelpTip have >= 6px gap and search input keeps full placeholder
    const phoneLabel = await screen.findByText('语音电话防骚扰锁');
    const statKey = phoneLabel.closest('.sym-stat-k') as HTMLElement | null;
    expect(statKey).toBeTruthy();
    expect(statKey?.style.gap).toBe('6px');
    expect(statKey?.querySelector('button[aria-label="解释：语音电话防骚扰锁"]')).toBeInTheDocument();
    expect(screen.getByPlaceholderText('搜合约 SUIUSDT')).toBeInTheDocument();

    // 2. Anomaly Radar: search field width >= 144px so "合约如 XRPUSDT" is not truncated
    await user.click(screen.getByRole('button', { name: '数据与异动' }));
    const radarInput = await screen.findByPlaceholderText('合约如 XRPUSDT');
    const radarField = radarInput.closest('.bn-field') as HTMLElement | null;
    expect(radarField).toBeTruthy();
    expect(parseFloat(radarField?.style.width || '0')).toBeGreaterThanOrEqual(144);

    // 3. Academy: search field uses .ac-search-field and non-truncated placeholder
    await user.click(screen.getByRole('button', { name: '学院' }));
    const academyInput = await screen.findByLabelText('离线搜索交易学院课程');
    expect(academyInput.closest('.bn-field')).toHaveClass('ac-search-field');
    expect(academyInput).toHaveAttribute('placeholder', '搜索课程关键词（如 强平 / 马丁 / OI）');

    // 4. Copy-Trading sibling: desktop search field widened to >= 280px
    await user.click(screen.getByRole('button', { name: '跟单交易' }));
    const ctSearchInput = await screen.findByPlaceholderText('搜索交易员昵称或粘贴带单主页链接或 ID');
    const ctField = ctSearchInput.closest('.ct-search-field') as HTMLElement | null;
    expect(ctField).toBeTruthy();
    expect(parseFloat(ctField?.style.width || '0')).toBeGreaterThanOrEqual(280);
  });

  it('updates section heading and strictly orders copy-trading cards when switching sort dimension (#101)', async () => {
    const user = userEvent.setup();
    const baseBridge = createMockBridge();
    const basePage = await baseBridge.queryCopyLobby({
      page_number: 1,
      page_size: 20,
      time_range: '30D',
      data_type: 'PNL',
      nickname: '',
      hide_full: false,
    });
    const baseCard = basePage.items[0];
    const sampleCards = [
      { ...baseCard, portfolio_id: '9100000000000000001', nickname: 'TraderAlpha', pnl: 500_000, roi: 120.5, mdd: 18.5, aum: 3_000_000 },
      { ...baseCard, portfolio_id: '9100000000000000002', nickname: 'TraderBeta', pnl: 400_000, roi: 340.2, mdd: 9.2, aum: 800_000 },
      { ...baseCard, portfolio_id: '9100000000000000003', nickname: 'TraderGamma', pnl: 300_000, roi: 250.8, mdd: 4.1, aum: 2_400_000 },
      { ...baseCard, portfolio_id: '9100000000000000004', nickname: 'TraderDelta', pnl: 200_000, roi: 980.1, mdd: 25.0, aum: 150_000 },
      { ...baseCard, portfolio_id: '9100000000000000005', nickname: 'TraderEcho', pnl: 150_000, roi: 2548.34, mdd: 1.5, aum: 1_200_000 },
      { ...baseCard, portfolio_id: '9100000000000000006', nickname: 'TraderFoxtrot', pnl: 180_000, roi: 1001.02, mdd: 12.0, aum: 600_000 },
    ];

    const bridge = createMockBridge({
      getCachedCopyLobby: vi.fn().mockResolvedValue(null),
      queryCopyLobby: vi.fn().mockImplementation(async (query) => {
        const kw = query.nickname?.trim().toLowerCase();
        const filtered = kw
          ? sampleCards.filter((c) => c.nickname.toLowerCase().includes(kw))
          : sampleCards;
        return { total: filtered.length, items: filtered };
      }),
    });

    const getCardNamesInOrder = () =>
      Array.from(document.querySelectorAll('.ct-cards-grid .ct-card')).map((card) => {
        const titleEl = card.querySelector('div[style*="font-size: 15px"]');
        return titleEl?.textContent?.trim() ?? '';
      });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '跟单交易' }));

    // 1. Default PNL (30D): unified PNL list, no misleading secondary 高收益 group
    expect(await screen.findByRole('heading', { name: '高盈亏排行（30天）' })).toBeInTheDocument();
    expect(screen.queryByRole('heading', { name: /高收益/ })).not.toBeInTheDocument();
    expect(getCardNamesInOrder()).toEqual([
      'TraderAlpha',
      'TraderBeta',
      'TraderGamma',
      'TraderDelta',
      'TraderFoxtrot',
      'TraderEcho',
    ]);

    // 2. Switch to ROI: heading reflects ROI, no 高盈亏 heading, cards strictly sorted by ROI DESC
    const sortSelect = screen.getByRole('combobox', { name: '排序维度' });
    await user.selectOptions(sortSelect, 'ROI');
    expect(await screen.findByRole('heading', { name: '高收益排行（30天）' })).toBeInTheDocument();
    expect(screen.queryByRole('heading', { name: /高盈亏/ })).not.toBeInTheDocument();
    expect(getCardNamesInOrder()).toEqual([
      'TraderEcho',
      'TraderFoxtrot',
      'TraderDelta',
      'TraderBeta',
      'TraderGamma',
      'TraderAlpha',
    ]);

    // 3. Switch to MDD and 7D: heading reflects 低回撤 (7天), cards strictly sorted by MDD ASC
    const rangeSelect = screen.getByRole('combobox', { name: '时间范围' });
    await user.selectOptions(rangeSelect, '7D');
    await user.selectOptions(sortSelect, 'MDD');
    expect(await screen.findByRole('heading', { name: '低回撤排行（7天）' })).toBeInTheDocument();
    expect(screen.queryByRole('heading', { name: /高盈亏/ })).not.toBeInTheDocument();
    expect(getCardNamesInOrder()).toEqual([
      'TraderEcho',
      'TraderGamma',
      'TraderBeta',
      'TraderFoxtrot',
      'TraderAlpha',
      'TraderDelta',
    ]);

    // 4. Switch to AUM: heading reflects 资产规模排行 (7天), cards strictly sorted by AUM DESC
    await user.selectOptions(sortSelect, 'AUM');
    expect(await screen.findByRole('heading', { name: '资产规模排行（7天）' })).toBeInTheDocument();
    expect(screen.queryByRole('heading', { name: /高盈亏/ })).not.toBeInTheDocument();
    expect(getCardNamesInOrder()).toEqual([
      'TraderAlpha',
      'TraderGamma',
      'TraderEcho',
      'TraderBeta',
      'TraderFoxtrot',
      'TraderDelta',
    ]);

    // 5. Search keeps sorted order and updates heading to 搜索结果
    const searchInput = screen.getByPlaceholderText('搜索交易员昵称或粘贴带单主页链接或 ID');
    await user.type(searchInput, 'Trader');
    expect(await screen.findByRole('heading', { name: '搜索结果' })).toBeInTheDocument();
    expect(getCardNamesInOrder()).toEqual([
      'TraderAlpha',
      'TraderGamma',
      'TraderEcho',
      'TraderBeta',
      'TraderFoxtrot',
      'TraderDelta',
    ]);

    // 6. Pasting a 15+ digit Portfolio ID keeps active sort heading instead of mislabeling 搜索结果
    await user.clear(searchInput);
    await user.type(searchInput, '5108371059752839168');
    expect(await screen.findByRole('heading', { name: '资产规模排行（7天）' })).toBeInTheDocument();
    expect(screen.queryByRole('heading', { name: '搜索结果' })).not.toBeInTheDocument();
  });

  it('preserves selected Futures K-line interval, symbol, and cached market/strategy state across tab switches (#98)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);
    // Select SOLUSDT and 5m interval on Futures
    await user.click(await screen.findByRole('button', { name: /SOLUSDT/ }));
    await user.click(screen.getByRole('tab', { name: '5m' }));
    await waitFor(() => {
      expect(bridge.getFuturesMarketSnapshot).toHaveBeenCalledWith('SOLUSDT', '5m');
      expect(bridge.subscribeFuturesMarket).toHaveBeenCalledWith('SOLUSDT', '5m');
    });
    expect(screen.getByRole('tab', { name: '5m' })).toHaveClass('active');

    const snapshotCallsAfterSelect = (bridge.getFuturesMarketSnapshot as ReturnType<typeof vi.fn>).mock.calls.length;

    // Switch through all main tabs just like Journey #12: 跟单交易 -> 数据与异动 -> 广场 -> AI 策略 -> 合约
    await user.click(screen.getByRole('button', { name: '跟单交易' }));
    expect(await screen.findByText('合约跟单交易')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '数据与异动' }));
    expect(await screen.findByText(/50x 空单强平磁吸带/)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '广场' }));
    expect((await screen.findAllByText('首席操盘手')).length).toBeGreaterThan(0);

    await user.click(screen.getByRole('button', { name: 'AI 策略' }));
    expect(await screen.findByText(/AI 量化回测 · 模拟盘 · 币安测试网 \(Testnet\) 自动托管/)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '拉取币安实盘 K 线并对比 6 套策略' }));
    expect(await screen.findByText('高爆仓风险')).toBeInTheDocument();

    // Return to 合约: 5m interval and SOLUSDT must be preserved without reverting to 15m or refetching fresh cache
    await user.click(screen.getByRole('button', { name: '合约' }));
    expect(screen.getByRole('tab', { name: '5m' })).toHaveClass('active');
    expect(screen.getByRole('tab', { name: '15m' })).not.toHaveClass('active');
    expect(screen.getByRole('combobox', { name: '切换合约交易对' })).toHaveValue('SOLUSDT');
    expect(
      (bridge.getFuturesMarketSnapshot as ReturnType<typeof vi.fn>).mock.calls.slice(snapshotCallsAfterSelect),
    ).toEqual([]);

    // Switch back to AI 策略: previously computed backtest comparison remains visible immediately
    await user.click(screen.getByRole('button', { name: 'AI 策略' }));
    expect(screen.getByText('高爆仓风险')).toBeInTheDocument();
  }, 15000);

  it('coalesces rapid onFuturesTradeTick bursts while updating leading tick immediately and flushing trailing price (#98)', async () => {
    let tradeListener: ((tr: { id: number; symbol: string; price: number; qty: number; is_buyer_maker: boolean; timestamp_ms: number }) => void) | null = null;
    const bridge = createMockBridge({
      getInitialTicks: vi.fn().mockResolvedValue([]),
      onFuturesTradeTick: vi.fn().mockImplementation((cb) => {
        tradeListener = cb;
        return Promise.resolve(() => {});
      }),
    });

    render(<App bridge={bridge} />);
    expect((await screen.findAllByText('96,420.5')).length).toBeGreaterThan(0);

    // Leading tick updates immediately
    act(() => {
      tradeListener?.({
        id: 1001,
        symbol: 'BTCUSDT',
        price: 96500.0,
        qty: 0.1,
        is_buyer_maker: false,
        timestamp_ms: 1796451806000,
      });
    });
    expect((await screen.findAllByText('96,500.0')).length).toBeGreaterThan(0);

    // Rapid burst within throttle window does not immediately render intermediate ticks, then flushes final price
    act(() => {
      for (let i = 1; i <= 10; i += 1) {
        tradeListener?.({
          id: 1001 + i,
          symbol: 'BTCUSDT',
          price: 96500.0 + i,
          qty: 0.1,
          is_buyer_maker: false,
          timestamp_ms: 1796451806000 + i,
        });
      }
    });
    expect(screen.queryAllByText('96,510.0')).toHaveLength(0);

    await waitFor(
      () => {
        expect(screen.getAllByText('96,510.0').length).toBeGreaterThan(0);
      },
      { timeout: 1000 },
    );
  });

  it('prevents cross-symbol cache corruption on pending switch and protects AutoStrategyView drafts against stale mount fetches (#98)', async () => {
    const user = userEvent.setup();
    let resolveSolSnap!: (val: Awaited<ReturnType<BcmBridge['getFuturesMarketSnapshot']>>) => void;
    let strategyCallIdx = 0;
    let resolveSecondStrategy!: (val: Awaited<ReturnType<BcmBridge['getStrategyState']>>) => void;

    const baseBridge = createMockBridge();
    const bridge = createMockBridge({
      getFuturesMarketSnapshot: vi.fn().mockImplementation((symbol: string, interval: string) => {
        if (symbol === 'SOLUSDT') {
          return new Promise((resolve) => {
            resolveSolSnap = resolve;
          });
        }
        return baseBridge.getFuturesMarketSnapshot(symbol, interval);
      }),
      getStrategyState: vi.fn().mockImplementation(() => {
        strategyCallIdx += 1;
        if (strategyCallIdx === 2) {
          return new Promise((resolve) => {
            resolveSecondStrategy = resolve;
          });
        }
        return baseBridge.getStrategyState();
      }),
    });

    render(<App bridge={bridge} />);
    await waitFor(() => {
      expect(bridge.getFuturesMarketSnapshot).toHaveBeenCalledWith('BTCUSDT', '15m');
    });
    expect(await screen.findByText('数量(BTC)')).toBeInTheDocument();

    // Switch to SOLUSDT (snapshot stays in flight), then immediately switch to AI 策略
    await user.click(screen.getByRole('button', { name: /SOLUSDT/ }));
    await user.click(screen.getByRole('button', { name: 'AI 策略' }));
    expect(await screen.findByText(/AI 量化回测 · 模拟盘 · 币安测试网 \(Testnet\) 自动托管/)).toBeInTheDocument();

    // Return to 合约 and switch back to BTCUSDT: BTCUSDT cache must still have BTC spec/precision
    await user.click(screen.getByRole('button', { name: '合约' }));
    await user.click(screen.getByRole('button', { name: /BTCUSDT/ }));
    expect(await screen.findByText('数量(BTC)')).toBeInTheDocument();

    // Clean up pending SOLUSDT promise
    await act(async () => {
      resolveSolSnap?.({
        symbol: 'SOLUSDT',
        interval: '15m',
        spec: {
          symbol: 'SOLUSDT',
          base_asset: 'SOL',
          quote_asset: 'USDT',
          tick_size: 0.01,
          step_size: 1,
          min_qty: 1,
          min_notional: 5,
          price_precision: 2,
          quantity_precision: 0,
        },
        klines: [],
        depth: { symbol: 'SOLUSDT', asks: [], bids: [], updated_at_ms: 1 },
        recent_trades: [],
        fetched_at_ms: 1,
      });
    });

    // Return to AI 策略 (initialCache hydrates immediately; 2nd getStrategyState is pending)
    await user.click(screen.getByRole('button', { name: 'AI 策略' }));
    const presetSelect = (await screen.findByLabelText('主执行策略预设')) as HTMLSelectElement;
    const capInput = screen.getByLabelText('重置模拟盘本金') as HTMLInputElement;
    await user.selectOptions(presetSelect, 'TrendBreakout');
    await user.clear(capInput);
    await user.type(capInput, '5000');

    // Stale mount getStrategyState resolves afterward and MUST NOT clobber edited preset/capital
    const freshStrategy = await baseBridge.getStrategyState();
    await act(async () => {
      resolveSecondStrategy?.(freshStrategy);
    });
    expect(presetSelect.value).toBe('TrendBreakout');
    expect(capInput.value).toBe('5000');
  }, 15000);

  it('toggles theme immediately without waiting on slow saveSettings or slow startup derivatives overview, and prevents duplicate network probes', async () => {
    const user = userEvent.setup();
    let resolveSave!: () => void;
    let resolveDeriv!: (v: never) => void;
    let resolveProbe!: (v: Array<{ base_url: string; latency_ms: number | null; healthy: boolean; via_proxy: boolean; last_error: string | null }>) => void;

    const bridge = createMockBridge({
      getSettings: vi.fn().mockResolvedValue({
        theme: 'Light',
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
      }),
      getDerivativesOverview: vi.fn().mockImplementation(
        () =>
          new Promise((resolve) => {
            resolveDeriv = resolve as typeof resolveDeriv;
          }),
      ),
      saveSettings: vi.fn().mockImplementation(
        () =>
          new Promise<void>((resolve) => {
            resolveSave = resolve;
          }),
      ),
      probeEndpoints: vi.fn().mockImplementation(
        () =>
          new Promise((resolve) => {
            resolveProbe = resolve;
          }),
      ),
    });

    document.documentElement.setAttribute('data-theme', 'dark');
    render(<App bridge={bridge} />);

    // 1) Startup getSettings() hydrates 'light' theme immediately even while getDerivativesOverview is still pending
    await waitFor(() => {
      expect(document.documentElement.getAttribute('data-theme')).toBe('light');
    });

    // 2) Clicking theme toggle flips data-theme immediately BEFORE saveSettings resolves,
    //    and rapid second click toggles back cleanly using latest ref state
    const themeBtn = screen.getByRole('button', { name: /切换主题/ });
    await user.click(themeBtn);
    expect(document.documentElement.getAttribute('data-theme')).toBe('dark');
    expect(bridge.saveSettings).toHaveBeenCalledWith(expect.objectContaining({ theme: 'Dark' }));

    await user.click(themeBtn);
    expect(document.documentElement.getAttribute('data-theme')).toBe('light');
    expect(bridge.saveSettings).toHaveBeenLastCalledWith(expect.objectContaining({ theme: 'Light' }));

    resolveSave();
    void resolveDeriv;

    // 3) Network probe button disables while in-flight and ignores duplicate clicks
    await user.click(screen.getByRole('button', { name: '系统设置（通知、网络代理、只读 API 与版本更新）' }));
    await user.click(screen.getByRole('tab', { name: '免梯网络' }));
    const probeBtn = screen.getByRole('button', { name: '立即测速' });
    await user.click(probeBtn);
    const probingBtn = screen.getByRole('button', { name: '测速中...' });
    expect(probingBtn).toBeDisabled();
    await user.click(probingBtn);
    expect(bridge.probeEndpoints).toHaveBeenCalledTimes(1);

    resolveProbe([
      {
        base_url: 'https://fapi.binance.com',
        latency_ms: 18,
        healthy: true,
        via_proxy: false,
        last_error: null,
      },
    ]);
    expect(await screen.findByText('18 ms')).toBeInTheDocument();
  });

  it('does not overwrite user theme toggle or saved settings when delayed startup getSettings resolves later, syncs #alert-overlay, and handles rapid drawer edits safely', async () => {
    const user = userEvent.setup();
    let resolveGetSettings!: (s: Awaited<ReturnType<BcmBridge['getSettings']>>) => void;

    const bridge = createMockBridge({
      getSettings: vi.fn().mockImplementation(
        () =>
          new Promise((resolve) => {
            resolveGetSettings = resolve;
          }),
      ),
    });

    document.documentElement.setAttribute('data-theme', 'dark');
    render(<App bridge={bridge} />);

    // Toggle theme BEFORE getSettings() resolves: UI switches immediately, and saveSettings is NOT called with INITIAL_SETTINGS
    const themeBtn = await screen.findByRole('button', { name: /切换主题/ });
    await user.click(themeBtn);
    expect(document.documentElement.getAttribute('data-theme')).toBe('light');
    expect(bridge.saveSettings).not.toHaveBeenCalled();

    // Once real user settings hydrate, pending theme override merges with saved fields (preserving voice/feishu/cooldown/proxy)
    await act(async () => {
      resolveGetSettings({
        theme: 'Dark',
        proxy_mode: { kind: 'system_proxy' },
        phone_cooldown_secs: 180,
        tts_enabled: false,
        popup_enabled: false,
        feishu_enabled: true,
        wechat_pushplus_enabled: false,
        wxpusher_enabled: false,
        voice_phone_provider: 'Miaotixing',
        voice_phone_enabled: true,
        personal_readonly_api_enabled: false,
      });
    });

    expect(document.documentElement.getAttribute('data-theme')).toBe('light');
    expect(bridge.saveSettings).toHaveBeenCalledWith(
      expect.objectContaining({
        theme: 'Light',
        proxy_mode: { kind: 'system_proxy' },
        phone_cooldown_secs: 180,
        feishu_enabled: true,
        voice_phone_enabled: true,
        voice_phone_provider: 'Miaotixing',
      }),
    );

    // Drawer failure is surfaced in feedback banner instead of unhandled rejection
    bridge.saveSettings = vi.fn().mockRejectedValueOnce(new Error('invalid custom proxy url'));
    await user.click(screen.getByRole('button', { name: '系统设置（通知、网络代理、只读 API 与版本更新）' }));
    await user.click(await screen.findByLabelText('声音与语音播报'));
    expect(await screen.findByText(/保存配置失败/)).toBeInTheDocument();
  });

  it('syncs #alert-overlay theme on settings-updated event', async () => {
    let settingsCb: ((s: Awaited<ReturnType<BcmBridge['getSettings']>>) => void) | undefined;
    const origHash = window.location.hash;
    window.location.hash = '#alert-overlay';

    try {
      const bridge = createMockBridge({
        onSettingsUpdated: vi.fn().mockImplementation(async (cb) => {
          settingsCb = cb;
          return () => {};
        }),
      });
      document.documentElement.setAttribute('data-theme', 'dark');
      render(<AlertOverlayApp bridge={bridge} />);

      await waitFor(() => {
        expect(settingsCb).toBeDefined();
      });

      await act(async () => {
        settingsCb?.({
          theme: 'Light',
          proxy_mode: { kind: 'direct_first_auto' },
          phone_cooldown_secs: 300,
          tts_enabled: true,
          popup_enabled: true,
          feishu_enabled: false,
          wechat_pushplus_enabled: false,
          wxpusher_enabled: false,
          voice_phone_provider: 'PushPlusVoice',
          voice_phone_enabled: false,
          personal_readonly_api_enabled: false,
        });
      });

      expect(document.documentElement.getAttribute('data-theme')).toBe('light');
    } finally {
      window.location.hash = origHash;
    }
  });

  it('hydrates cached Square posts from SQLite when switching to 广场 after startup pre-warm populates storage', async () => {
    const user = userEvent.setup();
    const warmedPost = {
      id: 'warmed-sq-106',
      card_type: 'BUZZ_SHORT',
      is_long_article: false,
      title: null,
      body: '启动预热写入 SQLite 的广场快讯 $BTCUSDT',
      author_id: 'uid-warm-106',
      username: 'warm_sq',
      author_name: '预热信号源',
      author_avatar: null,
      author_verified: true,
      author_verification_type: 1,
      published_at_sec: 1796538800,
      images: [],
      coin_tags: [
        {
          code: 'BTC',
          futures_symbol: 'BTCUSDT',
          price: '96500',
          price_change_pct: 2.1,
          logo_url: null,
        },
      ],
      hashtags: [],
      futures_share: null,
      quote_post: null,
      like_count: 12,
      comment_count: 2,
      quote_count: 0,
      share_count: 0,
      view_count: 320,
      web_link: null,
    };

    let resolveDeriv!: (v: null) => void;
    const deferredDeriv = new Promise<null>((r) => {
      resolveDeriv = r;
    });
    const pendingFeed = new Promise<never>(() => {});
    const listCachedSquarePosts = vi
      .fn()
      .mockResolvedValueOnce([])
      .mockResolvedValue([warmedPost]);

    const bridge = createMockBridge({
      listCachedSquarePosts,
      getDerivativesOverview: vi.fn().mockReturnValue(deferredDeriv),
      querySquareFeed: vi.fn().mockReturnValue(pendingFeed),
    });

    render(<App bridge={bridge} />);
    await screen.findByText('合约');

    await user.click(screen.getByRole('button', { name: '广场' }));

    expect(await screen.findByText(/启动预热写入 SQLite 的广场快讯 \$BTCUSDT/)).toBeInTheDocument();
    expect(document.querySelectorAll('.sq-post-card').length).toBe(1);

    // Late-resolving startup Promise.all must NOT overwrite newly hydrated cachedSquarePosts with stale []
    await act(async () => {
      resolveDeriv(null);
    });
    expect(screen.getByText(/启动预热写入 SQLite 的广场快讯 \$BTCUSDT/)).toBeInTheDocument();
    expect(document.querySelectorAll('.sq-post-card').length).toBe(1);
  });

  it('displays validation error feedback when saving insecure remote Feishu webhook URL is rejected', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge({
      saveSecret: vi
        .fn()
        .mockRejectedValue(new Error('feishu_webhook_url 非本地回环地址仅允许使用 https:// 协议')),
    });
    render(<App bridge={bridge} />);

    await user.click(await screen.findByRole('button', { name: /系统设置.*网络/ }));
    const feishuInput = screen.getByPlaceholderText('飞书 Webhook 地址');
    await user.type(feishuInput, 'http://open.feishu.cn/open-apis/bot/v2/hook/abc');
    await user.click(screen.getByRole('button', { name: '保存飞书配置' }));

    expect(
      await screen.findByText(/保存飞书 Webhook 失败：.*https:\/\//),
    ).toBeInTheDocument();
  }, 15000);

  it('shows temporary benchmark trader overlay on Futures chart when jumping from unmonitored LeadTraderDetailView (#131)', async () => {
    const user = userEvent.setup();
    const baseBridge = createMockBridge();
    const baseSnap = await baseBridge.getTraderSnapshot('5108371059752839168', '30D');
    const unwatchedSnap = {
      ...baseSnap,
      nickname: '鎏渊',
      positions: [
        {
          symbol: 'BTCUSDT',
          side: 'Long' as const,
          qty: 0.4,
          entry_price: 96100,
          mark_price: 96420.5,
          unrealized_pnl: 128.2,
          roe_pct: 7.9,
          leverage: 24,
          leverage_inferred: true,
          is_hidden_penetrated: false,
        },
      ],
    };

    const bridge = createMockBridge({
      listWatchedTraders: vi.fn().mockResolvedValue([]),
      getCachedTraderSnapshots: vi.fn().mockResolvedValue([]),
      getTraderSnapshot: vi.fn().mockResolvedValue(unwatchedSnap),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '跟单交易' }));
    const detailBtns = await screen.findAllByRole('button', { name: /^穿透详情/ });
    await user.click(detailBtns[0]);
    const jumpBtn = await screen.findByRole('button', { name: /在合约K线叠图与算仓查看/ });
    await user.click(jumpBtn);
    expect(await screen.findByLabelText('带单员均价与强平线')).toBeChecked();

    expect(await screen.findByText(/临时对标/)).toBeInTheDocument();
    expect(screen.getByText(/均价 96,100\.0/)).toBeInTheDocument();
    expect(screen.queryByText(/当前暂无 BTCUSDT 持仓/)).not.toBeInTheDocument();
  }, 15000);

  it('blocks empty secret saves, adds WxPusher test and read-only API hints (#144)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge({
      testChannel: vi.fn().mockResolvedValue({ ok: true, message: 'WxPusher 测试已发送' }),
    });
    render(<App bridge={bridge} />);

    await user.click(await screen.findByRole('button', { name: /系统设置.*网络/ }));
    expect(await screen.findByRole('dialog', { name: '通知与网络配置抽屉' })).toBeInTheDocument();

    // 1) Empty and whitespace-only submits on all channels must NOT call saveSecret or falsely report success
    await user.type(screen.getByPlaceholderText('输入 PushPlus Token'), '   ');
    await user.click(screen.getByRole('button', { name: '保存 PushPlus 密钥' }));
    expect(bridge.saveSecret).not.toHaveBeenCalled();
    expect(screen.queryByText(/已通过.*保存/)).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '保存喵提醒密钥' }));
    expect(bridge.saveSecret).not.toHaveBeenCalled();
    expect(screen.queryByText(/喵提醒 ID 已加密保存/)).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '保存飞书配置' }));
    expect(bridge.saveSecret).not.toHaveBeenCalled();
    expect(screen.queryByText(/飞书机器人 Webhook 已加密保存/)).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '保存 WxPusher 配置' }));
    expect(bridge.saveSecret).not.toHaveBeenCalled();
    expect(screen.queryByText(/WxPusher 配置已加密保存/)).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '保存 CoinGlass 密钥' }));
    expect(bridge.saveSecret).not.toHaveBeenCalled();
    expect(screen.queryByText(/CoinGlass Open API Key 已通过/)).not.toBeInTheDocument();

    // 2) Beginner hints explain non-phone Miaotixing code
    expect(screen.getByText(/非手机号/)).toBeInTheDocument();

    // 3) WxPusher test button stays disabled on partial save and enables once both AppToken & UID are saved
    const wxTestBtn = screen.getByRole('button', { name: '发送 WxPusher 测试' });
    expect(wxTestBtn).toBeDisabled();
    vi.mocked(bridge.getSecretStatus).mockResolvedValueOnce({
      ...(await bridge.getSecretStatus()),
      has_wxpusher_app_token: true,
      wxpusher_app_token_masked: 'AT_****1234',
    });
    await user.type(screen.getByPlaceholderText('输入 WxPusher 应用令牌'), 'AT_test_token_1234');
    await user.click(screen.getByRole('button', { name: '保存 WxPusher 配置' }));
    expect(await screen.findByText(/请继续补充 UID 后即可测试/)).toBeInTheDocument();
    expect(wxTestBtn).toBeDisabled();

    vi.mocked(bridge.getSecretStatus).mockResolvedValue({
      ...(await bridge.getSecretStatus()),
      has_wxpusher_app_token: true,
      has_wxpusher_uid: true,
      wxpusher_app_token_masked: 'AT_****1234',
      wxpusher_uid_masked: 'UID_****5678',
    });
    await user.type(screen.getByPlaceholderText('输入 WxPusher 用户 UID'), 'UID_test_5678');
    await user.click(screen.getByRole('button', { name: '保存 WxPusher 配置' }));
    await waitFor(() => {
      expect(bridge.saveSecret).toHaveBeenCalledWith('wxpusher_app_token', 'AT_test_token_1234');
      expect(bridge.saveSecret).toHaveBeenCalledWith('wxpusher_uid', 'UID_test_5678');
    });
    expect(wxTestBtn).toBeEnabled();
    await user.click(wxTestBtn);
    expect(bridge.testChannel).toHaveBeenCalledWith('WechatWxPusher');

    // 4) Read-only API tab blocks empty submit, shows permissions hint & disabled reason for 测试只读连接
    await user.click(screen.getByRole('tab', { name: '只读 API 对照' }));
    expect(screen.getByText(/切勿勾选“允许合约”/)).toBeInTheDocument();
    const saveCallsBeforeRo = vi.mocked(bridge.saveSecret).mock.calls.length;
    await user.click(screen.getByRole('button', { name: '保存只读 API 密钥' }));
    expect(vi.mocked(bridge.saveSecret).mock.calls.length).toBe(saveCallsBeforeRo);
    expect(screen.getByText('请输入只读 Binance API Key 或 Secret 后再保存')).toBeInTheDocument();
    const testReadOnlyBtn = screen.getByRole('button', { name: '测试只读连接' });
    expect(testReadOnlyBtn).toBeDisabled();
    expect(testReadOnlyBtn).toHaveAttribute('title');
    expect(screen.getByText(/前置提示：请先在上方保存 Binance 只读 API/)).toBeInTheDocument();

    // 5) Explicit clear button requires 2-step confirmation and clears WxPusher when configured
    await user.click(screen.getByRole('tab', { name: '通知与电话' }));
    const clearWxBtn = screen.getByRole('button', { name: '清除 WxPusher 配置' });
    await user.click(clearWxBtn);
    await user.click(screen.getByRole('button', { name: '确认清除 WxPusher 配置' }));
    await waitFor(() => {
      expect(bridge.saveSecret).toHaveBeenCalledWith('wxpusher_app_token', '');
      expect(bridge.saveSecret).toHaveBeenCalledWith('wxpusher_uid', '');
    });

    // 6) Sibling AutoStrategyView empty secret submit must NOT claim saved
    await user.click(screen.getByRole('button', { name: '关闭' }));
    await user.click(screen.getByRole('button', { name: 'AI 策略' }));
    await user.click(await screen.findByRole('button', { name: '配置 Testnet API 与 AI 过滤' }));
    const saveCallsBeforeStrategy = vi.mocked(bridge.saveSecret).mock.calls.length;
    await user.click(screen.getByRole('button', { name: '保存加密密钥' }));
    expect(vi.mocked(bridge.saveSecret).mock.calls.length).toBe(saveCallsBeforeStrategy);
    expect(screen.queryByText('密钥已加密保存至本地密钥库')).not.toBeInTheDocument();
  }, 15000);

  it('shows honest unchecked update state and true app version instead of v0.1.0 when updateInfo is null (#144)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge({
      getRuntimeProfile: vi.fn().mockResolvedValue({
        profile: 'dogfood',
        sandbox: true,
        has_alert_overlay: false,
        app_version: '0.5.4',
        db_degraded: false,
      }),
      checkAppUpdate: vi.fn().mockResolvedValue({
        supported: true,
        update_available: false,
        current_version: '0.5.4',
        latest_version: null,
        release_notes: null,
        published_at: null,
        release_url: 'https://github.com/Aw999Lab/bcm-terminal/releases/latest',
      }),
    });
    render(<App bridge={bridge} />);

    await user.click(await screen.findByRole('button', { name: /系统设置.*网络/ }));
    await user.click(screen.getByRole('tab', { name: '版本更新' }));

    expect(screen.getByText(/当前版本 v0\.5\.4/)).toBeInTheDocument();
    expect(screen.queryByText(/当前版本 v0\.1\.0/)).not.toBeInTheDocument();
    expect(screen.queryByText(/当前已是最新版本/)).not.toBeInTheDocument();
    expect(screen.queryByText(/上方“检查更新”/)).not.toBeInTheDocument();
    expect(await screen.findByText(/尚未完成在线更新检查/)).toBeInTheDocument();
    expect(screen.getByText(/下方“检查更新”/)).toBeInTheDocument();

    // Manual 检查更新 in sandbox still works and updates status honestly
    await user.click(screen.getByRole('button', { name: '检查更新' }));
    expect(await screen.findByText(/当前已是最新版本/)).toBeInTheDocument();
    expect(screen.getByText(/下方“检查更新”/)).toBeInTheDocument();
  }, 15000);

  it('resets installing state, clears progress, and shows Chinese notice when installAppUpdate returns false (#231)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge({
      checkAppUpdate: vi.fn().mockResolvedValue({
        supported: true,
        update_available: true,
        current_version: '0.5.4',
        latest_version: '0.5.5',
        release_notes: '修复代理更新链路',
        published_at: '2026-12-08T12:00:00Z',
        release_url: 'https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.5',
      }),
      installAppUpdate: vi.fn().mockResolvedValue(false),
    });

    render(<App bridge={bridge} />);

    const updateBadge = await screen.findByRole('button', { name: '更新 v0.5.5' });
    await user.click(updateBadge);
    await user.click(await screen.findByRole('button', { name: '立即在线更新并重启' }));
    await user.click(await screen.findByRole('button', { name: '确认下载并安装' }));

    await waitFor(() => {
      expect(bridge.installAppUpdate).toHaveBeenCalledTimes(1);
    });

    expect(await screen.findByText(/当前暂无可安装的在线更新/)).toBeInTheDocument();
    expect(screen.queryByRole('progressbar')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '正在下载并安装...' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '检查更新' })).not.toBeDisabled();
    expect(screen.queryByRole('button', { name: '更新 v0.5.5' })).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '检查更新' }));
    await waitFor(() => {
      expect(bridge.checkAppUpdate).toHaveBeenCalledTimes(2);
    });
    expect(screen.queryByText(/当前暂无可安装的在线更新/)).not.toBeInTheDocument();
  }, 15000);

  it('keeps NotificationAndNetDrawer header and tab bar pinned with flex-shrink: 0 inside scrollable body (#160)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    await user.click(await screen.findByRole('button', { name: /系统设置.*网络/ }));
    const drawer = screen.getByRole('dialog', { name: '通知与网络配置抽屉' });
    const header = screen.getByText('通知电话与免梯网络中枢').parentElement as HTMLElement;
    const tabBar = drawer.querySelector('.bn-line-tabs') as HTMLElement;
    const body = drawer.querySelector('.bn-drawer-body') as HTMLElement;

    expect(header.style.flexShrink).toBe('0');
    expect(tabBar).not.toBeNull();
    expect(tabBar.style.flexShrink).toBe('0');
    expect(body).not.toBeNull();
    expect(body.parentElement).toBe(drawer);

    await user.click(screen.getByRole('tab', { name: '免梯网络' }));
    expect(screen.getByText('币安免梯子智能多域名连接策略')).toBeInTheDocument();
  });

  it('shows in-app demo SignalToast with guidance when popup_enabled is false, localizes channel names, and translates raw English errors (#145)', async () => {
    const user = userEvent.setup();
    let silentToastCb: Parameters<BcmBridge['onAlertToastSilentUpdate']>[0] | undefined;
    const demoAlertRecord = {
      event: {
        id: 'demo-145',
        category: 'SystemTest' as const,
        severity: 'CriticalPhone' as const,
        cooldown_key: 'DEMO:BTCUSDT',
        title: 'BTCUSDT 重点信号置顶与语音联动演示',
        summary: '带单员建仓 / 短线精灵急跌触发时将置顶弹出并按配置拨打国内直呼语音电话。',
        symbol: 'BTCUSDT',
        timestamp_ms: 1796426900000,
      },
      delivered_channels: [] as string[],
    };
    const bridge = createMockBridge({
      onAlertToastSilentUpdate: vi.fn().mockImplementation(async (cb) => {
        silentToastCb = cb;
        return () => {};
      }),
      listAlerts: vi
        .fn()
        .mockResolvedValueOnce([
          {
            event: {
              id: 'hist-enum-145',
              category: 'TraderAction',
              severity: 'CriticalPhone',
              cooldown_key: 'trader:145',
              title: '[鎏渊] BTCUSDT 历史多单信号',
              summary: '历史记录中含英文枚举通道名',
              symbol: 'BTCUSDT',
              timestamp_ms: 1796426800000,
            },
            delivered_channels: ['FeishuWebhook', 'VoicePhonePushPlus'],
          },
        ])
        .mockResolvedValue([
          demoAlertRecord,
          {
            event: {
              id: 'hist-enum-145',
              category: 'TraderAction',
              severity: 'CriticalPhone',
              cooldown_key: 'trader:145',
              title: '[鎏渊] BTCUSDT 历史多单信号',
              summary: '历史记录中含英文枚举通道名',
              symbol: 'BTCUSDT',
              timestamp_ms: 1796426800000,
            },
            delivered_channels: ['FeishuWebhook', 'VoicePhonePushPlus'],
          },
        ]),
      probeEndpoints: vi.fn().mockResolvedValue([
        {
          base_url: 'https://fapi.binance.com',
          latency_ms: null,
          healthy: false,
          via_proxy: false,
          last_error: 'region or firewall blocked: HTTP 451',
        },
      ]),
    });

    render(<App bridge={bridge} />);

    // Existing alert log should localize legacy English channel enum names
    await user.click(await screen.findByRole('tab', { name: /最近信号与电话触发日志/ }));
    expect(await screen.findByText('飞书卡片、PushPlus 语音电话')).toBeInTheDocument();
    expect(screen.queryByText(/FeishuWebhook/)).not.toBeInTheDocument();

    // Clicking "模拟信号弹窗" inside Settings drawer while popup_enabled is false must show in-app demo toast + hint
    await user.click(screen.getByRole('button', { name: '系统设置（通知、网络代理、只读 API 与版本更新）' }));
    await user.click(await screen.findByRole('button', { name: '模拟信号弹窗' }));
    const toast = await screen.findByRole('alert');
    expect(toast).toHaveTextContent('BTCUSDT 重点信号置顶与语音联动演示');
    expect(toast).toHaveTextContent('后台自动弹窗当前默认关闭，如需实盘自动弹窗可在右上角设置中开启');

    // Background silent updates must not overwrite an active explicit demo toast while popup_enabled is false
    await act(async () => {
      silentToastCb?.({
        id: 'silent-bg-145',
        category: 'TraderAction',
        severity: 'Important',
        cooldown_key: 'bg:145',
        title: '后台静默聚合事件不应覆盖演示卡',
        summary: '不应替换主动触发的演示卡片',
        symbol: 'ETHUSDT',
        timestamp_ms: 1796426901000,
      });
    });
    expect(screen.getByRole('alert')).toHaveTextContent('BTCUSDT 重点信号置顶与语音联动演示');
    expect(screen.queryByText('后台静默聚合事件不应覆盖演示卡')).not.toBeInTheDocument();

    // Demo row with empty delivered_channels must say "仅本地记录（弹窗已关闭）" instead of "本机置顶弹窗"
    expect(await screen.findByText('仅本地记录（弹窗已关闭）')).toBeInTheDocument();
    expect(screen.queryByText('本机置顶弹窗')).not.toBeInTheDocument();

    // Network diagnostics must render actionable Chinese guidance instead of raw "region or firewall blocked: HTTP 451"
    await user.click(await screen.findByRole('tab', { name: '免梯网络' }));
    await user.click(await screen.findByRole('button', { name: '立即测速' }));
    expect(await screen.findByText(/当前节点受地区或防火墙限制（HTTP 451）/)).toBeInTheDocument();
    expect(screen.queryByText(/region or firewall blocked/)).not.toBeInTheDocument();

    // Toggling popup_enabled on switches empty delivered_channels fallback to "本机置顶弹窗"
    await user.click(screen.getByRole('tab', { name: '通知与电话' }));
    await user.click(await screen.findByLabelText(/开启桌面信号弹窗/));
    await user.click(screen.getByRole('button', { name: '关闭' }));
    expect(await screen.findByText('本机置顶弹窗')).toBeInTheDocument();
  }, 15000);

  it('strictly filters Square feed by selected coin, deduplicates hot coin tags, and preserves filter context across K-line jump (#149)', async () => {
    const user = userEvent.setup();
    let livePostHandler: ((post: Awaited<ReturnType<BcmBridge['querySquareFeed']>>['posts'][number]) => void) | null = null;

    const zetaPost = {
      id: 'sq-zeta-149',
      card_type: 'BUZZ_SHORT',
      is_long_article: false,
      title: null,
      body: '#ZETA/USDT 短线放量，关注 $LUNC 联动',
      author_id: 'UID_ZETA',
      username: 'ZetaUser',
      author_name: 'Zeta作者',
      author_avatar: null,
      author_verified: false,
      author_verification_type: 0,
      published_at_sec: 1796539100,
      images: [],
      coin_tags: [
        { code: 'ZETA', futures_symbol: 'ZETAUSDT', price: '1.2', price_change_pct: 4.0, logo_url: null },
        { code: 'LUNC', futures_symbol: '1000LUNCUSDT', price: '0.00012', price_change_pct: 2.0, logo_url: null },
        { code: 'LUNC', futures_symbol: 'LUNCUSDT', price: null, price_change_pct: null, logo_url: null },
      ],
      hashtags: [],
      futures_share: null,
      quote_post: null,
      like_count: 10,
      comment_count: 2,
      quote_count: 0,
      share_count: 0,
      view_count: 100,
      web_link: null,
    };

    const btcPost = {
      ...zetaPost,
      id: 'sq-btc-149',
      body: '$BTC 突破关键阻力位',
      author_id: 'UID_BTC',
      username: 'BtcUser',
      author_name: 'BTC作者',
      published_at_sec: 1796539000,
      coin_tags: [
        { code: 'BTC', futures_symbol: 'BTCUSDT', price: '96500', price_change_pct: 2.5, logo_url: null },
      ],
    };

    const ethLivePost = {
      ...zetaPost,
      id: 'sq-eth-live-149',
      body: '$ETH 实时推送测试',
      author_id: 'UID_ETH',
      username: 'EthUser',
      author_name: 'ETH实时作者',
      published_at_sec: 1796539200,
      coin_tags: [
        { code: 'ETH', futures_symbol: 'ETHUSDT', price: '3600', price_change_pct: 1.5, logo_url: null },
      ],
    };

    const bridge = createMockBridge({
      listCachedSquarePosts: vi.fn().mockResolvedValue([zetaPost]),
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [zetaPost, btcPost],
        has_more: false,
        fetched_at_ms: 1796539150000,
      }),
      onSquareNewPost: vi.fn().mockImplementation(async (cb) => {
        livePostHandler = cb;
        return () => {};
      }),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '广场' }));
    expect(await screen.findByText(/#ZETA\/USDT/)).toBeInTheDocument();

    // Right sidebar "广场热议合约标的" must deduplicate $LUNC and not double-count feedPosts + cachedPosts
    const hotCard = screen.getByText('广场热议合约标的').closest('.ar-card');
    expect(hotCard).toBeTruthy();
    const luncButtons = Array.from(hotCard!.querySelectorAll('button')).filter((b) =>
      b.textContent?.includes('$LUNC'),
    );
    expect(luncButtons).toHaveLength(1);
    expect(luncButtons[0].textContent).toContain('(1)');

    // Select BTC coin filter from left sidebar: even if backend/liveNewPosts contain non-BTC posts, only BTC shows
    const leftNav = screen.getByRole('complementary', { name: '广场导航栏' });
    await user.click(within(leftNav).getByRole('button', { name: 'BTC' }));
    await act(async () => {
      livePostHandler?.(ethLivePost);
    });

    expect(await screen.findByText('发现广场 · $BTC')).toBeInTheDocument();
    expect(screen.getByText(/\$BTC 突破关键阻力位/)).toBeInTheDocument();
    expect(screen.queryByText(/#ZETA\/USDT/)).not.toBeInTheDocument();
    expect(screen.queryByText(/\$ETH 实时推送测试/)).not.toBeInTheDocument();

    // Jump to Futures K-line from the filtered BTC post, then return to 广场: BTC filter must remain intact
    await user.click(screen.getByRole('button', { name: /\$BTC.*K线→/ }));
    await waitFor(() => {
      expect(bridge.getFuturesMarketSnapshot).toHaveBeenCalledWith('BTCUSDT', '15m');
    });

    await user.click(screen.getByRole('button', { name: '广场' }));
    expect(await screen.findByText('发现广场 · $BTC')).toBeInTheDocument();
    expect(screen.getByText(/\$BTC 突破关键阻力位/)).toBeInTheDocument();
    expect(screen.queryByText(/#ZETA\/USDT/)).not.toBeInTheDocument();
  }, 15000);

  it('preserves multi-page Square context under StrictMode and closes mobile coin filters on tab switch (#149)', async () => {
    const user = userEvent.setup();
    const p1 = {
      id: 'sq-p1',
      card_type: 'BUZZ_SHORT',
      is_long_article: false,
      title: null,
      body: '$BTC 第一页动态',
      author_id: 'UID_1',
      username: 'u1',
      author_name: '作者1',
      author_avatar: null,
      author_verified: false,
      author_verification_type: 0,
      published_at_sec: 1796539000,
      images: [],
      coin_tags: [{ code: 'BTC', futures_symbol: 'BTCUSDT', price: '96000', price_change_pct: 1.2, logo_url: null }],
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
    const p2 = { ...p1, id: 'sq-p2', body: '$BTC 第二页动态', author_name: '作者2' };
    const bridge = createMockBridge({
      querySquareFeed: vi.fn().mockImplementation(async (q) => {
        if (q.page_index === 2) {
          return { posts: [p2], has_more: false, fetched_at_ms: 3 };
        }
        return { posts: [p1], has_more: true, fetched_at_ms: 1 };
      }),
    });

    render(
      <StrictMode>
        <App bridge={bridge} />
      </StrictMode>,
    );
    await user.click(await screen.findByRole('button', { name: '广场' }));
    expect(await screen.findByText(/\$BTC 第一页动态/)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '加载更多动态' }));
    expect(await screen.findByText(/\$BTC 第二页动态/)).toBeInTheDocument();

    // Jump to Futures K-line and return to 广场 under StrictMode: page 2 must remain preserved
    await user.click(screen.getAllByRole('button', { name: /\$BTC.*K线→/ })[0]);
    await user.click(screen.getByRole('button', { name: '广场' }));
    expect(await screen.findByText(/\$BTC 第二页动态/)).toBeInTheDocument();
    expect(screen.getByText(/\$BTC 第一页动态/)).toBeInTheDocument();

    // Opening mobile filters and switching to 新闻 must hide the filter drawer
    await user.click(screen.getByRole('button', { name: '展开币种筛选' }));
    expect(document.querySelector('.sq-mobile-filters.open')).toBeInTheDocument();
    await user.click(screen.getAllByRole('tab', { name: '新闻' })[0]);
    expect(document.querySelector('.sq-mobile-filters.open')).not.toBeInTheDocument();
  }, 15000);

  it('uses .bn-drawer-tabs without inline overflowX:auto, locks background scroll on open, and restores on close (#164)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    expect(document.documentElement.classList.contains('bn-drawer-open')).toBe(false);

    await user.click(await screen.findByRole('button', { name: /系统设置.*网络/ }));
    const drawer = await screen.findByRole('dialog', { name: '通知与网络配置抽屉' });
    const tabBar = drawer.querySelector('.bn-line-tabs') as HTMLElement;

    expect(tabBar).toHaveClass('bn-drawer-tabs');
    expect(tabBar.style.overflowX).toBe('');
    expect(tabBar.style.flexShrink).toBe('0');
    expect(document.documentElement.classList.contains('bn-drawer-open')).toBe(true);

    // Every sub-tab and probe button remains reachable
    await user.click(screen.getByRole('tab', { name: '免梯网络' }));
    expect(screen.getByText('币安免梯子智能多域名连接策略')).toBeInTheDocument();
    await user.click(screen.getByRole('tab', { name: '只读 API 对照' }));
    expect(screen.getByText(/可选个人只读 Binance API 持仓对照/)).toBeInTheDocument();
    await user.click(screen.getByRole('tab', { name: '版本更新' }));
    expect(screen.getByText('应用内安全签名在线更新')).toBeInTheDocument();

    // Closing drawer unlocks background scroll
    await user.click(screen.getByRole('button', { name: '关闭' }));
    expect(document.documentElement.classList.contains('bn-drawer-open')).toBe(false);
  }, 15000);

  it('keeps network latency column nowrap, stabilizes endpoint row order across re-probes, switches proxy non-blockingly, and closes drawer immediately (#158)', async () => {
    const user = userEvent.setup();
    let resolveSave1!: () => void;
    let resolveSave2!: () => void;
    let resolveProbe1!: (v: Array<{ base_url: string; latency_ms: number | null; healthy: boolean; via_proxy: boolean; last_error: string | null }>) => void;
    let resolveProbe2!: (v: Array<{ base_url: string; latency_ms: number | null; healthy: boolean; via_proxy: boolean; last_error: string | null }>) => void;
    let resolveProbe3!: (v: Array<{ base_url: string; latency_ms: number | null; healthy: boolean; via_proxy: boolean; last_error: string | null }>) => void;

    let saveCount = 0;
    let probeCount = 0;
    const bridge = createMockBridge({
      getEndpointHealth: vi.fn().mockResolvedValue([]),
      saveSettings: vi.fn().mockImplementation(() => {
        saveCount += 1;
        if (saveCount === 1) {
          return new Promise<void>((resolve) => {
            resolveSave1 = resolve;
          });
        }
        return new Promise<void>((resolve) => {
          resolveSave2 = resolve;
        });
      }),
      probeEndpoints: vi.fn().mockImplementation(() => {
        probeCount += 1;
        if (probeCount === 1) {
          return new Promise((resolve) => {
            resolveProbe1 = resolve;
          });
        }
        if (probeCount === 2) {
          return new Promise((resolve) => {
            resolveProbe2 = resolve;
          });
        }
        return new Promise((resolve) => {
          resolveProbe3 = resolve;
        });
      }),
    });

    render(<App bridge={bridge} />);

    await user.click(await screen.findByRole('button', { name: /系统设置.*网络/ }));
    await user.click(await screen.findByRole('tab', { name: '免梯网络' }));

    const drawer = screen.getByRole('dialog', { name: '通知与网络配置抽屉' });
    const table = drawer.querySelector('table.bn-tbl') as HTMLTableElement;
    expect(table).not.toBeNull();
    expect(table.classList.contains('bn-net-tbl')).toBe(true);

    const latencyHeader = within(table).getByRole('columnheader', { name: '延迟' });
    expect(latencyHeader.classList.contains('bn-net-col-latency')).toBe(true);
    expect(latencyHeader.style.whiteSpace).toBe('nowrap');

    // 1) Start first probe -> clear loading banner & disabled busy button
    await user.click(within(drawer).getByRole('button', { name: '立即测速' }));
    const probingBtn = within(drawer).getByRole('button', { name: '测速中...' });
    expect(probingBtn).toBeDisabled();
    expect(probingBtn).toHaveAttribute('aria-busy', 'true');
    expect(within(drawer).getByRole('status')).toHaveTextContent(/正在检测/);

    // Resolve with scrambled order (fapi -> info -> com)
    await act(async () => {
      resolveProbe1([
        { base_url: 'https://fapi.binance.com', latency_ms: 120, healthy: true, via_proxy: false, last_error: null },
        { base_url: 'https://www.binance.info', latency_ms: 45, healthy: true, via_proxy: false, last_error: null },
        { base_url: 'https://www.binance.com', latency_ms: 307, healthy: true, via_proxy: false, last_error: null },
      ]);
    });

    const getRowUrls = () =>
      Array.from(table.querySelectorAll('tbody tr')).map(
        (tr) => tr.querySelector('td > div')?.textContent?.trim() ?? tr.querySelector('td')?.textContent?.trim(),
      );

    expect(getRowUrls()).toEqual([
      'https://www.binance.com',
      'https://www.binance.info',
      'https://fapi.binance.com',
    ]);

    const firstLatencyCell = within(table).getByText('307 ms').closest('td') as HTMLTableCellElement;
    expect(firstLatencyCell.classList.contains('bn-net-col-latency')).toBe(true);
    expect(firstLatencyCell.style.whiteSpace).toBe('nowrap');

    // 2) Switch to system_proxy with pending saveSettings -> radio updates immediately (non-blocking)
    const systemProxyRadio = within(drawer).getByLabelText(/跟随本机系统代理/) as HTMLInputElement;
    const directFirstRadio = within(drawer).getByLabelText(/免梯直连优先/) as HTMLInputElement;
    await user.click(systemProxyRadio);
    expect(systemProxyRadio.checked).toBe(true);
    expect(directFirstRadio.checked).toBe(false);

    // Re-probe with another scrambled latency order (info -> com -> fapi)
    await user.click(within(drawer).getByRole('button', { name: '立即测速' }));
    await act(async () => {
      resolveProbe2([
        { base_url: 'https://www.binance.info', latency_ms: 22, healthy: true, via_proxy: true, last_error: null },
        { base_url: 'https://www.binance.com', latency_ms: 1638, healthy: true, via_proxy: true, last_error: null },
        { base_url: 'https://fapi.binance.com', latency_ms: 90, healthy: true, via_proxy: true, last_error: null },
      ]);
    });
    expect(getRowUrls()).toEqual([
      'https://www.binance.com',
      'https://www.binance.info',
      'https://fapi.binance.com',
    ]);

    // 3) Start an in-flight probe #3, switch back to direct_first_auto (pending saveSettings #2),
    //    verify stale probe #3 unlocks button & ignores late stale response, and clicking 关闭 closes immediately!
    await user.click(within(drawer).getByRole('button', { name: '立即测速' }));
    expect(within(drawer).getByRole('button', { name: '测速中...' })).toBeDisabled();

    await user.click(directFirstRadio);
    expect(directFirstRadio.checked).toBe(true);
    expect(within(drawer).getByRole('button', { name: '立即测速' })).not.toBeDisabled();

    await user.click(within(drawer).getByRole('button', { name: '关闭' }));
    expect(screen.queryByRole('dialog', { name: '通知与网络配置抽屉' })).not.toBeInTheDocument();

    await act(async () => {
      resolveProbe3([
        { base_url: 'https://www.binance.com', latency_ms: 9999, healthy: false, via_proxy: true, last_error: 'stale' },
      ]);
      resolveSave1();
      resolveSave2();
    });

    // Re-open drawer -> stale probe #3 must NOT have overwritten the table
    await user.click(screen.getByRole('button', { name: /系统设置.*网络/ }));
    await user.click(await screen.findByRole('tab', { name: '免梯网络' }));
    expect(screen.queryByText('9999 ms')).not.toBeInTheDocument();
  }, 15000);

  it('periodically refreshes FuturesWorkspaceView derivatives overview and responds to onDerivativesOverviewUpdated while staying on BTCUSDT (#171)', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      const baseOv = await createMockBridge().getDerivativesOverview('BTCUSDT', '5m');
      const refreshedOv = {
        ...baseOv,
        mark_price: 97_250.5,
        funding_rate_pct: 0.0312,
        current_oi_usdt: 5_480_000_000,
        fetched_at_ms: baseOv.fetched_at_ms + 15_000,
      };
      const pushedOv = {
        ...baseOv,
        mark_price: 97_500.0,
        funding_rate_pct: 0.0425,
        current_oi_usdt: 5_610_000_000,
        fetched_at_ms: baseOv.fetched_at_ms + 30_000,
      };

      const derivListeners: Array<(ov: typeof baseOv) => void> = [];
      const getDerivativesOverview = vi
        .fn()
        .mockResolvedValueOnce(baseOv) // Coalesced App startup + FuturesWorkspaceView initial load
        .mockResolvedValueOnce(refreshedOv); // Periodic refresh while staying on BTCUSDT

      const bridge = createMockBridge({
        getDerivativesOverview,
        onDerivativesOverviewUpdated: vi.fn().mockImplementation((cb) => {
          derivListeners.push(cb);
          return Promise.resolve(() => {});
        }),
      });

      render(<App bridge={bridge} />);
      expect((await screen.findAllByText('96,420.5')).length).toBeGreaterThan(0);
      expect(screen.getByText('$5.12B')).toBeInTheDocument();

      // Advance past periodic derivatives refresh interval without switching symbol
      await act(async () => {
        await vi.advanceTimersByTimeAsync(16_000);
      });

      await waitFor(() => {
        expect(getDerivativesOverview).toHaveBeenCalledTimes(2);
      });
      expect((await screen.findAllByText('97,250.5')).length).toBeGreaterThan(0);
      expect(screen.getByText('+0.0312%')).toBeInTheDocument();
      expect(screen.getByText('$5.48B')).toBeInTheDocument();

      // Background derivatives-overview-updated push also updates Futures header
      act(() => {
        for (const cb of derivListeners) {
          cb(pushedOv);
        }
      });
      expect((await screen.findAllByText('97,500.0')).length).toBeGreaterThan(0);
      expect(screen.getByText('+0.0425%')).toBeInTheDocument();
      expect(screen.getByText('$5.61B')).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  }, 15000);

  it('updates header mark price, funding rate, and liquidation bands live on onFuturesMarkPriceUpdate while isolating cross-symbol updates (#171)', async () => {
    let markPriceCb: ((upd: {
      symbol: string;
      mark_price: number;
      index_price: number;
      funding_rate_pct: number | null;
      next_funding_time_ms: number;
      event_time_ms: number;
    }) => void) | null = null;
    const derivListeners: Array<(ov: Awaited<ReturnType<BcmBridge['getDerivativesOverview']>>) => void> = [];
    const baseOv = await createMockBridge().getDerivativesOverview('BTCUSDT', '5m');

    const bridge = createMockBridge({
      onFuturesMarkPriceUpdate: vi.fn().mockImplementation((cb) => {
        markPriceCb = cb;
        return Promise.resolve(() => {});
      }),
      onDerivativesOverviewUpdated: vi.fn().mockImplementation((cb) => {
        derivListeners.push(cb);
        return Promise.resolve(() => {});
      }),
    });

    render(<App bridge={bridge} />);
    expect((await screen.findAllByText('96,420.5')).length).toBeGreaterThan(0);
    expect(screen.getByText('-0.0185%')).toBeInTheDocument();
    const liqCb171Early = screen.getByLabelText('8档清算磁吸带 (本地估算)') as HTMLInputElement;
    if (!liqCb171Early.checked) fireEvent.click(liqCb171Early);
    expect(screen.getByText(/97,960\.0/)).toBeInTheDocument();

    // Cross-symbol update for ETHUSDT must be ignored while viewing BTCUSDT
    act(() => {
      markPriceCb?.({
        symbol: 'ETHUSDT',
        mark_price: 3_510.25,
        index_price: 3_509.8,
        funding_rate_pct: 0.055,
        next_funding_time_ms: 1796457600000,
        event_time_ms: 1796451806000,
      });
    });
    expect(screen.queryByText('3,510.25')).not.toBeInTheDocument();
    expect(screen.getByText('-0.0185%')).toBeInTheDocument();

    const liqCb171 = screen.getByLabelText('8档清算磁吸带 (本地估算)') as HTMLInputElement;
    if (!liqCb171.checked) fireEvent.click(liqCb171);

    // Live BTCUSDT markPriceUpdate updates header mark price, funding rate, and re-anchors liquidation bands
    act(() => {
      markPriceCb?.({
        symbol: 'BTCUSDT',
        mark_price: 97_000.0,
        index_price: 96_990.0,
        funding_rate_pct: 0.025,
        next_funding_time_ms: 1796457600000,
        event_time_ms: 1796451807000,
      });
    });

    expect((await screen.findAllByText('97,000.0')).length).toBeGreaterThan(0);
    expect(screen.getByText('+0.0250%')).toBeInTheDocument();
    // 50x short band: 97960 * (97000 / 96420.5) = 98548.8
    expect(screen.getByText(/98,548\.8/)).toBeInTheDocument();

    // A background REST/worker derivatives snapshot arriving immediately after WS update must update OI without regressing active live mark price
    act(() => {
      for (const cb of derivListeners) {
        cb({
          ...baseOv,
          mark_price: 96_480.0,
          funding_rate_pct: -0.01,
          current_oi_usdt: 5_330_000_000,
        });
      }
    });
    expect(screen.getByText('$5.33B')).toBeInTheDocument();
    expect((screen.getAllByText('97,000.0')).length).toBeGreaterThan(0);
    expect(screen.getByText('+0.0250%')).toBeInTheDocument();
  });

  it('formats Square comment timestamps in Simplified Chinese instead of raw English "1 hrs ago" (#181)', async () => {
    const user = userEvent.setup();
    const nowMs = Date.now();
    const bridge = createMockBridge({
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [
          {
            id: '396746889179367',
            card_type: 'BUZZ_SHORT',
            is_long_article: false,
            title: null,
            body: '想学功夫修炼仙术',
            author_id: 'author-181',
            username: 'xian_trader',
            author_name: '仙术交易员',
            author_avatar: null,
            author_verified: true,
            author_verification_type: 1,
            published_at_sec: Math.floor((nowMs - 3_600_000) / 1000),
            images: [],
            coin_tags: [],
            hashtags: [],
            futures_share: null,
            quote_post: null,
            like_count: 10,
            comment_count: 2,
            quote_count: 0,
            share_count: 0,
            view_count: 500,
            web_link: null,
          },
        ],
        has_more: false,
        fetched_at_ms: nowMs,
      }),
      getSquareComments: vi.fn().mockResolvedValue({
        post_id: '396746889179367',
        comments: [
          {
            comment_id: 'c-181-1',
            post_id: '396746889179367',
            square_uid: 'U181_1',
            nickname: '双子1',
            username: 'shuangzi1',
            avatar_url: null,
            verified_type: 0,
            comment: '支持一下',
            like_count: 1,
            reply_count: 0,
            is_author: false,
            is_pinned: false,
            is_ai_reply: false,
            comment_time_label: '1 hrs ago',
            comment_timestamp_ms: nowMs - 3_600_000,
            parent_comment_id: null,
            parent_display_name: null,
          },
          {
            comment_id: 'c-181-2',
            post_id: '396746889179367',
            square_uid: 'U181_2',
            nickname: '阿俊ou',
            username: 'ajunou',
            avatar_url: null,
            verified_type: 0,
            comment: '同感',
            like_count: 0,
            reply_count: 0,
            is_author: false,
            is_pinned: false,
            is_ai_reply: false,
            comment_time_label: '29 mins ago',
            comment_timestamp_ms: 0,
            parent_comment_id: null,
            parent_display_name: null,
          },
        ],
        has_more: false,
        page_index: 1,
      }),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '广场' }));

    const card = (await screen.findByText(/想学功夫修炼仙术/)).closest('article');
    expect(card).toBeTruthy();
    await user.click(card!);

    const commentsSection = await screen.findByLabelText('公开评论与回复区');
    await screen.findByText('双子1');

    expect(commentsSection.textContent).toContain('1小时前');
    expect(commentsSection.textContent).toContain('29分钟前');
    expect(commentsSection.textContent).not.toContain('1 hrs ago');
    expect(commentsSection.textContent).not.toContain('29 mins ago');
  }, 15000);

  it('does not save or probe unapplied custom proxy draft on radio select, keeps active strategy on probe until 应用 is clicked, and auto-probes with feedback on 应用 (#191)', async () => {
    const user = userEvent.setup();
    let currentProxyKind: 'direct_first_auto' | 'system_proxy' | 'custom_proxy' = 'direct_first_auto';
    let currentCustomUrl = '';
    const saveSettings = vi.fn().mockImplementation(async (next: Awaited<ReturnType<BcmBridge['getSettings']>>) => {
      currentProxyKind = next.proxy_mode.kind;
      currentCustomUrl = next.proxy_mode.kind === 'custom_proxy' ? next.proxy_mode.url : '';
    });
    const probeEndpoints = vi.fn().mockImplementation(async () => {
      const viaProxy = currentProxyKind !== 'direct_first_auto';
      return [
        {
          base_url: 'https://www.binance.com',
          latency_ms: currentProxyKind === 'custom_proxy' ? 18 : 42,
          healthy: true,
          via_proxy: viaProxy,
          last_error: null,
        },
        {
          base_url: 'https://www.binance.info',
          latency_ms: currentProxyKind === 'custom_proxy' ? 21 : 55,
          healthy: true,
          via_proxy: viaProxy,
          last_error: null,
        },
        {
          base_url: 'https://fapi.binance.com',
          latency_ms: currentProxyKind === 'custom_proxy' ? 15 : 31,
          healthy: true,
          via_proxy: viaProxy,
          last_error: null,
        },
      ];
    });

    const bridge = createMockBridge({
      getEndpointHealth: vi.fn().mockResolvedValue([]),
      saveSettings,
      probeEndpoints,
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: /系统设置.*网络/ }));
    await user.click(await screen.findByRole('tab', { name: '免梯网络' }));

    const drawer = screen.getByRole('dialog', { name: '通知与网络配置抽屉' });
    const customRadio = within(drawer).getByLabelText(/固定自定义代理地址/) as HTMLInputElement;
    const directRadio = within(drawer).getByLabelText(/免梯直连优先/) as HTMLInputElement;

    // 1) Clicking 固定自定义代理地址 only expands input + 应用 button without saving or switching to 7890
    await user.click(customRadio);
    expect(customRadio.checked).toBe(true);
    expect(directRadio.checked).toBe(false);
    const proxyInput = within(drawer).getByPlaceholderText(/127\.0\.0\.1:7890/) as HTMLInputElement;
    const applyBtn = within(drawer).getByRole('button', { name: '应用' });
    expect(proxyInput.value).toBe('http://127.0.0.1:7890');
    expect(applyBtn).toBeInTheDocument();
    expect(saveSettings).not.toHaveBeenCalled();

    // 2) Clicking 立即并发重测 before clicking 应用 probes using previous active strategy (direct_first_auto), NOT 7890, and warns clearly
    await user.click(within(drawer).getByRole('button', { name: '立即测速' }));
    expect(saveSettings).not.toHaveBeenCalled();
    expect(probeEndpoints).toHaveBeenCalledTimes(1);
    expect(await within(drawer).findByText(/尚未点击「应用」/)).toBeInTheDocument();
    expect(within(drawer).getAllByText('免梯直连').length).toBe(3);

    // 3) Switching back to direct_first_auto radio hides draft input without mutating saved settings
    await user.click(directRadio);
    expect(directRadio.checked).toBe(true);
    expect(within(drawer).queryByPlaceholderText(/127\.0\.0\.1:7890/)).not.toBeInTheDocument();
    expect(saveSettings).not.toHaveBeenCalled();

    // 4) Re-select 固定自定义代理地址, close without applying, and reopen -> radio resets to active strategy
    await user.click(within(drawer).getByLabelText(/固定自定义代理地址/));
    await user.click(within(drawer).getByRole('button', { name: '关闭' }));
    await user.click(screen.getByRole('button', { name: /系统设置.*网络/ }));
    await user.click(await screen.findByRole('tab', { name: '免梯网络' }));
    const reopenedDrawer = screen.getByRole('dialog', { name: '通知与网络配置抽屉' });
    expect(
      (within(reopenedDrawer).getByLabelText(/免梯直连优先/) as HTMLInputElement).checked,
    ).toBe(true);
    expect(within(reopenedDrawer).queryByPlaceholderText(/127\.0\.0\.1:7890/)).not.toBeInTheDocument();

    // 5) Select custom proxy, edit to 7897, click 应用 -> saves, auto-probes new proxy, and shows 已应用自定义代理 feedback
    await user.click(within(reopenedDrawer).getByLabelText(/固定自定义代理地址/));
    const input2 = within(reopenedDrawer).getByPlaceholderText(/127\.0\.0\.1:7890/) as HTMLInputElement;
    await user.clear(input2);
    await user.type(input2, '  http://127.0.0.1:7897  ');
    await user.click(within(reopenedDrawer).getByRole('button', { name: '应用' }));

    await waitFor(() => {
      expect(saveSettings).toHaveBeenCalledWith(
        expect.objectContaining({
          proxy_mode: { kind: 'custom_proxy', url: 'http://127.0.0.1:7897' },
        }),
      );
    });
    expect(currentCustomUrl).toBe('http://127.0.0.1:7897');
    await waitFor(() => {
      expect(probeEndpoints).toHaveBeenCalledTimes(2);
    });
    expect(await within(reopenedDrawer).findByText(/已应用自定义代理/)).toBeInTheDocument();
    expect(within(reopenedDrawer).getAllByText('代理连通').length).toBe(3);

    // 6) Editing an already-applied custom proxy URL without clicking 应用 also flags draft & keeps saved URL on probe
    await user.clear(input2);
    await user.type(input2, 'http://127.0.0.1:10808');
    await user.click(within(reopenedDrawer).getByRole('button', { name: '立即测速' }));
    expect(saveSettings).toHaveBeenCalledTimes(1);
    expect(probeEndpoints).toHaveBeenCalledTimes(3);
    expect(await within(reopenedDrawer).findByText(/尚未点击「应用」/)).toBeInTheDocument();
  }, 30000);

  it('rejects empty custom proxy URL on 应用 and handles slow save + auto-probe non-blockingly (#191)', async () => {
    const user = userEvent.setup();
    let resolveSave!: () => void;
    let resolveProbe!: (
      v: Array<{ base_url: string; latency_ms: number | null; healthy: boolean; via_proxy: boolean; last_error: string | null }>,
    ) => void;
    const saveSettings = vi.fn().mockImplementation(
      () =>
        new Promise<void>((resolve) => {
          resolveSave = resolve;
        }),
    );
    const probeEndpoints = vi.fn().mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveProbe = resolve;
        }),
    );

    const bridge = createMockBridge({
      getEndpointHealth: vi.fn().mockResolvedValue([]),
      saveSettings,
      probeEndpoints,
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: /系统设置.*网络/ }));
    await user.click(await screen.findByRole('tab', { name: '免梯网络' }));

    const drawer = screen.getByRole('dialog', { name: '通知与网络配置抽屉' });
    await user.click(within(drawer).getByLabelText('固定自定义代理地址'));
    const input = within(drawer).getByPlaceholderText(/127\.0\.0\.1:7890/);

    // Empty URL -> validation message, never calls saveSettings
    await user.clear(input);
    await user.click(within(drawer).getByRole('button', { name: '应用' }));
    expect(saveSettings).not.toHaveBeenCalled();
    expect(await within(drawer).findByText(/自定义代理地址不能为空/)).toBeInTheDocument();

    // Valid URL with slow save + slow auto-probe -> drawer closes non-blockingly
    await user.type(input, 'http://127.0.0.1:7897');
    await user.click(within(drawer).getByRole('button', { name: '应用' }));
    expect(saveSettings).toHaveBeenCalledTimes(1);
    expect(probeEndpoints).not.toHaveBeenCalled();

    await act(async () => {
      resolveSave();
    });

    await waitFor(() => {
      expect(probeEndpoints).toHaveBeenCalledTimes(1);
    });
    expect(await within(drawer).findByText(/已应用自定义代理/)).toBeInTheDocument();
    expect(within(drawer).getByRole('button', { name: '测速中...' })).toBeDisabled();

    // Drawer can close immediately even while auto-probe is still in flight
    await user.click(within(drawer).getByRole('button', { name: '关闭' }));
    expect(screen.queryByRole('dialog', { name: '通知与网络配置抽屉' })).not.toBeInTheDocument();

    await act(async () => {
      resolveProbe([
        { base_url: 'https://www.binance.com', latency_ms: 19, healthy: true, via_proxy: true, last_error: null },
      ]);
    });
  }, 15000);

  it('accepts socks5h:// custom proxy and surfaces undecryptable custom_proxy_url warning in drawer (#384)', async () => {
    const user = userEvent.setup();
    const saveSettings = vi.fn().mockResolvedValue(undefined);
    const getSecretStatus = vi
      .fn()
      .mockResolvedValueOnce({
        has_feishu_webhook: false,
        has_pushplus_token: false,
        has_wxpusher_app_token: false,
        has_wxpusher_uid: false,
        has_miaotixing_id: false,
        has_coinglass_api_key: false,
        has_binance_readonly_api_key: false,
        has_binance_readonly_api_secret: false,
        has_binance_testnet_api_key: false,
        has_binance_testnet_api_secret: false,
        has_ai_filter_api_key: false,
        feishu_webhook_masked: '<empty>',
        pushplus_token_masked: '<empty>',
        wxpusher_app_token_masked: '<empty>',
        wxpusher_uid_masked: '<empty>',
        miaotixing_id_masked: '<empty>',
        coinglass_api_key_masked: '<empty>',
        binance_readonly_api_key_masked: '<empty>',
        binance_readonly_api_secret_masked: '<empty>',
        binance_testnet_api_key_masked: '<empty>',
        binance_testnet_api_secret_masked: '<empty>',
        ai_filter_api_key_masked: '<empty>',
        secret_storage_backend: 'dpapi',
        undecryptable_keys: ['custom_proxy_url'],
      })
      .mockResolvedValue({
        has_feishu_webhook: false,
        has_pushplus_token: false,
        has_wxpusher_app_token: false,
        has_wxpusher_uid: false,
        has_miaotixing_id: false,
        has_coinglass_api_key: false,
        has_binance_readonly_api_key: false,
        has_binance_readonly_api_secret: false,
        has_binance_testnet_api_key: false,
        has_binance_testnet_api_secret: false,
        has_ai_filter_api_key: false,
        feishu_webhook_masked: '<empty>',
        pushplus_token_masked: '<empty>',
        wxpusher_app_token_masked: '<empty>',
        wxpusher_uid_masked: '<empty>',
        miaotixing_id_masked: '<empty>',
        coinglass_api_key_masked: '<empty>',
        binance_readonly_api_key_masked: '<empty>',
        binance_readonly_api_secret_masked: '<empty>',
        binance_testnet_api_key_masked: '<empty>',
        binance_testnet_api_secret_masked: '<empty>',
        ai_filter_api_key_masked: '<empty>',
        secret_storage_backend: 'dpapi',
      });
    const bridge = createMockBridge({
      getRuntimeProfile: vi.fn().mockResolvedValue({
        profile: null,
        sandbox: false,
        has_alert_overlay: true,
        app_version: '0.5.23',
        startup_warnings: [
          '自定义代理凭据密钥解密失败（failed to decrypt stored secret），已锁定保护原加密配置并阻断直连出网',
        ],
        db_degraded: false,
      }),
      getSettings: vi.fn().mockResolvedValue({
        popup_enabled: true,
        sound_enabled: true,
        phone_cooldown_secs: 300,
        voice_phone_provider: 'PushPlus',
        voice_phone_enabled: false,
        proxy_mode: { kind: 'custom_proxy', url: 'socks5h://***@proxy.example.com:1080' },
        theme: 'dark',
        personal_readonly_api_enabled: false,
      }),
      getSecretStatus,
      saveSettings,
    });

    render(<App bridge={bridge} />);
    expect(await screen.findByTestId('startup-recovery-banner')).toBeInTheDocument();
    await user.click(await screen.findByRole('button', { name: /系统设置.*网络/ }));
    await user.click(await screen.findByRole('tab', { name: '免梯网络' }));

    const drawer = screen.getByRole('dialog', { name: '通知与网络配置抽屉' });
    expect(await within(drawer).findByTestId('custom-proxy-decrypt-warning')).toBeInTheDocument();

    const input = within(drawer).getByLabelText('自定义代理地址');
    await user.clear(input);
    await user.type(input, 'socks5h://alice:pw@127.0.0.1:1080');
    await user.click(within(drawer).getByRole('button', { name: '应用' }));

    expect(saveSettings).toHaveBeenCalledWith(
      expect.objectContaining({
        proxy_mode: { kind: 'custom_proxy', url: 'socks5h://alice:pw@127.0.0.1:1080' },
      }),
    );
    await waitFor(() => {
      expect(within(drawer).queryByTestId('custom-proxy-decrypt-warning')).not.toBeInTheDocument();
    });
    expect(screen.queryByTestId('startup-recovery-banner')).not.toBeInTheDocument();
  }, 15000);

  it('syncs active Futures symbol to 数据与异动 when clicking 交易数据 or 全部异动 (#197)', async () => {
    const user = userEvent.setup();
    const baseBridge = createMockBridge();
    const btcOv = await baseBridge.getDerivativesOverview('BTCUSDT', '5m');
    const getDerivativesOverview = vi.fn().mockImplementation(async (sym: string, per: string) => {
      const symNorm = sym.toUpperCase();
      if (symNorm === 'ETHUSDT') {
        return {
          ...btcOv,
          symbol: 'ETHUSDT',
          period: per,
          mark_price: 3420.5,
          index_price: 3419.8,
          current_oi_usdt: 1_850_000_000,
        };
      }
      if (symNorm === 'SOLUSDT') {
        return {
          ...btcOv,
          symbol: 'SOLUSDT',
          period: per,
          mark_price: 185.2,
          index_price: 185.1,
          current_oi_usdt: 640_000_000,
        };
      }
      if (symNorm === 'XRPUSDT') {
        return {
          ...btcOv,
          symbol: 'XRPUSDT',
          period: per,
          mark_price: 2.35,
          index_price: 2.34,
          current_oi_usdt: 410_000_000,
        };
      }
      return { ...btcOv, symbol: symNorm, period: per };
    });

    const bridge = createMockBridge({ getDerivativesOverview });
    render(<App bridge={bridge} />);

    // 1) Visit 数据与异动 first while BTCUSDT is active
    await user.click(await screen.findByRole('button', { name: '数据与异动' }));
    expect(await screen.findByText('BTCUSDT 合约持仓量 (OI)')).toBeInTheDocument();
    const radarInitial = document.querySelector('.ar-container') as HTMLElement;
    expect(within(radarInitial).getByRole('button', { name: 'BTCUSDT' })).toHaveClass('active');

    // 2) Return to 合约, switch to ETHUSDT, and click 查看数据与异动 toolbar button
    await user.click(screen.getByRole('button', { name: '合约' }));
    await user.click(await screen.findByRole('button', { name: /ETHUSDT/ }));
    const futuresEth = document.querySelector('.futures-workspace') as HTMLElement;
    await user.click(await within(futuresEth).findByRole('button', { name: '查看数据与异动' }));

    expect(await screen.findByText('ETHUSDT 合约持仓量 (OI)')).toBeInTheDocument();
    expect((await screen.findAllByText('$1.85B')).length).toBeGreaterThanOrEqual(1);
    const radarAfterEth = document.querySelector('.ar-container') as HTMLElement;
    expect(within(radarAfterEth).getByRole('button', { name: 'ETHUSDT' })).toHaveClass('active');
    expect(within(radarAfterEth).getByRole('button', { name: 'BTCUSDT' })).not.toHaveClass('active');
    expect(bridge.getDerivativesOverview).toHaveBeenCalledWith('ETHUSDT', '5m');

    // Rule symbol form input also syncs to ETHUSDT
    await user.click(screen.getByRole('tab', { name: /电话预警与异动阈值/ }));
    expect(screen.getByPlaceholderText('BTCUSDT')).toHaveValue('ETHUSDT');
    await user.click(screen.getByRole('tab', { name: '衍生品与短线精灵同屏' }));

    // 3) Return to 合约, switch to SOLUSDT, and click sibling 全部异动
    await user.click(screen.getByRole('button', { name: '合约' }));
    await user.click(await screen.findByRole('button', { name: /SOLUSDT/ }));
    await user.click(await screen.findByRole('button', { name: '全部异动' }));

    expect(await screen.findByText('SOLUSDT 合约持仓量 (OI)')).toBeInTheDocument();
    expect((await screen.findAllByText('$640.00M')).length).toBeGreaterThanOrEqual(1);
    const radarAfterSol = document.querySelector('.ar-container') as HTMLElement;
    expect(within(radarAfterSol).getByRole('button', { name: 'SOLUSDT' })).toHaveClass('active');
    expect(bridge.getDerivativesOverview).toHaveBeenCalledWith('SOLUSDT', '5m');

    // 4) Switching symbol inside 数据与异动 (DOGEUSDT) persists across top-nav visit to 跟单交易 -> 数据与异动
    await user.click(within(radarAfterSol).getByRole('button', { name: 'DOGEUSDT' }));
    expect(await screen.findByText('DOGEUSDT 合约持仓量 (OI)')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '跟单交易' }));
    expect(await screen.findByText('合约跟单交易')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '数据与异动' }));
    expect(await screen.findByText('DOGEUSDT 合约持仓量 (OI)')).toBeInTheDocument();

    // 5) Non-quick symbol (XRPUSDT) on 合约 also syncs when clicking 查看数据与异动 toolbar button
    await user.click(screen.getByRole('button', { name: '合约' }));
    await user.click(await screen.findByRole('button', { name: /XRPUSDT/ }));
    const futuresXrp = document.querySelector('.futures-workspace') as HTMLElement;
    await user.click(await within(futuresXrp).findByRole('button', { name: '查看数据与异动' }));
    expect(await screen.findByText('XRPUSDT 合约持仓量 (OI)')).toBeInTheDocument();
    expect((await screen.findAllByText('$410.00M')).length).toBeGreaterThanOrEqual(1);
    const radarAfterXrp = document.querySelector('.ar-container') as HTMLElement;
    expect(within(radarAfterXrp).getByRole('button', { name: 'BTCUSDT' })).not.toHaveClass('active');
    expect(bridge.getDerivativesOverview).toHaveBeenCalledWith('XRPUSDT', '5m');
  }, 30000);

  it('switches directly between Futures ? jargon HelpTips without closing the previous popover first (#195)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    const phoneBtn = await screen.findByRole('button', { name: '解释：语音电话防骚扰锁' });
    const coinglassBtn = screen.getByRole('button', { name: '解释：8档清算磁吸带' });
    const sizerBtn = screen.getByRole('button', { name: '解释：纯算仓辅助' });
    const levBtn = screen.getByRole('button', { name: '解释：全账户动态杠杆' });
    const liqCheckbox = screen.getByRole('checkbox', { name: /8档清算磁吸带/ }) as HTMLInputElement;
    const initialLiqChecked = liqCheckbox.checked;

    // 1. Open 语音电话防骚扰锁
    await user.click(phoneBtn);
    expect(screen.getAllByRole('tooltip')).toHaveLength(1);
    expect(screen.getByRole('tooltip')).toHaveTextContent('语音电话防骚扰锁');

    // 2. Directly click 8档清算磁吸带 without dismissing the first popover
    await user.click(coinglassBtn);
    expect(screen.getAllByRole('tooltip')).toHaveLength(1);
    expect(screen.getByRole('tooltip')).toHaveTextContent('8档清算磁吸带');
    expect(phoneBtn).toHaveAttribute('aria-expanded', 'false');
    expect(coinglassBtn).toHaveAttribute('aria-expanded', 'true');
    expect(liqCheckbox.checked).toBe(initialLiqChecked);

    // 3. Switch via direct click / keyboard activation without mousedown to 纯算仓辅助 and 全账户动态杠杆
    fireEvent.click(sizerBtn);
    expect(screen.getAllByRole('tooltip')).toHaveLength(1);
    expect(screen.getByRole('tooltip')).toHaveTextContent('纯算仓辅助');
    expect(coinglassBtn).toHaveAttribute('aria-expanded', 'false');

    await user.click(levBtn);
    expect(screen.getAllByRole('tooltip')).toHaveLength(1);
    expect(screen.getByRole('tooltip')).toHaveTextContent('全账户动态杠杆');
    expect(sizerBtn).toHaveAttribute('aria-expanded', 'false');
  }, 15000);

  it('keeps futures sym-header full-symbol title fallback for custom symbols and compact 资金费率(8h) with HelpTip (#194, #335)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    const baseSnapshot = bridge.getFuturesMarketSnapshot;
    bridge.getFuturesMarketSnapshot = vi.fn().mockImplementation(async (symbol: string, interval: string) => {
      const snap = await baseSnapshot(symbol, interval);
      if (symbol === '1000PEPEUSDT') {
        return {
          ...snap,
          spec: { ...snap.spec, base_asset: '1000PEPE', quote_asset: 'USDT' },
        };
      }
      return snap;
    });
    render(<App bridge={bridge} />);

    const selectEl = (await screen.findByRole('combobox', { name: '切换合约交易对' })) as HTMLSelectElement;
    expect(selectEl).toHaveAttribute('title', 'BTCUSDT');

    // Entering a long custom symbol updates the hover title fallback cleanly
    const symInput = screen.getByPlaceholderText('搜合约 SUIUSDT');
    await user.type(symInput, '1000PEPEUSDT{enter}');
    await waitFor(() => {
      expect(selectEl).toHaveAttribute('title', '1000PEPEUSDT');
    });

    const statsStrip = document.querySelector('.sym-header-stats') as HTMLElement | null;
    expect(statsStrip).toBeTruthy();
    expect(statsStrip?.querySelectorAll('.sym-stat').length).toBe(6);
    expect(await screen.findByText('资金费率(8h)')).toBeInTheDocument();
    expect(screen.getByText('标记价格')).toBeInTheDocument();

    const tipBtn = screen.getByRole('button', { name: '解释：语音电话防骚扰锁' });
    await user.click(tipBtn);
    expect(await screen.findByRole('tooltip')).toBeInTheDocument();

    // Order book and recent-trades headers keep single-line truncation protection and tooltips for 1000PEPE (#335)
    const obQtyHead = await screen.findByText('数量(1000PEPE)');
    expect(obQtyHead).toHaveAttribute('title', '数量(1000PEPE)');
    expect(obQtyHead.closest('.ob-head-row')).toBeInTheDocument();

    await user.click(screen.getByRole('tab', { name: '最新成交' }));
    const qtyHeads = await screen.findAllByText('数量(1000PEPE)');
    expect(qtyHeads).toHaveLength(2);
    expect(qtyHeads.some((el) => el.closest('.ob-head-row'))).toBe(true);
    const tradeQtyHead = qtyHeads.find((el) => el.closest('.ob-trade-row'));
    expect(tradeQtyHead).toBeDefined();
    expect(tradeQtyHead).toHaveAttribute('title', '数量(1000PEPE)');
  }, 15000);

  it('persists copy sizer capital, ratio, and stop-loss across tab switches and app restarts (#133)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    const firstRender = render(<App bridge={bridge} />);

    const capitalInput = (await screen.findByLabelText('我的参考本金')) as HTMLInputElement;
    const stopLossInput = screen.getByLabelText('止损幅度假设') as HTMLInputElement;
    await user.clear(capitalInput);
    await user.type(capitalInput, '2500.5');
    await user.click(screen.getByRole('button', { name: '跟单比例 100%' }));
    await user.clear(stopLossInput);
    await user.type(stopLossInput, '3.5');

    expect(capitalInput.value).toBe('2500.5');
    expect(stopLossInput.value).toBe('3.5');

    // 1) Switch out to 跟单交易 and back to 合约 -> values must remain
    await user.click(screen.getByRole('button', { name: '跟单交易' }));
    expect(await screen.findByText('合约跟单交易')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '合约' }));

    const afterTabCapital = (await screen.findByLabelText('我的参考本金')) as HTMLInputElement;
    const afterTabStopLoss = screen.getByLabelText('止损幅度假设') as HTMLInputElement;
    expect(afterTabCapital.value).toBe('2500.5');
    expect(afterTabStopLoss.value).toBe('3.5');
    expect(screen.getByRole('button', { name: '跟单比例 100%' })).toHaveClass('active');

    // 2) Edit directly on 合约 tab and unmount without switching tabs (simulate app close & restart)
    await user.clear(afterTabCapital);
    await user.type(afterTabCapital, '4200.75');
    await user.click(screen.getByRole('button', { name: '跟单比例 75%' }));
    await user.clear(afterTabStopLoss);
    await user.type(afterTabStopLoss, '4.5');
    firstRender.unmount();

    render(<App bridge={bridge} />);
    const restartedCapital = (await screen.findByLabelText('我的参考本金')) as HTMLInputElement;
    const restartedStopLoss = screen.getByLabelText('止损幅度假设') as HTMLInputElement;
    expect(restartedCapital.value).toBe('4200.75');
    expect(restartedStopLoss.value).toBe('4.5');
    expect(screen.getByRole('button', { name: '跟单比例 75%' })).toHaveClass('active');
    expect(screen.getByRole('button', { name: '跟单比例 100%' })).not.toHaveClass('active');
  }, 15000);

  it('auto-scrolls Academy syllabus to active lesson after search clear and resets window scroll on prev/next and practice jump (#154)', async () => {
    window.localStorage?.removeItem('bcm_academy_completed_v1');
    const scrollToSpy = vi.fn();
    const originalScrollTo = window.scrollTo;
    const originalScrollIntoView = HTMLElement.prototype.scrollIntoView;
    const scrollIntoViewSpy = vi.fn();
    window.scrollTo = scrollToSpy as unknown as typeof window.scrollTo;
    HTMLElement.prototype.scrollIntoView = scrollIntoViewSpy;

    try {
      const user = userEvent.setup();
      const bridge = createMockBridge();
      render(<App bridge={bridge} />);

      await user.click(await screen.findByRole('button', { name: '学院' }));
      expect(await screen.findByText('币安合约跟单实战交易学院')).toBeInTheDocument();

      // 1) Filter by "强平", pick 第 10 课, then clear search -> 第 10 课 must scroll into syllabus view
      const searchInput = screen.getByLabelText('离线搜索交易学院课程');
      await user.type(searchInput, '强平');
      await user.click(screen.getByRole('tab', { name: /第 10 课/ }));
      scrollIntoViewSpy.mockClear();

      await user.clear(searchInput);
      const syllabus = screen.getByRole('complementary', { name: '12 节课程目录' });
      const lesson10Btn = syllabus.querySelector('button.ac-lesson-item.active');
      expect(lesson10Btn).toBeTruthy();
      expect(lesson10Btn?.textContent).toContain('第 10 课');
      expect(scrollIntoViewSpy).toHaveBeenCalled();
      expect(scrollIntoViewSpy.mock.instances[scrollIntoViewSpy.mock.instances.length - 1]).toBe(lesson10Btn);

      // 2) Click 上一课 -> switches to 第 09 课, resets page scroll to top, and scrolls 第 09 课 into view
      scrollToSpy.mockClear();
      scrollIntoViewSpy.mockClear();
      await user.click(screen.getByRole('button', { name: '上一课' }));
      const lesson09Btn = syllabus.querySelector('button.ac-lesson-item.active');
      expect(lesson09Btn?.textContent).toContain('第 09 课');
      expect(scrollToSpy).toHaveBeenCalledWith(0, 0);
      expect(scrollIntoViewSpy).toHaveBeenCalled();
      expect(scrollIntoViewSpy.mock.instances[scrollIntoViewSpy.mock.instances.length - 1]).toBe(lesson09Btn);

      // 3) Click 去数据与异动面板实战复核 -> navigates to data tab and resets page scroll to top
      scrollToSpy.mockClear();
      await user.click(screen.getByRole('button', { name: '去数据与异动面板实战复核' }));
      expect(await screen.findByText(/清算密集磁吸墙/)).toBeInTheDocument();
      expect(scrollToSpy).toHaveBeenCalledWith(0, 0);
    } finally {
      window.scrollTo = originalScrollTo;
      HTMLElement.prototype.scrollIntoView = originalScrollIntoView;
    }
  }, 15000);

  it('renders 展开全文与公开评论 as an explicit button, scopes lightbox to thumbnail button only, and resets scrollTo(0,0) on K-line jump (#151)', async () => {
    const user = userEvent.setup();
    const longBody = `${'多头趋势延续中，突破前高后回踩支撑位确认。'.repeat(18)} $BNB`;
    const bridge = createMockBridge({
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [
          {
            id: '396800151001',
            card_type: 'BUZZ_SHORT',
            is_long_article: false,
            title: null,
            body: longBody,
            author_id: 'Square-Creator-8d26435bce9b',
            username: 'Square-Creator-8d26435bce9b',
            author_name: 'crypto hold master',
            author_avatar: null,
            author_verified: false,
            author_verification_type: 0,
            published_at_sec: 1796540000,
            images: ['https://public.bnbstatic.com/bnb-kline.png'],
            coin_tags: [
              {
                code: 'BNB',
                futures_symbol: 'BNBUSDT',
                price: '680.50',
                price_change_pct: 3.12,
                logo_url: null,
              },
            ],
            hashtags: [],
            futures_share: null,
            quote_post: null,
            like_count: 18,
            comment_count: 4,
            quote_count: 1,
            share_count: 2,
            view_count: 2100,
            web_link: 'https://www.binance.com/zh-CN/square/post/396800151001',
          },
        ],
        has_more: false,
        fetched_at_ms: 1796540010000,
      }),
      getSquareComments: vi.fn().mockResolvedValue({
        post_id: '396800151001',
        comments: [
          {
            comment_id: 'c-151-1',
            post_id: '396800151001',
            square_uid: 'U151',
            nickname: '看盘老哥',
            username: 'kanpan',
            avatar_url: null,
            verified_type: 0,
            comment: '这根日线放量很标准',
            like_count: 3,
            reply_count: 0,
            is_author: false,
            is_pinned: false,
            is_ai_reply: false,
            comment_time_label: '10分钟前',
            comment_timestamp_ms: 1796539400000,
            parent_comment_id: null,
            parent_display_name: null,
          },
        ],
        has_more: false,
        page_index: 1,
      }),
    });

    const scrollToMock = vi.fn((xOrOpts?: number | ScrollToOptions, y?: number) => {
      const nextY = xOrOpts !== null && typeof xOrOpts === 'object' ? (xOrOpts.top ?? 0) : (y ?? 0);
      document.documentElement.scrollTop = nextY;
      Object.defineProperty(window, 'scrollY', { value: nextY, configurable: true, writable: true });
    });
    const origScrollTo = window.scrollTo;
    Object.defineProperty(window, 'scrollTo', { value: scrollToMock, configurable: true, writable: true });

    try {
      render(<App bridge={bridge} />);
      await user.click(await screen.findByRole('button', { name: '广场' }));

      // 1) Explicit button for 展开全文与公开评论 (4) →
      const expandBtn = await screen.findByRole('button', { name: /展开全文与公开评论 \(4\)/ });
      expect(expandBtn).toBeInTheDocument();

      // 2) Thumbnail itself is an explicit button; clicking blank grid area outside thumbnail opens detail instead of lightbox
      const thumbBtn = screen.getByRole('button', { name: /查看大图 1/ });
      expect(thumbBtn).toBeInTheDocument();
      const imgGrid = thumbBtn.closest('.sq-img-grid') as HTMLElement | null;
      expect(imgGrid).toBeTruthy();

      await user.click(imgGrid!);
      expect(await screen.findByRole('button', { name: '← 返回广场' })).toBeInTheDocument();
      expect(screen.queryByRole('dialog', { name: '广场图片预览' })).not.toBeInTheDocument();

      await user.click(screen.getByRole('button', { name: '← 返回广场' }));

      // 3) Clicking the explicit 展开全文与公开评论 button opens detail + comments
      await user.click(await screen.findByRole('button', { name: /展开全文与公开评论 \(4\)/ }));
      expect(await screen.findByText('这根日线放量很标准')).toBeInTheDocument();
      expect(screen.queryByRole('dialog', { name: '广场图片预览' })).not.toBeInTheDocument();

      await user.click(screen.getByRole('button', { name: '← 返回广场' }));

      // 4) Clicking the thumbnail button itself opens the lightbox (1 / 1) without opening post detail
      await user.click(await screen.findByRole('button', { name: /查看大图 1/ }));
      expect(await screen.findByRole('dialog', { name: '广场图片预览' })).toBeInTheDocument();
      expect(screen.getByText('1 / 1')).toBeInTheDocument();
      expect(screen.queryByRole('button', { name: '← 返回广场' })).not.toBeInTheDocument();
      await user.click(screen.getByRole('button', { name: '关闭' }));

      // 5) Simulate scrolled Square page (2400px), open detail -> resets to (0,0), clicking detail comment button does not corrupt saved feed scroll, and ← 返回广场 restores 2400px
      document.documentElement.scrollTop = 2400;
      Object.defineProperty(window, 'scrollY', { value: 2400, configurable: true, writable: true });
      scrollToMock.mockClear();

      await user.click(screen.getByRole('button', { name: /展开全文与公开评论 \(4\)/ }));
      expect(await screen.findByRole('button', { name: '← 返回广场' })).toBeInTheDocument();
      expect(scrollToMock).toHaveBeenCalledWith(0, 0);

      // Scroll inside detail and click engagement-bar comment button; must NOT overwrite saved feed scroll (2400)
      document.documentElement.scrollTop = 700;
      Object.defineProperty(window, 'scrollY', { value: 700, configurable: true, writable: true });
      scrollToMock.mockClear();
      await user.click(screen.getByRole('button', { name: /查看评论 \(4\)/ }));
      expect(scrollToMock).not.toHaveBeenCalledWith(0, 0);

      // Returning via ← 返回广场 restores original 2400px feed offset
      await user.click(screen.getByRole('button', { name: '← 返回广场' }));
      expect(scrollToMock).toHaveBeenCalledWith(0, 2400);
      expect(window.scrollY).toBe(2400);

      // 6) Opening detail from scrollY === 0, scrolling down inside detail, then returning via ← 返回广场 resets back to (0, 0)
      document.documentElement.scrollTop = 0;
      Object.defineProperty(window, 'scrollY', { value: 0, configurable: true, writable: true });
      await user.click(screen.getByRole('button', { name: /展开全文与公开评论 \(4\)/ }));
      expect(await screen.findByRole('button', { name: '← 返回广场' })).toBeInTheDocument();
      document.documentElement.scrollTop = 900;
      Object.defineProperty(window, 'scrollY', { value: 900, configurable: true, writable: true });
      scrollToMock.mockClear();
      await user.click(screen.getByRole('button', { name: '← 返回广场' }));
      expect(scrollToMock).toHaveBeenCalledWith(0, 0);
      expect(window.scrollY).toBe(0);

      // 7) Switching Square tabs while scrolled inside detail resets scroll to (0, 0)
      await user.click(screen.getByRole('button', { name: /展开全文与公开评论 \(4\)/ }));
      expect(await screen.findByRole('button', { name: '← 返回广场' })).toBeInTheDocument();
      document.documentElement.scrollTop = 1200;
      Object.defineProperty(window, 'scrollY', { value: 1200, configurable: true, writable: true });
      scrollToMock.mockClear();
      const newsBtns = screen.getAllByRole('tab', { name: '新闻' });
      await user.click(newsBtns[newsBtns.length - 1]);
      expect(scrollToMock).toHaveBeenCalledWith(0, 0);
      expect(window.scrollY).toBe(0);

      // 8) Re-open detail via 发现 tab, scroll down, jump to $BNB K线→ and confirm scroll resets to (0, 0)
      const discoverBtns = screen.getAllByRole('tab', { name: '发现' });
      await user.click(discoverBtns[discoverBtns.length - 1]);
      await user.click(await screen.findByRole('button', { name: /展开全文与公开评论 \(4\)/ }));
      expect(await screen.findByRole('button', { name: '← 返回广场' })).toBeInTheDocument();

      document.documentElement.scrollTop = 1800;
      Object.defineProperty(window, 'scrollY', { value: 1800, configurable: true, writable: true });
      scrollToMock.mockClear();

      await user.click(screen.getByRole('button', { name: /\$BNB.*K线→/ }));
      await waitFor(() => {
        expect(bridge.getFuturesMarketSnapshot).toHaveBeenCalledWith('BNBUSDT', '15m');
        expect(scrollToMock).toHaveBeenCalledWith(0, 0);
      });
      expect(document.documentElement.scrollTop).toBe(0);
      expect(window.scrollY).toBe(0);
    } finally {
      Object.defineProperty(window, 'scrollTo', { value: origScrollTo, configurable: true, writable: true });
      Object.defineProperty(window, 'scrollY', { value: 0, configurable: true, writable: true });
      document.documentElement.scrollTop = 0;
      document.body.scrollTop = 0;
    }
  }, 15000);

  it('scrolls detail view to top when opening post from scrolled feed via 查看评论 button and preserves feed scroll across tab switches (#211)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge({
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [
          {
            id: '396800211001',
            card_type: 'BUZZ_SHORT',
            is_long_article: false,
            title: null,
            body: '早盘结构分析，回踩确认支撑位。',
            author_id: 'creator-1',
            username: 'creator1',
            author_name: 'Trader One',
            author_avatar: null,
            author_verified: false,
            author_verification_type: 0,
            published_at_sec: 1796540100,
            images: [],
            coin_tags: [],
            hashtags: [],
            futures_share: null,
            quote_post: null,
            like_count: 5,
            comment_count: 1,
            quote_count: 0,
            share_count: 0,
            view_count: 300,
            web_link: 'https://www.binance.com/zh-CN/square/post/396800211001',
          },
          {
            id: '396800211002',
            card_type: 'BUZZ_SHORT',
            is_long_article: false,
            title: null,
            body: '| 1H 结构继续跟踪 BTC 突破后的回踩承接表现。',
            author_id: 'genny-id',
            username: 'Gennycruz',
            author_name: 'Genny Cruz',
            author_avatar: null,
            author_verified: true,
            author_verification_type: 1,
            published_at_sec: 1796540000,
            images: ['https://public.bnbstatic.com/genny-chart.png'],
            coin_tags: [],
            hashtags: [],
            futures_share: null,
            quote_post: null,
            like_count: 24,
            comment_count: 4,
            quote_count: 2,
            share_count: 1,
            view_count: 1850,
            web_link: 'https://www.binance.com/zh-CN/square/post/396800211002',
          },
        ],
        has_more: false,
        fetched_at_ms: 1796540200000,
      }),
      getSquareComments: vi.fn().mockResolvedValue({
        post_id: '396800211002',
        comments: [
          {
            comment_id: 'c-211-1',
            post_id: '396800211002',
            square_uid: 'U211',
            nickname: '评论区观察员',
            username: 'watcher211',
            avatar_url: null,
            verified_type: 0,
            comment: '同意这个 1H 结构判断',
            like_count: 2,
            reply_count: 0,
            is_author: false,
            is_pinned: false,
            is_ai_reply: false,
            comment_time_label: '5分钟前',
            comment_timestamp_ms: 1796539700000,
            parent_comment_id: null,
            parent_display_name: null,
          },
        ],
        has_more: false,
        page_index: 1,
      }),
    });

    const scrollToMock = vi.fn((xOrOpts?: number | ScrollToOptions, y?: number) => {
      const nextY = xOrOpts !== null && typeof xOrOpts === 'object' ? (xOrOpts.top ?? 0) : (y ?? 0);
      document.documentElement.scrollTop = nextY;
      Object.defineProperty(window, 'scrollY', { value: nextY, configurable: true, writable: true });
    });
    const origScrollTo = window.scrollTo;
    Object.defineProperty(window, 'scrollTo', { value: scrollToMock, configurable: true, writable: true });

    try {
      render(<App bridge={bridge} />);
      await user.click(await screen.findByRole('button', { name: '广场' }));
      expect((await screen.findAllByText('Genny Cruz')).length).toBeGreaterThan(0);

      // 1) Scroll down via documentElement.scrollTop (even if window.scrollY lags at 0), click 查看评论 (4)
      document.documentElement.scrollTop = 760;
      Object.defineProperty(window, 'scrollY', { value: 0, configurable: true, writable: true });
      scrollToMock.mockClear();

      await user.click(screen.getByRole('button', { name: '查看评论 (4)' }));
      expect(await screen.findByRole('button', { name: '← 返回广场' })).toBeInTheDocument();
      const midCol = document.querySelector('.sq-mid') as HTMLElement;
      expect(within(midCol).getByText('Genny Cruz')).toBeInTheDocument();
      expect(within(midCol).getByText(/\| 1H 结构继续跟踪 BTC 突破后的回踩承接表现。/)).toBeInTheDocument();
      expect(scrollToMock).toHaveBeenCalledWith(0, 0);
      expect(document.documentElement.scrollTop).toBe(0);
      expect(window.scrollY).toBe(0);

      // Returning via ← 返回广场 restores the 760px feed offset
      scrollToMock.mockClear();
      await user.click(screen.getByRole('button', { name: '← 返回广场' }));
      expect(scrollToMock).toHaveBeenCalledWith(0, 760);
      expect(document.documentElement.scrollTop).toBe(760);
      expect(window.scrollY).toBe(760);

      // 2) Scroll feed to 820px, open detail via 查看评论 (4), switch to 合约 and back to 广场, then ← 返回广场 still restores 820px
      document.documentElement.scrollTop = 820;
      Object.defineProperty(window, 'scrollY', { value: 820, configurable: true, writable: true });
      scrollToMock.mockClear();

      await user.click(screen.getByRole('button', { name: '查看评论 (4)' }));
      expect(await screen.findByRole('button', { name: '← 返回广场' })).toBeInTheDocument();
      expect(scrollToMock).toHaveBeenCalledWith(0, 0);

      await user.click(screen.getByRole('button', { name: '合约' }));
      await user.click(screen.getByRole('button', { name: '广场' }));
      expect(await screen.findByRole('button', { name: '← 返回广场' })).toBeInTheDocument();

      scrollToMock.mockClear();
      await user.click(screen.getByRole('button', { name: '← 返回广场' }));
      expect(scrollToMock).toHaveBeenCalledWith(0, 820);
      expect(window.scrollY).toBe(820);
    } finally {
      Object.defineProperty(window, 'scrollTo', { value: origScrollTo, configurable: true, writable: true });
      Object.defineProperty(window, 'scrollY', { value: 0, configurable: true, writable: true });
      document.documentElement.scrollTop = 0;
      document.body.scrollTop = 0;
    }
  }, 15000);

  it('preserves Square feed scroll position when switching to Futures via top nav or coin tag K-line jump and returning (#211)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge({
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [
          {
            id: '396800211101',
            card_type: 'BUZZ_SHORT',
            is_long_article: false,
            title: null,
            body: '早盘结构分析，关注主流币回踩承接表现。',
            author_id: 'creator-211-a',
            username: 'creator211a',
            author_name: 'Trader Alpha',
            author_avatar: null,
            author_verified: false,
            author_verification_type: 0,
            published_at_sec: 1796540100,
            images: [],
            coin_tags: [
              {
                code: 'BTC',
                futures_symbol: 'BTCUSDT',
                price: '96000',
                price_change_pct: -0.73,
                logo_url: null,
              },
            ],
            hashtags: [],
            futures_share: null,
            quote_post: null,
            like_count: 5,
            comment_count: 1,
            quote_count: 0,
            share_count: 0,
            view_count: 300,
            web_link: 'https://www.binance.com/zh-CN/square/post/396800211101',
          },
        ],
        has_more: false,
        fetched_at_ms: 1796540200000,
      }),
    });

    const scrollToMock = vi.fn((xOrOpts?: number | ScrollToOptions, y?: number) => {
      const nextY = xOrOpts !== null && typeof xOrOpts === 'object' ? (xOrOpts.top ?? 0) : (y ?? 0);
      document.documentElement.scrollTop = nextY;
      Object.defineProperty(window, 'scrollY', { value: nextY, configurable: true, writable: true });
    });
    const origScrollTo = window.scrollTo;
    Object.defineProperty(window, 'scrollTo', { value: scrollToMock, configurable: true, writable: true });

    try {
      render(<App bridge={bridge} />);
      await user.click(await screen.findByRole('button', { name: '广场' }));
      expect((await screen.findAllByText('Trader Alpha')).length).toBeGreaterThan(0);

      // Guard: when Square feed is at top (scrollY = 0), scrolling on Futures must NOT leak into Square on return
      document.documentElement.scrollTop = 0;
      Object.defineProperty(window, 'scrollY', { value: 0, configurable: true, writable: true });
      await user.click(screen.getByRole('button', { name: '合约' }));
      document.documentElement.scrollTop = 450;
      Object.defineProperty(window, 'scrollY', { value: 450, configurable: true, writable: true });
      scrollToMock.mockClear();
      await user.click(screen.getByRole('button', { name: '广场' }));
      expect((await screen.findAllByText('Trader Alpha')).length).toBeGreaterThan(0);
      expect(window.scrollY).toBe(0);
      expect(document.documentElement.scrollTop).toBe(0);

      // Path A: Scroll Square feed to 752px, switch to 合约 via top nav (resets to 0), then return to 广场 (restores 752px)
      document.documentElement.scrollTop = 752;
      Object.defineProperty(window, 'scrollY', { value: 752, configurable: true, writable: true });
      scrollToMock.mockClear();
      await user.click(screen.getByRole('button', { name: '合约' }));
      expect(window.scrollY).toBe(0);

      scrollToMock.mockClear();
      await user.click(screen.getByRole('button', { name: '广场' }));
      expect((await screen.findAllByText('Trader Alpha')).length).toBeGreaterThan(0);
      expect(scrollToMock).toHaveBeenCalledWith(0, 752);
      expect(window.scrollY).toBe(752);
      expect(document.documentElement.scrollTop).toBe(752);

      // Path B: Scroll Square feed to 600px, click $BTC K线→ tag inside post (jumps to 合约 at 0), then return to 广场 (restores 600px)
      document.documentElement.scrollTop = 600;
      Object.defineProperty(window, 'scrollY', { value: 600, configurable: true, writable: true });
      scrollToMock.mockClear();
      await user.click(screen.getByRole('button', { name: /\$BTC.*K线→/ }));
      await waitFor(() => {
        expect(bridge.getFuturesMarketSnapshot).toHaveBeenCalledWith('BTCUSDT', '15m');
        expect(window.scrollY).toBe(0);
      });

      scrollToMock.mockClear();
      await user.click(screen.getByRole('button', { name: '广场' }));
      expect((await screen.findAllByText('Trader Alpha')).length).toBeGreaterThan(0);
      expect(scrollToMock).toHaveBeenCalledWith(0, 600);
      expect(window.scrollY).toBe(600);
      expect(document.documentElement.scrollTop).toBe(600);
    } finally {
      Object.defineProperty(window, 'scrollTo', { value: origScrollTo, configurable: true, writable: true });
      Object.defineProperty(window, 'scrollY', { value: 0, configurable: true, writable: true });
      document.documentElement.scrollTop = 0;
      document.body.scrollTop = 0;
    }
  }, 15000);

  it('resets scroll to top immediately on SquareView mount with restored detailPost, offsets comments scrollMarginTop below sticky header, and restores feedScrollY on back (#211)', async () => {
    const user = userEvent.setup();
    const detailPost = {
      id: '396800211201',
      card_type: 'BUZZ_SHORT',
      is_long_article: false,
      title: null,
      body: '| 1H 详情置顶回归验证正文。',
      author_id: 'creator-211-detail',
      username: 'detail211',
      author_name: 'Detail Tester',
      author_avatar: null,
      author_verified: true,
      author_verification_type: 1,
      published_at_sec: 1796540100,
      images: [],
      coin_tags: [],
      hashtags: [],
      futures_share: null,
      quote_post: null,
      like_count: 10,
      comment_count: 4,
      quote_count: 1,
      share_count: 0,
      view_count: 500,
      web_link: 'https://www.binance.com/zh-CN/square/post/396800211201',
    };
    const bridge = createMockBridge({
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [detailPost],
        has_more: false,
        fetched_at_ms: 1796540200000,
      }),
    });

    const scrollToMock = vi.fn((xOrOpts?: number | ScrollToOptions, y?: number) => {
      const nextY = xOrOpts !== null && typeof xOrOpts === 'object' ? (xOrOpts.top ?? 0) : (y ?? 0);
      document.documentElement.scrollTop = nextY;
      Object.defineProperty(window, 'scrollY', { value: nextY, configurable: true, writable: true });
    });
    const origScrollTo = window.scrollTo;
    Object.defineProperty(window, 'scrollTo', { value: scrollToMock, configurable: true, writable: true });

    try {
      document.documentElement.scrollTop = 480;
      Object.defineProperty(window, 'scrollY', { value: 480, configurable: true, writable: true });

      render(
        <SquareView
          bridge={bridge}
          watchedCreators={[]}
          bookmarks={[]}
          cachedPosts={[]}
          liveNewPosts={[]}
          initialContext={{
            leftTab: 'discover',
            selectedCoin: '全部',
            feedPosts: [detailPost],
            pageIndex: 1,
            hasMoreFeed: false,
            detailPost,
            comments: [],
            commentPage: 1,
            hasMoreComments: false,
            feedScrollY: 820,
          }}
          onRefreshWatchedCreators={vi.fn()}
          onRefreshBookmarks={vi.fn()}
          onJumpToFuturesChart={vi.fn()}
        />,
      );

      expect(await screen.findByRole('button', { name: '← 返回广场' })).toBeInTheDocument();
      expect(scrollToMock).toHaveBeenCalledWith(0, 0);
      expect(document.documentElement.scrollTop).toBe(0);
      expect(window.scrollY).toBe(0);

      const commentsSection = screen.getByLabelText('公开评论与回复区');
      expect(commentsSection.style.scrollMarginTop).toBe('120px');

      const scrollIntoViewMock = vi.fn();
      commentsSection.scrollIntoView = scrollIntoViewMock;
      await user.click(screen.getByRole('button', { name: '查看评论 (4)' }));
      expect(scrollIntoViewMock).toHaveBeenCalledWith({ block: 'start' });

      scrollToMock.mockClear();
      await user.click(screen.getByRole('button', { name: '← 返回广场' }));
      expect(scrollToMock).toHaveBeenCalledWith(0, 820);
      expect(window.scrollY).toBe(820);
    } finally {
      Object.defineProperty(window, 'scrollTo', { value: origScrollTo, configurable: true, writable: true });
      Object.defineProperty(window, 'scrollY', { value: 0, configurable: true, writable: true });
      document.documentElement.scrollTop = 0;
      document.body.scrollTop = 0;
    }
  }, 15000);

  it('auto-probes and marks transitioning status in table and footer when switching between direct_first_auto and system_proxy (#218)', async () => {
    const user = userEvent.setup();
    let resolveSave1!: () => void;
    let resolveSave2!: () => void;
    let resolveProbe1!: (
      v: Array<{ base_url: string; latency_ms: number | null; healthy: boolean; via_proxy: boolean; last_error: string | null }>,
    ) => void;
    let resolveProbe2!: (
      v: Array<{ base_url: string; latency_ms: number | null; healthy: boolean; via_proxy: boolean; last_error: string | null }>,
    ) => void;

    let saveCount = 0;
    let probeCount = 0;
    const saveSettings = vi.fn().mockImplementation(() => {
      saveCount += 1;
      return new Promise<void>((resolve) => {
        if (saveCount === 1) resolveSave1 = resolve;
        else resolveSave2 = resolve;
      });
    });
    const probeEndpoints = vi.fn().mockImplementation(() => {
      probeCount += 1;
      return new Promise((resolve) => {
        if (probeCount === 1) resolveProbe1 = resolve;
        else resolveProbe2 = resolve;
      });
    });

    const bridge = createMockBridge({
      getEndpointHealth: vi.fn().mockResolvedValue([
        { base_url: 'https://www.binance.com', latency_ms: 926, healthy: true, via_proxy: false, last_error: null },
        { base_url: 'https://www.binance.info', latency_ms: 318, healthy: true, via_proxy: false, last_error: null },
        { base_url: 'https://fapi.binance.com', latency_ms: null, healthy: false, via_proxy: false, last_error: 'HTTP 451' },
      ]),
      saveSettings,
      probeEndpoints,
    });

    render(<App bridge={bridge} />);
    expect(await screen.findByText(/系统连接稳定 \(免梯直连 318ms\)/)).toBeInTheDocument();

    // Open drawer -> 免梯网络
    await user.click(screen.getByRole('button', { name: /系统设置.*网络/ }));
    await user.click(await screen.findByRole('tab', { name: '免梯网络' }));
    const drawer = screen.getByRole('dialog', { name: '通知与网络配置抽屉' });
    expect(within(drawer).getAllByText('免梯直连').length).toBe(2);

    // 1) Switch to system_proxy -> table immediately masks stale 免梯直连 with 切换重测中... and footer updates too
    await user.click(within(drawer).getByLabelText(/跟随本机系统代理/));
    expect(within(drawer).queryByText('免梯直连')).not.toBeInTheDocument();
    expect(within(drawer).queryByText('926 ms')).not.toBeInTheDocument();
    expect(within(drawer).getAllByText('切换重测中...').length).toBe(3);
    expect(screen.getByText(/网络策略切换重测中/)).toBeInTheDocument();
    expect(probeEndpoints).not.toHaveBeenCalled();

    // Once saveSettings completes, auto-probe triggers automatically without manual click
    await act(async () => {
      resolveSave1();
    });
    await waitFor(() => {
      expect(probeEndpoints).toHaveBeenCalledTimes(1);
    });
    expect(within(drawer).getAllByText('切换重测中...').length).toBe(3);

    // Resolve probe #1 -> both drawer table and footer update to 代理连通 302ms
    await act(async () => {
      resolveProbe1([
        { base_url: 'https://www.binance.com', latency_ms: 302, healthy: true, via_proxy: true, last_error: null },
        { base_url: 'https://www.binance.info', latency_ms: 321, healthy: true, via_proxy: true, last_error: null },
        { base_url: 'https://fapi.binance.com', latency_ms: 280, healthy: true, via_proxy: true, last_error: null },
      ]);
    });
    expect(within(drawer).queryByText('切换重测中...')).not.toBeInTheDocument();
    expect(within(drawer).getAllByText('代理连通').length).toBe(3);
    expect(within(drawer).getByText('302 ms')).toBeInTheDocument();
    expect(screen.getByText(/系统连接稳定 \(代理连通 280ms\)/)).toBeInTheDocument();

    // 2) Draft custom proxy radio does NOT trigger saveSettings, probeEndpoints, or 切换重测中...
    await user.click(within(drawer).getByLabelText(/固定自定义代理地址/));
    expect(saveSettings).toHaveBeenCalledTimes(1);
    expect(probeEndpoints).toHaveBeenCalledTimes(1);
    expect(within(drawer).queryByText('切换重测中...')).not.toBeInTheDocument();
    expect(within(drawer).getAllByText('代理连通').length).toBe(3);

    // 3) Switch back to direct_first_auto and immediately close drawer while save+probe are in flight
    await user.click(within(drawer).getByLabelText(/免梯直连优先/));
    await user.click(within(drawer).getByRole('button', { name: '关闭' }));
    expect(screen.queryByRole('dialog', { name: '通知与网络配置抽屉' })).not.toBeInTheDocument();
    expect(screen.getByText(/网络策略切换重测中/)).toBeInTheDocument();
    expect(screen.queryByText(/代理连通 280ms/)).not.toBeInTheDocument();

    await act(async () => {
      resolveSave2();
    });
    await waitFor(() => {
      expect(probeEndpoints).toHaveBeenCalledTimes(2);
    });
    await act(async () => {
      resolveProbe2([
        { base_url: 'https://www.binance.com', latency_ms: 351, healthy: true, via_proxy: false, last_error: null },
        { base_url: 'https://www.binance.info', latency_ms: 365, healthy: true, via_proxy: false, last_error: null },
        { base_url: 'https://fapi.binance.com', latency_ms: null, healthy: false, via_proxy: false, last_error: 'HTTP 451' },
      ]);
    });
    expect(await screen.findByText(/系统连接稳定 \(免梯直连 351ms\)/)).toBeInTheDocument();

    // Reopen drawer -> table shows fresh 免梯直连 351 ms, never stale 代理连通
    await user.click(screen.getByRole('button', { name: /系统设置.*网络/ }));
    await user.click(await screen.findByRole('tab', { name: '免梯网络' }));
    const reopened = screen.getByRole('dialog', { name: '通知与网络配置抽屉' });
    expect(within(reopened).getAllByText('免梯直连').length).toBe(2);
    expect(within(reopened).getByText('351 ms')).toBeInTheDocument();
    expect(within(reopened).queryByText('代理连通')).not.toBeInTheDocument();
  }, 15000);

  it('clears transitioning state if saveSettings fails during proxy mode switch (#218)', async () => {
    const user = userEvent.setup();
    const saveSettings = vi.fn().mockRejectedValue(new Error('保存异常'));
    const probeEndpoints = vi.fn();
    const bridge = createMockBridge({
      getEndpointHealth: vi.fn().mockResolvedValue([
        { base_url: 'https://www.binance.com', latency_ms: 410, healthy: true, via_proxy: false, last_error: null },
      ]),
      saveSettings,
      probeEndpoints,
    });

    render(<App bridge={bridge} />);
    expect(await screen.findByText(/系统连接稳定 \(免梯直连 410ms\)/)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /系统设置.*网络/ }));
    await user.click(await screen.findByRole('tab', { name: '免梯网络' }));
    const drawer = screen.getByRole('dialog', { name: '通知与网络配置抽屉' });

    await user.click(within(drawer).getByLabelText(/跟随本机系统代理/));
    expect(await within(drawer).findByText(/保存配置失败/)).toBeInTheDocument();
    expect(within(drawer).queryByText('切换重测中...')).not.toBeInTheDocument();
    expect(within(drawer).getByText('免梯直连')).toBeInTheDocument();
    expect(probeEndpoints).not.toHaveBeenCalled();
    expect(screen.getByText(/系统连接稳定 \(免梯直连 410ms\)/)).toBeInTheDocument();
  }, 15000);

  it('unifies probe entry, syncs footer network mode & node alerts, shows fallback & strategy switch suggestions, and stacks WxPusher row (#159 #174 #190)', async () => {
    const user = userEvent.setup();
    let currentProxyKind: 'direct_first_auto' | 'system_proxy' | 'custom_proxy' = 'system_proxy';
    const saveSettings = vi.fn().mockImplementation(async (next) => {
      currentProxyKind = next.proxy_mode.kind;
    });
    const probeEndpoints = vi.fn().mockImplementation(async () => {
      if (currentProxyKind === 'direct_first_auto') {
        return [
          { base_url: 'https://www.binance.com', latency_ms: 120, healthy: true, via_proxy: false, last_error: null },
          { base_url: 'https://www.binance.info', latency_ms: 95, healthy: true, via_proxy: false, last_error: null },
          { base_url: 'https://fapi.binance.com', latency_ms: 140, healthy: true, via_proxy: false, last_error: null },
        ];
      }
      return [
        { base_url: 'https://www.binance.com', latency_ms: 305, healthy: true, via_proxy: true, last_error: null },
        { base_url: 'https://www.binance.info', latency_ms: 316, healthy: true, via_proxy: true, last_error: null },
        {
          base_url: 'https://fapi.binance.com',
          latency_ms: null,
          healthy: false,
          via_proxy: true,
          last_error: '当前节点受地区或防火墙限制（HTTP 451），系统将自动切换备用域名，或可在「免梯网络」开启系统/自定义代理',
        },
      ];
    });

    const bridge = createMockBridge({
      getSettings: vi.fn().mockResolvedValue({
        theme: 'Dark',
        proxy_mode: { kind: 'system_proxy' },
        phone_cooldown_secs: 300,
        tts_enabled: true,
        popup_enabled: false,
        feishu_enabled: false,
        wechat_pushplus_enabled: false,
        wxpusher_enabled: false,
        voice_phone_provider: 'PushPlusVoice',
        voice_phone_enabled: false,
        personal_readonly_api_enabled: false,
      }),
      getEndpointHealth: vi.fn().mockResolvedValue([
        { base_url: 'https://www.binance.com', latency_ms: 305, healthy: true, via_proxy: true, last_error: null },
        { base_url: 'https://www.binance.info', latency_ms: 316, healthy: true, via_proxy: true, last_error: null },
        {
          base_url: 'https://fapi.binance.com',
          latency_ms: null,
          healthy: false,
          via_proxy: true,
          last_error: '当前节点受地区或防火墙限制（HTTP 451），系统将自动切换备用域名，或可在「免梯网络」开启系统/自定义代理',
        },
      ]),
      saveSettings,
      probeEndpoints,
    });

    render(<App bridge={bridge} />);

    // 1) Footer syncs current proxy mode AND partial node alert (while preserving latency status) (#159)
    const footer = document.querySelector('.bn-footer') as HTMLElement;
    expect(await within(footer).findByText(/网络模式:\s*跟随系统代理/)).toBeInTheDocument();
    expect(within(footer).getByText(/系统连接稳定 \(代理连通 305ms\)/)).toBeInTheDocument();
    expect(within(footer).getByText(/节点告警:\s*1\/3 受限/)).toBeInTheDocument();

    // Clicking footer node alert / mode button opens the drawer directly onto 免梯网络 tab (#159)
    await user.click(within(footer).getByRole('button', { name: /网络模式:/ }));
    const drawer = await screen.findByRole('dialog', { name: '通知与网络配置抽屉' });

    // 2) Single probe entry: duplicate 网络测速诊断 button in drawer header tabs is removed (#159)
    expect(within(drawer).queryByRole('button', { name: '网络测速诊断' })).not.toBeInTheDocument();
    expect(within(drawer).getByRole('button', { name: '立即测速' })).toBeInTheDocument();

    // 3) Under system_proxy + HTTP 451 on fapi + healthy mirrors (#190):
    //    - Must NOT show contradictory "可在「免梯网络」开启系统/自定义代理"
    //    - Must guide switching proxy exit region (新加坡/日本/香港) or switching back to 免梯直连优先
    //    - Must clearly confirm primary/backup fallback succeeded and live market data is unaffected
    expect(within(drawer).queryByText(/可在「免梯网络」开启系统\/自定义代理/)).not.toBeInTheDocument();
    expect(within(drawer).getByText(/当前代理出口地区受币安合约限制（HTTP 451）/)).toBeInTheDocument();
    expect(within(drawer).getByText(/主备链路已自动回落成功/)).toBeInTheDocument();
    expect(within(drawer).getByText(/实时行情与数据不受影响/)).toBeInTheDocument();

    // 4) When all endpoints fail under system_proxy, shows one-click strategy switch suggestion (#159)
    probeEndpoints.mockResolvedValueOnce([
      { base_url: 'https://www.binance.com', latency_ms: null, healthy: false, via_proxy: true, last_error: 'timeout' },
      { base_url: 'https://www.binance.info', latency_ms: null, healthy: false, via_proxy: true, last_error: 'timeout' },
      { base_url: 'https://fapi.binance.com', latency_ms: null, healthy: false, via_proxy: true, last_error: 'timeout' },
    ]);
    await user.click(within(drawer).getByRole('button', { name: '立即测速' }));
    expect(await within(drawer).findByText(/全部节点不可达（0\/3 可用）/)).toBeInTheDocument();
    const switchDirectBtn = within(drawer).getByRole('button', { name: '切回免梯直连优先' });
    expect(within(drawer).getByRole('button', { name: '配置自定义代理' })).toBeInTheDocument();
    expect(within(footer).getByText(/网络连接异常/)).toBeInTheDocument();

    // Clicking one-click switch switches proxy_mode to direct_first_auto, re-probes, and syncs footer (#159)
    await user.click(switchDirectBtn);
    await waitFor(() => {
      expect(saveSettings).toHaveBeenCalledWith(
        expect.objectContaining({ proxy_mode: { kind: 'direct_first_auto' } }),
      );
    });
    expect(await within(footer).findByText(/网络模式:\s*免梯直连优先/)).toBeInTheDocument();
    expect(await within(footer).findByText(/系统连接稳定 \(免梯直连 95ms\)/)).toBeInTheDocument();

    // 5) WxPusher inputs and action buttons are separated into two rows so UID placeholder is never truncated (#174)
    await user.click(within(drawer).getByRole('tab', { name: '通知与电话' }));
    const wxTokenInput = within(drawer).getByPlaceholderText('输入 WxPusher 应用令牌');
    const wxUidInput = within(drawer).getByPlaceholderText('输入 WxPusher 用户 UID');
    const wxTestBtn = within(drawer).getByRole('button', { name: '发送 WxPusher 测试' });
    const inputsRow = wxTokenInput.closest('.bn-wxpusher-inputs') as HTMLElement;
    const actionsRow = wxTestBtn.closest('.bn-wxpusher-actions') as HTMLElement;
    expect(inputsRow).not.toBeNull();
    expect(actionsRow).not.toBeNull();
    expect(inputsRow).not.toBe(actionsRow);
    expect(inputsRow.contains(wxUidInput)).toBe(true);
    expect(inputsRow.contains(wxTestBtn)).toBe(false);
  }, 15000);

  it('auto-activates 个人仓位对照 bottom tab and scrolls to it when jumping from Academy Lesson 12 (#212)', async () => {
    window.localStorage?.removeItem('bcm_academy_completed_v1');
    const scrollToSpy = vi.fn();
    const originalScrollTo = window.scrollTo;
    const originalScrollIntoView = HTMLElement.prototype.scrollIntoView;
    const scrollIntoViewSpy = vi.fn();
    window.scrollTo = scrollToSpy as unknown as typeof window.scrollTo;
    HTMLElement.prototype.scrollIntoView = scrollIntoViewSpy;

    try {
      const user = userEvent.setup();
      const bridge = createMockBridge();
      render(<App bridge={bridge} />);

      await user.click(await screen.findByRole('button', { name: '学院' }));
      expect(await screen.findByText('币安合约跟单实战交易学院')).toBeInTheDocument();

      await user.click(screen.getByRole('tab', { name: /第 12 课/ }));
      expect(screen.getByRole('heading', { level: 2, name: /实盘个人仓位对照/ })).toBeInTheDocument();

      scrollToSpy.mockClear();
      scrollIntoViewSpy.mockClear();
      await user.click(screen.getByRole('button', { name: '去合约台底部查看个人仓位对照' }));

      const compareTab = await screen.findByRole('tab', { name: /个人仓位对照/ });
      expect(compareTab).toHaveClass('active');
      expect(await screen.findByText(/个人只读 API 仓位对照默认关闭/)).toBeInTheDocument();
      expect(scrollIntoViewSpy).toHaveBeenCalled();
      expect(scrollToSpy).not.toHaveBeenCalledWith(0, 0);

      // Navigating away and back via top nav should not re-trigger scrollIntoView to bottom
      await user.click(screen.getByRole('button', { name: '跟单交易' }));
      scrollIntoViewSpy.mockClear();
      await user.click(screen.getByRole('button', { name: '合约' }));
      expect(scrollIntoViewSpy).not.toHaveBeenCalled();
    } finally {
      window.scrollTo = originalScrollTo;
      HTMLElement.prototype.scrollIntoView = originalScrollIntoView;
    }
  }, 15000);

  it('matches ETH/DOGE ticker-tape precision to main price, preserves trailing zeros on liquidation magnet bands, and avoids red color on neutral funding rates (#198, #205, #165)', async () => {
    const user = userEvent.setup();
    const baseOv = await createMockBridge().getDerivativesOverview('BTCUSDT', '5m');
    const bridge = createMockBridge({
      getInitialTicks: vi.fn().mockResolvedValue([
        {
          symbol: 'BTCUSDT',
          last_price: 96420.5,
          open_price: 93000.0,
          high_price: 96880.0,
          low_price: 93150.0,
          quote_volume: 1_950_000_000,
          event_time_ms: 1_700_000_000_000,
        },
        {
          symbol: 'ETHUSDT',
          last_price: 3620.2,
          open_price: 3500.0,
          high_price: 3660.0,
          low_price: 3480.0,
          quote_volume: 890_000_000,
          event_time_ms: 1_700_000_000_000,
        },
        {
          symbol: 'DOGEUSDT',
          last_price: 0.1521,
          open_price: 0.148,
          high_price: 0.158,
          low_price: 0.145,
          quote_volume: 420_000_000,
          event_time_ms: 1_700_000_000_000,
        },
      ]),
      getDerivativesOverview: vi.fn().mockImplementation(async (sym: string, per: string) => {
        if (sym === 'ETHUSDT') {
          return {
            ...baseOv,
            symbol: 'ETHUSDT',
            period: per,
            mark_price: 1423.5,
            index_price: 1423.2,
            funding_rate_pct: 0.0842,
            liquidation_bands: [
              {
                leverage_tier: 50,
                is_short_liquidation: true,
                band_low: 1421.86,
                band_high: 1425.3,
                center_price: 1423.58,
                intensity_usdt: 8_400_000,
                intensity_pct: 64,
                label: '50x 空头强平',
              },
            ],
          };
        }
        return {
          ...baseOv,
          symbol: 'BTCUSDT',
          period: per,
          mark_price: 51940.2,
          index_price: 51935.0,
          funding_rate_pct: 0.0007,
          liquidation_bands: [
            {
              leverage_tier: 50,
              is_short_liquidation: true,
              band_low: 51398.34,
              band_high: 52490.3,
              center_price: 51944.32,
              intensity_usdt: 12_650_000,
              intensity_pct: 72,
              label: '50x 空头强平',
            },
          ],
          funding_top_negative: [
            {
              symbol: 'DOGEUSDT',
              mark_price: 0.152,
              index_price: 0.152,
              funding_rate_pct: -0.004,
              annualized_pct: -4.38,
              funding_interval_hours: 8,
              next_funding_time_ms: 1796457600000,
            },
          ],
        };
      }),
    });

    render(<App bridge={bridge} />);

    // 1) Ticker tape preserves ETH 2 decimals & DOGE 5 decimals matching main price (#198)
    const tape = document.querySelector('.ticker-tape') as HTMLElement;
    expect(tape).toBeTruthy();
    expect(await within(tape).findByText('3,620.20')).toBeInTheDocument();
    expect(within(tape).getByText('0.15210')).toBeInTheDocument();

    // Futures sym-header neutral positive funding rate (+0.0007%) uses PrimaryText instead of EmphasizeText (#205 sibling)
    const futuresFundingEl = await screen.findByText('+0.0007%');
    expect(futuresFundingEl).toHaveStyle({ color: 'var(--color-PrimaryText)' });

    // 2) Navigate to 数据与异动
    await user.click(screen.getByRole('button', { name: '数据与异动' }));

    // BTCUSDT liquidation band keeps trailing zero on both endpoints (#198)
    expect(await screen.findByText('51,398.34 ~ 52,490.30')).toBeInTheDocument();

    // Neutral positive funding rate (+0.0007%) and mild negative (-0.0040%) are NOT colored red/green (#205)
    const radarFundingVal = await screen.findByText('+0.0007%');
    expect(radarFundingVal).toHaveStyle({ color: 'var(--color-PrimaryText)' });
    expect(screen.getByText(/常规中性/)).toBeInTheDocument();
    const mildNegVal = screen.getByText('-0.0040%');
    expect(mildNegVal).toHaveStyle({ color: 'var(--color-PrimaryText)' });
    expect(screen.getByText('0.15200')).toBeInTheDocument();

    // Data tables are wrapped in .bn-table-scroll and wrapping containers prevent 390px overflow (#165)
    const tables = Array.from(document.querySelectorAll('.ar-container table.bn-tbl'));
    expect(tables.length).toBe(3);
    for (const tbl of tables) {
      expect(tbl.closest('.bn-table-scroll')).toBeTruthy();
    }
    const alarmBtn = screen.getByRole('button', { name: '点位闹钟设置' });
    expect(alarmBtn.parentElement?.style.flexWrap).toBe('wrap');

    // Switch to ETHUSDT: trailing zero preserved (1,421.86 ~ 1,425.30) and extreme funding (+0.0842%) uses EmphasizeText
    const radar = document.querySelector('.ar-container') as HTMLElement;
    await user.click(within(radar).getByRole('button', { name: 'ETHUSDT' }));
    expect(await screen.findByText('1,421.86 ~ 1,425.30')).toBeInTheDocument();
    const ethFundingVal = await screen.findByText('+0.0842%');
    expect(ethFundingVal).toHaveStyle({ color: 'var(--color-EmphasizeText)' });
    expect(screen.getByText(/极端多头拥挤/)).toBeInTheDocument();
  }, 15000);

  it('links AnomalyRadarView elf cards & funding tables to radar symbol switching and Futures K-line jump (#206, #207)', async () => {
    const user = userEvent.setup();
    const baseOv = await createMockBridge().getDerivativesOverview('BTCUSDT', '5m');
    const bridge = createMockBridge({
      listElfAnomalies: vi.fn().mockResolvedValue([
        {
          id: 'elf-wif-206',
          kind: 'StageExtreme',
          symbol: 'WIFUSDT',
          is_bullish: false,
          headline: '[短线精灵] WIFUSDT 跌破 24H 阶段新低',
          detail: '最新成交价 0.3120',
          price: 0.312,
          delta_pct: null,
          notional_usdt: null,
          phone_triggered: false,
          timestamp_ms: Date.now(),
        },
      ]),
      getDerivativesOverview: vi.fn().mockImplementation(async (sym: string, per: string) => ({
        ...baseOv,
        symbol: sym,
        period: per,
        funding_top_positive: [
          {
            symbol: 'KOMAUSDT',
            mark_price: 0.0425,
            index_price: 0.0424,
            funding_rate_pct: 0.185,
            annualized_pct: 405.15,
            funding_interval_hours: 4,
            next_funding_time_ms: Date.now() + 3_600_000,
          },
        ],
      })),
    });

    render(<App bridge={bridge} />);
    await user.click(screen.getByRole('button', { name: '数据与异动' }));
    expect(await screen.findByText('BTCUSDT 合约持仓量 (OI)')).toBeInTheDocument();

    // Verify HelpTip for 大户持仓多空比 explains position-based ratio口径 (#207)
    await user.click(screen.getByRole('button', { name: '解释：大户持仓多空比' }));
    expect(await screen.findByRole('tooltip')).toHaveTextContent(/持仓量/);

    // Clicking Elf anomaly card switches left radar to WIFUSDT (#206)
    await user.click(screen.getByText('[短线精灵] WIFUSDT 跌破 24H 阶段新低'));
    expect(await screen.findByText('WIFUSDT 合约持仓量 (OI)')).toBeInTheDocument();

    // Clicking K线→ on KOMAUSDT funding leaderboard row jumps directly to 合约 view on KOMAUSDT (#206)
    await user.click(screen.getByRole('button', { name: '查看 KOMAUSDT 合约K线' }));
    const futuresNav = screen.getByRole('button', { name: '合约' });
    expect(futuresNav).toHaveClass('active');
    await waitFor(() => {
      expect(bridge.getFuturesMarketSnapshot).toHaveBeenCalledWith('KOMAUSDT', '15m');
    });
    expect(await screen.findByText('KOMAUSDT 等比跟单仓位计算器')).toBeInTheDocument();
  }, 15000);

  it('isolates partial startup IPC failure with Promise.allSettled so remaining views hydrate (#230)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge({
      listAlerts: vi.fn().mockRejectedValue(new Error('corrupt alert_logs row')),
      listWatchedTraders: vi.fn().mockResolvedValue([
        {
          portfolio_id: '5108371059752839168',
          nickname: '容灾测试带单员',
          avatar_url: null,
          tier: 'VipSubSecond',
          alerts_enabled: true,
          phone_call_enabled: false,
          added_at_ms: 1_000,
        },
      ]),
      listCachedSquarePosts: vi.fn().mockResolvedValue([
        {
          id: 'resilient-post-1',
          card_type: 'BUZZ_SHORT',
          is_long_article: false,
          title: null,
          body: '单表异常不能拖垮广场缓存水合 $BTCUSDT',
          author_id: 'a1',
          username: 'resilient',
          author_name: '容灾快讯',
          author_avatar: null,
          author_verified: false,
          author_verification_type: 0,
          published_at_sec: Math.floor(Date.now() / 1000) - 30,
          images: [],
          coin_tags: [
            {
              code: 'BTC',
              futures_symbol: 'BTCUSDT',
              price: '96500',
              price_change_pct: 1.5,
              logo_url: null,
            },
          ],
          hashtags: ['#BTC'],
          futures_share: null,
          quote_post: null,
          like_count: 10,
          comment_count: 1,
          quote_count: 0,
          share_count: 0,
          view_count: 100,
          web_link: 'https://www.binance.com/square/post/resilient-post-1',
        },
      ]),
    });

    render(<App bridge={bridge} />);
    await screen.findByText('合约');

    // Watched trader hydrated ONLY via startup Promise.allSettled must be present even when listAlerts rejects
    await user.click(await screen.findByRole('tab', { name: /监控带单持仓/ }));
    expect(await screen.findByText(/已监控 1 位带单员/)).toBeInTheDocument();
  }, 15000);

  it('scrolls LeadTraderDetailView to top on entry from scrolled lobby and restores lobby scroll on back (#233)', async () => {
    const user = userEvent.setup();
    const baseBridge = createMockBridge();
    const basePage = await baseBridge.queryCopyLobby({
      page_number: 1,
      page_size: 20,
      time_range: '30D',
      data_type: 'PNL',
      nickname: '',
      hide_full: false,
    });
    const baseSnap = await baseBridge.getTraderSnapshot('5108371059752839168', '30D');
    const secondCard = {
      ...basePage.items[0],
      portfolio_id: '5999000000000000233',
      nickname: '滚动测试带单员',
    };

    const bridge = createMockBridge({
      listWatchedTraders: vi.fn().mockResolvedValue([
        {
          portfolio_id: secondCard.portfolio_id,
          nickname: secondCard.nickname,
          avatar_url: null,
          tier: 'StandardSilent',
          alerts_enabled: true,
          phone_call_enabled: false,
          added_at_ms: 1796425200000,
        },
      ]),
      getCachedCopyLobby: vi.fn().mockResolvedValue(null),
      queryCopyLobby: vi.fn().mockResolvedValue({
        total: 2,
        items: [basePage.items[0], secondCard],
      }),
      getTraderSnapshot: vi.fn().mockImplementation(async (id: string, range: string) => ({
        ...baseSnap,
        portfolio_id: id,
        nickname: id === secondCard.portfolio_id ? secondCard.nickname : baseSnap.nickname,
        time_range: range,
      })),
    });

    const scrollToMock = vi.fn((xOrOpts?: number | ScrollToOptions, y?: number) => {
      const nextY = xOrOpts !== null && typeof xOrOpts === 'object' ? (xOrOpts.top ?? 0) : (y ?? 0);
      document.documentElement.scrollTop = nextY;
      Object.defineProperty(window, 'scrollY', { value: nextY, configurable: true, writable: true });
    });
    const origScrollTo = window.scrollTo;
    Object.defineProperty(window, 'scrollTo', { value: scrollToMock, configurable: true, writable: true });

    try {
      render(<App bridge={bridge} />);
      await user.click(await screen.findByRole('button', { name: '跟单交易' }));
      expect(await screen.findByText('滚动测试带单员')).toBeInTheDocument();

      // 1) Scroll down lobby (even if window.scrollY lags at 0 while documentElement.scrollTop is 760)
      document.documentElement.scrollTop = 760;
      Object.defineProperty(window, 'scrollY', { value: 0, configurable: true, writable: true });
      scrollToMock.mockClear();

      const detailBtns = screen.getAllByRole('button', { name: /^穿透详情/ });
      await user.click(detailBtns[0]);
      expect(await screen.findByRole('button', { name: '← 返回带单列表' })).toBeInTheDocument();
      expect(scrollToMock).toHaveBeenCalledWith(0, 0);
      expect(document.documentElement.scrollTop).toBe(0);
      expect(window.scrollY).toBe(0);

      // 2) Scroll inside detail and switch time range -> must stay at detail scroll without overwriting saved lobby scroll
      document.documentElement.scrollTop = 600;
      Object.defineProperty(window, 'scrollY', { value: 600, configurable: true, writable: true });
      scrollToMock.mockClear();
      const detailRangeSelect = document.querySelector('.ld-card select.ct-select') as HTMLSelectElement | null;
      expect(detailRangeSelect).toBeTruthy();
      await user.selectOptions(detailRangeSelect!, '90D');
      await waitFor(() => {
        expect(bridge.getTraderSnapshot).toHaveBeenCalledWith(basePage.items[0].portfolio_id, '90D');
      });
      expect(scrollToMock).not.toHaveBeenCalledWith(0, 0);

      // 3) Returning via ← 返回带单列表 restores the 760px lobby offset
      scrollToMock.mockClear();
      await user.click(screen.getByRole('button', { name: '← 返回带单列表' }));
      expect(await screen.findByText('滚动测试带单员')).toBeInTheDocument();
      expect(scrollToMock).toHaveBeenCalledWith(0, 760);
      expect(document.documentElement.scrollTop).toBe(760);
      expect(window.scrollY).toBe(760);

      // 4) Entry from "我的监控" tab when scrolled (520px) resets to (0, 0) and restores 520px on back
      await user.click(screen.getByRole('tab', { name: /我的监控/ }));
      document.documentElement.scrollTop = 520;
      Object.defineProperty(window, 'scrollY', { value: 520, configurable: true, writable: true });
      scrollToMock.mockClear();

      await user.click((await screen.findAllByRole('button', { name: '穿透详情与时间线' }))[0]);
      expect(await screen.findByRole('button', { name: '← 返回带单列表' })).toBeInTheDocument();
      expect(scrollToMock).toHaveBeenCalledWith(0, 0);
      expect(document.documentElement.scrollTop).toBe(0);
      expect(window.scrollY).toBe(0);

      scrollToMock.mockClear();
      await user.click(screen.getByRole('button', { name: '← 返回带单列表' }));
      expect(await screen.findByRole('button', { name: '穿透详情与时间线' })).toBeInTheDocument();
      expect(scrollToMock).toHaveBeenCalledWith(0, 520);
      expect(window.scrollY).toBe(520);

      // 5) Opening detail at scrollY === 0, scrolling down inside detail, then returning resets back to (0, 0)
      document.documentElement.scrollTop = 0;
      Object.defineProperty(window, 'scrollY', { value: 0, configurable: true, writable: true });
      await user.click(screen.getByRole('button', { name: '穿透详情与时间线' }));
      expect(await screen.findByRole('button', { name: '← 返回带单列表' })).toBeInTheDocument();
      document.documentElement.scrollTop = 900;
      Object.defineProperty(window, 'scrollY', { value: 900, configurable: true, writable: true });
      scrollToMock.mockClear();
      await user.click(screen.getByRole('button', { name: '← 返回带单列表' }));
      expect(await screen.findByRole('button', { name: '穿透详情与时间线' })).toBeInTheDocument();
      expect(scrollToMock).toHaveBeenCalledWith(0, 0);
      expect(window.scrollY).toBe(0);
    } finally {
      Object.defineProperty(window, 'scrollTo', { value: origScrollTo, configurable: true, writable: true });
      Object.defineProperty(window, 'scrollY', { value: 0, configurable: true, writable: true });
      document.documentElement.scrollTop = 0;
      document.body.scrollTop = 0;
    }
  }, 15000);

  it('distinguishes 面板杠杆, 全账户动态杠杆, and 本币等效杠杆 when benchmark trader holds a live position (#235)', async () => {
    const user = userEvent.setup();
    const baseBridge = createMockBridge();
    const baseSnap = await baseBridge.getTraderSnapshot('5108371059752839168', '30D');
    const customSnap = {
      ...baseSnap,
      margin_balance_usdt: 1148538.02,
      leverage_summary: {
        ...baseSnap.leverage_summary,
        effective_leverage: 8.07,
      },
      positions: [
        {
          symbol: 'ETHUSDT',
          side: 'Short' as const,
          qty: 500,
          entry_price: 3600,
          mark_price: 3530,
          unrealized_pnl: 35000,
          roe_pct: 87.5,
          leverage: 44,
          leverage_inferred: false,
          is_hidden_penetrated: false,
        },
      ],
    };
    const bridge = createMockBridge({
      listWatchedTraders: vi.fn().mockResolvedValue([
        {
          portfolio_id: '5108371059752839168',
          nickname: '鎏渊',
          avatar_url: null,
          tier: 'VipSubSecond',
          alerts_enabled: true,
          phone_call_enabled: true,
          added_at_ms: 1000,
        },
      ]),
      getCachedTraderSnapshots: vi.fn().mockResolvedValue([customSnap]),
      getTraderSnapshot: vi.fn().mockResolvedValue(customSnap),
      getInitialTicks: vi.fn().mockResolvedValue([
        {
          symbol: 'BTCUSDT',
          last_price: 96420.5,
          open_price: 93000.0,
          high_price: 96880.0,
          low_price: 93150.0,
          quote_volume: 1_950_000_000,
          event_time_ms: 1_700_000_000_000,
        },
        {
          symbol: 'ETHUSDT',
          last_price: 3530,
          open_price: 3500.0,
          high_price: 3660.0,
          low_price: 3480.0,
          quote_volume: 890_000_000,
          event_time_ms: 1_700_000_000_000,
        },
      ]),
      getFuturesMarketSnapshot: vi.fn().mockImplementation(async (symbol: string, interval: string) => {
        const snap = await baseBridge.getFuturesMarketSnapshot(symbol, interval);
        if (symbol === 'ETHUSDT') {
          const price = 3530;
          return {
            ...snap,
            klines: snap.klines.map((k, idx) =>
              idx === snap.klines.length - 1 ? { ...k, close: price } : k,
            ),
            recent_trades: [{ ...snap.recent_trades[0], symbol, price }],
          };
        }
        return snap;
      }),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: /ETHUSDT/ }));
    expect(await screen.findByText('ETHUSDT 等比跟单仓位计算器')).toBeInTheDocument();

    const capitalInput = screen.getByLabelText('我的参考本金');
    await user.clear(capitalInput);
    await user.type(capitalInput, '2500.5');
    await user.click(screen.getByRole('button', { name: '跟单比例 100%' }));

    expect(await screen.findByText('面板 44x')).toBeInTheDocument();
    expect(screen.getByText('全账户动态杠杆')).toBeInTheDocument();
    expect(screen.getByText('~8.07x')).toBeInTheDocument();
    expect(screen.getByText('本币等效杠杆')).toBeInTheDocument();
    expect(screen.getByText('1.54x')).toBeInTheDocument();
    expect(screen.getByText('(实开 1.54x)')).toBeInTheDocument();

    // Switching copy ratio to 50% updates user's actual opening leverage while keeping trader's symbol leverage
    await user.click(screen.getByRole('button', { name: '跟单比例 50%' }));
    expect(screen.getByText('1.54x')).toBeInTheDocument();
    expect(screen.getByText('(实开 0.77x)')).toBeInTheDocument();

    // Switching to a symbol without a benchmark position hides 本币等效杠杆 and shows 动态
    await user.click(screen.getByRole('button', { name: /SOLUSDT/ }));
    expect(await screen.findByText('SOLUSDT 等比跟单仓位计算器')).toBeInTheDocument();
    expect(screen.queryByText('面板 44x')).not.toBeInTheDocument();
    expect(screen.getByText('动态')).toBeInTheDocument();
    expect(screen.getByText('全账户动态杠杆')).toBeInTheDocument();
    expect(screen.queryByText('本币等效杠杆')).not.toBeInTheDocument();
  }, 15000);

  it('prioritizes watched_positions onboarding, copy-trader primary CTA, compact liq strip, and capital pct label for newcomers (#167, #196)', async () => {
    const bridge = createMockBridge({
      listWatchedTraders: vi.fn().mockResolvedValue([]),
      getCachedTraderSnapshots: vi.fn().mockResolvedValue([]),
      listAlerts: vi.fn().mockResolvedValue([
        {
          event: {
            id: 'old-alert-167',
            category: 'SystemTest',
            severity: 'Info',
            cooldown_key: 'DEMO:BTCUSDT',
            title: '历史测试信号',
            summary: '旧日志记录',
            symbol: 'BTCUSDT',
            timestamp_ms: 1796425000000,
          },
          delivered_channels: ['DesktopPopup'],
        },
      ]),
    });

    render(<App bridge={bridge} />);

    const liqCb167 = await screen.findByLabelText('8档清算磁吸带 (本地估算)') as HTMLInputElement;
    expect(liqCb167.checked).toBe(false);
    fireEvent.click(liqCb167);

    // 1) Even with historical alerts present, empty watched list defaults to 监控带单持仓 (0) onboarding card
    expect(await screen.findByText('暂未添加监控带单员')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '前往跟单交易添加监控' })).toBeInTheDocument();
    expect(screen.queryByText('历史测试信号')).not.toBeInTheDocument();

    // 2) Right-hand copy sizer promotes picking a trader as primary yellow CTA and demotes notify setup
    const copyPrimaryBtn = screen.getByRole('button', { name: '第一步：前往跟单交易添加监控' });
    expect(copyPrimaryBtn).toHaveClass('bn-btn-yellow');
    const notifySecondaryBtn = screen.getByRole('button', { name: '配置飞书 / 微信 / 语音电话直呼' });
    expect(notifySecondaryBtn).not.toHaveClass('bn-btn-yellow');
    expect(notifySecondaryBtn).toHaveClass('bn-btn-gray');

    // 3) CoinGlass 8-band strip uses .liq-strip-row so all 8 badges wrap cleanly without right-edge clipping (#253)
    const liqLabel = await screen.findByText('8档清算带(本地估算):');
    expect(liqLabel.parentElement).toHaveClass('liq-strip-row');

    // 4) Stop-loss risk row clarifies percentage is "占本金"
    expect(screen.getByText(/\(占本金 \d+\.\d{2}%\)/)).toBeInTheDocument();
  }, 15000);

  it('prevents unwatched snapshot auto-benchmarking and flags temporary benchmark or missing-symbol position (#168)', async () => {
    const user = userEvent.setup();
    const baseBridge = createMockBridge();
    const baseSnap = await baseBridge.getTraderSnapshot('5108371059752839168', '30D');
    const ethOnlySnap = {
      ...baseSnap,
      portfolio_id: '5108371059752839168',
      nickname: '鎏渊',
      leverage_summary: {
        ...baseSnap.leverage_summary,
        effective_leverage: 7.71,
      },
      positions: [
        {
          symbol: 'ETHUSDT',
          side: 'Long' as const,
          qty: 20,
          entry_price: 3500,
          mark_price: 3620.25,
          unrealized_pnl: 2405,
          roe_pct: 42.5,
          leverage: 20,
          leverage_inferred: true,
          is_hidden_penetrated: false,
        },
      ],
    };

    const bridge = createMockBridge({
      listWatchedTraders: vi.fn().mockResolvedValue([]),
      getCachedTraderSnapshots: vi.fn().mockResolvedValue([]),
      getTraderSnapshot: vi.fn().mockResolvedValue(ethOnlySnap),
    });

    render(<App bridge={bridge} />);
    expect(await screen.findByText(/未对标带单员（演示估算）：当前仅按参考本金/)).toBeInTheDocument();

    // Visit CopyTradingView detail for an unwatched trader, then go back to Futures without choosing benchmark
    await user.click(screen.getByRole('button', { name: '跟单交易' }));
    await user.click(await screen.findByRole('button', { name: '直达: 鎏渊' }));
    expect(await screen.findByText('项目表现')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /^合约$/ }));
    expect(await screen.findByText(/未对标带单员（演示估算）：当前仅按参考本金/)).toBeInTheDocument();
    expect(screen.queryByText(/对标 \(鎏渊\)/)).not.toBeInTheDocument();

    // Explicitly jump from detail view ("在合约K线叠图与算仓查看") as a temporary unwatched benchmark (auto-switches to ETHUSDT)
    await user.click(screen.getByRole('button', { name: '跟单交易' }));
    await user.click(await screen.findByRole('button', { name: '直达: 鎏渊' }));
    await user.click(await screen.findByRole('button', { name: '在合约K线叠图与算仓查看' }));
    expect(await screen.findByText(/示例对标（未监控）/)).toBeInTheDocument();

    // Switch to BTCUSDT where this trader has NO position: sizer clearly warns it falls back to account-wide ~7.71x leverage
    await user.click(screen.getByRole('button', { name: /BTCUSDT/ }));
    expect(await screen.findByText(/该带单员当前无 BTCUSDT 持仓；以下按其全账户总有效杠杆 \(~7\.71x\) 推算/)).toBeInTheDocument();
  }, 15000);

  it('supports two-step 取消监控 confirmation directly from 跟单交易 -> 我的监控 table row (#175, #449)', async () => {
    const user = userEvent.setup();
    const removeWatchedTrader = vi.fn().mockResolvedValue([]);
    const bridge = createMockBridge({
      listWatchedTraders: vi.fn().mockResolvedValue([
        {
          portfolio_id: '5108371059752839168',
          nickname: '鎏渊',
          avatar_url: null,
          tier: 'VipSubSecond',
          alerts_enabled: true,
          phone_call_enabled: false,
          added_at_ms: 1000,
        },
      ]),
      removeWatchedTrader,
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '跟单交易' }));
    await user.click(await screen.findByRole('tab', { name: /我的监控 \(1\)/ }));

    expect(screen.getByRole('button', { name: '穿透详情与时间线' })).toBeInTheDocument();
    const quickUnwatchBtn = screen.getByRole('button', { name: '取消监控 鎏渊' });
    await user.click(quickUnwatchBtn);
    expect(removeWatchedTrader).not.toHaveBeenCalled();

    await user.click(screen.getByRole('button', { name: '确认移除 鎏渊' }));

    await waitFor(() => {
      expect(removeWatchedTrader).toHaveBeenCalledWith('5108371059752839168');
    });
    expect(await screen.findByRole('tab', { name: /我的监控 \(0\)/ })).toBeInTheDocument();
    expect(screen.getByText(/尚未添加监控带单员/)).toBeInTheDocument();
  }, 15000);

  it('formats large entry_price, mark_price, and pnl with thousands separators while preserving low-price decimals in Square futures_share cards (#245)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge({
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [
          {
            id: 'sq-fmt-1',
            card_type: 'TEXT',
            is_long_article: false,
            title: null,
            body: 'BTC 大额实盘持仓复盘',
            author_id: 'u-fmt-1',
            username: 'tianqing_eth',
            author_name: '天晴ETH',
            author_avatar: null,
            author_verified: true,
            author_verification_type: 1,
            published_at_sec: 1796539100,
            images: [],
            coin_tags: [],
            hashtags: [],
            futures_share: {
              symbol: 'BTCUSDC',
              position_side: 'LONG',
              leverage: 20,
              entry_price: '64195.0',
              mark_price: '48168.9',
              pnl: '-1200290.82',
              return_rate_pct: -24.96,
            },
            quote_post: null,
            like_count: 10,
            comment_count: 2,
            quote_count: 1,
            share_count: 0,
            view_count: 500,
            web_link: null,
          },
          {
            id: 'sq-fmt-2',
            card_type: 'TEXT',
            is_long_article: false,
            title: null,
            body: '低价山寨币精度验证',
            author_id: 'u-fmt-2',
            username: 'micro_cap',
            author_name: '微盘观察',
            author_avatar: null,
            author_verified: false,
            author_verification_type: 0,
            published_at_sec: 1796539050,
            images: [],
            coin_tags: [],
            hashtags: [],
            futures_share: {
              symbol: 'DOGEUSDT',
              position_side: 'SHORT',
              leverage: 5,
              entry_price: '0.099000',
              mark_price: '0.088500',
              pnl: '18420.00',
              return_rate_pct: 53.03,
            },
            quote_post: null,
            like_count: 5,
            comment_count: 1,
            quote_count: 0,
            share_count: 0,
            view_count: 200,
            web_link: null,
          },
        ],
        has_more: false,
        fetched_at_ms: 1796539100000,
      }),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '广场' }));

    expect(await screen.findByText('开仓均价 64,195.0')).toBeInTheDocument();
    expect(screen.getByText('标记价 48,168.9')).toBeInTheDocument();
    expect(screen.getByText('盈亏 -1,200,290.82 USDT')).toBeInTheDocument();
    expect(screen.getByText('开仓均价 0.099000')).toBeInTheDocument();
    expect(screen.getByText('标记价 0.088500')).toBeInTheDocument();
    expect(screen.getByText('盈亏 18,420.00 USDT')).toBeInTheDocument();

    // Detail view uses the same card renderer and must keep formatting consistent
    await user.click(screen.getByRole('button', { name: /查看评论 \(2\)/ }));
    expect(await screen.findByRole('button', { name: '← 返回广场' })).toBeInTheDocument();
    expect(screen.getByText('开仓均价 64,195.0')).toBeInTheDocument();
    expect(screen.getByText('盈亏 -1,200,290.82 USDT')).toBeInTheDocument();
  }, 15000);

  it('exits Square detail view and lightbox back to feed when clicking already-active 广场 nav button (#248)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    const squareNavBtn = await screen.findByRole('button', { name: '广场' });
    await user.click(squareNavBtn);
    await user.click(await screen.findByRole('button', { name: /查看评论 \(27\)/ }));
    expect(await screen.findByRole('button', { name: '← 返回广场' })).toBeInTheDocument();

    await user.click(await screen.findByRole('button', { name: /查看大图 1/ }));
    const lightbox = await screen.findByRole('dialog', { name: '广场图片预览' });
    expect(document.querySelector('.bn-app-shell')).toHaveAttribute('inert');

    // Close lightbox first (top header is inert during modal lightbox), then clicking already-active 广场 nav exits detail back to feed list
    await user.click(within(lightbox).getByRole('button', { name: '关闭' }));
    await waitFor(() => {
      expect(screen.queryByRole('dialog', { name: '广场图片预览' })).not.toBeInTheDocument();
    });
    await user.click(screen.getByRole('button', { name: '广场' }));
    expect(screen.queryByRole('button', { name: '← 返回广场' })).not.toBeInTheDocument();
    expect(document.querySelectorAll('.sq-post-card').length).toBeGreaterThan(0);
  }, 15000);

  it('clamps extreme 1e20 cooldown, rejects malformed custom proxy URLs, and prevents 1e308 Infinity copy sizer rendering (#264)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    // 1) Futures copy sizer rejects 1e308 capital & stop loss without rendering Infinity or -∞
    const capInput = await screen.findByLabelText('我的参考本金');
    await user.clear(capInput);
    await user.type(capInput, '1e308');
    expect(await screen.findByText(/参考本金需在 0 至 1,000,000,000 USDT 之间/)).toBeInTheDocument();
    expect(screen.queryByText(/Infinity/)).not.toBeInTheDocument();
    expect(screen.queryByText(/-∞/)).not.toBeInTheDocument();

    const slInput = screen.getByLabelText('止损幅度假设');
    await user.clear(slInput);
    await user.type(slInput, '1e308');
    expect(await screen.findByText(/止损幅度假设需在 0% 至 100% 之间/)).toBeInTheDocument();
    expect(screen.queryByText(/Infinity/)).not.toBeInTheDocument();

    // 2) Settings drawer clamps 1e20 cooldown to 86400 and rejects protocol-less custom proxy before IPC
    await user.click(screen.getByRole('button', { name: '系统设置（通知、网络代理、只读 API 与版本更新）' }));
    const cooldownInput = await screen.findByLabelText('同标的防轰炸冷却秒数');
    await user.clear(cooldownInput);
    await user.type(cooldownInput, '1e20');
    fireEvent.blur(cooldownInput);
    await waitFor(() => {
      expect(bridge.saveSettings).toHaveBeenCalledWith(
        expect.objectContaining({ phone_cooldown_secs: 86400 }),
      );
    });

    const netTab = screen.getByRole('tab', { name: /免梯网络/ });
    await user.click(netTab);
    await user.click(screen.getByLabelText('固定自定义代理地址'));
    const proxyInput = await screen.findByLabelText('自定义代理地址');
    await user.clear(proxyInput);
    await user.type(proxyInput, '127.0.0.1:7890');
    const callCountBefore = vi.mocked(bridge.saveSettings).mock.calls.length;
    await user.click(screen.getByRole('button', { name: '应用' }));
    expect(await screen.findByText(/必须以 http:\/\/、https:\/\/、socks5:\/\/ 或 socks5h:\/\/ 开头/)).toBeInTheDocument();
    expect(vi.mocked(bridge.saveSettings).mock.calls.length).toBe(callCountBefore);
  }, 15000);

  it('unlocks update button immediately with guidance when Windows installAppUpdate resolves true (#300 #338)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge({
      checkAppUpdate: vi.fn().mockResolvedValue({
        supported: true,
        update_available: true,
        current_version: '0.5.16',
        latest_version: '0.5.17',
        release_notes: '体验优化',
        published_at: '2026-12-09T01:00:00Z',
        release_url: 'https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.17',
      }),
      installAppUpdate: vi.fn().mockResolvedValue(true),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '更新 v0.5.17' }));
    await user.click(await screen.findByRole('button', { name: '立即在线更新并重启' }));
    await user.click(await screen.findByRole('button', { name: '确认下载并安装' }));

    expect(await screen.findByText(/已启动安装程序/)).toBeInTheDocument();
    expect(screen.queryByRole('progressbar')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '立即在线更新并重启' })).not.toBeDisabled();
  }, 15000);

  it('shows release download CTA without in-app install button when update_available is true but supported is false (#337)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge({
      checkAppUpdate: vi.fn().mockResolvedValue({
        supported: false,
        update_available: true,
        current_version: '0.5.23',
        latest_version: '0.5.99',
        release_notes: '跨平台便携版与移动端版本感知',
        published_at: '2026-12-10T01:00:00Z',
        release_url: 'https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.99',
      }),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '更新 v0.5.99' }));

    expect(await screen.findByText('发现新版本 v0.5.99')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '立即在线更新并重启' })).not.toBeInTheDocument();
    const downloadBtn = screen.getByRole('button', { name: '前往 GitHub Releases 下载' });
    await user.click(downloadBtn);
    expect(bridge.openExternalUrl).toHaveBeenCalledWith(
      'https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.99',
    );
  }, 15000);

  it('renders long multi-line release_notes inside a bounded scrollable container (#389)', async () => {
    const user = userEvent.setup();
    const longNotes = Array.from({ length: 24 }, (_, idx) => `- 修复核心稳定性条目 #${idx + 1}`).join('\n');
    const bridge = createMockBridge({
      checkAppUpdate: vi.fn().mockResolvedValue({
        supported: true,
        update_available: true,
        current_version: '0.5.27',
        latest_version: '0.5.28',
        release_notes: longNotes,
        published_at: '2026-12-11T01:00:00Z',
        release_url: 'https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.28',
      }),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '更新 v0.5.28' }));

    const notesBox = await screen.findByTestId('update-release-notes');
    expect(notesBox).toHaveTextContent('修复核心稳定性条目 #1');
    expect(notesBox).toHaveTextContent('修复核心稳定性条目 #24');
    expect(notesBox.style.overflowY).toBe('auto');
    expect(Number.parseInt(notesBox.style.maxHeight, 10)).toBeGreaterThan(0);
    expect(Number.parseInt(notesBox.style.maxHeight, 10)).toBeLessThanOrEqual(240);
  }, 15000);

  it('configures EventDrivenAoying catalyst & operates on-chain meme radar paper sniper (#315)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    await user.click(await screen.findByRole('button', { name: 'AI 策略' }));
    expect(await screen.findByText(/AI 量化回测 · 模拟盘 · 币安测试网 \(Testnet\) 自动托管/)).toBeInTheDocument();

    // 1) Configure EventDrivenAoying + catalyst bias + note and save
    await user.selectOptions(screen.getByLabelText('主执行策略预设'), 'EventDrivenAoying');
    await user.selectOptions(screen.getByLabelText('事件催化剂预期方向'), 'Bullish');
    await user.type(screen.getByLabelText('核心事件催化剂笔记'), 'ETF 催化预期发酵');
    await user.click(screen.getByRole('button', { name: '仅保存配置 / 停止托管' }));

    await waitFor(() => {
      expect(bridge.saveStrategyConfig).toHaveBeenCalledWith(
        expect.objectContaining({
          preset: 'EventDrivenAoying',
          event_catalyst: expect.objectContaining({
            bias: 'Bullish',
            catalyst_note: 'ETF 催化预期发酵',
          }),
        }),
      );
    });

    // 2) Switch to 链上 P 小将 · 枯坐抓金狗 tab, scan & test paper snipe + rug block + close
    await user.click(screen.getByRole('tab', { name: '链上 P 小将 · 枯坐抓金狗' }));
    expect(await screen.findByText(/链上 P 小将 · 枯坐抓金狗雷达/)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '立即扫链' }));
    expect(bridge.scanGoldenDogsNow).toHaveBeenCalled();

    expect(await screen.findByText('GOLDDOG')).toBeInTheDocument();
    expect(screen.getByText('RUGTRAP')).toBeInTheDocument();
    const rugBlockedBtn = screen.getByRole('button', { name: '高危禁止冲' });
    expect(rugBlockedBtn).toBeDisabled();

    const snipeBtns = screen.getAllByRole('button', { name: '模拟冲狗' });
    await user.click(snipeBtns[0]);
    expect(bridge.paperSnipeGoldenDog).toHaveBeenCalledWith(
      '7xKpDemoGoldenDogSolMint111111111111111111',
      'solana',
    );
    expect(await screen.findByText(/3\. 土狗模拟持仓 \(1\)/)).toBeInTheDocument();

    const dexButtons = screen.getAllByRole('button', { name: /DexScreener/ });
    await user.click(dexButtons[0]);
    expect(bridge.openExternalUrl).toHaveBeenCalledWith(
      'https://dexscreener.com/solana/pair-golddog-sol',
    );

    // Invalid reset capital input must show validation error and NOT silently reset to 20U
    const resetCapInput = screen.getByLabelText('链上金狗模拟盘初始资金');
    await user.clear(resetCapInput);
    await user.type(resetCapInput, '5');
    await user.click(screen.getByRole('button', { name: '重置模拟盘' }));
    expect(await screen.findByText(/超出允许范围/)).toBeInTheDocument();
    expect(bridge.resetPaperMemePortfolio).not.toHaveBeenCalled();

    // FDV range inputs save cleanly
    const minFdvInput = screen.getByLabelText('最低 FDV (USD)');
    await user.clear(minFdvInput);
    await user.type(minFdvInput, '45000');
    await user.click(screen.getByRole('button', { name: '保存扫链配置' }));
    await waitFor(() => {
      expect(bridge.saveMemeSniperConfig).toHaveBeenCalledWith(
        expect.objectContaining({
          min_fdv_usd: 45000,
        }),
      );
    });

    await user.click(screen.getByRole('button', { name: /立即模拟卖出/ }));
    expect(bridge.closePaperMemePosition).toHaveBeenCalled();
    expect(await screen.findByText(/4\. 最近模拟冲狗结算 \(1\)/)).toBeInTheDocument();
  }, 15000);

  it('supports indeterminate update progress, install confirmation cancel/confirm, version ignore persistence, and reqSeq deduplication (#338)', async () => {
    window.localStorage?.removeItem('bcm.ignored_update_version');
    const user = userEvent.setup();
    let progressCb: ((p: { downloaded_bytes: number; total_bytes: number | null; percent: number | null }) => void) | null = null;
    let resolveSlowCheck!: (v: typeof releaseUpdate | typeof noUpdate) => void;
    let checkCount = 0;

    const releaseUpdate = {
      supported: true,
      update_available: true,
      current_version: '0.1.0',
      latest_version: '0.2.0',
      release_notes: '修复代理与更新进度提示',
      published_at: '2026-12-06T17:00:00Z',
      release_url: 'https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.2.0',
    };
    const noUpdate = {
      supported: true,
      update_available: false,
      current_version: '0.1.0',
      latest_version: '0.1.0',
      release_notes: null,
      published_at: null,
      release_url: 'https://github.com/Aw999Lab/bcm-terminal/releases/latest',
    };

    const checkAppUpdate = vi.fn().mockImplementation(() => {
      checkCount += 1;
      if (checkCount === 1) {
        return new Promise<typeof releaseUpdate | typeof noUpdate>((resolve) => {
          resolveSlowCheck = resolve;
        });
      }
      return Promise.resolve(releaseUpdate);
    });

    let resolveInstall!: (v: boolean) => void;
    const installAppUpdate = vi.fn().mockImplementation(async () => {
      progressCb?.({ downloaded_bytes: 1_048_576, total_bytes: null, percent: null });
      return new Promise<boolean>((resolve) => {
        resolveInstall = resolve;
      });
    });

    const bridge = createMockBridge({
      checkAppUpdate,
      installAppUpdate,
      onAppUpdateProgress: vi.fn().mockImplementation(async (cb) => {
        progressCb = cb;
        return () => {};
      }),
    });

    render(<App bridge={bridge} />);

    const footer = document.querySelector('.bn-footer') as HTMLElement;
    const settingsBtn = within(footer).getByRole('button', { name: /网络模式:/ });
    await user.click(settingsBtn);
    const drawer = await screen.findByRole('dialog', { name: '通知与网络配置抽屉' });
    await user.click(within(drawer).getByRole('tab', { name: '版本更新' }));

    // Trigger check #2 manually (returns releaseUpdate immediately), then resolve slower mount check #1 with noUpdate:
    // reqSeq guard must preserve newer releaseUpdate!
    const checkBtn = within(drawer).getByRole('button', { name: '检查更新' });
    await waitFor(() => expect(checkBtn).not.toBeDisabled());
    await user.click(checkBtn);
    expect(await within(drawer).findByRole('button', { name: '立即在线更新并重启' })).toBeInTheDocument();

    resolveSlowCheck(noUpdate);
    await waitFor(() => {
      expect(within(drawer).getByRole('button', { name: '立即在线更新并重启' })).toBeInTheDocument();
    });

    // Release link is clickable & routed through controlled openExternalUrl
    const releaseBtn = within(drawer).getByRole('button', { name: '前往 GitHub Releases 下载' });
    await user.click(releaseBtn);
    expect(bridge.openExternalUrl).toHaveBeenCalledWith(
      'https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.2.0',
    );

    // Click install -> shows confirmation first -> cancel aborts install
    await user.click(within(drawer).getByRole('button', { name: '立即在线更新并重启' }));
    expect(within(drawer).getByText(/确认下载并安装 v0\.2\.0/)).toBeInTheDocument();
    await user.click(within(drawer).getByRole('button', { name: '取消' }));
    expect(installAppUpdate).not.toHaveBeenCalled();

    // Confirm install -> unknown total_bytes displays 已下载 1.0 MB & indeterminate bar, and unlocks immediately after resolving true
    await user.click(within(drawer).getByRole('button', { name: '立即在线更新并重启' }));
    await user.click(within(drawer).getByRole('button', { name: '确认下载并安装' }));
    expect(await within(drawer).findByText(/已下载 1\.0 MB/)).toBeInTheDocument();
    const progressBar = within(drawer).getByRole('progressbar', { name: '在线更新下载进度' });
    expect(progressBar).not.toHaveAttribute('aria-valuenow');
    act(() => {
      resolveInstall(true);
    });
    expect(await within(drawer).findByText(/已启动安装程序/)).toBeInTheDocument();

    // Ignore version persists across remount and hides topbar update badge
    await user.click(within(drawer).getByRole('button', { name: '忽略此版本' }));
    expect(window.localStorage.getItem('bcm.ignored_update_version')).toBe('0.2.0');
    expect(screen.queryByRole('button', { name: '更新 v0.2.0' })).not.toBeInTheDocument();
  }, 15000);

  it('handles #301 settings copy/CoinGlass card and #311 footer idle, Futures reconnect/refetch, AnomalyRadar stale & Trader stale banner', async () => {
    const user = userEvent.setup();
    let wsStatusCb: ((st: {
      symbol: string;
      interval: string;
      connected: boolean;
      reconnecting: boolean;
      using_proxy: boolean;
      active_endpoint: string;
      last_error: string | null;
      last_frame_at_ms: number | null;
      connected_at_ms: number | null;
      reconnect_count: number;
    }) => void) | null = null;
    let anomalyStatusCb: ((st: {
      connected: boolean;
      using_proxy: boolean;
      active_endpoint: string;
      last_error: string | null;
      last_frame_at_ms: number | null;
      total_frames: number;
    }) => void) | null = null;

    const baseBridge = createMockBridge();
    const baseSnap = await baseBridge.getTraderSnapshot('5108371059752839168', '30D');
    const getFuturesMarketSnapshot = vi
      .fn()
      .mockImplementation((symbol: string, interval: string) =>
        baseBridge.getFuturesMarketSnapshot(symbol, interval),
      );

    const bridge = createMockBridge({
      getEndpointHealth: vi.fn().mockResolvedValue([
        { base_url: 'https://fapi.binance.com', latency_ms: null, healthy: true, via_proxy: false, last_error: null },
        { base_url: 'https://www.binance.com', latency_ms: null, healthy: true, via_proxy: false, last_error: null },
      ]),
      getFuturesMarketSnapshot,
      onFuturesWsStatus: vi.fn().mockImplementation(async (cb) => {
        wsStatusCb = cb;
        return () => {};
      }),
      onAnomalyWsStatus: vi.fn().mockImplementation(async (cb) => {
        anomalyStatusCb = cb;
        return () => {};
      }),
      getTraderSnapshot: vi.fn().mockResolvedValue({
        ...baseSnap,
        fetched_at_ms: Date.now() - 180_000,
      }),
    });

    render(<App bridge={bridge} />);

    // Footer shows initial unprobed idle status instead of false 0ms (#311)
    const footer = document.querySelector('.bn-footer') as HTMLElement;
    expect(await within(footer).findByText(/节点连通性待检测 · 点击诊断/)).toBeInTheDocument();

    // Settings drawer #301 checks: CoinGlass dedicated card, phone seconds unit, readonly hint excludes 允许合约
    await user.click(within(footer).getByRole('button', { name: /网络模式:/ }));
    const drawer = await screen.findByRole('dialog', { name: '通知与网络配置抽屉' });
    await user.click(within(drawer).getByRole('tab', { name: '通知与电话' }));
    expect(within(drawer).getByText(/衍生品爆仓数据源增强/)).toBeInTheDocument();
    expect(within(drawer).getByText(/最小 60 秒/)).toBeInTheDocument();
    await user.click(within(drawer).getByRole('tab', { name: '只读 API 对照' }));
    expect(within(drawer).getByText(/切勿勾选“允许合约”/)).toBeInTheDocument();
    await user.click(within(drawer).getByRole('button', { name: '关闭' }));

    // Futures workspace #311: WS reconnect indicator & refetch button
    act(() => {
      wsStatusCb?.({
        symbol: 'BTCUSDT',
        interval: '15m',
        connected: false,
        reconnecting: true,
        using_proxy: false,
        active_endpoint: 'fstream.binance.com',
        last_error: 'heartbeat timeout',
        last_frame_at_ms: Date.now() - 20_000,
        connected_at_ms: null,
        reconnect_count: 1,
      });
    });
    expect(await screen.findByText('行情已暂停/重连中')).toBeInTheDocument();
    const callsBefore = getFuturesMarketSnapshot.mock.calls.length;
    await user.click(screen.getByRole('button', { name: '重拉行情' }));
    await waitFor(() => {
      expect(getFuturesMarketSnapshot.mock.calls.length).toBeGreaterThan(callsBefore);
    });

    // Anomaly radar #311: stale frame (>15s) displays 行情流停滞
    await user.click(screen.getByRole('button', { name: '数据与异动' }));
    act(() => {
      anomalyStatusCb?.({
        connected: true,
        using_proxy: false,
        active_endpoint: 'fstream.binance.com',
        last_error: null,
        last_frame_at_ms: Date.now() - 25_000,
        total_frames: 12,
      });
    });
    expect(await screen.findByText(/行情流停滞/)).toBeInTheDocument();

    // LeadTraderDetailView #311: >2min fetched_at_ms shows stale snapshot warning
    await user.click(screen.getByRole('button', { name: '跟单交易' }));
    const detailBtns = await screen.findAllByRole('button', { name: /^穿透详情/ });
    await user.click(detailBtns[0]);
    expect(await screen.findByText(/当前仓位数据更新于/)).toBeInTheDocument();
  });

  it('keeps copy-lobby skeletons steady, localizes time-range/badges, and guards a11y/reduced-motion (#298, #312, #369)', async () => {
    const user = userEvent.setup();
    let resolveLobby!: (page: Awaited<ReturnType<ReturnType<typeof createMockBridge>['queryCopyLobby']>>) => void;
    const baseBridge = createMockBridge();
    const bridge = createMockBridge({
      getFuturesMarketSnapshot: vi.fn(
        () => new Promise<Awaited<ReturnType<typeof baseBridge.getFuturesMarketSnapshot>>>(() => {}),
      ),
      getDerivativesOverview: vi.fn(async (sym, period) => {
        const ov = await baseBridge.getDerivativesOverview(sym, period);
        return { ...ov, recent_liquidations: [] };
      }),
      getCachedCopyLobby: vi.fn().mockResolvedValue(null),
      queryCopyLobby: vi.fn(
        () =>
          new Promise<Awaited<ReturnType<typeof baseBridge.queryCopyLobby>>>((res) => {
            resolveLobby = res;
          }),
      ),
      getAnomalyWsStatus: vi.fn().mockResolvedValue({
        connected: false,
        active_endpoint: '',
        using_proxy: false,
        total_frames: 0,
        total_liq_events: 0,
        last_error: 'ws proxy connect timed out',
      }),
    });

    render(<App bridge={bridge} />);

    // 1) Desktop nav has aria-current="page" on active section (#369)
    const futuresNav = screen.getByRole('button', { name: '合约' });
    expect(futuresNav).toHaveAttribute('aria-current', 'page');

    // 2) Futures orderbook renders steady skeleton rows while depth is null (#298)
    const emptyDepthMsg = await screen.findByText(/等待 BTCUSDT 实时盘口深度/);
    expect(emptyDepthMsg).toBeInTheDocument();

    // 3) Copy Trading skeleton keeps section header + .ct-skeleton-card and localizes 30天 after load (#298)
    await user.click(screen.getByRole('button', { name: '跟单交易' }));
    expect(screen.getByRole('button', { name: '跟单交易' })).toHaveAttribute('aria-current', 'page');
    expect(await screen.findByText(/正在加载公域带单项目/)).toBeInTheDocument();
    expect(document.querySelectorAll('.ct-skeleton-card').length).toBe(4);
    expect(document.querySelector('h2.ct-section-title')).toBeTruthy();

    const demoLobby = await baseBridge.queryCopyLobby({
      page_number: 1,
      page_size: 20,
      time_range: '30D',
      data_type: 'PNL',
      nickname: '',
      hide_full: false,
    });
    resolveLobby(demoLobby);
    expect(await screen.findByText('收益率 (30天)')).toBeInTheDocument();

    // 4) AnomalyRadarView localizes ws last_error & exposes single-stop ar-sym-btn without duplicate row tabindex (#312, #369, #492)
    await user.click(screen.getByRole('button', { name: '数据与异动' }));
    expect(await screen.findByText(/代理连接或握手失败/)).toBeInTheDocument();
    expect(screen.getByLabelText('自定义合约代码')).toBeInTheDocument();
    const radarSymBtns = document.querySelectorAll('.ar-container table.bn-tbl tbody tr button.ar-sym-btn');
    expect(radarSymBtns.length).toBeGreaterThan(0);
    expect(document.querySelectorAll('.ar-container table.bn-tbl tbody tr[tabindex="0"]')).toHaveLength(0);

    // 5) AutoStrategyView uses Chinese labels, aria-expanded, and role="tablist" (#298, #369)
    await user.click(screen.getByRole('button', { name: 'AI 策略' }));
    expect(await screen.findByRole('button', { name: '紧急一键全平' })).toBeInTheDocument();
    const apiToggleBtn = screen.getByRole('button', { name: '配置 Testnet API 与 AI 过滤' });
    expect(apiToggleBtn).toHaveAttribute('aria-expanded', 'false');
    await user.click(apiToggleBtn);
    expect(apiToggleBtn).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByLabelText('AI 接口地址')).toBeInTheDocument();
    expect(screen.getByLabelText('AI 模型名称')).toBeInTheDocument();
    expect(screen.getByLabelText('AI 密钥')).toBeInTheDocument();
  }, 15000);

  it('refreshes strategy state after Kill Switch failure in AutoStrategyView (#362)', async () => {
    const user = userEvent.setup();
    const initialState = buildDemoStrategyState();
    const partialRefreshedState = {
      ...initialState,
      portfolio: {
        ...initialState.portfolio,
        kill_switch_triggered: true,
        circuit_breaker_reason: 'Testnet 平仓部分失败',
      },
    };
    const getStrategyState = vi
      .fn()
      .mockResolvedValueOnce(initialState)
      .mockResolvedValueOnce(partialRefreshedState);
    const bridge = createMockBridge({
      getStrategyState,
      triggerStrategyKillSwitch: vi.fn().mockRejectedValue(new Error('SOLUSDT 平仓失败')),
    });
    render(<App bridge={bridge} />);

    await user.click(await screen.findByRole('button', { name: 'AI 策略' }));
    const killBtn = await screen.findByRole('button', { name: '紧急一键全平' });
    await user.click(killBtn);
    expect(bridge.triggerStrategyKillSwitch).not.toHaveBeenCalled();
    await user.click(await screen.findByRole('button', { name: '确认一键全平' }));

    expect(await screen.findByText(/SOLUSDT 平仓失败/)).toBeInTheDocument();
    await waitFor(() => {
      expect(getStrategyState).toHaveBeenCalledTimes(2);
    });
  }, 15000);

  it('preserves Academy active lesson, track/search filters, and quiz state after jumping to practice tab and returning (#352)', async () => {
    window.localStorage?.removeItem('bcm_academy_completed_v1');
    const user = userEvent.setup();
    const bridge = createMockBridge();
    render(<App bridge={bridge} />);

    // 1. Open Academy, filter to 仓位风控, search 时间线, select 第 03 课, and answer quiz
    await user.click(await screen.findByRole('button', { name: '学院' }));
    expect(await screen.findByText('币安合约跟单实战交易学院')).toBeInTheDocument();

    await user.click(screen.getByRole('tab', { name: '仓位风控' }));
    const searchInput = screen.getByLabelText('离线搜索交易学院课程') as HTMLInputElement;
    await user.type(searchInput, '时间线');
    const syllabus = screen.getByRole('complementary', { name: '12 节课程目录' });
    await user.click(within(syllabus).getByRole('tab', { name: /第 03 课/ }));
    expect(screen.getByRole('heading', { level: 2 })).toHaveTextContent('识别操作时间线');

    await user.click(screen.getByRole('button', { name: /A\. 这是典型的顺势金字塔加仓/ }));
    expect(screen.getByText(/解析提示：/)).toBeInTheDocument();

    // 2. Jump to Copy Trading via practice button, then return via top nav 学院
    await user.click(screen.getByRole('button', { name: '去跟单大厅查看操作时间线' }));
    expect(screen.getByRole('button', { name: '跟单交易' })).toHaveAttribute('aria-current', 'page');

    await user.click(screen.getByRole('button', { name: '学院' }));
    expect(screen.getByRole('button', { name: '学院' })).toHaveAttribute('aria-current', 'page');

    // 3. Assert 第 03 课, track/search filter, and quiz explanation are preserved
    expect(screen.getByRole('heading', { level: 2 })).toHaveTextContent('识别操作时间线');
    expect(screen.getByRole('tab', { name: '仓位风控' })).toHaveAttribute('aria-selected', 'true');
    expect((screen.getByLabelText('离线搜索交易学院课程') as HTMLInputElement).value).toBe('时间线');
    expect(screen.getByText(/解析提示：/)).toBeInTheDocument();

    // 4. Marking completed marks 第 03 课 (not 第 01 课)
    const reader = screen.getByRole('article', { name: '课程正文' });
    await user.click(within(reader).getByRole('button', { name: '标记本课已学完' }));
    expect(screen.getByText(/已完成 1 \/ 12 课/)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '清空搜索关键词' }));
    const restoredSyllabus = screen.getByRole('complementary', { name: '12 节课程目录' });
    const lesson01 = within(restoredSyllabus).getByRole('tab', { name: /第 01 课/ });
    const lesson03 = within(restoredSyllabus).getByRole('tab', { name: /第 03 课/ });
    expect(lesson03).toHaveTextContent('已学完');
    expect(lesson01).not.toHaveTextContent('已学完');
  }, 15000);

  it('accepts fresher TraderPositionsDelta even when range-switch updated stats fetched_at_ms ahead of positions_fetched_at_ms (#457)', async () => {
    const user = userEvent.setup();
    const hooks: { emitDelta?: (d: TraderPositionsDelta) => void } = {};
    const baseSnap = DEMO_TRADER_SNAPSHOTS['5108371059752839168'];
    const posTs = 2_000_000_000_000;
    const statsTs = posTs + 20_000;
    const rangedSnap: TraderFullSnapshot = {
      ...baseSnap,
      time_range: '7D',
      fetched_at_ms: statsTs,
      positions_fetched_at_ms: posTs,
      positions: [
        {
          ...baseSnap.positions[0],
          symbol: 'BTCUSDT',
          qty: 1.25,
        },
      ],
    };

    const bridge = createMockBridge({
      getTraderSnapshot: vi.fn().mockResolvedValue(rangedSnap),
      onTraderPositionsDelta: vi.fn().mockImplementation((cb) => {
        hooks.emitDelta = cb;
        return Promise.resolve(() => {});
      }),
    });

    render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '跟单交易' }));
    await user.click(await screen.findByText('鎏渊'));
    await screen.findByText(/1\.25/);

    // Poller delta started at posTs + 5_000 (< statsTs, > posTs) must NOT be dropped!
    await act(async () => {
      hooks.emitDelta?.({
        portfolio_id: baseSnap.portfolio_id,
        fetched_at_ms: posTs + 5_000,
        margin_balance_usdt: rangedSnap.margin_balance_usdt,
        leverage_summary: rangedSnap.leverage_summary,
        positions: [
          {
            ...baseSnap.positions[0],
            symbol: 'BTCUSDT',
            qty: 3.75,
          },
        ],
      });
    });

    expect(await screen.findByText(/3\.75/)).toBeInTheDocument();
  }, 15000);

  it('shows stale positions banner based on positions_fetched_at_ms and keeps range when Closed snapshot has newer positions (#457)', async () => {
    const user = userEvent.setup();
    const baseSnap = DEMO_TRADER_SNAPSHOTS['5108371059752839168'];
    const now = Date.now();
    const stalePosSnap: TraderFullSnapshot = {
      ...baseSnap,
      time_range: '30D',
      fetched_at_ms: now, // stats freshly refreshed on range switch
      positions_fetched_at_ms: now - 180_000, // positions are >2min stale
    };
    const closedNewerPosSnap: TraderFullSnapshot = {
      ...baseSnap,
      status: 'Closed',
      time_range: '7D',
      fetched_at_ms: now - 5_000, // stats slightly older than `stalePosSnap.fetched_at_ms`
      positions_fetched_at_ms: now - 1_000, // positions are NEWER than `stalePosSnap.positions_fetched_at_ms`
    };
    const getTraderSnapshot = vi
      .fn()
      .mockResolvedValueOnce(stalePosSnap)
      .mockResolvedValueOnce(closedNewerPosSnap);

    const bridge = createMockBridge({ getTraderSnapshot });
    render(<App bridge={bridge} />);

    await user.click(await screen.findByRole('button', { name: '跟单交易' }));
    await user.click(await screen.findByText('鎏渊'));

    // Stale-positions banner must show using positions_fetched_at_ms even though fetched_at_ms == now
    expect(await screen.findByText(/当前仓位数据更新于 3 分钟前/)).toBeInTheDocument();

    // Switch time range to 7D -> receives Closed snapshot with newer positions_fetched_at_ms
    await user.selectOptions(screen.getByLabelText('统计周期'), '7D');
    await waitFor(() => {
      expect(getTraderSnapshot).toHaveBeenCalledWith(baseSnap.portfolio_id, '7D');
    });
    expect(screen.getByLabelText('统计周期')).toHaveValue('7D');
  }, 15000);

  it('hides header demo button outside sandbox/debug mode while keeping it in Settings drawer, and sets ticker-tape overflow fade attributes (#558)', async () => {
    const user = userEvent.setup();
    const bridge = createMockBridge();
    const { unmount } = render(<App bridge={bridge} />);

    // Default live mode: header must NOT expose the test/demo button
    const header = document.querySelector('header.bn-header') as HTMLElement;
    expect(header).toBeTruthy();
    await waitFor(() => {
      expect(within(header).queryByRole('button', { name: /模拟信号/ })).not.toBeInTheDocument();
    });

    // TickerTapeBar sets data-overflow-right / data-overflow-left based on scroll geometry
    const tape = document.querySelector('.ticker-tape') as HTMLElement;
    expect(tape).toBeTruthy();
    let scrollLeftVal = 0;
    Object.defineProperty(tape, 'clientWidth', { configurable: true, value: 360 });
    Object.defineProperty(tape, 'scrollWidth', { configurable: true, value: 640 });
    Object.defineProperty(tape, 'scrollLeft', {
      configurable: true,
      get: () => scrollLeftVal,
      set: (v: number) => {
        scrollLeftVal = v;
      },
    });
    act(() => {
      window.dispatchEvent(new Event('resize'));
    });
    await waitFor(() => {
      expect(tape).toHaveAttribute('data-overflow-right', 'true');
    });
    expect(tape).not.toHaveAttribute('data-overflow-left');

    scrollLeftVal = 120;
    fireEvent.scroll(tape);
    await waitFor(() => {
      expect(tape).toHaveAttribute('data-overflow-left', 'true');
      expect(tape).toHaveAttribute('data-overflow-right', 'true');
    });

    // Settings drawer still provides the demo alert trigger
    await user.click(screen.getByRole('button', { name: '系统设置（通知、网络代理、只读 API 与版本更新）' }));
    expect(await screen.findByRole('button', { name: '模拟信号弹窗' })).toBeInTheDocument();
    unmount();

    // Sandbox mode keeps header demo trigger visible
    const sandboxBridge = createMockBridge({
      getRuntimeProfile: vi.fn().mockResolvedValue({
        profile: 'dogfood',
        sandbox: true,
        db_degraded: false,
        db_error_summary: null,
        has_alert_overlay: false,
        startup_warnings: [],
        app_version: '0.5.33',
      }),
    });
    render(<App bridge={sandboxBridge} />);
    expect(await screen.findByRole('button', { name: '模拟信号弹窗' })).toBeInTheDocument();
  }, 15000);

  it('surfaces startup and online resync checkAppUpdate error in settings drawer (#629)', async () => {
    const user = userEvent.setup();
    const checkAppUpdate = vi
      .fn()
      .mockRejectedValueOnce(new Error('GitHub API request timed out'))
      .mockRejectedValueOnce(new Error('proxy connection refused'));
    const bridge = createMockBridge({ checkAppUpdate });

    render(<App bridge={bridge} />);
    await waitFor(() => {
      expect(checkAppUpdate).toHaveBeenCalledTimes(1);
    });

    await user.click(await screen.findByRole('button', { name: /系统设置.*网络/ }));
    await user.click(await screen.findByRole('tab', { name: '版本更新' }));

    expect(screen.queryByText(/尚未完成在线更新检查/)).not.toBeInTheDocument();
    const alertBox = await screen.findByRole('alert');
    expect(alertBox).toHaveTextContent(/超时|GitHub|网络|代理/);

    // Online recovery retry error also updates updateError
    act(() => {
      window.dispatchEvent(new Event('online'));
    });
    await waitFor(() => {
      expect(checkAppUpdate).toHaveBeenCalledTimes(2);
    });
    await waitFor(() => {
      expect(screen.getByRole('alert')).toHaveTextContent(/代理|连接被拒绝|网络/);
    });
  }, 15000);

  it('syncs settings-updated events in main App when idle and shows alert-overlay-fallback toast on desktop (#634)', async () => {
    let settingsCb: ((s: Awaited<ReturnType<BcmBridge['getSettings']>>) => void) | null = null;
    let fallbackCb: ((ev: Parameters<BcmBridge['onAlertEvent']>[0] extends (ev: infer E) => void ? E : never) => void) | null = null;
    let silentCb: ((ev: Parameters<BcmBridge['onAlertToastSilentUpdate']>[0] extends (ev: infer E) => void ? E : never) => void) | null = null;
    const bridge = createMockBridge({
      getRuntimeProfile: vi.fn().mockResolvedValue({
        profile: null,
        sandbox: false,
        has_alert_overlay: true,
        app_version: '0.5.37',
        db_degraded: false,
      }),
      onSettingsUpdated: vi.fn().mockImplementation(async (cb) => {
        settingsCb = cb;
        return () => {};
      }),
      onAlertOverlayFallback: vi.fn().mockImplementation(async (cb) => {
        fallbackCb = cb;
        return () => {};
      }),
      onAlertToastSilentUpdate: vi.fn().mockImplementation(async (cb) => {
        silentCb = cb;
        return () => {};
      }),
    });
    const baseSettings = await bridge.getSettings();

    render(<App bridge={bridge} />);
    await waitFor(() => {
      expect(settingsCb).not.toBeNull();
      expect(fallbackCb).not.toBeNull();
      expect(silentCb).not.toBeNull();
    });

    act(() => {
      settingsCb?.({
        ...baseSettings,
        theme: 'Light',
        popup_enabled: true,
      });
    });
    await waitFor(() => {
      expect(document.documentElement.getAttribute('data-theme')).toBe('light');
    });

    // Redacted custom_proxy echo after local save must preserve plaintext URL and not re-probe/invalidate caches
    const clearCallsBeforeProxy = vi.mocked(bridge.getEndpointHealth).mock.calls.length;
    await act(async () => {
      settingsCb?.({
        ...baseSettings,
        theme: 'Light',
        popup_enabled: true,
        proxy_mode: { kind: 'custom_proxy', url: 'http://user:secret@127.0.0.1:7890' },
      });
    });
    act(() => {
      settingsCb?.({
        ...baseSettings,
        theme: 'Light',
        popup_enabled: true,
        proxy_mode: { kind: 'custom_proxy', url: 'http://***:***@127.0.0.1:7890' },
      });
    });
    expect(vi.mocked(bridge.getEndpointHealth).mock.calls.length).toBe(clearCallsBeforeProxy);

    // While a local theme/settings save is in-flight, stale backend settings-updated must NOT clobber local state
    let resolveSave!: () => void;
    const pendingSave = new Promise<void>((res) => {
      resolveSave = res;
    });
    vi.mocked(bridge.saveSettings).mockImplementationOnce(() => pendingSave);
    fireEvent.click(screen.getByRole('button', { name: '切换主题' }));
    await waitFor(() => {
      expect(document.documentElement.getAttribute('data-theme')).toBe('dark');
    });
    act(() => {
      settingsCb?.({
        ...baseSettings,
        theme: 'Light',
        popup_enabled: true,
      });
    });
    expect(document.documentElement.getAttribute('data-theme')).toBe('dark');
    await act(async () => {
      resolveSave();
      await Promise.resolve();
    });

    // Even on desktop with has_alert_overlay=true and popup_enabled=true, alert-overlay-fallback must render and survive silent updates
    act(() => {
      fallbackCb?.({
        id: 'fallback-1',
        category: 'MarketAnomaly',
        severity: 'Important',
        cooldown_key: 'fb:1',
        title: 'BTCUSDT 突破 98000',
        summary: '独立悬浮窗建窗失败，回退主窗展示',
        symbol: 'BTCUSDT',
        timestamp_ms: Date.now(),
      });
    });
    expect(await screen.findByTestId('signal-toast-title')).toHaveTextContent('BTCUSDT 突破 98000');

    act(() => {
      silentCb?.({
        id: 'fallback-1',
        category: 'MarketAnomaly',
        severity: 'Important',
        cooldown_key: 'fb:1',
        title: 'BTCUSDT 突破 98500',
        summary: '静默刷新最新价格',
        symbol: 'BTCUSDT',
        timestamp_ms: Date.now(),
      });
    });
    expect(await screen.findByTestId('signal-toast-title')).toHaveTextContent('BTCUSDT 突破 98500');
  }, 15000);
});
