import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { defaultBridge } from '../../bridge/client';
import type { BcmBridge } from '../../bridge/types';
import '../../design-system/tokens.css';
import { AutoStrategyView, formatShortDateTime } from './AutoStrategyView';

describe('AutoStrategyView theme tokens (#156)', () => {
  it('uses CSS var(--color-Buy) / var(--color-Sell) on equity curve polyline instead of hardcoded #2EBD85', async () => {
    const getStrategyState = vi.fn().mockResolvedValue(await defaultBridge.getStrategyState());
    const getSecretStatus = vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus());
    const baseReport = await defaultBridge.runStrategyBacktest('BTCUSDT', '1h', 'RegimeAdaptive');
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState,
      getSecretStatus,
    };

    const { container } = render(
      <AutoStrategyView
        bridge={bridge}
        initialCache={{
          state: null,
          secretStatus: null,
          reports: [{ ...baseReport, total_return_pct: 24 }],
          selectedReportPreset: 'RegimeAdaptive',
          btSymbol: 'BTCUSDT',
          btInterval: '1h',
        }}
      />,
    );

    await waitFor(() => {
      expect(getStrategyState).toHaveBeenCalled();
      expect(getSecretStatus).toHaveBeenCalled();
    });

    const polyline = container.querySelector('svg[viewBox="0 0 320 84"] polyline');
    expect(polyline).not.toBeNull();
    expect(polyline?.getAttribute('stroke')).toBe('var(--color-Buy)');
  });
});

describe('AutoStrategyView RiskGuard layout (#215)', () => {
  it('spans RiskGuard managed symbols field across the full grid row so the default symbol list is not truncated (#215)', async () => {
    const baseState = await defaultBridge.getStrategyState();
    const getStrategyState = vi.fn().mockResolvedValue({
      ...baseState,
      config: {
        ...baseState.config,
        symbols: ['BTCUSDT', 'ETHUSDT', 'MUUSDT', 'SNDKUSDT', 'CLUSDT'],
      },
    });
    const getSecretStatus = vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus());
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState,
      getSecretStatus,
    };

    render(<AutoStrategyView bridge={bridge} />);

    const symbolsInput = await screen.findByLabelText(/托管标的/);
    expect((symbolsInput as HTMLInputElement).value).toBe('BTCUSDT,ETHUSDT,MUUSDT,SNDKUSDT,CLUSDT');
    const symbolsField = symbolsInput.closest('label');
    expect(symbolsField).not.toBeNull();
    expect(symbolsField?.parentElement?.classList.contains('as-risk-grid')).toBe(true);
    expect(symbolsField?.classList.contains('as-risk-symbols-field')).toBe(true);
    expect(getComputedStyle(symbolsField!).gridColumn).toBe('1 / -1');
  });
});

describe('AutoStrategyView backtest credibility, config controls & closed ledger (#241)', () => {
  it('supports custom backtest symbol, sample window selection, time-span/short-sample warnings & ∞ profit factor', async () => {
    const user = userEvent.setup();
    const baseState = await defaultBridge.getStrategyState();
    const baseReport = await defaultBridge.runStrategyBacktest('SOLUSDT', '1h', 'TrendBreakout');
    const shortSampleReport = {
      ...baseReport,
      symbol: 'SOLUSDT',
      interval: '1h',
      bar_count: 1000,
      total_trades: 2,
      profit_factor: 99.0,
      sharpe_ratio: 14.5,
    };
    const compareStrategyPresets = vi.fn().mockResolvedValue([shortSampleReport]);
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue(baseState),
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
      compareStrategyPresets,
    };

    render(<AutoStrategyView bridge={bridge} />);

    const symInput = await screen.findByLabelText('回测合约标的');
    await user.clear(symInput);
    await user.type(symInput, 'solusdt');

    const limitSelect = screen.getByLabelText('回测样本K线数');
    await user.selectOptions(limitSelect, '1000');

    await user.click(screen.getByRole('button', { name: '拉取币安实盘 K 线并对比 6 套策略' }));

    await waitFor(() => {
      expect(compareStrategyPresets).toHaveBeenCalledWith(
        'SOLUSDT',
        '15m',
        1000,
        expect.objectContaining({ max_leverage: 5, risk_per_trade_pct: 1 }),
        expect.objectContaining({ bias: 'Neutral' }),
      );
    });

    expect(await screen.findByText(/每 8 小时 0\.01% 默认资金费率成本/)).toBeInTheDocument();
    expect(screen.getByText(/样本区间/)).toBeInTheDocument();
    expect(screen.getByText(/不足 5 笔/)).toBeInTheDocument();
    expect(screen.getByText(/∞/)).toBeInTheDocument();
  });

  it('allows configuring interval and max_open_positions and renders closed_trades ledger', async () => {
    const user = userEvent.setup();
    const baseState = await defaultBridge.getStrategyState();
    const stateWithClosed = {
      ...baseState,
      portfolio: {
        ...baseState.portfolio,
        open_positions: baseState.portfolio.open_positions.map((pos, idx) =>
          idx === 0 ? { ...pos, partial_taken: true } : pos,
        ),
        closed_trades: [
          {
            id: 'paper-closed-1',
            symbol: 'SOLUSDT',
            side: 'Long' as const,
            entry_price: 180.0,
            exit_price: 192.0,
            qty: 2.5,
            leverage: 5,
            pnl_usdt: 28.9,
            pnl_pct: 32.1,
            fee_usdt: 1.1,
            close_reason: '2R 减半保本',
            opened_at_ms: 1796500000000,
            closed_at_ms: 1796503600000,
          },
        ],
      },
    };
    const saveStrategyConfig = vi.fn().mockImplementation(async (cfg) => ({
      ...stateWithClosed,
      config: cfg,
    }));
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue(stateWithClosed),
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
      saveStrategyConfig,
    };

    render(<AutoStrategyView bridge={bridge} />);

    const intervalSelect = await screen.findByLabelText('托管执行周期');
    await user.selectOptions(intervalSelect, '4h');

    const maxPosInput = screen.getByLabelText(/最大同时持仓数/);
    fireEvent.change(maxPosInput, { target: { value: '4' } });

    await user.click(screen.getByRole('button', { name: '仅保存配置 / 停止托管' }));
    await waitFor(() => {
      expect(saveStrategyConfig).toHaveBeenCalledWith(
        expect.objectContaining({
          interval: '4h',
          risk: expect.objectContaining({ max_open_positions: 4 }),
        }),
      );
    });

    expect(screen.getByText(/历史已平仓复盘/)).toBeInTheDocument();
    expect(screen.getByText('2R已减半保本')).toBeInTheDocument();
    expect(screen.getByText('2R 减半保本')).toBeInTheDocument();
    expect(screen.getByText(/\+28\.90U \(\+32\.1%\)/)).toBeInTheDocument();
  });

  it('renders explicit field label and USDT unit suffix beside the paper reset capital input (#252)', async () => {
    const baseState = await defaultBridge.getStrategyState();
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue(baseState),
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
    };

    render(<AutoStrategyView bridge={bridge} />);

    const capInput = (await screen.findByLabelText('重置模拟盘本金')) as HTMLInputElement;
    const labelWrap = capInput.closest('label');
    expect(labelWrap).not.toBeNull();
    expect(labelWrap).toHaveTextContent('模拟盘重置本金');
    expect(capInput.closest('.bn-field')).toHaveTextContent('USDT');
  });

  it('preserves trailing comma while typing managed symbols and passes unsaved risk draft to compareStrategyPresets (#247)', async () => {
    const user = userEvent.setup();
    const baseState = await defaultBridge.getStrategyState();
    const getStrategyState = vi.fn().mockResolvedValue({
      ...baseState,
      config: {
        ...baseState.config,
        symbols: ['BTCUSDT'],
        risk: {
          ...baseState.config.risk,
          max_leverage: 5,
          risk_per_trade_pct: 1,
        },
      },
    });
    const getSecretStatus = vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus());
    const compareStrategyPresets = vi
      .fn()
      .mockResolvedValue(await defaultBridge.compareStrategyPresets('BTCUSDT', '15m', 500));
    const saveStrategyConfig = vi.fn().mockImplementation(async (config) => ({
      ...baseState,
      config,
    }));

    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState,
      getSecretStatus,
      compareStrategyPresets,
      saveStrategyConfig,
    };

    let latestCache: import('./AutoStrategyView').StrategyViewCache | undefined;
    const { unmount } = render(
      <AutoStrategyView
        bridge={bridge}
        onCacheUpdate={(c) => {
          latestCache = c;
        }}
      />,
    );

    const symbolsInput = (await screen.findByLabelText(/托管标的/)) as HTMLInputElement;
    await user.type(symbolsInput, ',');
    expect(symbolsInput.value).toBe('BTCUSDT,');

    await user.type(symbolsInput, 'solusdt');
    expect(symbolsInput.value).toBe('BTCUSDT,solusdt');

    const levInput = screen.getByLabelText(/最大杠杆上限/) as HTMLInputElement;
    await user.clear(levInput);
    await user.type(levInput, '12');

    await user.click(screen.getByRole('button', { name: '拉取币安实盘 K 线并对比 6 套策略' }));
    await waitFor(() => {
      expect(compareStrategyPresets).toHaveBeenCalledWith(
        'BTCUSDT',
        '15m',
        500,
        expect.objectContaining({ max_leverage: 12 }),
        expect.objectContaining({ bias: 'Neutral' }),
      );
    });
    const captionBeforeUnmount = await screen.findByText(/本次回测生效风控/);
    expect(captionBeforeUnmount).toHaveTextContent(/杠杆\s*12x/);

    await user.click(screen.getByRole('button', { name: '仅保存配置 / 停止托管' }));
    await waitFor(() => {
      expect(saveStrategyConfig).toHaveBeenCalledWith(
        expect.objectContaining({
          symbols: ['BTCUSDT', 'SOLUSDT'],
          risk: expect.objectContaining({ max_leverage: 12 }),
        }),
      );
    });

    unmount();
    render(<AutoStrategyView bridge={bridge} initialCache={latestCache} />);
    const captionAfterRemount = await screen.findByText(/本次回测生效风控/);
    expect(captionAfterRemount).toHaveTextContent(/杠杆\s*12x/);
  });

  it('rejects malformed backtest btSymbol before invoking compareStrategyPresets (#264)', async () => {
    const user = userEvent.setup();
    const compareStrategyPresets = vi.fn().mockResolvedValue([]);
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue(await defaultBridge.getStrategyState()),
      compareStrategyPresets,
    };

    render(<AutoStrategyView bridge={bridge} />);
    const btInput = await screen.findByLabelText('回测合约标的');
    await user.clear(btInput);
    await user.type(btInput, 'BTCUSDT!!!');
    await user.click(screen.getByRole('button', { name: '拉取币安实盘 K 线并对比 6 套策略' }));

    expect(await screen.findByText(/合约代码格式无效/)).toBeInTheDocument();
    expect(compareStrategyPresets).not.toHaveBeenCalled();
  });

  it('preserves sub-cent entry/stop/exit prices and avoids -0.00% / -0.00U in AutoStrategyView (#292)', async () => {
    const baseState = await defaultBridge.getStrategyState();
    const baseReport = await defaultBridge.runStrategyBacktest('1000PEPEUSDT', '1h', 'TrendBreakout');
    const zeroDdReport = {
      ...baseReport,
      max_drawdown_pct: 0,
      total_return_pct: -0.001,
      trades: [
        {
          id: 'bt-pepe-1',
          symbol: '1000PEPEUSDT',
          side: 'Long' as const,
          entry_price: 0.0085123,
          exit_price: 0.0089123,
          qty: 12000,
          leverage: 5,
          pnl_usdt: -0.001,
          pnl_pct: -0.001,
          fee_usdt: 0.05,
          close_reason: '止盈',
          opened_at_ms: 1796420000000,
          closed_at_ms: 1796425000000,
        },
      ],
    };
    const state = {
      ...baseState,
      portfolio: {
        ...baseState.portfolio,
        open_positions: [
          {
            symbol: '1000PEPEUSDT',
            side: 'Long' as const,
            entry_price: 0.0085123,
            mark_price: 0.0085100,
            stop_price: 0.0079123,
            take_profit_price: 0.0095123,
            liquidation_price: 0.0068,
            qty: 12000,
            leverage: 5,
            margin_used_usdt: 20,
            unrealized_pnl_usdt: -0.001,
            opened_at_ms: 1796425000000,
            partial_taken: false,
            pyramid_count: 0,
            atr_at_entry: 0.0002,
          },
        ],
        closed_trades: [
          {
            id: 'cl-neiro-1',
            symbol: 'NEIROUSDT',
            side: 'Short' as const,
            entry_price: 0.0002512,
            exit_price: 0.0002401,
            qty: 50000,
            leverage: 5,
            pnl_usdt: -0.001,
            pnl_pct: -0.001,
            fee_usdt: 0.02,
            close_reason: '止盈',
            opened_at_ms: 1796420000000,
            closed_at_ms: 1796425000000,
          },
        ],
      },
    };
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue(state),
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
    };

    const { container } = render(
      <AutoStrategyView
        bridge={bridge}
        initialCache={{
          state,
          secretStatus: null,
          reports: [zeroDdReport],
          selectedReportPreset: 'TrendBreakout',
          btSymbol: '1000PEPEUSDT',
          btInterval: '1h',
        }}
      />,
    );

    expect(await screen.findByText(/0\.0085123/)).toBeInTheDocument();
    expect(screen.getByText(/0\.0079123/)).toBeInTheDocument();
    expect(screen.getByText(/0\.0002512/)).toBeInTheDocument();
    expect(screen.getByText(/0\.0002401/)).toBeInTheDocument();
    expect(container.textContent).not.toContain('-0.00%');
    expect(container.textContent).not.toContain('-0.00U');
    expect(container.textContent).not.toContain('---%');
    const polyline = container.querySelector('svg[viewBox="0 0 320 84"] polyline');
    expect(polyline?.getAttribute('stroke')).toBe('var(--color-Buy)');
  });

  it('renders -- instead of ---% when max_drawdown_pct is NaN (#292)', async () => {
    const baseState = await defaultBridge.getStrategyState();
    const baseReport = await defaultBridge.runStrategyBacktest('BTCUSDT', '1h', 'TrendBreakout');
    const nanDdReport = {
      ...baseReport,
      max_drawdown_pct: Number.NaN,
    };
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue(baseState),
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
    };

    const { container } = render(
      <AutoStrategyView
        bridge={bridge}
        initialCache={{
          state: baseState,
          secretStatus: null,
          reports: [nanDdReport],
          selectedReportPreset: 'TrendBreakout',
          btSymbol: 'BTCUSDT',
          btInterval: '1h',
        }}
      />,
    );

    expect(await screen.findByText(/历史回测横向对比/)).toBeInTheDocument();
    expect(container.textContent).not.toContain('---%');
  });

  it('catches initial IPC errors and uses layout-agnostic backtest guidance copy (#273, #330)', async () => {
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockRejectedValue(new Error('sqlite busy')),
      getSecretStatus: vi.fn().mockRejectedValue(new Error('dpapi error')),
      onStrategyStateUpdated: vi.fn().mockRejectedValue(new Error('listen failed')),
    };

    render(<AutoStrategyView bridge={bridge} />);

    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(/加载策略与风控状态失败/);

    // Mobile-friendly layout-agnostic guidance text (no "点击右上角按钮")
    expect(screen.queryByText(/点击右上角按钮/)).not.toBeInTheDocument();
    expect(
      screen.getByText(/点击「拉取币安实盘 K 线并对比 6 套策略」按钮/),
    ).toBeInTheDocument();
  });

  it('enforces tabular-nums (.num), right-aligned .num-col tables, and taste/binance card/button radii (#295)', async () => {
    const baseState = await defaultBridge.getStrategyState();
    const baseReport = await defaultBridge.runStrategyBacktest('BTCUSDT', '1h', 'TrendBreakout');
    const stateWithTrades = {
      ...baseState,
      portfolio: {
        ...baseState.portfolio,
        open_positions: [
          {
            symbol: 'BTCUSDT',
            side: 'Long' as const,
            entry_price: 95000,
            mark_price: 95850,
            stop_price: 94000,
            take_profit_price: 97000,
            liquidation_price: 88000,
            qty: 0.05,
            leverage: 5,
            margin_used_usdt: 950,
            unrealized_pnl_usdt: 42.5,
            opened_at_ms: 1796425000000,
            partial_taken: false,
            pyramid_count: 0,
            atr_at_entry: 500,
          },
        ],
        closed_trades: [
          {
            id: 'cl-btc-1',
            symbol: 'BTCUSDT',
            side: 'Long' as const,
            entry_price: 94000,
            exit_price: 95200,
            qty: 0.05,
            leverage: 5,
            pnl_usdt: 58.2,
            pnl_pct: 6.1,
            fee_usdt: 1.8,
            close_reason: '止盈',
            opened_at_ms: 1796420000000,
            closed_at_ms: 1796425000000,
          },
        ],
      },
    };
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue(stateWithTrades),
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
    };

    const { container } = render(
      <AutoStrategyView
        bridge={bridge}
        initialCache={{
          state: stateWithTrades,
          secretStatus: null,
          reports: [baseReport],
          selectedReportPreset: 'TrendBreakout',
          btSymbol: 'BTCUSDT',
          btInterval: '1h',
        }}
      />,
    );

    expect(await screen.findByText(/资金曲线预览/)).toBeInTheDocument();
    const curveTitle = screen.getByText(/资金曲线预览/);
    expect(curveTitle).toHaveClass('num');

    const riskGrid = container.querySelector('.as-risk-grid');
    expect(riskGrid).toBeTruthy();
    const riskInputs = Array.from(riskGrid!.querySelectorAll('input[inputmode]'));
    expect(riskInputs).toHaveLength(6);
    for (const inp of riskInputs) {
      expect(inp).toHaveClass('num');
    }

    // Backtest comparison table: numeric headers and cells use .num-col
    const tables = Array.from(container.querySelectorAll('table'));
    expect(tables.length).toBeGreaterThanOrEqual(3);
    const backtestHeaders = Array.from(tables[0].querySelectorAll('thead th'));
    expect(backtestHeaders[0]).not.toHaveClass('num-col');
    for (const th of backtestHeaders.slice(1)) {
      expect(th).toHaveClass('num-col');
    }
    const backtestRowCells = Array.from(tables[0].querySelectorAll('tbody tr:first-child td'));
    for (const td of backtestRowCells.slice(1)) {
      expect(td).toHaveClass('num-col');
    }

    // Section cards follow taste/binance 16px card radius and yellow CTA buttons follow 8px button radius
    const section1 = screen.getByText(/1\. 六套策略历史回测横向对比/).closest('section') as HTMLElement;
    expect(section1.style.borderRadius).toBe('16px');
    const yellowBtns = Array.from(container.querySelectorAll('button.bn-btn-yellow')) as HTMLButtonElement[];
    expect(yellowBtns.length).toBeGreaterThan(0);
    for (const btn of yellowBtns) {
      expect(btn.style.borderRadius).not.toBe('4px');
    }

    // Numeric inputs and symbols input enforce maxLength (#397)
    for (const inp of riskInputs) {
      expect((inp as HTMLInputElement).maxLength).toBe(16);
    }
    const resetCapInp = screen.getByLabelText('重置模拟盘本金') as HTMLInputElement;
    expect(resetCapInp.maxLength).toBe(16);
  });
});

describe('AutoStrategyView layout parity & beginner UX (#431, #450)', () => {
  it('aligns RiskGuard row controls at bottom with concise stop-loss & preset labels (#431)', async () => {
    const baseState = await defaultBridge.getStrategyState();
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue(baseState),
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
    };

    const { container } = render(<AutoStrategyView bridge={bridge} />);

    const riskInput = await screen.findByLabelText(/单笔最大止损风险/);
    const riskGrid = container.querySelector('.as-risk-grid') as HTMLElement | null;
    expect(riskGrid).not.toBeNull();
    expect(getComputedStyle(riskGrid!).alignItems).toBe('end');

    // Concise label avoids wrapping onto 2 lines at 1440px
    const stopLossLabel = riskInput.id
      ? container.querySelector(`label[for="${riskInput.id}"]`)
      : riskInput.closest('label')?.querySelector('span');
    expect(stopLossLabel?.textContent?.trim()).toBe('单笔最大止损风险 (0.25%–5%)');

    // EventDrivenAoying preset option is concise enough not to truncate in the <select>
    const presetSelect = screen.getByLabelText('主执行策略预设') as HTMLSelectElement;
    const eventOption = Array.from(presetSelect.options).find(
      (opt) => opt.value === 'EventDrivenAoying',
    );
    expect(eventOption?.textContent).toBe('事件驱动 · 熬鹰预期差');
  });

  it('renders loading placeholder & retry fallback when draftConfig is null (#450)', async () => {
    const user = userEvent.setup();
    const baseState = await defaultBridge.getStrategyState();
    const getStrategyState = vi
      .fn()
      .mockRejectedValueOnce(new Error('network timeout'))
      .mockResolvedValueOnce(baseState);
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState,
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
    };

    render(<AutoStrategyView bridge={bridge} />);

    // Loading state before promise settles
    expect(screen.getByText(/2\. 自动托管与硬风控底线/)).toBeInTheDocument();

    const retryBtn = await screen.findByRole('button', { name: '重试加载配置' });
    await user.click(retryBtn);

    expect(await screen.findByLabelText('主执行策略预设')).toBeInTheDocument();
    expect(getStrategyState).toHaveBeenCalledTimes(2);
  }, 15000);

  it('exposes retry button in top error alert banner when getStrategyState fails (#463)', async () => {
    const user = userEvent.setup();
    const baseState = await defaultBridge.getStrategyState();
    const getStrategyState = vi
      .fn()
      .mockRejectedValueOnce(new Error('network timeout'))
      .mockResolvedValueOnce(baseState);
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState,
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
    };

    render(<AutoStrategyView bridge={bridge} onOpenNetworkSettings={vi.fn()} />);

    const alertBanner = await screen.findByRole('alert');
    const topRetryBtn = within(alertBanner).getByRole('button', { name: '重试加载' });
    await user.click(topRetryBtn);

    expect(await screen.findByLabelText('主执行策略预设')).toBeInTheDocument();
    expect(getStrategyState).toHaveBeenCalledTimes(2);
  }, 15000);

  it('collapses high-order catalyst config by default under RegimeAdaptive, removes raw English enums/logs, and exposes dedicated AI key save (#450)', async () => {
    const user = userEvent.setup();
    const baseState = await defaultBridge.getStrategyState();
    const stateWithLogs = {
      ...baseState,
      config: {
        ...baseState.config,
        preset: 'RegimeAdaptive' as const,
        ai_filter: { ...baseState.config.ai_filter, enabled: false },
      },
      logs: [
        { timestamp_ms: 1796540000000, level: 'INFO', symbol: 'SYSTEM', message: '策略引擎就绪' },
        { timestamp_ms: 1796540001000, level: 'WARN', symbol: 'RISK', message: '单笔风险校验通过' },
      ],
    };
    const saveSecret = vi.fn().mockResolvedValue(undefined);
    const saveStrategyConfig = vi.fn().mockImplementation(async (cfg) => ({
      ...stateWithLogs,
      config: cfg,
    }));
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue(stateWithLogs),
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
      saveSecret,
      saveStrategyConfig,
    };

    const { container } = render(<AutoStrategyView bridge={bridge} />);

    await screen.findByLabelText('主执行策略预设');

    // 1) High-order catalyst fields are collapsed by default under RegimeAdaptive
    expect(screen.queryByLabelText('事件催化剂预期方向')).not.toBeInTheDocument();

    // Expanding manually reveals pure Chinese bias labels (no Neutral · / Bullish · / Bearish ·)
    await user.click(screen.getByRole('button', { name: /展开高阶配置/ }));
    const biasSelect = screen.getByLabelText('事件催化剂预期方向') as HTMLSelectElement;
    const optionTexts = Array.from(biasSelect.options).map((o) => o.textContent ?? '');
    for (const txt of optionTexts) {
      expect(txt).not.toMatch(/\b(Neutral|Bullish|Bearish)\b/);
    }

    // 2) Strategy logs translate [SYSTEM] / [RISK] into [系统] / [风控]
    expect(container.textContent).not.toContain('[SYSTEM]');
    expect(container.textContent).not.toContain('[RISK]');
    expect(screen.getByText('[系统]')).toBeInTheDocument();
    expect(screen.getByText('[风控]')).toBeInTheDocument();

    // 3) API drawer has Testnet mainnet warning and a dedicated "保存 AI 密钥" button
    await user.click(screen.getByRole('button', { name: '配置 Testnet API 与 AI 过滤' }));
    const testnetWarning = screen.getByText(/切勿填写币安主站实盘密钥/);
    expect(testnetWarning.textContent).toContain('testnet.binancefuture.com');

    const saveAiKeyBtn = screen.getByRole('button', { name: '保存 AI 密钥' });
    await user.click(saveAiKeyBtn);
    expect(saveSecret).not.toHaveBeenCalled();
    expect(screen.getByText(/请先输入 AI 密钥/)).toBeInTheDocument();

    const aiKeyInput = screen.getByLabelText('AI 密钥') as HTMLInputElement;
    await user.type(aiKeyInput, 'sk-test-ai-key-1234');
    await user.click(saveAiKeyBtn);
    await waitFor(() => {
      expect(saveSecret).toHaveBeenCalledWith('ai_filter_api_key', 'sk-test-ai-key-1234');
    });
    expect(aiKeyInput.value).toBe('');

    // 4) Pending AI key is also saved when clicking "仅保存配置 / 停止托管"
    await user.type(aiKeyInput, 'sk-test-ai-key-5678');
    await user.click(screen.getByRole('button', { name: '仅保存配置 / 停止托管' }));
    await waitFor(() => {
      expect(saveSecret).toHaveBeenCalledWith('ai_filter_api_key', 'sk-test-ai-key-5678');
      expect(saveStrategyConfig).toHaveBeenCalled();
    });

    // 5) Partial failure: if saveSecret succeeds while saveStrategyConfig rejects, error clearly notes AI key was saved
    saveStrategyConfig.mockRejectedValueOnce(new Error('backend busy'));
    await user.type(aiKeyInput, 'sk-test-ai-key-9999');
    await user.click(screen.getByRole('button', { name: '仅保存配置 / 停止托管' }));
    const partialAlert = await screen.findByRole('alert');
    expect(partialAlert).toHaveTextContent(/AI 密钥已加密保存，但策略配置保存失败/);
    expect(aiKeyInput.value).toBe('');
  }, 15000);

  it('clamps comma-separated positive out-of-range risk and reset capital values on blur while rejecting negative/zero, and bounds backtest symbol input (#535)', async () => {
    const baseState = await defaultBridge.getStrategyState();
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue(baseState),
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
    };

    render(<AutoStrategyView bridge={bridge} />);

    const riskLossInput = (await screen.findByLabelText(/单笔最大止损风险/)) as HTMLInputElement;
    const maxLevInput = screen.getByLabelText(/最大杠杆上限/) as HTMLInputElement;
    const drawdownInput = screen.getByLabelText(/日内回撤熔断线/) as HTMLInputElement;
    const maxPosInput = screen.getByLabelText(/最大同时持仓数/) as HTMLInputElement;
    const resetCapInput = screen.getByLabelText('重置模拟盘本金') as HTMLInputElement;
    const btSymbolInput = screen.getByLabelText('回测合约标的') as HTMLInputElement;

    // 1) Comma-separated out-of-range positive values clamp identically to plain/scientific out-of-range values
    fireEvent.change(riskLossInput, { target: { value: '20,000,000' } });
    fireEvent.blur(riskLossInput);
    expect(riskLossInput.value).toBe('5');

    fireEvent.change(maxLevInput, { target: { value: '20,000,000' } });
    fireEvent.blur(maxLevInput);
    expect(maxLevInput.value).toBe('20');

    fireEvent.change(drawdownInput, { target: { value: '+20,000,000' } });
    fireEvent.blur(drawdownInput);
    expect(drawdownInput.value).toBe('25');

    fireEvent.change(maxPosInput, { target: { value: '20,000,000' } });
    fireEvent.blur(maxPosInput);
    expect(maxPosInput.value).toBe('5');

    fireEvent.change(resetCapInput, { target: { value: '20,000,000' } });
    fireEvent.blur(resetCapInput);
    expect(resetCapInput.value).toBe('10000000');

    // 2) Negative comma-separated and zero values still reject and revert to previous valid value
    fireEvent.change(riskLossInput, { target: { value: '-20,000,000' } });
    fireEvent.blur(riskLossInput);
    expect(riskLossInput.value).toBe('5');

    fireEvent.change(resetCapInput, { target: { value: '0,000' } });
    fireEvent.blur(resetCapInput);
    expect(resetCapInput.value).toBe(String(baseState.config.risk.initial_capital_usdt));

    // 2.5) In-range comma-separated value normalizes cleanly and positive below-min clamps to spec.min
    fireEvent.change(resetCapInput, { target: { value: '1,500' } });
    fireEvent.blur(resetCapInput);
    expect(resetCapInput.value).toBe('1500');

    fireEvent.change(riskLossInput, { target: { value: '0.1' } });
    fireEvent.blur(riskLossInput);
    expect(riskLossInput.value).toBe('0.25');

    // 3) Backtest symbol input enforces maxLength=32 and truncates pasted oversized strings
    expect(btSymbolInput.maxLength).toBe(32);
    fireEvent.change(btSymbolInput, { target: { value: `btc${'x'.repeat(200)}` } });
    expect(btSymbolInput.value).toBe(`BTC${'X'.repeat(29)}`);
    expect(btSymbolInput.value.length).toBe(32);
  }, 15000);

  it('uses high-contrast #0B0E11 text on #F6465D kill switch and solid --color-Input on neutral status badge (#561)', async () => {
    const baseState = await defaultBridge.getStrategyState();
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue({
        ...baseState,
        config: { ...baseState.config, auto_enabled: false },
        portfolio: { ...baseState.portfolio, kill_switch_triggered: false },
      }),
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
    };

    render(<AutoStrategyView bridge={bridge} />);

    const killBtn = await screen.findByRole('button', { name: '紧急一键全平' });
    expect(killBtn).toHaveStyle({
      background: '#F6465D',
      color: '#0B0E11',
    });

    const neutralBadge = screen.getByText('托管待启动');
    expect(neutralBadge).toHaveStyle({
      background: 'var(--color-Input)',
    });
  });

  it('passes unsaved event_catalyst draft to compareStrategyPresets and updates browser preview mock (#486)', async () => {
    const user = userEvent.setup();
    const baseState = await defaultBridge.getStrategyState();
    const compareStrategyPresets = vi
      .fn()
      .mockResolvedValue(await defaultBridge.compareStrategyPresets('BTCUSDT', '15m', 500));
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue(baseState),
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
      compareStrategyPresets,
    };

    render(<AutoStrategyView bridge={bridge} />);

    const expandBtn = await screen.findByRole('button', { name: '展开高阶配置' });
    await user.click(expandBtn);

    const biasSelect = screen.getByLabelText('事件催化剂预期方向');
    await user.selectOptions(biasSelect, 'Bullish');

    const noteInput = screen.getByLabelText('核心事件催化剂笔记');
    await user.clear(noteInput);
    await user.type(noteInput, '  FOMC 降息预期发酵  ');

    await user.click(screen.getByRole('button', { name: '拉取币安实盘 K 线并对比 6 套策略' }));

    await waitFor(() => {
      expect(compareStrategyPresets).toHaveBeenCalledWith(
        'BTCUSDT',
        '15m',
        500,
        expect.objectContaining({ max_leverage: 5 }),
        expect.objectContaining({
          bias: 'Bullish',
          catalyst_note: 'FOMC 降息预期发酵',
        }),
      );
    });
  });

  it('guards formatShortDateTime and backtest time span against >8.64e15 / Invalid Date timestamps (#633)', async () => {
    const baseState = await defaultBridge.getStrategyState();
    const baseReport = await defaultBridge.runStrategyBacktest('BTCUSDT', '1h', 'RegimeAdaptive');
    const badReport = {
      ...baseReport,
      equity_curve: [
        { ...baseReport.equity_curve[0], timestamp_ms: 9e15 },
        { ...baseReport.equity_curve[baseReport.equity_curve.length - 1], timestamp_ms: 9e15 + 1000 },
      ],
      trades: [
        {
          id: 'tr-bad-1',
          symbol: 'BTCUSDT',
          side: 'Long' as const,
          entry_price: 90000,
          exit_price: 91000,
          qty: 0.1,
          leverage: 5,
          pnl_usdt: 100,
          pnl_pct: 1.1,
          fee_usdt: 4.5,
          close_reason: '止盈',
          opened_at_ms: 9e15,
          closed_at_ms: 9e15,
        },
      ],
    };
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue(baseState),
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
    };

    const { container } = render(
      <AutoStrategyView
        bridge={bridge}
        initialCache={{
          state: null,
          secretStatus: null,
          reports: [badReport],
          selectedReportPreset: 'RegimeAdaptive',
          btSymbol: 'BTCUSDT',
          btInterval: '1h',
        }}
      />,
    );

    expect(await screen.findByText(/资金曲线预览/)).toBeInTheDocument();
    expect(screen.queryByText(/样本区间/)).not.toBeInTheDocument();
    expect(container.textContent).not.toContain('NaN-NaN-NaN');
    expect(formatShortDateTime(0)).toBe('--');
    expect(formatShortDateTime(-1000)).toBe('--');
    expect(formatShortDateTime(9e15)).toBe('--');
    expect(formatShortDateTime(Number.NaN)).toBe('--');
  });

  it('exposes LiquiditySweepStructure dynamic radar toggle & 21-bar warmup span (#599)', async () => {
    const user = userEvent.setup();
    const baseState = await defaultBridge.getStrategyState();
    const baseReports = await defaultBridge.compareStrategyPresets('BTCUSDT', '15m', 240);
    const saveStrategyConfig = vi.fn().mockImplementation(async (cfg) => ({
      ...baseState,
      config: cfg,
    }));
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue(baseState),
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
      compareStrategyPresets: vi.fn().mockResolvedValue(
        baseReports.map((r) => ({ ...r, bar_count: 240 })),
      ),
      saveStrategyConfig,
    };

    render(<AutoStrategyView bridge={bridge} />);

    // Switching to LiquiditySweepStructure exposes dynamic_radar_enabled toggle (default true)
    const presetSelect = await screen.findByLabelText('主执行策略预设');
    await user.selectOptions(presetSelect, 'LiquiditySweepStructure');
    const radarCheckbox = screen.getByLabelText('启用第6套策略全市场动态选币扩池') as HTMLInputElement;
    expect(radarCheckbox.checked).toBe(true);
    await user.click(radarCheckbox);
    expect(radarCheckbox.checked).toBe(false);
    await user.click(screen.getByRole('button', { name: '仅保存配置 / 停止托管' }));
    await waitFor(() => {
      expect(saveStrategyConfig).toHaveBeenCalledWith(
        expect.objectContaining({
          preset: 'LiquiditySweepStructure',
          dynamic_radar_enabled: false,
        }),
      );
    });

    // Backtest comparison shows 52-bar warmup for EMA presets and 21-bar warmup for LiquiditySweepStructure
    await user.click(screen.getByRole('button', { name: '拉取币安实盘 K 线并对比 6 套策略' }));
    expect(await screen.findByText(/指标预热 52 根 · 有效评估 188 根/)).toBeInTheDocument();
    await user.click(screen.getByRole('row', { name: /裸K结构 · 流动性扫损/ }));
    expect(await screen.findByText(/指标预热 21 根 · 有效评估 219 根/)).toBeInTheDocument();
  }, 15000);

  it('supports Walk-Forward OOS + cost multiplier, portfolio concentration risk inputs + reset, and attribution/export (#603)', async () => {
    const user = userEvent.setup();
    const baseState = await defaultBridge.getStrategyState();
    const stateWithAttr = {
      ...baseState,
      attribution: {
        total_trades: 2,
        overall_win_rate_pct: 50,
        total_net_pnl_usdt: 23.34,
        by_close_reason: [
          { key: '2r_partial', label: '2R 减半保本', total_trades: 1, wins: 1, win_rate_pct: 100, net_pnl_usdt: 29.32, avg_pnl_usdt: 29.32 },
        ],
        by_holding_duration: [
          { key: '2_1h_4h', label: '1–4小时 (波段)', total_trades: 2, wins: 1, win_rate_pct: 50, net_pnl_usdt: 23.34, avg_pnl_usdt: 11.67 },
        ],
        by_session_utc: [
          { key: '1_asia', label: '亚盘 00–08 UTC', total_trades: 2, wins: 1, win_rate_pct: 50, net_pnl_usdt: 23.34, avg_pnl_usdt: 11.67 },
        ],
        by_side: [],
      },
    };
    const compareStrategyPresets = vi.fn().mockImplementation((...args) =>
      defaultBridge.compareStrategyPresets(args[0], args[1], args[2], args[3], args[4], args[5], args[6]),
    );
    const saveStrategyConfig = vi.fn().mockImplementation(async (cfg) => ({
      ...stateWithAttr,
      config: cfg,
    }));
    const exportTradeReview = vi.fn().mockResolvedValue({
      filename: 'bcm-strategy-trades-1700000000.csv',
      mime_type: 'text/csv;charset=utf-8',
      content: '\uFEFFid,symbol\nt1,BTCUSDT',
      record_count: 1,
    });
    const bridge: BcmBridge = {
      ...defaultBridge,
      getStrategyState: vi.fn().mockResolvedValue(stateWithAttr),
      getSecretStatus: vi.fn().mockResolvedValue(await defaultBridge.getSecretStatus()),
      compareStrategyPresets,
      saveStrategyConfig,
      exportTradeReview,
    };

    render(<AutoStrategyView bridge={bridge} />);

    // 1. Select 3x cost stress multiplier & verify Walk-Forward OOS renders
    const costSelect = await screen.findByLabelText('滑点与手续费压力倍数');
    await user.selectOptions(costSelect, '3');
    await user.click(screen.getByRole('button', { name: '拉取币安实盘 K 线并对比 6 套策略' }));
    await waitFor(() => {
      expect(compareStrategyPresets).toHaveBeenCalledWith(
        'BTCUSDT',
        '15m',
        500,
        expect.anything(),
        expect.anything(),
        3,
        true,
      );
    });
    expect(await screen.findByTestId('walk-forward-summary')).toHaveTextContent('Walk-Forward 样本外验证 (70%/30%)');

    // 2. Edit portfolio exposure & same-side max positions, save, then test reset-to-default
    const expInput = screen.getByLabelText('组合总名义敞口上限 (50%–1500%)') as HTMLInputElement;
    const sameSideInput = screen.getByLabelText('同向最大持仓数 (1–5)') as HTMLInputElement;
    await user.clear(expInput);
    await user.type(expInput, '300');
    await user.clear(sameSideInput);
    await user.type(sameSideInput, '1');
    await user.click(screen.getByRole('button', { name: '仅保存配置 / 停止托管' }));
    await waitFor(() => {
      expect(saveStrategyConfig).toHaveBeenCalledWith(
        expect.objectContaining({
          risk: expect.objectContaining({
            max_portfolio_exposure_pct: 300,
            max_same_side_positions: 1,
          }),
        }),
      );
    });
    await user.click(screen.getByRole('button', { name: '恢复默认风控' }));
    expect(expInput.value).toBe('500');
    expect(sameSideInput.value).toBe('2');

    // 3. Win-rate attribution & CSV/JSON export
    expect(screen.getByTestId('strategy-winrate-attribution')).toHaveTextContent('胜率归因摘要');
    await user.click(screen.getByRole('button', { name: '导出账单 CSV' }));
    await waitFor(() => {
      expect(exportTradeReview).toHaveBeenCalledWith('StrategyClosedTrades', 'Csv', undefined);
    });
  }, 15000);
});
