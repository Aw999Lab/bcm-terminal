import { memo, Suspense, type RefObject, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { subscribeWindowScaleChanged } from '../../bridge/client';
import { formatDeliveredChannelsZh, formatUserErrorZh } from '../../bridge/formatZh';
import type {
  AppSettings,
  BcmBridge,
  DerivativesOverview,
  ElfAnomalyItem,
  FuturesMarketSnapshot,
  FuturesMarkPriceUpdate,
  KlineBar,
  OrderBookLevel,
  OrderBookSnapshot,
  PositionComparisonReport,
  PublicTradeTick,
  StoredAlertRecord,
  SymbolTradeSpec,
  TickerTick,
  TraderFullSnapshot,
  TraderPosition,
  WatchedTraderRecord,
} from '../../bridge/types';
import { ErrorBoundary } from '../../design-system/ErrorBoundary';
import { HelpTip, dismissHelpTips } from '../../design-system/HelpTip';
import { lazyWithRetry } from '../../design-system/lazyWithRetry';
import { canvasFont } from '../../design-system/fonts';
import { getLruMapEntry, setLruMapEntry } from '../../utils/lruCache';
import {
  handleSearchInputKeyDown,
  handleTablistKeyDown,
  hasBlockingOverlayOpen,
  hasModifierKey,
  interactiveRowProps,
  isInteractiveKeyTarget,
  isImeComposing,
  tryFocusSearchInput,
} from '../../design-system/a11y';
import { copyTextToClipboard } from '../../utils/clipboard';
import { prefersReducedMotion } from '../../utils/scroll';
import {
  DepthAskOnlyIcon,
  DepthBidOnlyIcon,
  DepthBothIcon,
  DrawBarIcons,
} from '../../design-system/icons';
import {
  type BenchmarkSymbolPositionSummary,
  type EntryPriceDiffEvaluation,
  MAX_COPY_CAPITAL_USDT,
  MAX_STOP_LOSS_PCT,
  calculateCopySizing,
  coinMContractSizeUsd,
  computeSymbolEffectiveLeverage,
  DEFAULT_COPY_SIZER_PREFS,
  decimalsFromStep,
  defaultSymbolTradeSpec,
  estimatePositionLiquidationPrice,
  evaluateEntryPriceDiff,
  getCopySizerStorageKey,
  isKnownSymbolTradeSpec,
  loadCopySizerStorageState,
  parseCopySizerStorageRaw,
  saveCopySizerPrefs,
  summarizeBenchmarkSymbolPositions,
} from './copySizing';
import {
  computeChartPlotGeometry,
  layoutLiquidationBandOverlays,
  reanchorLiquidationBands,
} from './liqOverlayLayout';
import {
  type ChartObstacleBox,
  layoutExtremePriceLabels,
  layoutTraderOverlayPills,
  summarizeOutOfViewportTraderOverlays,
  type TraderAxisTagLayout,
  type TraderOverlayPillInput,
  type TraderOverlayPillLayout,
} from './traderOverlayLayout';

function observeElementHeight(
  el: HTMLElement | null,
  onHeight: (nextHeight: number) => void,
): (() => void) | undefined {
  if (!el) {
    onHeight(0);
    return undefined;
  }
  let rafId: number | null = null;
  const measure = () => {
    const h = Math.round(el.getBoundingClientRect().height || el.clientHeight || 0);
    if (h <= 0) return;
    onHeight(h);
  };
  measure();
  if (typeof ResizeObserver !== 'undefined') {
    const observer = new ResizeObserver(() => {
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      rafId = window.requestAnimationFrame(() => {
        rafId = null;
        measure();
      });
    });
    observer.observe(el);
    return () => {
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      observer.disconnect();
    };
  }
  window.addEventListener('resize', measure);
  return () => {
    if (rafId !== null) window.cancelAnimationFrame(rafId);
    window.removeEventListener('resize', measure);
  };
}
import {
  type AxisBadgeRange,
  deoverlapAxisTagsFromLivePrice,
  layoutRightAxisPriceTicks,
} from './priceAxisLayout';
import { isElfItemBullish, sortElfAnomaliesDesc } from '../anomaly-radar/elfFeed';
import {
  getFundingRateVisualMeta,
  sanitizeFundingIntervalHours,
} from '../anomaly-radar/fundingMath';
import { type TickerStore, useTicker } from '../../stores/tickerStore';
import {
  clampPrecision,
  formatByPrecision,
  formatCompactDollar,
  formatCompactUsd,
  formatDateTimeZh,
  formatFixed,
  formatLocaleNumber,
  formatSignedPct,
  formatSmartPrice,
  formatSmartQty,
  formatTimeZh,
  getSignedDisplayTone,
  isDisplayNonNegative,
  isDisplayZero,
  isFiniteNumber,
  parseStrictDecimal,
  smartPriceDecimals,
  stripThousandCommas,
} from '../../utils/priceFormat';
import {
  FUTURES_SYMBOL_FORMAT_ERROR,
  FUTURES_SYMBOL_INPUT_MAX_LEN,
  mapSymbolToUsdmChart,
  resolveFuturesSymbolInput,
} from '../../utils/symbolInput';
import { FundingCountdown } from '../../design-system/FundingCountdown';
import { formatLocalUtcOffsetLabel } from '../../utils/timeFormat';

export const FUTURES_INTERVALS = ['1m', '5m', '15m', '1h', '4h', '1d'] as const;
export type FuturesInterval = (typeof FUTURES_INTERVALS)[number];

const LazyPersonalComparePanel = lazyWithRetry(() =>
  import('./PersonalComparePanel').then((m) => ({ default: m.PersonalComparePanel })),
);

const QUICK_FUTURES_SYMBOLS = [
  'BTCUSDT',
  'ETHUSDT',
  'SOLUSDT',
  'BNBUSDT',
  'DOGEUSDT',
  'XRPUSDT',
  'SUIUSDT',
] as const;

const SUGGESTED_FUTURES_SYMBOLS = [
  ...QUICK_FUTURES_SYMBOLS,
  'PEPEUSDT',
  '1000PEPEUSDT',
  'AVAXUSDT',
  'LINKUSDT',
  'ARBUSDT',
  'OPUSDT',
  'WIFUSDT',
  'ORDIUSDT',
  'TONUSDT',
  'ADAUSDT',
] as const;

const EMPTY_LIQ_BANDS: DerivativesOverview['liquidation_bands'] = [];
const EMPTY_TRADES: PublicTradeTick[] = [];
const EMPTY_TRADER_AVOID_YS: number[] = [];

interface TraderOverlayLine {
  portfolioId: string;
  nickname: string;
  isBenchmark: boolean;
  isTemporaryBenchmark: boolean;
  pos: TraderPosition;
  liqPrice: number | null;
  effectiveLev: number | null;
  isHighRiskInfiniteLev?: boolean;
}

const EMPTY_TRADER_OVERLAY_LINES: TraderOverlayLine[] = [];

function areTraderOverlayLinesEqual(
  a: TraderOverlayLine[],
  b: TraderOverlayLine[],
): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    const la = a[i];
    const lb = b[i];
    if (
      la.portfolioId !== lb.portfolioId ||
      la.nickname !== lb.nickname ||
      la.isBenchmark !== lb.isBenchmark ||
      la.isTemporaryBenchmark !== lb.isTemporaryBenchmark ||
      la.liqPrice !== lb.liqPrice ||
      la.effectiveLev !== lb.effectiveLev ||
      Boolean(la.isHighRiskInfiniteLev) !== Boolean(lb.isHighRiskInfiniteLev) ||
      la.pos.symbol !== lb.pos.symbol ||
      la.pos.side !== lb.pos.side ||
      la.pos.entry_price !== lb.pos.entry_price ||
      la.pos.leverage !== lb.pos.leverage ||
      la.pos.leverage_inferred !== lb.pos.leverage_inferred
    ) {
      return false;
    }
  }
  return true;
}

interface FuturesBookState {
  depthState: { symbol: string; depth: OrderBookSnapshot } | null;
  tradesState: { symbol: string; trades: PublicTradeTick[] };
}

interface FuturesBookStore {
  getState: () => FuturesBookState;
  getDepth: (symbol: string) => OrderBookSnapshot | null;
  getRecentTrades: (symbol: string) => PublicTradeTick[];
  setBook: (symbol: string, depth: OrderBookSnapshot | null, trades: PublicTradeTick[]) => void;
  mergeSnapshot: (
    symbol: string,
    depth: OrderBookSnapshot | null,
    trades: PublicTradeTick[],
  ) => void;
  setDepth: (symbol: string, depth: OrderBookSnapshot) => void;
  appendTrades: (symbol: string, batch: PublicTradeTick[]) => void;
  clear: (symbol: string) => void;
  subscribe: (listener: () => void) => () => void;
}

function createFuturesBookStore(
  initialSymbol: string,
  initialDepth: OrderBookSnapshot | null,
  initialTrades: PublicTradeTick[],
): FuturesBookStore {
  let state: FuturesBookState = {
    depthState: initialDepth ? { symbol: initialSymbol, depth: initialDepth } : null,
    tradesState: { symbol: initialSymbol, trades: initialTrades },
  };
  const listeners = new Set<() => void>();
  const emit = () => {
    for (const listener of listeners) {
      listener();
    }
  };
  return {
    getState: () => state,
    getDepth: (symbol) => (state.depthState?.symbol === symbol ? state.depthState.depth : null),
    getRecentTrades: (symbol) =>
      state.tradesState.symbol === symbol ? state.tradesState.trades : EMPTY_TRADES,
    setBook: (symbol, depth, trades) => {
      state = {
        depthState: depth ? { symbol, depth } : null,
        tradesState: { symbol, trades },
      };
      emit();
    },
    mergeSnapshot: (symbol, depth, trades) => {
      const existingDepth = state.depthState?.symbol === symbol ? state.depthState.depth : null;
      const nextDepth =
        existingDepth &&
        (!depth || (existingDepth.updated_at_ms > 0 && existingDepth.updated_at_ms > depth.updated_at_ms))
          ? existingDepth
          : depth;
      const existingTrades = state.tradesState.symbol === symbol ? state.tradesState.trades : EMPTY_TRADES;
      const seen = new Set<string>();
      const combined: PublicTradeTick[] = [];
      for (const item of [...existingTrades, ...trades]) {
        const key = `${item.id}-${item.timestamp_ms}`;
        if (!seen.has(key)) {
          seen.add(key);
          combined.push(item);
        }
      }
      combined.sort((a, b) => b.timestamp_ms - a.timestamp_ms || b.id - a.id);
      state = {
        depthState: nextDepth ? { symbol, depth: nextDepth } : null,
        tradesState: { symbol, trades: combined.slice(0, 30) },
      };
      emit();
    },
    setDepth: (symbol, depth) => {
      const existingDepth = state.depthState?.symbol === symbol ? state.depthState.depth : null;
      if (
        existingDepth &&
        existingDepth.updated_at_ms > 0 &&
        depth.updated_at_ms > 0 &&
        existingDepth.updated_at_ms > depth.updated_at_ms
      ) {
        return;
      }
      state = {
        ...state,
        depthState: { symbol, depth },
      };
      emit();
    },
    appendTrades: (symbol, batch) => {
      const baseTrades = state.tradesState.symbol === symbol ? state.tradesState.trades : EMPTY_TRADES;
      const merged = [...batch.slice().reverse()];
      const seen = new Set(merged.map((t) => `${t.id}-${t.timestamp_ms}`));
      for (const item of baseTrades) {
        const key = `${item.id}-${item.timestamp_ms}`;
        if (!seen.has(key)) {
          seen.add(key);
          merged.push(item);
        }
        if (merged.length >= 30) break;
      }
      state = {
        ...state,
        tradesState: { symbol, trades: merged.slice(0, 30) },
      };
      emit();
    },
    clear: (symbol) => {
      state = {
        depthState: null,
        tradesState: { symbol, trades: EMPTY_TRADES },
      };
      emit();
    },
    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}

export interface FuturesMarketCacheEntry {
  snap: FuturesMarketSnapshot;
  updatedAtMs: number;
}

export interface FuturesDerivativesCacheEntry {
  overview: DerivativesOverview;
  updatedAtMs: number;
}

export interface FuturesViewPrefs {
  visibleCount: number;
  showTraderOverlay: boolean;
  fitTraderOverlay: boolean;
  showLiqOverlay: boolean;
  fitAllLiqBands: boolean;
  crosshairEnabled?: boolean;
  showMaLines?: boolean;
  midTab: 'anomaly' | 'trades';
  depthMode: 'both' | 'bid' | 'ask';
  tickMult: number;
  copyRatio: number;
  capitalInput: string;
  stopLossPctInput: string;
  pendingCopySizerFields?: Array<'capitalInput' | 'copyRatio' | 'stopLossPctInput'>;
}

const COPY_SIZER_FUTURE_VERSION_WARNING =
  '检测到高版本客户端写入的算仓偏好，已开启只读保护以防降级覆盖（升级客户端后可继续保存）';

const MARKET_CACHE_TTL_MS = 5_000;
const MAX_FUTURES_MARKET_CACHE_ENTRIES = 16;
const MAX_PENDING_INITIAL_WS_BAR_KEYS = 12;
const DERIVATIVES_CACHE_TTL_MS = 15_000;
const DERIVATIVES_REFRESH_INTERVAL_MS = 15_000;
const DERIVATIVES_MIN_POLL_GAP_MS = 14_000;
const PERSONAL_COMPARE_CACHE_TTL_MS = 15_000;
const LIVE_MARK_STALE_MS = 5_000;
const TRADE_TICK_COALESCE_MS = 80;

interface FuturesWorkspaceProps {
  bridge: BcmBridge;
  settings: AppSettings;
  activeSymbol: string;
  onChangeSymbol: (sym: string) => void;
  interval?: FuturesInterval;
  onChangeInterval?: (tf: FuturesInterval) => void;
  getCachedMarket?: (key: string) => FuturesMarketCacheEntry | undefined;
  onCacheMarket?: (key: string, entry: FuturesMarketCacheEntry) => void;
  getCachedDerivatives?: (sym: string) => FuturesDerivativesCacheEntry | undefined;
  onCacheDerivatives?: (sym: string, entry: FuturesDerivativesCacheEntry) => void;
  initialViewPrefs?: Partial<FuturesViewPrefs>;
  onChangeViewPrefs?: (prefs: Partial<FuturesViewPrefs>) => void;
  tickerStore?: TickerStore;
  tickMap?: Record<string, TickerTick>;
  alertHistory: StoredAlertRecord[];
  watchedTraders: WatchedTraderRecord[];
  traderSnapshots: Record<string, TraderFullSnapshot>;
  benchmarkTraderId: string | null;
  onChangeBenchmarkTrader: (pid: string) => void;
  elfAnomalies: ElfAnomalyItem[];
  btcDerivatives: DerivativesOverview | null;
  onBtcDerivativesLoaded: (ov: DerivativesOverview) => void;
  bottomTab: 'alerts' | 'watched_positions' | 'personal_compare';
  onChangeBottomTab: (tab: 'alerts' | 'watched_positions' | 'personal_compare') => void;
  scrollToBottomSeq?: number;
  traderOverlayJumpSeq?: number;
  traderOverlayClearSeq?: number;
  resumeResyncSeq?: number;
  storageProfile?: string | null;
  storageProfileReady?: boolean;
  onlineResyncSeq?: number;
  cacheEpoch?: number;
  personalApiEpoch?: number;
  isOffline?: boolean;
  onNavigateCopy: () => void;
  onNavigateData: (symbol?: string, targetTab?: 'dashboard' | 'rules') => void;
  onOpenDrawer: (tab?: 'notify' | 'network' | 'api') => void;
}

const MAX_JS_DATE_MS = 8.64e15;

export function isValidKlineBar(bar: KlineBar | null | undefined): bar is KlineBar {
  return (
    bar !== null &&
    bar !== undefined &&
    Number.isFinite(bar.open_time_ms) &&
    bar.open_time_ms > 0 &&
    bar.open_time_ms <= MAX_JS_DATE_MS &&
    Number.isFinite(bar.open) &&
    Number.isFinite(bar.high) &&
    Number.isFinite(bar.low) &&
    Number.isFinite(bar.close) &&
    bar.open > 0 &&
    bar.high > 0 &&
    bar.low > 0 &&
    bar.close > 0
  );
}

function sanitizeKlineBars(bars: KlineBar[]): KlineBar[] {
  if (!Array.isArray(bars) || bars.length === 0) return [];
  const out: KlineBar[] = [];
  for (const bar of bars) {
    if (!isValidKlineBar(bar)) continue;
    out.push({
      ...bar,
      volume: Number.isFinite(bar.volume) && bar.volume >= 0 ? bar.volume : 0,
    });
  }
  return out;
}

function sanitizeVisibleCount(val: unknown): number {
  if (!isFiniteNumber(val) || val <= 0) return 80;
  return Math.min(500, Math.max(8, Math.round(val)));
}

function computeSmaSeries(bars: KlineBar[], period: number): (number | null)[] {
  const out: (number | null)[] = [];
  let sum = 0;
  let validRun = 0;
  for (let i = 0; i < bars.length; i += 1) {
    const close = bars[i].close;
    if (!Number.isFinite(close)) {
      sum = 0;
      validRun = 0;
      out.push(null);
      continue;
    }
    sum += close;
    validRun += 1;
    if (validRun > period) {
      const dropVal = bars[i - period].close;
      if (Number.isFinite(dropVal)) {
        sum -= dropVal;
      }
      validRun = period;
    }
    out.push(validRun === period ? sum / period : null);
  }
  return out;
}

function computeTailSma(
  closedBars: readonly KlineBar[],
  tailBar: KlineBar | null,
  period: number,
): number | null {
  if (!tailBar || !Number.isFinite(tailBar.close)) return null;
  if (closedBars.length + 1 < period) return null;
  let sum = tailBar.close;
  for (let i = closedBars.length - (period - 1); i < closedBars.length; i += 1) {
    const close = closedBars[i]?.close;
    if (!Number.isFinite(close)) return null;
    sum += close;
  }
  return sum / period;
}

function splitBarsToClosedAndTail(bars: KlineBar[]): {
  closedBars: KlineBar[];
  tailBar: KlineBar | null;
} {
  if (bars.length === 0) return { closedBars: [], tailBar: null };
  return {
    closedBars: bars.slice(0, -1),
    tailBar: bars[bars.length - 1],
  };
}

function mergeKlineSeries(baseBars: KlineBar[], extraBars: KlineBar[]): KlineBar[] {
  if (extraBars.length === 0) return baseBars;
  if (baseBars.length === 0) return extraBars;
  const byOpen = new Map<number, KlineBar>();
  for (const bar of baseBars) {
    byOpen.set(bar.open_time_ms, bar);
  }
  const baseLastOpen = baseBars[baseBars.length - 1]?.open_time_ms ?? 0;
  for (const bar of extraBars) {
    if (bar.open_time_ms >= baseLastOpen) {
      byOpen.set(bar.open_time_ms, bar);
    }
  }
  return Array.from(byOpen.values()).sort((a, b) => a.open_time_ms - b.open_time_ms).slice(-200);
}

function mergeSnapshotKlinesWithLive(
  prev: {
    symbol: string;
    interval: FuturesInterval;
    closedBars: KlineBar[];
    tailBar: KlineBar | null;
  },
  incomingBars: KlineBar[],
  symNorm: string,
  tf: FuturesInterval,
  reqStartedAtMs: number,
  lastWsKlineAtMs: number,
): {
  symbol: string;
  interval: FuturesInterval;
  closedBars: KlineBar[];
  tailBar: KlineBar | null;
} {
  if (incomingBars.length === 0) {
    return prev.symbol === symNorm && prev.interval === tf ? prev : { symbol: symNorm, interval: tf, closedBars: [], tailBar: null };
  }
  if (prev.symbol !== symNorm || prev.interval !== tf || !prev.tailBar) {
    return {
      symbol: symNorm,
      interval: tf,
      ...splitBarsToClosedAndTail(incomingBars),
    };
  }
  const prevAll = [...prev.closedBars, prev.tailBar];
  const snapLastOpen = incomingBars[incomingBars.length - 1].open_time_ms;
  const wsUpdatedDuringFetch = lastWsKlineAtMs >= reqStartedAtMs;
  const byOpen = new Map<number, KlineBar>();
  for (const b of incomingBars) {
    byOpen.set(b.open_time_ms, b);
  }
  for (const b of prevAll) {
    if (b.open_time_ms > snapLastOpen || (wsUpdatedDuringFetch && b.open_time_ms === snapLastOpen)) {
      byOpen.set(b.open_time_ms, b);
    }
  }
  const merged = Array.from(byOpen.values())
    .sort((a, b) => a.open_time_ms - b.open_time_ms)
    .slice(-200);
  return {
    symbol: symNorm,
    interval: tf,
    ...splitBarsToClosedAndTail(merged),
  };
}

export function aggregateOrderBookLevels(
  levels: OrderBookLevel[],
  tickStep: number,
  isAsk: boolean,
  maxRows: number,
): OrderBookLevel[] {
  if (!Array.isArray(levels) || levels.length === 0) return [];
  const step = Number.isFinite(tickStep) && tickStep > 0 ? tickStep : 0.1;
  const stepPrecision = Math.min(18, Math.max(0, decimalsFromStep(step)));
  const buckets = new Map<number, number>();
  for (const lvl of levels) {
    if (!Number.isFinite(lvl.price) || lvl.price <= 0 || !Number.isFinite(lvl.qty) || lvl.qty <= 0) {
      continue;
    }
    const ratio = lvl.price / step;
    if (!Number.isFinite(ratio)) continue;
    const tol = Math.min(0.25, Math.max(1e-12, ratio * 1e-13));
    const bucketIdx = isAsk ? Math.ceil(ratio - tol) : Math.floor(ratio + tol);
    if (!Number.isFinite(bucketIdx) || bucketIdx <= 0) continue;
    buckets.set(bucketIdx, (buckets.get(bucketIdx) ?? 0) + lvl.qty);
  }
  const sortedIndices = Array.from(buckets.keys()).sort((a, b) => (isAsk ? a - b : b - a));
  let total = 0;
  const result: OrderBookLevel[] = [];
  for (const idx of sortedIndices.slice(0, maxRows)) {
    const qty = buckets.get(idx) ?? 0;
    const rawPrice = idx * step;
    const price = Number(rawPrice.toFixed(stepPrecision));
    if (!Number.isFinite(price) || price <= 0) continue;
    total += qty;
    result.push({ price, qty, total });
  }
  return result;
}

function getClampedDevicePixelRatio(): number {
  if (typeof window === 'undefined') return 1;
  const raw = window.devicePixelRatio;
  if (!Number.isFinite(raw) || raw <= 0) return 1;
  return Math.min(3, Math.max(1, raw));
}

export function snapToDevicePixel(v: number, dpr: number): number {
  const safeDpr = Number.isFinite(dpr) && dpr > 0 ? dpr : 1;
  return Math.round(v * safeDpr) / safeDpr;
}

export function snapStrokeToDevicePixel(v: number, dpr: number, lineWidth = 1): number {
  const safeDpr = Number.isFinite(dpr) && dpr > 0 ? dpr : 1;
  const physW = Math.round(lineWidth * safeDpr);
  if (physW % 2 === 1) {
    return (Math.floor(v * safeDpr) + 0.5) / safeDpr;
  }
  return Math.round(v * safeDpr) / safeDpr;
}

function syncCanvasSize(
  cvs: HTMLCanvasElement,
  width: number,
  height: number,
  dpr: number,
  pixelWidth?: number,
  pixelHeight?: number,
): { safeDpr: number; scaleX: number; scaleY: number } {
  const safeDpr = Number.isFinite(dpr) && dpr > 0 ? Math.min(3, Math.max(1, dpr)) : 1;
  const targetW =
    pixelWidth && Number.isFinite(pixelWidth) && pixelWidth > 0
      ? Math.max(1, Math.round(pixelWidth))
      : Math.max(1, Math.round(width * safeDpr));
  const targetH =
    pixelHeight && Number.isFinite(pixelHeight) && pixelHeight > 0
      ? Math.max(1, Math.round(pixelHeight))
      : Math.max(1, Math.round(height * safeDpr));
  if (cvs.width !== targetW) cvs.width = targetW;
  if (cvs.height !== targetH) cvs.height = targetH;
  return {
    safeDpr,
    scaleX: width > 0 ? cvs.width / width : safeDpr,
    scaleY: height > 0 ? cvs.height / height : safeDpr,
  };
}

function prepareHiDpiCanvas(
  cvs: HTMLCanvasElement,
  ctx: CanvasRenderingContext2D,
  width: number,
  height: number,
  dpr: number,
  pixelWidth?: number,
  pixelHeight?: number,
): { safeDpr: number; scaleX: number; scaleY: number } {
  const dims = syncCanvasSize(cvs, width, height, dpr, pixelWidth, pixelHeight);
  if (typeof ctx.setTransform === 'function') {
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    if (typeof ctx.clearRect === 'function') {
      ctx.clearRect(0, 0, cvs.width, cvs.height);
    }
    ctx.setTransform(dims.scaleX, 0, 0, dims.scaleY, 0, 0);
  } else if (typeof ctx.clearRect === 'function') {
    ctx.clearRect(0, 0, width, height);
  }
  return dims;
}

function drawRoundedPillFrame(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  r: number,
  bg: string,
  border: string,
  scaleX = 1,
  scaleY = 1,
) {
  const safeScaleX = Number.isFinite(scaleX) && scaleX > 0 ? scaleX : 1;
  const safeScaleY = Number.isFinite(scaleY) && scaleY > 0 ? scaleY : 1;
  const bx = snapToDevicePixel(x, safeScaleX);
  const by = snapToDevicePixel(y, safeScaleY);
  const bw = Math.max(1 / safeScaleX, snapToDevicePixel(x + w, safeScaleX) - bx);
  const bh = Math.max(1 / safeScaleY, snapToDevicePixel(y + h, safeScaleY) - by);
  const oddStrokeX = Math.round(safeScaleX) % 2 === 1;
  const oddStrokeY = Math.round(safeScaleY) % 2 === 1;
  const sx = oddStrokeX ? bx + 0.5 / safeScaleX : bx;
  const sy = oddStrokeY ? by + 0.5 / safeScaleY : by;
  const sw = oddStrokeX ? Math.max(1 / safeScaleX, bw - 1 / safeScaleX) : bw;
  const sh = oddStrokeY ? Math.max(1 / safeScaleY, bh - 1 / safeScaleY) : bh;
  ctx.fillStyle = bg;
  ctx.strokeStyle = border;
  ctx.lineWidth = 1;
  if (typeof ctx.roundRect === 'function') {
    if (!oddStrokeX && !oddStrokeY) {
      ctx.beginPath();
      ctx.roundRect(bx, by, bw, bh, r);
      ctx.fill();
      ctx.stroke();
    } else {
      ctx.beginPath();
      ctx.roundRect(bx, by, bw, bh, r);
      ctx.fill();
      ctx.beginPath();
      ctx.roundRect(sx, sy, sw, sh, r);
      ctx.stroke();
    }
  } else {
    ctx.fillRect(bx, by, bw, bh);
    ctx.strokeRect(sx, sy, sw, sh);
  }
}

function getDefaultChartHeight(): number {
  if (typeof window === 'undefined') return 400;
  if (window.innerWidth <= 480) return 390;
  if (window.innerWidth <= 767) return 340;
  if (window.innerHeight <= 760) return 320;
  return 400;
}

function drawFittedAxisText(
  ctx: CanvasRenderingContext2D,
  text: string,
  x: number,
  y: number,
  maxWidth: number,
  baseFont: string,
  compactFont = canvasFont(9),
) {
  ctx.font = baseFont;
  if (ctx.measureText(text).width > maxWidth) {
    ctx.font = compactFont;
  }
  ctx.fillText(text, x, y, maxWidth);
}

export function formatAxisTimestamp(ms: number, interval: string): string {
  if (!Number.isFinite(ms) || ms <= 0) return '--';
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return '--';
  if (interval === '1d') {
    return `${String(d.getMonth() + 1).padStart(2, '0')}/${String(d.getDate()).padStart(2, '0')}`;
  }
  const hh = String(d.getHours()).padStart(2, '0');
  const mm = String(d.getMinutes()).padStart(2, '0');
  if (interval === '1h' || interval === '4h') {
    return `${String(d.getMonth() + 1).padStart(2, '0')}/${String(d.getDate()).padStart(2, '0')} ${hh}:${mm}`;
  }
  return `${hh}:${mm}`;
}

export function computeChartFrame(
  width: number,
  height: number,
  ohlcHudHeight = 0,
  extraTopPad = 0,
  extraBottomPad = 0,
) {
  const axisW = 72;
  const plotW = Math.max(120, width - axisW);
  const { candlePlotW, rightGutterW } = computeChartPlotGeometry(plotW);
  // Reserve dynamic top clearance while ensuring topPad + plotH + bottomBadgePad + volH + bottomPad never overflows height
  const baseTopPad = ohlcHudHeight > 0 ? 42 : width <= 480 ? 52 : 42;
  const bottomPad = 18;
  const hudFloor = ohlcHudHeight > 0 ? Math.ceil(ohlcHudHeight) + 10 : baseTopPad;
  const desiredTopPad = Math.max(baseTopPad, hudFloor) + Math.max(0, extraTopPad);
  const maxTopPad = Math.max(24, height - bottomPad - 130);
  const topPad = Math.min(desiredTopPad, maxTopPad);
  const remainingH = Math.max(120, height - topPad - bottomPad);
  const volH =
    remainingH < 210
      ? Math.max(36, Math.round(remainingH * 0.22))
      : width <= 480
        ? 56
        : 68;
  const maxExtraBottom = Math.max(0, remainingH - volH - 84);
  const bottomBadgePad = Math.min(Math.max(0, extraBottomPad), maxExtraBottom);
  const plotH = Math.max(84, remainingH - volH - bottomBadgePad);
  const plotBot = topPad + plotH;
  return {
    axisW,
    plotW,
    candlePlotW,
    rightGutterW,
    topPad,
    volH,
    plotH,
    plotBot,
    bottomBadgePad,
  };
}

export function computeChartScale({
  width,
  height,
  ohlcHudHeight = 0,
  aboveBadgeHeight = 0,
  belowBadgeHeight = 0,
  showResetBtn = false,
  visibleBars,
  showTraderOverlay,
  fitTraderOverlay,
  traderOverlayLines,
  scaleAnchorPrice,
  showLiqOverlay,
  fitAllLiqBands,
  liquidationBands,
  priceScaleFactor = 1,
  tickSize,
}: {
  width: number;
  height: number;
  ohlcHudHeight?: number;
  aboveBadgeHeight?: number;
  belowBadgeHeight?: number;
  showResetBtn?: boolean;
  visibleBars: KlineBar[];
  showTraderOverlay: boolean;
  fitTraderOverlay: boolean;
  traderOverlayLines: TraderOverlayLine[];
  scaleAnchorPrice: number;
  showLiqOverlay: boolean;
  fitAllLiqBands: boolean;
  liquidationBands: DerivativesOverview['liquidation_bands'];
  priceScaleFactor?: number;
  tickSize?: number;
}) {
  let minP = Number.POSITIVE_INFINITY;
  let maxP = Number.NEGATIVE_INFINITY;
  for (const bar of visibleBars) {
    if (Number.isFinite(bar.low) && bar.low > 0 && bar.low < minP) minP = bar.low;
    if (Number.isFinite(bar.high) && bar.high > 0 && bar.high > maxP) maxP = bar.high;
  }
  if (!Number.isFinite(minP) || !Number.isFinite(maxP) || minP <= 0 || maxP <= 0) {
    const anchor = Number.isFinite(scaleAnchorPrice) && scaleAnchorPrice > 0 ? scaleAnchorPrice : 1;
    minP = anchor * 0.99;
    maxP = anchor * 1.01;
  }

  if (showTraderOverlay) {
    const hasAnchor = Number.isFinite(scaleAnchorPrice) && scaleAnchorPrice > 0;
    for (const line of traderOverlayLines) {
      const entryPrice = line.pos.entry_price;
      if (
        Number.isFinite(entryPrice) &&
        entryPrice > 0 &&
        (fitTraderOverlay ||
          (hasAnchor && Math.abs(entryPrice - scaleAnchorPrice) / scaleAnchorPrice <= 0.15))
      ) {
        minP = Math.min(minP, entryPrice);
        maxP = Math.max(maxP, entryPrice);
      }
      const liqPrice = line.liqPrice;
      if (
        liqPrice !== null &&
        Number.isFinite(liqPrice) &&
        liqPrice > 0 &&
        (fitTraderOverlay ||
          (hasAnchor && Math.abs(liqPrice - scaleAnchorPrice) / scaleAnchorPrice <= 0.15))
      ) {
        minP = Math.min(minP, liqPrice);
        maxP = Math.max(maxP, liqPrice);
      }
    }
  }

  if (showLiqOverlay && fitAllLiqBands) {
    for (const band of liquidationBands) {
      if (Number.isFinite(band.band_low)) {
        minP = Math.min(minP, band.band_low);
      }
      if (Number.isFinite(band.band_high)) {
        maxP = Math.max(maxP, band.band_high);
      }
    }
  }

  const minTickSpan =
    Number.isFinite(tickSize) && (tickSize as number) > 0 ? (tickSize as number) * 4 : 0;
  const spanFloor = Math.max(maxP * 0.002, minTickSpan, Number.MIN_VALUE);
  const span = Math.max(maxP - minP, spanFloor);
  const clampedYScale =
    Number.isFinite(priceScaleFactor) && priceScaleFactor > 0
      ? Math.min(4, Math.max(0.25, priceScaleFactor))
      : 1;
  const midP = (maxP + minP) / 2;
  const halfSpan = (span * 0.58) / clampedYScale;
  const minPriceFloor =
    Number.isFinite(tickSize) && (tickSize as number) > 0
      ? (tickSize as number) * 0.1
      : Math.max(maxP * 1e-6, Number.MIN_VALUE);
  minP = Math.max(minPriceFloor, midP - halfSpan);
  maxP = Math.max(minP + spanFloor * 0.01, midP + halfSpan);

  const baseFrame = computeChartFrame(width, height, ohlcHudHeight);
  let hasAboveOut = false;
  let hasBelowOut = false;
  if (showTraderOverlay && traderOverlayLines.length > 0) {
    const basePriceToY = (p: number) =>
      baseFrame.topPad + ((maxP - p) / (maxP - minP)) * baseFrame.plotH;
    for (const line of traderOverlayLines) {
      const checkPrice = (p: number | null) => {
        if (p === null || !Number.isFinite(p) || p <= 0) return;
        const y = basePriceToY(p);
        if (y < baseFrame.topPad - 6) hasAboveOut = true;
        else if (y > baseFrame.plotBot + 6) hasBelowOut = true;
      };
      checkPrice(line.pos.entry_price);
      checkPrice(line.liqPrice);
    }
  }

  const badgeRowH = width <= 480 ? 38 : 28;
  const extraTop = hasAboveOut
    ? Math.max(badgeRowH, aboveBadgeHeight > 0 ? Math.ceil(aboveBadgeHeight) + 6 : 0)
    : 0;
  const fallbackBelowH = (hasBelowOut ? badgeRowH : 0) + (showResetBtn ? 28 : 0);
  const extraBottom =
    hasBelowOut || showResetBtn
      ? Math.max(fallbackBelowH, belowBadgeHeight > 0 ? Math.ceil(belowBadgeHeight) + 6 : 0)
      : 0;
  const {
    axisW,
    plotW,
    candlePlotW,
    rightGutterW,
    topPad,
    volH,
    plotH,
    plotBot,
    bottomBadgePad,
  } =
    extraTop > 0 || extraBottom > 0
      ? computeChartFrame(width, height, ohlcHudHeight, extraTop, extraBottom)
      : baseFrame;
  const priceToY = (p: number) => topPad + ((maxP - p) / (maxP - minP)) * plotH;
  const aboveBadgeTop = Math.max(baseFrame.topPad, topPad - extraTop + 2);

  return {
    axisW,
    plotW,
    candlePlotW,
    rightGutterW,
    topPad,
    volH,
    plotH,
    plotBot,
    bottomBadgePad,
    aboveBadgeTop,
    minP,
    maxP,
    priceToY,
  };
}

interface OrderBookColumnProps {
  activeSymbolNorm: string;
  symbolSpec: SymbolTradeSpec;
  bookStore: FuturesBookStore;
  depthMode: 'both' | 'bid' | 'ask';
  onChangeDepthMode: (mode: 'both' | 'bid' | 'ask') => void;
  tickMult: number;
  onChangeTickMult: (mult: number) => void;
  midTab: 'anomaly' | 'trades';
  onChangeMidTab: (tab: 'anomaly' | 'trades') => void;
  refPrice: number;
  priceChangePct: number | null;
  elfAnomalies: ElfAnomalyItem[];
  onNavigateData: (symbol?: string, targetTab?: 'dashboard' | 'rules') => void;
  onChangeSymbol: (symbol: string) => void;
  streamStale?: boolean;
  wsReconnecting?: boolean;
  wsLastError?: string | null;
  chartError?: string | null;
  isOffline?: boolean;
  onRefreshMarket?: () => void;
  onOpenNetworkSettings?: () => void;
}

const MemoOrderBookColumn = memo(function MemoOrderBookColumn({
  activeSymbolNorm,
  symbolSpec,
  bookStore,
  depthMode,
  onChangeDepthMode,
  tickMult,
  onChangeTickMult,
  midTab,
  onChangeMidTab,
  refPrice,
  priceChangePct,
  elfAnomalies,
  onNavigateData,
  onChangeSymbol,
  streamStale = false,
  wsReconnecting = false,
  wsLastError = null,
  chartError = null,
  isOffline = false,
  onRefreshMarket,
  onOpenNetworkSettings,
}: OrderBookColumnProps) {
  const bookState = useSyncExternalStore(
    bookStore.subscribe,
    bookStore.getState,
    bookStore.getState,
  );
  const depth =
    bookState.depthState && bookState.depthState.symbol === activeSymbolNorm
      ? bookState.depthState.depth
      : null;
  const recentTrades =
    bookState.tradesState.symbol === activeSymbolNorm
      ? bookState.tradesState.trades
      : EMPTY_TRADES;
  const aggTickStep = symbolSpec.tick_size * tickMult;
  const aggPricePrecision =
    tickMult === 1
      ? symbolSpec.price_precision
      : Math.min(symbolSpec.price_precision, decimalsFromStep(aggTickStep));
  const askRows = useMemo(
    () =>
      aggregateOrderBookLevels(
        depth?.asks ?? [],
        aggTickStep,
        true,
        depthMode === 'ask' ? 12 : 6,
      ).reverse(),
    [depth, aggTickStep, depthMode],
  );
  const bidRows = useMemo(
    () =>
      aggregateOrderBookLevels(
        depth?.bids ?? [],
        aggTickStep,
        false,
        depthMode === 'bid' ? 12 : 6,
      ),
    [depth, aggTickStep, depthMode],
  );
  const maxObTotal = useMemo(() => {
    let maxVal = 1e-9;
    for (const r of askRows) {
      if (Number.isFinite(r.total) && r.total > maxVal) maxVal = r.total;
    }
    for (const r of bidRows) {
      if (Number.isFinite(r.total) && r.total > maxVal) maxVal = r.total;
    }
    return maxVal;
  }, [askRows, bidRows]);
  const topAnomalies = useMemo(
    () =>
      sortElfAnomaliesDesc(elfAnomalies)
        .slice(0, 6)
        .map((item) => ({
          item,
          bullish: isElfItemBullish(item),
          timeText: formatTimeZh(item.timestamp_ms),
          targetSym: mapSymbolToUsdmChart(item.symbol) ?? item.symbol.toUpperCase(),
        })),
    [elfAnomalies],
  );
  const visibleTrades = useMemo(
    () =>
      recentTrades.slice(0, 14).map((tr) => ({
        tr,
        timeText: formatTimeZh(tr.timestamp_ms),
      })),
    [recentTrades],
  );

  const hasOrderBookRows = askRows.length > 0 || bidRows.length > 0;
  const showOrderBookError = Boolean(chartError) && !hasOrderBookRows;
  const showWsStatusBanner = isOffline || streamStale || wsReconnecting || Boolean(wsLastError);
  const [copiedPriceFeedback, setCopiedPriceFeedback] = useState<{
    price: string;
    ok: boolean;
  } | null>(null);
  const copyPriceTimerRef = useRef<number | null>(null);
  const copyPriceSeqRef = useRef(0);
  const obMountedRef = useRef(true);

  useEffect(() => {
    obMountedRef.current = true;
    return () => {
      obMountedRef.current = false;
      copyPriceSeqRef.current += 1;
      if (copyPriceTimerRef.current !== null) {
        window.clearTimeout(copyPriceTimerRef.current);
        copyPriceTimerRef.current = null;
      }
    };
  }, []);

  const handleCopyMarketPrice = useCallback(async (priceStr: string) => {
    if (!priceStr || priceStr === '--') return;
    if (copyPriceTimerRef.current !== null) {
      window.clearTimeout(copyPriceTimerRef.current);
      copyPriceTimerRef.current = null;
    }
    const seq = ++copyPriceSeqRef.current;
    const ok = await copyTextToClipboard(priceStr);
    if (!obMountedRef.current || seq !== copyPriceSeqRef.current) return;
    setCopiedPriceFeedback({ price: priceStr, ok });
    copyPriceTimerRef.current = window.setTimeout(() => {
      if (obMountedRef.current && seq === copyPriceSeqRef.current) {
        setCopiedPriceFeedback(null);
      }
    }, ok ? 1600 : 2400);
  }, []);

  return (
    <div className="mid-ob-col">
      <div className="f-panel" style={{ paddingBottom: 6 }}>
        <div
          style={{
            height: 34,
            padding: '0 12px',
            borderBottom: '1px solid var(--color-LineSubtle)',
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 6,
          }}
        >
          <span className="bn-pill-tab active">订单簿</span>
          {copiedPriceFeedback ? (
            <span
              role="status"
              className="num"
              style={{
                fontSize: 11,
                fontWeight: 600,
                color: copiedPriceFeedback.ok ? 'var(--color-Buy)' : 'var(--color-Sell)',
                whiteSpace: 'nowrap',
                overflow: 'hidden',
                textOverflow: 'ellipsis',
              }}
            >
              {copiedPriceFeedback.ok
                ? `已复制 ${copiedPriceFeedback.price}`
                : '复制失败，请手动复制'}
            </span>
          ) : (
            <span className="num" style={{ fontSize: 11, color: 'var(--color-TertiaryText)' }}>
              {activeSymbolNorm}
            </span>
          )}
        </div>
        {showWsStatusBanner && (
          <div
            role="status"
            data-testid="orderbook-ws-status-banner"
            style={{
              margin: '6px 8px 2px',
              padding: '4px 8px',
              borderRadius: 4,
              background: isOffline || wsLastError ? 'var(--color-DepthSellBg)' : 'rgba(252, 213, 53, 0.08)',
              border: `1px solid ${
                isOffline || wsLastError ? 'rgba(246, 70, 93, 0.35)' : 'rgba(252, 213, 53, 0.35)'
              }`,
              display: 'flex',
              flexDirection: 'column',
              gap: 3,
            }}
          >
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 6 }}>
              <span
                style={{
                  fontSize: 11,
                  fontWeight: 600,
                  color: isOffline || wsLastError ? 'var(--color-Sell)' : 'var(--color-PrimaryYellow)',
                }}
              >
                {isOffline
                  ? '本机已离线 · 盘口暂停'
                  : wsReconnecting
                    ? 'WS 重连中 · 盘口可能陈旧'
                    : '盘口实时流停流'}
              </span>
              {onRefreshMarket && (
                <button type="button" className="bn-tiny-btn" onClick={() => onRefreshMarket()}>
                  重拉
                </button>
              )}
            </div>
            {wsLastError && (
              <div
                style={{
                  fontSize: 10,
                  color: 'var(--color-SecondaryText)',
                  lineHeight: '14px',
                  wordBreak: 'break-word',
                }}
              >
                {wsLastError}
              </div>
            )}
          </div>
        )}
        <div
          style={{
            height: 30,
            padding: '0 12px',
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
          }}
        >
          <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
            <button
              type="button"
              aria-label="买卖盘双显"
              aria-pressed={depthMode === 'both'}
              onClick={() => onChangeDepthMode('both')}
              style={{
                background: 'none',
                border: 'none',
                cursor: 'pointer',
                opacity: depthMode === 'both' ? 1 : 0.45,
              }}
            >
              <DepthBothIcon />
            </button>
            <button
              type="button"
              aria-label="仅看买盘"
              aria-pressed={depthMode === 'bid'}
              onClick={() => onChangeDepthMode('bid')}
              style={{
                background: 'none',
                border: 'none',
                cursor: 'pointer',
                opacity: depthMode === 'bid' ? 1 : 0.45,
              }}
            >
              <DepthBidOnlyIcon />
            </button>
            <button
              type="button"
              aria-label="仅看卖盘"
              aria-pressed={depthMode === 'ask'}
              onClick={() => onChangeDepthMode('ask')}
              style={{
                background: 'none',
                border: 'none',
                cursor: 'pointer',
                opacity: depthMode === 'ask' ? 1 : 0.45,
              }}
            >
              <DepthAskOnlyIcon />
            </button>
          </div>
          <select
            aria-label="盘口聚合精度"
            className="num"
            value={tickMult}
            onChange={(e) => onChangeTickMult(Number(e.target.value))}
            style={{
              background: 'transparent',
              border: 'none',
              color: 'var(--color-PrimaryText)',
              fontSize: 11,
              fontWeight: 600,
            }}
          >
            {[1, 10, 100].map((m) => (
              <option key={m} value={m} style={{ background: 'var(--color-BasicBg)' }}>
                {formatFixed(
                  symbolSpec.tick_size * m,
                  m === 1
                    ? symbolSpec.price_precision
                    : Math.min(symbolSpec.price_precision, decimalsFromStep(symbolSpec.tick_size * m)),
                )}
              </option>
            ))}
          </select>
        </div>
        <div className="ob-row ob-head-row" style={{ color: 'var(--color-TertiaryText)', fontSize: 11 }}>
          <span title={`价格(${symbolSpec.quote_asset})`}>价格({symbolSpec.quote_asset})</span>
          <span style={{ textAlign: 'right' }} title={`数量(${symbolSpec.base_asset})`}>
            数量({symbolSpec.base_asset})
          </span>
          <span style={{ textAlign: 'right' }}>合计</span>
        </div>

        {depthMode !== 'bid' && !showOrderBookError && (
          <div className="num" aria-busy={askRows.length === 0 || undefined}>
            {askRows.length > 0
              ? askRows.map((row) => {
                  const priceStr = formatByPrecision(row.price, aggPricePrecision);
                  const qtyStr = formatSmartQty(row.qty, activeSymbolNorm, symbolSpec.quantity_precision);
                  const totalStr = formatSmartQty(row.total, activeSymbolNorm, symbolSpec.quantity_precision);
                  return (
                    <div
                      key={`ask-${row.price}`}
                      role="button"
                      tabIndex={0}
                      className="ob-row ob-row-interactive"
                      aria-label={`复制卖盘价格 ${priceStr}`}
                      title={`点击或按 Enter 复制卖盘价格 ${priceStr}`}
                      onClick={() => void handleCopyMarketPrice(priceStr)}
                      onKeyDown={(e) => {
                        if (isImeComposing(e) || hasModifierKey(e)) return;
                        if (e.key === 'Enter' || e.key === ' ') {
                          e.preventDefault();
                          void handleCopyMarketPrice(priceStr);
                        }
                      }}
                    >
                      <div
                        className="ob-bar"
                        style={{
                          width: `${Math.min(100, Math.max(0, (row.total / maxObTotal) * 100))}%`,
                          background: 'var(--color-DepthSellBg)',
                        }}
                      />
                      <span style={{ color: 'var(--color-Sell)', zIndex: 1 }} title={priceStr}>
                        {priceStr}
                      </span>
                      <span style={{ textAlign: 'right', zIndex: 1 }} title={qtyStr}>
                        {qtyStr}
                      </span>
                      <span style={{ textAlign: 'right', zIndex: 1 }} title={totalStr}>
                        {totalStr}
                      </span>
                    </div>
                  );
                })
              : Array.from({ length: depthMode === 'ask' ? 12 : 6 }, (_, idx) => (
                  <div key={`ask-skel-${idx}`} className="ob-row" aria-hidden="true">
                    <span className="ct-skeleton-line" style={{ width: '62%', height: 11 }} />
                    <span className="ct-skeleton-line" style={{ width: '54%', height: 11, justifySelf: 'end' }} />
                    <span className="ct-skeleton-line" style={{ width: '68%', height: 11, justifySelf: 'end' }} />
                  </div>
                ))}
          </div>
        )}

        <div
          className="num"
          style={{
            minHeight: 36,
            padding: '4px 12px',
            display: 'flex',
            alignItems: 'center',
            flexWrap: 'wrap',
            gap: 8,
            fontSize: 17,
            fontWeight: 700,
            color:
              refPrice > 0
                ? priceChangePct === null
                  ? 'var(--color-PrimaryText)'
                  : isDisplayNonNegative(priceChangePct, 2)
                    ? 'var(--color-Buy)'
                    : 'var(--color-Sell)'
                : 'var(--color-TertiaryText)',
          }}
        >
          {refPrice > 0 ? formatByPrecision(refPrice, symbolSpec.price_precision) : '--'}
          {askRows.length === 0 && bidRows.length === 0 && !showOrderBookError && (
            <span
              style={{
                fontSize: 11,
                fontWeight: 400,
                color: 'var(--color-TertiaryText)',
                marginLeft: 'auto',
                minWidth: 0,
              }}
            >
              等待 {activeSymbolNorm} 实时盘口深度...
            </span>
          )}
        </div>

        {showOrderBookError && (
          <div
            role="status"
            data-testid="orderbook-error-state"
            style={{
              margin: '6px 10px',
              padding: '10px',
              borderRadius: 6,
              background: 'var(--color-DepthSellBg)',
              border: '1px solid rgba(246, 70, 93, 0.3)',
              display: 'flex',
              flexDirection: 'column',
              gap: 8,
            }}
          >
            <div style={{ fontSize: 12, fontWeight: 600, color: 'var(--color-Sell)' }}>
              {activeSymbolNorm} 盘口深度加载失败
            </div>
            <div style={{ fontSize: 11, color: 'var(--color-SecondaryText)', lineHeight: '16px', wordBreak: 'break-word' }}>
              {chartError}
            </div>
            <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
              {onRefreshMarket && (
                <button type="button" className="bn-tiny-btn" onClick={() => onRefreshMarket()}>
                  重试盘口
                </button>
              )}
              {onOpenNetworkSettings && (
                <button type="button" className="bn-tiny-btn" onClick={() => onOpenNetworkSettings()}>
                  网络设置
                </button>
              )}
            </div>
          </div>
        )}

        {depthMode !== 'ask' && !showOrderBookError && (
          <div className="num" aria-busy={bidRows.length === 0 || undefined}>
            {bidRows.length > 0
              ? bidRows.map((row) => {
                  const priceStr = formatByPrecision(row.price, aggPricePrecision);
                  const qtyStr = formatSmartQty(row.qty, activeSymbolNorm, symbolSpec.quantity_precision);
                  const totalStr = formatSmartQty(row.total, activeSymbolNorm, symbolSpec.quantity_precision);
                  return (
                    <div
                      key={`bid-${row.price}`}
                      role="button"
                      tabIndex={0}
                      className="ob-row ob-row-interactive"
                      aria-label={`复制买盘价格 ${priceStr}`}
                      title={`点击或按 Enter 复制买盘价格 ${priceStr}`}
                      onClick={() => void handleCopyMarketPrice(priceStr)}
                      onKeyDown={(e) => {
                        if (isImeComposing(e) || hasModifierKey(e)) return;
                        if (e.key === 'Enter' || e.key === ' ') {
                          e.preventDefault();
                          void handleCopyMarketPrice(priceStr);
                        }
                      }}
                    >
                      <div
                        className="ob-bar"
                        style={{
                          width: `${Math.min(100, Math.max(0, (row.total / maxObTotal) * 100))}%`,
                          background: 'var(--color-DepthBuyBg)',
                        }}
                      />
                      <span style={{ color: 'var(--color-Buy)', zIndex: 1 }} title={priceStr}>
                        {priceStr}
                      </span>
                      <span style={{ textAlign: 'right', zIndex: 1 }} title={qtyStr}>
                        {qtyStr}
                      </span>
                      <span style={{ textAlign: 'right', zIndex: 1 }} title={totalStr}>
                        {totalStr}
                      </span>
                    </div>
                  );
                })
              : Array.from({ length: depthMode === 'bid' ? 12 : 6 }, (_, idx) => (
                  <div key={`bid-skel-${idx}`} className="ob-row" aria-hidden="true">
                    <span className="ct-skeleton-line" style={{ width: '62%', height: 11 }} />
                    <span className="ct-skeleton-line" style={{ width: '54%', height: 11, justifySelf: 'end' }} />
                    <span className="ct-skeleton-line" style={{ width: '68%', height: 11, justifySelf: 'end' }} />
                  </div>
                ))}
          </div>
        )}
      </div>

      {/* Bottom Middle Box: [市场异动 | 最新成交] */}
      <div className="f-panel" style={{ flex: 1, padding: '8px 12px', overflowY: 'auto' }}>
        <div
          style={{
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'center',
            marginBottom: 8,
            gap: 4,
          }}
        >
          <div role="tablist" aria-label="盘口动态切换" onKeyDown={handleTablistKeyDown} style={{ display: 'flex', gap: 4 }}>
            <button
              type="button"
              role="tab"
              aria-selected={midTab === 'anomaly'}
              tabIndex={midTab === 'anomaly' ? 0 : -1}
              className={`bn-pill-tab ${midTab === 'anomaly' ? 'active' : ''}`}
              onClick={() => onChangeMidTab('anomaly')}
            >
              市场异动
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={midTab === 'trades'}
              tabIndex={midTab === 'trades' ? 0 : -1}
              className={`bn-pill-tab ${midTab === 'trades' ? 'active' : ''}`}
              onClick={() => onChangeMidTab('trades')}
            >
              最新成交
            </button>
          </div>
          <button type="button" className="bn-tiny-btn" onClick={() => onNavigateData(activeSymbolNorm)}>
            全部异动
          </button>
        </div>

        {(isOffline || streamStale || wsReconnecting) && (
          <div
            role="status"
            style={{
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              gap: 6,
              padding: '4px 6px',
              marginBottom: 6,
              borderRadius: 4,
              background: 'rgba(252, 213, 53, 0.08)',
              border: '1px solid rgba(252, 213, 53, 0.35)',
            }}
          >
            <span style={{ fontSize: 11, color: 'var(--color-PrimaryYellow)' }}>
              行情已暂停/重连中
            </span>
            <button
              type="button"
              className="bn-tiny-btn"
              onClick={() => onRefreshMarket?.()}
            >
              重拉行情
            </button>
          </div>
        )}

        {midTab === 'anomaly' ? (
          <div className="num" style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
            {topAnomalies.map(({ item, bullish, timeText, targetSym }, idx) => (
              <button
                key={item.id}
                type="button"
                aria-label={`切换至第 ${idx + 1} 条市场异动K线`}
                onClick={() => onChangeSymbol(targetSym)}
                title={`点击切换至 ${targetSym} K线`}
                style={{
                  padding: '4px 6px',
                  borderRadius: 4,
                  background: 'var(--color-CardBg)',
                  border: '1px solid transparent',
                  textAlign: 'left',
                  cursor: 'pointer',
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 2,
                  width: '100%',
                }}
              >
                <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, width: '100%' }}>
                  <b style={{ color: bullish ? 'var(--color-Buy)' : 'var(--color-Sell)' }}>
                    {item.symbol}
                  </b>
                  <span style={{ color: 'var(--color-TertiaryText)' }}>{timeText}</span>
                </div>
                <div
                  style={{
                    fontSize: 11,
                    color: bullish ? 'var(--color-Buy)' : 'var(--color-Sell)',
                  }}
                >
                  {item.headline}
                </div>
              </button>
            ))}
            {topAnomalies.length === 0 && !(isOffline || streamStale || wsReconnecting) && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 6, padding: '4px 0' }}>
                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
                  <span>
                    <b>{activeSymbolNorm}</b> 实时异动扫描
                  </span>
                  <span
                    style={{
                      color: refPrice > 0 ? 'var(--color-Buy)' : 'var(--color-TertiaryText)',
                    }}
                  >
                    {refPrice > 0 ? '监控活跃' : '等待行情流...'}
                  </span>
                </div>
                <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: 1.4 }}>
                  默认触发条件：1m 急涨跌 / 鲸鱼大单 / 强平异动触发后自动上榜。
                </div>
                <div>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    onClick={() => onNavigateData(activeSymbolNorm, 'rules')}
                  >
                    配置异动阈值 / 设点位闹钟
                  </button>
                </div>
              </div>
            )}
          </div>
        ) : (
          <div className="num" style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
            <div
              className="ob-trade-row"
              style={{
                color: 'var(--color-TertiaryText)',
                paddingBottom: 2,
              }}
            >
              <span>价格</span>
              <span style={{ textAlign: 'right' }} title={`数量(${symbolSpec.base_asset})`}>
                数量({symbolSpec.base_asset})
              </span>
              <span style={{ textAlign: 'right' }}>时间</span>
            </div>
            {visibleTrades.map(({ tr, timeText }) => {
              const priceStr = formatByPrecision(tr.price, symbolSpec.price_precision);
              const qtyStr = formatSmartQty(tr.qty, activeSymbolNorm, symbolSpec.quantity_precision);
              return (
                <div
                  key={`${tr.id}-${tr.timestamp_ms}`}
                  role="button"
                  tabIndex={0}
                  className="ob-trade-row ob-row-interactive"
                  aria-label={`复制最新成交价格 ${priceStr}`}
                  title={`点击或按 Enter 复制最新成交价格 ${priceStr}`}
                  onClick={() => void handleCopyMarketPrice(priceStr)}
                  onKeyDown={(e) => {
                    if (isImeComposing(e) || hasModifierKey(e)) return;
                    if (e.key === 'Enter' || e.key === ' ') {
                      e.preventDefault();
                      void handleCopyMarketPrice(priceStr);
                    }
                  }}
                >
                  <span
                    style={{
                      color: tr.is_buyer_maker ? 'var(--color-Sell)' : 'var(--color-Buy)',
                    }}
                    title={priceStr}
                  >
                    {priceStr}
                  </span>
                  <span style={{ textAlign: 'right' }} title={qtyStr}>
                    {qtyStr}
                  </span>
                  <span style={{ textAlign: 'right', color: 'var(--color-TertiaryText)' }} title={timeText}>
                    {timeText}
                  </span>
                </div>
              );
            })}
            {visibleTrades.length === 0 && (
              <div style={{ color: 'var(--color-TertiaryText)', fontSize: 11 }}>
                等待 {activeSymbolNorm} 逐笔成交流...
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
});

interface CopySizerColumnProps {
  activeSymbolNorm: string;
  symbolSpec: SymbolTradeSpec;
  refPrice: number;
  benchTraderCandidates: { id: string; nickname: string; snap: TraderFullSnapshot; isWatched: boolean }[];
  activeBenchSnap: TraderFullSnapshot | undefined;
  isBenchWatched: boolean;
  onChangeBenchmarkTrader: (pid: string) => void;
  activeBenchSymPos: TraderPosition | undefined;
  activeBenchSymSummary: BenchmarkSymbolPositionSummary;
  isBenchInfiniteLev: boolean;
  rawBenchEffLev: number | null | undefined;
  benchmarkEffLev: number;
  symbolEffLev: number | null;
  capitalInput: string;
  onChangeCapitalInput: (val: string) => void;
  capitalValidationError: string | null;
  capitalNum: number;
  copyRatio: number;
  onChangeCopyRatio: (ratio: number) => void;
  stopLossPctInput: string;
  onChangeStopLossPctInput: (val: string) => void;
  stopLossValidationError: string | null;
  sizingResult: ReturnType<typeof calculateCopySizing>;
  entryDiffList: { pos: TraderPosition; eval: EntryPriceDiffEvaluation }[];
  storageWarning?: string | null;
  watchedCount: number;
  onNavigateCopy: () => void;
  onOpenDrawer: (tab?: 'notify' | 'network' | 'api') => void;
}

const MemoCopySizerColumn = memo(function MemoCopySizerColumn({
  activeSymbolNorm,
  symbolSpec,
  refPrice,
  benchTraderCandidates,
  activeBenchSnap,
  isBenchWatched,
  onChangeBenchmarkTrader,
  activeBenchSymPos,
  activeBenchSymSummary,
  isBenchInfiniteLev,
  rawBenchEffLev,
  benchmarkEffLev,
  symbolEffLev,
  capitalInput,
  onChangeCapitalInput,
  capitalValidationError,
  capitalNum,
  copyRatio,
  onChangeCopyRatio,
  stopLossPctInput,
  onChangeStopLossPctInput,
  stopLossValidationError,
  sizingResult,
  entryDiffList,
  storageWarning,
  watchedCount,
  onNavigateCopy,
  onOpenDrawer,
}: CopySizerColumnProps) {
  const [copyQtyState, setCopyQtyState] = useState<'idle' | 'copied' | 'failed'>('idle');
  const copiedQtyTimerRef = useRef<number | null>(null);
  const copyQtySeqRef = useRef(0);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      copyQtySeqRef.current += 1;
      if (copiedQtyTimerRef.current !== null) {
        window.clearTimeout(copiedQtyTimerRef.current);
        copiedQtyTimerRef.current = null;
      }
    };
  }, []);

  const isCoinM = coinMContractSizeUsd(activeSymbolNorm) !== null;
  const qtyUnitLabel = isCoinM ? '张' : symbolSpec.base_asset;
  const minNotionalUnitLabel = isCoinM ? 'USD' : (symbolSpec.quote_asset ?? '').trim() || 'USDT';

  const qtyDisplayDecimals = Math.min(
    20,
    Math.max(
      clampPrecision(symbolSpec.quantity_precision, 3, 20),
      decimalsFromStep(symbolSpec.step_size),
    ),
  );
  const hasSizingInputError = Boolean(capitalValidationError || stopLossValidationError);
  const suggestedQtyNumStr =
    !hasSizingInputError &&
    refPrice > 0 &&
    isFiniteNumber(sizingResult.suggested_qty) &&
    sizingResult.suggested_qty > 0
      ? formatFixed(sizingResult.suggested_qty, qtyDisplayDecimals)
      : null;

  const handleCopySuggestedQty = async () => {
    if (!suggestedQtyNumStr) return;
    if (copiedQtyTimerRef.current !== null) {
      window.clearTimeout(copiedQtyTimerRef.current);
      copiedQtyTimerRef.current = null;
    }
    const seq = ++copyQtySeqRef.current;
    const ok = await copyTextToClipboard(suggestedQtyNumStr);
    if (!mountedRef.current || seq !== copyQtySeqRef.current) return;
    setCopyQtyState(ok ? 'copied' : 'failed');
    if (copiedQtyTimerRef.current !== null) window.clearTimeout(copiedQtyTimerRef.current);
    copiedQtyTimerRef.current = window.setTimeout(() => {
      if (mountedRef.current && seq === copyQtySeqRef.current) {
        setCopyQtyState('idle');
      }
    }, ok ? 1800 : 2600);
  };

  return (
    <div
      className="f-panel copy-sizer-col"
      style={{ padding: '12px 14px', display: 'flex', flexDirection: 'column', gap: 10, minWidth: 0 }}
    >
      <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap' }}>
        {activeBenchSnap ? (
          <>
            <span
              className="micro-badge"
              style={{ height: 22, padding: '0 8px' }}
              title="币安带单统一按全仓保证金模式估算风险敞口"
            >
              全仓
            </span>
            <span
              className="micro-badge num"
              style={{ height: 22, padding: '0 8px' }}
              title={
                activeBenchSymSummary.isHedge && activeBenchSymSummary.netSide === 'Flat'
                  ? '该币种多空等量完全对冲（净敞口为 0），算仓已暂停推荐单向开仓'
                  : activeBenchSymSummary.legs.length > 1
                    ? '该币种存在多/空双向持仓，算仓已合并所有持仓腿名义敞口'
                    : activeBenchSymPos?.leverage
                      ? '带单员该币种面板杠杆（仅决定初始保证金占用，不等于真实账户风控杠杆）'
                      : '带单员当前无该币种固定面板杠杆，按全账户动态杠杆估算'
              }
            >
              {activeBenchSymSummary.legs.length > 1
                ? `双向持仓 (${activeBenchSymSummary.legs.length}腿)`
                : activeBenchSymPos?.leverage
                  ? `面板 ${activeBenchSymPos.leverage_inferred ? '~' : ''}${activeBenchSymPos.leverage}x`
                  : '动态'}
            </span>
          </>
        ) : (
          <span
            className="micro-badge"
            style={{ height: 22, padding: '0 8px' }}
            title="未绑定带单员，当前仅按 1.00x 演示测算"
          >
            演示估算 · 1.00x
          </span>
        )}
        <span
          className="micro-badge"
          style={{ height: 22, padding: '0 8px', gap: 4, color: 'var(--color-PrimaryYellow)' }}
        >
          <span>纯算仓辅助</span>
          <HelpTip
            label="纯算仓辅助"
            text="仅根据参考本金、跟单比例与实时行情计算建议开仓数量和止损风险额，不会自动下单或动用账户资金。"
            placement="left"
          />
        </span>
      </div>

      <div style={{ fontWeight: 700, fontSize: 13 }}>
        {activeSymbolNorm} 等比跟单仓位计算器
      </div>

      {benchTraderCandidates.length > 0 && (
        <div>
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 4 }}>
            <span style={{ color: 'var(--color-TertiaryText)' }}>对标带单员</span>
            {activeBenchSnap && !isBenchWatched && (
              <span
                className="micro-badge"
                style={{ color: 'var(--color-PrimaryYellow)', border: '1px solid var(--color-PrimaryYellow)' }}
              >
                示例对标（未监控）
              </span>
            )}
          </div>
          <select
            aria-label="对标带单员"
            className="ct-select num"
            title={
              activeBenchSnap
                ? `${activeBenchSnap.nickname}${!isBenchWatched ? ' [示例/未监控]' : ''} (保证金 ${formatCompactDollar(activeBenchSnap.margin_balance_usdt)})`
                : '选择对标带单员'
            }
            style={{ width: '100%', minWidth: 0, maxWidth: '100%', height: 34, fontSize: 12 }}
            value={activeBenchSnap?.portfolio_id ?? ''}
            onChange={(e) => onChangeBenchmarkTrader(e.target.value)}
          >
            {benchTraderCandidates.map((item) => (
              <option key={item.id} value={item.id}>
                {item.nickname}
                {!item.isWatched ? ' [示例/未监控]' : ''} (保证金 {formatCompactDollar(item.snap.margin_balance_usdt)})
              </option>
            ))}
          </select>
        </div>
      )}

      <div>
        <div style={{ color: 'var(--color-TertiaryText)', marginBottom: 4 }}>我的参考本金</div>
        <div className="bn-field num">
          <input
            aria-label="我的参考本金"
            aria-keyshortcuts="ArrowUp ArrowDown"
            title="支持 ↑/↓ 步进调节本金（按住 Shift 每次 ±1000）"
            maxLength={16}
            style={{ textAlign: 'right' }}
            value={capitalInput}
            onChange={(e) => onChangeCapitalInput(e.target.value)}
            onKeyDown={(e) => {
              if (isImeComposing(e) || e.ctrlKey || e.metaKey || e.altKey) return;
              if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
              e.preventDefault();
              e.stopPropagation();
              const parsed = parseStrictDecimal(stripThousandCommas(capitalInput));
              const cur = Number.isFinite(parsed) && parsed > 0 ? parsed : 1000;
              const step = e.shiftKey
                ? 1000
                : e.key === 'ArrowDown'
                  ? cur <= 100
                    ? 10
                    : 100
                  : cur < 100
                    ? 10
                    : 100;
              const delta = e.key === 'ArrowUp' ? step : -step;
              const next = Math.min(MAX_COPY_CAPITAL_USDT, Math.max(1, Math.round(cur + delta)));
              onChangeCapitalInput(String(next));
            }}
          />
          <span>USDT</span>
        </div>
        {capitalValidationError && (
          <div style={{ color: 'var(--color-Sell)', fontSize: 11, marginTop: 4 }}>
            {capitalValidationError}
          </div>
        )}
      </div>

      <div>
        <div style={{ display: 'flex', justifyContent: 'space-between', color: 'var(--color-TertiaryText)' }}>
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
            <span>跟单比例</span>
            <HelpTip
              label="跟单比例"
              text="按我的参考本金 × 跟单比例 × 带单员实际等效杠杆计算目标开仓名义价值（如 50% 表示按带单员仓位强度的一半跟随），并非保证金占本金百分比。"
              placement="left"
            />
          </span>
          <span className="num" style={{ color: 'var(--color-PrimaryText)' }}>
            {Math.round(copyRatio * 100)}%
          </span>
        </div>
        <div className="diamond-slider" role="group" aria-label="跟单比例档位">
          {[0.25, 0.5, 0.75, 1.0, 1.25].map((r, idx, stops) => (
            <button
              key={r}
              type="button"
              aria-label={`跟单比例 ${Math.round(r * 100)}%`}
              aria-pressed={Math.abs(copyRatio - r) < 1e-6}
              aria-keyshortcuts="ArrowLeft ArrowRight ArrowUp ArrowDown Home End"
              className={`d-stop ${copyRatio >= r ? 'active' : ''}`}
              onClick={() => onChangeCopyRatio(r)}
              onKeyDown={(e) => {
                if (isImeComposing(e) || hasModifierKey(e)) return;
                let nextIdx: number | null = null;
                if (e.key === 'ArrowLeft' || e.key === 'ArrowDown') {
                  nextIdx = Math.max(0, idx - 1);
                } else if (e.key === 'ArrowRight' || e.key === 'ArrowUp') {
                  nextIdx = Math.min(stops.length - 1, idx + 1);
                } else if (e.key === 'Home') {
                  nextIdx = 0;
                } else if (e.key === 'End') {
                  nextIdx = stops.length - 1;
                }
                if (nextIdx === null) return;
                e.preventDefault();
                e.stopPropagation();
                onChangeCopyRatio(stops[nextIdx]);
                const buttons = e.currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>('.d-stop');
                buttons?.[nextIdx]?.focus();
              }}
            />
          ))}
        </div>
        <div className="diamond-slider-ticks num" aria-hidden="true">
          {[0.25, 0.5, 0.75, 1.0, 1.25].map((r) => (
            <span
              key={r}
              className={Math.abs(copyRatio - r) < 1e-6 ? 'active' : undefined}
            >
              {Math.round(r * 100)}%
            </span>
          ))}
        </div>
      </div>

      <div>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', color: 'var(--color-TertiaryText)', marginBottom: 4 }}>
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
            <span>止损幅度假设</span>
            <HelpTip
              label="价格反向止损幅度"
              text="指合约价格反向波动的止损百分比（非总本金亏损比例）。例如 10x 杠杆下价格止损 2%，对应占用保证金亏损约 20%；系统按「折合名义价值 × 止损幅度」估算止损风险额。"
              placement="left"
            />
          </span>
          <span style={{ fontSize: 11 }}>按价格波动估算</span>
        </div>
        <div className="bn-field num" style={{ height: 34 }}>
          <input
            aria-label="止损幅度假设"
            aria-keyshortcuts="ArrowUp ArrowDown"
            title="支持 ↑/↓ 以 0.5% 精调步进（按住 Shift 每次 ±5%）"
            maxLength={8}
            style={{ textAlign: 'right' }}
            value={stopLossPctInput}
            onChange={(e) => onChangeStopLossPctInput(e.target.value)}
            onKeyDown={(e) => {
              if (isImeComposing(e) || e.ctrlKey || e.metaKey || e.altKey) return;
              if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
              e.preventDefault();
              e.stopPropagation();
              const parsed = parseStrictDecimal(stopLossPctInput);
              const cur = Number.isFinite(parsed) && parsed >= 0 ? parsed : 2;
              const step = e.shiftKey ? 5 : 0.5;
              const delta = e.key === 'ArrowUp' ? step : -step;
              const next = Math.min(
                MAX_STOP_LOSS_PCT,
                Math.max(0, Number((cur + delta).toFixed(2))),
              );
              onChangeStopLossPctInput(String(next));
            }}
          />
          <span>%</span>
        </div>
        {stopLossValidationError && (
          <div style={{ color: 'var(--color-Sell)', fontSize: 11, marginTop: 4 }}>
            {stopLossValidationError}
          </div>
        )}
      </div>

      <div
        className="num"
        style={{
          background: 'var(--color-CardBg)',
          borderRadius: 8,
          padding: 12,
          display: 'flex',
          flexDirection: 'column',
          gap: 7,
        }}
      >
        <div className="f-sizer-row">
          <span className="f-sizer-label">带单员保证金余额</span>
          <span style={{ marginLeft: 'auto', textAlign: 'right', minWidth: 0, maxWidth: '100%', overflowWrap: 'anywhere', wordBreak: 'break-word' }}>
            {activeBenchSnap && isFiniteNumber(activeBenchSnap.margin_balance_usdt)
              ? `${formatLocaleNumber(activeBenchSnap.margin_balance_usdt, { maximumFractionDigits: 2 })} USDT`
              : '--'}
          </span>
        </div>
        <div className="f-sizer-row">
          <span className="f-sizer-label">
            <span>全账户动态杠杆</span>
            <HelpTip
              label="全账户动态杠杆"
              text="带单员全账户所有持仓名义价值合计 ÷ 动态保证金权益；单币算仓以该币种实际持仓占比为准，未持仓该币时回退按此倍数估算。"
              placement="left"
            />
          </span>
          {activeBenchSnap ? (
            isBenchInfiniteLev ? (
              <b style={{ color: 'var(--color-Sell)', flexShrink: 0, whiteSpace: 'nowrap', marginLeft: 'auto' }}>高危 (∞)</b>
            ) : isFiniteNumber(rawBenchEffLev) && rawBenchEffLev > 0 ? (
              <b
                style={{
                  color: rawBenchEffLev >= 10 ? 'var(--color-Sell)' : 'var(--color-Buy)',
                  flexShrink: 0,
                  whiteSpace: 'nowrap',
                  marginLeft: 'auto',
                }}
              >
                ~{formatFixed(rawBenchEffLev, 2)}x
              </b>
            ) : (
              <span style={{ color: 'var(--color-TertiaryText)', fontSize: 11, marginLeft: 'auto', textAlign: 'right', minWidth: 0, maxWidth: '100%', overflowWrap: 'anywhere', wordBreak: 'break-word' }}>0.00x (当前空仓，暂不开仓)</span>
            )
          ) : (
            <span style={{ color: 'var(--color-TertiaryText)', fontSize: 11, marginLeft: 'auto', textAlign: 'right', minWidth: 0, maxWidth: '100%', overflowWrap: 'anywhere', wordBreak: 'break-word' }}>未选带单员 (按 1.00x 估算)</span>
          )}
        </div>
        {activeBenchSymPos && isFiniteNumber(symbolEffLev) && symbolEffLev > 0 && (
          <div className="f-sizer-row">
            <span className="f-sizer-label">
              <span>本币等效杠杆</span>
              <HelpTip
                label="本币等效杠杆"
                text="当前单币持仓名义价值 ÷ 带单员保证金余额；右侧同时列出按跟单比例折算后的实际开仓倍数（折合名义价值 ÷ 我的参考本金）。"
                placement="left"
              />
            </span>
            <span style={{ marginLeft: 'auto', textAlign: 'right', minWidth: 0, maxWidth: '100%', overflowWrap: 'anywhere', wordBreak: 'break-word' }}>
              <b style={{ color: 'var(--color-PrimaryYellow)' }}>{formatFixed(symbolEffLev, 2)}x</b>
              {!hasSizingInputError && capitalNum > 0 && (
                <span style={{ color: 'var(--color-SecondaryText)', marginLeft: 4 }}>
                  (实开 {formatFixed(sizingResult.effective_ratio_leverage, 2)}x)
                </span>
              )}
            </span>
          </div>
        )}
        {activeBenchSymPos &&
          symbolEffLev === null &&
          activeBenchSnap &&
          activeBenchSnap.margin_balance_usdt > 0 &&
          activeBenchSnap.margin_balance_usdt <= 0.01 && (
            <div
              style={{
                fontSize: 11,
                lineHeight: '16px',
                color: 'var(--color-Sell)',
                background: 'var(--color-BasicBg)',
                border: '1px solid var(--color-Line)',
                borderRadius: 6,
                padding: '6px 8px',
              }}
            >
              该带单员持仓中但保证金余额 ≤ 0.01 USDT（纯浮盈/零净值高危 ∞ 状态），算仓已按 1.00x 保守估算，请谨慎核对爆仓风险
            </div>
          )}
        {activeBenchSymSummary.isHedge && (
          <div
            style={{
              fontSize: 11,
              lineHeight: '16px',
              color: 'var(--color-PrimaryYellow)',
              background: 'var(--color-BasicBg)',
              border: '1px solid var(--color-Line)',
              borderRadius: 6,
              padding: '6px 8px',
            }}
          >
            {activeSymbolNorm} 存在双向持仓：总名义敞口{' '}
            {isFiniteNumber(activeBenchSymSummary.grossNotionalUsdt)
              ? `${formatLocaleNumber(activeBenchSymSummary.grossNotionalUsdt, { maximumFractionDigits: 2 })} ${minNotionalUnitLabel}`
              : '--'}
            {' · '}净敞口{' '}
            {isFiniteNumber(activeBenchSymSummary.netNotionalUsdt)
              ? `${formatLocaleNumber(activeBenchSymSummary.netNotionalUsdt, { maximumFractionDigits: 2 })} ${minNotionalUnitLabel}`
              : '--'}
            （
            {activeBenchSymSummary.netSide === 'Flat'
              ? '完全对冲'
              : activeBenchSymSummary.netSide === 'Long'
                ? '净偏多'
                : '净偏空'}
            ）
          </div>
        )}
        {activeBenchSnap &&
          !activeBenchSymPos &&
          (isBenchInfiniteLev ||
            benchmarkEffLev > 0 ||
            !sizingResult.warning?.includes('空仓')) && (
          <div
            style={{
              fontSize: 11,
              lineHeight: '16px',
              color: isBenchInfiniteLev ? 'var(--color-Sell)' : 'var(--color-PrimaryYellow)',
              background: 'var(--color-BasicBg)',
              border: '1px solid var(--color-Line)',
              borderRadius: 6,
              padding: '6px 8px',
            }}
          >
            该带单员当前无 {activeSymbolNorm} 持仓；
            {isBenchInfiniteLev
              ? '当前账户为纯浮盈/零净值高危状态 (∞)，算仓按 1.00x 保守估算，请谨慎核对爆仓风险'
              : benchmarkEffLev > 0
                ? `以下按其全账户总有效杠杆 (~${formatFixed(benchmarkEffLev, 2)}x) 推算，非 ${activeSymbolNorm} 实盘仓位`
                : '当前账户总有效杠杆为 0.00x（空仓），暂不建议跟随开仓'}
          </div>
        )}
        {!activeBenchSnap && (
          <div
            style={{
              fontSize: 11,
              lineHeight: '16px',
              color: 'var(--color-SecondaryText)',
              background: 'var(--color-BasicBg)',
              border: '1px solid var(--color-Line)',
              borderRadius: 6,
              padding: '6px 8px',
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              gap: 6,
            }}
          >
            <span>
              {watchedCount === 0
                ? '未对标带单员（演示估算）：当前仅按参考本金 × 跟单比例 × 1.00x 测算'
                : '未选定对标带单员：当前仅按参考本金 × 跟单比例估算'}
            </span>
            <button
              type="button"
              className="bn-tiny-btn"
              style={{ color: 'var(--color-PrimaryYellow)', flexShrink: 0 }}
              onClick={onNavigateCopy}
            >
              {watchedCount === 0 ? '去添加带单员' : '去选带单员'}
            </button>
          </div>
        )}
        <div className="f-sizer-row" style={{ gap: '4px 8px' }}>
          <span className="f-sizer-label">建议开仓数量</span>
          {!activeBenchSnap && <span className="micro-badge">演示估算</span>}
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, marginLeft: 'auto', minWidth: 0, maxWidth: '100%', flexWrap: 'wrap', justifyContent: 'flex-end' }}>
            <b style={{ color: 'var(--color-PrimaryYellow)', fontSize: 13, textAlign: 'right', minWidth: 0, maxWidth: '100%', overflowWrap: 'anywhere', wordBreak: 'break-word' }}>
              {suggestedQtyNumStr ? `${suggestedQtyNumStr} ${qtyUnitLabel}` : '--'}
            </b>
            {suggestedQtyNumStr && (
              <button
                type="button"
                className="bn-tiny-btn"
                aria-label="复制建议开仓数量"
                title={copyQtyState === 'failed' ? '无法访问剪贴板，请手动选中数量复制' : '复制建议开仓数量'}
                style={copyQtyState === 'failed' ? { color: 'var(--color-Sell)', borderColor: 'var(--color-Sell)' } : undefined}
                onClick={() => void handleCopySuggestedQty()}
              >
                {copyQtyState === 'copied' ? '已复制' : copyQtyState === 'failed' ? '复制失败' : '复制'}
              </button>
            )}
          </span>
        </div>
        <div className="f-sizer-row" style={{ gap: '4px 8px' }}>
          <span className="f-sizer-label">折合名义价值</span>
          <span style={{ marginLeft: 'auto', textAlign: 'right', minWidth: 0, maxWidth: '100%', overflowWrap: 'anywhere', wordBreak: 'break-word' }}>
            {!hasSizingInputError && isFiniteNumber(sizingResult.suggested_notional_usdt)
              ? `${formatLocaleNumber(sizingResult.suggested_notional_usdt, {
                  maximumFractionDigits: 2,
                })} ${minNotionalUnitLabel}`
              : '--'}
          </span>
        </div>
        <div className="f-sizer-row" style={{ gap: '4px 8px' }}>
          <span className="f-sizer-label">止损风险额</span>
          {(() => {
            const hasRisk =
              !hasSizingInputError &&
              isFiniteNumber(sizingResult.stop_loss_risk_usdt) &&
              !isDisplayZero(sizingResult.stop_loss_risk_usdt, 2) &&
              sizingResult.stop_loss_risk_usdt > 0;
            return (
              <b
                style={{
                  color: hasRisk ? 'var(--color-Sell)' : 'var(--color-SecondaryText)',
                  marginLeft: 'auto',
                  textAlign: 'right',
                  minWidth: 0,
                  maxWidth: '100%',
                  overflowWrap: 'anywhere',
                  wordBreak: 'break-word',
                }}
              >
                {!hasSizingInputError &&
                isFiniteNumber(sizingResult.stop_loss_risk_usdt) &&
                isFiniteNumber(sizingResult.stop_loss_capital_pct)
                  ? `${hasRisk ? '-' : ''}${formatLocaleNumber(sizingResult.stop_loss_risk_usdt, {
                      maximumFractionDigits: 2,
                    })} USDT (占本金 ${formatFixed(sizingResult.stop_loss_capital_pct, 2)}%)`
                  : '--'}
              </b>
            );
          })()}
        </div>
        {entryDiffList.map(({ pos, eval: diff }, idx) => (
          <div className="f-sizer-row" key={`${pos.symbol}-${pos.side}-${idx}`} style={{ gap: '4px 8px' }}>
            <span className="f-sizer-label">
              <span>
                距带单均价 ({pos.side === 'Long' ? '多' : '空'}{' '}
                {formatByPrecision(pos.entry_price, symbolSpec.price_precision)})
              </span>
              <HelpTip
                label="距带单均价"
                text="当前行情价相对带单员开仓均价的偏离百分比（正值代表现价高于均价，负值代表现价低于均价）：做多时负值更优（买得更便宜），做空时正值更优（卖得更高）。"
                placement="left"
              />
            </span>
            <span
              style={{
                color:
                  diff.verdict === 'favorable'
                    ? 'var(--color-Buy)'
                    : diff.verdict === 'chase'
                      ? 'var(--color-Sell)'
                      : 'var(--color-SecondaryText)',
                marginLeft: 'auto',
                textAlign: 'right',
                minWidth: 0,
                maxWidth: '100%',
                overflowWrap: 'anywhere',
                wordBreak: 'break-word',
              }}
            >
              {diff.verdict === 'flat'
                ? '持平均价 0.00%'
                : `${diff.label} ${formatSignedPct(diff.raw_diff_pct, 2)}`}
            </span>
          </div>
        ))}
        <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)' }}>
          合约精度: 步长 {symbolSpec.step_size} {qtyUnitLabel} · 最小额 {symbolSpec.min_notional} {minNotionalUnitLabel}
        </div>
      </div>

      {sizingResult.warning && (
        <div
          role="alert"
          style={{
            padding: '8px 10px',
            borderRadius: 6,
            background: 'var(--color-DepthSellBg)',
            border: '1px solid var(--color-Sell)',
            color: 'var(--color-Sell)',
            fontSize: 11,
            lineHeight: '16px',
          }}
        >
          {sizingResult.warning}
        </div>
      )}

      {storageWarning && (
        <div
          role="alert"
          data-testid="copy-sizer-storage-warning"
          style={{
            padding: '8px 10px',
            borderRadius: 6,
            background: 'rgba(240, 185, 11, 0.12)',
            border: '1px solid rgba(240, 185, 11, 0.35)',
            color: 'var(--color-PrimaryYellow)',
            fontSize: 11,
            lineHeight: '16px',
          }}
        >
          {storageWarning}
        </div>
      )}

      {watchedCount === 0 ? (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          <button
            type="button"
            className="bn-btn-yellow"
            style={{ width: '100%', height: 36 }}
            onClick={onNavigateCopy}
          >
            第一步：前往跟单交易添加监控
          </button>
          <button
            type="button"
            className="bn-btn-gray"
            style={{ width: '100%', height: 34 }}
            onClick={() => onOpenDrawer('notify')}
          >
            配置飞书 / 微信 / 语音电话直呼
          </button>
        </div>
      ) : (
        <button
          type="button"
          className="bn-btn-yellow"
          style={{ width: '100%', height: 36 }}
          onClick={() => onOpenDrawer('notify')}
        >
          配置飞书 / 微信 / 语音电话直呼
        </button>
      )}
    </div>
  );
});

interface WatchedPositionRow {
  portfolioId: string;
  nickname: string;
  effectiveLev: number | null;
  pos: TraderPosition;
}

interface FuturesBottomPanelProps {
  bottomPanelRef: RefObject<HTMLDivElement | null>;
  bottomTab: 'watched_positions' | 'alerts' | 'personal_compare';
  onChangeBottomTab: (tab: 'watched_positions' | 'alerts' | 'personal_compare') => void;
  allWatchedPositions: WatchedPositionRow[];
  watchedTradersCount: number;
  alertHistory: StoredAlertRecord[];
  popupEnabled: boolean;
  personalReadonlyApiEnabled: boolean;
  comparisonReport: PositionComparisonReport | null;
  compareError: string | null;
  comparingPersonal: boolean;
  hasTargetComparePid: boolean;
  activeBenchNickname: string | null;
  copyRatio: number;
  onRunPersonalComparison: () => void;
  onChangeSymbol: (symbol: string) => void;
  onChangeBenchmarkTrader: (portfolioId: string) => void;
  onNavigateCopy: () => void;
  onOpenDrawer: (tab?: 'notify' | 'network' | 'api') => void;
}

const MemoFuturesBottomPanel = memo(function MemoFuturesBottomPanel({
  bottomPanelRef,
  bottomTab,
  onChangeBottomTab,
  allWatchedPositions,
  watchedTradersCount,
  alertHistory,
  popupEnabled,
  personalReadonlyApiEnabled,
  comparisonReport,
  compareError,
  comparingPersonal,
  hasTargetComparePid,
  activeBenchNickname,
  copyRatio,
  onRunPersonalComparison,
  onChangeSymbol,
  onChangeBenchmarkTrader,
  onNavigateCopy,
  onOpenDrawer,
}: FuturesBottomPanelProps) {
  const [personalCompareResetSeq, setPersonalCompareResetSeq] = useState(0);
  return (
    <div ref={bottomPanelRef} className="f-panel f-bottom-panel" style={{ minHeight: 150 }}>
      <div
        role="tablist"
        aria-label="合约工作台底部面板"
        onKeyDown={handleTablistKeyDown}
        style={{
          minHeight: 36,
          padding: '4px 12px',
          borderBottom: '1px solid var(--color-LineSubtle)',
          display: 'flex',
          alignItems: 'center',
          gap: 8,
          flexWrap: 'wrap',
        }}
      >
        <button
          type="button"
          role="tab"
          aria-selected={bottomTab === 'watched_positions'}
          tabIndex={bottomTab === 'watched_positions' ? 0 : -1}
          className={`bn-pill-tab num ${bottomTab === 'watched_positions' ? 'active' : ''}`}
          onClick={() => onChangeBottomTab('watched_positions')}
        >
          监控带单持仓 ({allWatchedPositions.length})
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={bottomTab === 'alerts'}
          tabIndex={bottomTab === 'alerts' ? 0 : -1}
          className={`bn-pill-tab num ${bottomTab === 'alerts' ? 'active' : ''}`}
          onClick={() => onChangeBottomTab('alerts')}
        >
          最近信号与电话触发日志 ({alertHistory.length})
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={bottomTab === 'personal_compare'}
          tabIndex={bottomTab === 'personal_compare' ? 0 : -1}
          className={`bn-pill-tab num ${bottomTab === 'personal_compare' ? 'active' : ''}`}
          onClick={() => onChangeBottomTab('personal_compare')}
        >
          个人仓位对照
          {!personalReadonlyApiEnabled
            ? ' (未启用)'
            : comparisonReport
              ? ` (${comparisonReport.warning_count > 0 ? `${comparisonReport.warning_count}偏差` : '已对齐'})`
              : ''}
        </button>
      </div>
      {bottomTab === 'alerts' && (
        alertHistory.length === 0 ? (
          <div style={{ padding: 12 }}>
            <div
              style={{
                background: 'var(--color-CardBg)',
                border: '1px solid var(--color-Line)',
                borderRadius: 8,
                padding: 14,
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 12,
                flexWrap: 'wrap',
              }}
            >
              <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                <b style={{ fontSize: 13 }}>暂无信号与电话触发记录</b>
                <span style={{ color: 'var(--color-SecondaryText)', fontSize: 12 }}>
                  先在「跟单交易」添加监控带单员，并在「系统设置」配置微信、飞书或语音电话；触发开平仓或异动时会自动记录于此。
                </span>
              </div>
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                <button type="button" className="bn-btn-yellow" onClick={onNavigateCopy}>
                  前往跟单大厅添加监控
                </button>
                <button type="button" className="bn-btn-gray" onClick={() => onOpenDrawer('notify')}>
                  打开通知配置
                </button>
              </div>
            </div>
          </div>
        ) : (
          <div className="bn-table-scroll">
            <table className="bn-tbl num">
              <thead>
                <tr>
                  <th>时间</th>
                  <th>标的</th>
                  <th>事件标题</th>
                  <th>摘要</th>
                  <th>已投递通道</th>
                </tr>
              </thead>
              <tbody>
                {alertHistory.map((item) => {
                  const symTarget = item.event.symbol
                    ? (mapSymbolToUsdmChart(item.event.symbol) ?? item.event.symbol.toUpperCase())
                    : null;
                  return (
                    <tr
                      key={item.event.id}
                      {...(symTarget
                        ? interactiveRowProps(`切换至 ${symTarget} K线`, () => onChangeSymbol(symTarget))
                        : {})}
                    >
                      <td style={{ whiteSpace: 'nowrap' }}>{formatTimeZh(item.event.timestamp_ms)}</td>
                      <td style={{ whiteSpace: 'nowrap' }}>
                        <b>{item.event.symbol ?? '系统'}</b>
                      </td>
                      <td style={{ color: 'var(--color-PrimaryYellow)', fontWeight: 600 }}>
                        {item.event.title}
                      </td>
                      <td>{item.event.summary}</td>
                      <td style={{ whiteSpace: 'nowrap' }}>{formatDeliveredChannelsZh(item.delivered_channels, popupEnabled)}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )
      )}

      {bottomTab === 'watched_positions' && (
        allWatchedPositions.length === 0 ? (
          <div style={{ padding: 12 }}>
            <div
              style={{
                background: 'var(--color-CardBg)',
                border: '1px solid var(--color-Line)',
                borderRadius: 8,
                padding: 14,
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 12,
                flexWrap: 'wrap',
              }}
            >
              <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                <b style={{ fontSize: 13 }}>
                  {watchedTradersCount === 0
                    ? '暂未添加监控带单员'
                    : `已监控 ${watchedTradersCount} 位带单员，当前暂无持仓`}
                </b>
                <span style={{ color: 'var(--color-SecondaryText)', fontSize: 12 }}>
                  {watchedTradersCount === 0
                    ? '前往「跟单交易」将带单员加入重点监控后，本表会实时汇总其公开与穿透持仓，并在开平仓时毫秒级提醒。'
                    : '当前监控的带单员暂无未平仓合约，可前往「跟单交易」查看更多带单员或查看历史操作。'}
                </span>
              </div>
              <button type="button" className="bn-btn-yellow" onClick={onNavigateCopy}>
                前往跟单交易添加监控
              </button>
            </div>
          </div>
        ) : (
          <div className="bn-table-scroll">
            <table className="bn-tbl num">
              <thead>
                <tr>
                  <th>带单员</th>
                  <th>合约</th>
                  <th>
                    <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                      <span>方向 · 面板杠杆</span>
                      <HelpTip
                        label="方向 · 面板杠杆"
                        text="面板杠杆仅决定初始保证金占用，不等于账户真实风控杠杆；数字前带 ~ 波浪号表示带单员隐藏了配置，该倍数为反推估算。"
                      />
                    </span>
                  </th>
                  <th className="num-col">持仓数量</th>
                  <th className="num-col">开仓均价</th>
                  <th className="num-col">标记价格</th>
                  <th className="num-col">
                    <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                      <span>未实现盈亏 (保证金回报率)</span>
                      <HelpTip
                        label="未实现盈亏 (保证金回报率)"
                        text="按当前标记价格估算的浮动盈亏金额；括号内百分比按面板杠杆占用保证金计算（未返回面板杠杆的全仓持仓按默认 10x 估算），面板杠杆越高百分比越放大，不代表真实账户总收益率。"
                      />
                    </span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {allWatchedPositions.map((row) => {
                  const targetSym = mapSymbolToUsdmChart(row.pos.symbol) ?? row.pos.symbol.toUpperCase();
                  return (
                    <tr
                      key={`${row.portfolioId}-${row.pos.symbol}-${row.pos.side}`}
                      className="bn-tbl-row-clickable"
                      onClick={() => {
                        onChangeSymbol(targetSym);
                        onChangeBenchmarkTrader(row.portfolioId);
                      }}
                    >
                      <td style={{ fontWeight: 600, whiteSpace: 'nowrap', maxWidth: 160 }}>
                        <button
                          type="button"
                          className="ar-sym-btn"
                          title={row.nickname}
                          aria-label={`切换至 ${targetSym} 并对标 ${row.nickname}`}
                          style={{
                            maxWidth: '100%',
                            minWidth: 24,
                            overflow: 'hidden',
                            textOverflow: 'ellipsis',
                            whiteSpace: 'nowrap',
                            display: 'block',
                            textAlign: 'left',
                            padding: '3px 0',
                            margin: '-3px 0',
                          }}
                          onClick={(ev) => {
                            ev.stopPropagation();
                            onChangeSymbol(targetSym);
                            onChangeBenchmarkTrader(row.portfolioId);
                          }}
                        >
                          {row.nickname}
                        </button>
                      </td>
                      <td style={{ whiteSpace: 'nowrap' }}>
                        <b>{row.pos.symbol}</b>{' '}
                        {row.pos.is_hidden_penetrated && (
                          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                            <span className="bn-badge-tag">隐藏已穿透</span>
                            <HelpTip
                              label="隐藏已穿透"
                              text="带单员关闭了公开持仓展示；本终端通过回放近 60 天历史成交反推当前移动开仓均价（不含已平仓历史均价污染；若为超过 60 天未全平的老仓，均价与数量仅反映近 60 天窗口内重放结果）。"
                            />
                          </span>
                        )}
                      </td>
                      <td
                        style={{
                          whiteSpace: 'nowrap',
                          color: row.pos.side === 'Long' ? 'var(--color-Buy)' : 'var(--color-Sell)',
                          fontWeight: 600,
                        }}
                      >
                        {row.pos.side === 'Long' ? '做多' : '做空'}{' '}
                        {row.pos.leverage ? (
                          `${row.pos.leverage_inferred ? '~' : ''}${row.pos.leverage}x`
                        ) : (
                          <span title="全仓模式未返回面板杠杆，保证金回报率按默认 10x 估算">
                            全仓 (按10x估回报率)
                          </span>
                        )}
                      </td>
                      <td
                        className="num-col"
                        style={{
                          whiteSpace: 'nowrap',
                          color: row.pos.side === 'Long' ? 'var(--color-Buy)' : 'var(--color-Sell)',
                        }}
                      >
                        {row.pos.side === 'Long' ? '+' : '-'}
                        {formatSmartQty(row.pos.qty, row.pos.symbol)}
                      </td>
                      <td className="num-col" style={{ whiteSpace: 'nowrap' }}>
                        {formatSmartPrice(row.pos.entry_price, undefined, row.pos.symbol)}
                      </td>
                      <td className="num-col" style={{ whiteSpace: 'nowrap' }}>
                        {formatSmartPrice(row.pos.mark_price, undefined, row.pos.symbol)}
                      </td>
                      {(() => {
                        const pnlTone = getSignedDisplayTone(
                          row.pos.unrealized_pnl,
                          2,
                          row.pos.roe_pct,
                          2,
                        );
                        return (
                          <td
                            className="num-col"
                            style={{
                              whiteSpace: 'nowrap',
                              color: pnlTone.color,
                              fontWeight: 600,
                            }}
                          >
                            {isFiniteNumber(row.pos.unrealized_pnl)
                              ? `${pnlTone.prefix}${formatLocaleNumber(row.pos.unrealized_pnl, {
                                  minimumFractionDigits: 2,
                                  maximumFractionDigits: 2,
                                })} USDT`
                              : '--'}{' '}
                            ({formatSignedPct(row.pos.roe_pct, 2)})
                          </td>
                        );
                      })()}
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )
      )}

      {bottomTab === 'personal_compare' && (
        <ErrorBoundary
          scope="page"
          pageLabel="个人仓位对照面板"
          resetKey={`${bottomTab}:${personalCompareResetSeq}`}
          cacheKeys={[]}
          onReset={() => setPersonalCompareResetSeq((n) => n + 1)}
          onBackHome={() => onChangeBottomTab('watched_positions')}
          backLabel="返回持仓对照"
        >
          <Suspense
            fallback={
              <div style={{ padding: 12, color: 'var(--color-SecondaryText)', fontSize: 12 }}>
                正在加载个人仓位对照面板...
              </div>
            }
          >
            <LazyPersonalComparePanel
              personalReadonlyApiEnabled={personalReadonlyApiEnabled}
              comparisonReport={comparisonReport}
              compareError={compareError}
              comparingPersonal={comparingPersonal}
              hasTargetComparePid={hasTargetComparePid}
              activeBenchNickname={activeBenchNickname}
              copyRatio={copyRatio}
              onRunPersonalComparison={onRunPersonalComparison}
              onChangeSymbol={onChangeSymbol}
              onOpenDrawer={onOpenDrawer}
              onNavigateCopy={onNavigateCopy}
            />
          </Suspense>
        </ErrorBoundary>
      )}
    </div>
  );
});

interface ChartHoverState {
  idx: number | null;
  y: number | null;
}

interface ChartHoverStore {
  getState: () => ChartHoverState;
  getIdx: () => number | null;
  setIdx: (idx: number | null) => void;
  setY: (y: number | null) => void;
  subscribe: (listener: () => void) => () => void;
}

function createChartHoverStore(): ChartHoverStore {
  let state: ChartHoverState = { idx: null, y: null };
  const listeners = new Set<() => void>();
  const emit = () => {
    for (const listener of listeners) {
      listener();
    }
  };
  return {
    getState: () => state,
    getIdx: () => state.idx,
    setIdx: (idx) => {
      if (state.idx === idx) return;
      state = { ...state, idx };
      emit();
    },
    setY: (y) => {
      if (state.y === y) return;
      state = { ...state, y };
      emit();
    },
    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}

interface OhlcHudProps {
  hoverStore: ChartHoverStore;
  ohlcOverlayRef: RefObject<HTMLDivElement | null>;
  chartWidthPx: number;
  candlePlotW: number | null;
  klines: KlineBar[];
  closedBarsLen: number;
  visibleBarsLen: number;
  startIdx: number;
  prefixMa7: (number | null)[];
  prefixMa25: (number | null)[];
  prefixMa99: (number | null)[];
  tailMa7: number | null;
  tailMa25: number | null;
  tailMa99: number | null;
  pricePrecision: number;
  quantityPrecision: number;
  activeSymbolNorm: string;
  theme: AppSettings['theme'];
}

const MemoOhlcHud = memo(function MemoOhlcHud({
  hoverStore,
  ohlcOverlayRef,
  chartWidthPx,
  candlePlotW,
  klines,
  closedBarsLen,
  visibleBarsLen,
  startIdx,
  prefixMa7,
  prefixMa25,
  prefixMa99,
  tailMa7,
  tailMa25,
  tailMa99,
  pricePrecision,
  quantityPrecision,
  activeSymbolNorm,
  theme,
}: OhlcHudProps) {
  const hoverIdx = useSyncExternalStore(
    hoverStore.subscribe,
    hoverStore.getIdx,
    hoverStore.getIdx,
  );
  const inspectedIdx =
    hoverIdx !== null && hoverIdx >= 0 && hoverIdx < visibleBarsLen
      ? startIdx + hoverIdx
      : klines.length - 1;
  const inspectedBar = inspectedIdx >= 0 ? klines[inspectedIdx] : null;
  if (!inspectedBar) return null;

  const inspectedMa7 =
    inspectedIdx >= 0
      ? inspectedIdx === closedBarsLen
        ? tailMa7
        : (prefixMa7[inspectedIdx] ?? null)
      : null;
  const inspectedMa25 =
    inspectedIdx >= 0
      ? inspectedIdx === closedBarsLen
        ? tailMa25
        : (prefixMa25[inspectedIdx] ?? null)
      : null;
  const inspectedMa99 =
    inspectedIdx >= 0
      ? inspectedIdx === closedBarsLen
        ? tailMa99
        : (prefixMa99[inspectedIdx] ?? null)
      : null;

  const isNarrowChart = chartWidthPx <= 480;
  const showDetailedHud = !isNarrowChart || hoverIdx !== null;

  return (
    <div
      ref={ohlcOverlayRef}
      className="ohlc-overlay num"
      style={{
        maxWidth:
          candlePlotW !== null ? Math.max(80, candlePlotW - 12) : 'calc(100% - 148px)',
      }}
    >
      <div
        style={{
          color: 'var(--color-TertiaryText)',
          display: 'flex',
          gap: isNarrowChart ? '1px 6px' : 8,
          flexWrap: 'wrap',
        }}
      >
        {showDetailedHud && (
          <span>
            {formatDateTimeZh(inspectedBar.open_time_ms, {
              month: '2-digit',
              day: '2-digit',
              hour: '2-digit',
              minute: '2-digit',
              hour12: false,
            })}
          </span>
        )}
        <span>
          开{' '}
          <b style={{ color: inspectedBar.close >= inspectedBar.open ? 'var(--color-Buy)' : 'var(--color-Sell)' }}>
            {formatByPrecision(inspectedBar.open, pricePrecision)}
          </b>
        </span>
        <span>
          高{' '}
          <b style={{ color: inspectedBar.close >= inspectedBar.open ? 'var(--color-Buy)' : 'var(--color-Sell)' }}>
            {formatByPrecision(inspectedBar.high, pricePrecision)}
          </b>
        </span>
        <span>
          低{' '}
          <b style={{ color: inspectedBar.close >= inspectedBar.open ? 'var(--color-Buy)' : 'var(--color-Sell)' }}>
            {formatByPrecision(inspectedBar.low, pricePrecision)}
          </b>
        </span>
        <span>
          收{' '}
          <b style={{ color: inspectedBar.close >= inspectedBar.open ? 'var(--color-Buy)' : 'var(--color-Sell)' }}>
            {formatByPrecision(inspectedBar.close, pricePrecision)}
          </b>
        </span>
        {showDetailedHud && (
          <span>量 {formatSmartQty(inspectedBar.volume, activeSymbolNorm, quantityPrecision)}</span>
        )}
      </div>
      <div
        style={{
          display: 'flex',
          gap: isNarrowChart ? '1px 8px' : 12,
          flexWrap: 'wrap',
          fontWeight: 600,
        }}
      >
        {inspectedMa7 !== null && (
          <span style={{ color: 'var(--color-PrimaryYellow)' }}>
            MA(7) {formatByPrecision(inspectedMa7, pricePrecision)}
          </span>
        )}
        {inspectedMa25 !== null && (
          <span style={{ color: theme === 'Light' ? '#B81D8A' : '#EB40B5' }}>
            MA(25) {formatByPrecision(inspectedMa25, pricePrecision)}
          </span>
        )}
        {showDetailedHud && inspectedMa99 !== null && (
          <span style={{ color: theme === 'Light' ? '#6244E8' : '#9B87FF' }}>
            MA(99) {formatByPrecision(inspectedMa99, pricePrecision)}
          </span>
        )}
      </div>
    </div>
  );
});

export const FuturesWorkspaceView = memo(function FuturesWorkspaceView({
  bridge,
  settings,
  activeSymbol,
  onChangeSymbol,
  interval: controlledInterval,
  onChangeInterval,
  getCachedMarket,
  onCacheMarket,
  getCachedDerivatives,
  onCacheDerivatives,
  initialViewPrefs,
  onChangeViewPrefs,
  tickerStore,
  tickMap,
  alertHistory,
  watchedTraders,
  traderSnapshots,
  benchmarkTraderId,
  onChangeBenchmarkTrader,
  elfAnomalies,
  btcDerivatives,
  onBtcDerivativesLoaded,
  bottomTab,
  onChangeBottomTab,
  scrollToBottomSeq = 0,
  traderOverlayJumpSeq = 0,
  traderOverlayClearSeq = 0,
  resumeResyncSeq = 0,
  storageProfile = null,
  storageProfileReady = true,
  onlineResyncSeq = 0,
  cacheEpoch = 0,
  personalApiEpoch = 0,
  isOffline = false,
  onNavigateCopy,
  onNavigateData,
  onOpenDrawer,
}: FuturesWorkspaceProps) {
  const activeSymbolNorm = activeSymbol.trim().toUpperCase();
  const [uncontrolledInterval, setUncontrolledInterval] = useState<FuturesInterval>('15m');
  const interval = controlledInterval ?? uncontrolledInterval;
  const setInterval = (tf: FuturesInterval) => {
    if (onChangeInterval) {
      onChangeInterval(tf);
    } else {
      setUncontrolledInterval(tf);
    }
  };

  const proxyModeKey = JSON.stringify(settings.proxy_mode);
  const internalCacheEpochRef = useRef(0);
  const prevExternalCacheEpochRef = useRef(cacheEpoch);
  const prevProxyModeKeyRef = useRef(proxyModeKey);
  if (
    prevExternalCacheEpochRef.current !== cacheEpoch ||
    prevProxyModeKeyRef.current !== proxyModeKey
  ) {
    prevExternalCacheEpochRef.current = cacheEpoch;
    prevProxyModeKeyRef.current = proxyModeKey;
    internalCacheEpochRef.current += 1;
  }
  const activeCacheEpoch = internalCacheEpochRef.current;
  const cacheEpochRef = useRef(activeCacheEpoch);
  cacheEpochRef.current = activeCacheEpoch;

  const initialMarket = getCachedMarket?.(`${activeSymbolNorm}:${interval}`);
  const initialCleanKlines = sanitizeKlineBars(initialMarket?.snap.klines ?? []);
  const initialDeriv =
    getCachedDerivatives?.(activeSymbolNorm)?.overview ??
    (activeSymbolNorm === 'BTCUSDT' ? btcDerivatives : null);

  const [customSymInput, setCustomSymInput] = useState('');
  const [symbolInputError, setSymbolInputError] = useState<string | null>(null);
  const bottomPanelRef = useRef<HTMLDivElement | null>(null);
  const [marketSnapState, setMarketSnapState] = useState<{
    symbol: string;
    interval: FuturesInterval;
    snap: FuturesMarketSnapshot;
  } | null>(() =>
    initialMarket
      ? { symbol: activeSymbolNorm, interval, snap: initialMarket.snap }
      : null,
  );
  const [klineState, setKlineState] = useState<{
    symbol: string;
    interval: FuturesInterval;
    closedBars: KlineBar[];
    tailBar: KlineBar | null;
  }>(() => ({
    symbol: activeSymbolNorm,
    interval,
    ...splitBarsToClosedAndTail(initialCleanKlines),
  }));
  const [bookStore] = useState<FuturesBookStore>(() =>
    createFuturesBookStore(
      activeSymbolNorm,
      initialMarket?.snap.depth ?? null,
      Array.isArray(initialMarket?.snap.recent_trades)
        ? initialMarket.snap.recent_trades
        : EMPTY_TRADES,
    ),
  );
  const [liveTradeTick, setLiveTradeTick] = useState<PublicTradeTick | null>(null);
  const [specState, setSpecState] = useState<{
    symbol: string;
    spec: SymbolTradeSpec;
    isLiveSpec: boolean;
  }>(() => ({
    symbol: activeSymbolNorm,
    spec: initialMarket?.snap.spec ?? defaultSymbolTradeSpec(activeSymbolNorm),
    isLiveSpec: Boolean(initialMarket?.snap.spec),
  }));
  const [loadingChart, setLoadingChart] = useState(false);
  const [chartErrorState, setChartErrorState] = useState<{
    symbol: string;
    interval: FuturesInterval;
    message: string;
  } | null>(null);
  const [staleMarketWarning, setStaleMarketWarning] = useState<{
    symbol: string;
    interval: FuturesInterval;
    message: string;
  } | null>(null);

  const [derivativesState, setDerivativesState] = useState<{
    symbol: string;
    data: DerivativesOverview;
    updatedAtLocalMs: number;
  } | null>(() => {
    if (!initialDeriv) return null;
    const cachedAt = getCachedDerivatives?.(activeSymbolNorm)?.updatedAtMs;
    return {
      symbol: activeSymbolNorm,
      data: initialDeriv,
      updatedAtLocalMs: cachedAt ?? Date.now(),
    };
  });
  const [derivErrorState, setDerivErrorState] = useState<{
    symbol: string;
    message: string;
  } | null>(null);
  const [liveMarkState, setLiveMarkState] = useState<{
    symbol: string;
    data: FuturesMarkPriceUpdate;
    receivedAtMs: number;
  } | null>(null);
  const proxyModeRef = useRef(settings.proxy_mode);
  proxyModeRef.current = settings.proxy_mode;
  const [showTraderOverlay, setShowTraderOverlay] = useState(
    initialViewPrefs?.showTraderOverlay ?? false,
  );
  const prevTraderOverlayJumpSeqRef = useRef(traderOverlayJumpSeq);
  useEffect(() => {
    if (traderOverlayJumpSeq > 0 && traderOverlayJumpSeq !== prevTraderOverlayJumpSeqRef.current) {
      prevTraderOverlayJumpSeqRef.current = traderOverlayJumpSeq;
      setShowTraderOverlay(true);
    }
  }, [traderOverlayJumpSeq]);
  const prevTraderOverlayClearSeqRef = useRef(traderOverlayClearSeq);
  useEffect(() => {
    if (traderOverlayClearSeq > 0 && traderOverlayClearSeq !== prevTraderOverlayClearSeqRef.current) {
      prevTraderOverlayClearSeqRef.current = traderOverlayClearSeq;
      setShowTraderOverlay(false);
    }
  }, [traderOverlayClearSeq]);
  const [fitTraderOverlay, setFitTraderOverlay] = useState(
    initialViewPrefs?.fitTraderOverlay ?? false,
  );
  const [showLiqOverlay, setShowLiqOverlay] = useState(initialViewPrefs?.showLiqOverlay ?? false);
  const [fitAllLiqBands, setFitAllLiqBands] = useState(
    initialViewPrefs?.fitAllLiqBands ?? false,
  );
  const [midTab, setMidTab] = useState<'anomaly' | 'trades'>(
    initialViewPrefs?.midTab ?? 'anomaly',
  );
  const [depthMode, setDepthMode] = useState<'both' | 'bid' | 'ask'>(
    initialViewPrefs?.depthMode ?? 'both',
  );
  const [tickMult, setTickMult] = useState<number>(initialViewPrefs?.tickMult ?? 1);

  const [visibleCount, setVisibleCount] = useState<number>(() =>
    sanitizeVisibleCount(initialViewPrefs?.visibleCount),
  );
  const [panOffset, setPanOffset] = useState<number>(0);
  const [priceScaleFactor, setPriceScaleFactor] = useState<number>(1);
  const [hoveringPriceAxis, setHoveringPriceAxis] = useState<boolean>(false);
  const [hoverStore] = useState<ChartHoverStore>(createChartHoverStore);
  const [crosshairEnabled, setCrosshairEnabled] = useState<boolean>(
    initialViewPrefs?.crosshairEnabled ?? true,
  );
  const [showMaLines, setShowMaLines] = useState<boolean>(
    initialViewPrefs?.showMaLines ?? true,
  );

  const [initialCopySizerState] = useState(() =>
    storageProfileReady
      ? loadCopySizerStorageState(storageProfile)
      : { prefs: { ...DEFAULT_COPY_SIZER_PREFS }, parseFailed: false, futureVersion: false },
  );
  const initialCopySizerPrefs = initialCopySizerState.prefs;
  const [copyRatio, setCopyRatio] = useState<number>(
    initialViewPrefs?.copyRatio ?? initialCopySizerPrefs.copyRatio,
  );
  const [capitalInput, setCapitalInput] = useState<string>(
    initialViewPrefs?.capitalInput ?? initialCopySizerPrefs.capitalInput,
  );
  const [stopLossPctInput, setStopLossPctInput] = useState<string>(
    initialViewPrefs?.stopLossPctInput ?? initialCopySizerPrefs.stopLossPctInput,
  );
  const [copySizerStorageWarning, setCopySizerStorageWarning] = useState<string | null>(() =>
    initialCopySizerState.futureVersion ? COPY_SIZER_FUTURE_VERSION_WARNING : null,
  );
  const initialPendingCopyFields = initialViewPrefs?.pendingCopySizerFields;
  const hasEditedCopySizerRef = useRef(
    Boolean(initialPendingCopyFields && initialPendingCopyFields.length > 0),
  );
  const userEditedCopyFieldsRef = useRef<Set<'capitalInput' | 'copyRatio' | 'stopLossPctInput'>>(
    new Set(initialPendingCopyFields ?? []),
  );
  const hydratedCopySizerKeyRef = useRef<string | null>(
    storageProfileReady ? getCopySizerStorageKey(storageProfile) : null,
  );
  const [hydratedCopySizerStorageKey, setHydratedCopySizerStorageKey] = useState<string | null>(() =>
    storageProfileReady ? getCopySizerStorageKey(storageProfile) : null,
  );
  const handleCapitalInputChange = useCallback((val: string) => {
    hasEditedCopySizerRef.current = true;
    userEditedCopyFieldsRef.current.add('capitalInput');
    setCapitalInput(val);
  }, []);
  const handleCopyRatioChange = useCallback((ratio: number) => {
    hasEditedCopySizerRef.current = true;
    userEditedCopyFieldsRef.current.add('copyRatio');
    setCopyRatio(ratio);
  }, []);
  const handleStopLossPctInputChange = useCallback((val: string) => {
    hasEditedCopySizerRef.current = true;
    userEditedCopyFieldsRef.current.add('stopLossPctInput');
    setStopLossPctInput(val);
  }, []);
  const [comparisonState, setComparisonState] = useState<{
    pid: string;
    copyRatio: number;
    timeRange: string;
    report: PositionComparisonReport;
  } | null>(null);
  const [comparingPersonal, setComparingPersonal] = useState(false);
  const [compareErrorState, setCompareErrorState] = useState<{
    pid: string | null;
    copyRatio: number;
    timeRange: string;
    message: string;
  } | null>(null);
  const [wsReconnecting, setWsReconnecting] = useState(false);
  const [streamStale, setStreamStale] = useState(false);
  const [wsLastError, setWsLastError] = useState<string | null>(null);
  const wsBackfillErrorActiveRef = useRef(false);
  const streamStaleRef = useRef(false);
  streamStaleRef.current = streamStale;
  const lastWsReportedFrameAtMsRef = useRef(0);
  const lastWsKlineAtMsRef = useRef(0);
  const pendingInitialWsBarsRef = useRef<Map<string, KlineBar[]>>(new Map());
  const [liveMarkExpired, setLiveMarkExpired] = useState(false);
  const lastMarketFrameAtRef = useRef<number>(0);

  // Scope every symbol/timeframe-bound dataset to activeSymbolNorm so stale state never flashes or bleeds across switches.
  const marketSnap =
    marketSnapState &&
    marketSnapState.symbol === activeSymbolNorm &&
    marketSnapState.interval === interval
      ? marketSnapState.snap
      : null;
  const closedBars = useMemo(
    () =>
      klineState.symbol === activeSymbolNorm && klineState.interval === interval
        ? klineState.closedBars
        : ([] as KlineBar[]),
    [klineState.symbol, klineState.interval, klineState.closedBars, activeSymbolNorm, interval],
  );
  const tailBar =
    klineState.symbol === activeSymbolNorm && klineState.interval === interval
      ? klineState.tailBar
      : null;
  const klines = useMemo(
    () => (tailBar ? [...closedBars, tailBar] : closedBars),
    [closedBars, tailBar],
  );
  const rawSymbolSpec =
    specState.symbol === activeSymbolNorm ? specState.spec : defaultSymbolTradeSpec(activeSymbolNorm);
  const rawSpecIsLive = specState.symbol === activeSymbolNorm && specState.isLiveSpec;
  const derivatives =
    derivativesState && derivativesState.symbol === activeSymbolNorm ? derivativesState.data : null;
  const chartError =
    chartErrorState &&
    chartErrorState.symbol === activeSymbolNorm &&
    chartErrorState.interval === interval
      ? chartErrorState.message
      : null;
  const staleChartWarning =
    staleMarketWarning &&
    staleMarketWarning.symbol === activeSymbolNorm &&
    staleMarketWarning.interval === interval
      ? staleMarketWarning.message
      : null;

  const underlayCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const overlayCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const chartContainerRef = useRef<HTMLDivElement | null>(null);
  const ohlcOverlayRef = useRef<HTMLDivElement | null>(null);
  const aboveBadgeOverlayRef = useRef<HTMLDivElement | null>(null);
  const belowStackOverlayRef = useRef<HTMLDivElement | null>(null);
  const resetBtnRef = useRef<HTMLButtonElement | null>(null);
  const symSearchInputRef = useRef<HTMLInputElement | null>(null);
  const traderAxisTagsRef = useRef<TraderAxisTagLayout[]>([]);
  const baseTraderPillsRef = useRef<TraderOverlayPillLayout[]>([]);
  const baseExtremeLabelsRef = useRef<
    Array<{ text: string; x: number; y: number; tw: number; color: string }>
  >([]);
  const wheelAccumRef = useRef<number>(0);
  const cleanupDragRef = useRef<((ev?: { clientX?: number; clientY?: number; type?: string }) => void) | null>(null);
  const cleanupTouchWindowRef = useRef<(() => void) | null>(null);
  const lastHandledPointerMoveRef = useRef<Event | null>(null);
  const lastHandledTouchMoveRef = useRef<Event | null>(null);
  const baseCanvasDrawnTailRef = useRef<KlineBar | null>(null);
  const touchDragRef = useRef<{
    active: boolean;
    source: 'touch' | 'pointer';
    mode: 'pan' | 'pinch' | 'crosshair';
    startX: number;
    startY: number;
    startOffset: number;
    startDist: number;
    startVisibleCount: number;
    moved: boolean;
  }>({
    active: false,
    source: 'touch',
    mode: 'pan',
    startX: 0,
    startY: 0,
    startOffset: 0,
    startDist: 0,
    startVisibleCount: 80,
    moved: false,
  });
  const touchLongPressTimerRef = useRef<number | null>(null);
  const lastTouchInteractionAtRef = useRef<number>(0);
  const activeTouchPointersRef = useRef<Map<number, { clientX: number; clientY: number }>>(new Map());
  const [fontReadySeq, setFontReadySeq] = useState(0);
  const [ohlcHudHeight, setOhlcHudHeight] = useState<number>(0);
  const [aboveBadgeHeight, setAboveBadgeHeight] = useState<number>(0);
  const [belowBadgeHeight, setBelowBadgeHeight] = useState<number>(0);
  const [devicePixelRatio, setDevicePixelRatio] = useState<number>(() =>
    getClampedDevicePixelRatio(),
  );
  const [chartViewportSize, setChartViewportSize] = useState<{
    width: number;
    height: number;
    pixelWidth?: number;
    pixelHeight?: number;
    pixelDpr?: number;
  } | null>(null);
  const visibleCountRef = useRef<number>(visibleCount);
  visibleCountRef.current = visibleCount;
  const panOffsetRef = useRef<number>(panOffset);
  panOffsetRef.current = panOffset;
  const hoverIdxRef = useRef<number | null>(null);
  const hoverYRef = useRef<number | null>(null);
  const setHoverIdx = useCallback(
    (idx: number | null) => {
      hoverIdxRef.current = idx;
      hoverStore.setIdx(idx);
    },
    [hoverStore],
  );
  const setHoverY = useCallback(
    (y: number | null) => {
      hoverYRef.current = y;
      hoverStore.setY(y);
    },
    [hoverStore],
  );
  const crosshairEnabledRef = useRef<boolean>(crosshairEnabled);
  crosshairEnabledRef.current = crosshairEnabled;
  const hoveringPriceAxisRef = useRef<boolean>(hoveringPriceAxis);
  hoveringPriceAxisRef.current = hoveringPriceAxis;
  const hoverSourceRef = useRef<'mouse' | 'keyboard'>('mouse');
  const priceScaleFactorRef = useRef<number>(priceScaleFactor);
  priceScaleFactorRef.current = priceScaleFactor;
  const klinesLengthRef = useRef<number>(klines.length);
  klinesLengthRef.current = klines.length;
  const activeSymbolRef = useRef<string>(activeSymbolNorm);
  activeSymbolRef.current = activeSymbolNorm;
  const onChangeSymbolRef = useRef(onChangeSymbol);
  onChangeSymbolRef.current = onChangeSymbol;
  const dragRef = useRef<{
    dragging: boolean;
    mode: 'pan' | 'y-zoom';
    startX: number;
    startY: number;
    startOffset: number;
    startYScale: number;
    pointerId: number | null;
  }>({
    dragging: false,
    mode: 'pan',
    startX: 0,
    startY: 0,
    startOffset: 0,
    startYScale: 1,
    pointerId: null,
  });
  const marketReqSeq = useRef(0);
  const mountedRef = useRef(true);
  const desiredSubRef = useRef<{ symbol: string; interval: FuturesInterval } | null>(null);
  const subWorkerActiveRef = useRef(false);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const derivReqSeq = useRef(0);
  const derivPollSeqRef = useRef(0);
  const retryDerivativesRef = useRef<(() => void) | null>(null);
  const compareReqSeq = useRef(0);
  const compareDebounceTimerRef = useRef<number | null>(null);
  const comparisonCacheRef = useRef<{
    pid: string;
    copyRatio: number;
    timeRange: string;
    report: PositionComparisonReport;
    updatedAtMs: number;
  } | null>(null);
  const lastTradeFlushAtRef = useRef(0);
  const pendingTradesRef = useRef<PublicTradeTick[]>([]);
  const tradeFlushTimerRef = useRef<number | null>(null);
  type MarketCacheEntryState = {
    snap: FuturesMarketSnapshot | null;
    klines: KlineBar[];
    depth: OrderBookSnapshot | null;
    recentTrades: PublicTradeTick[];
    spec: SymbolTradeSpec;
    fetchedAtMs: number;
    epoch: number;
  };
  const fetchedAtMsByKeyRef = useRef<Map<string, number>>(
    initialMarket
      ? new Map([[`${initialMarket.snap.symbol}:${initialMarket.snap.interval}`, initialMarket.updatedAtMs]])
      : new Map(),
  );
  const marketByKeyRef = useRef<Map<string, MarketCacheEntryState>>(
    initialMarket
      ? new Map([
          [
            `${initialMarket.snap.symbol}:${initialMarket.snap.interval}`,
            {
              snap: initialMarket.snap ? { ...initialMarket.snap, klines: initialCleanKlines } : initialMarket.snap,
              klines: initialCleanKlines,
              depth: initialMarket.snap.depth ?? null,
              recentTrades: Array.isArray(initialMarket.snap.recent_trades)
                ? initialMarket.snap.recent_trades
                : EMPTY_TRADES,
              spec: initialMarket.snap.spec ?? defaultSymbolTradeSpec(activeSymbolNorm),
              fetchedAtMs: initialMarket.updatedAtMs,
              epoch: activeCacheEpoch,
            },
          ],
        ])
      : new Map(),
  );
  const latestMarketRef = useRef<MarketCacheEntryState>({
    snap: initialMarket ? { ...initialMarket.snap, klines: initialCleanKlines } : null,
    klines: initialCleanKlines,
    depth: initialMarket?.snap.depth ?? null,
    recentTrades: Array.isArray(initialMarket?.snap.recent_trades)
      ? initialMarket.snap.recent_trades
      : EMPTY_TRADES,
    spec: initialMarket?.snap.spec ?? defaultSymbolTradeSpec(activeSymbol),
    fetchedAtMs: initialMarket?.updatedAtMs ?? 0,
    epoch: activeCacheEpoch,
  });
  const viewPrefsRef = useRef<Partial<FuturesViewPrefs>>({
    visibleCount,
    showTraderOverlay,
    fitTraderOverlay,
    showLiqOverlay,
    fitAllLiqBands,
    crosshairEnabled,
    showMaLines,
    midTab,
    depthMode,
    tickMult,
    ...(hydratedCopySizerKeyRef.current !== null
      ? { copyRatio, capitalInput, stopLossPctInput }
      : {
          ...(userEditedCopyFieldsRef.current.has('copyRatio') ? { copyRatio } : {}),
          ...(userEditedCopyFieldsRef.current.has('capitalInput') ? { capitalInput } : {}),
          ...(userEditedCopyFieldsRef.current.has('stopLossPctInput')
            ? { stopLossPctInput }
            : {}),
          ...(userEditedCopyFieldsRef.current.size > 0
            ? { pendingCopySizerFields: Array.from(userEditedCopyFieldsRef.current) }
            : {}),
        }),
  });

  const currentMarketKey = `${activeSymbolNorm}:${interval}`;
  const currentFetchedAtMs =
    fetchedAtMsByKeyRef.current.get(currentMarketKey) ?? latestMarketRef.current.fetchedAtMs;

  latestMarketRef.current = {
    snap: marketSnap,
    klines,
    depth: bookStore.getDepth(activeSymbolNorm),
    recentTrades: bookStore.getRecentTrades(activeSymbolNorm),
    spec: rawSymbolSpec,
    fetchedAtMs: currentFetchedAtMs,
    epoch: activeCacheEpoch,
  };
  useEffect(() => {
    if (
      marketSnap &&
      klines.length > 0 &&
      marketSnap.symbol === rawSymbolSpec.symbol &&
      marketSnap.interval === interval
    ) {
      setLruMapEntry(
        marketByKeyRef.current,
        `${marketSnap.symbol}:${marketSnap.interval}`,
        {
          snap: marketSnap,
          klines,
          depth: bookStore.getDepth(marketSnap.symbol),
          recentTrades: bookStore.getRecentTrades(marketSnap.symbol),
          spec: rawSymbolSpec,
          fetchedAtMs: currentFetchedAtMs,
          epoch: activeCacheEpoch,
        },
        MAX_FUTURES_MARKET_CACHE_ENTRIES,
      );
    }
  }, [marketSnap, klines, rawSymbolSpec, interval, currentFetchedAtMs, activeCacheEpoch, bookStore]);
  viewPrefsRef.current = {
    visibleCount,
    showTraderOverlay,
    fitTraderOverlay,
    showLiqOverlay,
    fitAllLiqBands,
    crosshairEnabled,
    showMaLines,
    midTab,
    depthMode,
    tickMult,
    ...(hydratedCopySizerKeyRef.current !== null
      ? { copyRatio, capitalInput, stopLossPctInput }
      : {
          ...(userEditedCopyFieldsRef.current.has('copyRatio') ? { copyRatio } : {}),
          ...(userEditedCopyFieldsRef.current.has('capitalInput') ? { capitalInput } : {}),
          ...(userEditedCopyFieldsRef.current.has('stopLossPctInput')
            ? { stopLossPctInput }
            : {}),
          ...(userEditedCopyFieldsRef.current.size > 0
            ? { pendingCopySizerFields: Array.from(userEditedCopyFieldsRef.current) }
            : {}),
        }),
  };

  const persistLiveMarketToCache = (
    expectedSym?: string,
    expectedTf?: FuturesInterval,
    expectedEpoch?: number,
  ) => {
    if (expectedEpoch !== undefined && expectedEpoch !== cacheEpochRef.current) return;
    const cur =
      expectedSym && expectedTf
        ? getLruMapEntry(marketByKeyRef.current, `${expectedSym}:${expectedTf}`)
        : latestMarketRef.current;
    if (!onCacheMarket || !cur?.snap || cur.klines.length === 0) return;
    if (cur.epoch !== cacheEpochRef.current) return;
    if (cur.snap.symbol !== cur.spec.symbol) return;
    if (expectedSym && cur.snap.symbol !== expectedSym) return;
    if (expectedTf && cur.snap.interval !== expectedTf) return;
    const cleanBars = sanitizeKlineBars(cur.klines);
    if (cleanBars.length === 0) return;
    const key = `${cur.snap.symbol}:${cur.snap.interval}`;
    onCacheMarket(key, {
      snap: {
        ...cur.snap,
        klines: cleanBars,
        depth: bookStore.getDepth(cur.snap.symbol) ?? cur.depth ?? cur.snap.depth,
        recent_trades: bookStore.getRecentTrades(cur.snap.symbol),
        spec: cur.spec,
      },
      updatedAtMs: cur.fetchedAtMs > 0 ? cur.fetchedAtMs : Date.now(),
    });
  };

  const requestFuturesSubscription = (symNorm: string, tf: FuturesInterval) => {
    desiredSubRef.current = { symbol: symNorm, interval: tf };
    if (subWorkerActiveRef.current) return;
    subWorkerActiveRef.current = true;
    void (async () => {
      let lastSent: { symbol: string; interval: FuturesInterval } | null = null;
      try {
        while (mountedRef.current && desiredSubRef.current) {
          const target = desiredSubRef.current;
          if (
            lastSent &&
            lastSent.symbol === target.symbol &&
            lastSent.interval === target.interval
          ) {
            break;
          }
          lastSent = target;
          try {
            await bridge.subscribeFuturesMarket(target.symbol, target.interval);
          } catch (err) {
            console.warn('[bcm] subscribeFuturesMarket failed:', err);
            const curTarget = desiredSubRef.current;
            if (
              mountedRef.current &&
              curTarget &&
              curTarget.symbol === target.symbol &&
              curTarget.interval === target.interval
            ) {
              setWsReconnecting(true);
              setStreamStale(true);
              setWsLastError(
                formatUserErrorZh(err, { proxyMode: proxyModeRef.current, symbol: target.symbol }),
              );
            }
          }
          const latest = desiredSubRef.current;
          if (!latest || (latest.symbol === target.symbol && latest.interval === target.interval)) {
            break;
          }
        }
      } finally {
        subWorkerActiveRef.current = false;
        const pending = desiredSubRef.current;
        if (
          mountedRef.current &&
          pending &&
          (!lastSent || lastSent.symbol !== pending.symbol || lastSent.interval !== pending.interval)
        ) {
          requestFuturesSubscription(pending.symbol, pending.interval);
        }
      }
    })();
  };

  const loadMarketData = async (
    sym: string,
    tf: FuturesInterval,
    force = false,
    assumeCleared = false,
  ) => {
    const symNorm = sym.trim().toUpperCase();
    const seq = ++marketReqSeq.current;
    const reqEpoch = cacheEpochRef.current;
    const reqStartedAtMs = Date.now();
    const cacheKey = `${symNorm}:${tf}`;
    const cached = !force ? getCachedMarket?.(cacheKey) : undefined;
    const hasExistingMarket = assumeCleared
      ? false
      : Boolean(
          cached || (marketSnapState?.symbol === symNorm && marketSnapState?.interval === tf),
        );
    requestFuturesSubscription(symNorm, tf);

    if (cached) {
      setMarketSnapState({ symbol: symNorm, interval: tf, snap: cached.snap });
      setKlineState({
        symbol: symNorm,
        interval: tf,
        ...splitBarsToClosedAndTail(sanitizeKlineBars(cached.snap.klines)),
      });
      bookStore.setBook(
        symNorm,
        cached.snap.depth ?? null,
        Array.isArray(cached.snap.recent_trades) ? cached.snap.recent_trades : EMPTY_TRADES,
      );
      setSpecState({
        symbol: symNorm,
        spec: cached.snap.spec ?? defaultSymbolTradeSpec(symNorm),
        isLiveSpec: Boolean(cached.snap.spec),
      });
      setLruMapEntry(
        fetchedAtMsByKeyRef.current,
        cacheKey,
        cached.updatedAtMs,
        MAX_FUTURES_MARKET_CACHE_ENTRIES,
      );
      latestMarketRef.current.fetchedAtMs = cached.updatedAtMs;
      setLoadingChart(false);
      setChartErrorState(null);
      if (Date.now() - cached.updatedAtMs < MARKET_CACHE_TTL_MS) {
        return;
      }
    } else if (force || !hasExistingMarket) {
      setLoadingChart(true);
      setChartErrorState(null);
      if (assumeCleared) {
        setStaleMarketWarning(null);
      }
    }

    try {
      const snap = await bridge.getFuturesMarketSnapshot(symNorm, tf);
      if (seq !== marketReqSeq.current || reqEpoch !== cacheEpochRef.current) return;
      const cleanKlines = sanitizeKlineBars(snap.klines);
      const bufferedBars = pendingInitialWsBarsRef.current.get(cacheKey) ?? [];
      pendingInitialWsBarsRef.current.delete(cacheKey);
      const mergedFromBuffer = mergeKlineSeries(cleanKlines, bufferedBars);
      const cleanSnap: FuturesMarketSnapshot = { ...snap, klines: mergedFromBuffer };
      const now = Date.now();
      lastMarketFrameAtRef.current = now;
      if (streamStaleRef.current) setStreamStale(false);
      if (wsBackfillErrorActiveRef.current) {
        wsBackfillErrorActiveRef.current = false;
        setWsLastError(null);
      }
      setLruMapEntry(
        fetchedAtMsByKeyRef.current,
        cacheKey,
        now,
        MAX_FUTURES_MARKET_CACHE_ENTRIES,
      );
      latestMarketRef.current.fetchedAtMs = now;
      setChartErrorState(null);
      setMarketSnapState({ symbol: symNorm, interval: tf, snap: cleanSnap });
      setKlineState((prev) =>
        mergeSnapshotKlinesWithLive(
          prev,
          mergedFromBuffer,
          symNorm,
          tf,
          reqStartedAtMs,
          lastWsKlineAtMsRef.current,
        ),
      );
      bookStore.mergeSnapshot(
        symNorm,
        cleanSnap.depth ?? null,
        Array.isArray(cleanSnap.recent_trades) ? cleanSnap.recent_trades : EMPTY_TRADES,
      );
      setSpecState({
        symbol: symNorm,
        spec: cleanSnap.spec ?? defaultSymbolTradeSpec(symNorm),
        isLiveSpec: Boolean(cleanSnap.spec),
      });
      setStaleMarketWarning(null);
      setChartErrorState(null);
      onCacheMarket?.(cacheKey, { snap: cleanSnap, updatedAtMs: now });
    } catch (err) {
      if (reqEpoch !== cacheEpochRef.current || seq !== marketReqSeq.current) return;
      pendingInitialWsBarsRef.current.delete(cacheKey);
      const msg = formatUserErrorZh(err, { proxyMode: settings.proxy_mode, symbol: symNorm });
      if (!hasExistingMarket) {
        setChartErrorState({
          symbol: symNorm,
          interval: tf,
          message: msg,
        });
      } else {
        setStaleMarketWarning({
          symbol: symNorm,
          interval: tf,
          message: msg,
        });
      }
    } finally {
      if (seq === marketReqSeq.current) {
        setLoadingChart(false);
      }
    }
  };

  useEffect(() => {
    let active = true;
    const effectSym = activeSymbolNorm;
    const seq = ++derivReqSeq.current;
    setLiveTradeTick(null);
    setLiveMarkState(null);
    setLiveMarkExpired(false);
    setSymbolInputError(null);

    const cachedDeriv = getCachedDerivatives?.(effectSym);
    setDerivErrorState(null);
    if (cachedDeriv) {
      setDerivativesState({
        symbol: effectSym,
        data: cachedDeriv.overview,
        updatedAtLocalMs: cachedDeriv.updatedAtMs,
      });
    } else {
      setDerivativesState(
        effectSym === 'BTCUSDT' && btcDerivatives
          ? { symbol: 'BTCUSDT', data: btcDerivatives, updatedAtLocalMs: Date.now() }
          : null,
      );
    }

    let lastDerivSyncMs = cachedDeriv?.updatedAtMs ?? 0;
    let activeDerivPollSeq = 0;

    const fetchDerivatives = (force = false) => {
      if (activeDerivPollSeq !== 0 && !force) return;
      const pollSeq = ++derivPollSeqRef.current;
      activeDerivPollSeq = pollSeq;
      const reqStartedAtMs = Date.now();
      void bridge
        .getDerivativesOverview(effectSym, '5m', force)
        .then((ov) => {
          if (!active || seq !== derivReqSeq.current || pollSeq !== derivPollSeqRef.current) return;
          const now = Date.now();
          lastDerivSyncMs = now;
          setDerivErrorState(null);
          setDerivativesState({
            symbol: effectSym,
            data: ov,
            updatedAtLocalMs: reqStartedAtMs,
          });
          onCacheDerivatives?.(effectSym, { overview: ov, updatedAtMs: now });
          if (effectSym === 'BTCUSDT') {
            onBtcDerivativesLoaded(ov);
          }
        })
        .catch((err) => {
          if (!active || seq !== derivReqSeq.current || pollSeq !== derivPollSeqRef.current) return;
          setDerivErrorState({
            symbol: effectSym,
            message: formatUserErrorZh(err, { proxyMode: proxyModeRef.current, symbol: effectSym }),
          });
          if (effectSym !== 'BTCUSDT' && !getCachedDerivatives?.(effectSym)) {
            setDerivativesState((prev) => (prev?.symbol === effectSym ? prev : null));
          }
        })
        .finally(() => {
          if (activeDerivPollSeq === pollSeq) {
            activeDerivPollSeq = 0;
          }
        });
    };
    retryDerivativesRef.current = () => fetchDerivatives(true);

    if (!cachedDeriv || Date.now() - cachedDeriv.updatedAtMs >= DERIVATIVES_CACHE_TTL_MS) {
      fetchDerivatives();
    }

    const refreshTimerId = window.setInterval(() => {
      if (typeof document !== 'undefined' && document.hidden) return;
      if (Date.now() - lastDerivSyncMs < DERIVATIVES_MIN_POLL_GAP_MS) return;
      fetchDerivatives();
    }, DERIVATIVES_REFRESH_INTERVAL_MS);

    const handleVisibilityChange = () => {
      if (typeof document === 'undefined' || document.hidden || !active) return;
      if (Date.now() - lastDerivSyncMs >= DERIVATIVES_REFRESH_INTERVAL_MS) {
        fetchDerivatives();
      }
    };
    if (typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', handleVisibilityChange);
    }

    let unlistenDerivUpdate: (() => void) | undefined;
    void bridge
      .onDerivativesOverviewUpdated((ov) => {
        if (!active || seq !== derivReqSeq.current) return;
        if (ov.symbol.toUpperCase() !== effectSym || ov.period !== '5m') return;
        derivPollSeqRef.current += 1;
        const now = Date.now();
        lastDerivSyncMs = now;
        setDerivErrorState(null);
        setDerivativesState({
          symbol: effectSym,
          data: ov,
          updatedAtLocalMs: now,
        });
        onCacheDerivatives?.(effectSym, { overview: ov, updatedAtMs: now });
      })
      .then((fn) => {
        if (!active) {
          fn();
        } else {
          unlistenDerivUpdate = fn;
        }
      })
      .catch((err) => {
        console.warn('[bcm] futures onDerivativesOverviewUpdated subscribe failed:', err);
        if (active) {
          setDerivErrorState((prev) =>
            prev ?? {
              symbol: effectSym,
              message: `衍生品推送订阅失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`,
            },
          );
        }
      });

    let unlistenMarkPrice: (() => void) | undefined;
    void bridge
      .onFuturesMarkPriceUpdate((mp) => {
        if (!active || seq !== derivReqSeq.current) return;
        if (mp.symbol.toUpperCase() !== effectSym) return;
        if (!Number.isFinite(mp.mark_price) || mp.mark_price <= 0) return;
        const now = Date.now();
        lastMarketFrameAtRef.current = now;
        setLiveMarkExpired(false);
        if (streamStaleRef.current) setStreamStale(false);
        setLiveMarkState({
          symbol: effectSym,
          data: mp,
          receivedAtMs: now,
        });
      })
      .then((fn) => {
        if (!active) {
          fn();
        } else {
          unlistenMarkPrice = fn;
        }
      })
      .catch((err) => {
        console.warn('[bcm] onFuturesMarkPriceUpdate subscribe failed:', err);
        if (active) setStreamStale(true);
      });

    return () => {
      active = false;
      retryDerivativesRef.current = null;
      derivReqSeq.current += 1;
      window.clearInterval(refreshTimerId);
      if (typeof document !== 'undefined') {
        document.removeEventListener('visibilitychange', handleVisibilityChange);
      }
      unlistenDerivUpdate?.();
      unlistenMarkPrice?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bridge, activeSymbolNorm]);

  const lastHandledProxyCacheEpochRef = useRef(activeCacheEpoch);
  useEffect(() => {
    if (activeCacheEpoch === lastHandledProxyCacheEpochRef.current) return;
    lastHandledProxyCacheEpochRef.current = activeCacheEpoch;
    marketByKeyRef.current.clear();
    fetchedAtMsByKeyRef.current.clear();
    pendingInitialWsBarsRef.current.clear();
    comparisonCacheRef.current = null;
    latestMarketRef.current = {
      snap: null,
      klines: [],
      depth: null,
      recentTrades: [],
      spec: defaultSymbolTradeSpec(activeSymbolNorm),
      fetchedAtMs: 0,
      epoch: activeCacheEpoch,
    };
    setMarketSnapState(null);
    setKlineState({ symbol: activeSymbolNorm, interval, closedBars: [], tailBar: null });
    bookStore.clear(activeSymbolNorm);
    setSpecState({ symbol: activeSymbolNorm, spec: defaultSymbolTradeSpec(activeSymbolNorm), isLiveSpec: false });
    setDerivErrorState(null);
    void loadMarketData(activeSymbolNorm, interval, true, true);
    retryDerivativesRef.current?.();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeCacheEpoch]);

  useEffect(() => {
    const effectSym = activeSymbolNorm;
    const effectTf = interval;
    const capturedEpoch = cacheEpochRef.current;
    const cached = getCachedMarket?.(`${effectSym}:${effectTf}`);
    if (!cached) {
      setMarketSnapState(null);
      setKlineState({ symbol: effectSym, interval: effectTf, closedBars: [], tailBar: null });
      bookStore.clear(effectSym);
      setSpecState({ symbol: effectSym, spec: defaultSymbolTradeSpec(effectSym), isLiveSpec: false });
    }
    setPanOffset(0);
    setHoverIdx(null);
    setHoverY(null);
    setChartErrorState(null);
    setStaleMarketWarning(null);
    void loadMarketData(effectSym, effectTf);
    return () => {
      persistLiveMarketToCache(effectSym, effectTf, capturedEpoch);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bridge, activeSymbolNorm, interval]);

  const lastHandledResumeSeqRef = useRef(resumeResyncSeq);
  useEffect(() => {
    if (resumeResyncSeq <= 0 || resumeResyncSeq === lastHandledResumeSeqRef.current) return;
    lastHandledResumeSeqRef.current = resumeResyncSeq;
    const wsAgeMs =
      lastMarketFrameAtRef.current > 0
        ? Date.now() - lastMarketFrameAtRef.current
        : Number.POSITIVE_INFINITY;
    if (!streamStale && klines.length > 0 && wsAgeMs <= LIVE_MARK_STALE_MS) {
      return;
    }
    void loadMarketData(activeSymbolNorm, interval, true);
    retryDerivativesRef.current?.();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [resumeResyncSeq]);

  const lastHandledOnlineSeqRef = useRef(onlineResyncSeq);
  useEffect(() => {
    if (onlineResyncSeq <= 0 || onlineResyncSeq === lastHandledOnlineSeqRef.current) return;
    lastHandledOnlineSeqRef.current = onlineResyncSeq;
    void loadMarketData(activeSymbolNorm, interval, true);
    retryDerivativesRef.current?.();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [onlineResyncSeq]);

  useEffect(() => {
    if (!storageProfileReady) return;
    const targetKey = getCopySizerStorageKey(storageProfile);
    if (hydratedCopySizerKeyRef.current === targetKey) return;
    hydratedCopySizerKeyRef.current = targetKey;
    const loadedState = loadCopySizerStorageState(storageProfile);
    const loaded = loadedState.prefs;
    if (loadedState.futureVersion) {
      setCopySizerStorageWarning(COPY_SIZER_FUTURE_VERSION_WARNING);
    } else {
      setCopySizerStorageWarning((prev) =>
        prev === COPY_SIZER_FUTURE_VERSION_WARNING ? null : prev,
      );
    }
    if (!userEditedCopyFieldsRef.current.has('capitalInput')) {
      setCapitalInput(initialViewPrefs?.capitalInput ?? loaded.capitalInput);
    }
    if (!userEditedCopyFieldsRef.current.has('copyRatio')) {
      setCopyRatio(initialViewPrefs?.copyRatio ?? loaded.copyRatio);
    }
    if (!userEditedCopyFieldsRef.current.has('stopLossPctInput')) {
      setStopLossPctInput(initialViewPrefs?.stopLossPctInput ?? loaded.stopLossPctInput);
    }
    setHydratedCopySizerStorageKey(targetKey);
  }, [storageProfile, storageProfileReady, initialViewPrefs]);

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const targetKey = getCopySizerStorageKey(storageProfile);
    const onStorage = (ev: StorageEvent) => {
      if (ev.key !== targetKey) return;
      const parsed = parseCopySizerStorageRaw(ev.newValue);
      if (parsed.parseFailed) return;
      if (parsed.futureVersion) {
        setCopySizerStorageWarning(COPY_SIZER_FUTURE_VERSION_WARNING);
      } else {
        setCopySizerStorageWarning((prev) =>
          prev === COPY_SIZER_FUTURE_VERSION_WARNING ? null : prev,
        );
      }
      hasEditedCopySizerRef.current = false;
      userEditedCopyFieldsRef.current.clear();
      setCapitalInput(parsed.prefs.capitalInput);
      setCopyRatio(parsed.prefs.copyRatio);
      setStopLossPctInput(parsed.prefs.stopLossPctInput);
    };
    window.addEventListener('storage', onStorage);
    return () => window.removeEventListener('storage', onStorage);
  }, [storageProfile]);

  useEffect(() => {
    if (!storageProfileReady || !hasEditedCopySizerRef.current) return;
    const targetKey = getCopySizerStorageKey(storageProfile);
    if (hydratedCopySizerStorageKey !== targetKey) return;
    const saved = saveCopySizerPrefs(
      {
        capitalInput,
        copyRatio,
        stopLossPctInput,
      },
      storageProfile,
    );
    setCopySizerStorageWarning(
      saved.ok
        ? null
        : saved.futureVersionBlocked
          ? COPY_SIZER_FUTURE_VERSION_WARNING
          : '本地算仓偏好保存失败（存储空间受限或已禁用），当前设置仅在本次会话保留',
    );
    onChangeViewPrefs?.(viewPrefsRef.current);
  }, [
    capitalInput,
    copyRatio,
    stopLossPctInput,
    onChangeViewPrefs,
    storageProfile,
    storageProfileReady,
    hydratedCopySizerStorageKey,
  ]);

  useEffect(() => {
    return () => {
      cleanupDragRef.current?.();
      marketReqSeq.current += 1;
      derivReqSeq.current += 1;
      compareReqSeq.current += 1;
      pendingInitialWsBarsRef.current.clear();
      if (compareDebounceTimerRef.current !== null) {
        window.clearTimeout(compareDebounceTimerRef.current);
        compareDebounceTimerRef.current = null;
      }
      onChangeViewPrefs?.(viewPrefsRef.current);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    let mounted = true;
    let unlistenKline: (() => void) | undefined;
    let unlistenDepth: (() => void) | undefined;
    let unlistenTrade: (() => void) | undefined;
    let unlistenWsStatus: (() => void) | undefined;
    let unlistenBackfill: (() => void) | undefined;
    let unlistenBackfillError: (() => void) | undefined;

    lastMarketFrameAtRef.current = Date.now();
    lastWsReportedFrameAtMsRef.current = 0;
    lastWsKlineAtMsRef.current = 0;
    let backfillBaselineAtMs = Date.now();
    let lastSeenConnectedAtMs: number | null = null;
    setStreamStale(false);
    setWsReconnecting(false);
    wsBackfillErrorActiveRef.current = false;
    setWsLastError(null);
    const staleTimerId = window.setInterval(() => {
      if (!mounted) return;
      if (typeof document !== 'undefined' && document.hidden) return;
      const now = Date.now();
      const last = lastMarketFrameAtRef.current;
      const nextStale = last > 0 && now - last > 15_000;
      if (streamStaleRef.current !== nextStale) {
        setStreamStale(nextStale);
      }
    }, 3_000);

    const flushPendingTrades = () => {
      tradeFlushTimerRef.current = null;
      if (!mounted || pendingTradesRef.current.length === 0) return;
      const batch = pendingTradesRef.current.filter(
        (t) =>
          Number.isFinite(t.price) &&
          t.price > 0 &&
          Number.isFinite(t.qty) &&
          t.qty > 0 &&
          Number.isFinite(t.timestamp_ms),
      );
      pendingTradesRef.current = [];
      if (batch.length === 0) return;
      lastTradeFlushAtRef.current = Date.now();
      const latest = batch[batch.length - 1];

      setLiveTradeTick((prev) =>
        prev &&
        prev.symbol === latest.symbol &&
        prev.price === latest.price &&
        prev.timestamp_ms === latest.timestamp_ms
          ? prev
          : latest,
      );
      bookStore.appendTrades(activeSymbolNorm, batch);
      setKlineState((prev) => {
        if (prev.symbol !== activeSymbolNorm || prev.interval !== interval || !prev.tailBar) {
          return prev;
        }
        const last = prev.tailBar;
        if (latest.timestamp_ms < last.open_time_ms) return prev;
        let high = last.high;
        let low = last.low;
        for (const tick of batch) {
          if (tick.timestamp_ms >= last.open_time_ms) {
            if (tick.price > high) high = tick.price;
            if (tick.price < low) low = tick.price;
          }
        }
        if (last.close === latest.price && last.high === high && last.low === low) {
          return prev;
        }
        return {
          ...prev,
          tailBar: {
            ...last,
            close: latest.price,
            high,
            low,
          },
        };
      });
    };

    void bridge
      .onFuturesKlineUpdate((upd) => {
        if (
          !mounted ||
          upd.symbol.toUpperCase() !== activeSymbolNorm ||
          upd.interval !== interval ||
          !isValidKlineBar(upd.bar)
        ) {
          return;
        }
        const safeBar: KlineBar = {
          ...upd.bar,
          volume: Number.isFinite(upd.bar.volume) && upd.bar.volume >= 0 ? upd.bar.volume : 0,
        };
        lastWsKlineAtMsRef.current = Date.now();
        lastMarketFrameAtRef.current = lastWsKlineAtMsRef.current;
        if (streamStaleRef.current) setStreamStale(false);
        setKlineState((prev) => {
          if (prev.symbol !== activeSymbolNorm || prev.interval !== interval || !prev.tailBar) {
            const cacheKey = `${activeSymbolNorm}:${interval}`;
            const curSnap = latestMarketRef.current.snap;
            if (!curSnap || curSnap.symbol !== activeSymbolNorm) {
              const existingBuf = pendingInitialWsBarsRef.current.get(cacheKey) ?? [];
              const nextBuf = [...existingBuf.filter((b) => b.open_time_ms !== safeBar.open_time_ms), safeBar].slice(-10);
              setLruMapEntry(
                pendingInitialWsBarsRef.current,
                cacheKey,
                nextBuf,
                MAX_PENDING_INITIAL_WS_BAR_KEYS,
              );
              return prev;
            }
            return { symbol: activeSymbolNorm, interval, closedBars: [], tailBar: safeBar };
          }
          const last = prev.tailBar;
          if (safeBar.open_time_ms === last.open_time_ms) {
            if (
              last.open === safeBar.open &&
              last.high === safeBar.high &&
              last.low === safeBar.low &&
              last.close === safeBar.close &&
              last.volume === safeBar.volume
            ) {
              return prev;
            }
            return { ...prev, tailBar: safeBar };
          }
          if (safeBar.open_time_ms > last.open_time_ms) {
            const nextClosed = [...prev.closedBars, last].slice(-199);
            return { ...prev, closedBars: nextClosed, tailBar: safeBar };
          }
          return prev;
        });
      })
      .then((fn) => {
        if (!mounted) {
          fn();
        } else {
          unlistenKline = fn;
        }
      })
      .catch((err) => {
        console.warn('[bcm] onFuturesKlineUpdate subscribe failed:', err);
        if (mounted) {
          setStreamStale(true);
          setWsLastError(
            (prev) => prev ?? formatUserErrorZh(err, { proxyMode: proxyModeRef.current, symbol: activeSymbolNorm }),
          );
        }
      });

    void bridge
      .onFuturesDepthUpdate((ob) => {
        if (!mounted || ob.symbol.toUpperCase() !== activeSymbolNorm) return;
        lastMarketFrameAtRef.current = Date.now();
        if (streamStaleRef.current) setStreamStale(false);
        bookStore.setDepth(activeSymbolNorm, ob);
      })
      .then((fn) => {
        if (!mounted) {
          fn();
        } else {
          unlistenDepth = fn;
        }
      })
      .catch((err) => {
        console.warn('[bcm] onFuturesDepthUpdate subscribe failed:', err);
        if (mounted) {
          setStreamStale(true);
          setWsLastError(
            (prev) => prev ?? formatUserErrorZh(err, { proxyMode: proxyModeRef.current, symbol: activeSymbolNorm }),
          );
        }
      });

    void bridge
      .onFuturesTradeTick((tr) => {
        if (!mounted || tr.symbol.toUpperCase() !== activeSymbolNorm) return;
        lastMarketFrameAtRef.current = Date.now();
        if (streamStaleRef.current) setStreamStale(false);
        pendingTradesRef.current.push(tr);
        const elapsed = Date.now() - lastTradeFlushAtRef.current;
        if (elapsed >= TRADE_TICK_COALESCE_MS) {
          if (tradeFlushTimerRef.current !== null) {
            window.clearTimeout(tradeFlushTimerRef.current);
            tradeFlushTimerRef.current = null;
          }
          flushPendingTrades();
        } else if (tradeFlushTimerRef.current === null) {
          tradeFlushTimerRef.current = window.setTimeout(
            flushPendingTrades,
            Math.max(10, TRADE_TICK_COALESCE_MS - elapsed),
          );
        }
      })
      .then((fn) => {
        if (!mounted) {
          fn();
        } else {
          unlistenTrade = fn;
        }
      })
      .catch((err) => {
        console.warn('[bcm] onFuturesTradeTick subscribe failed:', err);
        if (mounted) {
          setStreamStale(true);
          setWsLastError(
            (prev) => prev ?? formatUserErrorZh(err, { proxyMode: proxyModeRef.current, symbol: activeSymbolNorm }),
          );
        }
      });

    void bridge
      .getFuturesWsStatus?.()
      ?.then((st) => {
        if (mounted && st && st.symbol.toUpperCase() === activeSymbolNorm) {
          const nextReconnecting = Boolean(st.reconnecting || !st.connected);
          setWsReconnecting((prev) => (prev === nextReconnecting ? prev : nextReconnecting));
          if (st.last_error && st.last_error.trim() && (nextReconnecting || !st.connected)) {
            setWsLastError(
              formatUserErrorZh(st.last_error, {
                proxyMode: proxyModeRef.current,
                symbol: activeSymbolNorm,
              }),
            );
          } else if (st.connected && !st.reconnecting && !st.last_error) {
            setWsLastError(null);
          }
          if (st.connected && typeof st.connected_at_ms === 'number' && st.connected_at_ms > 0) {
            lastSeenConnectedAtMs = st.connected_at_ms;
            backfillBaselineAtMs = Math.min(backfillBaselineAtMs, st.connected_at_ms);
          }
          if (typeof st.last_frame_at_ms === 'number' && st.last_frame_at_ms > 0) {
            lastWsReportedFrameAtMsRef.current = Math.max(
              lastWsReportedFrameAtMsRef.current,
              st.last_frame_at_ms,
            );
            if (Date.now() - st.last_frame_at_ms > 15_000) {
              setStreamStale(true);
            }
          }
        }
      })
      ?.catch((err) => {
        console.warn('[bcm] getFuturesWsStatus failed:', err);
      });

    void bridge
      .onFuturesWsStatus?.((st) => {
        if (!mounted || st.symbol.toUpperCase() !== activeSymbolNorm) return;
        const nextReconnecting = Boolean(st.reconnecting || !st.connected);
        setWsReconnecting((prev) => (prev === nextReconnecting ? prev : nextReconnecting));
        if (st.last_error && st.last_error.trim() && (nextReconnecting || !st.connected)) {
          wsBackfillErrorActiveRef.current = false;
          setWsLastError(
            formatUserErrorZh(st.last_error, {
              proxyMode: proxyModeRef.current,
              symbol: activeSymbolNorm,
            }),
          );
        } else if (st.connected && !st.reconnecting) {
          wsBackfillErrorActiveRef.current = false;
          setWsLastError(null);
        }
        if (
          st.connected &&
          typeof st.connected_at_ms === 'number' &&
          st.connected_at_ms > 0 &&
          st.connected_at_ms !== lastSeenConnectedAtMs
        ) {
          lastSeenConnectedAtMs = st.connected_at_ms;
          backfillBaselineAtMs = st.connected_at_ms;
        }
        if (typeof st.last_frame_at_ms === 'number' && st.last_frame_at_ms > 0) {
          const advanced = st.last_frame_at_ms > lastWsReportedFrameAtMsRef.current;
          if (advanced) {
            lastWsReportedFrameAtMsRef.current = st.last_frame_at_ms;
          }
          const isRecent = Date.now() - st.last_frame_at_ms <= 15_000;
          if (st.connected && advanced && isRecent) {
            lastMarketFrameAtRef.current = Date.now();
            setStreamStale((prev) => (prev ? false : prev));
          } else if (!isRecent) {
            setStreamStale(true);
          }
        }
      })
      ?.then((fn) => {
        if (!mounted) fn();
        else unlistenWsStatus = fn;
      })
      ?.catch((err) => {
        console.warn('[bcm] onFuturesWsStatus subscribe failed:', err);
        if (mounted) {
          setStreamStale(true);
          setWsLastError(
            (prev) => prev ?? formatUserErrorZh(err, { proxyMode: proxyModeRef.current, symbol: activeSymbolNorm }),
          );
        }
      });

    void bridge
      .onFuturesMarketBackfill?.((snap) => {
        if (
          !mounted ||
          snap.symbol.toUpperCase() !== activeSymbolNorm ||
          snap.interval !== interval
        ) {
          return;
        }
        marketReqSeq.current += 1;
        const now = Date.now();
        const cacheKey = `${activeSymbolNorm}:${interval}`;
        lastMarketFrameAtRef.current = now;
        setLruMapEntry(
          fetchedAtMsByKeyRef.current,
          cacheKey,
          now,
          MAX_FUTURES_MARKET_CACHE_ENTRIES,
        );
        latestMarketRef.current.fetchedAtMs = now;
        const cleanKlines = sanitizeKlineBars(snap.klines);
        const bufferedBars = pendingInitialWsBarsRef.current.get(cacheKey) ?? [];
        pendingInitialWsBarsRef.current.delete(cacheKey);
        const mergedKlines = mergeKlineSeries(cleanKlines, bufferedBars);
        const cleanSnap = mergedKlines === snap.klines ? snap : { ...snap, klines: mergedKlines };
        setLoadingChart(false);
        setChartErrorState(null);
        if (streamStaleRef.current) setStreamStale(false);
        if (wsBackfillErrorActiveRef.current) {
          wsBackfillErrorActiveRef.current = false;
          setWsLastError(null);
        }
        setMarketSnapState({ symbol: activeSymbolNorm, interval, snap: cleanSnap });
        setKlineState((prev) =>
          mergeSnapshotKlinesWithLive(
            prev,
            mergedKlines,
            activeSymbolNorm,
            interval,
            backfillBaselineAtMs,
            lastWsKlineAtMsRef.current,
          ),
        );
        bookStore.mergeSnapshot(
          activeSymbolNorm,
          cleanSnap.depth ?? null,
          Array.isArray(cleanSnap.recent_trades) ? cleanSnap.recent_trades : EMPTY_TRADES,
        );
        setSpecState({
          symbol: activeSymbolNorm,
          spec: cleanSnap.spec ?? defaultSymbolTradeSpec(activeSymbolNorm),
          isLiveSpec: Boolean(cleanSnap.spec),
        });
        onCacheMarket?.(cacheKey, {
          snap: cleanSnap,
          updatedAtMs: now,
        });
      })
      ?.then((fn) => {
        if (!mounted) fn();
        else unlistenBackfill = fn;
      })
      ?.catch((err) => {
        console.warn('[bcm] onFuturesMarketBackfill subscribe failed:', err);
        if (mounted) {
          setStreamStale(true);
          setWsLastError(
            (prev) => prev ?? formatUserErrorZh(err, { proxyMode: proxyModeRef.current, symbol: activeSymbolNorm }),
          );
        }
      });

    void bridge
      .onFuturesMarketBackfillError?.((errEv) => {
        if (
          !mounted ||
          errEv.symbol.toUpperCase() !== activeSymbolNorm ||
          errEv.interval !== interval
        ) {
          return;
        }
        wsBackfillErrorActiveRef.current = true;
        setStreamStale(true);
        setWsLastError(
          formatUserErrorZh(errEv.message, {
            proxyMode: proxyModeRef.current,
            symbol: activeSymbolNorm,
          }),
        );
      })
      ?.then((fn) => {
        if (!mounted) fn();
        else unlistenBackfillError = fn;
      })
      ?.catch((err) => {
        console.warn('[bcm] onFuturesMarketBackfillError subscribe failed:', err);
      });

    return () => {
      mounted = false;
      window.clearInterval(staleTimerId);
      pendingTradesRef.current = [];
      if (tradeFlushTimerRef.current !== null) {
        window.clearTimeout(tradeFlushTimerRef.current);
        tradeFlushTimerRef.current = null;
      }
      unlistenKline?.();
      unlistenDepth?.();
      unlistenTrade?.();
      unlistenWsStatus?.();
      unlistenBackfill?.();
      unlistenBackfillError?.();
    };
  }, [bridge, activeSymbolNorm, interval]);

  useEffect(() => {
    if (!liveMarkState || liveMarkState.symbol !== activeSymbolNorm) return;
    const checkExpiry = () => {
      if (typeof document !== 'undefined' && document.hidden) return false;
      if (Date.now() - liveMarkState.receivedAtMs > LIVE_MARK_STALE_MS) {
        setLiveMarkExpired(true);
        return true;
      }
      return false;
    };
    if (checkExpiry()) return undefined;
    const remainingMs = Math.max(
      0,
      LIVE_MARK_STALE_MS - (Date.now() - liveMarkState.receivedAtMs) + 50,
    );
    const timerId = window.setTimeout(() => {
      checkExpiry();
    }, remainingMs);
    const onVisibilityChange = () => {
      if (typeof document !== 'undefined' && !document.hidden) {
        checkExpiry();
      }
    };
    if (typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', onVisibilityChange);
    }
    return () => {
      window.clearTimeout(timerId);
      if (typeof document !== 'undefined') {
        document.removeEventListener('visibilitychange', onVisibilityChange);
      }
    };
  }, [liveMarkState, activeSymbolNorm]);

  const activeDerivError =
    derivErrorState && derivErrorState.symbol === activeSymbolNorm
      ? derivErrorState.message
      : null;

  const liveMark =
    liveMarkState && liveMarkState.symbol === activeSymbolNorm ? liveMarkState : null;
  const useLiveMark =
    liveMark !== null &&
    liveMark.data.mark_price > 0 &&
    !liveMarkExpired;
  const activeMarkPrice = useLiveMark
    ? liveMark.data.mark_price
    : (derivatives?.mark_price ?? null);
  const activeFundingRatePct = useLiveMark
    ? (liveMark.data.funding_rate_pct ?? derivatives?.funding_rate_pct ?? null)
    : (derivatives?.funding_rate_pct ?? null);

  const subscribedTick = useTicker(tickerStore, activeSymbolNorm);
  const activeTick = subscribedTick ?? tickMap?.[activeSymbolNorm];
  const latestBar = klines.length > 0 ? klines[klines.length - 1] : null;
  const activeTradeTick =
    liveTradeTick && liveTradeTick.symbol.toUpperCase() === activeSymbolNorm ? liveTradeTick : null;
  const finitePositive = (val: unknown): number | null =>
    isFiniteNumber(val) && val > 0 ? val : null;
  const refPrice =
    activeTradeTick &&
    (!activeTick || activeTradeTick.timestamp_ms >= activeTick.event_time_ms) &&
    finitePositive(activeTradeTick.price) !== null
      ? activeTradeTick.price
      : (finitePositive(activeTick?.last_price) ??
        finitePositive(latestBar?.close) ??
        finitePositive(activeMarkPrice) ??
        0);
  const symbolSpec = useMemo(() => {
    if (refPrice <= 0) return rawSymbolSpec;
    const isFallbackSpec =
      !rawSpecIsLive &&
      !isKnownSymbolTradeSpec(activeSymbolNorm) &&
      rawSymbolSpec.price_precision === 3;
    const belowTickFloor = Math.abs(refPrice) < 0.5 * 10 ** -rawSymbolSpec.price_precision;
    if (!belowTickFloor && !(isFallbackSpec && refPrice < 1)) {
      return rawSymbolSpec;
    }
    const widenedPrecision = Math.max(
      rawSymbolSpec.price_precision,
      smartPriceDecimals(refPrice, activeSymbolNorm),
    );
    if (widenedPrecision <= rawSymbolSpec.price_precision) {
      return rawSymbolSpec;
    }
    return {
      ...rawSymbolSpec,
      price_precision: widenedPrecision,
      tick_size: 10 ** -widenedPrecision,
    };
  }, [rawSymbolSpec, rawSpecIsLive, refPrice, activeSymbolNorm]);
  const rawChangePct =
    activeTick &&
    isFiniteNumber(activeTick.last_price) &&
    activeTick.last_price > 0 &&
    isFiniteNumber(activeTick.open_price) &&
    activeTick.open_price > 0
      ? ((activeTick.last_price - activeTick.open_price) / activeTick.open_price) * 100
      : null;
  const priceChangePct = isFiniteNumber(rawChangePct) ? rawChangePct : null;

  const watchedIdSet = useMemo(
    () => new Set(watchedTraders.map((w) => w.portfolio_id)),
    [watchedTraders],
  );

  const benchTraderCandidates = useMemo(() => {
    const out: { id: string; nickname: string; snap: TraderFullSnapshot; isWatched: boolean }[] = [];
    for (const w of watchedTraders) {
      const snap = traderSnapshots[w.portfolio_id];
      if (snap) {
        out.push({
          id: w.portfolio_id,
          nickname: snap.nickname || w.nickname,
          snap,
          isWatched: true,
        });
      }
    }
    if (benchmarkTraderId && !out.some((item) => item.id === benchmarkTraderId)) {
      const benchSnap = traderSnapshots[benchmarkTraderId];
      if (benchSnap) {
        out.push({
          id: benchmarkTraderId,
          nickname: benchSnap.nickname,
          snap: benchSnap,
          isWatched: watchedIdSet.has(benchmarkTraderId),
        });
      }
    }
    return out;
  }, [watchedTraders, traderSnapshots, benchmarkTraderId, watchedIdSet]);

  const activeBenchSnap =
    (benchmarkTraderId ? traderSnapshots[benchmarkTraderId] : undefined) ??
    benchTraderCandidates.find((item) => item.isWatched)?.snap;
  const isBenchWatched = activeBenchSnap ? watchedIdSet.has(activeBenchSnap.portfolio_id) : false;

  const prevTraderOverlayLinesRef = useRef<TraderOverlayLine[]>(EMPTY_TRADER_OVERLAY_LINES);
  const traderOverlayLines = useMemo<TraderOverlayLine[]>(() => {
    const out: TraderOverlayLine[] = [];
    const seen = new Set<string>();
    const appendForSnap = (
      portfolioId: string,
      nickname: string,
      snap: TraderFullSnapshot,
      isBenchmark: boolean,
      isTemporaryBenchmark: boolean,
    ) => {
      const effLev = snap.leverage_summary.effective_leverage;
      const isHighRiskInfiniteLev =
        snap.positions.length > 0 &&
        !isFiniteNumber(effLev) &&
        (!isFiniteNumber(snap.margin_balance_usdt) ||
          snap.margin_balance_usdt <= 0.01 ||
          !isFiniteNumber(snap.leverage_summary.dynamic_equity_usdt) ||
          snap.leverage_summary.dynamic_equity_usdt <= 0.01);
      for (const pos of snap.positions) {
        if (pos.symbol.toUpperCase() === activeSymbolNorm) {
          out.push({
            portfolioId,
            nickname,
            isBenchmark,
            isTemporaryBenchmark,
            pos,
            liqPrice: isHighRiskInfiniteLev
              ? null
              : estimatePositionLiquidationPrice(pos, effLev),
            effectiveLev: effLev,
            isHighRiskInfiniteLev,
          });
        }
      }
    };

    for (const w of watchedTraders) {
      seen.add(w.portfolio_id);
      const snap = traderSnapshots[w.portfolio_id];
      if (!snap) continue;
      appendForSnap(
        w.portfolio_id,
        snap.nickname || w.nickname,
        snap,
        w.portfolio_id === benchmarkTraderId,
        false,
      );
    }

    if (activeBenchSnap && !seen.has(activeBenchSnap.portfolio_id)) {
      appendForSnap(
        activeBenchSnap.portfolio_id,
        activeBenchSnap.nickname,
        activeBenchSnap,
        true,
        true,
      );
    }

    if (areTraderOverlayLinesEqual(prevTraderOverlayLinesRef.current, out)) {
      return prevTraderOverlayLinesRef.current;
    }
    prevTraderOverlayLinesRef.current = out;
    return out;
  }, [watchedTraders, traderSnapshots, activeSymbolNorm, benchmarkTraderId, activeBenchSnap]);

  const allWatchedPositions = useMemo(
    () =>
      watchedTraders.flatMap((w) => {
        const sn = traderSnapshots[w.portfolio_id];
        if (!sn) return [];
        return sn.positions.map((pos) => ({
          portfolioId: w.portfolio_id,
          nickname: sn.nickname || w.nickname,
          effectiveLev: sn.leverage_summary.effective_leverage,
          pos,
        }));
      }),
    [watchedTraders, traderSnapshots],
  );

  const liquidationBands = useMemo(() => {
    if (!showLiqOverlay) return EMPTY_LIQ_BANDS;
    const baseBands = derivatives?.liquidation_bands ?? [];
    if (
      baseBands.length === 0 ||
      !derivatives ||
      activeMarkPrice === null ||
      activeMarkPrice <= 0
    ) {
      return baseBands;
    }
    return reanchorLiquidationBands(baseBands, derivatives.mark_price, activeMarkPrice);
  }, [showLiqOverlay, derivatives, activeMarkPrice]);

  const totalBarsCount = closedBars.length + (tailBar ? 1 : 0);
  const { startIdx, endIdx } = useMemo(() => {
    if (totalBarsCount === 0) return { startIdx: 0, endIdx: 0 };
    const count = Math.min(totalBarsCount, sanitizeVisibleCount(visibleCount));
    const safeOffset = isFiniteNumber(panOffset) && panOffset >= 0 ? panOffset : 0;
    const maxOffset = Math.max(0, totalBarsCount - count);
    const clampedOffset = Math.min(maxOffset, safeOffset);
    const end = totalBarsCount - clampedOffset;
    const start = Math.max(0, end - count);
    return { startIdx: start, endIdx: end };
  }, [totalBarsCount, visibleCount, panOffset]);

  const hasLiveTailInView = Boolean(tailBar && endIdx === totalBarsCount);
  const closedEndIdx = hasLiveTailInView
    ? Math.min(closedBars.length, endIdx - 1)
    : Math.min(closedBars.length, endIdx);
  const closedVisibleBars = useMemo(
    () => closedBars.slice(startIdx, closedEndIdx),
    [closedBars, startIdx, closedEndIdx],
  );
  const liveTailFallback = closedVisibleBars.length === 0 && hasLiveTailInView ? tailBar : null;
  const visibleBars = useMemo(
    () =>
      hasLiveTailInView && tailBar
        ? [...closedVisibleBars, tailBar]
        : closedVisibleBars,
    [closedVisibleBars, hasLiveTailInView, tailBar],
  );
  const visibleBarsCount = visibleBars.length;
  const symbolCycleList = useMemo(() => {
    const out: string[] = [];
    const seen = new Set<string>();
    const pushSym = (raw: string | null | undefined) => {
      if (!raw) return;
      const mapped = mapSymbolToUsdmChart(raw) ?? raw.toUpperCase();
      if (!mapped || seen.has(mapped)) return;
      seen.add(mapped);
      out.push(mapped);
    };
    for (const sym of QUICK_FUTURES_SYMBOLS) {
      pushSym(sym);
    }
    for (const w of watchedTraders) {
      const snap = traderSnapshots[w.portfolio_id];
      if (!snap) continue;
      for (const pos of snap.positions) {
        pushSym(pos.symbol);
      }
    }
    pushSym(activeSymbolNorm);
    return out;
  }, [watchedTraders, traderSnapshots, activeSymbolNorm]);
  const symbolCycleListRef = useRef<string[]>(symbolCycleList);
  symbolCycleListRef.current = symbolCycleList;
  const visibleBarsRef = useRef<KlineBar[]>(visibleBars);
  visibleBarsRef.current = visibleBars;

  const prefixMa7 = useMemo(() => computeSmaSeries(closedBars, 7), [closedBars]);
  const prefixMa25 = useMemo(() => computeSmaSeries(closedBars, 25), [closedBars]);
  const prefixMa99 = useMemo(() => computeSmaSeries(closedBars, 99), [closedBars]);
  const tailMa7 = useMemo(() => computeTailSma(closedBars, tailBar, 7), [closedBars, tailBar]);
  const tailMa25 = useMemo(() => computeTailSma(closedBars, tailBar, 25), [closedBars, tailBar]);
  const tailMa99 = useMemo(() => computeTailSma(closedBars, tailBar, 99), [closedBars, tailBar]);
  const liveTailSnapshotRef = useRef<{
    tailBar: KlineBar | null;
    tailMa7: number | null;
    tailMa25: number | null;
    tailMa99: number | null;
  }>({ tailBar: null, tailMa7: null, tailMa25: null, tailMa99: null });
  liveTailSnapshotRef.current = { tailBar, tailMa7, tailMa25, tailMa99 };

  const closedBoundsKey = `${activeSymbolNorm}:${interval}:${startIdx}:${closedEndIdx}:${closedBars.length}`;
  const [tailEnvelope, setTailEnvelope] = useState<{
    key: string;
    min: number;
    max: number;
    maxVol: number;
  } | null>(null);

  useEffect(() => {
    if (!hasLiveTailInView || !tailBar) return;
    const tVol = Number.isFinite(tailBar.volume) ? tailBar.volume : 0;
    setTailEnvelope((prev) => {
      if (!prev || prev.key !== closedBoundsKey) {
        return { key: closedBoundsKey, min: tailBar.low, max: tailBar.high, maxVol: tVol };
      }
      if (tailBar.low >= prev.min && tailBar.high <= prev.max && tVol <= prev.maxVol) {
        return prev;
      }
      return {
        key: closedBoundsKey,
        min: Math.min(prev.min, tailBar.low),
        max: Math.max(prev.max, tailBar.high),
        maxVol: Math.max(prev.maxVol, tVol),
      };
    });
  }, [tailBar, hasLiveTailInView, closedBoundsKey]);

  const activeEnvelope =
    tailEnvelope && tailEnvelope.key === closedBoundsKey ? tailEnvelope : null;
  const baseScaleBars = useMemo(() => {
    if (!hasLiveTailInView) return closedVisibleBars;
    if (liveTailFallback) return [liveTailFallback];
    if (!activeEnvelope) return closedVisibleBars;
    return [
      ...closedVisibleBars,
      {
        open_time_ms: 0,
        close_time_ms: 0,
        open: activeEnvelope.min,
        high: activeEnvelope.max,
        low: activeEnvelope.min,
        close: activeEnvelope.max,
        volume: 0,
        quote_volume: 0,
        is_closed: false,
      },
    ];
  }, [closedVisibleBars, hasLiveTailInView, liveTailFallback, activeEnvelope]);

  const closedMaxVol = useMemo(() => {
    let maxVol = 1e-9;
    for (const b of closedVisibleBars) {
      if (Number.isFinite(b.volume) && b.volume > maxVol) {
        maxVol = b.volume;
      }
    }
    return maxVol;
  }, [closedVisibleBars]);

  const baseMaxVol = useMemo(() => {
    const fallbackVol = liveTailFallback && Number.isFinite(liveTailFallback.volume) ? liveTailFallback.volume : 0;
    const envVol = hasLiveTailInView && activeEnvelope ? activeEnvelope.maxVol : 0;
    return Math.max(closedMaxVol, fallbackVol, envVol);
  }, [closedMaxVol, hasLiveTailInView, liveTailFallback, activeEnvelope]);

  const lastClosedBar = closedBars.length > 0 ? closedBars[closedBars.length - 1] : null;
  const baseScaleAnchorPrice = lastClosedBar?.close ?? activeMarkPrice ?? 0;
  const showEmptyChartLoading = visibleBarsCount === 0 && loadingChart;
  const effectiveChartHeight =
    chartViewportSize?.height || canvasRef.current?.clientHeight || getDefaultChartHeight();
  const effectiveChartHeightRef = useRef<number>(effectiveChartHeight);
  effectiveChartHeightRef.current = effectiveChartHeight;
  const showResetBtn =
    panOffset > 0 || visibleCount !== 80 || Math.abs(priceScaleFactor - 1) > 0.01;
  const activeTraderOverlayLines = showTraderOverlay ? traderOverlayLines : EMPTY_TRADER_OVERLAY_LINES;
  const scaleLiqBands = showLiqOverlay && fitAllLiqBands ? liquidationBands : EMPTY_LIQ_BANDS;
  const chartScale = useMemo(() => {
    if (baseScaleBars.length === 0) return null;
    return computeChartScale({
      width: chartViewportSize?.width || canvasRef.current?.clientWidth || 760,
      height: effectiveChartHeight,
      ohlcHudHeight,
      aboveBadgeHeight,
      belowBadgeHeight,
      showResetBtn,
      visibleBars: baseScaleBars,
      showTraderOverlay,
      fitTraderOverlay,
      traderOverlayLines: activeTraderOverlayLines,
      scaleAnchorPrice: baseScaleAnchorPrice,
      showLiqOverlay,
      fitAllLiqBands,
      liquidationBands: scaleLiqBands,
      priceScaleFactor,
      tickSize: symbolSpec.tick_size,
    });
  }, [
    chartViewportSize,
    effectiveChartHeight,
    ohlcHudHeight,
    aboveBadgeHeight,
    belowBadgeHeight,
    showResetBtn,
    baseScaleBars,
    showTraderOverlay,
    fitTraderOverlay,
    activeTraderOverlayLines,
    baseScaleAnchorPrice,
    showLiqOverlay,
    fitAllLiqBands,
    scaleLiqBands,
    priceScaleFactor,
    symbolSpec.tick_size,
  ]);
  const chartScaleRef = useRef(chartScale);
  chartScaleRef.current = chartScale;

  useLayoutEffect(() => {
    const { idx: curHoverIdx, y: curHoverY } = hoverStore.getState();
    if (hoverSourceRef.current !== 'keyboard' || curHoverIdx === null) return;
    const bar = visibleBars[curHoverIdx];
    if (!bar) return;
    const nextY = chartScale
      ? Math.min(chartScale.plotBot, Math.max(chartScale.topPad, chartScale.priceToY(bar.close)))
      : Math.round((effectiveChartHeight || getDefaultChartHeight()) * 0.45);
    if (Number.isFinite(nextY) && (curHoverY === null || Math.abs(curHoverY - nextY) >= 0.5)) {
      setHoverY(nextY);
    }
  }, [hoverStore, setHoverY, visibleBars, chartScale, effectiveChartHeight]);
  const outOfViewportTraderBadges = useMemo(() => {
    if (!showTraderOverlay || !chartScale || activeTraderOverlayLines.length === 0) return [];
    return summarizeOutOfViewportTraderOverlays({
      items: activeTraderOverlayLines.map((line) => ({
        id: `${line.portfolioId}-${line.pos.symbol}-${line.pos.side}`,
        nickname: line.nickname,
        isBenchmark: line.isBenchmark,
        entryPrice: line.pos.entry_price,
        liqPrice: line.liqPrice,
        entryPriceText: formatByPrecision(line.pos.entry_price, symbolSpec.price_precision),
        liqPriceText:
          line.liqPrice !== null
            ? formatByPrecision(line.liqPrice, symbolSpec.price_precision)
            : null,
      })),
      priceToY: chartScale.priceToY,
      topPad: chartScale.topPad,
      plotBot: chartScale.plotBot,
    });
  }, [
    showTraderOverlay,
    chartScale,
    activeTraderOverlayLines,
    symbolSpec.price_precision,
  ]);

  useEffect(() => {
    const cvs = canvasRef.current;
    if (!cvs) return;
    let rafId: number | null = null;
    const updateSize = (
      nextW: number,
      nextH: number,
      pixelW?: number,
      pixelH?: number,
    ) => {
      if (!Number.isFinite(nextW) || !Number.isFinite(nextH) || nextW <= 0 || nextH <= 0) {
        return;
      }
      const rawDpr =
        typeof window !== 'undefined' && Number.isFinite(window.devicePixelRatio) && window.devicePixelRatio > 0
          ? window.devicePixelRatio
          : 1;
      const nextDpr = getClampedDevicePixelRatio();
      const canUsePhysicalBox = Math.abs(rawDpr - nextDpr) < 1e-6;
      const nextPixW =
        canUsePhysicalBox && pixelW && Number.isFinite(pixelW) && pixelW > 0
          ? Math.round(pixelW)
          : undefined;
      const nextPixH =
        canUsePhysicalBox && pixelH && Number.isFinite(pixelH) && pixelH > 0
          ? Math.round(pixelH)
          : undefined;
      const pixDpr = nextPixW && nextPixH ? nextDpr : undefined;
      setChartViewportSize((prev) =>
        prev &&
        prev.width === nextW &&
        prev.height === nextH &&
        prev.pixelWidth === nextPixW &&
        prev.pixelHeight === nextPixH &&
        prev.pixelDpr === pixDpr
          ? prev
          : {
              width: nextW,
              height: nextH,
              pixelWidth: nextPixW,
              pixelHeight: nextPixH,
              pixelDpr: pixDpr,
            },
      );
      setDevicePixelRatio((prev) => (prev === nextDpr ? prev : nextDpr));
    };

    if (typeof ResizeObserver !== 'undefined') {
      const observer = new ResizeObserver((entries) => {
        const entry = entries[0];
        if (!entry) return;
        const dpBox = entry.devicePixelContentBoxSize?.[0];
        const nextW = entry.contentRect.width;
        const nextH = entry.contentRect.height;
        const pixW = dpBox?.inlineSize;
        const pixH = dpBox?.blockSize;
        if (rafId !== null) window.cancelAnimationFrame(rafId);
        rafId = window.requestAnimationFrame(() => {
          rafId = null;
          updateSize(nextW, nextH, pixW, pixH);
        });
      });
      try {
        observer.observe(cvs, { box: 'device-pixel-content-box' });
      } catch {
        observer.observe(cvs);
      }
      const rect = cvs.getBoundingClientRect?.();
      updateSize(rect?.width || cvs.clientWidth || 0, rect?.height || cvs.clientHeight || 0);
      return () => {
        if (rafId !== null) window.cancelAnimationFrame(rafId);
        observer.disconnect();
      };
    }

    const onResize = () => {
      const rect = cvs.getBoundingClientRect?.();
      updateSize(rect?.width || cvs.clientWidth || 0, rect?.height || cvs.clientHeight || 0);
    };
    onResize();
    window.addEventListener('resize', onResize);
    return () => {
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      window.removeEventListener('resize', onResize);
    };
  }, []);

  useEffect(() => {
    return observeElementHeight(ohlcOverlayRef.current, (h) => {
      setOhlcHudHeight((prev) => (prev === h ? prev : h));
    });
  }, [klines.length > 0, chartViewportSize?.width]);

  const hasAboveOutBadge = outOfViewportTraderBadges.some((b) => b.direction === 'above');
  const hasBelowOutBadge = outOfViewportTraderBadges.some((b) => b.direction === 'below');

  useEffect(() => {
    return observeElementHeight(aboveBadgeOverlayRef.current, (h) => {
      setAboveBadgeHeight((prev) => (prev === h ? prev : h));
    });
  }, [hasAboveOutBadge, chartViewportSize?.width]);

  useEffect(() => {
    return observeElementHeight(belowStackOverlayRef.current, (h) => {
      setBelowBadgeHeight((prev) => (prev === h ? prev : h));
    });
  }, [showResetBtn, hasBelowOutBadge, chartViewportSize?.width]);

  useEffect(() => {
    if (typeof window === 'undefined') return;
    let removeMediaListeners: Array<() => void> = [];
    let subscribedRawDpr: number | null = null;

    const readRawDpr = () =>
      Number.isFinite(window.devicePixelRatio) && window.devicePixelRatio > 0
        ? window.devicePixelRatio
        : 1;

    const addMqlListener = (query: string, onChange: () => void): MediaQueryList | null => {
      const mql = window.matchMedia(query);
      if (!mql) return null;
      if (typeof mql.addEventListener === 'function') {
        mql.addEventListener('change', onChange);
        removeMediaListeners.push(() => mql.removeEventListener('change', onChange));
      } else if (typeof mql.addListener === 'function') {
        mql.addListener(onChange);
        removeMediaListeners.push(() => mql.removeListener(onChange));
      }
      return mql;
    };

    const subscribeCurrentDpr = () => {
      for (const cleanup of removeMediaListeners) cleanup();
      removeMediaListeners = [];
      const rawDpr = readRawDpr();
      subscribedRawDpr = rawDpr;
      if (typeof window.matchMedia !== 'function') return;
      const handleDprChange = () => {
        syncDpr();
      };
      const exactMql = addMqlListener(`(resolution: ${rawDpr}dppx)`, handleDprChange);
      // Fractional Windows DPI (125%/150%/175%) or sub-0.5x browser zoom can cause float64 vs CSS float32
      // mismatch where exact `(resolution: ...dppx)` initializes with `matches === false` and never fires change.
      if (exactMql && !exactMql.matches) {
        const loVal = Math.max(0.05, rawDpr - 0.01);
        const hiVal = Math.max(loVal + 0.005, rawDpr + 0.01);
        const lo = loVal.toFixed(3);
        const hi = hiVal.toFixed(3);
        addMqlListener(`(min-resolution: ${lo}dppx) and (max-resolution: ${hi}dppx)`, handleDprChange);
      }
    };

    const syncDpr = (hintScaleFactor?: number) => {
      const rawDpr = readRawDpr();
      const dprChanged = subscribedRawDpr === null || Math.abs(rawDpr - subscribedRawDpr) > 1e-6;
      const clampedFromWindow = getClampedDevicePixelRatio();
      const next =
        !dprChanged &&
        typeof hintScaleFactor === 'number' &&
        Number.isFinite(hintScaleFactor) &&
        hintScaleFactor > 0
          ? Math.min(3, Math.max(1, hintScaleFactor))
          : clampedFromWindow;
      setDevicePixelRatio((prev) => (prev === next ? prev : next));
      if (dprChanged) {
        subscribeCurrentDpr();
      }
    };

    const onWindowSyncDpr = () => syncDpr();
    subscribeCurrentDpr();
    window.addEventListener('resize', onWindowSyncDpr);
    window.addEventListener('focus', onWindowSyncDpr);
    window.visualViewport?.addEventListener('resize', onWindowSyncDpr);
    let disposed = false;
    let unlistenScale: (() => void) | null = null;
    let scaleRafId: number | null = null;
    void subscribeWindowScaleChanged((scaleFactor) => {
      if (disposed) return;
      syncDpr(scaleFactor);
      if (scaleRafId !== null) window.cancelAnimationFrame(scaleRafId);
      scaleRafId = window.requestAnimationFrame(() => {
        scaleRafId = null;
        if (!disposed) syncDpr(scaleFactor);
      });
    }).then((unlisten) => {
      if (disposed) {
        unlisten();
      } else {
        unlistenScale = unlisten;
      }
    });
    return () => {
      disposed = true;
      unlistenScale?.();
      if (scaleRafId !== null) window.cancelAnimationFrame(scaleRafId);
      for (const cleanup of removeMediaListeners) cleanup();
      window.removeEventListener('resize', onWindowSyncDpr);
      window.removeEventListener('focus', onWindowSyncDpr);
      window.visualViewport?.removeEventListener('resize', onWindowSyncDpr);
    };
  }, []);

  useEffect(() => {
    const count = Math.min(klines.length, sanitizeVisibleCount(visibleCount));
    const maxOffset = Math.max(0, klines.length - count);
    setPanOffset((prev) => (!isFiniteNumber(prev) || prev < 0 ? 0 : prev > maxOffset ? maxOffset : prev));
  }, [klines.length, visibleCount]);

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const computeHoverYForBar = (bar: KlineBar | undefined): number | null => {
      if (!bar) return null;
      const scale = chartScaleRef.current;
      if (scale) {
        const rawY = scale.priceToY(bar.close);
        if (Number.isFinite(rawY)) {
          return Math.min(scale.plotBot, Math.max(scale.topPad, rawY));
        }
      }
      return Math.round((effectiveChartHeightRef.current || getDefaultChartHeight()) * 0.45);
    };
    const onKeyDown = (ev: KeyboardEvent) => {
      if (
        tryFocusSearchInput(ev, symSearchInputRef.current, {
          exemptContainer: chartContainerRef.current,
        })
      ) {
        return;
      }
      if (ev.defaultPrevented || isImeComposing(ev) || hasModifierKey(ev)) return;
      if (hasBlockingOverlayOpen()) return;

      const chartEl = chartContainerRef.current;
      if (
        isInteractiveKeyTarget(ev.target as Element | null, chartEl) ||
        isInteractiveKeyTarget(document.activeElement, chartEl)
      ) {
        return;
      }

      const isChartFocused =
        chartEl !== null &&
        (document.activeElement === chartEl || ev.target === chartEl);

      if (ev.key === 'Escape' && isChartFocused && hoverIdxRef.current !== null) {
        ev.preventDefault();
        ev.stopPropagation();
        hoverSourceRef.current = 'mouse';
        setHoverIdx(null);
        setHoverY(null);
        return;
      }

      if (ev.key === 'ArrowLeft') {
        if (!isChartFocused) return;
        ev.preventDefault();
        const len = klinesLengthRef.current;
        const count = Math.min(len, sanitizeVisibleCount(visibleCountRef.current));
        const maxOff = Math.max(0, len - count);
        const bars = visibleBarsRef.current;
        if (bars.length === 0) return;
        hoverSourceRef.current = 'keyboard';
        const cur = hoverIdxRef.current;
        if (cur === null) {
          const targetIdx = bars.length - 1;
          setHoverIdx(targetIdx);
          setHoverY(computeHoverYForBar(bars[targetIdx]));
        } else if (cur > 0) {
          const targetIdx = cur - 1;
          setHoverIdx(targetIdx);
          setHoverY(computeHoverYForBar(bars[targetIdx]));
        } else if (panOffsetRef.current < maxOff) {
          setPanOffset((prev) => Math.min(maxOff, prev + 1));
          setHoverIdx(0);
        }
        return;
      }

      if (ev.key === 'ArrowRight') {
        if (!isChartFocused) return;
        ev.preventDefault();
        const bars = visibleBarsRef.current;
        if (bars.length === 0) return;
        hoverSourceRef.current = 'keyboard';
        const cur = hoverIdxRef.current;
        if (cur === null) {
          setHoverIdx(0);
          setHoverY(computeHoverYForBar(bars[0]));
        } else if (cur < bars.length - 1) {
          const targetIdx = cur + 1;
          setHoverIdx(targetIdx);
          setHoverY(computeHoverYForBar(bars[targetIdx]));
        } else if (panOffsetRef.current > 0) {
          setPanOffset((prev) => Math.max(0, prev - 1));
          setHoverIdx(bars.length - 1);
        }
        return;
      }

      if (ev.key === '+' || ev.key === '=') {
        ev.preventDefault();
        setVisibleCount((prev) => Math.max(8, prev - 10));
        return;
      }

      if (ev.key === '-' || ev.key === '_') {
        ev.preventDefault();
        setVisibleCount((prev) => Math.min(500, prev + 10));
        return;
      }

      if (ev.key === 'Home') {
        if (!isChartFocused) return;
        ev.preventDefault();
        const len = klinesLengthRef.current;
        const count = Math.min(len, sanitizeVisibleCount(visibleCountRef.current));
        const maxOff = Math.max(0, len - count);
        setPanOffset(maxOff);
        if (hoverIdxRef.current !== null && len > 0) {
          hoverSourceRef.current = 'keyboard';
          setHoverIdx(0);
        }
        return;
      }

      if (ev.key === 'End') {
        if (!isChartFocused) return;
        ev.preventDefault();
        setPanOffset(0);
        if (hoverIdxRef.current !== null) {
          hoverSourceRef.current = 'keyboard';
          const bars = visibleBarsRef.current;
          setHoverIdx(Math.max(0, bars.length - 1));
        }
        return;
      }

      if (ev.key === '0') {
        ev.preventDefault();
        hoverSourceRef.current = 'mouse';
        setPanOffset(0);
        setVisibleCount(80);
        setPriceScaleFactor(1);
        setHoverIdx(null);
        setHoverY(null);
        return;
      }

      if (ev.key === 'c' || ev.key === 'C') {
        ev.preventDefault();
        setCrosshairEnabled((v) => !v);
        return;
      }

      if (ev.key === 'm' || ev.key === 'M') {
        ev.preventDefault();
        setShowMaLines((v) => !v);
        return;
      }

      if (ev.key === '[' || ev.key === ']') {
        const list = symbolCycleListRef.current;
        if (list.length > 1) {
          ev.preventDefault();
          const curIdx = list.indexOf(activeSymbolRef.current);
          const delta = ev.key === ']' ? 1 : -1;
          const nextIdx =
            curIdx === -1 ? 0 : (curIdx + delta + list.length) % list.length;
          const nextSym = list[nextIdx];
          if (nextSym && nextSym !== activeSymbolRef.current) {
            setSymbolInputError(null);
            onChangeSymbolRef.current(nextSym);
          }
        }
        return;
      }

      if (ev.key >= '1' && ev.key <= '6') {
        const tf = FUTURES_INTERVALS[Number(ev.key) - 1];
        if (tf) {
          ev.preventDefault();
          setInterval(tf);
        }
      }
    };

    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  useEffect(() => {
    if (typeof document === 'undefined' || !document.fonts) return;
    let cancelled = false;
    const fontSet = document.fonts;
    const onFontsLoaded = () => {
      if (!cancelled) {
        setFontReadySeq((n) => n + 1);
      }
    };
    void fontSet.ready?.then(onFontsLoaded).catch((err) => {
      console.warn('[bcm-futures] document.fonts.ready failed:', err);
    });
    fontSet.addEventListener?.('loadingdone', onFontsLoaded);
    return () => {
      cancelled = true;
      fontSet.removeEventListener?.('loadingdone', onFontsLoaded);
      if (touchLongPressTimerRef.current !== null) {
        window.clearTimeout(touchLongPressTimerRef.current);
        touchLongPressTimerRef.current = null;
      }
    };
  }, []);

  // Base K-line canvas: redraws only on historical/closed bar, overlay-line, theme, or size changes — never on 12.5 Hz trade ticks or crosshair
  useEffect(() => {
    const cvs = canvasRef.current;
    if (!cvs || typeof cvs.getContext !== 'function') return;
    const rafId = window.requestAnimationFrame(() => {
      let ctx: CanvasRenderingContext2D | null = null;
      try {
        ctx = cvs.getContext('2d');
      } catch {
        return;
      }
      if (!ctx) return;

      const width = chartViewportSize?.width || cvs.clientWidth || 760;
      const height = chartViewportSize?.height || cvs.clientHeight || getDefaultChartHeight();
      const dpr = devicePixelRatio;
      const useMeasuredPixels = chartViewportSize?.pixelDpr === dpr;
      const { scaleX, scaleY } = prepareHiDpiCanvas(
        cvs,
        ctx,
        width,
        height,
        dpr,
        useMeasuredPixels ? chartViewportSize?.pixelWidth : undefined,
        useMeasuredPixels ? chartViewportSize?.pixelHeight : undefined,
      );

      const isLight = settings.theme === 'Light';
      if (!showLiqOverlay) {
        ctx.fillStyle = isLight ? '#FFFFFF' : '#181A20';
        ctx.fillRect(0, 0, width, height);
      }

      const { axisW, plotW, candlePlotW, topPad, volH, plotH, plotBot, bottomBadgePad } =
        chartScale ?? computeChartFrame(width, height, ohlcHudHeight);

      // Grid lines (snapped to physical pixel centers)
      ctx.strokeStyle = isLight ? 'rgba(0,0,0,0.06)' : 'rgba(193,204,219,0.07)';
      ctx.lineWidth = 1;
      for (let i = 0; i <= 4; i += 1) {
        const y = snapStrokeToDevicePixel(topPad + (plotH / 4) * i, scaleY, 1);
        ctx.beginPath();
        ctx.moveTo(0, y);
        ctx.lineTo(plotW, y);
        ctx.stroke();
      }
      const plotWStroke = snapStrokeToDevicePixel(plotW, scaleX, 1);
      ctx.beginPath();
      ctx.moveTo(plotWStroke, 0);
      ctx.lineTo(plotWStroke, height);
      ctx.stroke();

      const { tailBar: latestTail, tailMa7: curTailMa7, tailMa25: curTailMa25, tailMa99: curTailMa99 } =
        liveTailSnapshotRef.current;
      const drawBars =
        hasLiveTailInView && latestTail ? [...closedVisibleBars, latestTail] : closedVisibleBars;
      baseCanvasDrawnTailRef.current = hasLiveTailInView ? latestTail : null;

      if (drawBars.length === 0 || !chartScale) {
        traderAxisTagsRef.current = [];
        baseTraderPillsRef.current = [];
        baseExtremeLabelsRef.current = [];
        ctx.fillStyle = isLight ? '#5E6673' : '#96A0AD';
        ctx.font = canvasFont(12);
        ctx.fillText(
          showEmptyChartLoading ? `正在加载 ${activeSymbolNorm} ${interval} K 线数据...` : '暂无 K 线数据',
          20,
          height / 2,
        );
        return;
      }

      const { priceToY } = chartScale;
      const totalSlots = Math.max(1, drawBars.length);
      const slotW = candlePlotW / totalSlots;
      const bodyW = Math.max(2, Math.min(14, slotW * 0.68));
      const volBaseY = snapToDevicePixel(plotBot + bottomBadgePad + volH - 4, scaleY);

      // Volume bars
      const maxVol = Math.max(1e-9, baseMaxVol);
      for (let i = 0; i < drawBars.length; i += 1) {
        const b = drawBars[i];
        const bull = b.close >= b.open;
        const cx = i * slotW + slotW * 0.5;
        const vh = (b.volume / maxVol) * (volH - 8);
        const bx = snapToDevicePixel(cx - bodyW / 2, scaleX);
        const bw = Math.min(14, Math.max(2, snapToDevicePixel(cx + bodyW / 2, scaleX) - bx));
        const by = snapToDevicePixel(volBaseY - vh, scaleY);
        const bh = Math.max(0, volBaseY - by);
        ctx.fillStyle = bull ? 'rgba(14, 203, 129,0.38)' : 'rgba(246,70,93,0.38)';
        ctx.fillRect(bx, by, bw, bh);
      }

      // Bottom time axis ticks
      const timeTickCount = Math.min(5, Math.max(2, Math.floor(candlePlotW / 110)));
      const timeAxisY = plotBot + bottomBadgePad + volH + 12;
      ctx.save();
      ctx.fillStyle = isLight ? '#5E6673' : '#96A0AD';
      ctx.font = canvasFont(10);
      for (let t = 0; t < timeTickCount; t += 1) {
        const idx =
          timeTickCount === 1
            ? 0
            : Math.min(
                drawBars.length - 1,
                Math.round((t / (timeTickCount - 1)) * (drawBars.length - 1)),
              );
        const bar = drawBars[idx];
        const cx = idx * slotW + slotW * 0.5;
        const label = formatAxisTimestamp(bar.open_time_ms, interval);
        const w = ctx.measureText(label).width;
        const tx = Math.min(Math.max(4, cx - w / 2), Math.max(4, candlePlotW - w - 4));
        ctx.fillText(label, tx, timeAxisY);
      }
      ctx.fillStyle = isLight ? '#707A8A' : '#848E9C';
      drawFittedAxisText(
        ctx,
        formatLocalUtcOffsetLabel(),
        plotW + 6,
        timeAxisY,
        axisW - 9,
        canvasFont(9),
        canvasFont(8),
      );
      ctx.restore();

      // Candlesticks & obstacle bounding boxes for overlay label avoidance
      const obstacles: ChartObstacleBox[] = [];
      for (let i = 0; i < drawBars.length; i += 1) {
        const b = drawBars[i];
        const bull = b.close >= b.open;
        const color = bull ? '#0ECB81' : '#F6465D';
        const cx = i * slotW + slotW * 0.5;
        const cxStroke = snapStrokeToDevicePixel(cx, scaleX, 1);
        const yHigh = snapToDevicePixel(priceToY(b.high), scaleY);
        const yLow = snapToDevicePixel(priceToY(b.low), scaleY);
        const yOpen = priceToY(b.open);
        const yClose = priceToY(b.close);
        ctx.strokeStyle = color;
        ctx.fillStyle = color;
        ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.moveTo(cxStroke, yHigh);
        ctx.lineTo(cxStroke, yLow);
        ctx.stroke();
        const rawTop = Math.min(yOpen, yClose);
        const rawBot = Math.max(yOpen, yClose);
        const bx = snapToDevicePixel(cx - bodyW / 2, scaleX);
        const bw = Math.min(14, Math.max(2, snapToDevicePixel(cx + bodyW / 2, scaleX) - bx));
        const by = snapToDevicePixel(rawTop, scaleY);
        const bh = Math.max(1.5, snapToDevicePixel(rawBot, scaleY) - by);
        ctx.fillRect(bx, by, bw, bh);
        obstacles.push({
          x1: bx - 2,
          x2: bx + bw + 2,
          y1: Math.min(yHigh, yLow) - 2,
          y2: Math.max(yHigh, yLow) + 2,
        });
      }

      // Register floating HUD overlays (above/below out-of-viewport badges & "回到最新") if clamped into [topPad, plotBot]
      const cvsRect = cvs.getBoundingClientRect?.();
      const pushDomObstacle = (el: HTMLElement | null): boolean => {
        if (!el || !cvsRect || cvsRect.width <= 0) return false;
        const r = el.getBoundingClientRect?.();
        if (!r || r.width <= 0 || r.height <= 0) return false;
        const rx1 = r.left - cvsRect.left;
        const rx2 = r.right - cvsRect.left;
        const ry1 = r.top - cvsRect.top;
        const ry2 = r.bottom - cvsRect.top;
        if (ry1 < plotBot && ry2 > topPad) {
          obstacles.push({
            x1: rx1 - 4,
            x2: rx2 + 4,
            y1: Math.max(topPad, ry1 - 4),
            y2: Math.min(plotBot, ry2 + 4),
          });
        }
        return true;
      };
      pushDomObstacle(aboveBadgeOverlayRef.current);
      pushDomObstacle(belowStackOverlayRef.current);
      const resetMeasured = showResetBtn ? pushDomObstacle(resetBtnRef.current) : false;
      if (showResetBtn && !resetMeasured) {
        const estW = 68;
        const estH = 24;
        const bottomGap = Math.max(54, height - (plotBot + bottomBadgePad) + 3);
        const stackBotY = height - bottomGap;
        const estBelowH = belowStackOverlayRef.current?.offsetHeight || belowBadgeHeight || 0;
        const estY2 = stackBotY - (estBelowH > estH + 8 ? estBelowH - estH : 0);
        const estY1 = estY2 - estH;
        if (estY1 < plotBot && estY2 > topPad) {
          obstacles.push({
            x1: Math.max(0, candlePlotW - 8 - estW - 4),
            x2: candlePlotW - 4,
            y1: Math.max(topPad, estY1 - 4),
            y2: Math.min(plotBot, estY2 + 4),
          });
        }
      }

      // Visible High / Low extreme markers inside candlePlotW (with candlestick, obstacle & mutual collision avoidance)
      baseExtremeLabelsRef.current = [];
      if (drawBars.length > 0) {
        let hiIdx = 0;
        let loIdx = 0;
        for (let i = 1; i < drawBars.length; i += 1) {
          if (drawBars[i].high > drawBars[hiIdx].high) hiIdx = i;
          if (drawBars[i].low < drawBars[loIdx].low) loIdx = i;
        }
        const extremeColor = isLight ? '#474D57' : '#B7BDC6';
        const hiPy = Math.min(plotBot - 6, Math.max(topPad + 6, priceToY(drawBars[hiIdx].high)));
        const loPy = Math.min(plotBot - 6, Math.max(topPad + 6, priceToY(drawBars[loIdx].low)));
        ctx.save();
        ctx.font = canvasFont(10);
        ctx.fillStyle = extremeColor;
        const extremeLayouts = layoutExtremePriceLabels({
          items: [
            {
              kind: 'high',
              cx: hiIdx * slotW + slotW * 0.5,
              py: hiPy,
              priceStr: formatByPrecision(drawBars[hiIdx].high, symbolSpec.price_precision),
              bodyW,
            },
            {
              kind: 'low',
              cx: loIdx * slotW + slotW * 0.5,
              py: loPy,
              priceStr: formatByPrecision(drawBars[loIdx].low, symbolSpec.price_precision),
              bodyW,
            },
          ],
          obstacles,
          candlePlotW,
          topPad,
          plotBot,
          measureTextWidth: (text) => ctx.measureText(text).width,
        });
        for (const lbl of extremeLayouts) {
          ctx.fillText(lbl.text, lbl.x, lbl.y);
          baseExtremeLabelsRef.current.push({
            text: lbl.text,
            x: lbl.x,
            y: lbl.y,
            tw: lbl.tw,
            color: extremeColor,
          });
          obstacles.push(lbl.box);
        }
        ctx.restore();
      }

      // MA(7 / 25 / 99) curves
      if (showMaLines) {
        const drawMa = (series: (number | null)[], tailVal: number | null, stroke: string) => {
          ctx.save();
          ctx.strokeStyle = stroke;
          ctx.lineWidth = isLight ? 1.6 : 1.25;
          ctx.beginPath();
          let started = false;
          let prevCy: number | null = null;
          for (let i = 0; i < drawBars.length; i += 1) {
            const v =
              hasLiveTailInView && i === drawBars.length - 1
                ? tailVal
                : series[startIdx + i];
            if (v === null || v === undefined) {
              prevCy = null;
              continue;
            }
            const cx = i * slotW + slotW * 0.5;
            const cy = priceToY(v);
            if (!started) {
              ctx.moveTo(cx, cy);
              started = true;
            } else {
              ctx.lineTo(cx, cy);
            }
            obstacles.push({
              x1: cx - slotW * 0.5,
              x2: cx + slotW * 0.5,
              y1: (prevCy !== null ? Math.min(prevCy, cy) : cy) - 2,
              y2: (prevCy !== null ? Math.max(prevCy, cy) : cy) + 2,
            });
            prevCy = cy;
          }
          if (started) ctx.stroke();
          ctx.restore();
        };
        drawMa(prefixMa7, curTailMa7, isLight ? '#F0B90B' : '#F0B90B');
        drawMa(prefixMa25, curTailMa25, isLight ? '#B81D8A' : '#EB40B5');
        drawMa(prefixMa99, curTailMa99, isLight ? '#6244E8' : '#9B87FF');
      }

      // Watched Trader Entry Avg + Liquidation Estimate Lines & Pill Labels
      traderAxisTagsRef.current = [];
      baseTraderPillsRef.current = [];
      if (showTraderOverlay) {
        const pillInputs: TraderOverlayPillInput[] = [];
        const pillBg = isLight ? 'rgba(255, 255, 255, 0.94)' : 'rgba(24, 26, 32, 0.92)';
        const isNarrowChart = width <= 480;
        const multiTrader = traderOverlayLines.length > 1;

        for (const line of traderOverlayLines) {
          const entryY = priceToY(line.pos.entry_price);
          if (entryY >= topPad - 6 && entryY <= plotBot + 6) {
            const clampedEntryY = snapStrokeToDevicePixel(
              Math.min(plotBot, Math.max(topPad, entryY)),
              scaleY,
              1.5,
            );
            const entryLineColor = line.isBenchmark
              ? isLight
                ? '#F0B90B'
                : '#FCD535'
              : isLight
                ? '#1565D8'
                : '#4DA1FF';
            const entryBorderColor = line.isBenchmark
              ? isLight
                ? 'rgba(240, 185, 11, 0.72)'
                : 'rgba(252, 213, 53, 0.72)'
              : isLight
                ? 'rgba(21, 101, 216, 0.72)'
                : 'rgba(77, 161, 255, 0.72)';

            ctx.save();
            ctx.setLineDash([6, 4]);
            ctx.strokeStyle = entryLineColor;
            ctx.lineWidth = 1.5;
            ctx.beginPath();
            ctx.moveTo(0, clampedEntryY);
            ctx.lineTo(plotW, clampedEntryY);
            ctx.stroke();
            ctx.restore();

            const sideTag = line.pos.side === 'Long' ? '做多' : '做空';
            const sideShort = line.pos.side === 'Long' ? '多' : '空';
            const levTag = line.pos.leverage
              ? `${line.pos.leverage_inferred ? '~' : ''}${line.pos.leverage}x`
              : '全仓';
            const entryPriceText = formatByPrecision(line.pos.entry_price, symbolSpec.price_precision);
            const highRiskSuffix = line.isHighRiskInfiniteLev ? ' · 高危(∞)近强平' : '';
            const compactEntryText = multiTrader
              ? `[${line.nickname.slice(0, 2)}] ${sideShort}${levTag} ${entryPriceText}${line.isHighRiskInfiniteLev ? '·高危' : ''}`
              : `${sideShort}${levTag} ${entryPriceText}${line.isHighRiskInfiniteLev ? '·高危∞' : ''}`;
            pillInputs.push({
              id: `${line.portfolioId}-${line.pos.symbol}-${line.pos.side}-entry`,
              kind: 'entry',
              isBenchmark: line.isBenchmark,
              lineY: clampedEntryY,
              text: isNarrowChart
                ? compactEntryText
                : `[${line.nickname}] ${sideTag} ${levTag} 均价 ${entryPriceText}${highRiskSuffix}`,
              priceText: entryPriceText,
              textColor: entryLineColor,
              bgColor: pillBg,
              borderColor: entryBorderColor,
              preferSide: 'above',
            });
          }

          if (line.liqPrice !== null) {
            const liqY = priceToY(line.liqPrice);
            if (liqY >= topPad - 6 && liqY <= plotBot + 6) {
              const clampedLiqY = snapStrokeToDevicePixel(
                Math.min(plotBot, Math.max(topPad, liqY)),
                scaleY,
                1.25,
              );
              const liqColor = isLight ? '#D9381E' : '#FF693D';
              const liqBorderColor = isLight
                ? 'rgba(217, 56, 30, 0.78)'
                : 'rgba(255, 105, 61, 0.78)';

              ctx.save();
              ctx.setLineDash([3, 3]);
              ctx.strokeStyle = liqColor;
              ctx.lineWidth = 1.25;
              ctx.beginPath();
              ctx.moveTo(0, clampedLiqY);
              ctx.lineTo(plotW, clampedLiqY);
              ctx.stroke();
              ctx.restore();

              const liqPriceText = formatByPrecision(line.liqPrice, symbolSpec.price_precision);
              const compactLiqText = multiTrader
                ? `[${line.nickname.slice(0, 2)}] 强平 ${liqPriceText}`
                : `强平 ${liqPriceText}`;
              pillInputs.push({
                id: `${line.portfolioId}-${line.pos.symbol}-${line.pos.side}-liq`,
                kind: 'liq',
                isBenchmark: line.isBenchmark,
                lineY: clampedLiqY,
                text: isNarrowChart
                  ? compactLiqText
                  : `[${line.nickname}] 强平估算 ${liqPriceText}`,
                priceText: liqPriceText,
                textColor: liqColor,
                bgColor: pillBg,
                borderColor: liqBorderColor,
                preferSide: 'below',
              });
            }
          }
        }

        if (pillInputs.length > 0) {
          const { pills, axisTags } = layoutTraderOverlayPills({
            items: pillInputs,
            obstacles,
            candlePlotW,
            plotW,
            axisW,
            topPad,
            plotBot,
            isLight,
            measureTextWidth: (text) => {
              ctx.font = canvasFont(11);
              return ctx.measureText(text).width;
            },
            measureAxisTextWidth: (text) => {
              ctx.font = canvasFont(10);
              return ctx.measureText(text).width;
            },
          });

          for (const pill of pills) {
            ctx.save();
            if (pill.leaderX !== null) {
              const lx = snapStrokeToDevicePixel(pill.leaderX, scaleX, 1);
              ctx.setLineDash([2, 2]);
              ctx.strokeStyle = pill.borderColor;
              ctx.lineWidth = 1;
              ctx.beginPath();
              ctx.moveTo(lx, snapToDevicePixel(pill.leaderFromY, scaleY));
              ctx.lineTo(lx, snapToDevicePixel(pill.leaderToY, scaleY));
              ctx.stroke();
              ctx.setLineDash([]);
            }
            drawRoundedPillFrame(
              ctx,
              pill.x,
              pill.y,
              pill.w,
              pill.h,
              4,
              pill.bgColor,
              pill.borderColor,
              scaleX,
              scaleY,
            );
            ctx.font = canvasFont(11);
            ctx.fillStyle = pill.textColor;
            ctx.fillText(pill.text, pill.textX, pill.textY);
            ctx.restore();
          }

          baseTraderPillsRef.current = pills;
          traderAxisTagsRef.current = axisTags;
        }
      }
    });
    return () => window.cancelAnimationFrame(rafId);
  }, [
    closedVisibleBars,
    hasLiveTailInView,
    visibleBarsCount,
    startIdx,
    prefixMa7,
    prefixMa25,
    prefixMa99,
    showMaLines,
    settings.theme,
    showTraderOverlay,
    fitTraderOverlay,
    showLiqOverlay,
    activeTraderOverlayLines,
    chartScale,
    baseMaxVol,
    symbolSpec.price_precision,
    showEmptyChartLoading,
    activeSymbolNorm,
    interval,
    chartViewportSize,
    ohlcHudHeight,
    aboveBadgeHeight,
    belowBadgeHeight,
    showResetBtn,
    devicePixelRatio,
    fontReadySeq,
  ]);

  // Incremental live tail-bar patch on base canvas: redraws ONLY the clipped rightmost slot on 12.5 Hz trade ticks
  useEffect(() => {
    const cvs = canvasRef.current;
    if (!cvs || typeof cvs.getContext !== 'function') return;
    if (!hasLiveTailInView || !tailBar || !chartScale || visibleBarsCount < 1) return;
    if (tailBar === baseCanvasDrawnTailRef.current) return;
    const rafId = window.requestAnimationFrame(() => {
      if (tailBar === baseCanvasDrawnTailRef.current) return;
      let ctx: CanvasRenderingContext2D | null = null;
      try {
        ctx = cvs.getContext('2d');
      } catch {
        return;
      }
      if (!ctx) return;

      const isLight = settings.theme === 'Light';
      const dpr = devicePixelRatio;
      const width = chartViewportSize?.width || cvs.clientWidth || 760;
      const height = chartViewportSize?.height || cvs.clientHeight || getDefaultChartHeight();
      const scaleX = width > 0 && cvs.width > 0 ? cvs.width / width : dpr;
      const scaleY = height > 0 && cvs.height > 0 ? cvs.height / height : dpr;
      const { plotW, candlePlotW, topPad, volH, plotH, plotBot, bottomBadgePad, priceToY } =
        chartScale;
      const slotW = candlePlotW / visibleBarsCount;
      const bodyW = Math.max(2, Math.min(14, slotW * 0.68));
      const volBaseY = snapToDevicePixel(plotBot + bottomBadgePad + volH - 4, scaleY);
      const plotWStroke = snapStrokeToDevicePixel(plotW, scaleX, 1);
      const idx = visibleBarsCount - 1;
      const cx = idx * slotW + slotW * 0.5;
      const prevIdx = idx > 0 ? idx - 1 : idx;
      const prevCx = prevIdx * slotW + slotW * 0.5;
      // Include previous bar slot when idx > 0 so [prevCx, cx] MA tail segments never clip mid-line,
      // and snap clip bounds to the exact active canvas transform scale with margin for stroke widths.
      const slotLeft = Math.max(0, Math.floor((prevCx - bodyW / 2 - 1.5) * scaleX) / scaleX);
      const slotRight = Math.min(
        Math.floor((plotWStroke - 0.5) * scaleX) / scaleX,
        Math.ceil((cx + bodyW / 2 + 1.5) * scaleX) / scaleX,
      );
      const slotClearW = Math.max(2 / scaleX, slotRight - slotLeft);
      const clipTop = Math.max(0, Math.floor((topPad - 2) * scaleY) / scaleY);
      const clipBot = Math.min(
        Math.ceil(height * scaleY) / scaleY,
        Math.ceil((plotBot + bottomBadgePad + volH + 2) * scaleY) / scaleY,
      );
      const clipH = Math.max(1 / scaleY, clipBot - clipTop);

      ctx.save();
      if (typeof ctx.rect === 'function' && typeof ctx.clip === 'function') {
        ctx.beginPath();
        ctx.rect(slotLeft, clipTop, slotClearW, clipH);
        ctx.clip();
      }
      if (showLiqOverlay) {
        ctx.clearRect(slotLeft, clipTop, slotClearW, clipH);
      } else {
        ctx.fillStyle = isLight ? '#FFFFFF' : '#181A20';
        ctx.fillRect(slotLeft, clipTop, slotClearW, clipH);
      }

      // Re-stroke horizontal grid lines across the clipped slot at exact base-canvas Y positions
      ctx.strokeStyle = isLight ? 'rgba(0,0,0,0.06)' : 'rgba(193,204,219,0.07)';
      ctx.lineWidth = 1;
      for (let i = 0; i <= 4; i += 1) {
        const y = snapStrokeToDevicePixel(topPad + (plotH / 4) * i, scaleY, 1);
        ctx.beginPath();
        ctx.moveTo(slotLeft, y);
        ctx.lineTo(slotLeft + slotClearW, y);
        ctx.stroke();
      }

      // Re-stroke trader dashed lines across the clipped slot
      if (showTraderOverlay) {
        for (const line of activeTraderOverlayLines) {
          const entryY = priceToY(line.pos.entry_price);
          if (entryY >= topPad - 6 && entryY <= plotBot + 6) {
            const clampedEntryY = snapStrokeToDevicePixel(
              Math.min(plotBot, Math.max(topPad, entryY)),
              scaleY,
              1.5,
            );
            ctx.save();
            ctx.setLineDash([6, 4]);
            ctx.strokeStyle = line.isBenchmark
              ? (isLight ? '#F0B90B' : '#FCD535')
              : (isLight ? '#1565D8' : '#4DA1FF');
            ctx.lineWidth = 1.5;
            ctx.beginPath();
            ctx.moveTo(slotLeft, clampedEntryY);
            ctx.lineTo(slotLeft + slotClearW, clampedEntryY);
            ctx.stroke();
            ctx.restore();
          }
          if (line.liqPrice !== null) {
            const liqY = priceToY(line.liqPrice);
            if (liqY >= topPad - 6 && liqY <= plotBot + 6) {
              const clampedLiqY = snapStrokeToDevicePixel(
                Math.min(plotBot, Math.max(topPad, liqY)),
                scaleY,
                1.25,
              );
              ctx.save();
              ctx.setLineDash([3, 3]);
              ctx.strokeStyle = isLight ? '#D9381E' : '#FF693D';
              ctx.lineWidth = 1.25;
              ctx.beginPath();
              ctx.moveTo(slotLeft, clampedLiqY);
              ctx.lineTo(slotLeft + slotClearW, clampedLiqY);
              ctx.stroke();
              ctx.restore();
            }
          }
        }
      }

      // Volume bar + candle for every slot overlapping [slotLeft, slotRight] (guards narrow/zoomed-out slotW < bodyW + 1)
      const safeMaxVol = Math.max(1e-9, baseMaxVol);
      let startBarIdx = prevIdx;
      while (
        startBarIdx > 0 &&
        (startBarIdx - 0.5) * slotW + bodyW / 2 >= slotLeft - 0.5 / scaleX
      ) {
        startBarIdx -= 1;
      }
      for (let bIdx = startBarIdx; bIdx <= idx; bIdx += 1) {
        const bar = bIdx === idx ? tailBar : closedVisibleBars[bIdx];
        if (!bar) continue;
        const barCx = bIdx * slotW + slotW * 0.5;
        const bull = bar.close >= bar.open;
        const color = bull ? '#0ECB81' : '#F6465D';
        const vh = (bar.volume / safeMaxVol) * (volH - 8);
        const bx = snapToDevicePixel(barCx - bodyW / 2, scaleX);
        const bw = Math.min(14, Math.max(2, snapToDevicePixel(barCx + bodyW / 2, scaleX) - bx));
        const vby = snapToDevicePixel(volBaseY - vh, scaleY);
        const vbh = Math.max(0, volBaseY - vby);
        ctx.fillStyle = bull ? 'rgba(14, 203, 129,0.38)' : 'rgba(246,70,93,0.38)';
        ctx.fillRect(bx, vby, bw, vbh);

        const barCxStroke = snapStrokeToDevicePixel(barCx, scaleX, 1);
        const yHigh = snapToDevicePixel(priceToY(bar.high), scaleY);
        const yLow = snapToDevicePixel(priceToY(bar.low), scaleY);
        const yOpen = priceToY(bar.open);
        const yClose = priceToY(bar.close);
        ctx.strokeStyle = color;
        ctx.fillStyle = color;
        ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.moveTo(barCxStroke, yHigh);
        ctx.lineTo(barCxStroke, yLow);
        ctx.stroke();
        const bodyTop = snapToDevicePixel(Math.min(yOpen, yClose), scaleY);
        const bodyBot = snapToDevicePixel(Math.max(yOpen, yClose), scaleY);
        ctx.fillRect(bx, bodyTop, bw, Math.max(1.5, bodyBot - bodyTop));
      }

      // Re-stroke rightmost MA(7/25/99) segments covering all cleared bars inside the clip
      if (showMaLines && idx > 0) {
        const drawTailMaSegments = (series: (number | null)[], curVal: number | null, stroke: string) => {
          const segStart = Math.max(1, startBarIdx);
          ctx!.save();
          ctx!.strokeStyle = stroke;
          ctx!.lineWidth = isLight ? 1.6 : 1.25;
          ctx!.beginPath();
          let started = false;
          for (let i = segStart - 1; i <= idx; i += 1) {
            const val = i === idx ? curVal : series[startIdx + i];
            if (val === null || val === undefined) {
              started = false;
              continue;
            }
            const segCx = i * slotW + slotW * 0.5;
            const segCy = priceToY(val);
            if (!started) {
              ctx!.moveTo(segCx, segCy);
              started = true;
            } else {
              ctx!.lineTo(segCx, segCy);
            }
          }
          if (started) ctx!.stroke();
          ctx!.restore();
        };
        drawTailMaSegments(prefixMa7, tailMa7, isLight ? '#F0B90B' : '#F0B90B');
        drawTailMaSegments(prefixMa25, tailMa25, isLight ? '#B81D8A' : '#EB40B5');
        drawTailMaSegments(prefixMa99, tailMa99, isLight ? '#6244E8' : '#9B87FF');
      }

      // Restore any base-canvas extreme price labels or trader pills overlapping the cleared slot
      for (const lbl of baseExtremeLabelsRef.current) {
        if (lbl.x - 2 <= slotLeft + slotClearW && lbl.x + lbl.tw + 2 >= slotLeft) {
          ctx.save();
          ctx.font = canvasFont(10);
          ctx.fillStyle = lbl.color;
          ctx.fillText(lbl.text, lbl.x, lbl.y);
          ctx.restore();
        }
      }
      if (showTraderOverlay) {
        for (const pill of baseTraderPillsRef.current) {
          if (pill.x - 2 <= slotLeft + slotClearW && pill.x + pill.w + 2 >= slotLeft) {
            ctx.save();
            if (pill.leaderX !== null) {
              const lx = snapStrokeToDevicePixel(pill.leaderX, scaleX, 1);
              ctx.setLineDash([2, 2]);
              ctx.strokeStyle = pill.borderColor;
              ctx.lineWidth = 1;
              ctx.beginPath();
              ctx.moveTo(lx, snapToDevicePixel(pill.leaderFromY, scaleY));
              ctx.lineTo(lx, snapToDevicePixel(pill.leaderToY, scaleY));
              ctx.stroke();
              ctx.setLineDash([]);
            }
            drawRoundedPillFrame(
              ctx,
              pill.x,
              pill.y,
              pill.w,
              pill.h,
              4,
              pill.bgColor,
              pill.borderColor,
              scaleX,
              scaleY,
            );
            ctx.font = canvasFont(11);
            ctx.fillStyle = pill.textColor;
            ctx.fillText(pill.text, pill.textX, pill.textY);
            ctx.restore();
          }
        }
      }

      ctx.restore();
      baseCanvasDrawnTailRef.current = tailBar;
    });
    return () => window.cancelAnimationFrame(rafId);
  }, [
    tailBar,
    hasLiveTailInView,
    visibleBarsCount,
    startIdx,
    settings.theme,
    chartScale,
    baseMaxVol,
    showMaLines,
    prefixMa7,
    prefixMa25,
    prefixMa99,
    tailMa7,
    tailMa25,
    tailMa99,
    closedVisibleBars,
    showTraderOverlay,
    showLiqOverlay,
    activeTraderOverlayLines,
    devicePixelRatio,
  ]);

  const traderAvoidYs = useMemo(() => {
    if (!showTraderOverlay || !chartScale || activeTraderOverlayLines.length === 0) {
      return EMPTY_TRADER_AVOID_YS;
    }
    const { topPad, plotBot, priceToY } = chartScale;
    const ys: number[] = [];
    for (const line of activeTraderOverlayLines) {
      const entryY = priceToY(line.pos.entry_price);
      if (Number.isFinite(entryY) && entryY >= topPad - 6 && entryY <= plotBot + 6) {
        ys.push(Math.min(plotBot, Math.max(topPad, entryY)));
      }
      if (line.liqPrice !== null) {
        const liqY = priceToY(line.liqPrice);
        if (Number.isFinite(liqY) && liqY >= topPad - 6 && liqY <= plotBot + 6) {
          ys.push(Math.min(plotBot, Math.max(topPad, liqY)));
        }
      }
    }
    return ys;
  }, [showTraderOverlay, chartScale, activeTraderOverlayLines]);

  const underlayRafIdRef = useRef<number | null>(null);
  const drawUnderlayFrameRef = useRef<() => void>(() => {});
  drawUnderlayFrameRef.current = () => {
    const cvs = underlayCanvasRef.current;
    if (!cvs || typeof cvs.getContext !== 'function') return;
    let ctx: CanvasRenderingContext2D | null = null;
    try {
      ctx = cvs.getContext('2d');
    } catch {
      return;
    }
    if (!ctx) return;

    const baseCvs = canvasRef.current;
    const width = chartViewportSize?.width || baseCvs?.clientWidth || cvs.clientWidth || 760;
    const height =
      chartViewportSize?.height ||
      baseCvs?.clientHeight ||
      cvs.clientHeight ||
      getDefaultChartHeight();
    const dpr = devicePixelRatio;
    const useMeasuredPixels = chartViewportSize?.pixelDpr === dpr;
    const { scaleX, scaleY } = prepareHiDpiCanvas(
      cvs,
      ctx,
      width,
      height,
      dpr,
      useMeasuredPixels ? chartViewportSize?.pixelWidth : undefined,
      useMeasuredPixels ? chartViewportSize?.pixelHeight : undefined,
    );
    if (visibleBarsCount === 0 || !chartScale || !showLiqOverlay || liquidationBands.length === 0) {
      return;
    }

    const isLight = settings.theme === 'Light';
    ctx.fillStyle = isLight ? '#FFFFFF' : '#181A20';
    ctx.fillRect(0, 0, width, height);
    const { plotW, candlePlotW, topPad, plotBot, priceToY } = chartScale;
    const activeLiqHoverY = showLiqOverlay ? hoverStore.getState().y : null;
    ctx.font = canvasFont(10);
    const underlayLiq = layoutLiquidationBandOverlays({
      bands: liquidationBands,
      candlePlotW,
      plotW,
      topPad,
      plotBot,
      priceToY,
      hoverY: activeLiqHoverY,
      avoidY: null,
      isLight,
      formatCompactUsd,
      measureTextWidth: (text) => ctx.measureText(text).width,
    });

    const snappedPlotW = snapToDevicePixel(plotW, scaleX);
    const snappedCandlePlotW = snapToDevicePixel(candlePlotW, scaleX);
    for (const rect of underlayLiq.bandRects) {
      const bandTop = snapToDevicePixel(rect.clampedTop, scaleY);
      const bandBot = snapToDevicePixel(rect.clampedBot, scaleY);
      const bandH = Math.max(1 / scaleY, bandBot - bandTop);
      ctx.fillStyle = rect.fillStyle;
      ctx.fillRect(0, bandTop, snappedPlotW, bandH);

      const lineW = rect.isHovered ? 1.25 : 1;
      const centerYStroke = snapStrokeToDevicePixel(rect.centerY, scaleY, lineW);
      ctx.save();
      ctx.setLineDash([3, 3]);
      ctx.strokeStyle = rect.guideColor;
      ctx.lineWidth = lineW;
      ctx.beginPath();
      ctx.moveTo(rect.isHovered ? 0 : snappedCandlePlotW, centerYStroke);
      ctx.lineTo(snappedPlotW, centerYStroke);
      ctx.stroke();
      ctx.restore();
    }
  };
  const scheduleUnderlayDraw = useCallback(() => {
    if (underlayRafIdRef.current !== null) return;
    underlayRafIdRef.current = window.requestAnimationFrame(() => {
      underlayRafIdRef.current = null;
      drawUnderlayFrameRef.current();
    });
  }, []);

  // Underlay canvas: draws CoinGlass liquidation band rectangles strictly BEHIND candlesticks & trader pills
  useEffect(() => {
    scheduleUnderlayDraw();
    return () => {
      if (underlayRafIdRef.current !== null) {
        window.cancelAnimationFrame(underlayRafIdRef.current);
        underlayRafIdRef.current = null;
      }
    };
  }, [
    scheduleUnderlayDraw,
    visibleBarsCount,
    chartScale,
    settings.theme,
    showLiqOverlay,
    liquidationBands,
    chartViewportSize,
    devicePixelRatio,
  ]);

  useEffect(() => {
    if (!showLiqOverlay || liquidationBands.length === 0) return undefined;
    return hoverStore.subscribe(scheduleUnderlayDraw);
  }, [hoverStore, scheduleUnderlayDraw, showLiqOverlay, liquidationBands.length]);

  const overlayRafIdRef = useRef<number | null>(null);
  const drawOverlayFrameRef = useRef<() => void>(() => {});
  drawOverlayFrameRef.current = () => {
    const cvs = overlayCanvasRef.current;
    if (!cvs || typeof cvs.getContext !== 'function') return;
    let ctx: CanvasRenderingContext2D | null = null;
    try {
      ctx = cvs.getContext('2d');
    } catch {
      return;
    }
    if (!ctx) return;

    const baseCvs = canvasRef.current;
    const width = chartViewportSize?.width || baseCvs?.clientWidth || cvs.clientWidth || 760;
    const height =
      chartViewportSize?.height ||
      baseCvs?.clientHeight ||
      cvs.clientHeight ||
      getDefaultChartHeight();
    const dpr = devicePixelRatio;
    const useMeasuredPixels = chartViewportSize?.pixelDpr === dpr;
    const { scaleX, scaleY } = prepareHiDpiCanvas(
      cvs,
      ctx,
      width,
      height,
      dpr,
      useMeasuredPixels ? chartViewportSize?.pixelWidth : undefined,
      useMeasuredPixels ? chartViewportSize?.pixelHeight : undefined,
    );
    if (visibleBarsCount === 0 || !chartScale) return;

    const { idx: hoverIdx, y: hoverY } = hoverStore.getState();
    const isLight = settings.theme === 'Light';
    const {
      axisW,
      plotW,
      candlePlotW,
      topPad,
      volH,
      plotH,
      plotBot,
      bottomBadgePad,
      minP,
      maxP,
      priceToY,
    } = chartScale;

    const livePriceY =
      refPrice > 0 ? Math.min(plotBot, Math.max(topPad, priceToY(refPrice))) : null;
    const isLiveBullish = Boolean(latestBar && latestBar.close >= latestBar.open);
    const livePriceColor = isLiveBullish ? '#0ECB81' : '#F6465D';

    // Draw last price reference dashed line before right-gutter pills so pills cleanly mask it
    if (livePriceY !== null) {
      const livePriceYStroke = snapStrokeToDevicePixel(livePriceY, scaleY, 1);
      ctx.save();
      ctx.setLineDash([2, 3]);
      ctx.strokeStyle = livePriceColor;
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(0, livePriceYStroke);
      ctx.lineTo(plotW, livePriceYStroke);
      ctx.stroke();
      ctx.restore();
    }

    if (showLiqOverlay && liquidationBands.length > 0) {
      ctx.font = canvasFont(10);
      const overlayLiq = layoutLiquidationBandOverlays({
        bands: liquidationBands,
        candlePlotW,
        plotW,
        topPad,
        plotBot,
        priceToY,
        hoverY,
        avoidY: livePriceY,
        avoidYs: traderAvoidYs,
        isLight,
        formatCompactUsd,
        measureTextWidth: (text) => ctx.measureText(text).width,
      });
      // Draw right-gutter pills on overlay layer (band rectangles live on underlayCanvasRef behind candles)
      const snappedGuideLeft = snapToDevicePixel(candlePlotW, scaleX);
      for (const pill of overlayLiq.pills) {
        ctx.save();
        ctx.strokeStyle = pill.borderColor;
        ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.moveTo(snappedGuideLeft, snapStrokeToDevicePixel(pill.guideY, scaleY, 1));
        ctx.lineTo(
          snapStrokeToDevicePixel(pill.x, scaleX, 1),
          snapStrokeToDevicePixel(pill.y + pill.h / 2, scaleY, 1),
        );
        ctx.stroke();

        drawRoundedPillFrame(
          ctx,
          pill.x,
          pill.y,
          pill.w,
          pill.h,
          4,
          pill.bgColor,
          pill.borderColor,
          scaleX,
          scaleY,
        );
        ctx.fillStyle = pill.textColor;
        ctx.fillText(pill.text, pill.textX, pill.textY, Math.max(20, pill.w - 6));
        ctx.restore();
      }
    }

    // Right price axis labels (hide grid ticks colliding with live price or trader axis tags)
    const adjustedAxisTags = showTraderOverlay
      ? deoverlapAxisTagsFromLivePrice(traderAxisTagsRef.current, livePriceY, topPad, plotBot)
      : [];
    const axisAvoidRanges: AxisBadgeRange[] = adjustedAxisTags.map((tag) => ({
      top: tag.y,
      bottom: tag.y + tag.h,
    }));
    if (livePriceY !== null) {
      axisAvoidRanges.push({ top: livePriceY - 9, bottom: livePriceY + 9 });
    }
    const visibleAxisTicks = layoutRightAxisPriceTicks({
      minP,
      maxP,
      topPad,
      plotH,
      avoidRanges: axisAvoidRanges,
    });
    ctx.fillStyle = isLight ? '#5E6673' : '#96A0AD';
    for (const tick of visibleAxisTicks) {
      drawFittedAxisText(
        ctx,
        formatByPrecision(tick.price, symbolSpec.price_precision),
        plotW + 6,
        tick.textY,
        axisW - 9,
        canvasFont(11),
      );
    }

    for (const tag of adjustedAxisTags) {
      ctx.save();
      drawRoundedPillFrame(
        ctx,
        tag.x,
        tag.y,
        tag.w,
        tag.h,
        3,
        tag.bgColor,
        tag.borderColor,
        scaleX,
        scaleY,
      );
      ctx.font = canvasFont(tag.fontSize ?? 10);
      ctx.fillStyle = tag.textColor;
      ctx.fillText(tag.text, tag.textX, tag.textY, Math.max(20, tag.w - (tag.textX - tag.x) - 2));
      ctx.restore();
    }

    // Last price right-axis badge (WCAG AA >= 4.5:1 text contrast on both dark & light badges)
    if (livePriceY !== null) {
      const badgeLeft = snapToDevicePixel(plotW + 2, scaleX);
      const badgeRight = snapToDevicePixel(plotW + axisW - 2, scaleX);
      const badgeTop = snapToDevicePixel(livePriceY - 9, scaleY);
      const badgeBot = snapToDevicePixel(livePriceY + 9, scaleY);
      ctx.fillStyle = livePriceColor;
      ctx.fillRect(
        badgeLeft,
        badgeTop,
        Math.max(1, badgeRight - badgeLeft),
        Math.max(1, badgeBot - badgeTop),
      );
      ctx.fillStyle = '#0B0E11';
      drawFittedAxisText(
        ctx,
        formatByPrecision(refPrice, symbolSpec.price_precision),
        plotW + 6,
        livePriceY + 4,
        axisW - 9,
        canvasFont(10, 'bold'),
        canvasFont(9, 'bold'),
      );
    }

    // Crosshair + hovered price/time axis pills
    if (
      crosshairEnabled &&
      hoverIdx !== null &&
      hoverIdx >= 0 &&
      hoverIdx < visibleBarsCount &&
      hoverY !== null
    ) {
      const slotW = candlePlotW / visibleBarsCount;
      const cx = snapStrokeToDevicePixel(hoverIdx * slotW + slotW * 0.5, scaleX, 1);
      const cy = snapStrokeToDevicePixel(Math.min(plotBot, Math.max(topPad, hoverY)), scaleY, 1);
      ctx.save();
      ctx.setLineDash([4, 4]);
      ctx.strokeStyle = isLight ? 'rgba(71, 77, 87, 0.72)' : 'rgba(146, 154, 165, 0.72)';
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(cx, topPad);
      ctx.lineTo(cx, plotBot);
      ctx.moveTo(0, cy);
      ctx.lineTo(plotW, cy);
      ctx.stroke();
      ctx.setLineDash([]);

      const hoverPrice = maxP - ((cy - topPad) / Math.max(1, plotH)) * (maxP - minP);
      if (Number.isFinite(hoverPrice) && hoverPrice > 0) {
        const pillY = Math.min(plotBot - 9, Math.max(topPad + 9, cy));
        const pLeft = snapToDevicePixel(plotW + 2, scaleX);
        const pRight = snapToDevicePixel(plotW + axisW - 2, scaleX);
        const pTop = snapToDevicePixel(pillY - 9, scaleY);
        const pBot = snapToDevicePixel(pillY + 9, scaleY);
        ctx.fillStyle = isLight ? '#474D57' : '#363C47';
        ctx.fillRect(pLeft, pTop, Math.max(1, pRight - pLeft), Math.max(1, pBot - pTop));
        ctx.fillStyle = '#FFFFFF';
        drawFittedAxisText(
          ctx,
          formatByPrecision(hoverPrice, symbolSpec.price_precision),
          plotW + 6,
          pillY + 4,
          axisW - 9,
          canvasFont(10),
          canvasFont(9),
        );
      }

      const hoveredBar = visibleBars[hoverIdx];
      if (hoveredBar) {
        const timeText = formatAxisTimestamp(hoveredBar.open_time_ms, interval);
        ctx.font = canvasFont(10);
        const tw = Math.ceil(ctx.measureText(timeText).width) + 10;
        const tx = Math.min(Math.max(2, cx - tw / 2), Math.max(2, candlePlotW - tw - 2));
        const ty = plotBot + bottomBadgePad + volH + 1;
        const tLeft = snapToDevicePixel(tx, scaleX);
        const tRight = snapToDevicePixel(tx + tw, scaleX);
        const tTop = snapToDevicePixel(ty, scaleY);
        const tBot = snapToDevicePixel(ty + 15, scaleY);
        ctx.fillStyle = isLight ? '#474D57' : '#363C47';
        ctx.fillRect(tLeft, tTop, Math.max(1, tRight - tLeft), Math.max(1, tBot - tTop));
        ctx.fillStyle = '#FFFFFF';
        ctx.fillText(timeText, tLeft + 5, tTop + 11);
      }
      ctx.restore();
    }
  };
  const scheduleOverlayDraw = useCallback(() => {
    if (overlayRafIdRef.current !== null) return;
    overlayRafIdRef.current = window.requestAnimationFrame(() => {
      overlayRafIdRef.current = null;
      drawOverlayFrameRef.current();
    });
  }, []);

  // Lightweight overlay canvas: redraws liquidation right-gutter pills, live price line/badge, axis ticks, and crosshair
  useEffect(() => {
    scheduleOverlayDraw();
    return () => {
      if (overlayRafIdRef.current !== null) {
        window.cancelAnimationFrame(overlayRafIdRef.current);
        overlayRafIdRef.current = null;
      }
    };
  }, [
    scheduleOverlayDraw,
    visibleBarsCount,
    visibleBars,
    chartScale,
    settings.theme,
    showTraderOverlay,
    traderAvoidYs,
    showLiqOverlay,
    liquidationBands,
    refPrice,
    latestBar,
    interval,
    symbolSpec.price_precision,
    crosshairEnabled,
    chartViewportSize,
    devicePixelRatio,
    fontReadySeq,
  ]);

  useEffect(() => {
    return hoverStore.subscribe(scheduleOverlayDraw);
  }, [hoverStore, scheduleOverlayDraw]);

  // Benchmark trader & symbol-aware proportional copy sizing (aggregates Hedge Long+Short legs)
  const activeBenchSymSummary = useMemo(
    () =>
      summarizeBenchmarkSymbolPositions(
        activeBenchSnap?.positions,
        activeSymbolNorm,
        refPrice,
      ),
    [activeBenchSnap?.positions, activeSymbolNorm, refPrice],
  );
  const activeBenchSymPos = activeBenchSymSummary.primaryPos;
  const rawBenchEffLev = activeBenchSnap?.leverage_summary.effective_leverage;
  const isBenchInfiniteLev = Boolean(
    activeBenchSnap &&
      activeBenchSnap.positions.length > 0 &&
      !isFiniteNumber(rawBenchEffLev),
  );
  const benchmarkEffLev = isFiniteNumber(rawBenchEffLev) ? rawBenchEffLev : 0;
  const sizingTraderEffLev = isBenchInfiniteLev ? 1 : benchmarkEffLev;
  const trimmedCapitalInput = stripThousandCommas(capitalInput);
  const rawCapitalParsed = parseStrictDecimal(capitalInput);
  const capitalValidationError =
    trimmedCapitalInput !== '' &&
    (!Number.isFinite(rawCapitalParsed) ||
      rawCapitalParsed <= 0 ||
      rawCapitalParsed > MAX_COPY_CAPITAL_USDT)
      ? `参考本金需在 0 至 ${formatLocaleNumber(MAX_COPY_CAPITAL_USDT)} USDT 之间`
      : null;
  const capitalNum = capitalValidationError ? 0 : Math.max(0, rawCapitalParsed || 0);

  const trimmedStopLossInput = stopLossPctInput.trim();
  const rawStopLossParsed = parseStrictDecimal(trimmedStopLossInput);
  const stopLossValidationError =
    trimmedStopLossInput !== '' &&
    (!Number.isFinite(rawStopLossParsed) ||
      rawStopLossParsed < 0 ||
      rawStopLossParsed > MAX_STOP_LOSS_PCT)
      ? `止损幅度假设需在 0% 至 ${MAX_STOP_LOSS_PCT}% 之间`
      : null;
  const stopLossPctNum = stopLossValidationError
    ? 0
    : Math.min(MAX_STOP_LOSS_PCT, Math.max(0, rawStopLossParsed || 0));
  const isFullyHedged = activeBenchSymSummary.isHedge && activeBenchSymSummary.netSide === 'Flat';
  const traderPosNotional = isFullyHedged ? 0 : activeBenchSymSummary.grossNotionalUsdt;
  const symbolEffLev = isFullyHedged
    ? 0
    : computeSymbolEffectiveLeverage(
        traderPosNotional,
        activeBenchSnap?.margin_balance_usdt ?? 0,
      );
  const hasSelectedBenchmark = Boolean(activeBenchSnap);

  const effectiveSizingCapital = capitalValidationError || stopLossValidationError ? 0 : capitalNum;

  const sizingResult = useMemo(
    () =>
      calculateCopySizing(
        {
          user_capital_usdt: effectiveSizingCapital,
          trader_margin_balance_usdt: activeBenchSnap?.margin_balance_usdt ?? 0,
          trader_position_notional_usdt: traderPosNotional,
          trader_effective_leverage: sizingTraderEffLev,
          copy_ratio: copyRatio,
          ref_price: refPrice,
          stop_loss_pct: stopLossPctNum,
          has_selected_benchmark: hasSelectedBenchmark,
          is_symbol_fully_hedged: isFullyHedged,
        },
        symbolSpec,
      ),
    [
      effectiveSizingCapital,
      activeBenchSnap?.margin_balance_usdt,
      traderPosNotional,
      sizingTraderEffLev,
      copyRatio,
      refPrice,
      stopLossPctNum,
      hasSelectedBenchmark,
      isFullyHedged,
      symbolSpec,
    ],
  );

  const entryDiffList = useMemo(
    () =>
      activeBenchSymSummary.legs
        .map((pos) => {
          const evalRes = evaluateEntryPriceDiff(refPrice, pos.entry_price, pos.side);
          return evalRes ? { pos, eval: evalRes } : null;
        })
        .filter((item): item is { pos: TraderPosition; eval: EntryPriceDiffEvaluation } => item !== null),
    [activeBenchSymSummary.legs, refPrice],
  );

  useEffect(() => {
    dismissHelpTips();
  }, [activeSymbolNorm, activeBenchSnap?.portfolio_id]);

  const targetComparePid = activeBenchSnap?.portfolio_id ?? watchedTraders[0]?.portfolio_id ?? null;
  const targetCompareTimeRange = activeBenchSnap?.time_range || '30D';
  const comparisonReport =
    comparisonState &&
    targetComparePid &&
    comparisonState.pid === targetComparePid &&
    Math.abs(comparisonState.copyRatio - copyRatio) < 1e-9 &&
    comparisonState.timeRange === targetCompareTimeRange
      ? comparisonState.report
      : null;
  const compareError =
    compareErrorState &&
    compareErrorState.pid === targetComparePid &&
    Math.abs(compareErrorState.copyRatio - copyRatio) < 1e-9 &&
    compareErrorState.timeRange === targetCompareTimeRange
      ? compareErrorState.message
      : null;

  const runPersonalComparison = async (force = false) => {
    if (compareDebounceTimerRef.current !== null) {
      window.clearTimeout(compareDebounceTimerRef.current);
      compareDebounceTimerRef.current = null;
    }
    const reqPid = targetComparePid;
    const reqRatio = copyRatio;
    const reqRange = targetCompareTimeRange;
    if (!settings.personal_readonly_api_enabled) {
      setCompareErrorState({
        pid: reqPid,
        copyRatio: reqRatio,
        timeRange: reqRange,
        message: '个人只读 API 仓位对照默认关闭，请先在抽屉中开启。',
      });
      return;
    }
    if (!reqPid) {
      setCompareErrorState({
        pid: null,
        copyRatio: reqRatio,
        timeRange: reqRange,
        message: '请先在“跟单交易”页将带单员加入监控或选择对标带单员。',
      });
      return;
    }
    const cached = comparisonCacheRef.current;
    if (
      !force &&
      cached &&
      cached.pid === reqPid &&
      Math.abs(cached.copyRatio - reqRatio) < 1e-9 &&
      cached.timeRange === reqRange &&
      Date.now() - cached.updatedAtMs < PERSONAL_COMPARE_CACHE_TTL_MS
    ) {
      setCompareErrorState(null);
      setComparisonState({ pid: reqPid, copyRatio: reqRatio, timeRange: reqRange, report: cached.report });
      return;
    }
    const seq = ++compareReqSeq.current;
    setComparingPersonal(true);
    setCompareErrorState(null);
    try {
      const report = await bridge.comparePersonalWithTrader(reqPid, reqRatio, reqRange);
      if (seq !== compareReqSeq.current) return;
      comparisonCacheRef.current = {
        pid: reqPid,
        copyRatio: reqRatio,
        timeRange: reqRange,
        report,
        updatedAtMs: Date.now(),
      };
      setComparisonState({ pid: reqPid, copyRatio: reqRatio, timeRange: reqRange, report });
    } catch (err) {
      if (seq !== compareReqSeq.current) return;
      setCompareErrorState({
        pid: reqPid,
        copyRatio: reqRatio,
        timeRange: reqRange,
        message: formatUserErrorZh(err, { proxyMode: settings.proxy_mode }),
      });
    } finally {
      if (seq === compareReqSeq.current) {
        setComparingPersonal(false);
      }
    }
  };

  const runPersonalComparisonRef = useRef(runPersonalComparison);
  runPersonalComparisonRef.current = runPersonalComparison;
  const stableRunPersonalComparison = useCallback(() => {
    void runPersonalComparisonRef.current(true);
  }, []);
  const refreshMarketRef = useRef<() => void>(() => {});
  refreshMarketRef.current = () => {
    void loadMarketData(activeSymbolNorm, interval, true);
  };
  const stableRefreshMarket = useCallback(() => {
    refreshMarketRef.current();
  }, []);
  const stableOpenNetworkSettings = useCallback(() => {
    onOpenDrawer('network');
  }, [onOpenDrawer]);

  useEffect(() => {
    if (!scrollToBottomSeq) return;
    bottomPanelRef.current?.scrollIntoView?.({
      behavior: prefersReducedMotion() ? 'auto' : 'smooth',
      block: 'start',
    });
  }, [scrollToBottomSeq]);

  useEffect(() => {
    comparisonCacheRef.current = null;
    compareReqSeq.current += 1;
    setComparingPersonal(false);
    setComparisonState(null);
    setCompareErrorState(null);
  }, [settings.personal_readonly_api_enabled, personalApiEpoch]);

  useEffect(() => {
    if (
      bottomTab === 'personal_compare' &&
      settings.personal_readonly_api_enabled &&
      targetComparePid
    ) {
      if (compareDebounceTimerRef.current !== null) {
        window.clearTimeout(compareDebounceTimerRef.current);
      }
      compareDebounceTimerRef.current = window.setTimeout(() => {
        compareDebounceTimerRef.current = null;
        void runPersonalComparison(false);
      }, 200);
      return () => {
        if (compareDebounceTimerRef.current !== null) {
          window.clearTimeout(compareDebounceTimerRef.current);
          compareDebounceTimerRef.current = null;
        }
        compareReqSeq.current += 1;
        setComparingPersonal(false);
      };
    }
    compareReqSeq.current += 1;
    setComparingPersonal(false);
    return undefined;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    bottomTab,
    settings.personal_readonly_api_enabled,
    personalApiEpoch,
    targetComparePid,
    copyRatio,
    targetCompareTimeRange,
  ]);

  useEffect(() => {
    const el = chartContainerRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      const modeScale = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? 120 : 1;
      const normX = e.deltaX * modeScale;
      const normY = e.deltaY * modeScale;
      // Ignore horizontal trackpad swipes so vertical scroll & chart zoom stay distinct
      if (!Number.isFinite(normY) || normY === 0 || Math.abs(normY) <= Math.abs(normX)) {
        return;
      }
      e.preventDefault();
      // Reset accumulator when scroll direction flips
      if (wheelAccumRef.current !== 0 && Math.sign(wheelAccumRef.current) !== Math.sign(normY)) {
        wheelAccumRef.current = 0;
      }
      wheelAccumRef.current += normY;
      if (Math.abs(wheelAccumRef.current) < 20) return;
      const rawStep = Math.trunc(wheelAccumRef.current / 10);
      const clampedStep = Math.max(-16, Math.min(16, rawStep));
      wheelAccumRef.current -= rawStep * 10;
      if (clampedStep !== 0) {
        if (e.ctrlKey || e.altKey || e.shiftKey) {
          const factor = clampedStep < 0 ? 1.12 : 1 / 1.12;
          setPriceScaleFactor((prev) =>
            Math.min(4, Math.max(0.25, Number((prev * factor).toFixed(3)))),
          );
        } else {
          setVisibleCount((prev) => {
            const proportionalDelta = Math.sign(clampedStep) * Math.max(
              Math.abs(clampedStep),
              Math.round((prev * Math.min(Math.abs(clampedStep), 8)) / 60),
            );
            return Math.min(500, Math.max(8, prev + proportionalDelta));
          });
        }
      }
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => {
      el.removeEventListener('wheel', onWheel);
      cleanupDragRef.current?.();
      cleanupTouchWindowRef.current?.();
    };
  }, []);

  const updateChartHover = (clientX: number, clientY: number, el: HTMLElement) => {
    hoverSourceRef.current = 'mouse';
    const rect = (canvasRef.current ?? el).getBoundingClientRect();
    const plotW = Math.max(120, rect.width - 72);
    const { candlePlotW } = computeChartPlotGeometry(plotW);
    const relX = clientX - rect.left;
    const relY = Number.isFinite(clientY) ? clientY - rect.top : rect.height * 0.5;
    const onAxis = relX > plotW;
    if (onAxis !== hoveringPriceAxisRef.current) {
      setHoveringPriceAxis(onAxis);
    }
    const barsLen = visibleBarsRef.current.length;
    if (relX >= 0 && relX <= candlePlotW && barsLen > 0) {
      const idx = Math.min(barsLen - 1, Math.max(0, Math.floor((relX / candlePlotW) * barsLen)));
      if (idx !== hoverIdxRef.current) {
        setHoverIdx(idx);
      }
      if (hoverYRef.current === null || Math.abs(hoverYRef.current - relY) >= 2) {
        setHoverY(relY);
      }
    } else if (hoverIdxRef.current !== null || hoverYRef.current !== null) {
      setHoverIdx(null);
      setHoverY(null);
    }
  };

  const applyChartDragMove = (clientX: number, clientY: number) => {
    if (!dragRef.current.dragging) return;
    if (dragRef.current.mode === 'y-zoom') {
      const dy = dragRef.current.startY - clientY;
      const nextScale = dragRef.current.startYScale * Math.exp(dy / 140);
      setPriceScaleFactor(Math.min(4, Math.max(0.25, Number(nextScale.toFixed(3)))));
      return;
    }
    const barLen = Math.min(klinesLengthRef.current, visibleCountRef.current);
    if (barLen <= 0) return;
    const rect = (canvasRef.current ?? chartContainerRef.current)?.getBoundingClientRect();
    const plotW = Math.max(120, (rect?.width ?? 760) - 72);
    const { candlePlotW } = computeChartPlotGeometry(plotW);
    const dx = clientX - dragRef.current.startX;
    const barShift = Math.round((dx / candlePlotW) * barLen);
    const maxOff = Math.max(0, klinesLengthRef.current - visibleCountRef.current);
    setPanOffset(Math.min(maxOff, Math.max(0, dragRef.current.startOffset + barShift)));
  };

  const startChartDrag = (
    clientX: number,
    clientY: number,
    targetEl: HTMLElement,
    pointerId: number | null,
  ) => {
    cleanupDragRef.current?.();
    const initRect = (canvasRef.current ?? targetEl).getBoundingClientRect();
    const initPlotW = Math.max(120, initRect.width - 72);
    const isPriceAxisDrag = clientX - initRect.left > initPlotW;
    if (pointerId !== null) {
      try {
        targetEl.setPointerCapture?.(pointerId);
      } catch {
        // Ignore environments without pointer capture support
      }
    }
    dragRef.current = {
      dragging: true,
      mode: isPriceAxisDrag ? 'y-zoom' : 'pan',
      startX: clientX,
      startY: clientY,
      startOffset: panOffsetRef.current,
      startYScale: priceScaleFactorRef.current,
      pointerId,
    };
    const handleWinMouseMove = (ev: MouseEvent) => {
      applyChartDragMove(ev.clientX, ev.clientY);
    };
    const handleWinPointerMove = (ev: PointerEvent) => {
      if (!dragRef.current.dragging || dragRef.current.pointerId !== pointerId) return;
      if (lastHandledPointerMoveRef.current === ev) return;
      applyChartDragMove(ev.clientX, ev.clientY);
    };
    const handleWinPointerUp = (ev: PointerEvent) => {
      if (pointerId === null || ev.pointerId === pointerId) {
        stopDrag(ev);
      }
    };
    const handleWinMouseUp = (ev: MouseEvent) => {
      stopDrag(ev);
    };
    const handleWinBlur = () => {
      stopDrag();
    };
    const stopDrag = (ev?: { clientX?: number; clientY?: number; type?: string }) => {
      dragRef.current.dragging = false;
      dragRef.current.pointerId = null;
      if (pointerId !== null) {
        try {
          if (targetEl.hasPointerCapture?.(pointerId)) {
            targetEl.releasePointerCapture?.(pointerId);
          }
        } catch {
          // Ignore release errors when pointer already detached
        }
      }
      window.removeEventListener('mousemove', handleWinMouseMove);
      window.removeEventListener('mouseup', handleWinMouseUp);
      window.removeEventListener('pointermove', handleWinPointerMove);
      window.removeEventListener('pointerup', handleWinPointerUp);
      window.removeEventListener('pointercancel', handleWinPointerUp);
      window.removeEventListener('blur', handleWinBlur);
      window.removeEventListener('contextmenu', handleWinBlur);
      if (cleanupDragRef.current === stopDrag) {
        cleanupDragRef.current = null;
      }
      if (ev && Number.isFinite(ev.clientX) && Number.isFinite(ev.clientY)) {
        const rect = targetEl.getBoundingClientRect();
        if (
          rect.width > 0 &&
          rect.height > 0 &&
          ((ev.clientX as number) < rect.left ||
            (ev.clientX as number) > rect.right ||
            (ev.clientY as number) < rect.top ||
            (ev.clientY as number) > rect.bottom)
        ) {
          setHoverIdx(null);
          setHoverY(null);
          setHoveringPriceAxis(false);
        }
      }
    };
    cleanupDragRef.current = stopDrag;
    if (pointerId === null) {
      window.addEventListener('mousemove', handleWinMouseMove);
      window.addEventListener('mouseup', handleWinMouseUp);
    } else {
      window.addEventListener('pointermove', handleWinPointerMove);
      window.addEventListener('pointerup', handleWinPointerUp);
      window.addEventListener('pointercancel', handleWinPointerUp);
    }
    window.addEventListener('blur', handleWinBlur);
    window.addEventListener('contextmenu', handleWinBlur);
  };

  const resetTouchPointers = (targetEl: HTMLElement | null) => {
    lastTouchInteractionAtRef.current = Date.now();
    if (targetEl) {
      for (const pid of activeTouchPointersRef.current.keys()) {
        try {
          if (targetEl.hasPointerCapture?.(pid)) {
            targetEl.releasePointerCapture?.(pid);
          }
        } catch {
          // Ignore release errors
        }
      }
    }
    activeTouchPointersRef.current.clear();
    handleTouchLikeEnd(0, true);
    cleanupTouchWindowRef.current?.();
  };

  const ensureTouchWindowListeners = (targetEl: HTMLElement) => {
    if (cleanupTouchWindowRef.current) return;
    const onWinTouchPointerMove = (ev: PointerEvent) => {
      if (!activeTouchPointersRef.current.has(ev.pointerId)) return;
      if (lastHandledTouchMoveRef.current === ev) return;
      lastTouchInteractionAtRef.current = Date.now();
      activeTouchPointersRef.current.set(ev.pointerId, {
        clientX: ev.clientX,
        clientY: ev.clientY,
      });
      if (touchDragRef.current.source === 'pointer') {
        handleTouchLikeMove(Array.from(activeTouchPointersRef.current.values()), targetEl);
      }
    };
    const onWinTouchPointerEnd = (ev: PointerEvent) => {
      if (!activeTouchPointersRef.current.has(ev.pointerId)) return;
      lastTouchInteractionAtRef.current = Date.now();
      activeTouchPointersRef.current.delete(ev.pointerId);
      try {
        if (targetEl.hasPointerCapture?.(ev.pointerId)) {
          targetEl.releasePointerCapture?.(ev.pointerId);
        }
      } catch {
        // Ignore release errors
      }
      if (touchDragRef.current.source === 'pointer') {
        handleTouchLikeEnd(activeTouchPointersRef.current.size, ev.type === 'pointercancel');
      }
      if (activeTouchPointersRef.current.size === 0) {
        cleanupTouchWindowRef.current?.();
      }
    };
    const onWinTouchBlur = () => {
      if (activeTouchPointersRef.current.size === 0) {
        cleanupTouchWindowRef.current?.();
        return;
      }
      resetTouchPointers(targetEl);
    };
    const cleanup = () => {
      window.removeEventListener('pointermove', onWinTouchPointerMove);
      window.removeEventListener('pointerup', onWinTouchPointerEnd);
      window.removeEventListener('pointercancel', onWinTouchPointerEnd);
      window.removeEventListener('blur', onWinTouchBlur);
      if (cleanupTouchWindowRef.current === cleanup) {
        cleanupTouchWindowRef.current = null;
      }
    };
    cleanupTouchWindowRef.current = cleanup;
    window.addEventListener('pointermove', onWinTouchPointerMove);
    window.addEventListener('pointerup', onWinTouchPointerEnd);
    window.addEventListener('pointercancel', onWinTouchPointerEnd);
    window.addEventListener('blur', onWinTouchBlur);
  };

  const handleTouchLikeStart = (
    points: ReadonlyArray<{ clientX: number; clientY?: number }>,
    targetEl: HTMLElement,
    source: 'touch' | 'pointer',
  ) => {
    if (touchLongPressTimerRef.current !== null) {
      window.clearTimeout(touchLongPressTimerRef.current);
      touchLongPressTimerRef.current = null;
    }
    if (points.length === 2) {
      const dx = points[0].clientX - points[1].clientX;
      const dy = (points[0].clientY ?? 0) - (points[1].clientY ?? 0);
      setHoverIdx(null);
      setHoverY(null);
      touchDragRef.current = {
        active: true,
        source,
        mode: 'pinch',
        startX: 0,
        startY: 0,
        startOffset: panOffsetRef.current,
        startDist: Math.max(10, Math.hypot(dx, dy)),
        startVisibleCount: visibleCountRef.current,
        moved: false,
      };
      return;
    }
    if (points.length !== 1) {
      touchDragRef.current.active = false;
      return;
    }
    const touch = points[0];
    const rect = (canvasRef.current ?? targetEl).getBoundingClientRect();
    const plotW = Math.max(120, rect.width - 72);
    const { candlePlotW } = computeChartPlotGeometry(plotW);
    const relX = touch.clientX - rect.left;
    const touchY = Number.isFinite(touch.clientY) ? (touch.clientY as number) : rect.height * 0.5;
    const relY = Number.isFinite(touch.clientY) ? touchY - rect.top : rect.height * 0.5;
    const barsLen = visibleBarsRef.current.length;
    if (crosshairEnabledRef.current && relX >= 0 && relX <= candlePlotW && barsLen > 0) {
      hoverSourceRef.current = 'mouse';
      const idx = Math.min(barsLen - 1, Math.max(0, Math.floor((relX / candlePlotW) * barsLen)));
      setHoverIdx(idx);
      setHoverY(relY);
    }
    touchDragRef.current = {
      active: true,
      source,
      mode: 'pan',
      startX: touch.clientX,
      startY: Number.isFinite(touch.clientY) ? (touch.clientY as number) : 0,
      startOffset: panOffsetRef.current,
      startDist: 0,
      startVisibleCount: visibleCountRef.current,
      moved: false,
    };
    if (typeof window !== 'undefined') {
      touchLongPressTimerRef.current = window.setTimeout(() => {
        touchLongPressTimerRef.current = null;
        if (touchDragRef.current.active && !touchDragRef.current.moved) {
          touchDragRef.current.mode = 'crosshair';
        }
      }, 250);
    }
  };

  const handleTouchLikeMove = (
    points: ReadonlyArray<{ clientX: number; clientY?: number }>,
    targetEl: HTMLElement,
  ) => {
    if (!touchDragRef.current.active) return;
    if (touchDragRef.current.mode === 'pinch') {
      if (points.length !== 2) return;
      const dx = points[0].clientX - points[1].clientX;
      const dy = (points[0].clientY ?? 0) - (points[1].clientY ?? 0);
      const dist = Math.max(10, Math.hypot(dx, dy));
      const ratio = touchDragRef.current.startDist / dist;
      setVisibleCount(
        Math.min(500, Math.max(8, Math.round(touchDragRef.current.startVisibleCount * ratio))),
      );
      return;
    }
    const barsLen = visibleBarsRef.current.length;
    if (points.length !== 1 || barsLen === 0) return;
    const touch = points[0];
    const rect = (canvasRef.current ?? targetEl).getBoundingClientRect();
    const plotW = Math.max(120, rect.width - 72);
    const { candlePlotW } = computeChartPlotGeometry(plotW);
    const relX = touch.clientX - rect.left;
    const relY = Number.isFinite(touch.clientY) ? (touch.clientY as number) - rect.top : rect.height * 0.5;
    if (crosshairEnabledRef.current && relX >= 0 && relX <= candlePlotW) {
      hoverSourceRef.current = 'mouse';
      const idx = Math.min(barsLen - 1, Math.max(0, Math.floor((relX / candlePlotW) * barsLen)));
      setHoverIdx(idx);
      setHoverY(relY);
    }
    const dx = touch.clientX - touchDragRef.current.startX;
    const dy = (Number.isFinite(touch.clientY) ? (touch.clientY as number) : 0) - touchDragRef.current.startY;
    if (!touchDragRef.current.moved && Math.hypot(dx, dy) > 6) {
      touchDragRef.current.moved = true;
      if (touchLongPressTimerRef.current !== null) {
        window.clearTimeout(touchLongPressTimerRef.current);
        touchLongPressTimerRef.current = null;
      }
    }
    if (touchDragRef.current.mode === 'crosshair') {
      return;
    }
    const barShift = Math.round((dx / candlePlotW) * barsLen);
    const maxOff = Math.max(0, klinesLengthRef.current - visibleCountRef.current);
    setPanOffset(Math.min(maxOff, Math.max(0, touchDragRef.current.startOffset + barShift)));
  };

  const handleTouchLikeEnd = (remainingCount: number, isCancel: boolean) => {
    if (touchLongPressTimerRef.current !== null) {
      window.clearTimeout(touchLongPressTimerRef.current);
      touchLongPressTimerRef.current = null;
    }
    if (touchDragRef.current.mode === 'pinch' && remainingCount < 2) {
      touchDragRef.current.active = false;
    }
    if (isCancel || remainingCount === 0) {
      touchDragRef.current.active = false;
      setHoverIdx(null);
      setHoverY(null);
    }
  };

  const handleSymbolSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = customSymInput.trim();
    if (!trimmed) return;
    const resolved = resolveFuturesSymbolInput(trimmed);
    if (!resolved) {
      setSymbolInputError(FUTURES_SYMBOL_FORMAT_ERROR);
      return;
    }
    setSymbolInputError(null);
    onChangeSymbol(resolved.symbol);
    setCustomSymInput('');
  };

  return (
    <main className="futures-workspace">
      <h1 className="sr-only">合约 K 线与跟单风控工作台</h1>
      <div style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
        <div className="f-panel">
          {/* 60px Symbol Header */}
          <div className="sym-header num">
            <div className="sym-header-pair">
              <select
                aria-label="切换合约交易对"
                title={activeSymbolNorm}
                className="ct-select"
                value={
                  QUICK_FUTURES_SYMBOLS.includes(activeSymbolNorm as (typeof QUICK_FUTURES_SYMBOLS)[number])
                    ? activeSymbolNorm
                    : '__CUSTOM__'
                }
                onChange={(e) => {
                  if (e.target.value !== '__CUSTOM__') {
                    setSymbolInputError(null);
                    onChangeSymbol(e.target.value);
                  }
                }}
              >
                {QUICK_FUTURES_SYMBOLS.map((sym) => (
                  <option key={sym} value={sym}>
                    {sym}
                  </option>
                ))}
                {!QUICK_FUTURES_SYMBOLS.includes(
                  activeSymbolNorm as (typeof QUICK_FUTURES_SYMBOLS)[number],
                ) && <option value="__CUSTOM__">{activeSymbolNorm}</option>}
              </select>
              <span className="micro-badge">永续</span>
              <form onSubmit={handleSymbolSubmit} className="sym-header-search-form">
                <input
                  ref={symSearchInputRef}
                  list="futures-symbol-suggestions"
                  aria-label="输入合约代码"
                  aria-keyshortcuts="/ Control+k Meta+k"
                  title="支持简称如 SUI / BTC；快捷键：Ctrl+K 或 / 聚焦搜索，Esc 先清空保留焦点再按失焦；1-6 切周期，聚焦 K 线后 ←/→ 步进准星或平移、Home/End 最旧/最新，0 重置，+/- 缩放，C 准星，M 均线，[/] 轮换合约"
                  placeholder="搜合约 SUIUSDT"
                  className="sym-header-search-input"
                  maxLength={FUTURES_SYMBOL_INPUT_MAX_LEN}
                  value={customSymInput}
                  onChange={(e) => {
                    const nextVal = e.target.value.slice(0, FUTURES_SYMBOL_INPUT_MAX_LEN);
                    const inputType = (e.nativeEvent as { inputType?: string } | null)?.inputType;
                    const normalizedUpper = nextVal.trim().toUpperCase();
                    if (
                      inputType !== 'insertText' &&
                      inputType !== 'deleteContentBackward' &&
                      inputType !== 'deleteContentForward' &&
                      SUGGESTED_FUTURES_SYMBOLS.includes(
                        normalizedUpper as (typeof SUGGESTED_FUTURES_SYMBOLS)[number],
                      )
                    ) {
                      setSymbolInputError(null);
                      onChangeSymbol(normalizedUpper);
                      setCustomSymInput('');
                      return;
                    }
                    setCustomSymInput(nextVal);
                    if (symbolInputError) setSymbolInputError(null);
                  }}
                  onKeyDown={(e) =>
                    handleSearchInputKeyDown(e, {
                      hasValue: Boolean(customSymInput || symbolInputError),
                      clearBeforeBlur: true,
                      onClear: () => {
                        setCustomSymInput('');
                        setSymbolInputError(null);
                      },
                    })
                  }
                />
                <button
                  type="submit"
                  className="bn-tiny-btn"
                  aria-label="切换搜索合约"
                  style={{ height: 26, padding: '0 8px', flexShrink: 0 }}
                >
                  切换
                </button>
                <datalist id="futures-symbol-suggestions">
                  {SUGGESTED_FUTURES_SYMBOLS.map((sym) => (
                    <option key={sym} value={sym} />
                  ))}
                </datalist>
              </form>
            </div>

            <div className="sym-header-price">
              <div
                style={{
                  fontSize: 20,
                  fontWeight: 700,
                  color:
                    refPrice > 0
                      ? priceChangePct === null
                        ? 'var(--color-PrimaryText)'
                        : isDisplayNonNegative(priceChangePct, 2)
                          ? 'var(--color-Buy)'
                          : 'var(--color-Sell)'
                      : 'var(--color-TertiaryText)',
                  lineHeight: '22px',
                }}
              >
                {refPrice > 0 ? formatByPrecision(refPrice, symbolSpec.price_precision) : '--'}
              </div>
              <div
                title={refPrice > 0 && priceChangePct === null ? '24h 行情尚未到达' : undefined}
                style={{
                  fontSize: 11,
                  color:
                    refPrice > 0 && priceChangePct !== null
                      ? isDisplayNonNegative(priceChangePct, 2)
                        ? 'var(--color-Buy)'
                        : 'var(--color-Sell)'
                      : 'var(--color-TertiaryText)',
                }}
              >
                {refPrice > 0
                  ? priceChangePct !== null
                    ? formatSignedPct(priceChangePct, 2)
                    : '--'
                  : '等待实时行情'}
              </div>
              {(isOffline || wsReconnecting || streamStale) && (
                <div
                  data-testid="futures-price-stale-badge"
                  title={
                    isOffline
                      ? '本机网络已离线，当前报价可能已陈旧'
                      : wsLastError
                        ? `实时行情中断：${wsLastError}`
                        : '实时行情 WS 重连或数据停流，当前报价可能已陈旧'
                  }
                  style={{
                    marginTop: 2,
                    display: 'inline-flex',
                    alignItems: 'center',
                    gap: 4,
                    fontSize: 10,
                    lineHeight: '14px',
                    padding: '1px 5px',
                    borderRadius: 4,
                    background:
                      isOffline || wsLastError
                        ? 'var(--color-DepthSellBg)'
                        : 'rgba(252, 213, 53, 0.12)',
                    color:
                      isOffline || wsLastError
                        ? 'var(--color-Sell)'
                        : 'var(--color-PrimaryYellow)',
                    border: `1px solid ${
                      isOffline || wsLastError
                        ? 'rgba(246, 70, 93, 0.35)'
                        : 'rgba(252, 213, 53, 0.35)'
                    }`,
                  }}
                >
                  <span>●</span>
                  <span>
                    {isOffline ? '离线·陈旧' : wsReconnecting ? 'WS重连中' : '行情停流'}
                  </span>
                </div>
              )}
            </div>

            <div className="sym-header-stats">
              <div className="sym-stat">
                <span className="sym-stat-k">标记价格</span>
                <span className="sym-stat-v">
                  {isFiniteNumber(activeMarkPrice) && activeMarkPrice > 0
                    ? formatByPrecision(activeMarkPrice, symbolSpec.price_precision)
                    : '--'}
                </span>
              </div>

              <div className="sym-stat">
                <span className="sym-stat-k" style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                  <span className="dashed-lbl">
                    资金费率{derivatives ? `(${sanitizeFundingIntervalHours(derivatives.funding_interval_hours)}h)` : ''}
                  </span>
                  <HelpTip
                    label="资金费率"
                    text="永续合约多空双方定期互付的费用：正费率代表多头付给空头（市场偏多拥挤），负费率代表空头付给多头。"
                  />
                </span>
                <span
                  className="sym-stat-v"
                  title={
                    activeDerivError && !isFiniteNumber(activeFundingRatePct)
                      ? `资金费率拉取异常：${activeDerivError}`
                      : derivatives?.funding_info_warning
                        ? derivatives.funding_info_warning
                        : getFundingRateVisualMeta(
                            activeFundingRatePct,
                            derivatives?.funding_interval_hours,
                          ).label || undefined
                  }
                  style={{
                    color:
                      activeDerivError && !isFiniteNumber(activeFundingRatePct)
                        ? 'var(--color-Sell)'
                        : getFundingRateVisualMeta(
                            activeFundingRatePct,
                            derivatives?.funding_interval_hours,
                          ).color,
                  }}
                >
                  <span>
                    {isFiniteNumber(activeFundingRatePct)
                      ? `${isDisplayNonNegative(activeFundingRatePct, 4) ? '+' : ''}${formatFixed(activeFundingRatePct, 4)}%`
                      : activeDerivError
                        ? '拉取异常'
                        : '--'}
                  </span>
                  {derivatives &&
                    isFiniteNumber(derivatives.next_funding_time_ms) &&
                    derivatives.next_funding_time_ms > 0 && (
                      <FundingCountdown
                        nextFundingTimeMs={derivatives.next_funding_time_ms}
                        prefix=" "
                        style={{
                          fontSize: 11,
                          fontWeight: 500,
                          color: 'var(--color-SecondaryText)',
                        }}
                      />
                    )}
                </span>
              </div>

              <div className="sym-stat">
                <span className="sym-stat-k">24h最高价</span>
                <span className="sym-stat-v">
                  {activeTick && isFiniteNumber(activeTick.high_price) && activeTick.high_price > 0
                    ? formatByPrecision(activeTick.high_price, symbolSpec.price_precision)
                    : '--'}
                </span>
              </div>

              <div className="sym-stat">
                <span className="sym-stat-k">24h最低价</span>
                <span className="sym-stat-v">
                  {activeTick && isFiniteNumber(activeTick.low_price) && activeTick.low_price > 0
                    ? formatByPrecision(activeTick.low_price, symbolSpec.price_precision)
                    : '--'}
                </span>
              </div>

              <div className="sym-stat">
                <span className="sym-stat-k" style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                  <span className="dashed-lbl">持仓量(USDT)</span>
                  <HelpTip
                    label="持仓量 (OI)"
                    text="全市场当前尚未平仓的永续合约总价值（USDT）；持仓量急升通常意味着大资金正在集中建仓或加杠杆博弈。"
                  />
                </span>
                <span
                  className="sym-stat-v"
                  title={derivatives === null && activeDerivError ? `持仓量拉取异常：${activeDerivError}` : undefined}
                  style={derivatives === null && activeDerivError ? { color: 'var(--color-Sell)' } : undefined}
                >
                  {derivatives
                    ? formatCompactDollar(derivatives.current_oi_usdt)
                    : activeDerivError
                      ? '拉取异常'
                      : '--'}
                </span>
              </div>

              <div className="sym-stat">
                <span className="sym-stat-k" style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                  <span className="dashed-lbl">语音电话防骚扰锁</span>
                  <HelpTip
                    label="语音电话防骚扰锁"
                    text="同一币种在冷却期内（默认 300 秒）最多只拨打 1 次紧急语音电话，避免行情剧烈波动时连续轰炸；可在右上角「系统设置」中调整。"
                  />
                </span>
                <span className="sym-stat-v" style={{ color: 'var(--color-PrimaryYellow)' }}>
                  {settings.phone_cooldown_secs}s 冷却
                </span>
              </div>
            </div>
          </div>

          {/* 34px Chart Tabs + Overlay Switches */}
          <div
            style={{
              minHeight: 34,
              padding: '5px 12px',
              borderBottom: '1px solid var(--color-LineSubtle)',
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'space-between',
              flexWrap: 'wrap',
              gap: 8,
            }}
          >
            <div style={{ display: 'flex', gap: 6 }}>
              <span className="bn-pill-tab active">
                图表
              </span>
              <button type="button" className="bn-pill-tab" onClick={() => onNavigateData(activeSymbolNorm)}>
                查看数据与异动
              </button>
            </div>
            <div style={{ display: 'flex', gap: 14, alignItems: 'center', flexWrap: 'wrap' }}>
              <label style={{ display: 'inline-flex', alignItems: 'center', gap: 5, cursor: 'pointer' }}>
                <input
                  type="checkbox"
                  checked={showTraderOverlay}
                  onChange={(e) => setShowTraderOverlay(e.target.checked)}
                  style={{ accentColor: '#FCD535' }}
                />
                <span style={{ color: 'var(--color-SecondaryText)' }}>带单员均价与强平线</span>
              </label>
              {showTraderOverlay && (
                <label style={{ display: 'inline-flex', alignItems: 'center', gap: 4, cursor: 'pointer' }}>
                  <input
                    type="checkbox"
                    checked={fitTraderOverlay}
                    onChange={(e) => setFitTraderOverlay(e.target.checked)}
                    style={{ accentColor: '#FCD535' }}
                  />
                  <span style={{ color: 'var(--color-TertiaryText)', fontSize: 11 }}>缩放适配带单价</span>
                </label>
              )}
              <label style={{ display: 'inline-flex', alignItems: 'center', gap: 5, cursor: 'pointer' }}>
                <input
                  type="checkbox"
                  checked={showLiqOverlay}
                  onChange={(e) => setShowLiqOverlay(e.target.checked)}
                  style={{ accentColor: '#FCD535' }}
                />
                <span style={{ color: 'var(--color-SecondaryText)' }}>8档清算磁吸带 (本地估算)</span>
                <HelpTip
                  label="8档清算磁吸带"
                  text="基于本地持仓量 OI 与大户多空比估算 10x~100x 多空高杠杆仓位集中强平的价格区域；价格靠近密集区时易出现插针扫流动性，可用于避开危险止损位。"
                />
              </label>
              {showLiqOverlay && (
                <label style={{ display: 'inline-flex', alignItems: 'center', gap: 4, cursor: 'pointer' }}>
                  <input
                    type="checkbox"
                    checked={fitAllLiqBands}
                    onChange={(e) => setFitAllLiqBands(e.target.checked)}
                    style={{ accentColor: '#FCD535' }}
                  />
                  <span style={{ color: 'var(--color-TertiaryText)', fontSize: 11 }}>缩放适配全8档</span>
                </label>
              )}
            </div>
          </div>

          {/* 32px Timeframe Toolbar */}
          <div className="chart-tf-bar num">
            <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
              <div
                role="tablist"
                aria-label="K线周期切换"
                onKeyDown={handleTablistKeyDown}
                style={{ display: 'flex', alignItems: 'center', gap: 6 }}
              >
                {FUTURES_INTERVALS.map((tf, idx) => (
                  <button
                    key={tf}
                    type="button"
                    role="tab"
                    aria-selected={interval === tf}
                    aria-keyshortcuts={String(idx + 1)}
                    title={`切换 ${tf} 周期 (快捷键 ${idx + 1})`}
                    tabIndex={interval === tf ? 0 : -1}
                    className={`tf-btn num ${interval === tf ? 'active' : ''}`}
                    onClick={() => setInterval(tf)}
                  >
                    {tf}
                  </button>
                ))}
              </div>
              <span style={{ color: 'var(--color-Line)', margin: '0 4px' }}>|</span>
              <button
                type="button"
                className="bn-tiny-btn"
                onClick={() => void loadMarketData(activeSymbolNorm, interval, true)}
              >
                {loadingChart ? '同步中...' : '刷新K线'}
              </button>
            </div>
            <div style={{ display: 'flex', gap: 10, fontSize: 11 }}>
              <span style={{ color: 'var(--color-TertiaryText)' }}>
                精度 {symbolSpec.tick_size} / {symbolSpec.step_size}{' '}
                {coinMContractSizeUsd(activeSymbolNorm) !== null ? '张' : symbolSpec.base_asset}
              </span>
              {marketSnap && Array.isArray(marketSnap.klines) && (
                <span style={{ color: 'var(--color-Buy)' }}>
                  {marketSnap.klines.length}根实盘K线
                </span>
              )}
            </div>
          </div>

          {symbolInputError && (
            <div
              role="alert"
              style={{
                padding: '6px 12px',
                background: 'var(--color-DepthSellBg)',
                color: 'var(--color-Sell)',
                fontSize: 11,
                display: 'flex',
                justifyContent: 'space-between',
                alignItems: 'center',
                flexWrap: 'wrap',
                gap: 8,
              }}
            >
              <span style={{ flex: '1 1 200px', minWidth: 0, overflowWrap: 'anywhere' }}>
                {symbolInputError}
              </span>
              <button
                type="button"
                className="bn-tiny-btn"
                onClick={() => setSymbolInputError(null)}
              >
                关闭
              </button>
            </div>
          )}

          {(chartError || activeDerivError) && (
            <div
              role="alert"
              style={{
                padding: '6px 12px',
                background: 'var(--color-DepthSellBg)',
                color: 'var(--color-Sell)',
                fontSize: 11,
                display: 'flex',
                justifyContent: 'space-between',
                alignItems: 'center',
                gap: 8,
                flexWrap: 'wrap',
              }}
            >
              <div style={{ display: 'flex', flexDirection: 'column', gap: 2, flex: '1 1 200px', minWidth: 0, overflowWrap: 'anywhere' }}>
                {chartError && <span>K 线与盘口拉取失败: {chartError}</span>}
                {activeDerivError && <span>衍生品资金费率/OI 刷新失败: {activeDerivError}</span>}
              </div>
              <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap' }}>
                <button
                  type="button"
                  className="bn-tiny-btn"
                  onClick={() => onOpenDrawer('network')}
                >
                  打开免梯网络
                </button>
                <button
                  type="button"
                  className="bn-tiny-btn"
                  onClick={() => {
                    if (chartError) {
                      void loadMarketData(activeSymbolNorm, interval, true);
                    }
                    if (activeDerivError) {
                      retryDerivativesRef.current?.();
                    }
                  }}
                >
                  重试
                </button>
              </div>
            </div>
          )}

          {!chartError && staleChartWarning && (
            <div
              role="status"
              style={{
                padding: '6px 12px',
                background: 'rgba(240, 185, 11, 0.12)',
                color: 'var(--color-PrimaryYellow)',
                fontSize: 11,
                display: 'flex',
                justifyContent: 'space-between',
                alignItems: 'center',
                flexWrap: 'wrap',
                gap: 8,
              }}
            >
              <span style={{ flex: '1 1 200px', minWidth: 0, overflowWrap: 'anywhere' }}>
                行情数据已陈旧（最新刷新失败：{staleChartWarning}，当前展示为历史缓存）
              </span>
              <button
                type="button"
                className="bn-tiny-btn"
                onClick={() => void loadMarketData(activeSymbolNorm, interval, true)}
              >
                立即刷新
              </button>
            </div>
          )}

          {/* Chart Body */}
          <div className="chart-body">
            <div className="draw-bar">
              <DrawBarIcons
                crosshairEnabled={crosshairEnabled}
                onToggleCrosshair={() => setCrosshairEnabled((v) => !v)}
                showMaLines={showMaLines}
                onToggleMaLines={() => setShowMaLines((v) => !v)}
                onZoomIn={() => setVisibleCount((prev) => Math.max(8, prev - 10))}
                onZoomOut={() => setVisibleCount((prev) => Math.min(500, prev + 10))}
                canResetView={panOffset > 0 || visibleCount !== 80 || Math.abs(priceScaleFactor - 1) > 0.01}
                onResetView={() => {
                  setPanOffset(0);
                  setVisibleCount(80);
                  setPriceScaleFactor(1);
                }}
              />
            </div>
            <div
              ref={chartContainerRef}
              tabIndex={0}
              role="application"
              aria-roledescription="交互式 K 线图"
              aria-label={`${activeSymbolNorm} ${interval} K 线图，聚焦后支持方向键步进十字准星、Home/End 跳转，支持 +/- 缩放、C 准星、M 均线`}
              aria-keyshortcuts="ArrowLeft ArrowRight Home End Escape"
              className="futures-chart-interactive"
              onBlur={(e) => {
                if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
                  cleanupDragRef.current?.();
                  resetTouchPointers(e.currentTarget);
                }
              }}
              onContextMenu={() => {
                cleanupDragRef.current?.();
              }}
              style={{
                position: 'relative',
                width: '100%',
                height: '100%',
                overflow: 'hidden',
                background: settings.theme === 'Light' ? '#FFFFFF' : '#181A20',
                cursor: hoveringPriceAxis ? 'ns-resize' : crosshairEnabled ? 'crosshair' : 'grab',
                touchAction: 'none',
                userSelect: 'none',
              }}
              onDoubleClick={(e) => {
                const rect = (canvasRef.current ?? e.currentTarget).getBoundingClientRect();
                const plotW = Math.max(120, rect.width - 72);
                const relX = e.clientX - rect.left;
                if (relX > plotW) {
                  setPriceScaleFactor(1);
                }
              }}
              onPointerDown={(e) => {
                const pid = typeof e.pointerId === 'number' ? e.pointerId : null;
                if (e.pointerType === 'touch') {
                  lastTouchInteractionAtRef.current = Date.now();
                  if (pid !== null) {
                    activeTouchPointersRef.current.set(pid, {
                      clientX: e.clientX,
                      clientY: e.clientY,
                    });
                    try {
                      e.currentTarget.setPointerCapture?.(pid);
                    } catch {
                      // Ignore environments without pointer capture support
                    }
                    ensureTouchWindowListeners(e.currentTarget);
                  }
                  const pts =
                    activeTouchPointersRef.current.size > 0
                      ? Array.from(activeTouchPointersRef.current.values())
                      : [{ clientX: e.clientX, clientY: e.clientY }];
                  handleTouchLikeStart(pts, e.currentTarget, 'pointer');
                  return;
                }
                if (e.button !== 0) {
                  cleanupDragRef.current?.();
                  return;
                }
                startChartDrag(e.clientX, e.clientY, e.currentTarget, pid);
              }}
              onPointerMove={(e) => {
                const pid = typeof e.pointerId === 'number' ? e.pointerId : null;
                if (e.pointerType === 'touch') {
                  lastHandledTouchMoveRef.current = e.nativeEvent;
                  if (pid !== null && !activeTouchPointersRef.current.has(pid)) return;
                  if (pid === null && !touchDragRef.current.active) return;
                  lastTouchInteractionAtRef.current = Date.now();
                  if (pid !== null) {
                    activeTouchPointersRef.current.set(pid, {
                      clientX: e.clientX,
                      clientY: e.clientY,
                    });
                  }
                  if (touchDragRef.current.source === 'pointer') {
                    const pts =
                      activeTouchPointersRef.current.size > 0
                        ? Array.from(activeTouchPointersRef.current.values())
                        : [{ clientX: e.clientX, clientY: e.clientY }];
                    handleTouchLikeMove(pts, e.currentTarget);
                  }
                  return;
                }
                lastHandledPointerMoveRef.current = e.nativeEvent;
                if (
                  dragRef.current.dragging &&
                  (dragRef.current.pointerId === null || dragRef.current.pointerId === pid)
                ) {
                  applyChartDragMove(e.clientX, e.clientY);
                }
                updateChartHover(e.clientX, e.clientY, e.currentTarget);
              }}
              onPointerUp={(e) => {
                const pid = typeof e.pointerId === 'number' ? e.pointerId : null;
                if (
                  e.pointerType === 'touch' ||
                  (pid !== null && activeTouchPointersRef.current.has(pid))
                ) {
                  lastTouchInteractionAtRef.current = Date.now();
                  if (pid !== null) {
                    activeTouchPointersRef.current.delete(pid);
                    try {
                      if (e.currentTarget.hasPointerCapture?.(pid)) {
                        e.currentTarget.releasePointerCapture?.(pid);
                      }
                    } catch {
                      // Ignore release errors
                    }
                  }
                  if (activeTouchPointersRef.current.size === 0) {
                    cleanupTouchWindowRef.current?.();
                  }
                  if (touchDragRef.current.source === 'pointer') {
                    handleTouchLikeEnd(activeTouchPointersRef.current.size, false);
                  }
                  return;
                }
                if (dragRef.current.pointerId === pid) {
                  cleanupDragRef.current?.(e);
                }
              }}
              onPointerCancel={(e) => {
                const pid = typeof e.pointerId === 'number' ? e.pointerId : null;
                if (
                  e.pointerType === 'touch' ||
                  (pid !== null && activeTouchPointersRef.current.has(pid))
                ) {
                  lastTouchInteractionAtRef.current = Date.now();
                  if (pid !== null) {
                    activeTouchPointersRef.current.delete(pid);
                    try {
                      if (e.currentTarget.hasPointerCapture?.(pid)) {
                        e.currentTarget.releasePointerCapture?.(pid);
                      }
                    } catch {
                      // Ignore release errors
                    }
                  }
                  if (activeTouchPointersRef.current.size === 0) {
                    cleanupTouchWindowRef.current?.();
                  }
                  handleTouchLikeEnd(activeTouchPointersRef.current.size, true);
                  return;
                }
                if (dragRef.current.pointerId === pid) {
                  cleanupDragRef.current?.();
                }
                setHoverIdx(null);
                setHoverY(null);
                setHoveringPriceAxis(false);
              }}
              onLostPointerCapture={(e) => {
                const rawPid = (e as unknown as { pointerId?: number }).pointerId;
                const pid = typeof rawPid === 'number' ? rawPid : undefined;
                if (pid !== undefined && activeTouchPointersRef.current.has(pid)) {
                  lastTouchInteractionAtRef.current = Date.now();
                  activeTouchPointersRef.current.delete(pid);
                  if (activeTouchPointersRef.current.size === 0) {
                    cleanupTouchWindowRef.current?.();
                  }
                  handleTouchLikeEnd(activeTouchPointersRef.current.size, true);
                } else if (pid === undefined && activeTouchPointersRef.current.size > 0) {
                  lastTouchInteractionAtRef.current = Date.now();
                  activeTouchPointersRef.current.clear();
                  cleanupTouchWindowRef.current?.();
                  handleTouchLikeEnd(0, true);
                }
                if (
                  dragRef.current.dragging &&
                  (pid === undefined || dragRef.current.pointerId === pid)
                ) {
                  cleanupDragRef.current?.();
                }
              }}
              onPointerLeave={(e) => {
                if (e.pointerType === 'touch') return;
                if (dragRef.current.dragging) return;
                setHoverIdx(null);
                setHoverY(null);
                setHoveringPriceAxis(false);
              }}
              onMouseDown={(e) => {
                if (Date.now() - lastTouchInteractionAtRef.current < 800) return;
                if (e.button !== 0) {
                  cleanupDragRef.current?.();
                  return;
                }
                if (dragRef.current.dragging && dragRef.current.pointerId !== null) return;
                startChartDrag(e.clientX, e.clientY, e.currentTarget, null);
              }}
              onMouseUp={(e) => {
                cleanupDragRef.current?.(e);
              }}
              onMouseLeave={() => {
                if (dragRef.current.dragging) return;
                setHoverIdx(null);
                setHoverY(null);
                setHoveringPriceAxis(false);
              }}
              onMouseMove={(e) => {
                if (Date.now() - lastTouchInteractionAtRef.current < 800) return;
                if (dragRef.current.dragging && dragRef.current.pointerId !== null) return;
                updateChartHover(e.clientX, e.clientY, e.currentTarget);
              }}
              onTouchStart={(e) => {
                lastTouchInteractionAtRef.current = Date.now();
                if (activeTouchPointersRef.current.size > 0) return;
                handleTouchLikeStart(Array.from(e.touches), e.currentTarget, 'touch');
              }}
              onTouchMove={(e) => {
                lastTouchInteractionAtRef.current = Date.now();
                if (activeTouchPointersRef.current.size > 0) return;
                handleTouchLikeMove(Array.from(e.touches), e.currentTarget);
              }}
              onTouchEnd={(e) => {
                lastTouchInteractionAtRef.current = Date.now();
                if (activeTouchPointersRef.current.size > 0) return;
                handleTouchLikeEnd(e.touches.length, false);
              }}
              onTouchCancel={() => {
                lastTouchInteractionAtRef.current = Date.now();
                if (activeTouchPointersRef.current.size > 0) return;
                handleTouchLikeEnd(0, true);
              }}
            >
              <canvas
                ref={canvasRef}
                style={{
                  position: 'relative',
                  width: '100%',
                  height: '100%',
                  display: 'block',
                  fontVariantNumeric: 'tabular-nums',
                  zIndex: 1,
                }}
              />
              <canvas
                ref={underlayCanvasRef}
                style={{
                  position: 'absolute',
                  inset: 0,
                  width: '100%',
                  height: '100%',
                  display: 'block',
                  pointerEvents: 'none',
                  fontVariantNumeric: 'tabular-nums',
                  zIndex: 0,
                }}
              />
              <canvas
                ref={overlayCanvasRef}
                style={{
                  position: 'absolute',
                  inset: 0,
                  width: '100%',
                  height: '100%',
                  display: 'block',
                  pointerEvents: 'none',
                  fontVariantNumeric: 'tabular-nums',
                  zIndex: 2,
                }}
              />

              {(() => {
                const belowBadges = outOfViewportTraderBadges.filter((b) => b.direction === 'below');
                if (!showResetBtn && belowBadges.length === 0) return null;
                const chartWidthPx = chartViewportSize?.width || canvasRef.current?.clientWidth || 760;
                const rightOffset = chartScale
                  ? Math.max(80, chartWidthPx - chartScale.candlePlotW + 8)
                  : 80;
                const bottomOffset = chartScale
                  ? Math.max(
                      54,
                      effectiveChartHeight - (chartScale.plotBot + chartScale.bottomBadgePad) + 3,
                    )
                  : 84;
                return (
                  <div
                    ref={belowStackOverlayRef}
                    style={{
                      position: 'absolute',
                      left: 10,
                      right: rightOffset,
                      bottom: bottomOffset,
                      display: 'flex',
                      flexDirection: 'column',
                      gap: 6,
                      pointerEvents: 'none',
                      zIndex: 3,
                    }}
                  >
                    {showResetBtn && (
                      <button
                        ref={resetBtnRef}
                        type="button"
                        className="bn-tiny-btn"
                        onPointerDown={(e) => e.stopPropagation()}
                        onMouseDown={(e) => e.stopPropagation()}
                        onTouchStart={(e) => e.stopPropagation()}
                        onClick={() => {
                          setPanOffset(0);
                          setVisibleCount(80);
                          setPriceScaleFactor(1);
                        }}
                        style={{
                          alignSelf: 'flex-end',
                          pointerEvents: 'auto',
                          background: 'var(--color-BasicBg)',
                          border: '1px solid var(--color-PrimaryYellow)',
                          color: 'var(--color-PrimaryYellow)',
                        }}
                      >
                        回到最新
                      </button>
                    )}
                    {belowBadges.map((badge) => (
                      <div
                        key={badge.direction}
                        style={{
                          display: 'flex',
                          alignItems: 'center',
                          pointerEvents: 'none',
                        }}
                      >
                        <div
                          className="num"
                          onPointerDown={(e) => e.stopPropagation()}
                          onMouseDown={(e) => e.stopPropagation()}
                          onTouchStart={(e) => e.stopPropagation()}
                          style={{
                            pointerEvents: 'auto',
                            display: 'inline-flex',
                            alignItems: 'center',
                            flexWrap: 'wrap',
                            gap: 8,
                            maxWidth: '100%',
                            padding: '3px 8px',
                            borderRadius: 4,
                            background: 'var(--color-BasicBg)',
                            border: '1px solid var(--color-PrimaryYellow)',
                            color: 'var(--color-PrimaryText)',
                            fontSize: 11,
                            lineHeight: '16px',
                          }}
                        >
                          <span style={{ color: 'var(--color-PrimaryYellow)', fontWeight: 600 }}>
                            {badge.text}
                          </span>
                          <button
                            type="button"
                            className="bn-tiny-btn"
                            onClick={() => setFitTraderOverlay(true)}
                            style={{
                              background: 'var(--color-BtnBg)',
                              color: 'var(--color-TextOnYellow)',
                              border: 'none',
                              borderRadius: 3,
                              height: 'auto',
                              padding: '1px 7px',
                              fontSize: 11,
                              fontWeight: 600,
                              lineHeight: '16px',
                            }}
                          >
                            缩放适配带单价
                          </button>
                        </div>
                      </div>
                    ))}
                  </div>
                );
              })()}

              {/* OHLCV + MA HUD */}
              <MemoOhlcHud
                hoverStore={hoverStore}
                ohlcOverlayRef={ohlcOverlayRef}
                chartWidthPx={
                  chartViewportSize?.width || canvasRef.current?.clientWidth || 760
                }
                candlePlotW={chartScale?.candlePlotW ?? null}
                klines={klines}
                closedBarsLen={closedBars.length}
                visibleBarsLen={visibleBars.length}
                startIdx={startIdx}
                prefixMa7={prefixMa7}
                prefixMa25={prefixMa25}
                prefixMa99={prefixMa99}
                tailMa7={tailMa7}
                tailMa25={tailMa25}
                tailMa99={tailMa99}
                pricePrecision={symbolSpec.price_precision}
                quantityPrecision={symbolSpec.quantity_precision}
                activeSymbolNorm={activeSymbolNorm}
                theme={settings.theme}
              />

              {/* Out-of-viewport above trader price directional indicator + one-click zoom fit */}
              {outOfViewportTraderBadges
                .filter((badge) => badge.direction === 'above')
                .map((badge) => {
                  const topOffset = chartScale?.aboveBadgeTop ?? (chartScale?.topPad ?? 42) + 2;
                  const chartWidthPx = chartViewportSize?.width || canvasRef.current?.clientWidth || 760;
                  const badgeRightPx = chartScale
                    ? Math.max(78, chartWidthPx - chartScale.candlePlotW + 6)
                    : 78;
                  return (
                    <div
                      ref={aboveBadgeOverlayRef}
                      key={badge.direction}
                      style={{
                        position: 'absolute',
                        left: 10,
                        right: badgeRightPx,
                        top: topOffset,
                        display: 'flex',
                        alignItems: 'center',
                        pointerEvents: 'none',
                        zIndex: 3,
                      }}
                    >
                      <div
                        className="num"
                        onPointerDown={(e) => e.stopPropagation()}
                        onMouseDown={(e) => e.stopPropagation()}
                        onTouchStart={(e) => e.stopPropagation()}
                        style={{
                          pointerEvents: 'auto',
                          display: 'inline-flex',
                          alignItems: 'center',
                          flexWrap: 'wrap',
                          gap: 8,
                          maxWidth: '100%',
                          padding: '3px 8px',
                          borderRadius: 4,
                          background: 'var(--color-BasicBg)',
                          border: '1px solid var(--color-PrimaryYellow)',
                          color: 'var(--color-PrimaryText)',
                          fontSize: 11,
                          lineHeight: '16px',
                        }}
                      >
                        <span style={{ color: 'var(--color-PrimaryYellow)', fontWeight: 600 }}>
                          {badge.text}
                        </span>
                        <button
                          type="button"
                          className="bn-tiny-btn"
                          onClick={() => setFitTraderOverlay(true)}
                          style={{
                            background: 'var(--color-BtnBg)',
                            color: 'var(--color-TextOnYellow)',
                            border: 'none',
                            borderRadius: 3,
                            height: 'auto',
                            padding: '1px 7px',
                            fontSize: 11,
                            fontWeight: 600,
                            lineHeight: '16px',
                          }}
                        >
                          缩放适配带单价
                        </button>
                      </div>
                    </div>
                  );
                })}
            </div>
          </div>

          {/* Overlay Legend Strip (Trader Avg/Liq + All 8 CoinGlass Magnet Bands) */}
          {(showTraderOverlay || showLiqOverlay) && (
            <div
              className="num"
              style={{
                padding: '4px 12px',
                borderTop: '1px solid var(--color-LineSubtle)',
                display: 'flex',
                flexDirection: 'column',
                gap: 4,
                fontSize: 11,
              }}
            >
              {showTraderOverlay && (
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center' }}>
                  <span style={{ color: 'var(--color-TertiaryText)' }}>带单叠图:</span>
                  {traderOverlayLines.length > 0 ? (
                    traderOverlayLines.map((line) => (
                      <span
                        key={`${line.portfolioId}-${line.pos.symbol}-${line.pos.side}`}
                        className="micro-badge f-trader-overlay-badge num"
                        style={{
                          border: `1px solid ${line.pos.side === 'Long' ? 'var(--color-Buy)' : 'var(--color-Sell)'}`,
                        }}
                      >
                        <b style={{ maxWidth: '100%', overflowWrap: 'anywhere' }}>[{line.nickname}]</b>
                        {line.isTemporaryBenchmark && (
                          <span style={{ color: 'var(--color-PrimaryYellow)', whiteSpace: 'nowrap' }}>
                            · 临时对标
                          </span>
                        )}
                        <span
                          style={{
                            color: line.pos.side === 'Long' ? 'var(--color-Buy)' : 'var(--color-Sell)',
                            whiteSpace: 'nowrap',
                          }}
                        >
                          {line.pos.side === 'Long' ? '做多' : '做空'}{' '}
                          {line.pos.leverage
                            ? `${line.pos.leverage_inferred ? '~' : ''}${line.pos.leverage}x`
                            : '全仓'}
                        </span>
                        <span style={{ whiteSpace: 'nowrap' }}>
                          · 均价 {formatByPrecision(line.pos.entry_price, symbolSpec.price_precision)}
                        </span>
                        {line.isHighRiskInfiniteLev ? (
                          <span style={{ color: 'var(--color-Sell)', whiteSpace: 'nowrap' }}>
                            · 高危 (∞) 近强平
                          </span>
                        ) : (
                          line.liqPrice !== null && (
                            <span style={{ color: 'var(--color-EmphasizeText)', whiteSpace: 'nowrap' }}>
                              · 强平估算 {formatByPrecision(line.liqPrice, symbolSpec.price_precision)}
                            </span>
                          )
                        )}
                      </span>
                    ))
                  ) : (
                    <span style={{ color: 'var(--color-TertiaryText)' }}>
                      {activeBenchSnap
                        ? `已监控或对标带单员当前暂无 ${activeSymbolNorm} 持仓`
                        : watchedTraders.length === 0
                          ? '尚未添加监控带单员，前往「跟单交易」添加后即可在 K 线叠加均价与强平线'
                          : `已监控带单员当前暂无 ${activeSymbolNorm} 持仓`}
                    </span>
                  )}
                </div>
              )}

              {showLiqOverlay && liquidationBands.length > 0 && (
                <div className="liq-strip-row">
                  <span style={{ color: 'var(--color-TertiaryText)', flexShrink: 0 }}>
                    8档清算带(本地估算):
                  </span>
                  {liquidationBands.map((band) => (
                    <span
                      key={`${band.leverage_tier}-${band.is_short_liquidation ? 's' : 'l'}`}
                      className="micro-badge num"
                      style={{
                        flexShrink: 0,
                        color: band.is_short_liquidation ? 'var(--color-Buy)' : 'var(--color-Sell)',
                      }}
                    >
                      {band.label}{' '}
                      {formatByPrecision(band.center_price, symbolSpec.price_precision)} ($
                      {formatCompactUsd(band.intensity_usdt)})
                    </span>
                  ))}
                </div>
              )}
            </div>
          )}
        </div>

        {/* Bottom Panel */}
        <MemoFuturesBottomPanel
          bottomPanelRef={bottomPanelRef}
          bottomTab={bottomTab}
          onChangeBottomTab={onChangeBottomTab}
          allWatchedPositions={allWatchedPositions}
          watchedTradersCount={watchedTraders.length}
          alertHistory={alertHistory}
          popupEnabled={settings.popup_enabled}
          personalReadonlyApiEnabled={settings.personal_readonly_api_enabled}
          comparisonReport={comparisonReport}
          compareError={compareError}
          comparingPersonal={comparingPersonal}
          hasTargetComparePid={Boolean(targetComparePid)}
          activeBenchNickname={activeBenchSnap?.nickname ?? null}
          copyRatio={copyRatio}
          onRunPersonalComparison={stableRunPersonalComparison}
          onChangeSymbol={onChangeSymbol}
          onChangeBenchmarkTrader={onChangeBenchmarkTrader}
          onNavigateCopy={onNavigateCopy}
          onOpenDrawer={onOpenDrawer}
        />
      </div>

      {/* Middle 260px Column: OrderBook + [市场异动 | 最新成交] */}
      <MemoOrderBookColumn
        activeSymbolNorm={activeSymbolNorm}
        symbolSpec={symbolSpec}
        bookStore={bookStore}
        depthMode={depthMode}
        onChangeDepthMode={setDepthMode}
        tickMult={tickMult}
        onChangeTickMult={setTickMult}
        midTab={midTab}
        onChangeMidTab={setMidTab}
        refPrice={refPrice}
        priceChangePct={priceChangePct}
        elfAnomalies={elfAnomalies}
        onNavigateData={onNavigateData}
        onChangeSymbol={onChangeSymbol}
        streamStale={streamStale}
        wsReconnecting={wsReconnecting}
        wsLastError={wsLastError}
        chartError={chartError}
        isOffline={isOffline}
        onRefreshMarket={stableRefreshMarket}
        onOpenNetworkSettings={stableOpenNetworkSettings}
      />

      {/* Right 300px Column: Symbol-Aware Proportional Copy Sizer (Calc Only) */}
      <MemoCopySizerColumn
        activeSymbolNorm={activeSymbolNorm}
        symbolSpec={symbolSpec}
        refPrice={refPrice}
        benchTraderCandidates={benchTraderCandidates}
        activeBenchSnap={activeBenchSnap}
        isBenchWatched={isBenchWatched}
        onChangeBenchmarkTrader={onChangeBenchmarkTrader}
        activeBenchSymPos={activeBenchSymPos}
        activeBenchSymSummary={activeBenchSymSummary}
        isBenchInfiniteLev={isBenchInfiniteLev}
        rawBenchEffLev={rawBenchEffLev}
        benchmarkEffLev={benchmarkEffLev}
        symbolEffLev={symbolEffLev}
        capitalInput={capitalInput}
        onChangeCapitalInput={handleCapitalInputChange}
        capitalValidationError={capitalValidationError}
        capitalNum={capitalNum}
        copyRatio={copyRatio}
        onChangeCopyRatio={handleCopyRatioChange}
        stopLossPctInput={stopLossPctInput}
        onChangeStopLossPctInput={handleStopLossPctInputChange}
        stopLossValidationError={stopLossValidationError}
        sizingResult={sizingResult}
        entryDiffList={entryDiffList}
        storageWarning={copySizerStorageWarning}
        watchedCount={watchedTraders.length}
        onNavigateCopy={onNavigateCopy}
        onOpenDrawer={onOpenDrawer}
      />
    </main>
  );
});
