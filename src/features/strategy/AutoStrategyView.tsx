import { memo, Suspense, useEffect, useMemo, useRef, useState } from 'react';
import './strategy.css';
import { formatUserErrorZh } from '../../bridge/formatZh';
import {
  formatSecretStatusLabel,
  saveSecretsAtomically,
  summarizeUndecryptableKeys,
} from '../../bridge/secretFormat';
import {
  handleTablistKeyDown,
  hasModifierKey,
  interactiveRowProps,
  isImeComposing,
} from '../../design-system/a11y';
import { ErrorBoundary } from '../../design-system/ErrorBoundary';
import { HelpTip } from '../../design-system/HelpTip';
import { lazyWithRetry } from '../../design-system/lazyWithRetry';
import {
  formatLocaleNumber,
  formatPct,
  formatSignedPct,
  formatSmartPrice,
  formatSmartQty,
  formatTimeZh,
  getSignedDisplayTone,
  isDisplayNonNegative,
  isDisplayZero,
  isFiniteNumber,
  parseDecimalOrScientificInput,
} from '../../utils/priceFormat';
import {
  FUTURES_SYMBOL_FORMAT_ERROR,
  FUTURES_SYMBOL_INPUT_MAX_LEN,
  resolveFuturesSymbolInput,
} from '../../utils/symbolInput';
import { validateAiEndpointUrl, validateSecretInput } from '../../utils/url';
import { triggerTextDownload } from '../../utils/textDownload';
import type {
  BacktestReport,
  BcmBridge,
  EventCatalystBias,
  ExecutionMode,
  MemeRadarDashboardState,
  ProxyMode,
  SecretStatus,
  StrategyConfig,
  StrategyDashboardState,
  StrategyPreset,
  TradeReviewExportFormat,
  TradeReviewExportKind,
} from '../../bridge/types';
import type { MemeRadarViewCache } from './MemeRadarTab';
import { formatCloseReasonZh } from './strategyLabels';

const LazyMemeRadarTab = lazyWithRetry(() =>
  import('./MemeRadarTab').then((m) => ({ default: m.MemeRadarTab })),
);

export interface BacktestErrorCache {
  message: string;
  symbol: string;
  interval: string;
  limit: number;
  allowNetworkAction?: boolean;
}

export interface StrategyMutationErrorCache {
  message: string;
  allowNetworkAction?: boolean;
  retryKind?: 'kill';
}

export interface StrategyViewCache {
  state: StrategyDashboardState | null;
  stateUpdatedAtMs?: number;
  secretStatus: SecretStatus | null;
  secretStatusUpdatedAtMs?: number;
  memeRadarState?: MemeRadarDashboardState | null;
  memeRadarUpdatedAtMs?: number;
  memeRadarScanError?: string | null;
  memeRadarScanErrorAllowNetwork?: boolean;
  memeRadarScanStatus?: string | null;
  reports: BacktestReport[];
  lastBacktestRisk?: StrategyConfig['risk'] | null;
  selectedReportPreset: StrategyPreset;
  btSymbol: string;
  btInterval: string;
  btLimit?: number;
  backtestError?: BacktestErrorCache | null;
  backtestStatusMessage?: string | null;
  mutationError?: StrategyMutationErrorCache | null;
  mutationStatusMessage?: string | null;
}

const STRATEGY_STATE_CACHE_TTL_MS = 30_000;
const SECRET_STATUS_CACHE_TTL_MS = 60_000;
const MAX_VISIBLE_STRATEGY_LOGS = 120;

interface AutoStrategyViewProps {
  bridge: BcmBridge;
  initialCache?: StrategyViewCache;
  onCacheUpdate?: (cache: StrategyViewCache) => void;
  onBacktestStart?: () => number;
  onBacktestPatch?: (
    ticket: number,
    patch: Partial<
      Pick<
        StrategyViewCache,
        | 'btSymbol'
        | 'btInterval'
        | 'btLimit'
        | 'reports'
        | 'lastBacktestRisk'
        | 'selectedReportPreset'
        | 'backtestError'
        | 'backtestStatusMessage'
      >
    >,
  ) => void;
  backtestSyncSeq?: number;
  onStrategyMutationStart?: () => number;
  onStrategyMutationPatch?: (
    ticket: number,
    patch: Partial<
      Pick<StrategyViewCache, 'state' | 'stateUpdatedAtMs' | 'mutationError' | 'mutationStatusMessage'>
    >,
  ) => void;
  onMemeScanStart?: () => number;
  onMemeScanPatch?: (ticket: number, patch: Partial<MemeRadarViewCache>) => void;
  memeScanSyncSeq?: number;
  cacheEpoch?: number;
  proxyMode?: ProxyMode;
  onOpenNetworkSettings?: () => void;
  onSecretStatusChange?: (status: SecretStatus) => void;
}

const PRESET_OPTIONS: { id: StrategyPreset; name: string; desc: string }[] = [
  {
    id: 'RegimeAdaptive',
    name: 'AI 市场状态自适应 (推荐)',
    desc: '根据 ADX + 波动率在趋势/震荡间自动切换，波动极端时自动空仓回避插针',
  },
  {
    id: 'TrendBreakout',
    name: '趋势突破跟踪 (低回撤)',
    desc: 'EMA20/50 + 唐奇安通道突破 + 2 ATR 硬止损 + 2R 减半保本，低频稳健',
  },
  {
    id: 'MeanReversion',
    name: '均值回归反打 (高胜率)',
    desc: 'RSI 极端超买/超卖 + 布林带拐头回归中轨 + 硬止损防单边暴跌',
  },
  {
    id: 'CompoundRollingExp',
    name: '小资金浮盈滚仓实验 (高风险)',
    desc: '高风险实验对比用：顺势浮盈 ≥ +1.5R 时分批金字塔加仓，实测高回撤/高爆仓率',
  },
  {
    id: 'EventDrivenAoying',
    name: '事件驱动 · 熬鹰预期差',
    desc: '融合重大催化预期发酵顺势埋伏 + 恐慌抛售 / 盲目追高（FOMO）极端情绪接针反打 + >20% 逻辑破坏硬止损与宏观事件暂停',
  },
  {
    id: 'LiquiditySweepStructure',
    name: '裸K结构 · 流动性扫损 (窄止损高盈亏比)',
    desc: '零均线依赖（21 根预热）：专打前高/前低放量插针扫损收回与突破回踩承接，窄止损放结构位外、目标 ≥2.5R；支持全市场动态扩池（最多追加 6 个活跃合约）与 0-Token 跨所筹码熔断',
  },
];

const QUICK_SYMBOLS = ['BTCUSDT', 'ETHUSDT', 'SOLUSDT', 'BNBUSDT', 'DOGEUSDT'];
const MAX_MANAGED_SYMBOLS = 10;
const SYMBOL_TOKEN_RE = /^[A-Z0-9]{1,24}$/;

function parseSymbolsDraft(raw: string): {
  symbols: string[];
  invalidTokens: string[];
  exceededMax: boolean;
} {
  const seen = new Set<string>();
  const valid: string[] = [];
  const invalidTokens: string[] = [];
  for (const part of raw.split(/[,，]/)) {
    const token = part.trim().toUpperCase();
    if (!token) continue;
    if (!SYMBOL_TOKEN_RE.test(token)) {
      invalidTokens.push(token);
      continue;
    }
    if (!seen.has(token)) {
      seen.add(token);
      valid.push(token);
    }
  }
  return {
    symbols: valid.slice(0, MAX_MANAGED_SYMBOLS),
    invalidTokens,
    exceededMax: valid.length > MAX_MANAGED_SYMBOLS,
  };
}
const BACKTEST_LIMIT_OPTIONS = [240, 500, 1000, 1500] as const;
const STRATEGY_INTERVAL_OPTIONS = ['1m', '5m', '15m', '1h', '4h', '1d'] as const;
const BACKTEST_INTERVAL_OPTIONS = ['5m', '15m', '1h', '4h', '1d'] as const;

const BACKTEST_COST_MULT_OPTIONS = [1, 2, 3] as const;

type RiskNumericField =
  | 'risk_per_trade_pct'
  | 'max_leverage'
  | 'daily_max_drawdown_pct'
  | 'max_open_positions'
  | 'max_portfolio_exposure_pct'
  | 'max_same_side_positions';

interface NumericBoundSpec {
  label: string;
  min: number;
  max: number;
  unit: string;
  integer?: boolean;
}

const DEFAULT_RISK_CONFIG: StrategyConfig['risk'] = {
  risk_per_trade_pct: 1,
  max_leverage: 5,
  daily_max_drawdown_pct: 3,
  max_open_positions: 2,
  initial_capital_usdt: 1000,
  max_portfolio_exposure_pct: 500,
  max_same_side_positions: 2,
};

const RISK_FIELD_SPECS: Record<RiskNumericField, NumericBoundSpec> = {
  risk_per_trade_pct: { label: '单笔最大止损风险', min: 0.25, max: 5, unit: '%' },
  max_leverage: { label: '最大杠杆上限', min: 1, max: 20, unit: 'x', integer: true },
  daily_max_drawdown_pct: { label: '日内回撤熔断线', min: 1, max: 25, unit: '%' },
  max_open_positions: { label: '最大同时持仓数', min: 1, max: 5, unit: ' 仓', integer: true },
  max_portfolio_exposure_pct: { label: '组合总名义敞口上限', min: 50, max: 1500, unit: '%', integer: true },
  max_same_side_positions: { label: '同向最大持仓数', min: 1, max: 5, unit: ' 仓', integer: true },
};

const CAPITAL_BOUND_SPEC: NumericBoundSpec = {
  label: '重置模拟盘本金',
  min: 10,
  max: 10_000_000,
  unit: ' USDT',
};

type BoundedParseResult =
  | { ok: true; value: number }
  | { ok: false; reason: 'empty' | 'nonfinite' | 'range'; clampedValue?: number; isPositive?: boolean };

function parseBoundedNumber(raw: string, spec: NumericBoundSpec): BoundedParseResult {
  if (!raw.trim()) return { ok: false, reason: 'empty' };
  const parsed = parseDecimalOrScientificInput(raw);
  if (!Number.isFinite(parsed)) return { ok: false, reason: 'nonfinite' };
  const normalized = spec.integer ? Math.round(parsed) : parsed;
  if (normalized < spec.min || normalized > spec.max) {
    return {
      ok: false,
      reason: 'range',
      clampedValue: Math.min(spec.max, Math.max(spec.min, normalized)),
      isPositive: parsed > 0,
    };
  }
  return { ok: true, value: normalized };
}

function buildRiskDrafts(risk: StrategyConfig['risk']): Record<RiskNumericField, string> {
  return {
    risk_per_trade_pct: String(risk.risk_per_trade_pct),
    max_leverage: String(risk.max_leverage),
    daily_max_drawdown_pct: String(risk.daily_max_drawdown_pct),
    max_open_positions: String(risk.max_open_positions),
    max_portfolio_exposure_pct: String(risk.max_portfolio_exposure_pct ?? 500),
    max_same_side_positions: String(risk.max_same_side_positions ?? 2),
  };
}

const MAX_JS_DATE_MS = 8.64e15;

export function formatShortDateTime(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0 || ms > MAX_JS_DATE_MS) return '--';
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return '--';
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function formatBacktestTimeSpan(report: BacktestReport | null): string | null {
  if (!report || report.equity_curve.length === 0) return null;
  const firstTs = report.equity_curve[0].timestamp_ms;
  const lastTs = report.equity_curve[report.equity_curve.length - 1].timestamp_ms;
  const firstStr = formatShortDateTime(firstTs);
  const lastStr = formatShortDateTime(lastTs);
  if (firstStr === '--' || lastStr === '--') {
    return null;
  }
  const warmupBars = report.preset === 'LiquiditySweepStructure' ? 21 : 52;
  const effectiveBars = Math.max(0, report.bar_count - warmupBars);
  return `${firstStr} ~ ${lastStr}（共 ${report.bar_count} 根 · 指标预热 ${warmupBars} 根 · 有效评估 ${effectiveBars} 根）`;
}

function formatStrategyLogTag(symbol: string): string {
  if (symbol === 'SYSTEM') return '系统';
  if (symbol === 'RISK') return '风控';
  return symbol;
}

function isBlurTargetingAction(
  relatedTarget: EventTarget | null,
  pendingAction: 'save' | 'reset' | 'backtest' | null,
  action: 'save' | 'reset' | 'backtest',
): boolean {
  return (
    pendingAction === action ||
    (relatedTarget instanceof HTMLElement && relatedTarget.dataset.strategyAction === action)
  );
}

function formatNum(n: number, digits = 2): string {
  return formatLocaleNumber(n, {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  });
}

function buildEquityPolyline(report: BacktestReport): string {
  const pts = report.equity_curve.filter((p) => Number.isFinite(p.equity_usdt));
  if (pts.length === 0) return '0,42 320,42';
  if (pts.length === 1) return '0.0,42.0 320.0,42.0';
  let min = pts[0].equity_usdt;
  let max = pts[0].equity_usdt;
  for (let i = 1; i < pts.length; i += 1) {
    const v = pts[i].equity_usdt;
    if (v < min) min = v;
    if (v > max) max = v;
  }
  const flatSpan = max - min < 1e-9;
  const span = Math.max(max - min, 1);
  return pts
    .map((p, idx) => {
      const x = (idx / (pts.length - 1)) * 320;
      const y = flatSpan ? 42 : 74 - ((p.equity_usdt - min) / span) * 64;
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(' ');
}

export const AutoStrategyView = memo(function AutoStrategyView({
  bridge,
  initialCache,
  onCacheUpdate,
  onBacktestStart,
  onBacktestPatch,
  backtestSyncSeq = 0,
  onStrategyMutationStart,
  onStrategyMutationPatch,
  onMemeScanStart,
  onMemeScanPatch,
  memeScanSyncSeq = 0,
  cacheEpoch = 0,
  proxyMode,
  onOpenNetworkSettings,
  onSecretStatusChange,
}: AutoStrategyViewProps) {
  const proxyModeRef = useRef(proxyMode);
  proxyModeRef.current = proxyMode;
  const [state, setState] = useState<StrategyDashboardState | null>(
    () => initialCache?.state ?? null,
  );
  const [secretStatus, setSecretStatus] = useState<SecretStatus | null>(
    () => initialCache?.secretStatus ?? null,
  );
  const [btSymbol, setBtSymbol] = useState(() => initialCache?.btSymbol ?? 'BTCUSDT');
  const [btInterval, setBtInterval] = useState(() => initialCache?.btInterval ?? '15m');
  const [btLimit, setBtLimit] = useState(() => initialCache?.btLimit ?? 500);
  const [comparing, setComparing] = useState(false);
  const [reports, setReports] = useState<BacktestReport[]>(() => initialCache?.reports ?? []);
  const [lastBacktestRisk, setLastBacktestRisk] = useState<StrategyConfig['risk'] | null>(
    () => initialCache?.lastBacktestRisk ?? null,
  );
  const [selectedReportPreset, setSelectedReportPreset] = useState<StrategyPreset>(
    () => initialCache?.selectedReportPreset ?? 'RegimeAdaptive',
  );
  const [backtestError, setBacktestError] = useState<BacktestErrorCache | null>(
    () => initialCache?.backtestError ?? null,
  );
  const [mutationError, setMutationError] = useState<StrategyMutationErrorCache | null>(
    () => initialCache?.mutationError ?? null,
  );
  const [statusMessage, setStatusMessage] = useState<string | null>(() =>
    initialCache?.backtestError || initialCache?.mutationError
      ? null
      : (initialCache?.mutationStatusMessage ?? initialCache?.backtestStatusMessage ?? null),
  );
  const [errorMessage, setErrorMessage] = useState<string | null>(() => {
    if (initialCache?.backtestError) {
      return `回测拉取失败（${initialCache.backtestError.symbol} ${initialCache.backtestError.interval}）：${initialCache.backtestError.message}`;
    }
    if (initialCache?.mutationError) {
      return initialCache.mutationError.message;
    }
    return null;
  });
  const [errorAllowsNetworkAction, setErrorAllowsNetworkAction] = useState<boolean>(() =>
    Boolean(
      initialCache?.backtestError?.allowNetworkAction ??
        initialCache?.mutationError?.allowNetworkAction,
    ),
  );
  const [stateLoadError, setStateLoadError] = useState<string | null>(null);
  const showLocalError = (msg: string) => {
    setErrorAllowsNetworkAction(false);
    setErrorMessage(msg);
  };
  const showNetworkError = (msg: string) => {
    setErrorAllowsNetworkAction(true);
    setErrorMessage(msg);
  };
  const clearBannerError = () => {
    setErrorAllowsNetworkAction(false);
    setBacktestError(null);
    setMutationError(null);
    setErrorMessage(null);
  };
  const [showCatalystConfig, setShowCatalystConfig] = useState(false);

  const [btCostMult, setBtCostMult] = useState<number>(1);
  const [exportingReview, setExportingReview] = useState(false);
  const [draftConfig, setDraftConfig] = useState<StrategyConfig | null>(
    () => initialCache?.state?.config ?? null,
  );
  const [riskDrafts, setRiskDrafts] = useState<Record<RiskNumericField, string>>(() =>
    initialCache?.state
      ? buildRiskDrafts(initialCache.state.config.risk)
      : {
          risk_per_trade_pct: '1',
          max_leverage: '5',
          daily_max_drawdown_pct: '3',
          max_open_positions: '2',
          max_portfolio_exposure_pct: '500',
          max_same_side_positions: '2',
        },
  );
  const [symbolsDraft, setSymbolsDraft] = useState(
    () => initialCache?.state?.config.symbols.join(',') ?? '',
  );
  const [resetCapitalInput, setResetCapitalInput] = useState(() =>
    initialCache?.state ? String(initialCache.state.config.risk.initial_capital_usdt) : '1000',
  );

  const [showApiConfig, setShowApiConfig] = useState(false);
  const [strategyTab, setStrategyTab] = useState<'quant' | 'meme'>('quant');
  const [memeResetSeq, setMemeResetSeq] = useState(0);
  const [confirmAction, setConfirmAction] = useState<'kill' | 'reset' | null>(null);
  const [tnKeyInput, setTnKeyInput] = useState('');
  const [tnSecInput, setTnSecInput] = useState('');
  const [aiKeyInput, setAiKeyInput] = useState('');
  const [tnTestResult, setTnTestResult] = useState<string | null>(null);
  const [testingTestnet, setTestingTestnet] = useState(false);
  const [mutatingStrategy, setMutatingStrategy] = useState(false);
  const pendingActionRef = useRef<'save' | 'reset' | 'backtest' | null>(null);
  const dirtyDraftRef = useRef(false);
  const dirtyResetCapitalRef = useRef(false);
  const strategyReqSeq = useRef(0);
  const secretStatusSeqRef = useRef(0);
  const strategyMutationCountRef = useRef(0);
  const strategyMutationPendingRef = useRef(false);
  const compareBacktestSeqRef = useRef(0);
  const comparePendingRef = useRef(false);
  const selectedReportPresetRef = useRef<StrategyPreset>(selectedReportPreset);
  selectedReportPresetRef.current = selectedReportPreset;
  const testnetTestSeqRef = useRef(0);
  const testnetTestPendingRef = useRef(false);
  const mountedRef = useRef(true);
  const stateUpdatedAtMsRef = useRef<number>(initialCache?.stateUpdatedAtMs ?? 0);
  const secretStatusUpdatedAtMsRef = useRef<number>(initialCache?.secretStatusUpdatedAtMs ?? 0);
  const [memeCache, setMemeCache] = useState<MemeRadarViewCache>(() => ({
    state: initialCache?.memeRadarState ?? null,
    updatedAtMs: initialCache?.memeRadarUpdatedAtMs ?? 0,
    scanError: initialCache?.memeRadarScanError ?? null,
    scanErrorAllowNetwork: initialCache?.memeRadarScanErrorAllowNetwork ?? false,
    scanStatus: initialCache?.memeRadarScanStatus ?? null,
  }));
  const [localMemeScanSyncSeq, setLocalMemeScanSyncSeq] = useState(0);
  const prevCacheEpochRef = useRef(cacheEpoch);
  useEffect(() => {
    if (prevCacheEpochRef.current === cacheEpoch) return;
    prevCacheEpochRef.current = cacheEpoch;
    stateUpdatedAtMsRef.current = 0;
    setMemeCache({
      state: null,
      updatedAtMs: 0,
      scanError: null,
      scanErrorAllowNetwork: false,
      scanStatus: null,
    });
    clearBannerError();
    setStateLoadError(null);
    void loadStrategyState();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cacheEpoch]);
  const onBacktestStartRef = useRef(onBacktestStart);
  onBacktestStartRef.current = onBacktestStart;
  const onBacktestPatchRef = useRef(onBacktestPatch);
  onBacktestPatchRef.current = onBacktestPatch;
  const onStrategyMutationStartRef = useRef(onStrategyMutationStart);
  onStrategyMutationStartRef.current = onStrategyMutationStart;
  const onStrategyMutationPatchRef = useRef(onStrategyMutationPatch);
  onStrategyMutationPatchRef.current = onStrategyMutationPatch;
  const cacheSnapshotRef = useRef<StrategyViewCache>({
    state,
    stateUpdatedAtMs: stateUpdatedAtMsRef.current,
    secretStatus,
    secretStatusUpdatedAtMs: secretStatusUpdatedAtMsRef.current,
    memeRadarState: memeCache.state,
    memeRadarUpdatedAtMs: memeCache.updatedAtMs,
    memeRadarScanError: memeCache.scanError ?? null,
    memeRadarScanErrorAllowNetwork: memeCache.scanErrorAllowNetwork ?? false,
    memeRadarScanStatus: memeCache.scanStatus ?? null,
    reports,
    lastBacktestRisk,
    selectedReportPreset,
    btSymbol,
    btInterval,
    btLimit,
    backtestError,
    backtestStatusMessage: statusMessage,
    mutationError,
  });

  const onSecretStatusChangeRef = useRef(onSecretStatusChange);
  onSecretStatusChangeRef.current = onSecretStatusChange;
  const onCacheUpdateRef = useRef(onCacheUpdate);
  onCacheUpdateRef.current = onCacheUpdate;

  cacheSnapshotRef.current = {
    state,
    stateUpdatedAtMs: stateUpdatedAtMsRef.current,
    secretStatus,
    secretStatusUpdatedAtMs: secretStatusUpdatedAtMsRef.current,
    memeRadarState: memeCache.state,
    memeRadarUpdatedAtMs: memeCache.updatedAtMs,
    memeRadarScanError: memeCache.scanError ?? null,
    memeRadarScanErrorAllowNetwork: memeCache.scanErrorAllowNetwork ?? false,
    memeRadarScanStatus: memeCache.scanStatus ?? null,
    reports,
    lastBacktestRisk,
    selectedReportPreset,
    btSymbol,
    btInterval,
    btLimit,
    backtestError,
    backtestStatusMessage: statusMessage,
    mutationError,
  };

  useEffect(() => {
    onCacheUpdateRef.current?.(cacheSnapshotRef.current);
  }, [
    state,
    secretStatus,
    memeCache,
    reports,
    lastBacktestRisk,
    selectedReportPreset,
    btSymbol,
    btInterval,
    btLimit,
    backtestError,
    statusMessage,
    mutationError,
  ]);

  const markPendingAction = (action: 'save' | 'reset' | 'backtest') => {
    pendingActionRef.current = action;
    window.setTimeout(() => {
      if (pendingActionRef.current === action) {
        pendingActionRef.current = null;
      }
    }, 0);
  };

  const syncConfigDrafts = (cfg: StrategyConfig) => {
    dirtyDraftRef.current = false;
    setDraftConfig(cfg);
    setRiskDrafts(buildRiskDrafts(cfg.risk));
    setSymbolsDraft(cfg.symbols.join(','));
  };

  useEffect(() => {
    if (backtestSyncSeq === 0 || !initialCache) return;
    if (initialCache.state) {
      const incomingTs = initialCache.stateUpdatedAtMs ?? 0;
      const isNewerState = incomingTs === 0 || incomingTs >= stateUpdatedAtMsRef.current;
      stateUpdatedAtMsRef.current = incomingTs || stateUpdatedAtMsRef.current;
      setState(initialCache.state);
      if (isNewerState) {
        if (!dirtyDraftRef.current) {
          syncConfigDrafts(initialCache.state.config);
        }
        if (!dirtyResetCapitalRef.current) {
          setResetCapitalInput(String(initialCache.state.config.risk.initial_capital_usdt));
        }
      }
    }
    setReports(initialCache.reports);
    setLastBacktestRisk(initialCache.lastBacktestRisk ?? null);
    setSelectedReportPreset(initialCache.selectedReportPreset);
    setBtSymbol(initialCache.btSymbol);
    setBtInterval(initialCache.btInterval);
    if (initialCache.btLimit !== undefined) {
      setBtLimit(initialCache.btLimit);
    }
    setBacktestError(initialCache.backtestError ?? null);
    setMutationError(initialCache.mutationError ?? null);
    if (initialCache.backtestError) {
      setStatusMessage(null);
      setErrorAllowsNetworkAction(Boolean(initialCache.backtestError.allowNetworkAction));
      setErrorMessage(
        `回测拉取失败（${initialCache.backtestError.symbol} ${initialCache.backtestError.interval}）：${initialCache.backtestError.message}`,
      );
    } else if (initialCache.mutationError) {
      setStatusMessage(null);
      setErrorAllowsNetworkAction(Boolean(initialCache.mutationError.allowNetworkAction));
      setErrorMessage(initialCache.mutationError.message);
    } else {
      setBacktestError(null);
      setMutationError(null);
      setErrorAllowsNetworkAction(false);
      setErrorMessage(null);
      if (initialCache.mutationStatusMessage) {
        setStatusMessage(initialCache.mutationStatusMessage);
      } else if (initialCache.backtestStatusMessage) {
        setStatusMessage(initialCache.backtestStatusMessage);
      }
    }
  }, [backtestSyncSeq, initialCache]);

  useEffect(() => {
    if (memeScanSyncSeq === 0 || !initialCache) return;
    setMemeCache({
      state: initialCache.memeRadarState ?? null,
      updatedAtMs: initialCache.memeRadarUpdatedAtMs ?? 0,
      scanError: initialCache.memeRadarScanError ?? null,
      scanErrorAllowNetwork: initialCache.memeRadarScanErrorAllowNetwork ?? false,
      scanStatus: initialCache.memeRadarScanStatus ?? null,
    });
    setLocalMemeScanSyncSeq((n) => n + 1);
  }, [memeScanSyncSeq, initialCache]);

  const loadStrategyState = async () => {
    const seq = ++strategyReqSeq.current;
    setStateLoadError(null);
    setErrorMessage((prev) => (prev && prev.startsWith('加载策略与风控状态失败：') ? null : prev));
    try {
      const st = await bridge.getStrategyState();
      if (!mountedRef.current || seq !== strategyReqSeq.current) return;
      stateUpdatedAtMsRef.current = Date.now();
      setState(st);
      setStateLoadError(null);
      setErrorMessage((prev) => (prev && prev.startsWith('加载策略与风控状态失败：') ? null : prev));
      if (!dirtyDraftRef.current) {
        syncConfigDrafts(st.config);
      }
      if (!dirtyResetCapitalRef.current) {
        setResetCapitalInput(String(st.config.risk.initial_capital_usdt));
      }
    } catch (err) {
      if (!mountedRef.current || seq !== strategyReqSeq.current) return;
      const msg = `加载策略与风控状态失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`;
      setStateLoadError(msg);
      showLocalError(msg);
    }
  };

  useEffect(() => {
    mountedRef.current = true;
    let mounted = true;
    const now = Date.now();
    const hasFreshState = Boolean(
      initialCache?.state &&
        stateUpdatedAtMsRef.current > 0 &&
        now - stateUpdatedAtMsRef.current < STRATEGY_STATE_CACHE_TTL_MS,
    );
    const hasFreshSecrets = Boolean(
      initialCache?.secretStatus &&
        secretStatusUpdatedAtMsRef.current > 0 &&
        now - secretStatusUpdatedAtMsRef.current < SECRET_STATUS_CACHE_TTL_MS,
    );

    if (!hasFreshState) {
      void loadStrategyState();
    }

    if (!hasFreshSecrets) {
      const secSeq = ++secretStatusSeqRef.current;
      void bridge
        .getSecretStatus()
        .then((sec) => {
          if (!mounted || secSeq !== secretStatusSeqRef.current) return;
          secretStatusUpdatedAtMsRef.current = Date.now();
          setSecretStatus(sec);
          onSecretStatusChange?.(sec);
        })
        .catch((err) => {
          if (!mounted || secSeq !== secretStatusSeqRef.current) return;
          const msg = `加载密钥配置状态失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`;
          setErrorMessage((prev) => {
            if (prev) return prev;
            setErrorAllowsNetworkAction(false);
            return msg;
          });
        });
    }

    let unlisten: (() => void) | undefined;
    void bridge
      .onStrategyStateUpdated((st) => {
        if (!mounted) return;
        // Ignore background worker pushes while an explicit save/kill/reset mutation is in flight.
        if (strategyMutationCountRef.current > 0) return;
        strategyReqSeq.current += 1;
        stateUpdatedAtMsRef.current = Date.now();
        setState(st);
        if (!dirtyDraftRef.current) {
          syncConfigDrafts(st.config);
        }
        if (!dirtyResetCapitalRef.current) {
          setResetCapitalInput(String(st.config.risk.initial_capital_usdt));
        }
      })
      .then((fn) => {
        if (!mounted) {
          fn();
          return;
        }
        unlisten = fn;
      })
      .catch((err) => {
        console.warn('[bcm] AutoStrategyView onStrategyStateUpdated subscribe failed:', err);
        if (mounted) {
          const msg = `策略状态实时推送订阅失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`;
          setErrorMessage((prev) => {
            if (prev) return prev;
            setErrorAllowsNetworkAction(false);
            return msg;
          });
        }
      });

    return () => {
      mounted = false;
      mountedRef.current = false;
      onCacheUpdateRef.current?.(cacheSnapshotRef.current);
      unlisten?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bridge]);

  const activeReport = useMemo(
    () =>
      reports.find((r) => r.preset === selectedReportPreset) ?? reports[0] ?? null,
    [reports, selectedReportPreset],
  );
  const activeEquityPolyline = useMemo(
    () => (activeReport ? buildEquityPolyline(activeReport) : ''),
    [activeReport],
  );

  const resolveValidatedRiskDraft = (actionLabel: string): StrategyConfig['risk'] | null => {
    if (!draftConfig) return null;
    const nextRisk = { ...draftConfig.risk };
    const fields: RiskNumericField[] = [
      'risk_per_trade_pct',
      'max_leverage',
      'daily_max_drawdown_pct',
      'max_open_positions',
      'max_portfolio_exposure_pct',
      'max_same_side_positions',
    ];
    for (const field of fields) {
      const spec = RISK_FIELD_SPECS[field];
      const parsed = parseBoundedNumber(riskDrafts[field], spec);
      if (!parsed.ok) {
        const fallback = draftConfig.risk[field] ?? DEFAULT_RISK_CONFIG[field];
        setRiskDrafts((prev) => ({ ...prev, [field]: String(fallback) }));
        showLocalError(
          `${spec.label}校验失败：请输入 ${spec.min}–${spec.max}${spec.unit} 之间的有限正数，已拦截${actionLabel}并恢复为 ${fallback}${spec.unit}`,
        );
        return null;
      }
      nextRisk[field] = parsed.value;
    }
    return nextRisk;
  };

  const handleCompareBacktest = async (overrideParams?: {
    symbol?: string;
    interval?: string;
    limit?: number;
  }) => {
    pendingActionRef.current = null;
    if (comparePendingRef.current) return;
    clearBannerError();
    setStatusMessage(null);
    const effectiveRisk = draftConfig
      ? resolveValidatedRiskDraft('回测')
      : state?.config.risk;
    if (draftConfig && !effectiveRisk) return;
    const rawSymbolInput = overrideParams?.symbol ?? btSymbol;
    const resolved = resolveFuturesSymbolInput(rawSymbolInput.trim() || 'BTCUSDT');
    if (!resolved) {
      showLocalError(FUTURES_SYMBOL_FORMAT_ERROR);
      return;
    }
    const sym = resolved.symbol;
    const reqInterval = overrideParams?.interval ?? btInterval;
    const reqLimit = overrideParams?.limit ?? btLimit;
    const reqRisk = effectiveRisk ?? null;
    const rawEventCatalyst = draftConfig?.event_catalyst ?? state?.config.event_catalyst;
    const reqEventCatalyst = rawEventCatalyst
      ? {
          ...rawEventCatalyst,
          catalyst_note: rawEventCatalyst.catalyst_note.trim().slice(0, 400),
        }
      : undefined;
    const seq = ++compareBacktestSeqRef.current;
    const ticket = onBacktestStartRef.current ? onBacktestStartRef.current() : seq;
    comparePendingRef.current = true;
    setBtSymbol(sym);
    setBtInterval(reqInterval);
    setBtLimit(reqLimit);
    setComparing(true);
    try {
      const list =
        btCostMult === 1
          ? await bridge.compareStrategyPresets(
              sym,
              reqInterval,
              reqLimit,
              reqRisk ?? undefined,
              reqEventCatalyst,
            )
          : await bridge.compareStrategyPresets(
              sym,
              reqInterval,
              reqLimit,
              reqRisk ?? undefined,
              reqEventCatalyst,
              btCostMult,
              true,
            );
      if (seq !== compareBacktestSeqRef.current) return;
      const curPreset = selectedReportPresetRef.current;
      const nextSelectedPreset =
        list.length > 0 && !list.some((r) => r.preset === curPreset)
          ? list[0].preset
          : curPreset;
      const levText = reqRisk
        ? ` · ${reqRisk.max_leverage}x 杠杆 / 单笔 ${reqRisk.risk_per_trade_pct}%`
        : '';
      const costText = btCostMult > 1 ? ` · ${btCostMult}x 滑点手续费压力` : '';
      const eventText =
        reqEventCatalyst && reqEventCatalyst.bias !== 'Neutral'
          ? ` · 事件方向 ${reqEventCatalyst.bias === 'Bullish' ? '看多发酵' : '看空/兑现'}`
          : '';
      const doneMsg = `已完成 ${sym} (${reqInterval}) 最近 ${reqLimit} 根已收盘 K 线的 6 套策略真实回测对比${levText}${costText}${eventText}`;
      const backtestPatch = {
        btSymbol: sym,
        btInterval: reqInterval,
        btLimit: reqLimit,
        reports: list,
        lastBacktestRisk: reqRisk,
        selectedReportPreset: nextSelectedPreset,
        backtestError: null,
        backtestStatusMessage: doneMsg,
      };
      if (mountedRef.current) {
        setReports(list);
        setLastBacktestRisk(reqRisk);
        setSelectedReportPreset(nextSelectedPreset);
        setBacktestError(null);
        setStatusMessage(doneMsg);
      } else if (onBacktestPatchRef.current) {
        onBacktestPatchRef.current(ticket, backtestPatch);
      } else {
        cacheSnapshotRef.current = {
          ...cacheSnapshotRef.current,
          ...backtestPatch,
        };
        onCacheUpdateRef.current?.(cacheSnapshotRef.current);
      }
    } catch (err) {
      if (seq !== compareBacktestSeqRef.current) return;
      const errZh = formatUserErrorZh(err, { proxyMode: proxyModeRef.current, symbol: sym });
      const nextBacktestError: BacktestErrorCache = {
        message: errZh,
        symbol: sym,
        interval: reqInterval,
        limit: reqLimit,
        allowNetworkAction: true,
      };
      if (mountedRef.current) {
        setBacktestError(nextBacktestError);
        showNetworkError(`回测拉取失败（${sym} ${reqInterval}）：${errZh}`);
      } else if (onBacktestPatchRef.current) {
        onBacktestPatchRef.current(ticket, {
          btSymbol: sym,
          btInterval: reqInterval,
          btLimit: reqLimit,
          backtestError: nextBacktestError,
          backtestStatusMessage: null,
        });
      } else {
        cacheSnapshotRef.current = {
          ...cacheSnapshotRef.current,
          btSymbol: sym,
          btInterval: reqInterval,
          btLimit: reqLimit,
          backtestError: nextBacktestError,
          backtestStatusMessage: null,
        };
        onCacheUpdateRef.current?.(cacheSnapshotRef.current);
      }
    } finally {
      comparePendingRef.current = false;
      if (mountedRef.current && seq === compareBacktestSeqRef.current) {
        setComparing(false);
      }
    }
  };

  const handleExportTradeReview = async (
    kind: TradeReviewExportKind,
    format: TradeReviewExportFormat,
    backtestTrades?: BacktestReport['trades'],
  ) => {
    if (!bridge.exportTradeReview || exportingReview) return;
    clearBannerError();
    setExportingReview(true);
    try {
      const res = await bridge.exportTradeReview(kind, format, backtestTrades);
      if (!mountedRef.current) return;
      const downloaded = triggerTextDownload(res.filename, res.content, res.mime_type);
      setStatusMessage(
        downloaded
          ? `已导出 ${res.record_count} 条脱敏复盘记录 (${res.filename})`
          : `已生成 ${res.record_count} 条脱敏复盘记录，当前运行环境不支持直接触发文件下载`,
      );
    } catch (err) {
      if (!mountedRef.current) return;
      showLocalError(`导出复盘记录失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`);
    } finally {
      if (mountedRef.current) {
        setExportingReview(false);
      }
    }
  };

  const handleRiskInputChange = (field: RiskNumericField, raw: string) => {
    dirtyDraftRef.current = true;
    setRiskDrafts((prev) => ({ ...prev, [field]: raw }));
    if (!draftConfig) return;
    const parsed = parseBoundedNumber(raw, RISK_FIELD_SPECS[field]);
    if (parsed.ok) {
      setDraftConfig({
        ...draftConfig,
        risk: { ...draftConfig.risk, [field]: parsed.value },
      });
    }
  };

  const handleRiskInputBlur = (field: RiskNumericField, relatedTarget: EventTarget | null) => {
    if (
      !draftConfig ||
      isBlurTargetingAction(relatedTarget, pendingActionRef.current, 'save') ||
      isBlurTargetingAction(relatedTarget, pendingActionRef.current, 'backtest')
    ) {
      return;
    }
    const spec = RISK_FIELD_SPECS[field];
    const currentValid = draftConfig.risk[field];
    const parsed = parseBoundedNumber(riskDrafts[field], spec);
    if (parsed.ok) {
      setRiskDrafts((prev) => ({ ...prev, [field]: String(parsed.value) }));
      if (parsed.value !== currentValid) {
        setDraftConfig({
          ...draftConfig,
          risk: { ...draftConfig.risk, [field]: parsed.value },
        });
      }
      return;
    }
    if (parsed.reason === 'range' && parsed.clampedValue !== undefined && parsed.isPositive) {
      const clamped = parsed.clampedValue;
      setDraftConfig({
        ...draftConfig,
        risk: { ...draftConfig.risk, [field]: clamped },
      });
      setRiskDrafts((prev) => ({ ...prev, [field]: String(clamped) }));
      showLocalError(
        `${spec.label}超出允许范围 (${spec.min}–${spec.max}${spec.unit})，已自动同步为边界值 ${clamped}${spec.unit}`,
      );
      return;
    }
    setRiskDrafts((prev) => ({ ...prev, [field]: String(currentValid) }));
    showLocalError(
      `${spec.label}输入无效（需为 ${spec.min}–${spec.max}${spec.unit} 之间的有限正数），已恢复为 ${currentValid}${spec.unit}`,
    );
  };

  const handleResetCapitalBlur = (relatedTarget: EventTarget | null) => {
    if (isBlurTargetingAction(relatedTarget, pendingActionRef.current, 'reset')) return;
    const fallbackCap = state?.config.risk.initial_capital_usdt ?? 1000;
    const parsed = parseBoundedNumber(resetCapitalInput, CAPITAL_BOUND_SPEC);
    if (parsed.ok) {
      setResetCapitalInput(String(parsed.value));
      return;
    }
    if (parsed.reason === 'range' && parsed.clampedValue !== undefined && parsed.isPositive) {
      setResetCapitalInput(String(parsed.clampedValue));
      showLocalError(
        `${CAPITAL_BOUND_SPEC.label}超出允许范围 (10–10,000,000 USDT)，已自动同步为 ${formatNum(parsed.clampedValue)} USDT`,
      );
      return;
    }
    setResetCapitalInput(String(fallbackCap));
    showLocalError(
      `${CAPITAL_BOUND_SPEC.label}输入无效（需为 10–10,000,000 USDT），已恢复为 ${formatNum(fallbackCap)} USDT`,
    );
  };

  const handleSymbolsBlur = (relatedTarget: EventTarget | null) => {
    if (!draftConfig || isBlurTargetingAction(relatedTarget, pendingActionRef.current, 'save')) {
      return;
    }
    const parsed = parseSymbolsDraft(symbolsDraft);
    if (parsed.symbols.length === 0) {
      setSymbolsDraft(draftConfig.symbols.join(','));
      showLocalError('托管标的不能为空（至少保留 1 个有效合约，如 BTCUSDT），已恢复原列表');
      return;
    }
    const warnings: string[] = [];
    if (parsed.invalidTokens.length > 0) {
      warnings.push(`已忽略无效标的 (${parsed.invalidTokens.join(', ')})`);
    }
    if (parsed.exceededMax) {
      warnings.push(`托管标的最多支持 ${MAX_MANAGED_SYMBOLS} 个，已保留前 ${MAX_MANAGED_SYMBOLS} 个`);
    }
    setDraftConfig({ ...draftConfig, symbols: parsed.symbols });
    setSymbolsDraft(parsed.symbols.join(','));
    if (warnings.length > 0) {
      showLocalError(warnings.join('；'));
    }
  };

  const handleSaveAndToggle = async (autoEnabled: boolean) => {
    pendingActionRef.current = null;
    if (!draftConfig || strategyMutationPendingRef.current) return;
    clearBannerError();
    setStatusMessage(null);
    setConfirmAction(null);
    if (
      autoEnabled &&
      draftConfig.mode === 'BinanceTestnet' &&
      !(secretStatus?.has_binance_testnet_api_key && secretStatus?.has_binance_testnet_api_secret)
    ) {
      setShowApiConfig(true);
      showLocalError('开启 Testnet 自动托管前，请先配置并保存 Binance Testnet API Key 与 Secret');
      return;
    }
    const nextRisk = resolveValidatedRiskDraft('保存');
    if (!nextRisk) return;
    const parsedSyms = parseSymbolsDraft(symbolsDraft);
    if (parsedSyms.symbols.length === 0) {
      showLocalError('托管标的不能为空：请输入至少 1 个有效合约（如 BTCUSDT,ETHUSDT）');
      return;
    }
    if (parsedSyms.invalidTokens.length > 0) {
      showLocalError(
        `托管标的包含无效格式 (${parsedSyms.invalidTokens.join(', ')})：仅允许字母数字组合（如 BTCUSDT）`,
      );
      return;
    }
    if (parsedSyms.exceededMax) {
      showLocalError(`托管标的最多支持 ${MAX_MANAGED_SYMBOLS} 个（请删减多余标的后再保存）`);
      return;
    }
    const trimmedEndpoint = draftConfig.ai_filter.endpoint_url.trim();
    if (draftConfig.ai_filter.enabled || trimmedEndpoint.length > 0) {
      const endpointRes = validateAiEndpointUrl(draftConfig.ai_filter.endpoint_url);
      if (!endpointRes.ok) {
        showLocalError(endpointRes.error);
        return;
      }
    }
    const trimmedModel = draftConfig.ai_filter.model.trim();
    if (draftConfig.ai_filter.enabled && !trimmedModel) {
      showLocalError('启用 AI 行情过滤时，AI 模型名称不能为空');
      return;
    }
    if (trimmedModel.length > 128 || /[\u0000-\u001f\u007f]/.test(draftConfig.ai_filter.model)) {
      showLocalError('AI 模型名称长度不得超过 128 个字符且不可包含控制字符');
      return;
    }
    const rawCatalystNote = draftConfig.event_catalyst.catalyst_note;
    if (/[\u0000-\u001f\u007f]/.test(rawCatalystNote)) {
      setErrorMessage('事件催化备注不得包含换行或控制字符');
      return;
    }
    const trimmedCatalystNote = rawCatalystNote.trim();
    if (trimmedCatalystNote.length > 400) {
      setErrorMessage('事件催化备注长度不得超过 400 个字符');
      return;
    }
    const pendingAiKey = aiKeyInput.trim();
    const aiSecretEntries = pendingAiKey
      ? [
          {
            key: 'ai_filter_api_key' as const,
            label: 'AI 密钥',
            raw: aiKeyInput,
            clear: () => setAiKeyInput(''),
          },
        ]
      : [];
    const secretValidationErr = validateSecretEntries(aiSecretEntries);
    if (secretValidationErr) {
      showLocalError(secretValidationErr);
      return;
    }
    strategyMutationPendingRef.current = true;
    setMutatingStrategy(true);
    const seq = ++strategyReqSeq.current;
    const mutTicket = onStrategyMutationStartRef.current
      ? onStrategyMutationStartRef.current()
      : seq;
    strategyMutationCountRef.current += 1;
    let aiKeySaved = false;
    try {
      if (aiSecretEntries.length > 0) {
        await persistSecretsAndRefreshStatus(aiSecretEntries);
        aiKeySaved = true;
      }
      const next = await bridge.saveStrategyConfig({
        ...draftConfig,
        event_catalyst: {
          ...draftConfig.event_catalyst,
          catalyst_note: trimmedCatalystNote,
        },
        symbols: parsedSyms.symbols,
        risk: nextRisk,
        auto_enabled: autoEnabled,
      });
      if (seq !== strategyReqSeq.current) return;
      const savedMsg = autoEnabled
        ? `自动托管已启动（${next.config.mode === 'Paper' ? '本地模拟盘' : '币安合约测试网'}）${aiKeySaved ? ' · AI 密钥已同步保存' : ''}`
        : `已保存风控与策略配置（托管暂停中）${aiKeySaved ? ' · AI 密钥已同步保存' : ''}`;
      if (!mountedRef.current) {
        onStrategyMutationPatchRef.current?.(mutTicket, {
          state: next,
          stateUpdatedAtMs: Date.now(),
          mutationError: null,
          mutationStatusMessage: savedMsg,
        });
        return;
      }
      stateUpdatedAtMsRef.current = Date.now();
      setState(next);
      syncConfigDrafts(next.config);
      setStatusMessage(savedMsg);
    } catch (err) {
      if (seq !== strategyReqSeq.current) return;
      const errZh = formatUserErrorZh(err, { proxyMode: proxyModeRef.current });
      const msg = aiKeySaved ? `AI 密钥已加密保存，但策略配置保存失败：${errZh}` : errZh;
      if (!mountedRef.current) {
        onStrategyMutationPatchRef.current?.(mutTicket, {
          mutationError: { message: msg, allowNetworkAction: false },
        });
        return;
      }
      showLocalError(msg);
    } finally {
      strategyMutationPendingRef.current = false;
      strategyMutationCountRef.current = Math.max(0, strategyMutationCountRef.current - 1);
      if (mountedRef.current) {
        setMutatingStrategy(false);
      }
    }
  };

  const handleKillSwitch = async () => {
    pendingActionRef.current = null;
    if (strategyMutationPendingRef.current) return;
    setConfirmAction(null);
    strategyMutationPendingRef.current = true;
    setMutatingStrategy(true);
    clearBannerError();
    const seq = ++strategyReqSeq.current;
    const mutTicket = onStrategyMutationStartRef.current
      ? onStrategyMutationStartRef.current()
      : seq;
    strategyMutationCountRef.current += 1;
    try {
      const next = await bridge.triggerStrategyKillSwitch();
      if (seq !== strategyReqSeq.current) return;
      const killMsg = '已触发紧急一键全平，所有模拟/Testnet 仓位已清仓并停止托管';
      if (!mountedRef.current) {
        onStrategyMutationPatchRef.current?.(mutTicket, {
          state: next,
          stateUpdatedAtMs: Date.now(),
          mutationError: null,
          mutationStatusMessage: killMsg,
        });
        return;
      }
      stateUpdatedAtMsRef.current = Date.now();
      setState(next);
      syncConfigDrafts(next.config);
      setStatusMessage(killMsg);
    } catch (err) {
      if (seq !== strategyReqSeq.current) return;
      const msg = formatUserErrorZh(err, { proxyMode: proxyModeRef.current });
      if (!mountedRef.current) {
        onStrategyMutationPatchRef.current?.(mutTicket, {
          mutationError: { message: msg, allowNetworkAction: true, retryKind: 'kill' },
        });
        return;
      }
      setMutationError({ message: msg, allowNetworkAction: true, retryKind: 'kill' });
      showNetworkError(msg);
      try {
        const refreshed = await bridge.getStrategyState();
        if (mountedRef.current && seq === strategyReqSeq.current) {
          setState(refreshed);
          syncConfigDrafts(refreshed.config);
        }
      } catch (refreshErr) {
        // Original kill-switch error is already shown; log secondary refresh failure for diagnostics.
        console.warn('[AutoStrategyView] refresh strategy state after kill-switch failed:', refreshErr);
      }
    } finally {
      strategyMutationPendingRef.current = false;
      strategyMutationCountRef.current = Math.max(0, strategyMutationCountRef.current - 1);
      if (mountedRef.current) {
        setMutatingStrategy(false);
      }
    }
  };

  const validateResetCapitalDraft = (): number | null => {
    const fallbackCap = state?.config.risk.initial_capital_usdt ?? 1000;
    const parsed = parseBoundedNumber(resetCapitalInput, CAPITAL_BOUND_SPEC);
    if (!parsed.ok) {
      setResetCapitalInput(String(fallbackCap));
      showLocalError(
        `${CAPITAL_BOUND_SPEC.label}校验失败：请输入 10–10,000,000 USDT 之间的有效金额，已拦截重置并恢复为 ${formatNum(fallbackCap)} USDT`,
      );
      return null;
    }
    return parsed.value;
  };

  const handleRequestResetPaper = () => {
    pendingActionRef.current = null;
    if (strategyMutationPendingRef.current) return;
    clearBannerError();
    setStatusMessage(null);
    const val = validateResetCapitalDraft();
    if (val === null) {
      setConfirmAction(null);
      return;
    }
    setConfirmAction('reset');
  };

  const handleResetPaper = async () => {
    pendingActionRef.current = null;
    if (strategyMutationPendingRef.current) return;
    setConfirmAction(null);
    clearBannerError();
    setStatusMessage(null);
    const parsedValue = validateResetCapitalDraft();
    if (parsedValue === null) return;
    strategyMutationPendingRef.current = true;
    setMutatingStrategy(true);
    const seq = ++strategyReqSeq.current;
    const mutTicket = onStrategyMutationStartRef.current
      ? onStrategyMutationStartRef.current()
      : seq;
    strategyMutationCountRef.current += 1;
    try {
      const next = await bridge.resetPaperPortfolio(parsedValue);
      if (seq !== strategyReqSeq.current) return;
      const resetMsg =
        next.config.mode === 'BinanceTestnet'
          ? `Testnet 风控基准资金已重置为 ${formatNum(next.config.risk.initial_capital_usdt)} USDT，熔断锁已解除`
          : `模拟盘资金已重置为 ${formatNum(next.config.risk.initial_capital_usdt)} USDT，熔断锁已解除`;
      if (!mountedRef.current) {
        onStrategyMutationPatchRef.current?.(mutTicket, {
          state: next,
          stateUpdatedAtMs: Date.now(),
          mutationError: null,
          mutationStatusMessage: resetMsg,
        });
        return;
      }
      dirtyResetCapitalRef.current = false;
      stateUpdatedAtMsRef.current = Date.now();
      setState(next);
      syncConfigDrafts(next.config);
      setResetCapitalInput(String(next.config.risk.initial_capital_usdt));
      setStatusMessage(resetMsg);
    } catch (err) {
      if (seq !== strategyReqSeq.current) return;
      const msg = formatUserErrorZh(err, { proxyMode: proxyModeRef.current });
      if (!mountedRef.current) {
        onStrategyMutationPatchRef.current?.(mutTicket, {
          mutationError: { message: msg, allowNetworkAction: false },
        });
        return;
      }
      showLocalError(msg);
    } finally {
      strategyMutationPendingRef.current = false;
      strategyMutationCountRef.current = Math.max(0, strategyMutationCountRef.current - 1);
      if (mountedRef.current) {
        setMutatingStrategy(false);
      }
    }
  };

  type SecretSaveEntry = {
    key: 'binance_testnet_api_key' | 'binance_testnet_api_secret' | 'ai_filter_api_key';
    label: string;
    raw: string;
    clear: () => void;
  };

  const validateSecretEntries = (entries: SecretSaveEntry[]): string | null => {
    for (const entry of entries) {
      if (!entry.raw.trim()) continue;
      const err = validateSecretInput(entry.raw, { label: entry.label, maxLength: 512 });
      if (err) return err;
    }
    return null;
  };

  const persistSecretsAndRefreshStatus = async (entries: SecretSaveEntry[]) => {
    const secSeq = ++secretStatusSeqRef.current;
    const toSave = entries
      .map((entry) => ({ entry, trimmed: entry.raw.trim() }))
      .filter((item) => item.trimmed.length > 0);
    await saveSecretsAtomically(
      bridge,
      toSave.map((item) => ({ key: item.entry.key, value: item.trimmed })),
    );
    if (mountedRef.current) {
      for (const item of toSave) {
        item.entry.clear();
      }
    }
    try {
      const refreshed = await bridge.getSecretStatus();
      if (secSeq !== secretStatusSeqRef.current) return;
      onSecretStatusChangeRef.current?.(refreshed);
      if (!mountedRef.current) return;
      secretStatusUpdatedAtMsRef.current = Date.now();
      setSecretStatus(refreshed);
    } catch (refreshErr) {
      console.warn('[AutoStrategyView] refresh secret status after save failed:', refreshErr);
    }
  };

  const runSecretSaveEntries = async (
    entries: SecretSaveEntry[],
    emptyPrompt: string,
    successMsg: string,
  ) => {
    if (strategyMutationPendingRef.current) return;
    clearBannerError();
    setStatusMessage(null);
    const nonEmpty = entries.filter((e) => e.raw.trim().length > 0);
    if (nonEmpty.length === 0) {
      setStatusMessage(emptyPrompt);
      return;
    }
    const validationErr = validateSecretEntries(nonEmpty);
    if (validationErr) {
      showLocalError(validationErr);
      return;
    }
    strategyMutationPendingRef.current = true;
    setMutatingStrategy(true);
    try {
      await persistSecretsAndRefreshStatus(nonEmpty);
      if (!mountedRef.current) return;
      setStatusMessage(successMsg);
    } catch (err) {
      if (!mountedRef.current) return;
      showLocalError(formatUserErrorZh(err, { proxyMode: proxyModeRef.current }));
    } finally {
      strategyMutationPendingRef.current = false;
      if (mountedRef.current) {
        setMutatingStrategy(false);
      }
    }
  };

  const handleSaveApiSecrets = () =>
    runSecretSaveEntries(
      [
        {
          key: 'binance_testnet_api_key',
          label: 'Testnet API Key',
          raw: tnKeyInput,
          clear: () => setTnKeyInput(''),
        },
        {
          key: 'binance_testnet_api_secret',
          label: 'Testnet API Secret',
          raw: tnSecInput,
          clear: () => setTnSecInput(''),
        },
        {
          key: 'ai_filter_api_key',
          label: 'AI 密钥',
          raw: aiKeyInput,
          clear: () => setAiKeyInput(''),
        },
      ],
      '请先输入至少一项 Testnet 或 AI 密钥后再保存',
      '密钥已加密保存至本地密钥库',
    );

  const handleSaveAiSecret = () =>
    runSecretSaveEntries(
      [
        {
          key: 'ai_filter_api_key',
          label: 'AI 密钥',
          raw: aiKeyInput,
          clear: () => setAiKeyInput(''),
        },
      ],
      '请先输入 AI 密钥后再保存',
      'AI 密钥已加密保存至本地密钥库',
    );

  const handleTestTestnet = async () => {
    if (testnetTestPendingRef.current) return;
    testnetTestPendingRef.current = true;
    const seq = ++testnetTestSeqRef.current;
    setTestingTestnet(true);
    clearBannerError();
    try {
      const res = await bridge.testTestnetConnection();
      if (!mountedRef.current || seq !== testnetTestSeqRef.current) return;
      setTnTestResult(formatUserErrorZh(res.message, { proxyMode: proxyModeRef.current }));
    } catch (err) {
      if (!mountedRef.current || seq !== testnetTestSeqRef.current) return;
      setTnTestResult(`测试失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`);
    } finally {
      testnetTestPendingRef.current = false;
      if (mountedRef.current && seq === testnetTestSeqRef.current) {
        setTestingTestnet(false);
      }
    }
  };

  const portfolio = state?.portfolio;
  const isKilled = portfolio?.kill_switch_triggered ?? false;
  const isRunning = state?.config.auto_enabled && !isKilled;

  return (
    <main className="as-container">
      {/* Top Sub-Tab Switcher: Quant/Event-Driven vs On-Chain Meme Radar */}
      <div
        role="tablist"
        aria-label="策略模块切换"
        onKeyDown={handleTablistKeyDown}
        style={{ display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center' }}
      >
        <button
          type="button"
          role="tab"
          aria-selected={strategyTab === 'quant'}
          tabIndex={strategyTab === 'quant' ? 0 : -1}
          onClick={() => setStrategyTab('quant')}
          style={{
            padding: '7px 14px',
            borderRadius: 6,
            fontSize: 13,
            fontWeight: strategyTab === 'quant' ? 700 : 500,
            cursor: 'pointer',
            background: strategyTab === 'quant' ? 'rgba(252, 213, 53, 0.16)' : 'var(--color-CardBg)',
            color: strategyTab === 'quant' ? 'var(--color-PrimaryYellow)' : 'var(--color-PrimaryText)',
            border: `1px solid ${strategyTab === 'quant' ? 'var(--color-PrimaryYellow)' : 'var(--color-Line)'}`,
          }}
        >
          合约量化 & 事件驱动
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={strategyTab === 'meme'}
          tabIndex={strategyTab === 'meme' ? 0 : -1}
          onClick={() => setStrategyTab('meme')}
          style={{
            padding: '7px 14px',
            borderRadius: 6,
            fontSize: 13,
            fontWeight: strategyTab === 'meme' ? 700 : 500,
            cursor: 'pointer',
            background: strategyTab === 'meme' ? 'rgba(252, 213, 53, 0.16)' : 'var(--color-CardBg)',
            color: strategyTab === 'meme' ? 'var(--color-PrimaryYellow)' : 'var(--color-PrimaryText)',
            border: `1px solid ${strategyTab === 'meme' ? 'var(--color-PrimaryYellow)' : 'var(--color-Line)'}`,
          }}
        >
          链上 P 小将 · 枯坐抓金狗
        </button>
      </div>

      {strategyTab === 'meme' ? (
        <ErrorBoundary
          scope="page"
          pageLabel="链上金狗雷达"
          resetKey={`${strategyTab}:${memeResetSeq}`}
          cacheKeys={[]}
          onReset={() => setMemeResetSeq((n) => n + 1)}
          onBackHome={() => setStrategyTab('quant')}
          backLabel="返回合约量化"
        >
          <Suspense
            fallback={
              <div style={{ padding: 24, color: 'var(--color-SecondaryText)', fontSize: 12 }}>
                正在加载链上金狗雷达...
              </div>
            }
          >
            <LazyMemeRadarTab
              bridge={bridge}
              proxyMode={proxyMode}
              cacheEpoch={cacheEpoch}
              initialCache={memeCache}
              onCacheUpdate={setMemeCache}
              onScanStart={onMemeScanStart}
              onScanPatch={onMemeScanPatch}
              scanSyncSeq={localMemeScanSyncSeq}
              onOpenNetworkSettings={onOpenNetworkSettings}
            />
          </Suspense>
        </ErrorBoundary>
      ) : (
        <>
          {/* Top Safety Banner & Kill Switch */}
      <div
        style={{
          background: 'var(--color-CardBg)',
          border: '1px solid var(--color-Line)',
          borderRadius: 16,
          padding: '14px 16px',
          display: 'flex',
          flexWrap: 'wrap',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: 12,
        }}
      >
        <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
            <h1 style={{ fontSize: 16, fontWeight: 700, margin: 0 }}>
              AI 量化回测 · 模拟盘 · 币安测试网 (Testnet) 自动托管
            </h1>
            <span
              className="micro-badge"
              title={isKilled ? '紧急全平熔断 (Kill Switch) 已激活' : undefined}
              style={{
                background: isKilled
                  ? 'rgba(246, 70, 93, 0.16)'
                  : isRunning
                    ? 'rgba(14, 203, 129, 0.16)'
                    : 'var(--color-Input)',
                color: isKilled
                  ? 'var(--color-Sell)'
                  : isRunning
                    ? 'var(--color-Buy)'
                    : 'var(--color-PrimaryText)',
                fontWeight: 700,
              }}
            >
              {isKilled
                ? '已触发紧急熔断'
                : isRunning
                  ? state?.config.mode === 'Paper'
                    ? '模拟盘运行中'
                    : '测试网 (Testnet) 运行中'
                  : '托管待启动'}
            </span>
          </div>
          <div style={{ fontSize: 12, color: 'var(--color-SecondaryText)' }}>
            硬安全隔离：仅支持本地模拟盘与 <code className="num">testnet.binancefuture.com</code> 测试网，禁止触碰真实实盘资金；所有开仓强制附带硬止损并受本地硬风控引擎约束。
          </div>
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
          {confirmAction === 'kill' ? (
            <>
              <button
                type="button"
                disabled={mutatingStrategy}
                onClick={() => void handleKillSwitch()}
                style={{
                  background: mutatingStrategy ? 'var(--color-Input)' : '#F6465D',
                  color: mutatingStrategy ? 'var(--color-TertiaryText)' : '#0B0E11',
                  border: '1px solid transparent',
                  borderRadius: 8,
                  padding: '10px 14px',
                  fontWeight: 700,
                  fontSize: 13,
                  cursor: mutatingStrategy ? 'not-allowed' : 'pointer',
                }}
              >
                确认一键全平
              </button>
              <button
                type="button"
                className="bn-btn-gray"
                disabled={mutatingStrategy}
                onClick={() => setConfirmAction(null)}
                style={{ padding: '10px 12px', fontSize: 13 }}
              >
                取消
              </button>
            </>
          ) : (
            <button
              type="button"
              disabled={mutatingStrategy}
              onClick={() => setConfirmAction('kill')}
              style={{
                background: mutatingStrategy ? 'var(--color-Input)' : '#F6465D',
                color: mutatingStrategy ? 'var(--color-TertiaryText)' : '#0B0E11',
                border: mutatingStrategy ? '1px solid var(--color-Line)' : '1px solid transparent',
                borderRadius: 8,
                padding: '10px 16px',
                fontWeight: 700,
                fontSize: 13,
                cursor: mutatingStrategy ? 'not-allowed' : 'pointer',
              }}
            >
              紧急一键全平
            </button>
          )}
          <HelpTip
            label="紧急全平熔断 (Kill Switch)"
            text="立即平掉当前模拟盘或测试网的全部持仓并停止自动托管，防止行情极端插针或策略失控扩大亏损；触发后需在下方重置模拟盘或 Testnet 风控基准以解除熔断才可恢复。"
          />
        </div>
      </div>

      {/* Beginner 1-2-3 Quickstart & Zero-Real-Money Simulation Guarantee */}
      <div
        style={{
          background: 'rgba(14, 203, 129, 0.08)',
          border: '1px solid rgba(14, 203, 129, 0.28)',
          borderRadius: 16,
          padding: '10px 14px',
          display: 'flex',
          flexWrap: 'wrap',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: 10,
          fontSize: 12,
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
          <span
            className="micro-badge"
            style={{
              background: 'rgba(14, 203, 129, 0.18)',
              color: 'var(--color-Buy)',
              fontWeight: 700,
            }}
          >
            默认 1,000 U 本地虚拟盘 · 免 API · 零真金风险
          </span>
          <span style={{ color: 'var(--color-SecondaryText)' }}>
            新手 3 步试用：① 点「对比 6 套策略」跑实盘回测 → ② 下方确认策略与硬风控参数 → ③ 点「开启自动托管」纯虚拟资金运行
          </span>
        </div>
      </div>

      {(statusMessage || errorMessage) && (
        <div
          role={errorMessage ? 'alert' : 'status'}
          aria-live={errorMessage ? undefined : 'polite'}
          style={{
            padding: '8px 12px',
            borderRadius: 6,
            fontSize: 12,
            background: errorMessage ? 'var(--color-DepthSellBg)' : 'var(--color-DepthBuyBg)',
            color: errorMessage ? 'var(--color-Sell)' : 'var(--color-Buy)',
            border: `1px solid ${errorMessage ? 'var(--color-Sell)' : 'var(--color-Buy)'}`,
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 10,
            flexWrap: 'wrap',
            overflowWrap: 'anywhere',
          }}
        >
          <span>{errorMessage ?? statusMessage}</span>
          {errorMessage &&
            ((errorAllowsNetworkAction && onOpenNetworkSettings) ||
              stateLoadError ||
              backtestError ||
              mutationError?.retryKind === 'kill') && (
              <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap' }}>
                {stateLoadError && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    onClick={() => void loadStrategyState()}
                  >
                    重试加载
                  </button>
                )}
                {backtestError && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={comparing}
                    onClick={() =>
                      void handleCompareBacktest({
                        symbol: backtestError.symbol,
                        interval: backtestError.interval,
                        limit: backtestError.limit,
                      })
                    }
                  >
                    重试回测
                  </button>
                )}
                {mutationError?.retryKind === 'kill' && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={mutatingStrategy}
                    onClick={() => void handleKillSwitch()}
                  >
                    重试一键全平
                  </button>
                )}
                {errorAllowsNetworkAction && onOpenNetworkSettings && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    onClick={onOpenNetworkSettings}
                  >
                    打开免梯网络
                  </button>
                )}
              </div>
            )}
        </div>
      )}

      {/* 4-Strategy Live Backtest Comparison */}
      <section
          style={{
            background: 'var(--color-CardBg)',
            border: '1px solid var(--color-Line)',
            borderRadius: 16,
            padding: 16,
            display: 'flex',
            flexDirection: 'column',
            gap: 12,
          }}
        >
          <div style={{ display: 'flex', flexWrap: 'wrap', justifyContent: 'space-between', alignItems: 'center', gap: 10 }}>
            <div>
              <h2 style={{ fontSize: 15, fontWeight: 700, margin: 0 }}>1. 六套策略历史回测横向对比（实盘 K 线 · 含双边手续费与滑点）</h2>
            <div style={{ fontSize: 12, color: 'var(--color-TertiaryText)', marginTop: 2 }}>
              真实扣除双边 0.05% 吃单费、0.03% 滑点与每 8 小时 0.01% 默认资金费率成本，优先模拟强平/止损与 2R 减半保本，直观对比高收益滚仓实验与低回撤稳健方案的真实胜率与爆仓率（单币历史回测不含动态选币雷达、实时筹码微结构与跨所/AI 过滤）。
            </div>
            {(lastBacktestRisk ?? draftConfig?.risk ?? state?.config.risk) && (() => {
              const refRisk = lastBacktestRisk ?? draftConfig?.risk ?? state!.config.risk;
              const prefix = lastBacktestRisk ? '本次回测生效风控' : '当前回测风控基准';
              return (
                <div className="num" style={{ fontSize: 11, color: 'var(--color-SecondaryText)', marginTop: 4 }}>
                  {prefix}：本金 {formatNum(refRisk.initial_capital_usdt)} USDT · 杠杆 {refRisk.max_leverage}x · 单笔风险 {refRisk.risk_per_trade_pct}% · 日内熔断 -{refRisk.daily_max_drawdown_pct}%
                </div>
              );
            })()}
          </div>

          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center' }}>
            <input
              aria-label="回测合约标的"
              aria-keyshortcuts="Enter"
              title="输入合约后按 Enter 直接拉取实盘 K 线并对比 6 套策略"
              list="as-bt-symbol-options"
              type="text"
              maxLength={FUTURES_SYMBOL_INPUT_MAX_LEN}
              placeholder="如 BTCUSDT / SOLUSDT"
              value={btSymbol}
              onChange={(e) => setBtSymbol(e.target.value.slice(0, FUTURES_SYMBOL_INPUT_MAX_LEN).toUpperCase())}
              onKeyDown={(e) => {
                if (isImeComposing(e) || hasModifierKey(e)) return;
                if (e.key === 'Enter') {
                  e.preventDefault();
                  void handleCompareBacktest();
                }
              }}
              style={{
                width: 132,
                background: 'var(--color-Input)',
                color: 'var(--color-PrimaryText)',
                border: '1px solid var(--color-Line)',
                borderRadius: 4,
                padding: '6px 10px',
                fontSize: 12,
              }}
            />
            <datalist id="as-bt-symbol-options">
              {QUICK_SYMBOLS.map((s) => (
                <option key={s} value={s} />
              ))}
            </datalist>
            <select
              aria-label="回测K线周期"
              className="num"
              value={btInterval}
              onChange={(e) => setBtInterval(e.target.value)}
              style={{
                background: 'var(--color-Input)',
                color: 'var(--color-PrimaryText)',
                border: '1px solid var(--color-Line)',
                borderRadius: 4,
                padding: '6px 10px',
                fontSize: 12,
              }}
            >
              {BACKTEST_INTERVAL_OPTIONS.map((intv) => (
                <option key={intv} value={intv}>
                  {intv}
                </option>
              ))}
            </select>
            <select
              aria-label="回测样本K线数"
              className="num"
              value={btLimit}
              onChange={(e) => setBtLimit(Number(e.target.value))}
              style={{
                background: 'var(--color-Input)',
                color: 'var(--color-PrimaryText)',
                border: '1px solid var(--color-Line)',
                borderRadius: 4,
                padding: '6px 10px',
                fontSize: 12,
              }}
            >
              {BACKTEST_LIMIT_OPTIONS.map((lim) => (
                <option key={lim} value={lim}>
                  {lim === 500 ? '500 根 (默认)' : lim === 1000 ? '1000 根 (推荐)' : `${lim} 根`}
                </option>
              ))}
            </select>
            <select
              aria-label="滑点与手续费压力倍数"
              className="num"
              value={btCostMult}
              onChange={(e) => setBtCostMult(Number(e.target.value))}
              style={{
                background: 'var(--color-Input)',
                color: 'var(--color-PrimaryText)',
                border: '1px solid var(--color-Line)',
                borderRadius: 4,
                padding: '6px 10px',
                fontSize: 12,
              }}
            >
              {BACKTEST_COST_MULT_OPTIONS.map((mult) => (
                <option key={mult} value={mult}>
                  {mult === 1 ? '1x 成本 (标准)' : `${mult}x 成本压力`}
                </option>
              ))}
            </select>
            <button
              type="button"
              data-strategy-action="backtest"
              className="bn-btn-yellow"
              disabled={comparing}
              onPointerDown={() => markPendingAction('backtest')}
              onMouseDown={() => markPendingAction('backtest')}
              onClick={() => void handleCompareBacktest()}
              style={{ padding: '7px 14px', fontSize: 12, fontWeight: 700 }}
            >
              {comparing ? '回测计算中...' : '拉取币安实盘 K 线并对比 6 套策略'}
            </button>
          </div>
        </div>

        {reports.length > 0 ? (
          <>
            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center', justifyContent: 'space-between', fontSize: 11, color: 'var(--color-SecondaryText)' }}>
              {formatBacktestTimeSpan(activeReport ?? reports[0]) && (
                <span className="num" style={{ display: 'inline-flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                  <span>样本区间：{formatBacktestTimeSpan(activeReport ?? reports[0])}</span>
                  <HelpTip
                    label="指标预热说明"
                    text="前 5 套策略需先用前 52 根 K 线计算均线（EMA50）、波动率（ATR）等指标；第 6 套「裸K结构 · 流动性扫损」零均线依赖，仅需前 21 根 K 线预热结构窗口与 ATR。单币历史回测不包含实盘托管的全市场动态选币雷达、实时筹码微结构熔断、OKX 跨所费率共振及可选 AI 二次过滤。"
                  />
                </span>
              )}
              {reports.some((r) => r.total_trades < 5) && (
                <span
                  style={{
                    color: 'var(--color-PrimaryYellow)',
                    background: 'rgba(252, 213, 53, 0.1)',
                    border: '1px solid rgba(252, 213, 53, 0.3)',
                    borderRadius: 4,
                    padding: '2px 8px',
                  }}
                >
                  提示：部分策略成交不足 5 笔，盈亏比与年化夏普易受少数单笔放大，仅供参考；建议切换 1000–1500 根 K 线验证。
                </span>
              )}
            </div>
            <div className="bn-table-scroll on-card">
              <table className="num" style={{ width: '100%', borderCollapse: 'collapse', fontSize: 12 }}>
                <thead>
                  <tr style={{ color: 'var(--color-TertiaryText)', borderBottom: '1px solid var(--color-Line)' }}>
                    <th style={{ padding: '8px 6px', textAlign: 'left' }}>策略预设</th>
                    <th className="num-col" style={{ padding: '8px 6px' }}>总收益率</th>
                    <th className="num-col" style={{ padding: '8px 6px' }}>最大回撤</th>
                    <th className="num-col" style={{ padding: '8px 6px' }}>胜率</th>
                    <th className="num-col" style={{ padding: '8px 6px' }}>
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                        <span>盈亏比</span>
                        <HelpTip
                          label="盈亏比 (Profit Factor)"
                          text="所有盈利交易的总利润 ÷ 所有亏损交易的总亏损；大于 1.5 说明赚多亏少，∞ 表示回测期间无亏损单。"
                        />
                      </span>
                    </th>
                    <th className="num-col" style={{ padding: '8px 6px' }}>
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                        <span>夏普</span>
                        <HelpTip
                          label="夏普比率"
                          text="衡量每承担一份波动风险换取的超额收益；数值越高代表资金曲线越平稳。"
                        />
                      </span>
                    </th>
                    <th className="num-col" style={{ padding: '8px 6px' }}>成交笔数</th>
                    <th className="num-col" style={{ padding: '8px 6px' }}>强平次数</th>
                  </tr>
                </thead>
                <tbody>
                  {reports.map((rep) => {
                    const active = rep.preset === activeReport?.preset;
                    const smallSample = rep.total_trades > 0 && rep.total_trades < 5;
                    return (
                      <tr
                        key={rep.preset}
                        aria-current={active ? 'true' : undefined}
                        {...interactiveRowProps(`查看 ${rep.preset_label} 策略曲线与模拟成交`, () =>
                          setSelectedReportPreset(rep.preset),
                        )}
                        style={{
                          borderBottom: '1px solid var(--color-Line)',
                          background: active ? 'rgba(252, 213, 53, 0.08)' : 'transparent',
                        }}
                      >
                        <td style={{ padding: '8px 6px', fontWeight: 600 }}>
                          {rep.preset_label}{' '}
                          {rep.high_risk && (
                            <span className="micro-badge" style={{ color: 'var(--color-Sell)', marginLeft: 4 }}>
                              高爆仓风险
                            </span>
                          )}
                          {smallSample && (
                            <span className="micro-badge" style={{ color: 'var(--color-PrimaryYellow)', marginLeft: 4 }}>
                              样本少
                            </span>
                          )}
                        </td>
                        <td
                          className="num-col"
                          style={{
                            padding: '8px 6px',
                            color: getSignedDisplayTone(rep.total_return_pct, 2).color,
                            fontWeight: 700,
                          }}
                        >
                          {formatSignedPct(rep.total_return_pct, 2)}
                        </td>
                        <td className="num-col" style={{ padding: '8px 6px', color: 'var(--color-Sell)' }}>
                          {!isFiniteNumber(rep.max_drawdown_pct)
                            ? '--'
                            : isDisplayZero(rep.max_drawdown_pct, 2)
                              ? '0.00%'
                              : formatPct(-Math.abs(rep.max_drawdown_pct), 2)}
                        </td>
                        <td className="num-col" style={{ padding: '8px 6px' }}>{formatPct(rep.win_rate_pct, 1)}</td>
                        <td className="num-col" style={{ padding: '8px 6px' }}>
                          {rep.total_trades === 0
                            ? '--'
                            : rep.profit_factor >= 99
                              ? '∞ (无亏损)'
                              : formatNum(rep.profit_factor)}
                        </td>
                        <td className="num-col" style={{ padding: '8px 6px' }}>
                          {rep.total_trades === 0 ? '--' : formatNum(rep.sharpe_ratio)}
                        </td>
                        <td className="num-col" style={{ padding: '8px 6px' }}>{rep.total_trades}</td>
                        <td
                          className="num-col"
                          style={{
                            padding: '8px 6px',
                            color: rep.liquidation_count > 0 ? 'var(--color-Sell)' : 'var(--color-SecondaryText)',
                            fontWeight: rep.liquidation_count > 0 ? 700 : 400,
                          }}
                        >
                          {rep.liquidation_count}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>

            {activeReport && (
              <div className="as-backtest-split">
                <div style={{ background: 'var(--color-SecondaryBg)', borderRadius: 8, padding: 12, minWidth: 0 }}>
                  <div className="num" style={{ fontSize: 12, color: 'var(--color-SecondaryText)', marginBottom: 6 }}>
                    资金曲线预览 · {activeReport.preset_label}（{formatNum(activeReport.initial_capital_usdt)} → {formatNum(activeReport.final_equity_usdt)} USDT · {activeReport.cost_multiplier ?? 1}x 成本）
                  </div>
                  <svg
                    viewBox="0 0 320 84"
                    preserveAspectRatio="none"
                    style={{ width: '100%', height: 90, display: 'block' }}
                  >
                    <polyline
                      fill="none"
                      stroke={
                        !isFiniteNumber(activeReport.total_return_pct)
                          ? 'var(--color-SecondaryText)'
                          : isDisplayNonNegative(activeReport.total_return_pct, 2)
                            ? 'var(--color-Buy)'
                            : 'var(--color-Sell)'
                      }
                      strokeWidth="2"
                      strokeLinecap="round"
                      strokeLinejoin="round"
                      vectorEffect="non-scaling-stroke"
                      points={activeEquityPolyline}
                    />
                  </svg>
                  {activeReport.walk_forward && (
                    <div
                      data-testid="walk-forward-summary"
                      className="num"
                      style={{
                        marginTop: 8,
                        paddingTop: 8,
                        borderTop: '1px solid var(--color-Line)',
                        fontSize: 11,
                        display: 'flex',
                        flexWrap: 'wrap',
                        gap: '6px 12px',
                        alignItems: 'center',
                      }}
                    >
                      <span style={{ fontWeight: 700, color: 'var(--color-PrimaryText)' }}>
                        Walk-Forward 样本外验证 (70%/30%)
                      </span>
                      <span style={{ color: 'var(--color-SecondaryText)' }}>
                        样本内 {activeReport.walk_forward.in_sample.bar_count}根: {formatSignedPct(activeReport.walk_forward.in_sample.total_return_pct, 2)} (胜率 {formatPct(activeReport.walk_forward.in_sample.win_rate_pct, 1)})
                      </span>
                      <span style={{ color: getSignedDisplayTone(activeReport.walk_forward.out_of_sample.total_return_pct, 2).color, fontWeight: 700 }}>
                        样本外 {activeReport.walk_forward.out_of_sample.bar_count}根: {formatSignedPct(activeReport.walk_forward.out_of_sample.total_return_pct, 2)} (胜率 {formatPct(activeReport.walk_forward.out_of_sample.win_rate_pct, 1)} · 衰减 {formatSignedPct(activeReport.walk_forward.win_rate_decay_pct, 1)})
                      </span>
                      {activeReport.walk_forward.overfit_warning && (
                        <span className="micro-badge" style={{ color: 'var(--color-Sell)', background: 'rgba(246, 70, 93, 0.14)' }}>
                          过拟合预警：样本外明显衰减
                        </span>
                      )}
                    </div>
                  )}
                </div>
                <div style={{ background: 'var(--color-SecondaryBg)', borderRadius: 8, padding: 12, maxHeight: 165, overflowY: 'auto', minWidth: 0 }}>
                  <div className="num" style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 6, flexWrap: 'wrap', fontSize: 12, color: 'var(--color-SecondaryText)', marginBottom: 6 }}>
                    <span>最近回测模拟成交 ({activeReport.trades.length})</span>
                    {bridge.exportTradeReview && activeReport.trades.length > 0 && (
                      <span style={{ display: 'inline-flex', gap: 4 }}>
                        <button
                          type="button"
                          className="bn-tiny-btn"
                          disabled={exportingReview}
                          onClick={() => void handleExportTradeReview('BacktestTrades', 'Csv', activeReport.trades)}
                        >
                          导出 CSV
                        </button>
                        <button
                          type="button"
                          className="bn-tiny-btn"
                          disabled={exportingReview}
                          onClick={() => void handleExportTradeReview('BacktestTrades', 'Json', activeReport.trades)}
                        >
                          导出 JSON
                        </button>
                      </span>
                    )}
                  </div>
                  {activeReport.trades.length === 0 ? (
                    <div style={{ fontSize: 12, color: 'var(--color-TertiaryText)' }}>本周期未触发达标开仓信号</div>
                  ) : (
                    activeReport.trades.slice(-6).reverse().map((tr) => {
                      const trTone = getSignedDisplayTone(tr.pnl_usdt, 2, tr.pnl_pct, 1);
                      return (
                        <div key={tr.id} className="num" style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, padding: '3px 0', borderBottom: '1px solid var(--color-Line)' }}>
                          <span>
                            {tr.side === 'Long' ? '多' : '空'} {tr.symbol} ({formatCloseReasonZh(tr.close_reason)})
                          </span>
                          <span style={{ color: trTone.color }}>
                            {isFiniteNumber(tr.pnl_usdt) ? `${trTone.prefix}${formatNum(tr.pnl_usdt)}U` : '--'} (
                            {formatSignedPct(tr.pnl_pct, 1)})
                          </span>
                        </div>
                      );
                    })
                  )}
                </div>
              </div>
            )}
          </>
        ) : (
          <div style={{ fontSize: 12, color: 'var(--color-TertiaryText)', padding: '12px 0' }}>
            点击「拉取币安实盘 K 线并对比 6 套策略」按钮，实时拉取币安合约 K 线并对比 6 套策略的真实收益率、最大回撤与胜率。
          </div>
        )}
      </section>

      {/* Auto-Execution & Hard Risk Control Config */}
      {!draftConfig ? (
        <section
          style={{
            background: 'var(--color-CardBg)',
            border: '1px solid var(--color-Line)',
            borderRadius: 16,
            padding: 16,
            display: 'flex',
            flexWrap: 'wrap',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 10,
          }}
        >
          <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
            <h2 style={{ fontSize: 15, fontWeight: 700, margin: 0 }}>2. 自动托管与硬风控底线</h2>
            <div style={{ fontSize: 12, color: stateLoadError ? 'var(--color-Sell)' : 'var(--color-SecondaryText)' }}>
              {stateLoadError ?? '正在加载策略与风控配置...'}
            </div>
          </div>
          {stateLoadError && (
            <button
              type="button"
              className="bn-tiny-btn"
              onClick={() => void loadStrategyState()}
            >
              重试加载配置
            </button>
          )}
        </section>
      ) : (
        <section
          style={{
            background: 'var(--color-CardBg)',
            border: '1px solid var(--color-Line)',
            borderRadius: 16,
            padding: 16,
            display: 'flex',
            flexDirection: 'column',
            gap: 12,
          }}
        >
          <div style={{ display: 'flex', flexWrap: 'wrap', justifyContent: 'space-between', alignItems: 'center', gap: 10 }}>
            <h2 style={{ fontSize: 15, fontWeight: 700, margin: 0 }}>2. 自动托管与硬风控底线</h2>
            <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
              <button
                type="button"
                className="bn-tiny-btn"
                onClick={() => {
                  dirtyDraftRef.current = true;
                  const nextRisk = {
                    ...DEFAULT_RISK_CONFIG,
                    initial_capital_usdt: draftConfig.risk.initial_capital_usdt,
                  };
                  setDraftConfig({ ...draftConfig, risk: nextRisk });
                  setRiskDrafts(buildRiskDrafts(nextRisk));
                  setStatusMessage('已将风控参数复位为安全默认值（点击「仅保存配置」后生效）');
                }}
              >
                恢复默认风控
              </button>
              <button
                type="button"
                className="bn-tiny-btn"
                aria-expanded={showApiConfig}
                aria-controls="as-api-config-panel"
                onClick={() => setShowApiConfig((v) => !v)}
              >
                {showApiConfig ? '收起 Testnet & AI 密钥配置' : '配置 Testnet API 与 AI 过滤'}
              </button>
            </div>
          </div>

          <div className="as-risk-grid">
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
              <span style={{ color: 'var(--color-SecondaryText)' }}>执行模式</span>
              <select
                aria-label="执行模式"
                value={draftConfig.mode}
                onChange={(e) => {
                  dirtyDraftRef.current = true;
                  setConfirmAction(null);
                  setDraftConfig({ ...draftConfig, mode: e.target.value as ExecutionMode });
                }}
                style={{ width: '100%', minWidth: 0, background: 'var(--color-Input)', color: 'var(--color-PrimaryText)', border: '1px solid var(--color-Line)', borderRadius: 4, padding: '6px 8px' }}
              >
                <option value="Paper">本地模拟盘（零资金风险）</option>
                <option value="BinanceTestnet">币安合约测试网 (Testnet)</option>
              </select>
            </label>

            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
              <span style={{ color: 'var(--color-SecondaryText)' }}>主执行策略预设</span>
              <select
                aria-label="主执行策略预设"
                value={draftConfig.preset}
                onChange={(e) => {
                  dirtyDraftRef.current = true;
                  setDraftConfig({ ...draftConfig, preset: e.target.value as StrategyPreset });
                }}
                style={{ width: '100%', minWidth: 0, background: 'var(--color-Input)', color: 'var(--color-PrimaryText)', border: '1px solid var(--color-Line)', borderRadius: 4, padding: '6px 8px' }}
              >
                {PRESET_OPTIONS.map((opt) => (
                  <option key={opt.id} value={opt.id}>
                    {opt.name}
                  </option>
                ))}
              </select>
            </label>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
              <div style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                <label htmlFor="as-risk-per-trade-input" style={{ color: 'var(--color-SecondaryText)' }}>
                  单笔最大止损风险 (0.25%–5%)
                </label>
                <HelpTip
                  label="每笔交易最大止损比例"
                  text="占账户总权益的百分比（非价格止损幅度）。每次开仓按「风险额 ÷ 止损距离」反推仓位，保证单笔触发硬止损时亏损不超过总权益的该比例。"
                />
              </div>
              <input
                id="as-risk-per-trade-input"
                aria-label="单笔最大止损风险 (0.25%–5%)"
                type="text"
                inputMode="decimal"
                maxLength={16}
                className="num"
                value={riskDrafts.risk_per_trade_pct}
                onChange={(e) => handleRiskInputChange('risk_per_trade_pct', e.target.value)}
                onBlur={(e) => handleRiskInputBlur('risk_per_trade_pct', e.relatedTarget)}
                style={{ width: '100%', minWidth: 0, background: 'var(--color-Input)', color: 'var(--color-PrimaryText)', border: '1px solid var(--color-Line)', borderRadius: 4, padding: '6px 8px' }}
              />
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
              <div style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                <label htmlFor="as-max-leverage-input" style={{ color: 'var(--color-SecondaryText)' }}>
                  最大杠杆上限 (1x–20x)
                </label>
                <HelpTip
                  label="允许开仓最高杠杆倍数"
                  text="自动托管开仓时允许使用的最高杠杆倍数上限；即使信号或波动率极低，系统也不会超过此倍数放大名义敞口。"
                />
              </div>
              <input
                id="as-max-leverage-input"
                aria-label="最大杠杆上限 (1x–20x)"
                type="text"
                inputMode="numeric"
                maxLength={16}
                className="num"
                value={riskDrafts.max_leverage}
                onChange={(e) => handleRiskInputChange('max_leverage', e.target.value)}
                onBlur={(e) => handleRiskInputBlur('max_leverage', e.relatedTarget)}
                style={{ width: '100%', minWidth: 0, background: 'var(--color-Input)', color: 'var(--color-PrimaryText)', border: '1px solid var(--color-Line)', borderRadius: 4, padding: '6px 8px' }}
              />
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
              <div style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                <label htmlFor="as-daily-drawdown-input" style={{ color: 'var(--color-SecondaryText)' }}>
                  日内回撤熔断线 (1%–25%)
                </label>
                <HelpTip
                  label="当日回撤自动熔断阈值"
                  text="按当日（UTC 0 点起算）账户日内净值最高点计算的回撤阈值；触达后自动全平所有仓位并停止托管，需手动在下方重置风控基准解除熔断后才可重启。"
                />
              </div>
              <input
                id="as-daily-drawdown-input"
                aria-label="日内回撤熔断线 (1%–25%)"
                type="text"
                inputMode="decimal"
                maxLength={16}
                className="num"
                value={riskDrafts.daily_max_drawdown_pct}
                onChange={(e) => handleRiskInputChange('daily_max_drawdown_pct', e.target.value)}
                onBlur={(e) => handleRiskInputBlur('daily_max_drawdown_pct', e.relatedTarget)}
                style={{ width: '100%', minWidth: 0, background: 'var(--color-Input)', color: 'var(--color-PrimaryText)', border: '1px solid var(--color-Line)', borderRadius: 4, padding: '6px 8px' }}
              />
            </div>

            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
              <span style={{ color: 'var(--color-SecondaryText)' }}>托管执行周期</span>
              <select
                aria-label="托管执行周期"
                className="num"
                value={draftConfig.interval}
                onChange={(e) => {
                  dirtyDraftRef.current = true;
                  setDraftConfig({ ...draftConfig, interval: e.target.value });
                }}
                style={{ width: '100%', minWidth: 0, background: 'var(--color-Input)', color: 'var(--color-PrimaryText)', border: '1px solid var(--color-Line)', borderRadius: 4, padding: '6px 8px' }}
              >
                {STRATEGY_INTERVAL_OPTIONS.map((intv) => (
                  <option key={intv} value={intv}>
                    {intv}
                  </option>
                ))}
              </select>
            </label>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
              <div style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                <label htmlFor="as-max-positions-input" style={{ color: 'var(--color-SecondaryText)' }}>
                  最大同时持仓数 (1–5)
                </label>
                <HelpTip
                  label="允许同时持有仓位上限"
                  text="同一时刻允许同时持有的最多不同合约持仓数；达到上限后新开仓信号将被跳过，仅保留已有仓位的止盈、止损与减仓管理。"
                />
              </div>
              <input
                id="as-max-positions-input"
                aria-label="最大同时持仓数 (1–5)"
                type="text"
                inputMode="numeric"
                maxLength={16}
                className="num"
                value={riskDrafts.max_open_positions}
                onChange={(e) => handleRiskInputChange('max_open_positions', e.target.value)}
                onBlur={(e) => handleRiskInputBlur('max_open_positions', e.relatedTarget)}
                style={{ width: '100%', minWidth: 0, background: 'var(--color-Input)', color: 'var(--color-PrimaryText)', border: '1px solid var(--color-Line)', borderRadius: 4, padding: '6px 8px' }}
              />
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
              <div style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                <label htmlFor="as-max-exposure-input" style={{ color: 'var(--color-SecondaryText)' }}>
                  组合总名义敞口上限 (50%–1500%)
                </label>
                <HelpTip
                  label="组合级总名义敞口上限"
                  text="所有同时持仓的名义价值总和占账户净值的最高百分比，防止多币种共振开仓导致组合杠杆失控。"
                />
              </div>
              <input
                id="as-max-exposure-input"
                aria-label="组合总名义敞口上限 (50%–1500%)"
                type="text"
                inputMode="numeric"
                maxLength={16}
                className="num"
                value={riskDrafts.max_portfolio_exposure_pct}
                onChange={(e) => handleRiskInputChange('max_portfolio_exposure_pct', e.target.value)}
                onBlur={(e) => handleRiskInputBlur('max_portfolio_exposure_pct', e.relatedTarget)}
                style={{ width: '100%', minWidth: 0, background: 'var(--color-Input)', color: 'var(--color-PrimaryText)', border: '1px solid var(--color-Line)', borderRadius: 4, padding: '6px 8px' }}
              />
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
              <div style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                <label htmlFor="as-max-same-side-input" style={{ color: 'var(--color-SecondaryText)' }}>
                  同向最大持仓数 (1–5)
                </label>
                <HelpTip
                  label="同向相关性集中度限制"
                  text="限制同一方向（全多或全空）最多同时持有的标的数量，并在已有同向仓位时自动按比例折算仓位，防止高 Beta 山寨同涨同跌共振回撤。"
                />
              </div>
              <input
                id="as-max-same-side-input"
                aria-label="同向最大持仓数 (1–5)"
                type="text"
                inputMode="numeric"
                maxLength={16}
                className="num"
                value={riskDrafts.max_same_side_positions}
                onChange={(e) => handleRiskInputChange('max_same_side_positions', e.target.value)}
                onBlur={(e) => handleRiskInputBlur('max_same_side_positions', e.relatedTarget)}
                style={{ width: '100%', minWidth: 0, background: 'var(--color-Input)', color: 'var(--color-PrimaryText)', border: '1px solid var(--color-Line)', borderRadius: 4, padding: '6px 8px' }}
              />
            </div>

            <label className="as-risk-symbols-field" style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
              <span style={{ color: 'var(--color-SecondaryText)' }}>托管标的 (逗号分隔，最多 10 个)</span>
              <input
                type="text"
                maxLength={160}
                value={symbolsDraft}
                onChange={(e) => {
                  dirtyDraftRef.current = true;
                  const raw = e.target.value;
                  setSymbolsDraft(raw);
                  const parsed = parseSymbolsDraft(raw);
                  if (parsed.symbols.length > 0) {
                    setDraftConfig({ ...draftConfig, symbols: parsed.symbols });
                  }
                }}
                onBlur={(e) => handleSymbolsBlur(e.relatedTarget)}
                style={{ width: '100%', minWidth: 0, background: 'var(--color-Input)', color: 'var(--color-PrimaryText)', border: '1px solid var(--color-Line)', borderRadius: 4, padding: '6px 8px' }}
              />
            </label>
          </div>

          {draftConfig.preset === 'LiquiditySweepStructure' && (
            <div
              data-testid="liquidity-sweep-radar-panel"
              style={{
                display: 'flex',
                flexWrap: 'wrap',
                justifyContent: 'space-between',
                alignItems: 'center',
                gap: 8,
                padding: '10px 12px',
                borderRadius: 6,
                border: '1px solid var(--color-Line)',
                background: 'rgba(132, 142, 156, 0.05)',
                fontSize: 12,
                minWidth: 0,
              }}
            >
              <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6, cursor: 'pointer', fontWeight: 600, color: 'var(--color-PrimaryText)' }}>
                <input
                  aria-label="启用第6套策略全市场动态选币扩池"
                  type="checkbox"
                  checked={draftConfig.dynamic_radar_enabled ?? true}
                  onChange={(e) => {
                    dirtyDraftRef.current = true;
                    setDraftConfig({
                      ...draftConfig,
                      dynamic_radar_enabled: e.target.checked,
                    });
                  }}
                  style={{ accentColor: '#FCD535' }}
                />
                <span>启用全市场 300+ 动态选币扩池（最多追加 6 个名单外高活跃合约）</span>
              </label>
              <span style={{ color: 'var(--color-TertiaryText)', fontSize: 11 }}>
                {(draftConfig.dynamic_radar_enabled ?? true)
                  ? '已开启：每轮扫描除上方托管标的外，自动捕捉接近 24h 极值/极端费率合约（仍受最大同时持仓数约束）'
                  : '已关闭：严格仅交易上方托管标的名单，不再自动扩池名单外合约'}
              </span>
            </div>
          )}

          {(() => {
            const isCatalystAutoOpen =
              draftConfig.preset === 'EventDrivenAoying' ||
              draftConfig.event_catalyst.bias !== 'Neutral' ||
              draftConfig.event_catalyst.catalyst_note.trim().length > 0;
            const isCatalystExpanded = showCatalystConfig || isCatalystAutoOpen;
            return (
              <div
                style={{
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 8,
                  padding: '10px 12px',
                  borderRadius: 6,
                  border: '1px solid var(--color-Line)',
                  background: 'rgba(132, 142, 156, 0.05)',
                  fontSize: 12,
                  minWidth: 0,
                }}
              >
                <div style={{ display: 'flex', flexWrap: 'wrap', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                    <strong style={{ color: 'var(--color-PrimaryText)' }}>
                      事件催化与预期差配置（高阶可选 · 熬鹰事件驱动 / AI 共振上下文）
                    </strong>
                    {!isCatalystExpanded && (
                      <span style={{ color: 'var(--color-TertiaryText)', fontSize: 11 }}>
                        当前已收起（切换「熬鹰预期差」时自动展开，或点右侧展开）
                      </span>
                    )}
                  </div>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                    {isCatalystExpanded && (
                      <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
                        <input
                          aria-label="宏观重磅数据/议息前禁止新开仓"
                          type="checkbox"
                          checked={draftConfig.event_catalyst.pause_before_macro_event}
                          onChange={(e) => {
                            dirtyDraftRef.current = true;
                            setDraftConfig({
                              ...draftConfig,
                              event_catalyst: {
                                ...draftConfig.event_catalyst,
                                pause_before_macro_event: e.target.checked,
                              },
                            });
                          }}
                          style={{ accentColor: '#FCD535' }}
                        />
                        <span>宏观重磅数据/议息前暂停新开仓</span>
                      </label>
                    )}
                    {!isCatalystAutoOpen && (
                      <button
                        type="button"
                        className="bn-tiny-btn"
                        aria-expanded={isCatalystExpanded}
                        onClick={() => setShowCatalystConfig((v) => !v)}
                      >
                        {isCatalystExpanded ? '收起高阶配置' : '展开高阶配置'}
                      </button>
                    )}
                  </div>
                </div>
                {isCatalystExpanded && (
                  <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(min(100%, 220px), 1fr))', gap: 10 }}>
                    <label style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
                      <span style={{ color: 'var(--color-SecondaryText)' }}>当前事件预期差方向</span>
                      <select
                        aria-label="事件催化剂预期方向"
                        value={draftConfig.event_catalyst.bias}
                        onChange={(e) => {
                          dirtyDraftRef.current = true;
                          setDraftConfig({
                            ...draftConfig,
                            event_catalyst: {
                              ...draftConfig.event_catalyst,
                              bias: e.target.value as EventCatalystBias,
                            },
                          });
                        }}
                        style={{ width: '100%', minWidth: 0, background: 'var(--color-Input)', color: 'var(--color-PrimaryText)', border: '1px solid var(--color-Line)', borderRadius: 4, padding: '6px 8px' }}
                      >
                        <option value="Neutral">中性观察（纯技术突破 + 极端情绪接针）</option>
                        <option value="Bullish">看多预期发酵（未落地前提前埋伏/回调接多）</option>
                        <option value="Bearish">看空 / 利好兑现反打（防高潮追多/顺势放空）</option>
                      </select>
                    </label>
                    <label style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
                      <span style={{ color: 'var(--color-SecondaryText)' }}>核心事件逻辑笔记 (最多 400 字，自动注入 AI 二次过滤)</span>
                      <input
                        aria-label="核心事件催化剂笔记"
                        type="text"
                        maxLength={400}
                        placeholder="例如：议息前资金预期降息，回踩只多不空；落地后防卖事实"
                        value={draftConfig.event_catalyst.catalyst_note}
                        onChange={(e) => {
                          dirtyDraftRef.current = true;
                          setDraftConfig({
                            ...draftConfig,
                            event_catalyst: {
                              ...draftConfig.event_catalyst,
                              catalyst_note: e.target.value,
                            },
                          });
                        }}
                        style={{ width: '100%', minWidth: 0, background: 'var(--color-Input)', color: 'var(--color-PrimaryText)', border: '1px solid var(--color-Line)', borderRadius: 4, padding: '6px 8px' }}
                      />
                    </label>
                  </div>
                )}
              </div>
            );
          })()}

          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10, alignItems: 'center', fontSize: 12, paddingTop: 4 }}>
            <span style={{ color: 'var(--color-TertiaryText)', minWidth: 0, display: 'inline-flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
              <span>{PRESET_OPTIONS.find((o) => o.id === draftConfig.preset)?.desc}</span>
              <HelpTip
                label="量化指标与 2R 保本"
                text="R 代表单笔开仓的初始止损风险额（1R）；盈利达到 2 倍止损额（+2R）时先平掉一半仓位并把剩余仓位止损移到开仓成本价，锁定保本。ADX 衡量趋势强弱，ATR 衡量近期价格波动幅度，唐奇安通道用于判断高低点突破。"
              />
            </span>
            <div style={{ marginLeft: 'auto', display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap', maxWidth: '100%' }}>
              <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6, maxWidth: '100%' }}>
                <span style={{ color: 'var(--color-SecondaryText)', whiteSpace: 'nowrap' }}>
                  {draftConfig.mode === 'BinanceTestnet' ? 'Testnet 重置风控基准' : '模拟盘重置本金'}
                </span>
                <span className="bn-field num as-reset-capital-field">
                  <input
                    aria-label={draftConfig.mode === 'BinanceTestnet' ? 'Testnet 重置风控基准' : '重置模拟盘本金'}
                    type="text"
                    inputMode="decimal"
                    maxLength={16}
                    value={resetCapitalInput}
                    onChange={(e) => {
                      dirtyResetCapitalRef.current = true;
                      setResetCapitalInput(e.target.value);
                    }}
                    onBlur={(e) => handleResetCapitalBlur(e.relatedTarget)}
                    style={{ fontSize: 12 }}
                  />
                  <span style={{ color: 'var(--color-TertiaryText)', fontSize: 11, flexShrink: 0 }}>
                    USDT
                  </span>
                </span>
              </label>
              {confirmAction === 'reset' ? (
                <>
                  <button
                    type="button"
                    data-strategy-action="reset"
                    className="bn-tiny-btn"
                    style={{ color: 'var(--color-Sell)', borderColor: 'var(--color-Sell)', fontWeight: 700 }}
                    disabled={mutatingStrategy}
                    onPointerDown={() => markPendingAction('reset')}
                    onMouseDown={() => markPendingAction('reset')}
                    onClick={() => void handleResetPaper()}
                  >
                    确认重置
                  </button>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={mutatingStrategy}
                    onClick={() => setConfirmAction(null)}
                  >
                    取消
                  </button>
                </>
              ) : (
                <button
                  type="button"
                  data-strategy-action="reset"
                  className="bn-tiny-btn"
                  disabled={mutatingStrategy}
                  onPointerDown={() => markPendingAction('reset')}
                  onMouseDown={() => markPendingAction('reset')}
                  onClick={handleRequestResetPaper}
                >
                  {draftConfig.mode === 'BinanceTestnet' ? '解除熔断 / 重置基准' : '重置模拟盘 / 解除熔断'}
                </button>
              )}
            </div>
          </div>

          <div
            style={{
              display: 'flex',
              flexWrap: 'wrap',
              justifyContent: 'flex-end',
              alignItems: 'center',
              gap: 8,
              paddingTop: 8,
              borderTop: '1px solid var(--color-Line)',
            }}
          >
            <button
              type="button"
              data-strategy-action="save"
              className="bn-tiny-btn"
              disabled={mutatingStrategy}
              onPointerDown={() => markPendingAction('save')}
              onMouseDown={() => markPendingAction('save')}
              onClick={() => void handleSaveAndToggle(false)}
            >
              仅保存配置 / 停止托管
            </button>
            <button
              type="button"
              data-strategy-action="save"
              className="bn-btn-yellow"
              disabled={mutatingStrategy}
              onPointerDown={() => markPendingAction('save')}
              onMouseDown={() => markPendingAction('save')}
              onClick={() => void handleSaveAndToggle(true)}
              style={{ padding: '7px 14px', fontSize: 12, fontWeight: 700 }}
            >
              开启自动托管
            </button>
          </div>

          {(() => {
            const undecryptableStrategy = summarizeUndecryptableKeys(secretStatus?.undecryptable_keys);
            if (undecryptableStrategy.strategyLabels.length === 0) return null;
            return (
              <div
                role="alert"
                data-testid="strategy-secrets-decrypt-warning"
                style={{
                  padding: '8px 10px',
                  borderRadius: 6,
                  background: 'rgba(246, 70, 93, 0.12)',
                  border: '1px solid rgba(246, 70, 93, 0.35)',
                  color: 'var(--color-Sell)',
                  fontSize: 12,
                  lineHeight: '18px',
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  gap: 8,
                  flexWrap: 'wrap',
                }}
              >
                <span>
                  检测到策略加密凭据解密失败（{undecryptableStrategy.strategyLabels.join('、')}），原密文已保留保护，请重新填写并保存。
                </span>
                {!showApiConfig && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    onClick={() => setShowApiConfig(true)}
                  >
                    展开重填密钥
                  </button>
                )}
              </div>
            );
          })()}

          {showApiConfig && (
            <div id="as-api-config-panel" className="as-api-grid">
              <div style={{ display: 'flex', flexDirection: 'column', gap: 8, minWidth: 0 }}>
                <div style={{ fontWeight: 700, overflowWrap: 'anywhere' }}>
                  Binance Futures Testnet API（加密存储：{formatSecretStatusLabel(secretStatus?.binance_testnet_api_key_masked)}）
                </div>
                <div style={{ fontSize: 11, color: 'var(--color-SecondaryText)', lineHeight: '16px' }}>
                  安全提示：测试网密钥需在 <code className="num">testnet.binancefuture.com</code> 单独申请，切勿填写币安主站实盘密钥（本地模拟盘模式无需填写）。
                </div>
                <input
                  type="password"
                  maxLength={512}
                  aria-label="Testnet API Key"
                  placeholder="输入 Testnet API Key（仅测试网）"
                  value={tnKeyInput}
                  onChange={(e) => setTnKeyInput(e.target.value)}
                  style={{ width: '100%', minWidth: 0, background: 'var(--color-Input)', color: 'var(--color-PrimaryText)', border: '1px solid var(--color-Line)', borderRadius: 4, padding: '6px 8px' }}
                />
                <input
                  type="password"
                  maxLength={512}
                  aria-label="Testnet API Secret"
                  placeholder="输入 Testnet API Secret"
                  value={tnSecInput}
                  onChange={(e) => setTnSecInput(e.target.value)}
                  style={{ width: '100%', minWidth: 0, background: 'var(--color-Input)', color: 'var(--color-PrimaryText)', border: '1px solid var(--color-Line)', borderRadius: 4, padding: '6px 8px' }}
                />
                <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={mutatingStrategy}
                    onClick={() => void handleSaveApiSecrets()}
                  >
                    保存加密密钥
                  </button>
                  <button
                    type="button"
                    className="bn-btn-yellow"
                    style={{ padding: '4px 10px', height: 28, fontSize: 12 }}
                    disabled={testingTestnet}
                    onClick={() => void handleTestTestnet()}
                  >
                    {testingTestnet ? '测试 Testnet 中...' : '测试 Testnet 连通与余额'}
                  </button>
                </div>
                {tnTestResult && (
                  <div role="status" aria-live="polite" style={{ color: 'var(--color-SecondaryText)', overflowWrap: 'anywhere' }}>{tnTestResult}</div>
                )}
              </div>

              <div style={{ display: 'flex', flexDirection: 'column', gap: 8, minWidth: 0 }}>
                <label style={{ display: 'flex', alignItems: 'center', gap: 8, fontWeight: 700 }}>
                  <input
                    type="checkbox"
                    checked={draftConfig.ai_filter.enabled}
                    onChange={(e) => {
                      dirtyDraftRef.current = true;
                      setDraftConfig({
                        ...draftConfig,
                        ai_filter: { ...draftConfig.ai_filter, enabled: e.target.checked },
                      });
                    }}
                    style={{ accentColor: '#FCD535', flexShrink: 0 }}
                  />
                  <span>启用 AI 行情共振二次过滤（OpenAI 兼容接口，只准拦截或减半）</span>
                </label>
                <input
                  type="text"
                  maxLength={512}
                  aria-label="AI 接口地址"
                  placeholder="接口地址，例如 https://api.openai.com/v1/chat/completions"
                  value={draftConfig.ai_filter.endpoint_url}
                  onChange={(e) => {
                    dirtyDraftRef.current = true;
                    setDraftConfig({
                      ...draftConfig,
                      ai_filter: { ...draftConfig.ai_filter, endpoint_url: e.target.value },
                    });
                  }}
                  style={{ width: '100%', minWidth: 0, background: 'var(--color-Input)', color: 'var(--color-PrimaryText)', border: '1px solid var(--color-Line)', borderRadius: 4, padding: '6px 8px' }}
                />
                <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                  <input
                    type="text"
                    maxLength={128}
                    aria-label="AI 模型名称"
                    placeholder="模型名称，例如 gpt-4o-mini"
                    value={draftConfig.ai_filter.model}
                    onChange={(e) => {
                      dirtyDraftRef.current = true;
                      setDraftConfig({
                        ...draftConfig,
                        ai_filter: { ...draftConfig.ai_filter, model: e.target.value },
                      });
                    }}
                    style={{ flex: '1 1 130px', minWidth: 0, background: 'var(--color-Input)', color: 'var(--color-PrimaryText)', border: '1px solid var(--color-Line)', borderRadius: 4, padding: '6px 8px' }}
                  />
                  <input
                    type="password"
                    maxLength={512}
                    aria-label="AI 密钥"
                    placeholder={`AI 密钥 (${formatSecretStatusLabel(secretStatus?.ai_filter_api_key_masked)})`}
                    value={aiKeyInput}
                    onChange={(e) => setAiKeyInput(e.target.value)}
                    style={{ flex: '1 1 130px', minWidth: 0, background: 'var(--color-Input)', color: 'var(--color-PrimaryText)', border: '1px solid var(--color-Line)', borderRadius: 4, padding: '6px 8px' }}
                  />
                </div>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={mutatingStrategy}
                    onClick={() => void handleSaveAiSecret()}
                  >
                    保存 AI 密钥
                  </button>
                  <span style={{ fontSize: 11, color: 'var(--color-TertiaryText)' }}>
                    密钥独立加密保存；接口地址与模型随上方「仅保存配置」同步保存
                  </span>
                </div>
              </div>
            </div>
          )}
        </section>
      )}

      {/* Portfolio, Positions & Logs */}
      <section className="as-portfolio-grid">
        <div style={{ background: 'var(--color-CardBg)', border: '1px solid var(--color-Line)', borderRadius: 16, padding: 14, minWidth: 0 }}>
          <div style={{ display: 'flex', flexWrap: 'wrap', justifyContent: 'space-between', alignItems: 'center', gap: 6, marginBottom: 10 }}>
            <h3 style={{ fontSize: 14, fontWeight: 700, margin: 0 }}>
              {(draftConfig?.mode ?? state?.config.mode) === 'BinanceTestnet'
                ? '3. Testnet 测试网账户与当前持仓'
                : '3. 模拟盘净值与当前持仓'}
            </h3>
            <span className="num" style={{ fontSize: 12, color: 'var(--color-PrimaryYellow)', fontWeight: 700 }}>
              权益 {formatNum(portfolio?.equity_usdt ?? 1000)} USDT · 可用 {formatNum(portfolio?.available_margin_usdt ?? 1000)} USDT
            </span>
          </div>
          {portfolio?.circuit_breaker_reason && (
            <div role="alert" style={{ fontSize: 12, color: 'var(--color-Sell)', marginBottom: 8 }}>
              熔断告警：{portfolio.circuit_breaker_reason}
            </div>
          )}
          {!portfolio || portfolio.open_positions.length === 0 ? (
            <div style={{ fontSize: 12, color: 'var(--color-TertiaryText)', padding: '10px 0' }}>
              当前无自动持仓（开启自动托管后每 30 秒按已收盘 K 线严格评估）
            </div>
          ) : (
            <div className="bn-table-scroll on-card">
              <table className="num" style={{ width: '100%', fontSize: 12, borderCollapse: 'collapse' }}>
                <thead>
                  <tr style={{ color: 'var(--color-TertiaryText)', borderBottom: '1px solid var(--color-Line)' }}>
                    <th style={{ padding: '6px 4px', textAlign: 'left' }}>合约</th>
                    <th className="num-col" style={{ padding: '6px 4px' }}>数量 / 杠杆</th>
                    <th className="num-col" style={{ padding: '6px 4px' }}>开仓 / 止损</th>
                    <th className="num-col" style={{ padding: '6px 4px' }}>浮盈亏</th>
                  </tr>
                </thead>
                <tbody>
                  {portfolio.open_positions.map((pos) => (
                    <tr key={pos.symbol} style={{ borderBottom: '1px solid var(--color-Line)' }}>
                      <td style={{ padding: '6px 4px', fontWeight: 700, whiteSpace: 'nowrap' }}>
                        {pos.symbol} ({pos.side === 'Long' ? '多' : '空'})
                        {pos.partial_taken && (
                          <span
                            className="micro-badge"
                            style={{
                              marginLeft: 6,
                              color: 'var(--color-Buy)',
                              background: 'rgba(14, 203, 129, 0.14)',
                            }}
                          >
                            2R已减半保本
                          </span>
                        )}
                      </td>
                      <td className="num-col" style={{ padding: '6px 4px', whiteSpace: 'nowrap' }}>
                        {formatSmartQty(pos.qty, pos.symbol)} · {pos.leverage}x
                      </td>
                      <td className="num-col" style={{ padding: '6px 4px', whiteSpace: 'nowrap' }}>
                        {formatSmartPrice(pos.entry_price, undefined, pos.symbol)} /{' '}
                        <span style={{ color: 'var(--color-Sell)' }}>
                          {formatSmartPrice(pos.stop_price, undefined, pos.symbol)}
                        </span>
                      </td>
                      <td
                        className="num-col"
                        style={{
                          padding: '6px 4px',
                          whiteSpace: 'nowrap',
                          color: getSignedDisplayTone(pos.unrealized_pnl_usdt, 2).color,
                        }}
                      >
                        {isFiniteNumber(pos.unrealized_pnl_usdt)
                          ? `${getSignedDisplayTone(pos.unrealized_pnl_usdt, 2).prefix}${formatNum(pos.unrealized_pnl_usdt)}U`
                          : '--'}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}

          <div style={{ marginTop: 14, paddingTop: 12, borderTop: '1px solid var(--color-Line)' }}>
            <div style={{ display: 'flex', flexWrap: 'wrap', justifyContent: 'space-between', alignItems: 'center', gap: 6, marginBottom: 8 }}>
              <h4 className="num" style={{ fontSize: 13, fontWeight: 700, margin: 0 }}>
                历史已平仓复盘 ({portfolio?.closed_trades.length ?? 0})
              </h4>
              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, alignItems: 'center' }}>
              {bridge.exportTradeReview && (
                <>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={exportingReview}
                    onClick={() => void handleExportTradeReview('StrategyClosedTrades', 'Csv')}
                  >
                    导出账单 CSV
                  </button>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={exportingReview}
                    onClick={() => void handleExportTradeReview('StrategyClosedTrades', 'Json')}
                  >
                    导出账单 JSON
                  </button>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={exportingReview}
                    onClick={() => void handleExportTradeReview('AlertLogs', 'Csv')}
                  >
                    导出告警复盘
                  </button>
                </>
              )}
              {portfolio && portfolio.closed_trades.length > 0 && (() => {
                const totalPnl = portfolio.closed_trades.reduce(
                  (acc, t) => acc + (isFiniteNumber(t.pnl_usdt) ? t.pnl_usdt : 0),
                  0,
                );
                const wins = portfolio.closed_trades.filter(
                  (t) => isFiniteNumber(t.pnl_usdt) && t.pnl_usdt > 0,
                ).length;
                return (
                  <span className="num" style={{ fontSize: 11, color: 'var(--color-SecondaryText)' }}>
                    胜 {wins}/{portfolio.closed_trades.length} · 累计净盈亏{' '}
                    <span
                      style={{
                        color: getSignedDisplayTone(totalPnl, 2).color,
                        fontWeight: 700,
                      }}
                    >
                      {getSignedDisplayTone(totalPnl, 2).prefix}
                      {formatNum(totalPnl)}U
                    </span>
                  </span>
                );
              })()}
              </div>
            </div>
            {state?.attribution && state.attribution.total_trades > 0 && (
              <div
                data-testid="strategy-winrate-attribution"
                className="num"
                style={{
                  marginBottom: 8,
                  padding: '8px 10px',
                  borderRadius: 6,
                  background: 'var(--color-SecondaryBg)',
                  border: '1px solid var(--color-Line)',
                  fontSize: 11,
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 4,
                }}
              >
                <div style={{ fontWeight: 700, color: 'var(--color-PrimaryText)' }}>
                  胜率归因摘要（总胜率 {formatPct(state.attribution.overall_win_rate_pct, 1)}）
                </div>
                {state.attribution.by_close_reason.length > 0 && (
                  <div style={{ color: 'var(--color-SecondaryText)' }}>
                    按离场原因：{state.attribution.by_close_reason.map((b) => `${b.label} ${b.wins}/${b.total_trades}(${formatPct(b.win_rate_pct, 0)})`).join(' · ')}
                  </div>
                )}
                {state.attribution.by_holding_duration.length > 0 && (
                  <div style={{ color: 'var(--color-SecondaryText)' }}>
                    按持仓时长：{state.attribution.by_holding_duration.map((b) => `${b.label} ${formatPct(b.win_rate_pct, 0)} (${b.net_pnl_usdt >= 0 ? '+' : ''}${formatNum(b.net_pnl_usdt)}U)`).join(' · ')}
                  </div>
                )}
                {state.attribution.by_session_utc.length > 0 && (
                  <div style={{ color: 'var(--color-SecondaryText)' }}>
                    按交易时段：{state.attribution.by_session_utc.map((b) => `${b.label} ${formatPct(b.win_rate_pct, 0)}`).join(' · ')}
                  </div>
                )}
              </div>
            )}
            {!portfolio || portfolio.closed_trades.length === 0 ? (
              <div style={{ fontSize: 12, color: 'var(--color-TertiaryText)' }}>
                暂无历史已平仓记录（触发止损、2R 减半保本、止盈或策略平仓后将在此留存复盘）
              </div>
            ) : (
              <div className="bn-table-scroll on-card" style={{ maxHeight: 190, overflowY: 'auto' }}>
                <table className="num" style={{ width: '100%', fontSize: 11, borderCollapse: 'collapse' }}>
                  <thead>
                    <tr style={{ color: 'var(--color-TertiaryText)', borderBottom: '1px solid var(--color-Line)' }}>
                      <th style={{ padding: '5px 4px', textAlign: 'left' }}>平仓时间</th>
                      <th style={{ padding: '5px 4px', textAlign: 'left' }}>合约</th>
                      <th className="num-col" style={{ padding: '5px 4px' }}>开仓 → 平仓</th>
                      <th className="num-col" style={{ padding: '5px 4px' }}>数量 / 杠杆</th>
                      <th className="num-col" style={{ padding: '5px 4px' }}>净盈亏</th>
                      <th style={{ padding: '5px 4px', textAlign: 'left' }}>平仓原因</th>
                    </tr>
                  </thead>
                  <tbody>
                    {portfolio.closed_trades.slice(0, 30).map((tr) => {
                      const trTone = getSignedDisplayTone(tr.pnl_usdt, 2, tr.pnl_pct, 1);
                      return (
                        <tr key={tr.id} style={{ borderBottom: '1px solid var(--color-Line)' }}>
                          <td style={{ padding: '5px 4px', color: 'var(--color-TertiaryText)', whiteSpace: 'nowrap' }}>
                            {formatShortDateTime(tr.closed_at_ms)}
                          </td>
                          <td style={{ padding: '5px 4px', fontWeight: 600, whiteSpace: 'nowrap' }}>
                            {tr.symbol} ({tr.side === 'Long' ? '多' : '空'})
                          </td>
                          <td className="num-col" style={{ padding: '5px 4px', whiteSpace: 'nowrap' }}>
                            {formatSmartPrice(tr.entry_price, undefined, tr.symbol)} →{' '}
                            {formatSmartPrice(tr.exit_price, undefined, tr.symbol)}
                          </td>
                          <td className="num-col" style={{ padding: '5px 4px', whiteSpace: 'nowrap' }}>
                            {formatSmartQty(tr.qty, tr.symbol)} · {tr.leverage}x
                          </td>
                          <td
                            className="num-col"
                            style={{
                              padding: '5px 4px',
                              whiteSpace: 'nowrap',
                              color: trTone.color,
                              fontWeight: 600,
                            }}
                          >
                            {isFiniteNumber(tr.pnl_usdt) ? `${trTone.prefix}${formatNum(tr.pnl_usdt)}U` : '--'} (
                            {formatSignedPct(tr.pnl_pct, 1)})
                          </td>
                          <td style={{ padding: '5px 4px', color: 'var(--color-SecondaryText)' }}>
                            {formatCloseReasonZh(tr.close_reason)}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </div>

        <div style={{ background: 'var(--color-CardBg)', border: '1px solid var(--color-Line)', borderRadius: 16, padding: 14, maxHeight: 260, overflowY: 'auto', minWidth: 0 }}>
          <h3 style={{ fontSize: 14, fontWeight: 700, margin: '0 0 10px' }}>
            4. 策略与风控执行日志
            {state && state.logs.length > MAX_VISIBLE_STRATEGY_LOGS && (
              <span style={{ fontSize: 11, fontWeight: 400, color: 'var(--color-TertiaryText)', marginLeft: 8 }}>
                (仅展示最近 {MAX_VISIBLE_STRATEGY_LOGS} 条，共 {state.logs.length} 条)
              </span>
            )}
          </h3>
          {!state || state.logs.length === 0 ? (
            <div style={{ fontSize: 12, color: 'var(--color-TertiaryText)' }}>暂无执行日志</div>
          ) : (
            state.logs.slice(0, MAX_VISIBLE_STRATEGY_LOGS).map((entry, idx) => (
              <div key={`${entry.timestamp_ms}-${idx}`} className="num" style={{ fontSize: 11, padding: '4px 0', borderBottom: '1px solid var(--color-Line)', overflowWrap: 'anywhere' }}>
                <span style={{ color: 'var(--color-TertiaryText)', marginRight: 6 }}>
                  {formatTimeZh(entry.timestamp_ms)}
                </span>
                <span style={{ color: entry.level === 'ERROR' || entry.level === 'WARN' ? 'var(--color-Sell)' : 'var(--color-PrimaryYellow)', marginRight: 6 }}>
                  [{formatStrategyLogTag(entry.symbol)}]
                </span>
                <span>{entry.message}</span>
              </div>
            ))
          )}
        </div>
      </section>
        </>
      )}
    </main>
  );
});
