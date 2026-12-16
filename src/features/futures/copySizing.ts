import type {
  CopySizingInput,
  CopySizingResult,
  SymbolTradeSpec,
  TraderPosition,
} from '../../bridge/types';
import { parseStrictDecimal } from '../../utils/priceFormat';
import { getProfileScopedStorageKey } from '../../utils/storageNamespace';

const KNOWN_SYMBOL_SPEC_SYMBOLS = new Set([
  'BTCUSDT',
  'BTCUSDC',
  'ETHUSDT',
  'ETHUSDC',
  'BCHUSDT',
  'LTCUSDT',
  'ETCUSDT',
  'LINKUSDT',
  'SOLUSDT',
  'BNBUSDT',
  'CLUSDT',
  'MUUSDT',
  'SNDKUSDT',
  'DOGEUSDT',
  'XRPUSDT',
  'SUIUSDT',
  '1000PEPEUSDT',
  '1000SHIBUSDT',
  '1000BONKUSDT',
  '1000FLOKIUSDT',
  '1000LUNCUSDT',
  'NEIROUSDT',
  'PEPEUSDT',
  'BONKUSDT',
  'SHIBUSDT',
  'WIFUSDT',
]);

/** Return true if `symbol` has an explicit built-in Binance Futures spec table entry. */
export function isKnownSymbolTradeSpec(symbol: string): boolean {
  return KNOWN_SYMBOL_SPEC_SYMBOLS.has(symbol.trim().toUpperCase());
}

export function coinMContractSizeUsd(symbol: string): number | null {
  const upper = symbol.trim().toUpperCase();
  const sep = upper.indexOf('_');
  if (sep <= 0) return null;
  const pair = upper.slice(0, sep);
  const suffix = upper.slice(sep + 1);
  const validSuffix = suffix === 'PERP' || /^\d{6}$/.test(suffix);
  if (!validSuffix) return null;
  if (
    !pair.endsWith('USD') ||
    pair.length <= 3 ||
    pair === 'BUSD' ||
    pair === 'TUSD' ||
    pair === 'FDUSD' ||
    pair === 'USDT' ||
    pair === 'USDC' ||
    pair === 'USDS'
  ) {
    return null;
  }
  return pair === 'BTCUSD' ? 100 : 10;
}

export function computeFuturesNotionalUsdt(symbol: string, price: number, qty: number): number {
  const face = coinMContractSizeUsd(symbol);
  return face !== null ? qty * face : price * qty;
}

export function defaultSymbolTradeSpec(symbol: string): SymbolTradeSpec {
  const sym = symbol.trim().toUpperCase();
  const coinMFace = coinMContractSizeUsd(sym);
  if (coinMFace !== null) {
    const pair = sym.split('_')[0] ?? sym;
    const coinBase = pair.replace(/USD$/, '') || pair;
    return {
      symbol: sym,
      base_asset: coinBase,
      quote_asset: 'USD',
      tick_size: coinBase === 'BTC' ? 0.1 : 0.01,
      step_size: 1,
      min_qty: 1,
      min_notional: coinMFace,
      price_precision: coinBase === 'BTC' ? 1 : 2,
      quantity_precision: 0,
    };
  }
  const quoteAsset = sym.endsWith('USDC') ? 'USDC' : 'USDT';
  const baseAsset = sym.replace(/(USDT|USDC)$/, '') || sym;
  if (sym === 'BTCUSDT' || sym === 'BTCUSDC') {
    return {
      symbol: sym,
      base_asset: baseAsset,
      quote_asset: quoteAsset,
      tick_size: 0.1,
      step_size: 0.001,
      min_qty: 0.001,
      min_notional: 50,
      price_precision: 1,
      quantity_precision: 3,
    };
  }
  if (sym === 'ETHUSDT' || sym === 'ETHUSDC' || sym === 'BCHUSDT' || sym === 'LTCUSDT') {
    return {
      symbol: sym,
      base_asset: baseAsset,
      quote_asset: quoteAsset,
      tick_size: 0.01,
      step_size: 0.001,
      min_qty: 0.001,
      min_notional: 20,
      price_precision: 2,
      quantity_precision: 3,
    };
  }
  if (sym === 'ETCUSDT' || sym === 'LINKUSDT') {
    return {
      symbol: sym,
      base_asset: baseAsset,
      quote_asset: quoteAsset,
      tick_size: 0.001,
      step_size: 0.01,
      min_qty: 0.01,
      min_notional: 20,
      price_precision: 3,
      quantity_precision: 2,
    };
  }
  if (
    sym === 'SOLUSDT' ||
    sym === 'BNBUSDT' ||
    sym === 'CLUSDT' ||
    sym === 'MUUSDT' ||
    sym === 'SNDKUSDT'
  ) {
    return {
      symbol: sym,
      base_asset: baseAsset,
      quote_asset: quoteAsset,
      tick_size: 0.01,
      step_size: 0.01,
      min_qty: 0.01,
      min_notional: 5,
      price_precision: 2,
      quantity_precision: 2,
    };
  }
  if (sym === 'DOGEUSDT' || sym === '1000FLOKIUSDT' || sym === '1000LUNCUSDT') {
    return {
      symbol: sym,
      base_asset: baseAsset,
      quote_asset: quoteAsset,
      tick_size: 0.00001,
      step_size: 1,
      min_qty: 1,
      min_notional: 5,
      price_precision: 5,
      quantity_precision: 0,
    };
  }
  if (sym === 'XRPUSDT' || sym === 'SUIUSDT' || sym === 'WIFUSDT') {
    return {
      symbol: sym,
      base_asset: baseAsset,
      quote_asset: quoteAsset,
      tick_size: 0.0001,
      step_size: 0.1,
      min_qty: 0.1,
      min_notional: 5,
      price_precision: 4,
      quantity_precision: 1,
    };
  }
  if (sym === '1000SHIBUSDT' || sym === '1000BONKUSDT') {
    return {
      symbol: sym,
      base_asset: baseAsset,
      quote_asset: quoteAsset,
      tick_size: 0.000001,
      step_size: 1,
      min_qty: 1,
      min_notional: 5,
      price_precision: 6,
      quantity_precision: 0,
    };
  }
  if (sym === '1000PEPEUSDT' || sym === 'NEIROUSDT') {
    return {
      symbol: sym,
      base_asset: baseAsset,
      quote_asset: quoteAsset,
      tick_size: 0.0000001,
      step_size: 1,
      min_qty: 1,
      min_notional: 5,
      price_precision: 7,
      quantity_precision: 0,
    };
  }
  if (sym === 'PEPEUSDT' || sym === 'BONKUSDT' || sym === 'SHIBUSDT') {
    return {
      symbol: sym,
      base_asset: baseAsset,
      quote_asset: quoteAsset,
      tick_size: 0.00000001,
      step_size: 1,
      min_qty: 1,
      min_notional: 5,
      price_precision: 8,
      quantity_precision: 0,
    };
  }
  return {
    symbol: sym,
    base_asset: baseAsset,
    quote_asset: quoteAsset,
    tick_size: 0.001,
    step_size: 0.1,
    min_qty: 0.1,
    min_notional: 5,
    price_precision: 3,
    quantity_precision: 1,
  };
}

export const MAX_COPY_CAPITAL_USDT = 1_000_000_000;
export const MAX_COPY_RATIO = 100;
export const MAX_STOP_LOSS_PCT = 100;
export const MAX_COPY_TARGET_LEVERAGE = 200;
export const MAX_STEP_PRECISION = 24;

export function decimalsFromStep(step: number): number {
  if (!Number.isFinite(step) || step <= 0) return 0;
  if (step < 1e-12) {
    const expStr = step.toExponential(6);
    const parts = expStr.split('e');
    if (parts.length === 2) {
      const exp = Number.parseInt(parts[1], 10);
      if (Number.isFinite(exp)) {
        const dotIdx = parts[0].indexOf('.');
        const fracLen =
          dotIdx === -1 ? 0 : parts[0].slice(dotIdx + 1).replace(/0+$/, '').length;
        return Math.max(0, fracLen - exp);
      }
    }
  }
  const s = step.toFixed(12);
  const dotIdx = s.indexOf('.');
  if (dotIdx === -1) return 0;
  return s.slice(dotIdx + 1).replace(/0+$/, '').length;
}

export function quantizeToStep(value: number, step: number, precision: number): number {
  if (!Number.isFinite(value) || value <= 0) return 0;
  const effPrec = Math.min(
    MAX_STEP_PRECISION,
    Math.max(0, Math.floor(Number.isFinite(precision) ? precision : 0), decimalsFromStep(step)),
  );
  const factor = 10 ** effPrec;
  if (!Number.isFinite(step) || step <= 0) {
    const scaled = value * factor;
    return Number.isFinite(scaled) ? Math.floor(scaled) / factor : Math.floor(value);
  }
  const ratio = value / step;
  if (!Number.isFinite(ratio)) return 0;
  if (ratio > Number.MAX_SAFE_INTEGER) {
    // Avoid integer-step precision loss when value / step exceeds 2^53.
    if (step <= 1 && value >= 1 && value <= Number.MAX_SAFE_INTEGER) {
      const inv = 1 / step;
      if (Math.abs(inv - Math.round(inv)) < 1e-9) {
        const intPart = Math.floor(value);
        const fracPart = value - intPart;
        if (fracPart <= 0) return intPart;
        if (fracPart < value) {
          return intPart + quantizeToStep(fracPart, step, effPrec);
        }
      }
    }
    let res = Math.floor(ratio) * step;
    if (!Number.isFinite(res)) return 0;
    if (res > value) {
      res = value - Math.max(step, Math.abs(value) * Number.EPSILON * 2);
      if (res < 0) res = 0;
    }
    return res;
  }
  const tol = Math.min(0.25, Math.max(1e-12, ratio * 1e-13));
  let steps = Math.floor(ratio + tol);
  const roundSteps = (s: number): number => {
    const q = s * step;
    if (!Number.isFinite(q)) return 0;
    const scaled = q * factor;
    return Number.isFinite(scaled) && Math.abs(scaled) <= Number.MAX_SAFE_INTEGER
      ? Math.round(scaled) / factor
      : q;
  };
  let res = roundSteps(steps);
  if (res > value && steps > 0) {
    steps -= 1;
    res = roundSteps(steps);
  }
  return res;
}

export interface FrontendCopySizingInput extends CopySizingInput {
  /** Distinguishes a selected 0-margin flat benchmark trader from having no benchmark selected. */
  has_selected_benchmark?: boolean;
  /** True when the benchmark trader holds equal Long+Short hedge legs on this symbol (net exposure = 0). */
  is_symbol_fully_hedged?: boolean;
}

export interface BenchmarkSymbolPositionSummary {
  legs: TraderPosition[];
  primaryPos: TraderPosition | undefined;
  isHedge: boolean;
  grossNotionalUsdt: number | null;
  netNotionalUsdt: number | null;
  netSide: 'Long' | 'Short' | 'Flat' | null;
}

/**
 * Aggregates one or more positions (including Hedge-mode Long+Short legs) for
 * a single symbol into gross/net notional exposure and dominant leg metadata.
 */
export function summarizeBenchmarkSymbolPositions(
  positions: readonly TraderPosition[] | undefined,
  symbol: string,
  refPrice: number,
): BenchmarkSymbolPositionSummary {
  const symUpper = symbol.trim().toUpperCase();
  const legs = (positions ?? []).filter((p) => p.symbol.trim().toUpperCase() === symUpper);
  if (legs.length === 0) {
    return {
      legs: [],
      primaryPos: undefined,
      isHedge: false,
      grossNotionalUsdt: null,
      netNotionalUsdt: null,
      netSide: null,
    };
  }
  const hasRef = Number.isFinite(refPrice) && refPrice > 0;
  let primaryPos = legs[0];
  let bestNotional = -1;
  let grossNotional = 0;
  let signedQty = 0;
  for (const leg of legs) {
    const absQty = Number.isFinite(leg.qty) ? Math.abs(leg.qty) : 0;
    const legPrice = hasRef ? refPrice : Number.isFinite(leg.mark_price) && leg.mark_price > 0 ? leg.mark_price : 0;
    const legNotional = legPrice > 0 ? computeFuturesNotionalUsdt(symUpper, legPrice, absQty) : absQty;
    if (legNotional > bestNotional) {
      bestNotional = legNotional;
      primaryPos = leg;
    }
    if (hasRef) {
      grossNotional += computeFuturesNotionalUsdt(symUpper, refPrice, absQty);
    }
    signedQty += leg.side === 'Long' ? absQty : -absQty;
  }
  const isHedge =
    legs.length > 1 &&
    legs.some((l) => l.side === 'Long') &&
    legs.some((l) => l.side === 'Short');
  const netSide: 'Long' | 'Short' | 'Flat' =
    Math.abs(signedQty) <= 1e-12 ? 'Flat' : signedQty > 0 ? 'Long' : 'Short';
  return {
    legs,
    primaryPos,
    isHedge: isHedge || legs.length > 1,
    grossNotionalUsdt: hasRef && grossNotional > 0 ? grossNotional : null,
    netNotionalUsdt: hasRef ? computeFuturesNotionalUsdt(symUpper, refPrice, Math.abs(signedQty)) : null,
    netSide,
  };
}

/**
 * Computes the benchmark trader's effective leverage for a single symbol
 * (`position_notional / margin_balance`), returning `null` when position notional
 * is unavailable/non-positive or margin balance is `<= 0.01` USDT (aligning with
 * Rust `compute_three_tier_leverage` house-money `∞` protection).
 */
export function computeSymbolEffectiveLeverage(
  positionNotionalUsdt: number | null,
  marginBalanceUsdt: number,
): number | null {
  if (
    positionNotionalUsdt === null ||
    !Number.isFinite(positionNotionalUsdt) ||
    positionNotionalUsdt <= 0 ||
    !Number.isFinite(marginBalanceUsdt) ||
    marginBalanceUsdt <= 0.01
  ) {
    return null;
  }
  return positionNotionalUsdt / marginBalanceUsdt;
}

export function calculateCopySizing(
  input: FrontendCopySizingInput,
  spec: SymbolTradeSpec,
): CopySizingResult {
  const invalidResult = (warning: string): CopySizingResult => ({
    suggested_qty: 0,
    suggested_notional_usdt: 0,
    stop_loss_risk_usdt: 0,
    stop_loss_capital_pct: 0,
    effective_ratio_leverage: 0,
    below_min_notional: false,
    warning,
  });

  const minQty = spec.min_qty === undefined ? 0 : spec.min_qty;
  const minNotional = spec.min_notional === undefined ? 0 : spec.min_notional;
  if (
    !Number.isFinite(minQty) ||
    minQty < 0 ||
    !Number.isFinite(minNotional) ||
    minNotional < 0
  ) {
    return invalidResult('合约最小下单规格无效（非有限或负值），请刷新交易规则后重试');
  }

  if (
    !Number.isFinite(input.user_capital_usdt) ||
    input.user_capital_usdt <= 0 ||
    !Number.isFinite(input.ref_price) ||
    input.ref_price <= 0 ||
    !Number.isFinite(input.copy_ratio) ||
    input.copy_ratio <= 0
  ) {
    return invalidResult('请输入大于 0 的参考本金与有效行情价格');
  }
  if (input.user_capital_usdt > MAX_COPY_CAPITAL_USDT || input.copy_ratio > MAX_COPY_RATIO) {
    return invalidResult('参考本金或跟单比例超出合理上限，请调小后再试');
  }
  if (!Number.isFinite(input.stop_loss_pct) || input.stop_loss_pct < 0) {
    return invalidResult('止损幅度假设无效，请输入 0% 至 100% 之间的有限数值');
  }
  if (input.is_symbol_fully_hedged) {
    return invalidResult(
      '带单员该币种多空等量完全对冲（净敞口为 0），当前无明确单向敞口，暂不建议单向跟单开仓',
    );
  }

  const hasValidTraderMargin =
    Number.isFinite(input.trader_margin_balance_usdt) && input.trader_margin_balance_usdt > 0;
  const hasUltraLowEquityMargin = hasValidTraderMargin && input.trader_margin_balance_usdt <= 0.01;
  let targetLeverage: number;
  if (input.trader_position_notional_usdt !== null && input.trader_position_notional_usdt !== undefined) {
    if (
      !Number.isFinite(input.trader_position_notional_usdt) ||
      input.trader_position_notional_usdt < 0
    ) {
      return invalidResult('对标带单员本币持仓名义价值无效，请刷新带单员快照后重试');
    }
    if (input.trader_position_notional_usdt === 0) {
      return invalidResult('对标带单员当前该合约空仓（名义敞口 0.00），暂不建议跟随开仓');
    }
    if (!hasValidTraderMargin) {
      return invalidResult('对标带单员保证金余额无效，无法计算本币等效杠杆');
    }
    const symbolEffLev = computeSymbolEffectiveLeverage(
      input.trader_position_notional_usdt,
      input.trader_margin_balance_usdt,
    );
    // House-money / ultra-low equity (0 < margin <= 0.01): align with Rust `∞` conservative 1.00x cap.
    targetLeverage = symbolEffLev ?? (hasUltraLowEquityMargin ? 1 : input.trader_effective_leverage);
  } else if (
    !Number.isFinite(input.trader_effective_leverage) ||
    input.trader_effective_leverage < 0
  ) {
    return invalidResult('对标带单员有效杠杆无效，请刷新带单员快照后重试');
  } else if (input.trader_effective_leverage > 0) {
    targetLeverage = input.trader_effective_leverage;
  } else if (hasValidTraderMargin || input.has_selected_benchmark) {
    return invalidResult('对标带单员当前空仓（有效杠杆 0.00x），暂不建议跟随开仓');
  } else {
    targetLeverage = 1;
  }

  if (
    !Number.isFinite(targetLeverage) ||
    targetLeverage <= 0 ||
    targetLeverage > MAX_COPY_TARGET_LEVERAGE
  ) {
    return invalidResult(
      '有效杠杆超出计算上限（>200x），对标带单员净值过低或接近强平，已拦截防算仓爆炸',
    );
  }

  const coinMFace = coinMContractSizeUsd(spec.symbol);
  const rawNotional = input.user_capital_usdt * input.copy_ratio * targetLeverage;
  const rawQty = coinMFace !== null ? rawNotional / coinMFace : rawNotional / input.ref_price;
  if (!Number.isFinite(rawNotional) || !Number.isFinite(rawQty)) {
    return invalidResult('有效杠杆或建议开仓数量超出计算上限，请检查对标带单员净值或输入参数');
  }

  const suggestedQty = quantizeToStep(rawQty, spec.step_size, spec.quantity_precision);
  const suggestedNotional = computeFuturesNotionalUsdt(spec.symbol, input.ref_price, suggestedQty);

  const slPct = Math.min(MAX_STOP_LOSS_PCT, input.stop_loss_pct);
  const stopLossRisk = suggestedNotional * (slPct / 100);
  const stopLossCapPct = (stopLossRisk / input.user_capital_usdt) * 100;
  const effectiveRatioLev = suggestedNotional / input.user_capital_usdt;

  if (
    !Number.isFinite(suggestedQty) ||
    !Number.isFinite(suggestedNotional) ||
    !Number.isFinite(stopLossRisk) ||
    !Number.isFinite(stopLossCapPct) ||
    !Number.isFinite(effectiveRatioLev)
  ) {
    return invalidResult('算仓结果超出有限数值范围，请调小本金或止损假设');
  }

  const belowMinNotional = suggestedQty < minQty || suggestedNotional < minNotional;
  const qtyUnit = coinMFace !== null ? '张' : (spec.base_asset ?? '').trim() || '合约';
  const notionalUnit = coinMFace !== null ? 'USD' : (spec.quote_asset ?? '').trim() || 'USDT';
  const warning = belowMinNotional
    ? `低于 ${spec.symbol} 最小下单要求 (最小数量 ${minQty} ${qtyUnit} / 最小名义价值 ${minNotional} ${notionalUnit})，请调高本金或跟单比例`
    : null;

  return {
    suggested_qty: suggestedQty,
    suggested_notional_usdt: suggestedNotional,
    stop_loss_risk_usdt: stopLossRisk,
    stop_loss_capital_pct: stopLossCapPct,
    effective_ratio_leverage: effectiveRatioLev,
    below_min_notional: belowMinNotional,
    warning,
  };
}

export function estimatePositionLiquidationPrice(
  pos: TraderPosition,
  effectiveLeverage: number | null,
): number | null {
  const hasEffLev =
    effectiveLeverage !== null &&
    Number.isFinite(effectiveLeverage) &&
    effectiveLeverage > 0;
  let lev: number | null = null;
  let basePrice = 0;
  let clampToEntry = false;

  if (hasEffLev) {
    if (Number.isFinite(pos.mark_price) && pos.mark_price > 0) {
      basePrice = pos.mark_price;
    } else if (Number.isFinite(pos.entry_price) && pos.entry_price > 0) {
      basePrice = pos.entry_price;
    } else {
      return null;
    }
    lev = effectiveLeverage;
    clampToEntry = false;
  } else {
    if (!Number.isFinite(pos.entry_price) || pos.entry_price <= 0) {
      return null;
    }
    if (
      pos.leverage === null ||
      !Number.isFinite(pos.leverage) ||
      pos.leverage <= 0
    ) {
      return null;
    }
    lev = pos.leverage;
    basePrice = pos.entry_price;
    clampToEntry = true;
  }

  const mmr = 0.004;
  if (1 / lev <= mmr) {
    return basePrice;
  }
  if (pos.side === 'Long') {
    const raw = Math.max(0, basePrice * ((1 - 1 / lev) / (1 - mmr)));
    return clampToEntry ? Math.min(pos.entry_price, raw) : raw;
  }
  const raw = basePrice * ((1 + 1 / lev) / (1 + mmr));
  const guarded = Number.isFinite(raw) ? Math.max(basePrice, raw) : basePrice;
  return clampToEntry ? Math.max(pos.entry_price, guarded) : guarded;
}

export interface EntryPriceDiffEvaluation {
  /** Signed percentage difference: `(refPrice - entryPrice) / entryPrice * 100`. */
  raw_diff_pct: number;
  /** Semantic judgment relative to trader's position side. */
  verdict: 'favorable' | 'chase' | 'flat';
  /** Short Chinese semantic tag (`优于均价`, `追多`, `追空`, or `持平均价`). */
  label: string;
}

/** Evaluates current price vs benchmark trader's entry price with Long/Short directional semantics. */
export function evaluateEntryPriceDiff(
  refPrice: number,
  entryPrice: number,
  side: 'Long' | 'Short',
): EntryPriceDiffEvaluation | null {
  if (
    !Number.isFinite(refPrice) ||
    refPrice <= 0 ||
    !Number.isFinite(entryPrice) ||
    entryPrice <= 0
  ) {
    return null;
  }
  const rawDiffPct = ((refPrice - entryPrice) / entryPrice) * 100;
  if (!Number.isFinite(rawDiffPct)) return null;
  if (Number(rawDiffPct.toFixed(2)) === 0) {
    return { raw_diff_pct: 0, verdict: 'flat', label: '持平均价' };
  }
  const favorable = side === 'Long' ? rawDiffPct < 0 : rawDiffPct > 0;
  if (favorable) {
    return { raw_diff_pct: rawDiffPct, verdict: 'favorable', label: '优于均价' };
  }
  return {
    raw_diff_pct: rawDiffPct,
    verdict: 'chase',
    label: side === 'Long' ? '追多' : '追空',
  };
}

export const COPY_SIZER_STORAGE_KEY = 'bcm_futures_copy_sizer_v1';
export const COPY_SIZER_STORAGE_VERSION = 1;

export function getCopySizerStorageKey(profile?: string | null): string {
  return getProfileScopedStorageKey(COPY_SIZER_STORAGE_KEY, profile);
}

export interface CopySizerPrefs {
  capitalInput: string;
  copyRatio: number;
  stopLossPctInput: string;
}

interface CopySizerStorageEnvelope {
  version: number;
  prefs: Partial<CopySizerPrefs>;
}

export const DEFAULT_COPY_SIZER_PREFS: CopySizerPrefs = {
  capitalInput: '10000',
  copyRatio: 0.5,
  stopLossPctInput: '2.0',
};

function isValidCapitalInput(raw: unknown): raw is string {
  if (typeof raw !== 'string') return false;
  const parsed = parseStrictDecimal(raw);
  return Number.isFinite(parsed) && parsed > 0 && parsed <= MAX_COPY_CAPITAL_USDT;
}

function isValidCopyRatio(raw: unknown): raw is number {
  return typeof raw === 'number' && Number.isFinite(raw) && raw > 0 && raw <= 10;
}

function isValidStopLossInput(raw: unknown): raw is string {
  if (typeof raw !== 'string') return false;
  const parsed = parseStrictDecimal(raw);
  return Number.isFinite(parsed) && parsed >= 0 && parsed <= 100;
}

/** Sanitize untrusted copy-sizer preferences against bounds, falling back per field. */
export function sanitizeCopySizerPrefs(
  raw: Partial<CopySizerPrefs> | null | undefined,
  fallback: CopySizerPrefs = DEFAULT_COPY_SIZER_PREFS,
): CopySizerPrefs {
  return {
    capitalInput: isValidCapitalInput(raw?.capitalInput) ? raw.capitalInput : fallback.capitalInput,
    copyRatio: isValidCopyRatio(raw?.copyRatio) ? raw.copyRatio : fallback.copyRatio,
    stopLossPctInput: isValidStopLossInput(raw?.stopLossPctInput)
      ? raw.stopLossPctInput
      : fallback.stopLossPctInput,
  };
}

export function parseCopySizerStorageRaw(raw: string | null): {
  prefs: CopySizerPrefs;
  parseFailed: boolean;
  futureVersion: boolean;
} {
  if (!raw) {
    return { prefs: { ...DEFAULT_COPY_SIZER_PREFS }, parseFailed: false, futureVersion: false };
  }
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return { prefs: { ...DEFAULT_COPY_SIZER_PREFS }, parseFailed: true, futureVersion: false };
    }
    const env = parsed as Partial<CopySizerStorageEnvelope>;
    const futureVersion =
      typeof env.version === 'number' &&
      Number.isFinite(env.version) &&
      env.version > COPY_SIZER_STORAGE_VERSION;
    if (typeof env.version === 'number' && env.prefs && typeof env.prefs === 'object') {
      return { prefs: sanitizeCopySizerPrefs(env.prefs), parseFailed: false, futureVersion };
    }
    return {
      prefs: sanitizeCopySizerPrefs(parsed as Partial<CopySizerPrefs>),
      parseFailed: false,
      futureVersion,
    };
  } catch {
    return { prefs: { ...DEFAULT_COPY_SIZER_PREFS }, parseFailed: true, futureVersion: false };
  }
}

export interface CopySizerStorageState {
  prefs: CopySizerPrefs;
  parseFailed: boolean;
  futureVersion: boolean;
}

/** Load persisted proportional copy-sizer preferences and schema status from localStorage. */
export function loadCopySizerStorageState(profile?: string | null): CopySizerStorageState {
  if (typeof window === 'undefined' || !window.localStorage) {
    return { prefs: { ...DEFAULT_COPY_SIZER_PREFS }, parseFailed: false, futureVersion: false };
  }
  try {
    return parseCopySizerStorageRaw(window.localStorage.getItem(getCopySizerStorageKey(profile)));
  } catch {
    return { prefs: { ...DEFAULT_COPY_SIZER_PREFS }, parseFailed: true, futureVersion: false };
  }
}

/** Load persisted proportional copy-sizer preferences from localStorage. */
export function loadCopySizerPrefs(profile?: string | null): CopySizerPrefs {
  return loadCopySizerStorageState(profile).prefs;
}

export interface StorageSaveResult {
  ok: boolean;
  futureVersionBlocked?: boolean;
}

/** Persist valid copy-sizer fields to localStorage in versioned envelope without overwriting prior valid values with empty drafts or future schemas. */
export function saveCopySizerPrefs(
  prefs: Partial<CopySizerPrefs>,
  profile?: string | null,
): StorageSaveResult {
  if (typeof window === 'undefined' || !window.localStorage) {
    return { ok: false };
  }
  try {
    const key = getCopySizerStorageKey(profile);
    const existingRaw = window.localStorage.getItem(key);
    const existingParsed = parseCopySizerStorageRaw(existingRaw);
    if (existingParsed.futureVersion) {
      return { ok: false, futureVersionBlocked: true };
    }
    const next = sanitizeCopySizerPrefs(prefs, existingParsed.prefs);
    const envelope: CopySizerStorageEnvelope = {
      version: COPY_SIZER_STORAGE_VERSION,
      prefs: next,
    };
    window.localStorage.setItem(key, JSON.stringify(envelope));
    return { ok: true };
  } catch {
    return { ok: false };
  }
}
