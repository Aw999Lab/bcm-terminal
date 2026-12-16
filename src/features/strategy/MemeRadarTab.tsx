import { useEffect, useRef, useState } from 'react';
import { formatCloseReasonZh } from './strategyLabels';
import './strategy.css';
import { formatUserErrorZh } from '../../bridge/formatZh';
import { HelpTip } from '../../design-system/HelpTip';
import {
  formatCompactDollar,
  formatFixed,
  formatPct,
  formatSignedPct,
  formatSmartPrice,
  formatTimeZh,
  getSignedDisplayTone,
  isFiniteNumber,
  parseDecimalOrScientificInput,
} from '../../utils/priceFormat';
import { copyTextToClipboard } from '../../utils/clipboard';
import { triggerTextDownload } from '../../utils/textDownload';
import { normalizeAllowedExternalUrl } from '../../utils/url';
import type {
  BcmBridge,
  GoldenDogCandidate,
  MemeRadarDashboardState,
  MemeSniperConfig,
  OnchainChain,
  ProxyMode,
  TradeReviewExportFormat,
} from '../../bridge/types';

export interface MemeRadarViewCache {
  state: MemeRadarDashboardState | null;
  updatedAtMs: number;
  scanError?: string | null;
  scanErrorAllowNetwork?: boolean;
  scanStatus?: string | null;
}

const MEME_STATE_CACHE_TTL_MS = 30_000;

interface MemeRadarTabProps {
  bridge: BcmBridge;
  proxyMode?: ProxyMode;
  cacheEpoch?: number;
  initialCache?: MemeRadarViewCache;
  onCacheUpdate?: (cache: MemeRadarViewCache) => void;
  onScanStart?: () => number;
  onScanPatch?: (ticket: number, patch: Partial<MemeRadarViewCache>) => void;
  scanSyncSeq?: number;
  onOpenNetworkSettings?: () => void;
}

const CHAIN_OPTIONS: { id: OnchainChain; label: string }[] = [
  { id: 'All', label: '全链 (SOL/BSC/Base)' },
  { id: 'Solana', label: 'Solana' },
  { id: 'Bsc', label: 'BSC' },
  { id: 'Base', label: 'Base' },
];

const MEME_NUM_INPUT_MAX_LEN = 16;

interface MemeNumericSpec {
  label: string;
  min: number;
  max: number;
  integer?: boolean;
}

type MemeNumField = 'budget' | 'minLiq' | 'minFdv' | 'maxFdv' | 'minScore' | 'stopLoss' | 'maxOpen';

const MEME_FIELD_SPECS: Record<MemeNumField, MemeNumericSpec> = {
  budget: { label: '单笔模拟预算 (USDT)', min: 5, max: 5000 },
  minLiq: { label: '最低流动性 (USD)', min: 3000, max: 5_000_000 },
  minFdv: { label: '最低 FDV (USD)', min: 5000, max: 500_000_000 },
  maxFdv: { label: '最高 FDV (USD)', min: 5000, max: 500_000_000 },
  minScore: { label: '最低金狗评分', min: 30, max: 95, integer: true },
  stopLoss: { label: '硬止损跌幅 (%)', min: 10, max: 80 },
  maxOpen: { label: '最大同时持有数', min: 1, max: 10, integer: true },
};

const MEME_RESET_CAP_SPEC: MemeNumericSpec = {
  label: '模拟初始本金 (USDT)',
  min: 20,
  max: 1_000_000,
};

function parseMemeBoundedNumber(raw: string, spec: MemeNumericSpec): number | string {
  const parsed = parseDecimalOrScientificInput(raw);
  if (!Number.isFinite(parsed)) {
    return `「${spec.label}」请输入有效数字（允许范围 ${spec.min} ~ ${spec.max}）`;
  }
  if (spec.integer && !Number.isInteger(parsed)) {
    return `「${spec.label}」必须为整数（允许范围 ${spec.min} ~ ${spec.max}）`;
  }
  if (parsed < spec.min || parsed > spec.max) {
    return `「${spec.label}」超出允许范围（${spec.min} ~ ${spec.max}）`;
  }
  return parsed;
}

type MemeNumDrafts = Record<MemeNumField, string>;

type ValidatedMemeConfigNumbers =
  | {
      ok: true;
      values: Record<MemeNumField, number>;
    }
  | { ok: false; error: string };

function validateMemeConfigDrafts(drafts: MemeNumDrafts): ValidatedMemeConfigNumbers {
  const values = {} as Record<MemeNumField, number>;
  for (const field of Object.keys(MEME_FIELD_SPECS) as MemeNumField[]) {
    const parsed = parseMemeBoundedNumber(drafts[field], MEME_FIELD_SPECS[field]);
    if (typeof parsed === 'string') {
      return { ok: false, error: parsed };
    }
    values[field] = parsed;
  }
  if (values.minFdv > values.maxFdv) {
    return { ok: false, error: '「最低 FDV」不能高于「最高 FDV」' };
  }
  return { ok: true, values };
}

function formatTokenPrice(price: number): string {
  if (!isFiniteNumber(price) || price <= 0) return '--';
  if (price < 1e-7) return `$${price.toExponential(3)}`;
  return `$${formatSmartPrice(price)}`;
}

function sanitizeHttpsHref(url: string): string | null {
  return normalizeAllowedExternalUrl(url);
}

function memeAddrKey(chain: string, addr: string): string {
  const c = chain.trim().toLowerCase();
  const a = c === 'solana' ? addr.trim() : addr.trim().toLowerCase();
  return `${c}:${a}`;
}

function formatChainDisplay(chain: string): string {
  const c = chain.trim().toLowerCase();
  if (c === 'solana') return 'Solana';
  if (c === 'bsc') return 'BSC';
  if (c === 'base') return 'Base';
  return chain.trim().toUpperCase();
}

export function MemeRadarTab({
  bridge,
  proxyMode,
  cacheEpoch = 0,
  initialCache,
  onCacheUpdate,
  onScanStart,
  onScanPatch,
  scanSyncSeq = 0,
  onOpenNetworkSettings,
}: MemeRadarTabProps) {
  const proxyModeRef = useRef(proxyMode);
  proxyModeRef.current = proxyMode;
  const [radarState, setRadarState] = useState<MemeRadarDashboardState | null>(
    () => initialCache?.state ?? null,
  );
  const [draftConfig, setDraftConfig] = useState<MemeSniperConfig | null>(
    () => initialCache?.state?.config ?? null,
  );
  const [numDrafts, setNumDrafts] = useState(() => {
    const cfg = initialCache?.state?.config;
    return {
      budget: String(cfg?.budget_per_snipe_usdt ?? 50),
      minLiq: String(cfg?.min_liquidity_usd ?? 15000),
      minFdv: String(cfg?.min_fdv_usd ?? 30000),
      maxFdv: String(cfg?.max_fdv_usd ?? 15000000),
      minScore: String(cfg?.min_score ?? 65),
      stopLoss: String(cfg?.stop_loss_pct ?? 35),
      maxOpen: String(cfg?.max_open_dogs ?? 5),
    };
  });
  const [resetCapInput, setResetCapInput] = useState(() =>
    String(initialCache?.state?.config.initial_capital_usdt ?? 500),
  );
  const [scanning, setScanning] = useState(false);
  const [saving, setSaving] = useState(false);
  const [resetting, setResetting] = useState(false);
  const [confirmReset, setConfirmReset] = useState(false);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [statusMsg, setStatusMsg] = useState<string | null>(
    () => initialCache?.scanStatus ?? null,
  );
  const [errorMsg, setErrorMsg] = useState<string | null>(
    () => initialCache?.scanError ?? null,
  );
  const [errorAllowsNetworkAction, setErrorAllowsNetworkAction] = useState<boolean>(
    () => Boolean(initialCache?.scanErrorAllowNetwork),
  );
  const [scanFailedRetryable, setScanFailedRetryable] = useState<boolean>(
    () => Boolean(initialCache?.scanError),
  );
  const [loadError, setLoadError] = useState<string | null>(null);
  const clearBannerError = () => {
    setErrorAllowsNetworkAction(false);
    setScanFailedRetryable(false);
    setErrorMsg(null);
  };
  const showLocalError = (msg: string) => {
    setErrorAllowsNetworkAction(false);
    setScanFailedRetryable(false);
    setErrorMsg(msg);
  };
  const showNetworkError = (msg: string, retryScan = false) => {
    setErrorAllowsNetworkAction(true);
    setScanFailedRetryable(retryScan);
    setErrorMsg(msg);
  };
  const [copyStatusMsg, setCopyStatusMsg] = useState<string | null>(null);
  const [copyErrorMsg, setCopyErrorMsg] = useState<string | null>(null);
  const [copyCaFeedback, setCopyCaFeedback] = useState<{
    key: string;
    status: 'copied' | 'failed';
  } | null>(null);
  const copyCaTimerRef = useRef<number | null>(null);
  const copyCaSeqRef = useRef(0);
  const loadSeqRef = useRef(0);
  const scanSeqRef = useRef(0);
  const configSeqRef = useRef(0);
  const tradeSeqRef = useRef(0);
  const mutationCountRef = useRef(0);
  const mountedRef = useRef(true);
  const dirtyDraftRef = useRef(false);
  const pendingActionRef = useRef<'save' | 'reset' | null>(null);
  const updatedAtMsRef = useRef<number>(initialCache?.updatedAtMs ?? 0);
  const onCacheUpdateRef = useRef(onCacheUpdate);
  onCacheUpdateRef.current = onCacheUpdate;
  const onScanStartRef = useRef(onScanStart);
  onScanStartRef.current = onScanStart;
  const onScanPatchRef = useRef(onScanPatch);
  onScanPatchRef.current = onScanPatch;
  const latestCacheRef = useRef<MemeRadarViewCache>({
    state: radarState,
    updatedAtMs: updatedAtMsRef.current,
    scanError: initialCache?.scanError ?? null,
    scanErrorAllowNetwork: initialCache?.scanErrorAllowNetwork ?? false,
    scanStatus: initialCache?.scanStatus ?? null,
  });
  latestCacheRef.current = {
    state: radarState,
    updatedAtMs: updatedAtMsRef.current,
    scanError: scanFailedRetryable ? errorMsg : null,
    scanErrorAllowNetwork: scanFailedRetryable ? errorAllowsNetworkAction : false,
    scanStatus: statusMsg,
  };

  const commitEpochRef = useRef(0);

  const commitRadarState = (
    nextOrUpdater:
      | MemeRadarDashboardState
      | ((prev: MemeRadarDashboardState | null) => MemeRadarDashboardState),
  ) => {
    const now = Date.now();
    updatedAtMsRef.current = now;
    commitEpochRef.current += 1;
    setRadarState(nextOrUpdater);
  };

  useEffect(() => {
    if (commitEpochRef.current > 0 && radarState) {
      onCacheUpdateRef.current?.({
        state: radarState,
        updatedAtMs: updatedAtMsRef.current,
        scanError: scanFailedRetryable ? errorMsg : null,
        scanErrorAllowNetwork: scanFailedRetryable ? errorAllowsNetworkAction : false,
        scanStatus: statusMsg,
      });
    }
  }, [radarState, scanFailedRetryable, errorMsg, errorAllowsNetworkAction, statusMsg]);

  useEffect(() => {
    if (scanSyncSeq === 0 || !initialCache) return;
    if (initialCache.state) {
      updatedAtMsRef.current = initialCache.updatedAtMs;
      setRadarState(initialCache.state);
      if (!dirtyDraftRef.current) {
        syncDraftFromConfig(initialCache.state.config);
        setResetCapInput(String(initialCache.state.config.initial_capital_usdt));
      }
    }
    if (initialCache.scanError) {
      setStatusMsg(null);
      setErrorAllowsNetworkAction(Boolean(initialCache.scanErrorAllowNetwork));
      setScanFailedRetryable(true);
      setErrorMsg(initialCache.scanError);
    } else if (initialCache.scanStatus) {
      setErrorAllowsNetworkAction(false);
      setScanFailedRetryable(false);
      setErrorMsg(null);
      setStatusMsg(initialCache.scanStatus);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [scanSyncSeq]);

  const syncDraftFromConfig = (cfg: MemeSniperConfig) => {
    dirtyDraftRef.current = false;
    setDraftConfig(cfg);
    setNumDrafts({
      budget: String(cfg.budget_per_snipe_usdt),
      minLiq: String(cfg.min_liquidity_usd),
      minFdv: String(cfg.min_fdv_usd),
      maxFdv: String(cfg.max_fdv_usd),
      minScore: String(cfg.min_score),
      stopLoss: String(cfg.stop_loss_pct),
      maxOpen: String(cfg.max_open_dogs),
    });
  };

  const loadRadarState = async () => {
    const seq = ++loadSeqRef.current;
    clearBannerError();
    setLoadError(null);
    try {
      const st = await bridge.getMemeRadarState();
      if (!mountedRef.current || seq !== loadSeqRef.current) return;
      commitRadarState(st);
      if (!dirtyDraftRef.current) {
        syncDraftFromConfig(st.config);
        setResetCapInput(String(st.config.initial_capital_usdt));
      }
    } catch (err) {
      if (!mountedRef.current || seq !== loadSeqRef.current) return;
      const msg = `加载金狗雷达状态失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current, source: 'onchain' })}`;
      setLoadError(msg);
      showLocalError(msg);
    }
  };

  useEffect(() => {
    mountedRef.current = true;
    let mounted = true;
    const hasFreshCache = Boolean(
      initialCache?.state &&
        updatedAtMsRef.current > 0 &&
        Date.now() - updatedAtMsRef.current < MEME_STATE_CACHE_TTL_MS,
    );
    if (!hasFreshCache) {
      void loadRadarState();
    }

    let unlisten: (() => void) | undefined;
    void bridge
      .onMemeRadarUpdated((st) => {
        if (!mounted || mutationCountRef.current > 0) return;
        loadSeqRef.current += 1;
        commitRadarState(st);
        if (!dirtyDraftRef.current) {
          syncDraftFromConfig(st.config);
        }
      })
      .then(
        (fn) => {
          if (!mounted) {
            fn();
            return;
          }
          unlisten = fn;
        },
        (err) => {
          console.warn('[bcm] onMemeRadarUpdated subscribe failed:', err);
          if (mounted) {
            setErrorMsg(
              (prev) =>
                prev ??
                `金狗雷达实时推送订阅失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current, source: 'onchain' })}`,
            );
          }
        },
      );

    return () => {
      mounted = false;
      mountedRef.current = false;
      copyCaSeqRef.current += 1;
      if (copyCaTimerRef.current !== null) {
        window.clearTimeout(copyCaTimerRef.current);
        copyCaTimerRef.current = null;
      }
      unlisten?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bridge]);

  const prevCacheEpochRef = useRef(cacheEpoch);
  useEffect(() => {
    if (prevCacheEpochRef.current === cacheEpoch) return;
    prevCacheEpochRef.current = cacheEpoch;
    updatedAtMsRef.current = 0;
    void loadRadarState();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cacheEpoch]);

  const handleScanNow = async () => {
    if (scanning) return;
    const seq = ++scanSeqRef.current;
    const ticket = onScanStartRef.current ? onScanStartRef.current() : seq;
    const startConfigSeq = configSeqRef.current;
    const startTradeSeq = tradeSeqRef.current;
    loadSeqRef.current += 1;
    mutationCountRef.current += 1;
    setScanning(true);
    clearBannerError();
    setStatusMsg(null);
    setCopyErrorMsg(null);
    setCopyStatusMsg(null);
    try {
      const next = await bridge.scanGoldenDogsNow();
      if (seq !== scanSeqRef.current) return;
      const doneMsg = `扫链完成：共发现 ${next.candidates.length} 个候选代币`;
      if (mountedRef.current) {
        loadSeqRef.current += 1;
        commitRadarState((prev) => {
          if (!prev) return next;
          const configChangedDuringScan = configSeqRef.current !== startConfigSeq;
          const tradeChangedDuringScan = tradeSeqRef.current !== startTradeSeq;
          if (!configChangedDuringScan && !tradeChangedDuringScan) {
            return next;
          }
          return {
            ...next,
            config: configChangedDuringScan ? prev.config : next.config,
            portfolio: tradeChangedDuringScan ? prev.portfolio : next.portfolio,
          };
        });
        if (!dirtyDraftRef.current && configSeqRef.current === startConfigSeq) {
          syncDraftFromConfig(next.config);
        }
        setStatusMsg(doneMsg);
      } else {
        const nextCache: MemeRadarViewCache = {
          state: next,
          updatedAtMs: Date.now(),
          scanError: null,
          scanErrorAllowNetwork: false,
          scanStatus: doneMsg,
        };
        if (onScanPatchRef.current) {
          onScanPatchRef.current(ticket, nextCache);
        } else {
          onCacheUpdateRef.current?.(nextCache);
        }
      }
    } catch (err) {
      if (seq !== scanSeqRef.current) return;
      const errZh = `链上扫链失败: ${formatUserErrorZh(err, { proxyMode: proxyModeRef.current, source: 'onchain' })}`;
      if (mountedRef.current) {
        showNetworkError(errZh, true);
      } else if (onScanPatchRef.current) {
        onScanPatchRef.current(ticket, {
          scanError: errZh,
          scanErrorAllowNetwork: true,
          scanStatus: null,
        });
      } else {
        onCacheUpdateRef.current?.({
          ...latestCacheRef.current,
          scanError: errZh,
          scanErrorAllowNetwork: true,
          scanStatus: null,
        });
      }
    } finally {
      mutationCountRef.current = Math.max(0, mutationCountRef.current - 1);
      if (mountedRef.current) {
        setScanning(false);
      }
    }
  };

  const markPendingAction = (action: 'save' | 'reset') => {
    pendingActionRef.current = action;
    window.setTimeout(() => {
      if (pendingActionRef.current === action) {
        pendingActionRef.current = null;
      }
    }, 0);
  };

  const handleNumDraftBlur = (field: MemeNumField, relatedTarget: EventTarget | null) => {
    if (
      pendingActionRef.current === 'save' ||
      (relatedTarget instanceof HTMLElement && relatedTarget.dataset.memeAction === 'save')
    ) {
      return;
    }
    const parsed = parseMemeBoundedNumber(numDrafts[field], MEME_FIELD_SPECS[field]);
    if (typeof parsed === 'string') {
      setStatusMsg(null);
      showLocalError(parsed);
      return;
    }
    const nextDrafts = { ...numDrafts, [field]: String(parsed) };
    setNumDrafts(nextDrafts);
    const groupCheck = validateMemeConfigDrafts(nextDrafts);
    if (!groupCheck.ok) {
      setStatusMsg(null);
      showLocalError(groupCheck.error);
      return;
    }
    clearBannerError();
  };

  const handleResetCapBlur = (relatedTarget: EventTarget | null) => {
    if (
      pendingActionRef.current === 'reset' ||
      (relatedTarget instanceof HTMLElement && relatedTarget.dataset.memeAction === 'reset')
    ) {
      return;
    }
    const parsed = parseMemeBoundedNumber(resetCapInput, MEME_RESET_CAP_SPEC);
    if (typeof parsed === 'string') {
      setStatusMsg(null);
      showLocalError(parsed);
      return;
    }
    setResetCapInput(String(parsed));
    const groupCheck = validateMemeConfigDrafts(numDrafts);
    if (!groupCheck.ok) {
      setStatusMsg(null);
      showLocalError(groupCheck.error);
      return;
    }
    clearBannerError();
  };

  const handleSaveConfig = async () => {
    pendingActionRef.current = null;
    if (!draftConfig || saving) return;
    clearBannerError();
    setStatusMsg(null);
    setCopyErrorMsg(null);
    setCopyStatusMsg(null);

    const validated = validateMemeConfigDrafts(numDrafts);
    if (!validated.ok) return showLocalError(validated.error);
    const { budget, minLiq, minFdv, maxFdv, minScore, stopLoss, maxOpen } = validated.values;

    const seq = ++configSeqRef.current;
    const startScanSeq = scanSeqRef.current;
    const startTradeSeq = tradeSeqRef.current;
    loadSeqRef.current += 1;
    mutationCountRef.current += 1;
    setSaving(true);
    const payload: MemeSniperConfig = {
      ...draftConfig,
      budget_per_snipe_usdt: budget,
      min_liquidity_usd: minLiq,
      min_fdv_usd: minFdv,
      max_fdv_usd: maxFdv,
      min_score: minScore,
      stop_loss_pct: stopLoss,
      max_open_dogs: maxOpen,
    };
    try {
      const next = await bridge.saveMemeSniperConfig(payload);
      if (!mountedRef.current || seq !== configSeqRef.current) return;
      loadSeqRef.current += 1;
      commitRadarState((prev) => {
        if (!prev) return next;
        const scanChanged = scanSeqRef.current !== startScanSeq;
        const tradeChanged = tradeSeqRef.current !== startTradeSeq;
        if (!scanChanged && !tradeChanged) return next;
        return {
          ...next,
          candidates: scanChanged ? prev.candidates : next.candidates,
          portfolio: tradeChanged ? prev.portfolio : next.portfolio,
        };
      });
      syncDraftFromConfig(next.config);
      setStatusMsg('链上 P 小将扫链与风控配置已保存');
    } catch (err) {
      if (!mountedRef.current || seq !== configSeqRef.current) return;
      showLocalError(`保存配置失败: ${formatUserErrorZh(err, { proxyMode, source: 'onchain' })}`);
    } finally {
      mutationCountRef.current = Math.max(0, mutationCountRef.current - 1);
      if (mountedRef.current) {
        setSaving(false);
      }
    }
  };

  const handleSnipe = async (cand: GoldenDogCandidate) => {
    if (busyKey !== null) return;
    const seq = ++tradeSeqRef.current;
    const startScanSeq = scanSeqRef.current;
    const startConfigSeq = configSeqRef.current;
    loadSeqRef.current += 1;
    mutationCountRef.current += 1;
    setBusyKey(memeAddrKey(cand.chain, cand.token_address));
    clearBannerError();
    setStatusMsg(null);
    setCopyErrorMsg(null);
    setCopyStatusMsg(null);
    try {
      const next = await bridge.paperSnipeGoldenDog(cand.token_address, cand.chain);
      if (!mountedRef.current || seq !== tradeSeqRef.current) return;
      loadSeqRef.current += 1;
      commitRadarState((prev) => {
        if (!prev) return next;
        return {
          ...next,
          candidates: scanSeqRef.current !== startScanSeq ? prev.candidates : next.candidates,
          config: configSeqRef.current !== startConfigSeq ? prev.config : next.config,
        };
      });
      setStatusMsg(`已模拟冲狗 ${cand.symbol}（零私钥本地记账）`);
    } catch (err) {
      if (!mountedRef.current || seq !== tradeSeqRef.current) return;
      showLocalError(`模拟冲狗被拦截: ${formatUserErrorZh(err, { proxyMode, source: 'onchain' })}`);
    } finally {
      mutationCountRef.current = Math.max(0, mutationCountRef.current - 1);
      if (mountedRef.current) {
        setBusyKey(null);
      }
    }
  };

  const handleOpenDex = async (url: string) => {
    clearBannerError();
    try {
      await bridge.openExternalUrl(url);
    } catch (err) {
      if (mountedRef.current) {
        showLocalError(`打开外链失败: ${formatUserErrorZh(err)}`);
      }
    }
  };

  const handleClosePosition = async (positionId: string, symbol: string) => {
    if (busyKey !== null) return;
    const seq = ++tradeSeqRef.current;
    const startScanSeq = scanSeqRef.current;
    const startConfigSeq = configSeqRef.current;
    loadSeqRef.current += 1;
    mutationCountRef.current += 1;
    setBusyKey(positionId);
    clearBannerError();
    setStatusMsg(null);
    setCopyErrorMsg(null);
    setCopyStatusMsg(null);
    try {
      const next = await bridge.closePaperMemePosition(positionId);
      if (!mountedRef.current || seq !== tradeSeqRef.current) return;
      loadSeqRef.current += 1;
      commitRadarState((prev) => {
        if (!prev) return next;
        return {
          ...next,
          candidates: scanSeqRef.current !== startScanSeq ? prev.candidates : next.candidates,
          config: configSeqRef.current !== startConfigSeq ? prev.config : next.config,
        };
      });
      setStatusMsg(`已模拟卖出 ${symbol}`);
    } catch (err) {
      if (!mountedRef.current || seq !== tradeSeqRef.current) return;
      showLocalError(`模拟卖出失败: ${formatUserErrorZh(err, { proxyMode, source: 'onchain' })}`);
    } finally {
      mutationCountRef.current = Math.max(0, mutationCountRef.current - 1);
      if (mountedRef.current) {
        setBusyKey(null);
      }
    }
  };

  const handleRequestResetPortfolio = () => {
    pendingActionRef.current = null;
    if (resetting) return;
    clearBannerError();
    setStatusMsg(null);
    setCopyErrorMsg(null);
    setCopyStatusMsg(null);
    const parsedCap = parseMemeBoundedNumber(resetCapInput, MEME_RESET_CAP_SPEC);
    if (typeof parsedCap === 'string') {
      setConfirmReset(false);
      showLocalError(parsedCap);
      return;
    }
    setConfirmReset(true);
  };

  const handleResetPortfolio = async () => {
    pendingActionRef.current = null;
    if (resetting) return;
    setConfirmReset(false);
    clearBannerError();
    setStatusMsg(null);
    setCopyErrorMsg(null);
    setCopyStatusMsg(null);
    const parsedCap = parseMemeBoundedNumber(resetCapInput, MEME_RESET_CAP_SPEC);
    if (typeof parsedCap === 'string') {
      showLocalError(parsedCap);
      return;
    }
    const seq = ++tradeSeqRef.current;
    const startScanSeq = scanSeqRef.current;
    const startConfigSeq = configSeqRef.current;
    loadSeqRef.current += 1;
    mutationCountRef.current += 1;
    setResetting(true);
    try {
      const next = await bridge.resetPaperMemePortfolio(parsedCap);
      if (!mountedRef.current || seq !== tradeSeqRef.current) return;
      loadSeqRef.current += 1;
      commitRadarState((prev) => {
        if (!prev) return next;
        return {
          ...next,
          candidates: scanSeqRef.current !== startScanSeq ? prev.candidates : next.candidates,
          config: configSeqRef.current !== startConfigSeq ? prev.config : next.config,
        };
      });
      if (configSeqRef.current === startConfigSeq) {
        syncDraftFromConfig(next.config);
      }
      setResetCapInput(String(next.config.initial_capital_usdt));
      setStatusMsg(`链上金狗模拟盘已重置为 ${parsedCap} USDT`);
    } catch (err) {
      if (!mountedRef.current || seq !== tradeSeqRef.current) return;
      showLocalError(`重置失败: ${formatUserErrorZh(err, { proxyMode, source: 'onchain' })}`);
    } finally {
      mutationCountRef.current = Math.max(0, mutationCountRef.current - 1);
      if (mountedRef.current) {
        setResetting(false);
      }
    }
  };

  const handleCopyCa = async (cand: GoldenDogCandidate) => {
    if (copyCaTimerRef.current !== null) {
      window.clearTimeout(copyCaTimerRef.current);
      copyCaTimerRef.current = null;
    }
    const seq = ++copyCaSeqRef.current;
    const key = memeAddrKey(cand.chain, cand.token_address);
    const ok = await copyTextToClipboard(cand.token_address);
    if (!mountedRef.current || seq !== copyCaSeqRef.current) return;
    if (copyCaTimerRef.current !== null) {
      window.clearTimeout(copyCaTimerRef.current);
    }
    setCopyCaFeedback({ key, status: ok ? 'copied' : 'failed' });
    copyCaTimerRef.current = window.setTimeout(() => {
      if (mountedRef.current && seq === copyCaSeqRef.current) {
        setCopyCaFeedback(null);
      }
    }, ok ? 1800 : 2600);
    if (ok) {
      setCopyErrorMsg(null);
      setCopyStatusMsg(`已复制 ${cand.symbol} 合约地址: ${cand.token_address}`);
    } else {
      setCopyStatusMsg(null);
      setCopyErrorMsg(`自动复制失败，请手动复制 ${cand.symbol} 合约地址: ${cand.token_address}`);
    }
  };

  const portfolio = radarState?.portfolio;
  const candidates = radarState?.candidates ?? [];
  const heldAddrs = new Set(
    (portfolio?.open_positions ?? []).map((p) => memeAddrKey(p.chain, p.token_address)),
  );

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 12, minWidth: 0 }}>
      {/* Security Disclaimer */}
      <div
        style={{
          background: 'var(--color-CardBg)',
          border: '1px solid var(--color-Line)',
          borderRadius: 16,
          padding: 14,
          display: 'flex',
          flexWrap: 'wrap',
          justifyContent: 'space-between',
          alignItems: 'center',
          gap: 10,
        }}
      >
        <div style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
            <h1 style={{ fontSize: 14, fontWeight: 700, color: 'var(--color-PrimaryText)', margin: 0 }}>
              链上 P 小将 · 枯坐抓金狗雷达（SOL / BSC / Base · 零私钥纯模拟）
            </h1>
            <HelpTip
              label="链上雷达与防貔貅原理"
              text="自动扫描 Solana、BSC、Base 链上刚出现异动的新币（俗称「抓金狗/土狗」），并用 RugCheck 与 GoPlus 自动检查合约是否只能买不能卖（「貔貅盘」）或暗藏高额交易税，再通过虚拟资金演练「模拟买入（冲狗）」与翻倍自动出本。"
            />
          </div>
          <div style={{ fontSize: 12, color: 'var(--color-SecondaryText)', overflowWrap: 'anywhere' }}>
            数据源：DexScreener 公开热门流 + RugCheck (Solana) + GoPlus (EVM) 自动防貔貅/高税审计；不保存钱包私钥、不发起任何真实链上转账，所有「模拟冲狗」（即新币模拟买入）仅在本地安全记账，支持翻倍自动出本（2x 先卖 50% 保本）、4x 阶梯止盈（再卖 25% 落袋）与峰值 ≥ 2.5x 后 30% 回撤移动止损。
          </div>
        </div>
        <button
          type="button"
          className="bn-btn-yellow"
          disabled={scanning}
          onClick={() => void handleScanNow()}
          style={{ padding: '8px 14px', fontWeight: 700, fontSize: 13 }}
        >
          {scanning ? '扫链审计中...' : '立即扫链'}
        </button>
      </div>

      {(() => {
        const displayError =
          copyErrorMsg ??
          errorMsg ??
          (radarState?.last_error
            ? formatUserErrorZh(radarState.last_error, { proxyMode, source: 'onchain' })
            : null);
        if (!displayError) return null;
        const showNetworkAction = Boolean(
          onOpenNetworkSettings && (errorMsg ? errorAllowsNetworkAction : radarState?.last_error),
        );
        return (
          <div
            role="alert"
            style={{
              padding: '8px 12px',
              borderRadius: 6,
              fontSize: 12,
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'space-between',
              gap: 10,
              background: 'rgba(246, 70, 93, 0.12)',
              color: 'var(--color-Sell)',
              border: '1px solid rgba(246, 70, 93, 0.35)',
              overflowWrap: 'anywhere',
              flexWrap: 'wrap',
            }}
          >
            <span>{displayError}</span>
            {((errorMsg && !draftConfig) || scanFailedRetryable || showNetworkAction) && (
              <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap' }}>
                {errorMsg && !draftConfig && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    onClick={() => void loadRadarState()}
                  >
                    重试加载
                  </button>
                )}
                {scanFailedRetryable && errorMsg && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={scanning}
                    onClick={() => void handleScanNow()}
                  >
                    重试扫链
                  </button>
                )}
                {showNetworkAction && (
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
        );
      })()}

      {(copyStatusMsg || statusMsg) && (
        <div
          role="status"
          aria-live="polite"
          style={{
            padding: '8px 12px',
            borderRadius: 6,
            fontSize: 12,
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 10,
            background: 'rgba(14, 203, 129, 0.12)',
            color: 'var(--color-Buy)',
            border: '1px solid rgba(14, 203, 129, 0.35)',
            overflowWrap: 'anywhere',
            flexWrap: 'wrap',
          }}
        >
          <span>{copyStatusMsg ?? statusMsg}</span>
        </div>
      )}

      {/* Config & Paper Account Controls */}
      {!draftConfig ? (
        <section
          style={{
            background: 'var(--color-CardBg)',
            border: '1px solid var(--color-Line)',
            borderRadius: 16,
            padding: 14,
            fontSize: 12,
            color: loadError ? 'var(--color-Sell)' : 'var(--color-SecondaryText)',
          }}
        >
          {loadError
            ? '扫链与模拟盘配置暂不可用，请点击上方「重试加载」。'
            : '正在加载链上扫链筛选与模拟盘配置...'}
        </section>
      ) : (
        <section
          style={{
            background: 'var(--color-CardBg)',
            border: '1px solid var(--color-Line)',
            borderRadius: 16,
            padding: 14,
            display: 'flex',
            flexDirection: 'column',
            gap: 12,
            minWidth: 0,
          }}
        >
          <div style={{ display: 'flex', flexWrap: 'wrap', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}>
            <h2 style={{ fontSize: 14, fontWeight: 700, margin: 0 }}>
              1. 扫链筛选条件与模拟资金管理
            </h2>
            <div className="num" style={{ fontSize: 12, color: 'var(--color-PrimaryYellow)', fontWeight: 700 }}>
              总净值 {portfolio ? formatFixed(portfolio.equity_usdt, 2) : '500.00'} U · 可用{' '}
              {portfolio ? formatFixed(portfolio.cash_usdt, 2) : '500.00'} U · 已实现盈亏{' '}
              {portfolio
                ? `${getSignedDisplayTone(portfolio.realized_pnl_usdt, 2).prefix}${formatFixed(portfolio.realized_pnl_usdt, 2)}`
                : '0.00'}{' '}
              U
            </div>
          </div>

          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 12, fontSize: 12 }}>
            <label style={{ display: 'flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
              <input
                aria-label="开启 30s 后台自动扫链"
                type="checkbox"
                checked={draftConfig.auto_scan_enabled}
                onChange={(e) => {
                  dirtyDraftRef.current = true;
                  setDraftConfig({ ...draftConfig, auto_scan_enabled: e.target.checked });
                }}
                style={{ accentColor: '#FCD535' }}
              />
              <span>30s 后台自动扫链（关闭扫链时已有持仓仍每 30s 独立刷新现价与翻倍/止损风控）</span>
            </label>
            <div style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
              <label style={{ display: 'flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
                <input
                  aria-label="高分过审自动模拟冲狗"
                  type="checkbox"
                  checked={draftConfig.auto_paper_snipe}
                  onChange={(e) => {
                    dirtyDraftRef.current = true;
                    setDraftConfig({ ...draftConfig, auto_paper_snipe: e.target.checked });
                  }}
                  style={{ accentColor: '#FCD535' }}
                />
                <span>高分过审自动模拟冲狗</span>
              </label>
              <HelpTip
                label="高分过审自动模拟买入"
                text="开启后，扫描到综合评分达标且通过合约安全审计的新币时，自动按单笔模拟预算以虚拟资金买入一笔（绝不触碰真实钱包）。"
              />
            </div>
            <label style={{ display: 'flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
              <input
                aria-label="翻倍自动出本"
                type="checkbox"
                checked={draftConfig.double_take_half}
                onChange={(e) => {
                  dirtyDraftRef.current = true;
                  setDraftConfig({ ...draftConfig, double_take_half: e.target.checked });
                }}
                style={{ accentColor: '#FCD535' }}
              />
              <span>翻倍自动出本 (≥2x 卖一半 · 止损上移 1.05x)</span>
            </label>
          </div>

          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
            {CHAIN_OPTIONS.map((ch) => {
              const active = draftConfig.chain === ch.id;
              return (
                <button
                  key={ch.id}
                  type="button"
                  aria-pressed={active}
                  onClick={() => {
                    dirtyDraftRef.current = true;
                    setDraftConfig({ ...draftConfig, chain: ch.id });
                  }}
                  style={{
                    padding: '4px 10px',
                    borderRadius: 4,
                    fontSize: 12,
                    fontWeight: active ? 700 : 500,
                    cursor: 'pointer',
                    background: active ? 'rgba(252, 213, 53, 0.16)' : 'var(--color-Input)',
                    color: active ? 'var(--color-PrimaryYellow)' : 'var(--color-PrimaryText)',
                    border: `1px solid ${active ? 'var(--color-PrimaryYellow)' : 'var(--color-Line)'}`,
                  }}
                >
                  {ch.label}
                </button>
              );
            })}
          </div>

          <div
            className="as-risk-grid"
            style={{
              gridTemplateColumns: 'repeat(auto-fit, minmax(min(100%, 150px), 1fr))',
              alignItems: 'end',
            }}
          >
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
              <span style={{ color: 'var(--color-SecondaryText)' }}>单笔模拟预算 (USDT)</span>
              <input
                aria-label="单笔模拟预算 (USDT)"
                type="text"
                inputMode="decimal"
                maxLength={MEME_NUM_INPUT_MAX_LEN}
                className="num"
                value={numDrafts.budget}
                onChange={(e) => {
                  dirtyDraftRef.current = true;
                  setNumDrafts((p) => ({ ...p, budget: e.target.value }));
                }}
                onBlur={(e) => handleNumDraftBlur('budget', e.relatedTarget)}
                style={{
                  background: 'var(--color-Input)',
                  color: 'var(--color-PrimaryText)',
                  border: '1px solid var(--color-Line)',
                  borderRadius: 4,
                  padding: '6px 8px',
                }}
              />
            </label>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
              <div style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                <label htmlFor="meme-min-liq-input" style={{ color: 'var(--color-SecondaryText)' }}>
                  最低流动性 (USD)
                </label>
                <HelpTip
                  label="最低流动性 (池子深度)"
                  text="指去中心化交易所资金池里的美元总价值。流动性过低时，小额买卖就会导致价格剧烈滑点或无法顺利卖出。"
                />
              </div>
              <input
                id="meme-min-liq-input"
                aria-label="最低流动性 (USD)"
                type="text"
                inputMode="numeric"
                maxLength={MEME_NUM_INPUT_MAX_LEN}
                className="num"
                value={numDrafts.minLiq}
                onChange={(e) => {
                  dirtyDraftRef.current = true;
                  setNumDrafts((p) => ({ ...p, minLiq: e.target.value }));
                }}
                onBlur={(e) => handleNumDraftBlur('minLiq', e.relatedTarget)}
                style={{
                  background: 'var(--color-Input)',
                  color: 'var(--color-PrimaryText)',
                  border: '1px solid var(--color-Line)',
                  borderRadius: 4,
                  padding: '6px 8px',
                }}
              />
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
              <div style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                <label htmlFor="meme-min-fdv-input" style={{ color: 'var(--color-SecondaryText)' }}>
                  最低 FDV (USD)
                </label>
                <HelpTip
                  label="FDV (全稀释估值)"
                  text="按代币最大总供应量 × 当前单价计算的总市值，用于过滤市值过小（流动性脆弱）或过大（缺乏弹性）的候选币。"
                />
              </div>
              <input
                id="meme-min-fdv-input"
                aria-label="最低 FDV (USD)"
                type="text"
                inputMode="numeric"
                maxLength={MEME_NUM_INPUT_MAX_LEN}
                className="num"
                value={numDrafts.minFdv}
                onChange={(e) => {
                  dirtyDraftRef.current = true;
                  setNumDrafts((p) => ({ ...p, minFdv: e.target.value }));
                }}
                onBlur={(e) => handleNumDraftBlur('minFdv', e.relatedTarget)}
                style={{
                  background: 'var(--color-Input)',
                  color: 'var(--color-PrimaryText)',
                  border: '1px solid var(--color-Line)',
                  borderRadius: 4,
                  padding: '6px 8px',
                }}
              />
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
              <div style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                <label htmlFor="meme-max-fdv-input" style={{ color: 'var(--color-SecondaryText)' }}>
                  最高 FDV (USD)
                </label>
                <HelpTip
                  label="最高全稀释估值 (FDV)"
                  text="过滤掉全稀释市值过高的成熟或高估币种（避免接盘高市值回调），配合最低 FDV 锁定早期高弹性区间。"
                />
              </div>
              <input
                id="meme-max-fdv-input"
                aria-label="最高 FDV (USD)"
                type="text"
                inputMode="numeric"
                maxLength={MEME_NUM_INPUT_MAX_LEN}
                className="num"
                value={numDrafts.maxFdv}
                onChange={(e) => {
                  dirtyDraftRef.current = true;
                  setNumDrafts((p) => ({ ...p, maxFdv: e.target.value }));
                }}
                onBlur={(e) => handleNumDraftBlur('maxFdv', e.relatedTarget)}
                style={{
                  background: 'var(--color-Input)',
                  color: 'var(--color-PrimaryText)',
                  border: '1px solid var(--color-Line)',
                  borderRadius: 4,
                  padding: '6px 8px',
                }}
              />
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
              <div style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                <label htmlFor="meme-min-score-input" style={{ color: 'var(--color-SecondaryText)' }}>
                  最低金狗评分 (30–95)
                </label>
                <HelpTip
                  label="综合金狗评分 (0–100)"
                  text="综合池子深度、估值区间、1 小时成交量、买卖比与合约安全审计打出的 0–100 分；80 分以上为高潜候选，未过安全审计会直接禁止模拟买入。"
                />
              </div>
              <input
                id="meme-min-score-input"
                aria-label="最低金狗评分"
                type="text"
                inputMode="numeric"
                maxLength={MEME_NUM_INPUT_MAX_LEN}
                className="num"
                value={numDrafts.minScore}
                onChange={(e) => {
                  dirtyDraftRef.current = true;
                  setNumDrafts((p) => ({ ...p, minScore: e.target.value }));
                }}
                onBlur={(e) => handleNumDraftBlur('minScore', e.relatedTarget)}
                style={{
                  background: 'var(--color-Input)',
                  color: 'var(--color-PrimaryText)',
                  border: '1px solid var(--color-Line)',
                  borderRadius: 4,
                  padding: '6px 8px',
                }}
              />
            </div>

            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
              <span style={{ color: 'var(--color-SecondaryText)' }}>硬止损跌幅 (%)</span>
              <input
                aria-label="硬止损跌幅 (%)"
                type="text"
                inputMode="decimal"
                maxLength={MEME_NUM_INPUT_MAX_LEN}
                className="num"
                value={numDrafts.stopLoss}
                onChange={(e) => {
                  dirtyDraftRef.current = true;
                  setNumDrafts((p) => ({ ...p, stopLoss: e.target.value }));
                }}
                onBlur={(e) => handleNumDraftBlur('stopLoss', e.relatedTarget)}
                style={{
                  background: 'var(--color-Input)',
                  color: 'var(--color-PrimaryText)',
                  border: '1px solid var(--color-Line)',
                  borderRadius: 4,
                  padding: '6px 8px',
                }}
              />
            </label>

            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0 }}>
              <span style={{ color: 'var(--color-SecondaryText)' }}>最大同时持有数 (1–10)</span>
              <input
                aria-label="最大同时持有数"
                type="text"
                inputMode="numeric"
                maxLength={MEME_NUM_INPUT_MAX_LEN}
                className="num"
                value={numDrafts.maxOpen}
                onChange={(e) => {
                  dirtyDraftRef.current = true;
                  setNumDrafts((p) => ({ ...p, maxOpen: e.target.value }));
                }}
                onBlur={(e) => handleNumDraftBlur('maxOpen', e.relatedTarget)}
                style={{
                  background: 'var(--color-Input)',
                  color: 'var(--color-PrimaryText)',
                  border: '1px solid var(--color-Line)',
                  borderRadius: 4,
                  padding: '6px 8px',
                }}
              />
            </label>
          </div>

          <div style={{ display: 'flex', flexWrap: 'wrap', alignItems: 'center', justifyContent: 'space-between', gap: 10 }}>
            <div style={{ display: 'flex', flexWrap: 'wrap', alignItems: 'center', gap: 8 }}>
              <button
                type="button"
                data-meme-action="save"
                className="bn-btn-yellow"
                disabled={saving}
                onPointerDown={() => markPendingAction('save')}
                onMouseDown={() => markPendingAction('save')}
                onClick={() => void handleSaveConfig()}
                style={{ padding: '6px 14px', fontSize: 12, fontWeight: 700 }}
              >
                {saving ? '保存中...' : '保存扫链配置'}
              </button>
              {radarState && radarState.last_scan_ms > 0 && (
                <span className="num" style={{ fontSize: 11, color: 'var(--color-TertiaryText)' }}>
                  最近扫描：{formatTimeZh(radarState.last_scan_ms)}
                </span>
              )}
            </div>

            <div style={{ display: 'flex', flexWrap: 'wrap', alignItems: 'center', gap: 8 }}>
              <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6, maxWidth: '100%' }}>
                <span style={{ color: 'var(--color-SecondaryText)', whiteSpace: 'nowrap', fontSize: 12 }}>
                  模拟盘初始本金
                </span>
                <span className="bn-field num as-reset-capital-field">
                  <input
                    aria-label="链上金狗模拟盘初始资金"
                    type="text"
                    inputMode="decimal"
                    maxLength={MEME_NUM_INPUT_MAX_LEN}
                    value={resetCapInput}
                    onChange={(e) => setResetCapInput(e.target.value)}
                    onBlur={(e) => handleResetCapBlur(e.relatedTarget)}
                    style={{ fontSize: 12 }}
                  />
                  <span style={{ color: 'var(--color-TertiaryText)', fontSize: 11, flexShrink: 0 }}>
                    USDT
                  </span>
                </span>
              </label>
              {confirmReset ? (
                <>
                  <button
                    type="button"
                    data-meme-action="reset"
                    className="bn-tiny-btn"
                    style={{ color: 'var(--color-Sell)', borderColor: 'var(--color-Sell)', fontWeight: 700 }}
                    disabled={resetting}
                    onPointerDown={() => markPendingAction('reset')}
                    onMouseDown={() => markPendingAction('reset')}
                    onClick={() => void handleResetPortfolio()}
                  >
                    {resetting ? '重置中...' : '确认重置模拟盘'}
                  </button>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={resetting}
                    onClick={() => setConfirmReset(false)}
                  >
                    取消
                  </button>
                </>
              ) : (
                <button
                  type="button"
                  data-meme-action="reset"
                  className="bn-tiny-btn"
                  disabled={resetting}
                  onPointerDown={() => markPendingAction('reset')}
                  onMouseDown={() => markPendingAction('reset')}
                  onClick={handleRequestResetPortfolio}
                >
                  {resetting ? '重置中...' : '重置模拟盘'}
                </button>
              )}
            </div>
          </div>
        </section>
      )}

      {/* Candidate Radar Cards */}
      <section
        style={{
          background: 'var(--color-CardBg)',
          border: '1px solid var(--color-Line)',
          borderRadius: 16,
          padding: 14,
          display: 'flex',
          flexDirection: 'column',
          gap: 10,
          minWidth: 0,
        }}
      >
        <div style={{ display: 'flex', flexWrap: 'wrap', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}>
          <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
            <h2 style={{ fontSize: 14, fontWeight: 700, margin: 0 }}>
              2. 链上金狗雷达候选池 ({candidates.length})
            </h2>
            <HelpTip
              label="RugCheck / GoPlus 与貔貅盘"
              text="RugCheck（针对 Solana）和 GoPlus（针对 BSC/Base）是合约安全审计工具，用于识别只能买不能卖的「貔貅盘」、异常高卖出税或危险权限；未通过审计的高危币会自动拦截。"
            />
          </div>
          <span style={{ fontSize: 11, color: 'var(--color-TertiaryText)' }}>
            按 0–100 综合金狗分降序排列 · 高危貔貅盘自动拦截（CA = 代币合约地址）
          </span>
        </div>

        {candidates.length === 0 ? (
          <div
            style={{
              fontSize: 12,
              color: 'var(--color-TertiaryText)',
              padding: '12px 0',
              display: 'flex',
              flexWrap: 'wrap',
              alignItems: 'center',
              justifyContent: 'space-between',
              gap: 10,
            }}
          >
            <span>暂未扫描到候选代币，点击按钮即可抓取 Solana / BSC / Base 公开 DEX 异动新币。</span>
            <button
              type="button"
              className="bn-btn-yellow"
              disabled={scanning}
              onClick={() => void handleScanNow()}
              style={{ padding: '6px 12px', fontSize: 12, fontWeight: 700 }}
            >
              {scanning ? '扫链审计中...' : '开始首次扫链'}
            </button>
          </div>
        ) : (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
            {candidates.map((cand) => {
              const candKey = memeAddrKey(cand.chain, cand.token_address);
              const held = heldAddrs.has(candKey);
              const safeUrl = sanitizeHttpsHref(cand.dex_url);
              const scoreColor = !cand.audit.passed
                ? 'var(--color-Sell)'
                : cand.score >= 80
                  ? 'var(--color-Buy)'
                  : 'var(--color-PrimaryYellow)';
              return (
                <div
                  key={`${cand.chain}-${cand.token_address}`}
                  style={{
                    border: '1px solid var(--color-Line)',
                    borderRadius: 6,
                    padding: 12,
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 8,
                    minWidth: 0,
                  }}
                >
                  <div style={{ display: 'flex', flexWrap: 'wrap', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}>
                    <div style={{ display: 'flex', flexWrap: 'wrap', alignItems: 'center', gap: 8, minWidth: 0 }}>
                      <strong style={{ fontSize: 14, color: 'var(--color-PrimaryText)' }}>
                        {cand.symbol}
                      </strong>
                      <span style={{ fontSize: 12, color: 'var(--color-SecondaryText)' }}>
                        {cand.name}
                      </span>
                      <span className="micro-badge">
                        {formatChainDisplay(cand.chain)}
                      </span>
                      <span
                        className="micro-badge num"
                        style={{
                          fontWeight: 700,
                          color: scoreColor,
                          background: !cand.audit.passed
                            ? 'rgba(246, 70, 93, 0.14)'
                            : 'rgba(252, 213, 53, 0.14)',
                        }}
                      >
                        {cand.score}分 · {cand.grade}
                      </span>
                      <span
                        className="micro-badge"
                        style={{
                          fontWeight: 700,
                          color: cand.audit.passed ? 'var(--color-Buy)' : 'var(--color-Sell)',
                          background: cand.audit.passed
                            ? 'rgba(14, 203, 129, 0.14)'
                            : 'rgba(246, 70, 93, 0.16)',
                        }}
                      >
                        {cand.audit.passed
                          ? `审计安全通过 (${cand.audit.provider})`
                          : `高危拦截 (${cand.audit.provider})`}
                      </span>
                    </div>

                    <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, alignItems: 'center' }}>
                      <button
                        type="button"
                        className="bn-btn-yellow"
                        disabled={!cand.audit.passed || held || busyKey === candKey}
                        onClick={() => void handleSnipe(cand)}
                        style={{
                          padding: '5px 12px',
                          fontSize: 12,
                          fontWeight: 700,
                        }}
                      >
                        {!cand.audit.passed
                          ? '高危禁止冲'
                          : held
                            ? '已在模拟仓'
                            : busyKey === candKey
                              ? '下单中...'
                              : '模拟冲狗'}
                      </button>
                      <button
                        type="button"
                        aria-label={
                          copyCaFeedback?.key === candKey
                            ? copyCaFeedback.status === 'copied'
                              ? `已复制 ${cand.symbol} CA`
                              : `复制 ${cand.symbol} CA 失败`
                            : `复制 ${cand.symbol} CA`
                        }
                        className="bn-tiny-btn"
                        title={
                          copyCaFeedback?.key === candKey && copyCaFeedback.status === 'failed'
                            ? '无法访问剪贴板，请手动选中复制'
                            : `复制 ${cand.symbol} 合约地址`
                        }
                        style={
                          copyCaFeedback?.key === candKey && copyCaFeedback.status === 'failed'
                            ? { color: 'var(--color-Sell)', borderColor: 'var(--color-Sell)' }
                            : copyCaFeedback?.key === candKey && copyCaFeedback.status === 'copied'
                              ? { color: 'var(--color-Buy)', borderColor: 'var(--color-Buy)' }
                              : undefined
                        }
                        onClick={() => void handleCopyCa(cand)}
                      >
                        {copyCaFeedback?.key === candKey
                          ? copyCaFeedback.status === 'copied'
                            ? '已复制'
                            : '复制失败'
                          : '复制 CA'}
                      </button>
                      {safeUrl && (
                        <button
                          type="button"
                          aria-label={`在 DexScreener 查看 ${cand.symbol}`}
                          className="bn-tiny-btn"
                          onClick={() => void handleOpenDex(safeUrl)}
                        >
                          DexScreener ↗
                        </button>
                      )}
                    </div>
                  </div>

                  <div
                    className="num"
                    style={{
                      display: 'flex',
                      flexWrap: 'wrap',
                      gap: 12,
                      fontSize: 11,
                      color: 'var(--color-SecondaryText)',
                    }}
                  >
                    <span>现价 {formatTokenPrice(cand.price_usd)}</span>
                    <span>池子 {formatCompactDollar(cand.liquidity_usd, '$0')}</span>
                    <span>FDV {formatCompactDollar(cand.fdv_usd, '$0')}</span>
                    <span>1h量 {formatCompactDollar(cand.vol_h1_usd, '$0')}</span>
                    <span
                      style={{
                        color: getSignedDisplayTone(cand.price_change_m5_pct, 1).color,
                      }}
                    >
                      5m {formatSignedPct(cand.price_change_m5_pct, 1)}
                    </span>
                    <span
                      style={{
                        color: getSignedDisplayTone(cand.price_change_h1_pct, 1).color,
                      }}
                    >
                      1h {formatSignedPct(cand.price_change_h1_pct, 1)}
                    </span>
                    <span>
                      1h 买/卖 {cand.buys_h1}/{cand.sells_h1}
                    </span>
                    <span>
                      税率 买{formatPct(cand.audit.buy_tax_pct, 1)} / 卖{formatPct(cand.audit.sell_tax_pct, 1)}
                    </span>
                  </div>

                  <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', overflowWrap: 'anywhere' }}>
                    {(cand.audit.risk_flags.length > 0 ? cand.audit.risk_flags : cand.reasons).join(' · ')}
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </section>

      {/* Open Paper Positions & Closed Trades */}
      <section className="as-portfolio-grid">
        <div
          style={{
            background: 'var(--color-CardBg)',
            border: '1px solid var(--color-Line)',
            borderRadius: 16,
            padding: 14,
            minWidth: 0,
          }}
        >
          <h3 style={{ fontSize: 14, fontWeight: 700, margin: '0 0 10px' }}>
            3. 土狗模拟持仓 ({portfolio?.open_positions.length ?? 0})
          </h3>
          {!portfolio || portfolio.open_positions.length === 0 ? (
            <div style={{ fontSize: 12, color: 'var(--color-TertiaryText)' }}>
              暂无模拟持仓，可在上方安全通过的候选币卡片点击「模拟冲狗」。
            </div>
          ) : (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
              {portfolio.open_positions.map((pos) => {
                const buyFactor = Math.max(0.01, 1 - Math.min(99, Math.max(0, pos.buy_tax_pct)) / 100);
                const sellFactor = Math.max(0.01, 1 - Math.min(99, Math.max(0, pos.sell_tax_pct)) / 100);
                const taxAdjEntry = pos.entry_price_usd / Math.max(0.01, buyFactor * sellFactor);
                const hasPeak = Number.isFinite(pos.peak_price_usd) && pos.peak_price_usd > 0;
                const trailingStopActive =
                  pos.doubled_principal_out &&
                  hasPeak &&
                  Number.isFinite(taxAdjEntry) &&
                  taxAdjEntry > 0 &&
                  pos.peak_price_usd >= taxAdjEntry * 2.5;
                return (
                <div
                  key={pos.id}
                  style={{
                    border: '1px solid var(--color-Line)',
                    borderRadius: 6,
                    padding: 10,
                    display: 'flex',
                    flexWrap: 'wrap',
                    justifyContent: 'space-between',
                    alignItems: 'center',
                    gap: 8,
                  }}
                >
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 3, minWidth: 0 }}>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                      <strong style={{ fontSize: 13 }}>{pos.symbol}</strong>
                      <span style={{ fontSize: 11, color: 'var(--color-SecondaryText)' }}>
                        ({formatChainDisplay(pos.chain)})
                      </span>
                      {pos.doubled_principal_out && (
                        <span
                          className="micro-badge"
                          style={{
                            color: 'var(--color-Buy)',
                            background: 'rgba(14, 203, 129, 0.16)',
                            fontWeight: 700,
                          }}
                        >
                          已翻倍出本
                        </span>
                      )}
                      {pos.quad_take_profit_done && (
                        <span
                          className="micro-badge"
                          style={{
                            color: 'var(--color-PrimaryYellow)',
                            background: 'rgba(252, 213, 53, 0.16)',
                            fontWeight: 700,
                          }}
                        >
                          已4x阶梯止盈
                        </span>
                      )}
                      {trailingStopActive && (
                        <span
                          className="micro-badge"
                          title={`峰值 ≥ 2.5x 后按最高价 70%（回撤 30%）动态抬升止损：峰值 ${formatTokenPrice(pos.peak_price_usd)}`}
                          style={{
                            color: 'var(--color-PrimaryYellow)',
                            background: 'rgba(252, 213, 53, 0.12)',
                            fontWeight: 700,
                          }}
                        >
                          移动止损中 (峰值回撤30%)
                        </span>
                      )}
                    </div>
                    <div className="num" style={{ fontSize: 11, color: 'var(--color-SecondaryText)' }}>
                      成本 {formatTokenPrice(pos.entry_price_usd)} · 现价{' '}
                      {formatTokenPrice(pos.current_price_usd)}
                      {hasPeak ? ` · 峰值 ${formatTokenPrice(pos.peak_price_usd)}` : ''} · 止损{' '}
                      {formatTokenPrice(pos.stop_loss_price_usd)} · 投入 {formatFixed(pos.cost_usdt, 2)}U
                    </div>
                  </div>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
                    {(() => {
                      const posTone = getSignedDisplayTone(
                        pos.unrealized_pnl_usdt,
                        2,
                        pos.unrealized_pnl_pct,
                        1,
                      );
                      return (
                        <span
                          className="num"
                          style={{
                            fontSize: 12,
                            fontWeight: 700,
                            color: posTone.color,
                          }}
                        >
                          {isFiniteNumber(pos.unrealized_pnl_usdt)
                            ? `${posTone.prefix}${formatFixed(pos.unrealized_pnl_usdt, 2)}U`
                            : '--'}{' '}
                          ({formatSignedPct(pos.unrealized_pnl_pct, 1)})
                        </span>
                      );
                    })()}
                    <button
                      type="button"
                      aria-label={`立即模拟卖出 ${pos.symbol}`}
                      className="bn-tiny-btn"
                      disabled={busyKey === pos.id}
                      onClick={() => void handleClosePosition(pos.id, pos.symbol)}
                    >
                      {busyKey === pos.id ? '卖出中...' : '立即模拟卖出'}
                    </button>
                  </div>
                </div>
                );
              })}
            </div>
          )}
        </div>

        <div
          style={{
            background: 'var(--color-CardBg)',
            border: '1px solid var(--color-Line)',
            borderRadius: 16,
            padding: 14,
            minWidth: 0,
          }}
        >
          <div style={{ display: 'flex', flexWrap: 'wrap', justifyContent: 'space-between', alignItems: 'center', gap: 6, marginBottom: 10 }}>
            <h3 style={{ fontSize: 14, fontWeight: 700, margin: 0 }}>
              4. 最近模拟冲狗结算 ({portfolio?.closed_trades.length ?? 0})
            </h3>
            {bridge.exportTradeReview && (
              <span style={{ display: 'inline-flex', gap: 4 }}>
                {(['Csv', 'Json'] as TradeReviewExportFormat[]).map((fmt) => (
                  <button
                    key={fmt}
                    type="button"
                    className="bn-tiny-btn"
                    onClick={async () => {
                      try {
                        const res = await bridge.exportTradeReview?.('MemeClosedTrades', fmt);
                        if (!res) return;
                        const ok = triggerTextDownload(res.filename, res.content, res.mime_type);
                        setStatusMsg(
                          ok
                            ? `已导出 ${res.record_count} 条金狗结算账单 (${res.filename})`
                            : '当前环境不支持文件下载',
                        );
                      } catch (err) {
                        showLocalError(formatUserErrorZh(err, { proxyMode }));
                      }
                    }}
                  >
                    导出 {fmt.toUpperCase()}
                  </button>
                ))}
              </span>
            )}
          </div>
          {radarState?.attribution && radarState.attribution.total_trades > 0 && (
            <div
              className="num"
              style={{
                marginBottom: 8,
                padding: '6px 10px',
                borderRadius: 6,
                background: 'var(--color-SecondaryBg)',
                border: '1px solid var(--color-Line)',
                fontSize: 11,
                color: 'var(--color-SecondaryText)',
              }}
            >
              胜率归因：总胜率 {formatPct(radarState.attribution.overall_win_rate_pct, 1)} ·{' '}
              {radarState.attribution.by_close_reason
                .map((b) => `${b.label} ${b.wins}/${b.total_trades}`)
                .join(' · ')}
            </div>
          )}
          {!portfolio || portfolio.closed_trades.length === 0 ? (
            <div style={{ fontSize: 12, color: 'var(--color-TertiaryText)' }}>
              暂无已结算土狗交易。
            </div>
          ) : (
            <div className="bn-table-scroll on-card">
              <table className="bn-tbl num" style={{ fontSize: 11 }}>
              <thead>
                <tr style={{ color: 'var(--color-SecondaryText)' }}>
                  <th style={{ padding: '4px 6px', textAlign: 'left' }}>代币</th>
                  <th className="num-col" style={{ padding: '4px 6px' }}>入场 → 退出</th>
                  <th className="num-col" style={{ padding: '4px 6px' }}>净盈亏</th>
                  <th style={{ padding: '4px 6px', textAlign: 'left' }}>原因</th>
                </tr>
              </thead>
              <tbody>
                {portfolio.closed_trades.slice(0, 12).map((tr) => {
                  const trTone = getSignedDisplayTone(tr.pnl_usdt, 2, tr.pnl_pct, 1);
                  return (
                    <tr key={tr.id} style={{ borderTop: '1px solid var(--color-Line)' }}>
                      <td style={{ padding: '5px 6px', fontWeight: 600 }}>
                        {tr.symbol} ({formatChainDisplay(tr.chain)})
                      </td>
                      <td className="num-col" style={{ padding: '5px 6px' }}>
                        {formatTokenPrice(tr.entry_price_usd)} → {formatTokenPrice(tr.exit_price_usd)}
                      </td>
                      <td
                        className="num-col"
                        style={{
                          padding: '5px 6px',
                          fontWeight: 600,
                          color: trTone.color,
                        }}
                      >
                        {isFiniteNumber(tr.pnl_usdt)
                          ? `${trTone.prefix}${formatFixed(tr.pnl_usdt, 2)}U`
                          : '--'}{' '}
                        ({formatSignedPct(tr.pnl_pct, 1)})
                      </td>
                      <td style={{ padding: '5px 6px', color: 'var(--color-SecondaryText)' }}>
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
      </section>
    </div>
  );
}
