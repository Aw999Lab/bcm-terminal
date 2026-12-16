import { useState } from 'react';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { defaultBridge } from '../bridge/client';
import type { AnomalyRuleConfig, AppSettings, BcmBridge } from '../bridge/types';
import { createTickerStore } from '../stores/tickerStore';
import { AnomalyRadarView } from './anomaly-radar/AnomalyRadarView';
import { CopyTradingView } from './copy-trading/CopyTradingView';
import { FuturesWorkspaceView } from './futures/FuturesWorkspaceView';
import { NotificationAndNetDrawer } from './settings/NotificationAndNetDrawer';
import { AutoStrategyView } from './strategy/AutoStrategyView';

const BASE_SETTINGS: AppSettings = {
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
};

const BASE_ANOMALY_CONFIG: AnomalyRuleConfig = {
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

describe('Issue #637 boundary validation, overflow & draft isolation', () => {
  it('blocks misleading 0 USDT sizer output when stopLossPctInput is invalid and applies wrapping styles on copy-sizer values', async () => {
    const user = userEvent.setup();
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
    const bridge: BcmBridge = {
      ...defaultBridge,
      getFuturesMarketSnapshot: vi.fn().mockResolvedValue({
        symbol: 'BTCUSDT',
        interval: '15m',
        spec: {
          symbol: 'BTCUSDT',
          base_asset: 'BTC',
          quote_asset: 'USDT',
          price_precision: 1,
          quantity_precision: 3,
          tick_size: 0.1,
          step_size: 0.001,
          min_qty: 0.001,
          min_notional: 5,
        },
        mark_price: 96_000,
        funding_rate: 0.0001,
        next_funding_time_ms: 1_796_460_000_000,
        klines: [],
        depth: { bids: [[95_999, 1]], asks: [[96_001, 1]], last_update_id: 1 },
        recent_trades: [],
      }),
    };

    const { container } = render(
      <FuturesWorkspaceView
        bridge={bridge}
        settings={BASE_SETTINGS}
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

    const stopLossInput = await screen.findByLabelText('止损幅度假设');
    await user.clear(stopLossInput);
    await user.type(stopLossInput, '-5');

    expect(screen.getByText(/止损幅度假设需在 0% 至 100% 之间/)).toBeInTheDocument();
    const sizerCol = container.querySelector('.copy-sizer-col') as HTMLElement;
    expect(sizerCol).not.toBeNull();
    expect(within(sizerCol).queryByText(/0 USDT \(占本金 0\.00%\)/)).not.toBeInTheDocument();

    // All numeric result rows in copy-sizer-col must support minWidth: 0 and overflowWrap: anywhere
    const notionalLabel = within(sizerCol).getByText('折合名义价值');
    const notionalValue = notionalLabel.nextElementSibling as HTMLElement;
    expect(notionalValue.style.minWidth).toBe('0');
    expect(notionalValue.style.overflowWrap).toBe('anywhere');
  }, 15000);

  it('rejects out-of-range risk draft when clicking compare backtest directly without erasing error banner', async () => {
    const baseState = await defaultBridge.getStrategyState();
    const compareStrategyPresets = vi.fn().mockResolvedValue([]);
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue(baseState),
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
      compareStrategyPresets,
    };

    render(<AutoStrategyView bridge={bridge} />);
    const riskInput = (await screen.findByLabelText(/单笔最大止损风险/)) as HTMLInputElement;
    const backtestBtn = screen.getByRole('button', { name: '拉取币安实盘 K 线并对比 6 套策略' });

    fireEvent.change(riskInput, { target: { value: '0.1' } });
    fireEvent.mouseDown(backtestBtn);
    fireEvent.blur(riskInput, { relatedTarget: backtestBtn });
    fireEvent.click(backtestBtn);

    expect(compareStrategyPresets).not.toHaveBeenCalled();
    expect(screen.getByText(/单笔最大止损风险校验失败/)).toBeInTheDocument();
  });

  it('explicitly notifies adjusted out-of-range ANOMALY_NUMERIC_FIELDS on save and preserves < 1e-8 micro-price in alert table', async () => {
    const user = userEvent.setup();
    const saveAnomalyRuleConfig = vi.fn().mockImplementation(async (cfg) => cfg);
    const bridge: BcmBridge = {
      ...defaultBridge,
      getDerivativesOverview: vi.fn().mockResolvedValue({
        symbol: 'BTCUSDT',
        period: '5m',
        mark_price: 96_000,
        index_price: 95_990,
        funding_rate_pct: 0.01,
        funding_interval_hours: 8,
        annualized_pct: 10.95,
        next_funding_time_ms: 1_796_460_000_000,
        current_oi_usdt: 1_000_000_000,
        oi_change_5m_pct: 0.5,
        oi_change_1h_pct: 1.0,
        top_trader_long_pct: 55,
        top_trader_short_pct: 45,
        top_trader_ls_ratio: 1.2,
        taker_buy_pct: 52,
        taker_sell_pct: 48,
        taker_bs_ratio: 1.08,
        liq_long_1h_usdt: 0,
        liq_short_1h_usdt: 0,
        oi_series: [],
        top_ls_series: [],
        taker_vol_series: [],
        liquidation_bands: [],
        funding_top_positive: [],
        funding_top_negative: [],
        recent_liquidations: [],
        coinglass_api_enhanced: false,
        fetched_at_ms: 1_796_450_000_000,
      }),
      onDerivativesOverviewUpdated: vi.fn().mockResolvedValue(() => {}),
      saveAnomalyRuleConfig,
    };

    render(
      <AnomalyRadarView
        bridge={bridge}
        activeSymbol="BTCUSDT"
        elfItems={[]}
        liveLiqs={[]}
        rules={[
          {
            id: 'rule-micro',
            symbol: 'MICROUSDT',
            condition: 'CrossAbove',
            target_price: 0.00000000000001,
            note: '超微价测试',
            phone_call_enabled: false,
            one_shot: true,
            enabled: true,
            triggered_at_ms: null,
            created_at_ms: 1_796_450_000_000,
          },
        ]}
        ruleConfig={BASE_ANOMALY_CONFIG}
        voicePhoneEnabled={false}
        onOpenSettingsDrawer={vi.fn()}
        onRefreshRules={vi.fn()}
        onRefreshConfig={vi.fn()}
      />,
    );

    await user.click(screen.getByRole('tab', { name: /电话预警与异动阈值/ }));

    // 1) Micro-price < 1e-8 must NOT display as 0.00000000
    expect(await screen.findByText(/0\.00000000000001/)).toBeInTheDocument();

    // 2) Out-of-range ANOMALY_NUMERIC_FIELDS must explicitly surface adjustment notice
    const rapid1mInput = screen.getByLabelText('1m 急涨急跌幅度 (%)') as HTMLInputElement;
    const saveBtn = screen.getByRole('button', { name: '保存短线精灵阈值配置' });
    fireEvent.change(rapid1mInput, { target: { value: '0' } });
    fireEvent.mouseDown(saveBtn);
    fireEvent.blur(rapid1mInput, { relatedTarget: saveBtn });
    fireEvent.click(saveBtn);

    await waitFor(() => {
      expect(saveAnomalyRuleConfig).toHaveBeenCalledTimes(1);
    });
    expect(screen.getByText(/部分越界或非法参数已自动调整.*1m 急涨急跌幅度/)).toBeInTheDocument();
  }, 15000);

  it('resets cooldownText back to confirmed settings.phone_cooldown_secs when drawer closes via Escape', async () => {
    const user = userEvent.setup();
    const secretStatus = await defaultBridge.getSecretStatus();
    const bridge: BcmBridge = {
      ...defaultBridge,
      getSecretStatus: vi.fn().mockResolvedValue(secretStatus),
    };

    function Harness() {
      const [open, setOpen] = useState(true);
      return (
        <div>
          <button type="button" onClick={() => setOpen(true)}>
            打开设置
          </button>
          <NotificationAndNetDrawer
            open={open}
            initialTab="notify"
            onClose={() => setOpen(false)}
            bridge={bridge}
            settings={BASE_SETTINGS}
            settingsReady
            onSaveSettings={vi.fn()}
            initialEndpoints={[]}
            onEndpointsUpdated={vi.fn()}
            initialSecretStatus={secretStatus}
            onSecretStatusChange={vi.fn()}
          />
        </div>
      );
    }

    render(<Harness />);
    const cooldownInput = (await screen.findByLabelText('同标的防轰炸冷却秒数')) as HTMLInputElement;
    await user.clear(cooldownInput);
    await user.type(cooldownInput, '999abc');
    expect(cooldownInput.value).toBe('999abc');

    const feishuInput = screen.getByLabelText('飞书 Webhook 地址') as HTMLInputElement;
    await user.type(feishuInput, 'https://open.feishu.cn/dirty-draft');
    expect(feishuInput.value).toBe('https://open.feishu.cn/dirty-draft');

    await user.click(screen.getByRole('tab', { name: /免梯网络/ }));
    await user.click(screen.getByLabelText('固定自定义代理地址'));
    const proxyInput = (await screen.findByLabelText('自定义代理地址')) as HTMLInputElement;
    await user.clear(proxyInput);
    await user.type(proxyInput, 'http://127.0.0.1:9999');
    expect(proxyInput.value).toBe('http://127.0.0.1:9999');

    // Close via Escape without blurring
    await user.keyboard('{Escape}');
    await waitFor(() => {
      expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    });

    // Reopen drawer -> dirty drafts must be cleared back to confirmed defaults
    await user.click(screen.getByRole('button', { name: '打开设置' }));
    const reopenedInput = (await screen.findByLabelText('同标的防轰炸冷却秒数')) as HTMLInputElement;
    expect(reopenedInput.value).toBe('300');
    expect((screen.getByLabelText('飞书 Webhook 地址') as HTMLInputElement).value).toBe('');
    await user.click(screen.getByRole('tab', { name: /免梯网络/ }));
    await user.click(screen.getByLabelText('固定自定义代理地址'));
    expect((await screen.findByLabelText('自定义代理地址') as HTMLInputElement).value).toBe(
      'http://127.0.0.1:7890',
    );
  }, 15000);

  it('constrains CopyTradingView detail loading skeleton flex children with minWidth: 0 and maxWidth: 100%', async () => {
    const user = userEvent.setup();
    let resolveDetail!: () => void;
    const detailPending = new Promise<never>(() => {});
    void resolveDetail;
    const bridge: BcmBridge = {
      ...defaultBridge,
      queryCopyLobby: vi.fn().mockResolvedValue({
        items: [
          {
            portfolio_id: 'pid-skel-360',
            nickname: '移动端骨架测试',
            avatar_url: null,
            current_copy_count: 10,
            max_copy_count: 100,
            roi: 12.5,
            pnl: 1000,
            aum: 10_000,
            mdd: 5,
            win_rate: 60,
            sharp_ratio: 1.5,
            tags: [],
            sparkline: [],
          },
        ],
        total: 1,
      }),
      getTraderSnapshot: vi.fn().mockReturnValue(detailPending),
    };

    const { container } = render(
      <CopyTradingView
        bridge={bridge}
        watched={[]}
        cachedSnapshots={{}}
        onCacheSnapshot={vi.fn()}
        onRefreshWatched={vi.fn()}
        onSelectTraderForFutures={vi.fn()}
      />,
    );

    const detailBtn = await screen.findByRole('button', { name: /穿透详情/ });
    await user.click(detailBtn);

    await screen.findByText(/正在穿透回放近 60 天成交/);
    const skeletonLines = Array.from(container.querySelectorAll('.ct-skeleton-line')) as HTMLElement[];
    expect(skeletonLines.length).toBeGreaterThan(0);
    // The 240px skeleton subtitle line must have maxWidth: 100% so 360px mobile card does not overflow
    const wideLine = skeletonLines.find((el) => el.style.width === '240px');
    expect(wideLine).toBeDefined();
    expect(wideLine!.style.maxWidth).toBe('100%');
  }, 15000);
});
