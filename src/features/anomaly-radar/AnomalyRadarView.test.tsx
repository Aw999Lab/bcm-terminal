import { Profiler } from 'react';
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { defaultBridge } from '../../bridge/client';
import type {
  AnomalyRuleConfig,
  BcmBridge,
  DerivativesOverview,
  ElfAnomalyItem,
} from '../../bridge/types';
import { createAnomalyStore } from '../../stores/anomalyStore';
import { AnomalyRadarView } from './AnomalyRadarView';

const DEFAULT_RULE_CONFIG: AnomalyRuleConfig = {
  rapid_move_1m_pct: 2.2,
  rapid_move_5m_pct: 4.0,
  volume_surge_mult: 3.5,
  whale_trade_usdt: 500_000,
  single_liq_usdt: 200_000,
  cascade_liq_60s_usdt: 500_000,
  extreme_funding_pct: 0.1,
  oi_surge_5m_pct: 3.0,
  symbol_cooldown_secs: 300,
  phone_on_rapid_move: false,
  phone_on_liquidation_cascade: false,
  phone_on_oi_funding: false,
};

function makeOverview(overrides: Partial<DerivativesOverview> = {}): DerivativesOverview {
  const startMs = new Date(2026, 11, 8, 10, 0, 0).getTime();
  return {
    symbol: 'BTCUSDT',
    period: '5m',
    mark_price: 96_000,
    index_price: 95_990,
    funding_rate_pct: 0.01,
    funding_interval_hours: 8,
    annualized_pct: 10.95,
    next_funding_time_ms: startMs + 8 * 3_600_000,
    current_oi_usdt: 20_200_000_000,
    oi_change_5m_pct: 0.45,
    oi_change_1h_pct: 1.8,
    top_trader_long_pct: 60,
    top_trader_short_pct: 40,
    top_trader_ls_ratio: 1.5,
    taker_buy_pct: 55,
    taker_sell_pct: 45,
    taker_bs_ratio: 1.22,
    liq_long_1h_usdt: 0,
    liq_short_1h_usdt: 0,
    oi_series: [
      { timestamp_ms: startMs, open_interest_qty: 197_916, open_interest_usdt: 19_000_000_000, change_pct: 0 },
      { timestamp_ms: startMs + 3_600_000, open_interest_qty: 204_166, open_interest_usdt: 19_600_000_000, change_pct: 3.16 },
      { timestamp_ms: startMs + 7_200_000, open_interest_qty: 210_416, open_interest_usdt: 20_200_000_000, change_pct: 3.06 },
    ],
    top_ls_series: [],
    taker_vol_series: [],
    liquidation_bands: [],
    funding_top_positive: [],
    funding_top_negative: [],
    recent_liquidations: [],
    coinglass_api_enhanced: false,
    fetched_at_ms: startMs + 7_200_000,
    ...overrides,
  };
}

function makeBridge(overview: DerivativesOverview): BcmBridge {
  return {
    ...defaultBridge,
    getDerivativesOverview: vi.fn().mockResolvedValue(overview),
    onDerivativesOverviewUpdated: vi.fn().mockResolvedValue(() => {}),
  };
}

function renderRadar(overview: DerivativesOverview) {
  const bridge = makeBridge(overview);
  return render(
    <AnomalyRadarView
      bridge={bridge}
      activeSymbol={overview.symbol}
      elfItems={[]}
      liveLiqs={[]}
      rules={[]}
      ruleConfig={DEFAULT_RULE_CONFIG}
      voicePhoneEnabled={false}
      onOpenSettingsDrawer={vi.fn()}
      onRefreshRules={vi.fn()}
      onRefreshConfig={vi.fn()}
      initialBtcOverview={overview.symbol === 'BTCUSDT' ? overview : null}
    />,
  );
}

describe('AnomalyRadarView OI trend scales & 1H liquidation scope (#139)', () => {
  it('renders OI Y-axis max/mid/min ticks, time span, interval %/$ delta, and interactive hover tooltip', async () => {
    const overview = makeOverview();
    renderRadar(overview);

    // Y-axis ticks for 19.00B -> 19.60B -> 20.20B inside OI trend card
    const oiHeading = await screen.findByText('合约持仓量 (OI) 趋势 (5m)');
    const oiCard = oiHeading.closest('.ar-card') as HTMLElement;
    expect(within(oiCard).getAllByText('$20.20B').length).toBeGreaterThanOrEqual(2);
    expect(within(oiCard).getByText('$19.60B')).toBeInTheDocument();
    expect(within(oiCard).getByText('$19.00B')).toBeInTheDocument();

    // Time span + X-axis endpoints (10:00 -> 11:00 -> 12:00)
    expect(screen.getByText('近 2h')).toBeInTheDocument();
    expect(screen.getByText('10:00')).toBeInTheDocument();
    expect(screen.getByText('11:00')).toBeInTheDocument();
    expect(screen.getByText('12:00')).toBeInTheDocument();

    // Interval change percentage and dollar delta
    expect(screen.getByText(/\+6\.32%/)).toBeInTheDocument();
    expect(screen.getByText(/\+\$1\.20B/)).toBeInTheDocument();

    // Hovering middle point shows interactive tooltip and mouseLeave hides it
    const chartRegion = screen.getByLabelText('合约持仓量 (OI) 趋势图');
    vi.spyOn(chartRegion, 'getBoundingClientRect').mockReturnValue({
      left: 0,
      top: 0,
      width: 300,
      height: 112,
      right: 300,
      bottom: 112,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    });

    fireEvent.mouseMove(chartRegion, { clientX: 150, clientY: 56 });
    const tooltip = screen.getByRole('status');
    expect(tooltip).toHaveTextContent('11:00');
    expect(tooltip).toHaveTextContent('$19.60B');
    expect(tooltip).toHaveTextContent('+3.16%');

    fireEvent.mouseLeave(chartRegion);
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
  });

  it('formats negative OI interval changes with leading minus sign (-$...) and higher precision when spread is narrow', async () => {
    const startMs = new Date(2026, 11, 8, 14, 0, 0).getTime();
    const overview = makeOverview({
      current_oi_usdt: 19_311_000_000,
      oi_series: [
        { timestamp_ms: startMs, open_interest_qty: 201_770, open_interest_usdt: 19_370_000_000, change_pct: 0 },
        { timestamp_ms: startMs + 300_000, open_interest_qty: 201_156, open_interest_usdt: 19_311_000_000, change_pct: -0.3 },
      ],
    });
    renderRadar(overview);

    expect(await screen.findByText(/-0\.30%/)).toBeInTheDocument();
    expect(screen.getByText(/-\$59\.00M/)).toBeInTheDocument();
    const oiHeading = screen.getByText('合约持仓量 (OI) 趋势 (5m)');
    const oiCard = oiHeading.closest('.ar-card') as HTMLElement;
    expect(within(oiCard).getByText('$19.37B')).toBeInTheDocument();
    expect(within(oiCard).getByText('$19.34B')).toBeInTheDocument();
    expect(within(oiCard).getAllByText('$19.31B').length).toBeGreaterThanOrEqual(2);
  });

  it('clearly labels 1H long/short liquidation cards as live-since-launch when unenhanced and CG-enhanced when enabled', async () => {
    const user = userEvent.setup();
    const unenhanced = makeOverview({
      liq_long_1h_usdt: 0,
      liq_short_1h_usdt: 0,
      coinglass_api_enhanced: false,
    });
    const { unmount } = renderRadar(unenhanced);

    const liveLabels = await screen.findAllByText(/启动后实时累计/);
    expect(liveLabels).toHaveLength(2);

    const longTipBtn = screen.getByRole('button', { name: '解释：1h 多单强平爆仓' });
    const shortTipBtn = screen.getByRole('button', { name: '解释：1h 空单强平爆仓' });
    await user.click(longTipBtn);
    const tip = await screen.findByRole('tooltip');
    expect(tip).toHaveTextContent('!forceOrder@arr');
    expect(tip).toHaveTextContent('CoinGlass API Key');

    await user.click(shortTipBtn);
    const tip2 = await screen.findByRole('tooltip');
    expect(tip2).toHaveTextContent('!forceOrder@arr');

    unmount();

    const enhanced = makeOverview({
      liq_long_1h_usdt: 1_250_000,
      liq_short_1h_usdt: 2_800_000,
      coinglass_api_enhanced: true,
    });
    renderRadar(enhanced);
    expect(await screen.findAllByText('CoinGlass 汇总')).toHaveLength(2);
    expect(screen.getAllByText(/当前币种跨所 1h 汇总/)).toHaveLength(2);
  });
});

describe('AnomalyRadarView KPI HelpTips & symbol linkage (#206, #207)', () => {
  it('provides ? HelpTip jargon & methodology tooltips for all 6 KPI cards and liquidation magnet wall (#207)', async () => {
    const user = userEvent.setup();
    const overview = makeOverview();
    renderRadar(overview);

    await screen.findByText('BTCUSDT 合约持仓量 (OI)');

    const oiTipBtn = screen.getByRole('button', { name: '解释：合约持仓量 (OI)' });
    await user.click(oiTipBtn);
    const oiTip = await screen.findByRole('tooltip');
    expect(oiTip).toHaveTextContent(/增仓|减仓/);

    const fundingTipBtn = screen.getByRole('button', { name: '解释：实时资金费率 / 年化' });
    await user.click(fundingTipBtn);
    const fundingTip = await screen.findByRole('tooltip');
    expect(fundingTip).toHaveTextContent(/多头.*空头|付费/);

    const lsTipBtn = screen.getByRole('button', { name: '解释：大户持仓多空比' });
    await user.click(lsTipBtn);
    const lsTip = await screen.findByRole('tooltip');
    expect(lsTip).toHaveTextContent(/持仓量/);
    expect(lsTip).toHaveTextContent(/topLongShortPositionRatio|账户/);

    const takerTipBtn = screen.getByRole('button', { name: '解释：主动吃单买卖比' });
    await user.click(takerTipBtn);
    const takerTip = await screen.findByRole('tooltip');
    expect(takerTip).toHaveTextContent(/Taker|主动买入/);

    const magnetTipBtn = screen.getByRole('button', { name: '解释：清算密集磁吸墙' });
    await user.click(magnetTipBtn);
    const magnetTip = await screen.findByRole('tooltip');
    expect(magnetTip).toHaveTextContent(/强平|磁吸|10x/);
  });

  it('allows clicking elf anomaly cards, funding leaderboard rows, and liquidation tape symbols to switch radar or jump to Futures K-line (#206)', async () => {
    const user = userEvent.setup();
    const overview = makeOverview({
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
      funding_top_negative: [
        {
          symbol: 'NATGASUSDT',
          mark_price: 3.415,
          index_price: 3.412,
          funding_rate_pct: -0.5,
          annualized_pct: -1095.0,
          funding_interval_hours: 4,
          next_funding_time_ms: Date.now() + 3_600_000,
        },
      ],
      recent_liquidations: [
        {
          symbol: 'BNBUSDT',
          side: 'SELL',
          price: 620.5,
          qty: 100,
          notional_usdt: 62050,
          timestamp_ms: Date.now(),
        },
      ],
    });
    const bridge = makeBridge(overview);
    const onChangeSymbol = vi.fn();
    const onJumpToFuturesChart = vi.fn();

    render(
      <AnomalyRadarView
        bridge={bridge}
        activeSymbol="BTCUSDT"
        onChangeSymbol={onChangeSymbol}
        onJumpToFuturesChart={onJumpToFuturesChart}
        elfItems={[
          {
            id: 'elf-wif-1',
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
        ]}
        liveLiqs={[]}
        rules={[]}
        ruleConfig={DEFAULT_RULE_CONFIG}
        voicePhoneEnabled={false}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        initialBtcOverview={overview}
      />,
    );

    await screen.findByText('BTCUSDT 合约持仓量 (OI)');

    // 1) Clicking Elf feed card symbol button switches left radar to WIFUSDT
    const wifSwitchBtn = screen.getByRole('button', { name: '切换雷达至 WIFUSDT' });
    await user.click(wifSwitchBtn);
    expect(onChangeSymbol).toHaveBeenCalledWith('WIFUSDT');

    // 2) Clicking K-line jump button on Elf feed card jumps directly to Futures K-line without switching radar
    const wifJumpBtn = screen.getByRole('button', { name: '查看 WIFUSDT 合约K线' });
    await user.click(wifJumpBtn);
    expect(onJumpToFuturesChart).toHaveBeenCalledWith('WIFUSDT');

    // 3) Clicking funding leaderboard symbol switches radar; clicking K-line button jumps to Futures K-line
    const komaSwitchBtn = screen.getByRole('button', { name: '切换雷达至 KOMAUSDT' });
    await user.click(komaSwitchBtn);
    expect(onChangeSymbol).toHaveBeenCalledWith('KOMAUSDT');

    const natgasJumpBtn = screen.getByRole('button', { name: '查看 NATGASUSDT 合约K线' });
    await user.click(natgasJumpBtn);
    expect(onJumpToFuturesChart).toHaveBeenCalledWith('NATGASUSDT');

    // 4) Clicking liquidation tape symbol switches radar & K-line button jumps
    const bnbSwitchBtn = screen.getByRole('button', { name: '切换雷达至 BNBUSDT' });
    await user.click(bnbSwitchBtn);
    expect(onChangeSymbol).toHaveBeenCalledWith('BNBUSDT');

    const bnbJumpBtn = screen.getByRole('button', { name: '查看 BNBUSDT 合约K线' });
    await user.click(bnbJumpBtn);
    expect(onJumpToFuturesChart).toHaveBeenCalledWith('BNBUSDT');
  });
});

describe('AnomalyRadarView liquidation stream telemetry, clean titles, and category empty state (#238, #239)', () => {
  it('removes raw stream syntax and third-party brand names from headings and shows honest WS disconnect/frame telemetry (#238, #239)', async () => {
    const overview = makeOverview();
    const { rerender } = render(
      <AnomalyRadarView
        bridge={makeBridge(overview)}
        activeSymbol="BTCUSDT"
        elfItems={[]}
        liveLiqs={[]}
        anomalyWsStatus={{
          connected: false,
          active_endpoint: 'fstream.binance.com/market',
          using_proxy: false,
          last_error: '直连超时且未检测到可用系统代理',
          connected_at_ms: null,
          last_frame_at_ms: null,
          last_liq_at_ms: null,
          total_frames: 0,
          total_liq_events: 0,
          dropped_events: 0,
        }}
        rules={[]}
        ruleConfig={DEFAULT_RULE_CONFIG}
        voicePhoneEnabled={false}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        initialBtcOverview={overview}
      />,
    );

    // #238: Panel heading must not expose !forceOrder@arr; threshold clarity must be visible
    expect(await screen.findByText('全市场实时强平爆仓流水')).toBeInTheDocument();
    expect(screen.queryByText(/全市场实时强平爆仓流水 \(!forceOrder@arr\)/)).not.toBeInTheDocument();
    expect(screen.getByText(/全量强平实时入流（无金额过滤门槛）/)).toBeInTheDocument();
    expect(screen.getByText(/单笔 >= \$200K \/ 60s 连环 >= \$500K/)).toBeInTheDocument();

    // #238: Disconnected WS status must NOT claim to be connected
    expect(screen.getByText('断连重连中')).toBeInTheDocument();
    expect(screen.getByText(/强平实时流未连接（直连超时且未检测到可用系统代理）/)).toBeInTheDocument();
    expect(screen.queryByText(/已连接全网强平 WebSocket 流/)).not.toBeInTheDocument();

    // #239: Right panel heading must not contain third-party "币coin"
    expect(screen.getByText('短线精灵实时异动流')).toBeInTheDocument();
    expect(screen.queryByText(/币coin/i)).not.toBeInTheDocument();

    // Connected but waiting for first frame vs connected & receiving frames
    rerender(
      <AnomalyRadarView
        bridge={makeBridge(overview)}
        activeSymbol="BTCUSDT"
        elfItems={[]}
        liveLiqs={[]}
        anomalyWsStatus={{
          connected: true,
          active_endpoint: 'fstream.binance.com/market',
          using_proxy: true,
          last_error: null,
          connected_at_ms: Date.now(),
          last_frame_at_ms: null,
          last_liq_at_ms: null,
          total_frames: 0,
          total_liq_events: 0,
          dropped_events: 0,
        }}
        rules={[]}
        ruleConfig={DEFAULT_RULE_CONFIG}
        voicePhoneEnabled={false}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        initialBtcOverview={overview}
      />,
    );
    expect(screen.getByText('已握手 (代理) · 等待首包')).toBeInTheDocument();
    expect(screen.getByText(/暂未收到任何行情帧/)).toBeInTheDocument();

    rerender(
      <AnomalyRadarView
        bridge={makeBridge(overview)}
        activeSymbol="BTCUSDT"
        elfItems={[]}
        liveLiqs={[]}
        anomalyWsStatus={{
          connected: true,
          active_endpoint: 'fstream.binance.com/market',
          using_proxy: true,
          last_error: null,
          connected_at_ms: Date.now() - 5000,
          last_frame_at_ms: Date.now() - 500,
          last_liq_at_ms: null,
          total_frames: 42,
          total_liq_events: 0,
          dropped_events: 0,
        }}
        rules={[]}
        ruleConfig={DEFAULT_RULE_CONFIG}
        voicePhoneEnabled={false}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        initialBtcOverview={overview}
      />,
    );
    expect(screen.getByText('已连通 (代理) · 实时收包中')).toBeInTheDocument();
    expect(screen.getByText(/已收包 42 帧/)).toBeInTheDocument();

    rerender(
      <AnomalyRadarView
        bridge={makeBridge(overview)}
        activeSymbol="BTCUSDT"
        elfItems={[]}
        liveLiqs={[]}
        anomalyWsStatus={{
          connected: true,
          active_endpoint: 'fstream.binance.com/market',
          using_proxy: true,
          last_error: null,
          connected_at_ms: Date.now() - 5000,
          last_frame_at_ms: Date.now() - 500,
          last_liq_at_ms: Date.now() - 500,
          total_frames: 45,
          total_liq_events: 10,
          dropped_events: 3,
        }}
        rules={[]}
        ruleConfig={DEFAULT_RULE_CONFIG}
        voicePhoneEnabled={false}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        initialBtcOverview={overview}
      />,
    );
    expect(screen.getByText('已连通 (代理) · 高峰限流丢包 3')).toBeInTheDocument();
  });

  it('distinguishes empty filter state with threshold guidance from initial scanning state (#239)', async () => {
    const user = userEvent.setup();
    const overview = makeOverview();
    render(
      <AnomalyRadarView
        bridge={makeBridge(overview)}
        activeSymbol="BTCUSDT"
        elfItems={[
          {
            id: 'elf-fund-1',
            kind: 'ExtremeFunding',
            symbol: 'PIPPINUSDT',
            is_bullish: true,
            headline: '[极端费率] PIPPINUSDT 资金费率 -0.1800%',
            detail: '年化 -394.2%',
            price: 0.082,
            delta_pct: -0.18,
            notional_usdt: null,
            phone_triggered: false,
            timestamp_ms: Date.now(),
          },
        ]}
        liveLiqs={[]}
        rules={[]}
        ruleConfig={DEFAULT_RULE_CONFIG}
        voicePhoneEnabled={false}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        initialBtcOverview={overview}
      />,
    );

    await screen.findByText('短线精灵实时异动流');
    await user.click(screen.getByRole('tab', { name: '大单/放量' }));

    expect(screen.getByText(/当前「大单\/放量」筛选暂无命中记录/)).toBeInTheDocument();
    expect(screen.getByText(/单笔主力大单 >= \$500K 或 1m 放量 >= 3.5x/)).toBeInTheDocument();
    expect(screen.queryByText(/短线精灵引擎正在实时扫描/)).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '查看全部异动 (1)' }));
    expect(screen.getByText('[极端费率] PIPPINUSDT 资金费率 -0.1800%')).toBeInTheDocument();
  });

  it('adds incremental liveLiqs matching active symbol after overview.fetched_at_ms to 1H liquidation KPI cards (#238)', async () => {
    const now = Date.now();
    const overview = makeOverview({
      symbol: 'BTCUSDT',
      liq_long_1h_usdt: 100_000,
      liq_short_1h_usdt: 50_000,
      fetched_at_ms: now - 10_000,
    });
    render(
      <AnomalyRadarView
        bridge={makeBridge(overview)}
        activeSymbol="BTCUSDT"
        elfItems={[]}
        liveLiqs={[
          {
            symbol: 'BTCUSDT',
            side: 'SELL',
            price: 96_000,
            qty: 2,
            notional_usdt: 150_000,
            timestamp_ms: now - 2_000,
          },
          {
            symbol: 'BTCUSDT',
            side: 'SELL',
            price: 96_000,
            qty: 1,
            notional_usdt: 96_000,
            timestamp_ms: now - 2_000,
          },
          {
            symbol: 'ETHUSDT',
            side: 'SELL',
            price: 3_000,
            qty: 10,
            notional_usdt: 30_000,
            timestamp_ms: now - 1_000,
          },
        ]}
        rules={[]}
        ruleConfig={DEFAULT_RULE_CONFIG}
        voicePhoneEnabled={false}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        initialBtcOverview={overview}
      />,
    );

    expect(await screen.findByText('$346.0K')).toBeInTheDocument();
  });

  it('maps Coin-M liquidation/elf symbols (*USD_PERP) to USD-M perpetual symbols on radar select and K-line jump (#321)', async () => {
    const user = userEvent.setup();
    const overview = makeOverview({
      recent_liquidations: [
        {
          symbol: 'ETHUSD_PERP',
          side: 'BUY',
          price: 1484.84,
          qty: 319,
          notional_usdt: 3190,
          timestamp_ms: Date.now(),
        },
        {
          symbol: 'ETHUSDT_260327',
          side: 'SELL',
          price: 1500,
          qty: 2,
          notional_usdt: 3000,
          timestamp_ms: Date.now() - 500,
        },
      ],
    });
    const onChangeSymbol = vi.fn();
    const onJumpToFuturesChart = vi.fn();

    render(
      <AnomalyRadarView
        bridge={makeBridge(overview)}
        activeSymbol="BTCUSDT"
        onChangeSymbol={onChangeSymbol}
        onJumpToFuturesChart={onJumpToFuturesChart}
        elfItems={[
          {
            id: 'elf-sol-coinm',
            kind: 'LargeLiquidation',
            symbol: 'SOLUSD_PERP',
            is_bullish: false,
            headline: '[大额爆仓] SOLUSD_PERP 多单爆仓 $120.0K',
            detail: '强平执行价 61.078 · 数量 12,000 张',
            price: 61.078,
            delta_pct: null,
            notional_usdt: 120_000,
            phone_triggered: false,
            timestamp_ms: Date.now(),
          },
        ]}
        liveLiqs={[]}
        rules={[]}
        ruleConfig={DEFAULT_RULE_CONFIG}
        voicePhoneEnabled={false}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        initialBtcOverview={overview}
      />,
    );

    await screen.findByText('BTCUSDT 合约持仓量 (OI)');

    await user.click(screen.getByRole('button', { name: '查看 ETHUSD_PERP 合约K线' }));
    expect(onJumpToFuturesChart).toHaveBeenCalledWith('ETHUSDT');

    await user.click(screen.getByRole('button', { name: '切换雷达至 ETHUSD_PERP' }));
    expect(onChangeSymbol).toHaveBeenCalledWith('ETHUSDT');

    await user.click(screen.getByRole('button', { name: '查看 ETHUSDT_260327 合约K线' }));
    expect(onJumpToFuturesChart).toHaveBeenCalledWith('ETHUSDT');

    await user.click(screen.getByRole('button', { name: '切换雷达至 ETHUSDT_260327' }));
    expect(onChangeSymbol).toHaveBeenCalledWith('ETHUSDT');

    await user.click(screen.getByRole('button', { name: '查看 SOLUSD_PERP 合约K线' }));
    expect(onJumpToFuturesChart).toHaveBeenCalledWith('SOLUSDT');
  });
});

describe('AnomalyRadarView invalid symbol resilience, leaderboard preservation, muted sentiment & shorthand auto-complete (#332)', () => {
  it('preserves market-wide funding leaderboards, shows muted -- sentiment bars, and reports -1121 without 451/403 when NOTACOIN fails', async () => {
    const user = userEvent.setup();
    const btcOverview = makeOverview({
      symbol: 'BTCUSDT',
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
      funding_top_negative: [
        {
          symbol: 'NATGASUSDT',
          mark_price: 3.415,
          index_price: 3.412,
          funding_rate_pct: -0.5,
          annualized_pct: -1095.0,
          funding_interval_hours: 4,
          next_funding_time_ms: Date.now() + 3_600_000,
        },
      ],
    });

    const getDerivativesOverview = vi.fn().mockImplementation(async (sym: string) => {
      if (sym === 'BTCUSDT') return btcOverview;
      throw new Error(
        '未找到合约 NOTACOIN（合约交易对无效 -1121），请检查合约代码（如补全 USDT 或 1000 前缀）',
      );
    });

    const bridge: BcmBridge = {
      ...defaultBridge,
      getDerivativesOverview,
      onDerivativesOverviewUpdated: vi.fn().mockResolvedValue(() => {}),
    };

    render(
      <AnomalyRadarView
        bridge={bridge}
        elfItems={[]}
        liveLiqs={[]}
        rules={[]}
        ruleConfig={DEFAULT_RULE_CONFIG}
        voicePhoneEnabled={false}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        initialBtcOverview={btcOverview}
      />,
    );

    expect(await screen.findByText('KOMAUSDT')).toBeInTheDocument();
    expect(screen.getByText('NATGASUSDT')).toBeInTheDocument();

    const customInput = screen.getByPlaceholderText('合约如 XRPUSDT');
    await user.type(customInput, 'NOTACOIN{enter}');

    const errBanner = await screen.findByText(/未找到合约 NOTACOIN/);
    expect(errBanner).toHaveTextContent(/补全 USDT 或 1000 前缀/);
    expect(errBanner).not.toHaveTextContent(/451|403|节点均不可用/);

    // Global funding leaderboards must NOT be cleared when a single unknown symbol fails
    expect(screen.getByText('KOMAUSDT')).toBeInTheDocument();
    expect(screen.getByText('NATGASUSDT')).toBeInTheDocument();

    // Sentiment card must NOT show fake 50.00% / 50.0% bars when symbol overview failed
    const sentimentCard = screen
      .getByText(/大户持仓结构与主动成交情绪/)
      .closest('.ar-card') as HTMLElement;
    expect(within(sentimentCard).queryByText(/50\.00%/)).not.toBeInTheDocument();
    expect(within(sentimentCard).queryByText(/50\.0%/)).not.toBeInTheDocument();
    expect(within(sentimentCard).getAllByText(/--/).length).toBeGreaterThanOrEqual(4);
  });

  it('auto-completes common coin shorthands (e.g. XRP -> XRPUSDT) in custom symbol input', async () => {
    const user = userEvent.setup();
    const btcOverview = makeOverview({ symbol: 'BTCUSDT' });
    const xrpOverview = makeOverview({ symbol: 'XRPUSDT', mark_price: 2.48 });
    const getDerivativesOverview = vi.fn().mockImplementation(async (sym: string) => {
      if (sym === 'XRPUSDT') return xrpOverview;
      return btcOverview;
    });
    const bridge: BcmBridge = {
      ...defaultBridge,
      getDerivativesOverview,
      onDerivativesOverviewUpdated: vi.fn().mockResolvedValue(() => {}),
    };
    const onChangeSymbol = vi.fn();

    render(
      <AnomalyRadarView
        bridge={bridge}
        onChangeSymbol={onChangeSymbol}
        elfItems={[]}
        liveLiqs={[]}
        rules={[]}
        ruleConfig={DEFAULT_RULE_CONFIG}
        voicePhoneEnabled={false}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        initialBtcOverview={btcOverview}
      />,
    );

    const customInput = await screen.findByPlaceholderText('合约如 XRPUSDT');
    await user.type(customInput, 'xrp{enter}');

    expect(onChangeSymbol).toHaveBeenCalledWith('XRPUSDT');
    expect(getDerivativesOverview).toHaveBeenCalledWith('XRPUSDT', '5m');
    expect(screen.queryByText(/合约代码格式无效/)).not.toBeInTheDocument();
  });

  it('ignores older-timestamp funding leaderboard pushes and preserves opposite side when a push omits one side (#332)', async () => {
    const newerTs = Date.now();
    const olderTs = newerTs - 60_000;
    const btcOverview = makeOverview({
      symbol: 'BTCUSDT',
      fetched_at_ms: newerTs,
      funding_top_positive: [
        {
          symbol: 'NEWPOSUSDT',
          mark_price: 1.23,
          index_price: 1.23,
          funding_rate_pct: 0.25,
          annualized_pct: 547.5,
          funding_interval_hours: 4,
          next_funding_time_ms: newerTs + 3_600_000,
        },
      ],
      funding_top_negative: [
        {
          symbol: 'NEWNEGUSDT',
          mark_price: 2.34,
          index_price: 2.34,
          funding_rate_pct: -0.4,
          annualized_pct: -876.0,
          funding_interval_hours: 4,
          next_funding_time_ms: newerTs + 3_600_000,
        },
      ],
    });

    let pushCb: ((ov: DerivativesOverview) => void) | undefined;
    const bridge: BcmBridge = {
      ...defaultBridge,
      getDerivativesOverview: vi.fn().mockResolvedValue(btcOverview),
      onDerivativesOverviewUpdated: vi.fn().mockImplementation(async (cb) => {
        pushCb = cb;
        return () => {};
      }),
    };

    render(
      <AnomalyRadarView
        bridge={bridge}
        elfItems={[]}
        liveLiqs={[]}
        rules={[]}
        ruleConfig={DEFAULT_RULE_CONFIG}
        voicePhoneEnabled={false}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        initialBtcOverview={btcOverview}
      />,
    );

    expect(await screen.findByText('NEWPOSUSDT')).toBeInTheDocument();
    expect(screen.getByText('NEWNEGUSDT')).toBeInTheDocument();

    // Older-timestamp broadcast must NOT overwrite newer leaderboards
    act(() => {
      pushCb?.(
        makeOverview({
          symbol: 'ETHUSDT',
          fetched_at_ms: olderTs,
          funding_top_positive: [
            {
              symbol: 'STALEPOSUSDT',
              mark_price: 1,
              index_price: 1,
              funding_rate_pct: 0.1,
              annualized_pct: 109.5,
              funding_interval_hours: 8,
              next_funding_time_ms: olderTs + 3_600_000,
            },
          ],
          funding_top_negative: [],
        }),
      );
    });

    expect(screen.getByText('NEWPOSUSDT')).toBeInTheDocument();
    expect(screen.getByText('NEWNEGUSDT')).toBeInTheDocument();
    expect(screen.queryByText('STALEPOSUSDT')).not.toBeInTheDocument();

    // Newer broadcast with only positive side updated must preserve negative side
    act(() => {
      pushCb?.(
        makeOverview({
          symbol: 'ETHUSDT',
          fetched_at_ms: newerTs + 5_000,
          funding_top_positive: [
            {
              symbol: 'FRESHERPOSUSDT',
              mark_price: 1.5,
              index_price: 1.5,
              funding_rate_pct: 0.3,
              annualized_pct: 657.0,
              funding_interval_hours: 4,
              next_funding_time_ms: newerTs + 3_600_000,
            },
          ],
          funding_top_negative: [],
        }),
      );
    });

    expect(await screen.findByText('FRESHERPOSUSDT')).toBeInTheDocument();
    expect(screen.getByText('NEWNEGUSDT')).toBeInTheDocument();
  });

  it('right-aligns numeric columns (.num-col) across funding, liquidation, and price alert tables (#295)', async () => {
    const user = userEvent.setup();
    const overview = makeOverview({
      funding_top_positive: [
        {
          symbol: 'KOMAUSDT',
          mark_price: 0.0452,
          index_price: 0.0451,
          funding_rate_pct: 0.125,
          annualized_pct: 136.9,
          funding_interval_hours: 8,
          next_funding_time_ms: Date.now() + 3_600_000,
        },
      ],
    });
    const { container } = render(
      <AnomalyRadarView
        bridge={makeBridge(overview)}
        activeSymbol="BTCUSDT"
        elfItems={[]}
        liveLiqs={[
          {
            symbol: 'BTCUSDT',
            side: 'SELL',
            price: 95000,
            qty: 3.5,
            notional_usdt: 332500,
            timestamp_ms: 1_796_539_000_000,
          },
        ]}
        anomalyWsStatus={{
          connected: true,
          active_endpoint: 'fstream.binance.com/market',
          using_proxy: false,
          last_error: null,
          connected_at_ms: Date.now(),
          last_frame_at_ms: Date.now(),
          last_liq_at_ms: Date.now(),
          total_frames: 10,
          total_liq_events: 1,
          dropped_events: 0,
        }}
        rules={[
          {
            id: 'rule-1',
            symbol: 'BTCUSDT',
            condition: 'CrossAbove',
            target_price: 100000,
            note: '突破位',
            phone_call_enabled: false,
            one_shot: true,
            enabled: true,
            triggered_at_ms: null,
            created_at_ms: 1_796_530_000_000,
          },
        ]}
        ruleConfig={DEFAULT_RULE_CONFIG}
        voicePhoneEnabled={false}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        initialBtcOverview={overview}
      />,
    );

    expect(await screen.findByText('KOMAUSDT')).toBeInTheDocument();
    const tables = Array.from(container.querySelectorAll('table.bn-tbl'));
    expect(tables.length).toBeGreaterThanOrEqual(3);

    // Funding table (first table): 标记价, 当期费率, 年化 -> .num-col
    const fundingHeaders = Array.from(tables[0].querySelectorAll('thead th'));
    expect(fundingHeaders[2]).toHaveClass('num-col');
    expect(fundingHeaders[3]).toHaveClass('num-col');
    expect(fundingHeaders[4]).toHaveClass('num-col');
    const fundingCells = Array.from(tables[0].querySelectorAll('tbody tr:first-child td'));
    expect(fundingCells[2]).toHaveClass('num-col');
    expect(fundingCells[3]).toHaveClass('num-col');
    expect(fundingCells[4]).toHaveClass('num-col');

    // Liquidation tape table: 执行价格, 强平名义金额 -> .num-col
    const liqTable = tables.find((t) => t.textContent?.includes('强平名义金额'))!;
    expect(liqTable).toBeTruthy();
    const liqHeaders = Array.from(liqTable.querySelectorAll('thead th'));
    expect(liqHeaders[3]).toHaveClass('num-col');
    expect(liqHeaders[4]).toHaveClass('num-col');
    const liqCells = Array.from(liqTable.querySelectorAll('tbody tr:first-child td'));
    expect(liqCells[3]).toHaveClass('num-col');
    expect(liqCells[4]).toHaveClass('num-col');

    // Switch to rules tab -> price alert rules table: 条件与目标价 -> .num-col
    await user.click(screen.getByRole('tab', { name: /电话预警与异动阈值/ }));
    const ruleTable = Array.from(container.querySelectorAll('table.bn-tbl')).find((t) =>
      t.textContent?.includes('条件与目标价'),
    )!;
    expect(ruleTable).toBeTruthy();
    const ruleHeaders = Array.from(ruleTable.querySelectorAll('thead th'));
    expect(ruleHeaders[1]).toHaveClass('num-col');
    const ruleCells = Array.from(ruleTable.querySelectorAll('tbody tr:first-child td'));
    expect(ruleCells[1]).toHaveClass('num-col');
  }, 15000);
});

describe('AnomalyRadarView symbol-prefixed 1H liq KPIs, dust <$1 tape, single-row elf tabs & custom symbol pill (#322, #333)', () => {
  it('prefixes 1H liquidation KPI titles with active symbol, avoids misleading 全网 copy, and formats dust <$1 liquidations (#322)', async () => {
    const user = userEvent.setup();
    const overview = makeOverview({
      symbol: 'ETHUSDT',
      liq_long_1h_usdt: 12_840_000,
      liq_short_1h_usdt: 266_300,
      recent_liquidations: [
        {
          symbol: 'BUSDT',
          side: 'SELL',
          price: 0.0012,
          qty: 300,
          notional_usdt: 0.36,
          timestamp_ms: Date.now(),
        },
        {
          symbol: 'ETHUSDT',
          side: 'BUY',
          price: 3_000,
          qty: 500,
          notional_usdt: 1_500_000,
          timestamp_ms: Date.now() - 1000,
        },
      ],
    });
    renderRadar(overview);

    expect(await screen.findByText('ETHUSDT 1h 多单强平爆仓')).toBeInTheDocument();
    expect(screen.getByText('ETHUSDT 1h 空单强平爆仓')).toBeInTheDocument();

    const longTipBtn = screen.getByRole('button', { name: '解释：1h 多单强平爆仓' });
    await user.click(longTipBtn);
    const tip = await screen.findByRole('tooltip');
    expect(tip).toHaveTextContent('当前选中合约');
    expect(tip).not.toHaveTextContent('全网');

    expect(screen.getByText('< $1')).toBeInTheDocument();
    expect(screen.getByText('$1.50M')).toBeInTheDocument();
    const tapeCard = screen.getByText('全市场实时强平爆仓流水').closest('.ar-card') as HTMLElement;
    expect(within(tapeCard).queryByText('$0')).not.toBeInTheDocument();
  });

  it('shows active pill for custom symbol, closes open HelpTip on input focus or symbol switch, and marks elf tabs with stable single-row class (#333)', async () => {
    const user = userEvent.setup();
    const btcOverview = makeOverview({ symbol: 'BTCUSDT' });
    const xrpOverview = makeOverview({ symbol: 'XRPUSDT', mark_price: 2.48 });
    const getDerivativesOverview = vi.fn().mockImplementation(async (sym: string) => {
      if (sym === 'XRPUSDT') return xrpOverview;
      return btcOverview;
    });
    const bridge: BcmBridge = {
      ...defaultBridge,
      getDerivativesOverview,
      onDerivativesOverviewUpdated: vi.fn().mockResolvedValue(() => {}),
    };

    render(
      <AnomalyRadarView
        bridge={bridge}
        elfItems={[]}
        liveLiqs={[]}
        rules={[]}
        ruleConfig={DEFAULT_RULE_CONFIG}
        voicePhoneEnabled={false}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        initialBtcOverview={btcOverview}
      />,
    );

    await screen.findByText('BTCUSDT 合约持仓量 (OI)');

    const elfTablist = screen.getByRole('tablist', { name: '短线精灵异动筛选' });
    expect(elfTablist).toHaveClass('ar-elf-filter-tabs');

    // Open a HelpTip tooltip first
    await user.click(screen.getByRole('button', { name: '解释：合约持仓量 (OI)' }));
    expect(await screen.findByRole('tooltip')).toBeInTheDocument();

    // Clicking/focusing custom symbol input must automatically dismiss the open HelpTip
    const customInput = screen.getByPlaceholderText('合约如 XRPUSDT');
    await user.click(customInput);
    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();

    await user.type(customInput, 'XRPUSDT{enter}');

    // Custom symbol pill must remain visible and highlighted in top bar
    const customPill = await screen.findByRole('button', { name: '当前自定义合约 XRPUSDT' });
    expect(customPill).toHaveAttribute('aria-pressed', 'true');
    expect(customPill).toHaveTextContent('XRPUSDT');
  }, 15000);

  it('commits only once per liquidation tick and pauses 5s badge timer without re-rendering AnomalyRadarView (#420)', async () => {
    const overview = makeOverview({ symbol: 'BTCUSDT', liq_long_1h_usdt: 100_000 });
    const store = createAnomalyStore();
    store.setWsStatus({
      connected: true,
      using_proxy: false,
      active_endpoint: 'fstream.binance.com',
      last_error: null,
      last_frame_at_ms: Date.now(),
      connected_at_ms: Date.now(),
      last_liq_at_ms: null,
      total_frames: 5,
      total_liq_events: 1,
      dropped_events: 0,
    });

    const commits: string[] = [];
    render(
      <Profiler
        id="anomaly-radar"
        onRender={(_id, phase) => {
          commits.push(phase);
        }}
      >
        <AnomalyRadarView
          bridge={makeBridge(overview)}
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
        />
      </Profiler>,
    );

    await screen.findByText('BTCUSDT 合约持仓量 (OI)');
    await act(async () => {
      await new Promise((r) => setTimeout(r, 40));
    });

    const commitsBeforeLiq = commits.length;
    act(() => {
      store.pushLiquidation({
        symbol: 'BTCUSDT',
        side: 'SELL',
        price: 96_000,
        qty: 1,
        notional_usdt: 96_000,
        timestamp_ms: Date.now(),
      });
    });

    // Must render at most 1 commit per liquidation push (no secondary setLiqTrackingState effect re-render)
    expect(commits.length - commitsBeforeLiq).toBe(1);

    // Localized 5s badge interval must never trigger AnomalyRadarView root commits
    vi.useFakeTimers();
    try {
      const commitsBeforeTimers = commits.length;
      act(() => {
        vi.advanceTimersByTime(16_000);
      });
      expect(commits.length).toBe(commitsBeforeTimers);
    } finally {
      vi.useRealTimers();
    }
  });

  it('renders directional red/green badges (大单卖出 / 大单买入) for WhaleTrade and switches ETHUSDT 15m cleanly (#406, #392)', async () => {
    const user = userEvent.setup();
    const btcOverview = makeOverview({ symbol: 'BTCUSDT' });
    const ethOverview = makeOverview({ symbol: 'ETHUSDT', period: '15m', mark_price: 3624.8 });
    const getDerivativesOverview = vi.fn().mockImplementation(async (sym: string, period?: string) => {
      if (sym === 'ETHUSDT') return { ...ethOverview, period: period ?? '5m' };
      return btcOverview;
    });
    const bridge: BcmBridge = {
      ...defaultBridge,
      getDerivativesOverview,
      onDerivativesOverviewUpdated: vi.fn().mockResolvedValue(() => {}),
    };

    const sellWhale: ElfAnomalyItem = {
      id: 'whale-sell-1',
      kind: 'WhaleTrade',
      symbol: 'BTCUSDT',
      is_bullish: false,
      headline: '[短线精灵] BTCUSDT 主力大笔主动砸盘卖出 $580.7K',
      detail: '成交价 48,137.70 · 数量 12.06',
      price: 48137.7,
      delta_pct: null,
      notional_usdt: 580_700,
      phone_triggered: false,
      timestamp_ms: 1796540200000,
    };
    const buyWhale: ElfAnomalyItem = {
      id: 'whale-buy-1',
      kind: 'WhaleTrade',
      symbol: 'ETHUSDT',
      is_bullish: true,
      headline: '[短线精灵] ETHUSDT 主力大笔主动吃单买入 $820.0K',
      detail: '成交价 3,620.00 · 数量 226.52',
      price: 3620.0,
      delta_pct: null,
      notional_usdt: 820_000,
      phone_triggered: false,
      timestamp_ms: 1796540100000,
    };

    render(
      <AnomalyRadarView
        bridge={bridge}
        elfItems={[sellWhale, buyWhale]}
        anomalyStore={createAnomalyStore()}
        rules={[]}
        ruleConfig={DEFAULT_RULE_CONFIG}
        voicePhoneEnabled={false}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
        initialBtcOverview={btcOverview}
      />,
    );

    const sellBadge = await screen.findByText('大单卖出');
    expect(sellBadge).toHaveStyle({
      background: 'var(--color-DepthSellBg)',
      color: 'var(--color-Sell)',
    });
    const buyBadge = screen.getByText('大单买入');
    expect(buyBadge).toHaveStyle({
      background: 'var(--color-DepthBuyBg)',
      color: 'var(--color-Buy)',
    });

    // Switch symbol to ETHUSDT & period to 15m without error (#392)
    await user.click(screen.getByRole('button', { name: 'ETHUSDT' }));
    await user.click(screen.getByRole('tab', { name: '15m' }));
    expect(await screen.findByText('ETHUSDT 合约持仓量 (OI)')).toBeInTheDocument();
  }, 15000);

  it('focuses custom symbol input on Ctrl+K / / and clears input and validation error on Escape (#491)', async () => {
    const user = userEvent.setup();
    renderRadar(makeOverview());

    const input = await screen.findByLabelText('自定义合约代码') as HTMLInputElement;
    expect(input).not.toHaveFocus();

    fireEvent.keyDown(window, { key: 'k', ctrlKey: true });
    expect(input).toHaveFocus();

    await user.type(input, 'BAD!!{Enter}');
    expect(screen.getByRole('alert')).toBeInTheDocument();

    await user.keyboard('{Escape}');
    expect(input.value).toBe('');
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    expect(input).not.toHaveFocus();

    await user.keyboard('/');
    expect(input).toHaveFocus();
  }, 15000);

  it('supports PointerEvent capture/lostpointercapture on OiMiniAreaChart and blocks synthetic mouseMove after touch (#488)', async () => {
    const overview = makeOverview();
    renderRadar(overview);

    const chartRegion = await screen.findByLabelText('合约持仓量 (OI) 趋势图');
    vi.spyOn(chartRegion, 'getBoundingClientRect').mockReturnValue({
      left: 0,
      top: 0,
      width: 300,
      height: 112,
      right: 300,
      bottom: 112,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    });

    const setCapture = vi.fn();
    const releaseCapture = vi.fn();
    let captured = false;
    chartRegion.setPointerCapture = (id: number) => {
      captured = true;
      setCapture(id);
    };
    chartRegion.hasPointerCapture = () => captured;
    chartRegion.releasePointerCapture = (id: number) => {
      captured = false;
      releaseCapture(id);
    };

    const dispatchPointer = (
      type: string,
      init: { pointerId: number; pointerType: string; button?: number; clientX: number; clientY: number },
    ) => {
      const ev = new MouseEvent(type, {
        bubbles: true,
        cancelable: true,
        button: init.button ?? 0,
        clientX: init.clientX,
        clientY: init.clientY,
      });
      Object.assign(ev, { pointerId: init.pointerId, pointerType: init.pointerType });
      act(() => {
        chartRegion.dispatchEvent(ev);
      });
    };

    dispatchPointer('pointerdown', { pointerId: 7, pointerType: 'touch', clientX: 150, clientY: 56 });
    expect(setCapture).toHaveBeenCalledWith(7);
    expect(screen.getByRole('status')).toHaveTextContent('$19.60B');

    dispatchPointer('pointerup', { pointerId: 7, pointerType: 'touch', clientX: 150, clientY: 56 });
    expect(releaseCapture).toHaveBeenCalledWith(7);
    expect(screen.queryByRole('status')).not.toBeInTheDocument();

    // Synthetic mouseMove right after touch end must NOT re-open tooltip
    fireEvent.mouseMove(chartRegion, { clientX: 150, clientY: 56 });
    expect(screen.queryByRole('status')).not.toBeInTheDocument();

    // Normal mouse pointerUp (which triggers browser lostpointercapture after release) preserves tooltip while over chart
    dispatchPointer('pointerdown', { pointerId: 9, pointerType: 'mouse', button: 0, clientX: 150, clientY: 56 });
    expect(screen.getByRole('status')).toBeInTheDocument();
    dispatchPointer('pointerup', { pointerId: 9, pointerType: 'mouse', button: 0, clientX: 150, clientY: 56 });
    act(() => {
      chartRegion.dispatchEvent(new Event('lostpointercapture', { bubbles: true }));
    });
    expect(screen.getByRole('status')).toBeInTheDocument();

    // Mouse pointerDown + unexpected lostpointercapture (without pointerUp) clears tooltip cleanly
    dispatchPointer('pointerdown', { pointerId: 8, pointerType: 'mouse', button: 0, clientX: 150, clientY: 56 });
    expect(screen.getByRole('status')).toBeInTheDocument();
    act(() => {
      chartRegion.dispatchEvent(new Event('lostpointercapture', { bubbles: true }));
    });
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
  });

  it('bounds custom symbol and price-alert symbol inputs with maxLength=32 (#535)', async () => {
    const user = userEvent.setup();
    renderRadar(makeOverview());

    const customSymInput = (await screen.findByLabelText('自定义合约代码')) as HTMLInputElement;
    expect(customSymInput.maxLength).toBe(32);
    fireEvent.change(customSymInput, { target: { value: `xrp${'z'.repeat(200)}` } });
    expect(customSymInput.value).toBe(`xrp${'z'.repeat(29)}`);
    expect(customSymInput.value.length).toBe(32);

    await user.click(screen.getByRole('tab', { name: /电话预警与异动阈值/ }));
    const alertSymInput = screen.getByLabelText('预警合约代码') as HTMLInputElement;
    expect(alertSymInput.maxLength).toBe(32);
    fireEvent.change(alertSymInput, { target: { value: `sol${'a'.repeat(200)}` } });
    expect(alertSymInput.value).toBe(`SOL${'A'.repeat(29)}`);
    expect(alertSymInput.value.length).toBe(32);
  }, 15000);

  it('prevents liquidation band row overflow, clamps >100% intensity fill, and keeps KPI Chinese suffixes nowrap (#558)', async () => {
    const overview = makeOverview({
      liquidation_bands: [
        {
          leverage_tier: 100,
          is_short_liquidation: true,
          band_low: 97_095.44,
          band_high: 97_432.92,
          center_price: 97_264.18,
          intensity_usdt: 4_200_000_000,
          intensity_pct: 145,
          label: '100x 空头强平磁吸区',
        },
      ],
    });
    const { container } = renderRadar(overview);

    const bandLabel = await screen.findByText('100x 空头强平磁吸区');
    const bandRow = bandLabel.closest('.ar-liq-band-row') as HTMLElement;
    expect(bandRow).toBeTruthy();
    const fillEl = bandRow.querySelector('.ar-liq-band-fill') as HTMLElement;
    expect(fillEl.style.width).toBe('100%');
    const rangeEl = bandRow.querySelector('.ar-liq-band-range') as HTMLElement;
    expect(rangeEl).toHaveTextContent('97,095.44 ~ 97,432.92');

    // KPI titles keep wordBreak: keep-all so single-char CJK "爆\n仓" wrapping cannot occur
    expect(screen.getByText('BTCUSDT 1h 多单强平爆仓')).toHaveStyle({ wordBreak: 'keep-all' });
    expect(screen.getByText('BTCUSDT 1h 空单强平爆仓')).toHaveStyle({ wordBreak: 'keep-all' });
    expect(screen.getByText('BTCUSDT 合约持仓量 (OI)')).toHaveStyle({ wordBreak: 'keep-all' });

    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');
    expect(css).toMatch(/\.ar-liq-band-row\s*\{[^}]*overflow:\s*hidden;/s);
    expect(css).toMatch(/\.ar-liq-band-range\s*\{[^}]*overflow-wrap:\s*anywhere;/s);
    expect(container.querySelector('.ar-kpi-grid')).toBeTruthy();
  });

  it('retains 1H live liquidations even when local browser Date.now() is +8h ahead of exchange UTC (#633)', async () => {
    const serverNowMs = 1_796_450_000_000;
    const dateNowSpy = vi.spyOn(Date, 'now').mockReturnValue(serverNowMs + 8 * 3_600_000);
    try {
      const overview = makeOverview({
        symbol: 'BTCUSDT',
        liq_long_1h_usdt: 100_000,
        liq_short_1h_usdt: 50_000,
        fetched_at_ms: serverNowMs,
      });
      const liveLiqs = [
        {
          symbol: 'BTCUSDT',
          side: 'SELL',
          price: 90_000,
          qty: 2,
          notional_usdt: 180_000,
          timestamp_ms: serverNowMs + 5_000, // fresh relative to exchange overview.fetched_at_ms, -8h vs local Date.now()
        },
      ];
      const bridge = makeBridge(overview);
      render(
        <AnomalyRadarView
          bridge={bridge}
          activeSymbol="BTCUSDT"
          elfItems={[]}
          liveLiqs={liveLiqs}
          rules={[]}
          ruleConfig={DEFAULT_RULE_CONFIG}
          voicePhoneEnabled={false}
          onOpenSettingsDrawer={vi.fn()}
          onRefreshRules={vi.fn()}
          onRefreshConfig={vi.fn()}
          initialBtcOverview={overview}
        />,
      );

      // 100,000 + 180,000 = $280.0K (must not drop liveLiqs under +8h local Date.now() skew)
      expect(await screen.findByText('$280.0K')).toBeInTheDocument();
    } finally {
      dateNowSpy.mockRestore();
    }
  });
});
