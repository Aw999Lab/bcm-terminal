import {
  coinMContractSizeUsd,
  defaultSymbolTradeSpec,
  isKnownSymbolTradeSpec,
} from '../features/futures/copySizing';

/** Return true iff `val` is a finite JS number (excludes NaN, ±Infinity, null, undefined). */
export function isFiniteNumber(val: unknown): val is number {
  return typeof val === 'number' && Number.isFinite(val);
}

/** Coerce any non-finite or non-numeric runtime value to a finite fallback. */
export function toFiniteNumber(val: unknown, fallback = 0): number {
  return isFiniteNumber(val) ? val : fallback;
}

/** Clamp decimal precision to a safe integer within `[0, max]` (prevents RangeError in toFixed/Intl). */
export function clampPrecision(precision: unknown, fallback = 2, max = 20): number {
  const safeMax = Math.max(0, Math.min(20, Math.floor(max)));
  const raw = isFiniteNumber(precision) ? Math.floor(precision) : fallback;
  return Math.max(0, Math.min(safeMax, raw));
}

/** Format `val` via `toFixed(d)` while normalizing `-0` / `-0.00` to positive zero. */
function formatFixedNormalized(val: number, digits: number): string {
  const d = clampPrecision(digits, 2, 20);
  const raw = val.toFixed(d);
  if (Number(raw) === 0) {
    return (0).toFixed(d);
  }
  return raw;
}

/** Return true if `val` rounds to zero at the given display decimal precision. */
export function isDisplayZero(val: unknown, digits = 2): boolean {
  if (!isFiniteNumber(val)) return false;
  return Number(val.toFixed(clampPrecision(digits, 2, 20))) === 0;
}

/** Return true if `val` is finite and displays as negative (`< 0` after rounding to `digits`). */
export function isDisplayNegative(val: unknown, digits = 2): boolean {
  if (!isFiniteNumber(val)) return false;
  return val < 0 && !isDisplayZero(val, digits);
}

/** Return true if `val` is finite and displays as `>= 0` (including tiny negative values rounding to zero). */
export function isDisplayNonNegative(val: unknown, digits = 2): boolean {
  if (!isFiniteNumber(val)) return false;
  return !isDisplayNegative(val, digits);
}

/**
 * Derive display color token and sign prefix for signed PnL/return values,
 * preventing tiny negative values (e.g. -0.001 with -0.2%) from rendering as green `+0.00`.
 */
export function getSignedDisplayTone(
  val: unknown,
  digits = 2,
  secondaryVal?: unknown,
  secondaryDigits = 1,
): { color: string; prefix: string } {
  if (!isFiniteNumber(val)) {
    return { color: 'var(--color-SecondaryText)', prefix: '' };
  }
  if (isDisplayZero(val, digits)) {
    if (
      secondaryVal !== undefined &&
      isFiniteNumber(secondaryVal) &&
      !isDisplayZero(secondaryVal, secondaryDigits)
    ) {
      return {
        color: isDisplayNegative(secondaryVal, secondaryDigits)
          ? 'var(--color-Sell)'
          : 'var(--color-Buy)',
        prefix: '',
      };
    }
    return { color: 'var(--color-SecondaryText)', prefix: '' };
  }
  return isDisplayNegative(val, digits)
    ? { color: 'var(--color-Sell)', prefix: '' }
    : { color: 'var(--color-Buy)', prefix: '+' };
}

/** Format any numeric value with fixed decimals, normalizing `-0` and returning `fallback` for non-finite values. */
export function formatFixed(val: unknown, digits = 2, fallback = '--'): string {
  if (!isFiniteNumber(val)) return fallback;
  return formatFixedNormalized(val, digits);
}

/** Format a percentage value with fixed decimals (e.g. `12.34%`), normalizing `-0.00%` to `0.00%`. */
export function formatPct(val: unknown, digits = 2, fallback = '--'): string {
  if (!isFiniteNumber(val)) return fallback;
  return `${formatFixedNormalized(val, digits)}%`;
}

/** Format a signed percentage value (e.g. `+12.34%` / `-5.00%`), normalizing `-0.00%` to `+0.00%`. */
export function formatSignedPct(val: unknown, digits = 2, fallback = '--'): string {
  if (!isFiniteNumber(val)) return fallback;
  const d = clampPrecision(digits, 2, 20);
  const body = formatFixedNormalized(val, d);
  const prefix = isDisplayNonNegative(val, d) ? '+' : '';
  return `${prefix}${body}%`;
}

const MAX_INTL_CACHE_SIZE = 128;
const enNumberFormatCache = new Map<string, Intl.NumberFormat>();
const zhDateTimeFormatCache = new Map<string, Intl.DateTimeFormat>();

function getCachedEnNumberFormat(options: Intl.NumberFormatOptions): Intl.NumberFormat {
  const keys = Object.keys(options);
  let cacheKey: string;
  if (keys.length === 0) {
    cacheKey = '';
  } else if (
    (keys.length === 1 &&
      (options.minimumFractionDigits !== undefined || options.maximumFractionDigits !== undefined)) ||
    (keys.length === 2 &&
      options.minimumFractionDigits !== undefined &&
      options.maximumFractionDigits !== undefined)
  ) {
    cacheKey = `${options.minimumFractionDigits ?? ''}|${options.maximumFractionDigits ?? ''}`;
  } else {
    cacheKey = keys
      .slice()
      .sort()
      .map((k) => `${k}:${String((options as Record<string, unknown>)[k])}`)
      .join(';');
  }
  const existing = enNumberFormatCache.get(cacheKey);
  if (existing) return existing;
  const formatter = new Intl.NumberFormat('en-US', options);
  if (enNumberFormatCache.size >= MAX_INTL_CACHE_SIZE) {
    const oldest = enNumberFormatCache.keys().next().value;
    if (oldest !== undefined) enNumberFormatCache.delete(oldest);
  }
  enNumberFormatCache.set(cacheKey, formatter);
  return formatter;
}

function getCachedZhDateTimeFormat(options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  const hasExplicitParts =
    options.year !== undefined ||
    options.month !== undefined ||
    options.day !== undefined ||
    options.weekday !== undefined ||
    options.hour !== undefined ||
    options.minute !== undefined ||
    options.second !== undefined ||
    options.dateStyle !== undefined ||
    options.timeStyle !== undefined;
  const resolvedOptions: Intl.DateTimeFormatOptions = hasExplicitParts
    ? options
    : {
        year: 'numeric',
        month: 'numeric',
        day: 'numeric',
        hour: '2-digit',
        minute: '2-digit',
        second: '2-digit',
        ...options,
      };
  const cacheKey = Object.keys(resolvedOptions)
    .sort()
    .map((k) => `${k}:${String((resolvedOptions as Record<string, unknown>)[k])}`)
    .join(';');
  const existing = zhDateTimeFormatCache.get(cacheKey);
  if (existing) return existing;
  const formatter = new Intl.DateTimeFormat('zh-CN', resolvedOptions);
  if (zhDateTimeFormatCache.size >= MAX_INTL_CACHE_SIZE) {
    const oldest = zhDateTimeFormatCache.keys().next().value;
    if (oldest !== undefined) zhDateTimeFormatCache.delete(oldest);
  }
  zhDateTimeFormatCache.set(cacheKey, formatter);
  return formatter;
}

/** Format a number with `en-US` locale grouping while guarding non-finite inputs, digit bounds, and `-0`. */
export function formatLocaleNumber(
  val: unknown,
  options: Intl.NumberFormatOptions = {},
  fallback = '--',
): string {
  if (!isFiniteNumber(val)) return fallback;
  const safeOptions: Intl.NumberFormatOptions = { ...options };
  if (safeOptions.minimumFractionDigits !== undefined) {
    safeOptions.minimumFractionDigits = clampPrecision(safeOptions.minimumFractionDigits, 0, 20);
  }
  if (safeOptions.maximumFractionDigits !== undefined) {
    const minD = safeOptions.minimumFractionDigits ?? 0;
    safeOptions.maximumFractionDigits = Math.max(
      minD,
      clampPrecision(safeOptions.maximumFractionDigits, minD, 20),
    );
  }
  const maxD = safeOptions.maximumFractionDigits ?? 3;
  const normalizedVal = isDisplayZero(val, maxD) ? 0 : val;
  return getCachedEnNumberFormat(safeOptions).format(normalizedVal);
}

export { formatTimeZh } from './timeFormat';

/** Format a localized date+time string for valid positive epoch ms, else `fallback`. */
export function formatDateTimeZh(
  ms: unknown,
  options: Intl.DateTimeFormatOptions = { hour12: false },
  fallback = '--',
): string {
  if (!isFiniteNumber(ms) || ms <= 0) return fallback;
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return fallback;
  return getCachedZhDateTimeFormat(options).format(d);
}

/** Format USD notional compactly without currency prefix (e.g. `1.23B`, `4.56M`, `78.9K`), promoting across rounding boundaries and normalizing `-0` to `0`. */
export function formatCompactUsd(val: unknown, fallback = '--'): string {
  if (!isFiniteNumber(val)) return fallback;
  const abs = Math.abs(val);
  if (abs < 0.5) return '0';
  const sign = val < 0 ? '-' : '';
  if (abs >= 1_000_000_000 || Number((abs / 1_000_000).toFixed(2)) >= 1_000) {
    return `${sign}${(abs / 1_000_000_000).toFixed(2)}B`;
  }
  if (abs >= 1_000_000 || Number((abs / 1_000).toFixed(1)) >= 1_000) {
    return `${sign}${(abs / 1_000_000).toFixed(2)}M`;
  }
  if (abs >= 1_000 || Number(abs.toFixed(0)) >= 1_000) {
    return `${sign}${(abs / 1_000).toFixed(1)}K`;
  }
  return `${sign}${abs.toFixed(0)}`;
}

/** Format USD notional compactly with `$` prefix and leading sign (`-$54.10M`, `$0`), never `$-0`. */
export function formatCompactDollar(val: unknown, fallback = '--'): string {
  if (!isFiniteNumber(val)) return fallback;
  const abs = Math.abs(val);
  if (abs < 0.5) return '$0';
  const sign = val < 0 ? '-' : '';
  return `${sign}$${formatCompactUsd(abs, fallback)}`;
}

/** Format a numeric price to an exact fixed decimal precision with thousands separators, normalizing `-0`. */
export function formatByPrecision(val: number, precision: number): string {
  if (!isFiniteNumber(val)) return '--';
  const digits = clampPrecision(precision, 2, 18);
  return formatLocaleNumber(val, {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  });
}

/** Format a price using the symbol's Binance Futures tick precision (auto-widening unknown or sub-tick prices). */
export function formatSymbolPrice(val: number, symbol: string): string {
  if (!isFiniteNumber(val)) return '--';
  const spec = defaultSymbolTradeSpec(symbol);
  const cleanSym = symbol.trim();
  const known = cleanSym.length > 0 && isKnownSymbolTradeSpec(cleanSym);
  const belowTickFloor = val !== 0 && Math.abs(val) < 0.5 * 10 ** -spec.price_precision;
  const digits =
    !known || belowTickFloor
      ? Math.max(spec.price_precision, smartPriceDecimals(val, cleanSym))
      : spec.price_precision;
  return formatByPrecision(val, digits);
}

/**
 * Derive consistent fixed decimal digits by price magnitude (and optional symbol spec floor)
 * so trailing zeros are never dropped and low-price coins (e.g. 1000PEPEUSDT) keep full precision.
 */
export function smartPriceDecimals(val: number, symbol?: string): number {
  const abs = isFiniteNumber(val) ? Math.abs(val) : 1000;
  let magDecimals = 2;
  if (abs >= 100) {
    magDecimals = 2;
  } else if (abs >= 1) {
    magDecimals = 4;
  } else if (abs >= 0.01) {
    magDecimals = 5;
  } else if (abs >= 0.001) {
    magDecimals = 6;
  } else if (abs >= 0.0001) {
    magDecimals = 7;
  } else if (abs > 0 && abs < 1e-7) {
    const leadingZeros = Math.max(0, Math.floor(-Math.log10(abs)));
    magDecimals = Math.min(18, Math.max(8, leadingZeros + 3));
  } else {
    magDecimals = 8;
  }
  const cleanSym = symbol?.trim();
  if (cleanSym) {
    return Math.max(magDecimals, defaultSymbolTradeSpec(cleanSym).price_precision);
  }
  return magDecimals;
}

/** Format a price with fixed magnitude-based (or explicitly shared) decimal precision. */
export function formatSmartPrice(
  val: number,
  decimalsOverride?: number,
  symbol?: string,
): string {
  if (!isFiniteNumber(val)) return '--';
  if (decimalsOverride === undefined && val !== 0 && Math.abs(val) < 1e-7) {
    const cleanSym = symbol?.trim();
    const minDigits = Math.max(
      8,
      cleanSym ? defaultSymbolTradeSpec(cleanSym).price_precision : 8,
    );
    return formatLocaleNumber(val, {
      minimumFractionDigits: minDigits,
      maximumFractionDigits: 18,
    });
  }
  const digits =
    decimalsOverride !== undefined ? decimalsOverride : smartPriceDecimals(val, symbol);
  return formatByPrecision(val, digits);
}

/** Derive display decimal precision for contract quantities so tiny positions (e.g. 0.0004 BTC) never truncate to 0.000. */
export function smartQtyDecimals(qty: number, symbol?: string): number {
  const cleanSym = symbol?.trim();
  const knownOrCoinM = Boolean(
    cleanSym && (isKnownSymbolTradeSpec(cleanSym) || coinMContractSizeUsd(cleanSym) !== null),
  );
  const specQty = cleanSym ? defaultSymbolTradeSpec(cleanSym).quantity_precision : 3;
  if (!isFiniteNumber(qty) || qty === 0) {
    return knownOrCoinM ? specQty : 3;
  }
  const abs = Math.abs(qty);
  if (knownOrCoinM && specQty === 0 && abs >= 0.5) {
    return 0;
  }
  let magDecimals = 2;
  if (abs >= 100) {
    magDecimals = 2;
  } else if (abs >= 0.01) {
    magDecimals = 3;
  } else if (abs >= 0.0001) {
    magDecimals = 4;
  } else if (abs >= 0.00001) {
    magDecimals = 5;
  } else {
    magDecimals = 6;
  }
  return knownOrCoinM ? Math.max(specQty, magDecimals) : Math.max(3, magDecimals);
}

/** Format contract quantity with adaptive precision while preserving tiny quantities and normalizing `-0`. */
export function formatSmartQty(
  qty: unknown,
  symbol?: string,
  precisionOverride?: number,
  fallback = '--',
): string {
  if (!isFiniteNumber(qty)) return fallback;
  let digits: number;
  if (precisionOverride !== undefined) {
    const baseDigits = clampPrecision(precisionOverride, 2, 10);
    const belowFloor = qty !== 0 && Math.abs(qty) < 0.5 * 10 ** -baseDigits;
    digits = belowFloor ? Math.max(baseDigits, smartQtyDecimals(qty, symbol)) : baseDigits;
  } else {
    digits = smartQtyDecimals(qty, symbol);
  }
  return formatLocaleNumber(
    qty,
    {
      minimumFractionDigits: digits,
      maximumFractionDigits: digits,
    },
    fallback,
  );
}

const STRICT_DECIMAL_RE = /^[+-]?(?:\d+(?:\.\d*)?|\.\d+)$/;

/**
 * Strips standard US-style thousand-separator commas (e.g. "15,000" -> "15000")
 * while leaving malformed comma groupings (e.g. "15,0") untouched so strict parsers reject them.
 */
export function stripThousandCommas(raw: string): string {
  const trimmed = raw.trim();
  if (/^[+-]?\d{1,3}(?:,\d{3})+(?:\.\d*)?$/.test(trimmed)) {
    return trimmed.replace(/,/g, '');
  }
  return trimmed;
}

/**
 * Parses decimal or scientific numeric inputs after stripping valid US thousand separators,
 * while rejecting malformed comma groupings (`"100,5"`) and non-decimal radix literals (`"0x10"`).
 */
export function parseDecimalOrScientificInput(raw: string): number {
  const normalized = stripThousandCommas(raw);
  if (!normalized || /^[+-]?0[xbo]/i.test(normalized)) {
    return Number.NaN;
  }
  const parsed = Number(normalized);
  return Number.isFinite(parsed) ? parsed : Number.NaN;
}

/**
 * Strictly parses a decimal input string after stripping valid US thousand separators,
 * returning `NaN` for malformed commas (e.g. `"100,5"`), hex/octal/binary literals (`"0x10"`),
 * scientific notation, or non-finite values.
 */
export function parseStrictDecimal(raw: string): number {
  const normalized = stripThousandCommas(raw);
  if (!normalized || !STRICT_DECIMAL_RE.test(normalized)) {
    return Number.NaN;
  }
  const parsed = Number(normalized);
  return Number.isFinite(parsed) ? parsed : Number.NaN;
}
