import { beforeEach, describe, expect, it } from 'vitest';
import {
  COPY_SIZER_STORAGE_KEY,
  DEFAULT_COPY_SIZER_PREFS,
  calculateCopySizing,
  computeSymbolEffectiveLeverage,
  defaultSymbolTradeSpec,
  estimatePositionLiquidationPrice,
  evaluateEntryPriceDiff,
  loadCopySizerPrefs,
  parseCopySizerStorageRaw,
  quantizeToStep,
  sanitizeCopySizerPrefs,
  saveCopySizerPrefs,
} from './copySizing';

describe('defaultSymbolTradeSpec & calculateCopySizing (exchangeInfo alignment)', () => {
  it('matches live exchangeInfo precision and thresholds for BTC, DOGE, XRP, SUI, CL, MU, SNDK, 1000PEPE', () => {
    const btc = defaultSymbolTradeSpec('BTCUSDT');
    expect(btc.min_notional).toBe(50);
    expect(btc.tick_size).toBe(0.1);
    expect(btc.step_size).toBe(0.001);
    expect(btc.price_precision).toBe(1);
    expect(btc.quantity_precision).toBe(3);

    const doge = defaultSymbolTradeSpec('DOGEUSDT');
    expect(doge.tick_size).toBe(0.00001);
    expect(doge.price_precision).toBe(5);
    expect(doge.step_size).toBe(1);
    expect(doge.quantity_precision).toBe(0);

    for (const sym of ['XRPUSDT', 'SUIUSDT']) {
      const s = defaultSymbolTradeSpec(sym);
      expect(s.tick_size).toBe(0.0001);
      expect(s.price_precision).toBe(4);
      expect(s.step_size).toBe(0.1);
      expect(s.min_qty).toBe(0.1);
      expect(s.quantity_precision).toBe(1);
    }

    for (const sym of ['CLUSDT', 'MUUSDT', 'SNDKUSDT']) {
      const s = defaultSymbolTradeSpec(sym);
      expect(s.tick_size).toBe(0.01);
      expect(s.price_precision).toBe(2);
      expect(s.step_size).toBe(0.01);
      expect(s.min_qty).toBe(0.01);
      expect(s.quantity_precision).toBe(2);
    }

    const pepe = defaultSymbolTradeSpec('1000PEPEUSDT');
    expect(pepe.tick_size).toBe(0.0000001);
    expect(pepe.price_precision).toBe(7);
    expect(pepe.step_size).toBe(1);
    expect(pepe.quantity_precision).toBe(0);
  });

  it('quantizes XRPUSDT copy sizing to 0.1 step_size instead of coarse integer 1', () => {
    const xrpSpec = defaultSymbolTradeSpec('XRPUSDT');
    const res = calculateCopySizing(
      {
        user_capital_usdt: 100,
        trader_margin_balance_usdt: 1000,
        trader_position_notional_usdt: 2000,
        trader_effective_leverage: 2,
        copy_ratio: 0.5,
        ref_price: 2.4,
        stop_loss_pct: 2,
      },
      xrpSpec,
    );
    // target notional = 100 * 0.5 * 2 = 100 USDT -> raw qty = 100 / 2.4 = 41.666... -> 41.6 XRP
    expect(res.suggested_qty).toBeCloseTo(41.6, 6);
    expect(res.below_min_notional).toBe(false);
  });

  it('computes single-symbol effective leverage separately from account-wide leverage (#235)', () => {
    expect(computeSymbolEffectiveLeverage(null, 1_148_538.02)).toBeNull();
    expect(computeSymbolEffectiveLeverage(0, 1_148_538.02)).toBeNull();
    expect(computeSymbolEffectiveLeverage(-100, 1_148_538.02)).toBeNull();
    expect(computeSymbolEffectiveLeverage(1_765_000, 0)).toBeNull();
    expect(computeSymbolEffectiveLeverage(Number.NaN, 1_000)).toBeNull();

    const symLev = computeSymbolEffectiveLeverage(1_765_000, 1_148_538.02);
    expect(symLev).not.toBeNull();
    expect(symLev!).toBeCloseTo(1.5367, 3);

    const ethSpec = defaultSymbolTradeSpec('ETHUSDT');
    const res = calculateCopySizing(
      {
        user_capital_usdt: 2500.5,
        trader_margin_balance_usdt: 1_148_538.02,
        trader_position_notional_usdt: 1_765_000,
        trader_effective_leverage: 8.07,
        copy_ratio: 1,
        ref_price: 3530,
        stop_loss_pct: 3.5,
      },
      ethSpec,
    );
    expect(res.effective_ratio_leverage).toBeCloseTo(1.536, 2);
  });
});

describe('copySizerPrefs persistence (#133)', () => {
  beforeEach(() => {
    window.localStorage?.removeItem(COPY_SIZER_STORAGE_KEY);
  });

  it('returns defaults when storage is empty or corrupted and preserves valid fields', () => {
    expect(loadCopySizerPrefs()).toEqual(DEFAULT_COPY_SIZER_PREFS);

    window.localStorage.setItem(COPY_SIZER_STORAGE_KEY, '{bad-json');
    expect(loadCopySizerPrefs()).toEqual(DEFAULT_COPY_SIZER_PREFS);

    window.localStorage.setItem(
      COPY_SIZER_STORAGE_KEY,
      JSON.stringify({ capitalInput: '-5', copyRatio: 99, stopLossPctInput: '0' }),
    );
    expect(loadCopySizerPrefs()).toEqual({
      capitalInput: DEFAULT_COPY_SIZER_PREFS.capitalInput,
      copyRatio: DEFAULT_COPY_SIZER_PREFS.copyRatio,
      stopLossPctInput: '0',
    });
  });

  it('saves valid copy-sizer settings and ignores empty draft clears without wiping prior saved values', () => {
    saveCopySizerPrefs({
      capitalInput: '2500.5',
      copyRatio: 1,
      stopLossPctInput: '3.5',
    });
    expect(loadCopySizerPrefs()).toEqual({
      capitalInput: '2500.5',
      copyRatio: 1,
      stopLossPctInput: '3.5',
    });

    // Clearing input mid-edit must not overwrite the previously persisted valid value
    saveCopySizerPrefs({
      capitalInput: '',
      copyRatio: 0.75,
      stopLossPctInput: '',
    });
    expect(loadCopySizerPrefs()).toEqual({
      capitalInput: '2500.5',
      copyRatio: 0.75,
      stopLossPctInput: '3.5',
    });
  });

  it('clamps/rejects extreme 1e308 capital, flat 0x benchmark trader, and intermediate overflow (#264, #290)', () => {
    const btc = defaultSymbolTradeSpec('BTCUSDT');

    // 1) Extreme 1e308 capital must return bounded zero-risk result + warning (never Infinity)
    const extreme = calculateCopySizing(
      {
        user_capital_usdt: 1e308,
        trader_margin_balance_usdt: 100_000,
        trader_position_notional_usdt: 200_000,
        trader_effective_leverage: 2,
        copy_ratio: 0.5,
        ref_price: 95_000,
        stop_loss_pct: 1e308,
      },
      btc,
    );
    expect(extreme.suggested_qty).toBe(0);
    expect(Number.isFinite(extreme.stop_loss_risk_usdt)).toBe(true);
    expect(Number.isFinite(extreme.stop_loss_capital_pct)).toBe(true);
    expect(extreme.warning).toContain('超出合理上限');

    // 2) Benchmark trader is flat (0.00x effective leverage & margin > 0): must NOT fall back to 1.0x
    const flatTrader = calculateCopySizing(
      {
        user_capital_usdt: 10_000,
        trader_margin_balance_usdt: 50_000,
        trader_position_notional_usdt: null,
        trader_effective_leverage: 0,
        copy_ratio: 0.5,
        ref_price: 95_000,
        stop_loss_pct: 2,
      },
      btc,
    );
    expect(flatTrader.suggested_qty).toBe(0);
    expect(flatTrader.below_min_notional).toBe(false);
    expect(flatTrader.warning).toContain('空仓');

    // 3) Extreme leverage/notional causing Infinity rawQty must warn about overflow instead of min_notional
    const overflow = calculateCopySizing(
      {
        user_capital_usdt: 10_000,
        trader_margin_balance_usdt: 2,
        trader_position_notional_usdt: 1e308,
        trader_effective_leverage: 2,
        copy_ratio: 1,
        ref_price: 0.0001,
        stop_loss_pct: 2,
      },
      btc,
    );
    expect(overflow.suggested_qty).toBe(0);
    expect(overflow.below_min_notional).toBe(false);
    expect(overflow.warning).toContain('超出计算上限');

    // 4) localStorage prefs rejects 1e308 capital
    window.localStorage.setItem(
      COPY_SIZER_STORAGE_KEY,
      JSON.stringify({ capitalInput: '1e308', copyRatio: 0.5, stopLossPctInput: '150' }),
    );
    expect(loadCopySizerPrefs()).toEqual(DEFAULT_COPY_SIZER_PREFS);
  });

  it('evaluates entry-price diff directionally for Long vs Short positions (#320)', () => {
    expect(evaluateEntryPriceDiff(0, 84.78, 'Long')).toBeNull();
    expect(evaluateEntryPriceDiff(81.66, 0, 'Short')).toBeNull();
    expect(evaluateEntryPriceDiff(Number.NaN, 84.78, 'Long')).toBeNull();

    // Long below entry -> favorable
    const longFav = evaluateEntryPriceDiff(81.66, 84.78, 'Long');
    expect(longFav?.verdict).toBe('favorable');
    expect(longFav?.label).toBe('优于均价');
    expect(longFav?.raw_diff_pct).toBeCloseTo(-3.6801, 3);

    // Long above entry -> chase
    const longChase = evaluateEntryPriceDiff(88.0, 84.78, 'Long');
    expect(longChase?.verdict).toBe('chase');
    expect(longChase?.label).toBe('追多');

    // Short above entry -> favorable
    const shortFav = evaluateEntryPriceDiff(1120.0, 1090.41, 'Short');
    expect(shortFav?.verdict).toBe('favorable');
    expect(shortFav?.label).toBe('优于均价');

    // Short below entry -> chase
    const shortChase = evaluateEntryPriceDiff(756.16, 1090.41, 'Short');
    expect(shortChase?.verdict).toBe('chase');
    expect(shortChase?.label).toBe('追空');
    expect(shortChase?.raw_diff_pct).toBeCloseTo(-30.6536, 3);

    // Tiny diff rounding to 0.00% -> flat
    const flat = evaluateEntryPriceDiff(100.004, 100, 'Long');
    expect(flat).toEqual({ raw_diff_pct: 0, verdict: 'flat', label: '持平均价' });
  });

  it('quantizes large ratios, non-power-of-10 steps, and exact liquidation prices consistently with Rust (#288)', () => {
    expect(quantizeToStep(100_000_000, 0.001, 3)).toBe(100_000_000);
    expect(quantizeToStep(1_000_000_000, 0.001, 3)).toBe(1_000_000_000);
    expect(quantizeToStep(99_999_999.9999, 0.001, 3)).toBe(99_999_999.999);
    expect(quantizeToStep(49_999_999_999.6, 1, 0)).toBe(49_999_999_999);
    expect(quantizeToStep(2999.999, 0.001, 3)).toBe(2999.999);
    expect(quantizeToStep(0.15, 0.05, 1)).toBe(0.15);
    expect(quantizeToStep(0.5, 1e-5, 0)).toBe(0.5);

    const long1x = estimatePositionLiquidationPrice(
      {
        symbol: 'BTCUSDT',
        side: 'Long',
        qty: 1,
        entry_price: 90_000,
        mark_price: 90_000,
        unrealized_pnl: 0,
        roe_pct: 0,
        leverage: 1,
        leverage_inferred: false,
        is_hidden_penetrated: false,
      },
      1,
    );
    expect(long1x).toBe(0);

    const short10x = estimatePositionLiquidationPrice(
      {
        symbol: 'ETHUSDT',
        side: 'Short',
        qty: 10,
        entry_price: 3_500,
        mark_price: 3_500,
        unrealized_pnl: 0,
        roe_pct: 0,
        leverage: 10,
        leverage_inferred: false,
        is_hidden_penetrated: false,
      },
      10,
    );
    expect(short10x!).toBeCloseTo((3_500 * 1.1) / 1.004, 4);

    const long200x = estimatePositionLiquidationPrice(
      {
        symbol: 'BTCUSDT',
        side: 'Long',
        qty: 1,
        entry_price: 100_000,
        mark_price: 100_000,
        unrealized_pnl: 0,
        roe_pct: 0,
        leverage: null,
        leverage_inferred: false,
        is_hidden_penetrated: false,
      },
      200,
    );
    expect(long200x!).toBeCloseTo((100_000 * (1 - 1 / 200)) / (1 - 0.004), 4);
  });

  it('computes COIN-M *USD_PERP inverse contract sizing by fixed USD face value (#356)', () => {
    const btcCoinMSpec = defaultSymbolTradeSpec('BTCUSD_PERP');
    const btcRes = calculateCopySizing(
      {
        user_capital_usdt: 1_000,
        copy_ratio: 1,
        trader_effective_leverage: 2,
        trader_margin_balance_usdt: 0,
        trader_position_notional_usdt: null,
        ref_price: 100_000,
        stop_loss_pct: 10,
      },
      btcCoinMSpec,
    );
    expect(btcRes.suggested_qty).toBe(20);
    expect(btcRes.suggested_notional_usdt).toBeCloseTo(2_000, 6);
    expect(btcRes.below_min_notional).toBe(false);

    const ethCoinMSpec = defaultSymbolTradeSpec('ETHUSD_PERP');
    const ethRes = calculateCopySizing(
      {
        user_capital_usdt: 500,
        copy_ratio: 0.5,
        trader_effective_leverage: 4,
        trader_margin_balance_usdt: 0,
        trader_position_notional_usdt: null,
        ref_price: 2_500,
        stop_loss_pct: 5,
      },
      ethCoinMSpec,
    );
    expect(ethRes.suggested_qty).toBe(100);
    expect(ethRes.suggested_notional_usdt).toBeCloseTo(1_000, 6);
  });

  it('guards ultra-low <=0.01 USDT equity cliff and zero-margin flat benchmark trader (#430, #428)', () => {
    const btcSpec = defaultSymbolTradeSpec('BTCUSDT');

    // 1) Align with Rust dynamic_equity_usdt > 0.01: <= 0.01 USDT margin returns null, $0.80 micro account returns real 6.25x
    expect(computeSymbolEffectiveLeverage(1_000, 0.01)).toBeNull();
    expect(computeSymbolEffectiveLeverage(5.0, 0.80)).toBeCloseTo(6.25, 6);
    expect(computeSymbolEffectiveLeverage(1_000, 1.0)).toBeCloseTo(1_000, 6);

    // 2) Holding a symbol with 0.01 USDT margin must conservatively fall back to 1.0x instead of 100,000x
    const houseMoneyRes = calculateCopySizing(
      {
        user_capital_usdt: 1_000,
        trader_margin_balance_usdt: 0.01,
        trader_position_notional_usdt: 1_000,
        trader_effective_leverage: 1,
        copy_ratio: 0.5,
        ref_price: 100_000,
        stop_loss_pct: 5,
      },
      btcSpec,
    );
    expect(houseMoneyRes.effective_ratio_leverage).toBeCloseTo(0.5, 2);
    expect(houseMoneyRes.suggested_notional_usdt).toBeLessThanOrEqual(500);

    // 3) Selected benchmark trader with 0 margin & 0 positions must return flat-trader warning, not 1.0x
    const zeroMarginFlat = calculateCopySizing(
      {
        user_capital_usdt: 10_000,
        trader_margin_balance_usdt: 0,
        trader_position_notional_usdt: null,
        trader_effective_leverage: 0,
        copy_ratio: 1,
        ref_price: 100_000,
        stop_loss_pct: 2,
        has_selected_benchmark: true,
      } as Parameters<typeof calculateCopySizing>[0] & { has_selected_benchmark: boolean },
      btcSpec,
    );
    expect(zeroMarginFlat.suggested_qty).toBe(0);
    expect(zeroMarginFlat.warning).toContain('空仓');
  });

  it('aligns 1000SHIB, 1000BONK, BCH, LTC, ETC, LINK offline specs with live exchangeInfo (#428)', () => {
    const shib = defaultSymbolTradeSpec('1000SHIBUSDT');
    expect(shib.tick_size).toBe(0.000001);
    expect(shib.price_precision).toBe(6);

    const bonk = defaultSymbolTradeSpec('1000BONKUSDT');
    expect(bonk.tick_size).toBe(0.000001);
    expect(bonk.price_precision).toBe(6);

    for (const sym of ['BCHUSDT', 'LTCUSDT']) {
      const s = defaultSymbolTradeSpec(sym);
      expect(s.min_notional).toBe(20);
      expect(s.tick_size).toBe(0.01);
      expect(s.price_precision).toBe(2);
      expect(s.step_size).toBe(0.001);
      expect(s.quantity_precision).toBe(3);
    }

    for (const sym of ['ETCUSDT', 'LINKUSDT']) {
      const s = defaultSymbolTradeSpec(sym);
      expect(s.min_notional).toBe(20);
      expect(s.tick_size).toBe(0.001);
      expect(s.price_precision).toBe(3);
      expect(s.step_size).toBe(0.01);
      expect(s.quantity_precision).toBe(2);
    }
  });

  it('prevents >=250x liquidation inversion, prioritizes cross effectiveLeverage, and caps ultra-high sizing leverage (#427)', () => {
    const long500 = estimatePositionLiquidationPrice(
      {
        symbol: 'BTCUSDT',
        side: 'Long',
        qty: 1,
        entry_price: 100,
        mark_price: 100,
        unrealized_pnl: 0,
        roe_pct: 0,
        leverage: null,
        leverage_inferred: false,
        is_hidden_penetrated: false,
      },
      500,
    );
    expect(long500).toBeLessThanOrEqual(100);

    const short500 = estimatePositionLiquidationPrice(
      {
        symbol: 'BTCUSDT',
        side: 'Short',
        qty: 1,
        entry_price: 100,
        mark_price: 100,
        unrealized_pnl: 0,
        roe_pct: 0,
        leverage: null,
        leverage_inferred: false,
        is_hidden_penetrated: false,
      },
      500,
    );
    expect(short500).toBeGreaterThanOrEqual(100);

    const crossLiq = estimatePositionLiquidationPrice(
      {
        symbol: 'BTCUSDT',
        side: 'Long',
        qty: 1,
        entry_price: 93_800,
        mark_price: 96_000,
        unrealized_pnl: 2_200,
        roe_pct: 50,
        leverage: 50,
        leverage_inferred: true,
        is_hidden_penetrated: true,
      },
      2.0,
    );
    expect(crossLiq!).toBeCloseTo((96_000 * (1 - 1 / 2)) / (1 - 0.004), 2);

    const btc = defaultSymbolTradeSpec('BTCUSDT');
    const exploded = calculateCopySizing(
      {
        user_capital_usdt: 10_000,
        trader_margin_balance_usdt: 0.02,
        trader_position_notional_usdt: 50_000,
        trader_effective_leverage: 2,
        copy_ratio: 0.5,
        ref_price: 100,
        stop_loss_pct: 2,
      },
      btc,
    );
    expect(exploded.suggested_qty).toBe(0);
    expect(exploded.warning).toContain('上限');
  });

  it('protects higher-version localStorage copy sizer schema from downgrade overwrite (#463)', () => {
    const futureRaw = JSON.stringify({
      version: 99,
      prefs: { capitalInput: '50000', copyRatio: 0.8, stopLossPctInput: '3.0' },
      futureField: 'keep-intact',
    });
    window.localStorage.setItem(COPY_SIZER_STORAGE_KEY, futureRaw);

    const parsed = parseCopySizerStorageRaw(futureRaw);
    expect(parsed.futureVersion).toBe(true);
    expect(saveCopySizerPrefs({ capitalInput: '1000' })).toEqual({
      ok: false,
      futureVersionBlocked: true,
    });
    expect(window.localStorage.getItem(COPY_SIZER_STORAGE_KEY)).toBe(futureRaw);
  });

  it('(#554) anchors cross-margin effectiveLeverage liquidation on mark_price without entry_price clamping', () => {
    const longAbove = estimatePositionLiquidationPrice(
      {
        symbol: 'BTCUSDT',
        side: 'Long',
        qty: 1,
        entry_price: 93_800,
        mark_price: 150_000,
        unrealized_pnl: 56_200,
        roe_pct: 300,
        leverage: 50,
        leverage_inferred: true,
        is_hidden_penetrated: false,
      },
      10,
    );
    expect(longAbove!).toBeCloseTo((150_000 * 0.9) / 0.996, 2);
    expect(longAbove!).toBeGreaterThan(93_800);

    const shortBelow = estimatePositionLiquidationPrice(
      {
        symbol: 'BTCUSDT',
        side: 'Short',
        qty: 1,
        entry_price: 100_000,
        mark_price: 50_000,
        unrealized_pnl: 50_000,
        roe_pct: 500,
        leverage: 20,
        leverage_inferred: true,
        is_hidden_penetrated: false,
      },
      10,
    );
    expect(shortBelow!).toBeCloseTo((50_000 * 1.1) / 1.004, 2);
    expect(shortBelow!).toBeLessThan(100_000);
  });

  it('(#544) rejects comma-decimal and non-decimal literals in sanitizeCopySizerPrefs while preserving US thousands', () => {
    const fallback = { capitalInput: '10000', copyRatio: 0.5, stopLossPctInput: '2.0' };
    expect(sanitizeCopySizerPrefs({ capitalInput: '100,5' }, fallback).capitalInput).toBe('10000');
    expect(sanitizeCopySizerPrefs({ capitalInput: '0x10' }, fallback).capitalInput).toBe('10000');
    expect(sanitizeCopySizerPrefs({ capitalInput: '1e3' }, fallback).capitalInput).toBe('10000');
    expect(sanitizeCopySizerPrefs({ capitalInput: '15,000' }, fallback).capitalInput).toBe('15,000');
    expect(sanitizeCopySizerPrefs({ stopLossPctInput: '0x10' }, fallback).stopLossPctInput).toBe('2.0');
    expect(sanitizeCopySizerPrefs({ stopLossPctInput: '10,5' }, fallback).stopLossPctInput).toBe('2.0');
  });

  it('(#557) returns zero size and explicit warning when symbol is fully hedged (netSide Flat)', () => {
    const btc = defaultSymbolTradeSpec('BTCUSDT');
    const hedged = calculateCopySizing(
      {
        user_capital_usdt: 10_000,
        trader_margin_balance_usdt: 10_000,
        trader_position_notional_usdt: 0,
        trader_effective_leverage: 20,
        copy_ratio: 0.5,
        ref_price: 100_000,
        stop_loss_pct: 2,
        has_selected_benchmark: true,
        is_symbol_fully_hedged: true,
      },
      btc,
    );
    expect(hedged.suggested_qty).toBe(0);
    expect(hedged.suggested_notional_usdt).toBe(0);
    expect(hedged.effective_ratio_leverage).toBe(0);
    expect(hedged.warning).toContain('完全对冲');
  });

  it('(#555) rejects explicit zero/non-finite position notional, Infinity stop_loss_pct, NaN specs, COIN-M USD warning, and <1e-10 steps', () => {
    const btc = defaultSymbolTradeSpec('BTCUSDT');

    // 1) Explicit 0 / NaN / -10 position notional must not fall back to account-level leverage
    for (const badPos of [0, Number.NaN, -10]) {
      const res = calculateCopySizing(
        {
          user_capital_usdt: 10_000,
          trader_margin_balance_usdt: 100_000,
          trader_position_notional_usdt: badPos,
          trader_effective_leverage: 10,
          copy_ratio: 1,
          ref_price: 100_000,
          stop_loss_pct: 2,
        },
        btc,
      );
      expect(res.suggested_qty).toBe(0);
      expect(res.warning).toBeTruthy();
    }

    // 2) stop_loss_pct = Infinity / NaN / negative must be rejected, never silently zeroed
    for (const badSl of [Number.POSITIVE_INFINITY, Number.NaN, -5]) {
      const res = calculateCopySizing(
        {
          user_capital_usdt: 10_000,
          trader_margin_balance_usdt: 100_000,
          trader_position_notional_usdt: 200_000,
          trader_effective_leverage: 2,
          copy_ratio: 0.5,
          ref_price: 100_000,
          stop_loss_pct: badSl,
        },
        btc,
      );
      expect(res.suggested_qty).toBe(0);
      expect(res.warning).toBeTruthy();
    }

    // 3) NaN min_qty / min_notional must not bypass min order validation
    for (const badSpec of [
      { ...btc, min_qty: Number.NaN },
      { ...btc, min_notional: Number.NaN },
    ]) {
      const res = calculateCopySizing(
        {
          user_capital_usdt: 10_000,
          trader_margin_balance_usdt: 100_000,
          trader_position_notional_usdt: 200_000,
          trader_effective_leverage: 2,
          copy_ratio: 0.5,
          ref_price: 100_000,
          stop_loss_pct: 2,
        },
        badSpec,
      );
      expect(res.suggested_qty).toBe(0);
      expect(res.warning).toBeTruthy();
    }

    // 4) Invalid capital returns below_min_notional: false
    const invalidCap = calculateCopySizing(
      {
        user_capital_usdt: 0,
        trader_margin_balance_usdt: 100_000,
        trader_position_notional_usdt: 200_000,
        trader_effective_leverage: 2,
        copy_ratio: 1,
        ref_price: 100_000,
        stop_loss_pct: 2,
      },
      btc,
    );
    expect(invalidCap.below_min_notional).toBe(false);

    // 5) COIN-M below_min_notional warning uses USD instead of USDT
    const btcCoinM = defaultSymbolTradeSpec('BTCUSD_PERP');
    const tinyCoinM = calculateCopySizing(
      {
        user_capital_usdt: 50,
        trader_margin_balance_usdt: 0,
        trader_position_notional_usdt: null,
        trader_effective_leverage: 1,
        copy_ratio: 1,
        ref_price: 100_000,
        stop_loss_pct: 2,
      },
      btcCoinM,
    );
    expect(tinyCoinM.below_min_notional).toBe(true);
    expect(tinyCoinM.warning).toContain('100 USD');
    expect(tinyCoinM.warning).not.toContain('USDT');

    // 6) Tiny step_size < 1e-10 must not truncate to 0
    expect(quantizeToStep(3.5e-11, 1e-11, 0)).toBeCloseTo(3e-11, 20);
    expect(quantizeToStep(2.5e-13, 1e-13, 0)).toBeCloseTo(2e-13, 22);

    // 7) Huge value / step (> Number.MAX_SAFE_INTEGER) must not overshoot or lose integer precision (#637)
    const hugePepeQty = 247837837837837;
    expect(quantizeToStep(hugePepeQty, 0.001, 3)).toBe(hugePepeQty);
    expect(quantizeToStep(247837837837837.55, 0.001, 3)).toBe(247837837837837.55);
    const ultraQty = 1e17;
    const ultraQuantized = quantizeToStep(ultraQty, 0.001, 3);
    expect(ultraQuantized).toBeGreaterThan(0);
    expect(ultraQuantized).toBeLessThanOrEqual(ultraQty);
    const highRatioQty = 12345678901234.567;
    const highRatioQuantized = quantizeToStep(highRatioQty, 0.0001, 4);
    expect(highRatioQuantized).toBeLessThanOrEqual(highRatioQty);
    expect(highRatioQuantized).toBeCloseTo(12345678901234.566, 2);
    // Sub-unit value with ultra-tiny step (< 1e-16) must not infinitely recurse
    const tinyStepSubUnit = quantizeToStep(0.5, 1e-17, 17);
    expect(tinyStepSubUnit).toBeGreaterThan(0);
    expect(tinyStepSubUnit).toBeLessThanOrEqual(0.5);
  });
});
