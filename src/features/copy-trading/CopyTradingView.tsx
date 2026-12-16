import { memo, Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import './copyTrading.css';
import { formatUserErrorZh } from '../../bridge/formatZh';
import {
  formatFixed,
  formatLocaleNumber,
  formatPct,
  formatSignedPct,
  isDisplayNonNegative,
  isFiniteNumber,
} from '../../utils/priceFormat';
import { getWindowScrollTop, resetWindowScrollTop, setWindowScrollTop } from '../../utils/scroll';
import type {
  BcmBridge,
  LobbyPage,
  LobbyTraderCard,
  ProxyMode,
  SparklinePoint,
  TraderFullSnapshot,
  WatchedTraderRecord,
  WatchTier,
} from '../../bridge/types';
import { Avatar } from '../../design-system/Avatar';
import { ErrorBoundary } from '../../design-system/ErrorBoundary';
import { HelpTip } from '../../design-system/HelpTip';
import {
  canTriggerGlobalSearchFromTarget,
  handleSearchInputKeyDown,
  handleTablistKeyDown,
  hasBlockingOverlayOpen,
  hasModifierKey,
  hasOpenHelpTip,
  isEditableKeyboardTarget,
  isGlobalSearchShortcut,
  isImeComposing,
  isKeyboardEventInsideSelector,
  tryFocusSearchInput,
} from '../../design-system/a11y';
import { lazyWithRetry } from '../../design-system/lazyWithRetry';
const LazyLeadTraderDetailView = lazyWithRetry(() =>
  import('./LeadTraderDetailView').then((m) => ({ default: m.LeadTraderDetailView })),
);
import {
  formatLeverageSummaryDisplay,
  formatLobbyAum,
  formatTimeRangeZh,
  formatTraderTagEntries,
  snapshotPositionsFetchedAt,
  traderTagColor,
} from './traderDisplay';
import { getLobbySectionTitle, sortLobbyCards } from './lobbySort';

export interface CopyActionRetryPayload {
  kind: 'upsert' | 'remove';
  portfolioId: string;
  record?: WatchedTraderRecord;
}

export interface CopyPersistedActionError {
  id: number;
  tab: 'all' | 'watched';
  message: string;
  retry?: CopyActionRetryPayload;
}

interface CopyTradingProps {
  bridge: BcmBridge;
  watched: WatchedTraderRecord[];
  cachedSnapshots: Record<string, TraderFullSnapshot>;
  cachedLobby?: LobbyPage | null;
  cachedLobbyUpdatedAtMs?: number;
  onCacheLobby?: (page: LobbyPage, isLive?: boolean) => void;
  onRefreshWatched: (list: WatchedTraderRecord[]) => void;
  onCacheSnapshot: (snap: TraderFullSnapshot) => void;
  onActiveTraderChange?: (portfolioId: string | null) => void;
  onSelectTraderForFutures: (portfolioId: string, symbol?: string) => void;
  proxyMode?: ProxyMode;
  cacheEpoch?: number;
  onOpenNetworkSettings?: () => void;
  voicePhoneEnabled?: boolean;
  onOpenNotifySettings?: () => void;
  popupEnabled?: boolean;
  onEnablePopup?: () => void | Promise<void>;
  persistedActionError?: CopyPersistedActionError | null;
  onWatchMutationStart?: () => number;
  onWatchMutationSuccess?: (ticket: number | null, list: WatchedTraderRecord[]) => void;
  onPersistActionError?: (
    ticket: number | null,
    err: Omit<CopyPersistedActionError, 'id'> | null,
  ) => void;
}

function LeadDetailLoadingSkeleton({
  onBack,
  focusOnMount = false,
  backBtnRef: externalBackBtnRef,
  errorText = null,
  isEmptyFallback = false,
  onRetry,
  onOpenNetworkSettings,
}: {
  onBack: () => void;
  focusOnMount?: boolean;
  backBtnRef?: { current: HTMLButtonElement | null };
  errorText?: string | null;
  isEmptyFallback?: boolean;
  onRetry?: () => void;
  onOpenNetworkSettings?: () => void;
}) {
  const internalBackBtnRef = useRef<HTMLButtonElement | null>(null);
  useEffect(() => {
    if (focusOnMount) {
      internalBackBtnRef.current?.focus({ preventScroll: true });
    }
  }, [focusOnMount]);

  return (
    <main className="ct-container">
      <button
        ref={(el) => {
          internalBackBtnRef.current = el;
          if (externalBackBtnRef) {
            externalBackBtnRef.current = el;
          }
        }}
        type="button"
        data-testid="ct-back-to-list"
        className="bn-btn-gray"
        onClick={onBack}
      >
        ← 返回带单列表
      </button>
      {errorText || isEmptyFallback ? (
        <div
          role="alert"
          className="ct-error-banner"
          style={{
            marginTop: 16,
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 10,
            flexWrap: 'wrap',
          }}
        >
          <span>
            {errorText
              ? `获取带单主页失败：${errorText}`
              : '暂未加载到该带单员主页数据，请重试或返回列表'}
          </span>
          <span style={{ display: 'inline-flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
            {onRetry && (
              <button type="button" className="bn-tiny-btn" onClick={onRetry}>
                重试加载
              </button>
            )}
            {onOpenNetworkSettings && (
              <button type="button" className="bn-tiny-btn" onClick={onOpenNetworkSettings}>
                打开免梯网络
              </button>
            )}
          </span>
        </div>
      ) : (
        <>
          <div
            role="status"
            className="ct-loading-banner"
            style={{ marginTop: 16, display: 'flex', alignItems: 'center', gap: 8 }}
          >
            <svg
              className="bn-btn-spinner"
              width="14"
              height="14"
              viewBox="0 0 16 16"
              fill="none"
              aria-hidden="true"
            >
              <circle cx="8" cy="8" r="6" stroke="currentColor" strokeOpacity="0.28" strokeWidth="2" />
              <path d="M14 8a6 6 0 0 0-6-6" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
            </svg>
            <span>正在穿透回放近 60 天成交与历史仓位记录...</span>
          </div>
          <div className="ld-card" style={{ marginTop: 12, display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 16, flexWrap: 'wrap' }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 16, minWidth: 0, maxWidth: '100%' }}>
              <div className="ct-skeleton-line" style={{ width: 64, height: 64, borderRadius: '50%', flexShrink: 0 }} />
              <div style={{ display: 'flex', flexDirection: 'column', gap: 10, minWidth: 0, flex: 1 }}>
                <div className="ct-skeleton-line" style={{ width: 160, maxWidth: '100%', height: 22 }} />
                <div className="ct-skeleton-line" style={{ width: 240, maxWidth: '100%', height: 14 }} />
              </div>
            </div>
            <div style={{ display: 'flex', flexDirection: 'column', gap: 8, minWidth: 0, flex: '0 1 210px', width: '100%', maxWidth: 210 }}>
              <div className="ct-skeleton-line" style={{ width: '100%', maxWidth: 210, height: 34 }} />
              <div className="ct-skeleton-line" style={{ width: '100%', maxWidth: 210, height: 34 }} />
            </div>
          </div>
          <div className="ld-grid">
            <div className="ld-card" style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
              <div className="ct-skeleton-line" style={{ width: 110, height: 20 }} />
              <div className="ct-skeleton-line" style={{ width: '100%', height: 52 }} />
              <div className="ct-skeleton-line" style={{ width: '100%', height: 18 }} />
              <div className="ct-skeleton-line" style={{ width: '100%', height: 18 }} />
              <div className="ct-skeleton-line" style={{ width: '85%', height: 18 }} />
            </div>
            <div className="ld-card" style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
              <div className="ct-skeleton-line" style={{ width: 140, height: 20 }} />
              <div className="ct-skeleton-line" style={{ width: '100%', height: 180 }} />
            </div>
          </div>
        </>
      )}
    </main>
  );
}

const COPY_LOBBY_CACHE_TTL_MS = 30_000;

const PRESET_TRADERS = [
  { id: '5108371059752839168', label: '鎏渊' },
  { id: '5075281354358777856', label: '熬鹰资本' },
  { id: '5220353268400908033', label: '首席操盘手' },
];

function MiniDualSparkline({ points }: { points: SparklinePoint[] }) {
  const finitePoints = points.filter((p) => Number.isFinite(p.value));
  if (finitePoints.length < 2) {
    return <div style={{ width: 92, height: 48, flexShrink: 0 }} />;
  }
  let minV = 0;
  let maxV = 0;
  for (const pt of finitePoints) {
    if (pt.value < minV) minV = pt.value;
    if (pt.value > maxV) maxV = pt.value;
  }
  const span = Math.max(1e-4, maxV - minV);
  const toX = (i: number) => 2 + (i / (finitePoints.length - 1)) * 88;
  const toY = (v: number) => 44 - ((v - minV) / span) * 40;
  const zeroY = toY(0);

  return (
    <svg width="92" height="48" viewBox="0 0 92 48">
      <line x1="0" y1={zeroY} x2="92" y2={zeroY} stroke="var(--color-InputLine)" strokeDasharray="2,2" strokeWidth="1" />
      {finitePoints.slice(0, -1).map((pt, idx) => {
        const nxt = finitePoints[idx + 1];
        const up = (pt.value + nxt.value) / 2 >= 0;
        return (
          <line
            key={idx}
            x1={toX(idx)}
            y1={toY(pt.value)}
            x2={toX(idx + 1)}
            y2={toY(nxt.value)}
            stroke={up ? 'var(--color-Buy)' : 'var(--color-Sell)'}
            strokeWidth="1.8"
          />
        );
      })}
    </svg>
  );
}

export const CopyTradingView = memo(function CopyTradingView({
  bridge,
  watched,
  cachedSnapshots,
  cachedLobby = null,
  cachedLobbyUpdatedAtMs = 0,
  onCacheLobby,
  onRefreshWatched,
  onCacheSnapshot,
  onActiveTraderChange,
  onSelectTraderForFutures,
  proxyMode,
  cacheEpoch = 0,
  onOpenNetworkSettings,
  voicePhoneEnabled,
  onOpenNotifySettings,
  popupEnabled,
  onEnablePopup,
  persistedActionError = null,
  onWatchMutationStart,
  onWatchMutationSuccess,
  onPersistActionError,
}: CopyTradingProps) {
  const proxyModeRef = useRef(proxyMode);
  proxyModeRef.current = proxyMode;
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const onWatchMutationStartRef = useRef(onWatchMutationStart);
  onWatchMutationStartRef.current = onWatchMutationStart;
  const onWatchMutationSuccessRef = useRef(onWatchMutationSuccess);
  onWatchMutationSuccessRef.current = onWatchMutationSuccess;
  const onPersistActionErrorRef = useRef(onPersistActionError);
  onPersistActionErrorRef.current = onPersistActionError;
  const [lobbyTab, setLobbyTab] = useState<'all' | 'watched'>(
    () => persistedActionError?.tab ?? 'all',
  );
  const [timeRange, setTimeRange] = useState('30D');
  const [dataType, setDataType] = useState('PNL');
  const [hideFull, setHideFull] = useState(false);
  const [searchInput, setSearchInput] = useState('');
  const [debouncedNickname, setDebouncedNickname] = useState('');

  const [lobbyState, setLobbyState] = useState<{
    items: LobbyTraderCard[];
    total: number;
    pageNumber: number;
    timeRange: string;
    dataType: string;
    searchQuery: string;
    hideFull: boolean;
    noMorePages: boolean;
  }>({
    items: [],
    total: 0,
    pageNumber: 1,
    timeRange: '30D',
    dataType: 'PNL',
    searchQuery: '',
    hideFull: false,
    noMorePages: false,
  });
  const lobbyStateRef = useRef(lobbyState);
  lobbyStateRef.current = lobbyState;
  const [hasLiveLobbyResult, setHasLiveLobbyResult] = useState(false);
  const [loadingLobby, setLoadingLobby] = useState(false);
  const [loadingMoreLobby, setLoadingMoreLobby] = useState(false);
  const [lobbyError, setLobbyError] = useState<string | null>(null);
  const [watchFeedback, setWatchFeedback] = useState<{
    card: LobbyTraderCard;
    tier: WatchTier;
  } | null>(null);
  const [confirmUnwatchPid, setConfirmUnwatchPid] = useState<string | null>(null);
  const [confirmWatchedTabUnwatchPid, setConfirmWatchedTabUnwatchPid] = useState<string | null>(null);
  const [watchedEmptyInput, setWatchedEmptyInput] = useState('');
  const [watchedEmptyEnterHint, setWatchedEmptyEnterHint] = useState(false);
  const [pollerSyncError, setPollerSyncError] = useState<string | null>(null);
  const unwatchTriggerRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const watchedTabUnwatchTriggerRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const confirmCancelBtnRef = useRef<HTMLButtonElement | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const pendingFocusSearchRef = useRef(false);
  const lobbyTabRef = useRef(lobbyTab);
  lobbyTabRef.current = lobbyTab;
  const watchedTabConfirmCancelBtnRef = useRef<HTMLButtonElement | null>(null);
  const prevConfirmPidRef = useRef<string | null>(null);
  const prevWatchedTabConfirmPidRef = useRef<string | null>(null);
  const restoreUnwatchFocusPidRef = useRef<string | null>(null);
  const restoreWatchedTabUnwatchFocusPidRef = useRef<string | null>(null);

  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detailBoundaryResetSeq, setDetailBoundaryResetSeq] = useState(0);
  const [detailFocusSeq, setDetailFocusSeq] = useState(0);
  const [detailRange, setDetailRange] = useState('30D');
  const [failedDetailRange, setFailedDetailRange] = useState<string | null>(null);
  const [loadingDetail, setLoadingDetail] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [removingPids, setRemovingPids] = useState<Record<string, boolean>>({});
  const [updatingWatchedPids, setUpdatingWatchedPids] = useState<Record<string, boolean>>({});
  const [pendingCardWatchPids, setPendingCardWatchPids] = useState<Record<string, boolean>>({});
  const pendingCardWatchRef = useRef<Set<string>>(new Set());
  const pendingRemoveRef = useRef<Set<string>>(new Set());
  const pendingUpdateRef = useRef<Set<string>>(new Set());
  const [lobbyMutationError, setLobbyMutationError] = useState<{
    message: string;
    retry?: CopyActionRetryPayload;
  } | null>(() =>
    persistedActionError?.tab === 'all'
      ? { message: persistedActionError.message, retry: persistedActionError.retry }
      : null,
  );
  const [watchedActionError, setWatchedActionError] = useState<string | null>(() =>
    persistedActionError?.tab === 'watched' ? persistedActionError.message : null,
  );
  const [watchedActionRetry, setWatchedActionRetry] = useState<CopyActionRetryPayload | null>(() =>
    persistedActionError?.tab === 'watched' ? (persistedActionError.retry ?? null) : null,
  );
  const [retryingAction, setRetryingAction] = useState(false);
  const retryingActionRef = useRef(false);
  const lastAppliedPersistedErrorIdRef = useRef<number | null>(persistedActionError?.id ?? null);
  useEffect(() => {
    if (!persistedActionError) return;
    if (lastAppliedPersistedErrorIdRef.current === persistedActionError.id) return;
    lastAppliedPersistedErrorIdRef.current = persistedActionError.id;
    setLobbyTab(persistedActionError.tab);
    if (persistedActionError.tab === 'all') {
      setLobbyMutationError({
        message: persistedActionError.message,
        retry: persistedActionError.retry,
      });
    } else {
      setWatchedActionError(persistedActionError.message);
      setWatchedActionRetry(persistedActionError.retry ?? null);
    }
  }, [persistedActionError]);
  const lobbyContainerRef = useRef<HTMLDivElement | null>(null);
  const cardDetailBtnRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const cardRootRefs = useRef<Record<string, HTMLDivElement | null>>({});
  const presetBtnRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const watchedDetailBtnRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const quickUnwatchBtnRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const goToAllLobbyBtnRef = useRef<HTMLButtonElement | null>(null);
  const pendingQuickUnwatchIdxRef = useRef<number | null>(null);
  const detailErrorBackBtnRef = useRef<HTMLButtonElement | null>(null);
  const returnToLobbyFocusRef = useRef<{
    pid: string;
    kind: 'card-detail' | 'card' | 'preset' | 'watched' | 'search';
  } | null>(null);
  const pendingRestoreLobbyFocusRef = useRef<boolean>(false);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    void bridge
      .onPollerSyncStatus?.((st) => {
        if (!active || st.source !== 'copy') return;
        if (st.ok) {
          setPollerSyncError(null);
        } else if (st.error) {
          setPollerSyncError(formatUserErrorZh(st.error, { proxyMode: proxyModeRef.current }));
        }
      })
      ?.then((fn) => {
        if (!active) {
          fn();
          return;
        }
        unlisten = fn;
      })
      ?.catch((err) => {
        console.warn('[bcm] CopyTradingView onPollerSyncStatus subscribe failed:', err);
        if (active) {
          setPollerSyncError((prev) =>
            prev ??
            `状态推送订阅失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`,
          );
        }
      });
    return () => {
      active = false;
      unlisten?.();
    };
  }, [bridge]);

  useEffect(() => {
    if (lobbyTab !== 'watched' || pendingQuickUnwatchIdxRef.current === null) return;
    const idx = pendingQuickUnwatchIdxRef.current;
    pendingQuickUnwatchIdxRef.current = null;
    if (watched.length > 0) {
      const targetPid = watched[Math.min(idx, watched.length - 1)].portfolio_id;
      const btn = quickUnwatchBtnRefs.current[targetPid];
      if (btn?.isConnected) {
        btn.focus({ preventScroll: true });
        return;
      }
    }
    if (goToAllLobbyBtnRef.current?.isConnected) {
      goToAllLobbyBtnRef.current.focus({ preventScroll: true });
    } else {
      lobbyContainerRef.current?.focus({ preventScroll: true });
    }
  }, [watched, lobbyTab]);

  useEffect(() => {
    if (confirmUnwatchPid && confirmUnwatchPid !== prevConfirmPidRef.current) {
      confirmCancelBtnRef.current?.focus({ preventScroll: true });
    } else if (!confirmUnwatchPid && restoreUnwatchFocusPidRef.current) {
      const targetPid = restoreUnwatchFocusPidRef.current;
      restoreUnwatchFocusPidRef.current = null;
      const triggerBtn = unwatchTriggerRefs.current[targetPid];
      if (triggerBtn?.isConnected) {
        triggerBtn.focus({ preventScroll: true });
      } else {
        lobbyContainerRef.current?.focus({ preventScroll: true });
      }
    }
    prevConfirmPidRef.current = confirmUnwatchPid;
  }, [confirmUnwatchPid]);

  useEffect(() => {
    if (
      confirmWatchedTabUnwatchPid &&
      confirmWatchedTabUnwatchPid !== prevWatchedTabConfirmPidRef.current
    ) {
      watchedTabConfirmCancelBtnRef.current?.focus();
    } else if (!confirmWatchedTabUnwatchPid && restoreWatchedTabUnwatchFocusPidRef.current) {
      const targetPid = restoreWatchedTabUnwatchFocusPidRef.current;
      restoreWatchedTabUnwatchFocusPidRef.current = null;
      watchedTabUnwatchTriggerRefs.current[targetPid]?.focus();
    }
    prevWatchedTabConfirmPidRef.current = confirmWatchedTabUnwatchPid;
  }, [confirmWatchedTabUnwatchPid]);

  const lobbyReqSeqRef = useRef(0);
  const detailReqSeqRef = useRef(0);
  const watchMutationSeqRef = useRef(0);
  const cachedSnapshotsRef = useRef(cachedSnapshots);
  cachedSnapshotsRef.current = cachedSnapshots;
  const selectedIdRef = useRef<string | null>(selectedId);
  selectedIdRef.current = selectedId;
  const detailRangeRef = useRef(detailRange);
  detailRangeRef.current = detailRange;
  const lobbyScrollYRef = useRef<number>(0);
  const pendingDetailScrollResetRef = useRef<boolean>(false);
  const pendingRestoreScrollYRef = useRef<number | null>(null);
  const onCacheLobbyRef = useRef(onCacheLobby);
  onCacheLobbyRef.current = onCacheLobby;
  const cachedLobbyRef = useRef(cachedLobby);
  cachedLobbyRef.current = cachedLobby;
  const cachedLobbyUpdatedAtMsRef = useRef(cachedLobbyUpdatedAtMs);
  cachedLobbyUpdatedAtMsRef.current = cachedLobbyUpdatedAtMs;
  const onActiveTraderChangeRef = useRef(onActiveTraderChange);
  onActiveTraderChangeRef.current = onActiveTraderChange;
  const prevLobbyQueryKeyRef = useRef<string | null>(null);

  const extractPortfolioIdFromInput = (raw: string): string | null => {
    const trimmed = raw.trim().slice(0, 256);
    if (/^\d{15,}$/.test(trimmed)) return trimmed;
    const urlMatch =
      trimmed.match(/lead-details\/(\d{15,})/i) ??
      trimmed.match(/portfolioId=(\d{15,})/i);
    return urlMatch ? urlMatch[1] : null;
  };
  const getPortfolioInputHint = (raw: string): string | null => {
    const trimmed = raw.trim();
    if (!trimmed || extractPortfolioIdFromInput(trimmed) !== null) return null;
    if (/https?:\/\/|binance\.(?:com|info)|lead-details|portfolioId/i.test(trimmed)) {
      return '未能从输入中识别到有效的带单 Portfolio ID（需包含 /lead-details/数字ID 或 portfolioId=数字ID，通常为 15 位以上纯数字），请核对链接是否完整。';
    }
    if (/^\d{6,14}$/.test(trimmed)) {
      return '检测到较短纯数字：若要直达穿透带单员，请粘贴完整 15 位以上纯数字 Portfolio ID 或币安带单主页链接。';
    }
    return null;
  };

  const trimmedSearch = searchInput.trim().slice(0, 256);
  const directPortfolioId = extractPortfolioIdFromInput(trimmedSearch);
  const isDirectPortfolioId = directPortfolioId !== null;
  const searchFormatHint = getPortfolioInputHint(trimmedSearch);
  const looksLikeUrlInput =
    !isDirectPortfolioId && /https?:\/\/|binance\.(?:com|info)|lead-details|portfolioId/i.test(trimmedSearch);
  const effectiveSearchInput = isDirectPortfolioId || looksLikeUrlInput ? '' : trimmedSearch.slice(0, 64);

  const trimmedWatchedEmptyInput = watchedEmptyInput.trim().slice(0, 256);
  const watchedEmptyPortfolioId = extractPortfolioIdFromInput(trimmedWatchedEmptyInput);
  const watchedEmptyHint = getPortfolioInputHint(trimmedWatchedEmptyInput);

  useEffect(() => {
    if (!effectiveSearchInput) {
      setDebouncedNickname('');
      return;
    }
    const timer = window.setTimeout(() => {
      setDebouncedNickname(effectiveSearchInput);
    }, 250);
    return () => window.clearTimeout(timer);
  }, [effectiveSearchInput]);

  const isDefaultLobbyQuery =
    timeRange === '30D' &&
    dataType === 'PNL' &&
    !hideFull &&
    debouncedNickname === '';

  useEffect(() => {
    if (cachedLobby) return;
    let active = true;
    void bridge
      .getCachedCopyLobby?.()
      ?.then((page) => {
        if (active && page && page.items.length > 0) {
          onCacheLobbyRef.current?.(page, false);
        }
      })
      .catch((err) => {
        console.warn('[bcm] getCachedCopyLobby failed:', err);
      });
    return () => {
      active = false;
    };
  }, [bridge, cachedLobby]);

  const loadMoreSeqRef = useRef(0);
  const loadLobby = useCallback(
    async (force = false) => {
      const reqSeq = ++lobbyReqSeqRef.current;
      loadMoreSeqRef.current += 1;
      setLoadingMoreLobby(false);
      if (!force) {
        setHasLiveLobbyResult(false);
      }
      setLoadingLobby(true);
      setLobbyError(null);
      try {
        const query = {
          page_number: 1,
          page_size: 20,
          time_range: timeRange,
          data_type: dataType,
          nickname: debouncedNickname,
          hide_full: hideFull,
        };
        const page = force
          ? await bridge.queryCopyLobby(query, true)
          : await bridge.queryCopyLobby(query);
        if (reqSeq !== lobbyReqSeqRef.current) return;
        setLobbyState({
          items: page.items,
          total: page.total,
          pageNumber: 1,
          timeRange,
          dataType,
          searchQuery: debouncedNickname,
          hideFull,
          noMorePages: page.items.length === 0,
        });
        setHasLiveLobbyResult(true);
        if (isDefaultLobbyQuery && page.items.length > 0) {
          onCacheLobbyRef.current?.(page, true);
        }
      } catch (err) {
        if (reqSeq !== lobbyReqSeqRef.current) return;
        const cur = lobbyStateRef.current;
        const canPreserveExisting =
          cur.items.length > 0 &&
          cur.timeRange === timeRange &&
          cur.dataType === dataType &&
          cur.searchQuery === debouncedNickname &&
          cur.hideFull === hideFull;
        if (!canPreserveExisting) {
          setHasLiveLobbyResult(false);
          setLobbyState({
            items: [],
            total: 0,
            pageNumber: 1,
            timeRange,
            dataType,
            searchQuery: debouncedNickname,
            hideFull,
            noMorePages: false,
          });
        }
        setLobbyError(formatUserErrorZh(err, { proxyMode: proxyModeRef.current }));
      } finally {
        if (reqSeq === lobbyReqSeqRef.current) {
          setLoadingLobby(false);
        }
      }
    },
    [bridge, timeRange, dataType, hideFull, debouncedNickname, isDefaultLobbyQuery],
  );

  useEffect(() => {
    const curQueryKey = `${timeRange}:${dataType}:${hideFull}:${debouncedNickname}`;
    const isFilterSwitch =
      prevLobbyQueryKeyRef.current !== null && prevLobbyQueryKeyRef.current !== curQueryKey;
    prevLobbyQueryKeyRef.current = curQueryKey;
    setLoadingMoreLobby(false);
    const warmCached = cachedLobbyRef.current;
    const warmUpdatedAt = cachedLobbyUpdatedAtMsRef.current;
    if (!isFilterSwitch && isDefaultLobbyQuery && warmCached && warmCached.items.length > 0) {
      setLobbyState({
        items: warmCached.items,
        total: warmCached.total,
        pageNumber: Math.max(1, Math.ceil(warmCached.items.length / 20)),
        timeRange,
        dataType,
        searchQuery: debouncedNickname,
        hideFull,
        noMorePages: false,
      });
      if (warmUpdatedAt > 0 && Date.now() - warmUpdatedAt < COPY_LOBBY_CACHE_TTL_MS) {
        setHasLiveLobbyResult(true);
        setLoadingLobby(false);
        setLobbyError(null);
        return () => {
          lobbyReqSeqRef.current += 1;
          setLoadingMoreLobby(false);
        };
      }
    } else {
      setLobbyState({
        items: [],
        total: 0,
        pageNumber: 1,
        timeRange,
        dataType,
        searchQuery: debouncedNickname,
        hideFull,
        noMorePages: false,
      });
    }
    setHasLiveLobbyResult(false);
    void loadLobby(false);
    return () => {
      lobbyReqSeqRef.current += 1;
      loadMoreSeqRef.current += 1;
      setLoadingMoreLobby(false);
    };
  }, [loadLobby, timeRange, dataType, hideFull, debouncedNickname, isDefaultLobbyQuery]);

  const handleLoadMoreLobby = async () => {
    if (loadingLobby || loadingMoreLobby) return;
    const reqSeq = lobbyReqSeqRef.current;
    const loadMoreSeq = ++loadMoreSeqRef.current;
    const nextPage = lobbyState.pageNumber + 1;
    setLoadingMoreLobby(true);
    setLobbyError(null);
    try {
      const page = await bridge.queryCopyLobby({
        page_number: nextPage,
        page_size: 20,
        time_range: timeRange,
        data_type: dataType,
        nickname: debouncedNickname,
        hide_full: hideFull,
      });
      if (reqSeq !== lobbyReqSeqRef.current || loadMoreSeq !== loadMoreSeqRef.current) return;
      const curSnapshot = lobbyStateRef.current;
      const seenBefore = new Set(curSnapshot.items.map((it) => it.portfolio_id));
      const nextMerged = [...curSnapshot.items];
      let addedNew = 0;
      for (const it of page.items) {
        if (!seenBefore.has(it.portfolio_id)) {
          seenBefore.add(it.portfolio_id);
          nextMerged.push(it);
          addedNew += 1;
        }
      }
      const exhausted = page.items.length === 0 || addedNew === 0;
      setLobbyState((prev) => {
        if (
          prev.timeRange !== timeRange ||
          prev.dataType !== dataType ||
          prev.searchQuery !== debouncedNickname ||
          prev.hideFull !== hideFull
        ) {
          return prev;
        }
        const seen = new Set(prev.items.map((it) => it.portfolio_id));
        const merged = [...prev.items];
        let added = 0;
        for (const it of page.items) {
          if (!seen.has(it.portfolio_id)) {
            seen.add(it.portfolio_id);
            merged.push(it);
            added += 1;
          }
        }
        return {
          ...prev,
          items: merged,
          total: page.total,
          pageNumber: nextPage,
          noMorePages: page.items.length === 0 || added === 0,
        };
      });
      if (!exhausted && isDefaultLobbyQuery && nextMerged.length > 0) {
        onCacheLobbyRef.current?.({ total: page.total, items: nextMerged }, true);
      }
    } catch (err) {
      if (reqSeq !== lobbyReqSeqRef.current || loadMoreSeq !== loadMoreSeqRef.current) return;
      setLobbyError(formatUserErrorZh(err, { proxyMode: proxyModeRef.current }));
    } finally {
      if (loadMoreSeq === loadMoreSeqRef.current) {
        setLoadingMoreLobby(false);
      }
    }
  };

  useEffect(() => {
    return () => {
      detailReqSeqRef.current += 1;
      onActiveTraderChangeRef.current?.(null);
    };
  }, []);

  const handleBackToLobby = () => {
    // Invalidate any in-flight detail fetch so stale responses cannot mutate lobby/next detail state.
    detailReqSeqRef.current += 1;
    pendingDetailScrollResetRef.current = false;
    pendingRestoreScrollYRef.current = lobbyScrollYRef.current;
    lobbyScrollYRef.current = 0;
    pendingRestoreLobbyFocusRef.current = true;
    onActiveTraderChangeRef.current?.(null);
    setSelectedId(null);
    setDetailRange('30D');
    setFailedDetailRange(null);
    setLoadingDetail(false);
    setDetailError(null);
  };
  const handleBackToLobbyRef = useRef(handleBackToLobby);
  handleBackToLobbyRef.current = handleBackToLobby;

  useEffect(() => {
    if (!pendingFocusSearchRef.current || lobbyTab !== 'all' || selectedId !== null) return;
    pendingFocusSearchRef.current = false;
    searchInputRef.current?.focus();
    searchInputRef.current?.select();
  }, [lobbyTab, selectedId]);

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onCaptureEscape = (ev: KeyboardEvent) => {
      if (
        ev.defaultPrevented ||
        isImeComposing(ev) ||
        hasBlockingOverlayOpen() ||
        hasOpenHelpTip() ||
        isKeyboardEventInsideSelector(ev, '.bn-signal-toast') ||
        isKeyboardEventInsideSelector(ev, '[data-inline-confirm]')
      ) {
        return;
      }
      const isBackKey =
        (ev.key === 'Escape' && !hasModifierKey(ev)) ||
        (ev.key === 'ArrowLeft' && ev.altKey && !ev.ctrlKey && !ev.metaKey && !ev.shiftKey);
      if (
        isBackKey &&
        selectedIdRef.current !== null &&
        !isEditableKeyboardTarget(ev.target as Element | null)
      ) {
        ev.preventDefault();
        ev.stopPropagation();
        ev.stopImmediatePropagation?.();
        handleBackToLobbyRef.current();
      }
    };
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.defaultPrevented || isImeComposing(ev) || hasBlockingOverlayOpen()) return;
      if (selectedIdRef.current !== null) {
        return;
      }
      if (lobbyTabRef.current === 'watched' && isGlobalSearchShortcut(ev)) {
        if (canTriggerGlobalSearchFromTarget(ev.target as Element | null)) {
          ev.preventDefault();
          pendingFocusSearchRef.current = true;
          setLobbyTab('all');
        }
        return;
      }
      tryFocusSearchInput(ev, searchInputRef.current);
    };
    window.addEventListener('keydown', onCaptureEscape, true);
    window.addEventListener('keydown', onKeyDown);
    return () => {
      window.removeEventListener('keydown', onCaptureEscape, true);
      window.removeEventListener('keydown', onKeyDown);
    };
  }, []);

  const openTraderDetail = async (
    portfolioId: string,
    range = '30D',
    focusKind: 'card-detail' | 'card' | 'preset' | 'watched' | 'search' = 'card-detail',
  ) => {
    const seq = ++detailReqSeqRef.current;
    if (selectedIdRef.current !== portfolioId) {
      if (selectedIdRef.current === null) {
        lobbyScrollYRef.current = getWindowScrollTop();
        returnToLobbyFocusRef.current = { pid: portfolioId, kind: focusKind };
        pendingRestoreLobbyFocusRef.current = false;
        restoreUnwatchFocusPidRef.current = null;
        setConfirmUnwatchPid(null);
      }
      setDetailFocusSeq((n) => n + 1);
      pendingRestoreScrollYRef.current = null;
      pendingDetailScrollResetRef.current = true;
    }
    onActiveTraderChangeRef.current?.(portfolioId);
    setWatchedActionError(null);
    setSelectedId(portfolioId);
    setDetailRange(range);
    setFailedDetailRange(null);
    setLoadingDetail(true);
    setDetailError(null);
    try {
      const snap = await bridge.getTraderSnapshot(portfolioId, range);
      if (seq !== detailReqSeqRef.current) return;
      setFailedDetailRange(null);
      const existingBeforeMerge = cachedSnapshotsRef.current[portfolioId];
      onCacheSnapshot(snap);
      if (
        existingBeforeMerge &&
        snapshotPositionsFetchedAt(snap) < snapshotPositionsFetchedAt(existingBeforeMerge) &&
        (snap.status === 'Closed' || existingBeforeMerge.status === 'Closed')
      ) {
        if (existingBeforeMerge.time_range) {
          setDetailRange(existingBeforeMerge.time_range);
        }
      } else if (snap.time_range && snap.time_range !== range) {
        setDetailRange(snap.time_range);
      }
    } catch (err) {
      if (seq !== detailReqSeqRef.current) return;
      const cached = cachedSnapshotsRef.current[portfolioId];
      if (cached && cached.time_range && cached.time_range !== range) {
        setDetailRange(cached.time_range);
        setFailedDetailRange(range);
      } else {
        setFailedDetailRange(null);
      }
      setDetailError(formatUserErrorZh(err, { proxyMode: proxyModeRef.current }));
    } finally {
      if (seq === detailReqSeqRef.current) {
        setLoadingDetail(false);
      }
    }
  };

  const prevCacheEpochRef = useRef(cacheEpoch);
  useEffect(() => {
    if (prevCacheEpochRef.current === cacheEpoch) return;
    prevCacheEpochRef.current = cacheEpoch;
    setLobbyError(null);
    setDetailError(null);
    setPollerSyncError(null);
    setWatchedActionError(null);
    void loadLobby(true);
    const activeId = selectedIdRef.current;
    if (activeId) {
      void openTraderDetail(activeId, detailRangeRef.current);
    }
  }, [cacheEpoch, loadLobby]);

  useLayoutEffect(() => {
    if (selectedId !== null) {
      if (pendingDetailScrollResetRef.current) {
        pendingDetailScrollResetRef.current = false;
        resetWindowScrollTop();
      }
      return;
    }
    const savedY = pendingRestoreScrollYRef.current;
    if (savedY !== null) {
      pendingRestoreScrollYRef.current = null;
      setWindowScrollTop(savedY);
    }
    if (pendingRestoreLobbyFocusRef.current) {
      pendingRestoreLobbyFocusRef.current = false;
      const target = returnToLobbyFocusRef.current;
      returnToLobbyFocusRef.current = null;
      if (target) {
        const el =
          (target.kind === 'preset'
            ? presetBtnRefs.current[target.pid]
            : target.kind === 'watched'
              ? watchedDetailBtnRefs.current[target.pid]
              : target.kind === 'search'
                ? searchInputRef.current
                : target.kind === 'card'
                  ? cardDetailBtnRefs.current[target.pid]
                  : cardDetailBtnRefs.current[target.pid]) ??
          cardDetailBtnRefs.current[target.pid] ??
          cardRootRefs.current[target.pid] ??
          presetBtnRefs.current[target.pid] ??
          lobbyContainerRef.current;
        if (el?.isConnected) {
          el.focus({ preventScroll: true });
        }
      }
    }
  }, [selectedId]);

  useEffect(() => {
    if (selectedId && detailError && !cachedSnapshots[selectedId] && detailFocusSeq > 0) {
      detailErrorBackBtnRef.current?.focus({ preventScroll: true });
    }
  }, [selectedId, detailError, cachedSnapshots, detailFocusSeq]);

  const displayedItems = hasLiveLobbyResult
    ? lobbyState.items
    : !hasLiveLobbyResult && isDefaultLobbyQuery && cachedLobby && cachedLobby.items.length > 0
      ? cachedLobby.items
      : [];
  const displayTimeRange = hasLiveLobbyResult ? lobbyState.timeRange : timeRange;
  const displayDataType = hasLiveLobbyResult ? lobbyState.dataType : dataType;
  const displaySearchQuery = hasLiveLobbyResult ? lobbyState.searchQuery : debouncedNickname;
  const sectionTitle = getLobbySectionTitle(
    displayDataType,
    displayTimeRange,
    displaySearchQuery,
  );
  const sortedCards = useMemo(
    () => sortLobbyCards(displayedItems, displayDataType),
    [displayedItems, displayDataType],
  );
  const watchedByPortfolioId = useMemo(
    () => new Map(watched.map((w) => [w.portfolio_id, w])),
    [watched],
  );
  const hasMoreLobby =
    hasLiveLobbyResult && !lobbyState.noMorePages && lobbyState.total > lobbyState.items.length;

  const isPidMutating = (pid: string) =>
    pendingCardWatchRef.current.has(pid) ||
    pendingUpdateRef.current.has(pid) ||
    pendingRemoveRef.current.has(pid);

  const commitWatchedMutationSuccess = (
    ticket: number | null,
    mutSeq: number,
    nextList: WatchedTraderRecord[],
  ) => {
    if (mutSeq !== watchMutationSeqRef.current) return;
    if (onWatchMutationSuccessRef.current) {
      onWatchMutationSuccessRef.current(ticket, nextList);
      return;
    }
    onPersistActionErrorRef.current?.(ticket, null);
    onRefreshWatched(nextList);
  };

  const reportWatchMutationError = (
    tab: 'all' | 'watched',
    ticket: number | null,
    msg: string,
    retry: CopyActionRetryPayload,
  ) => {
    if (mountedRef.current) {
      if (tab === 'all') {
        setLobbyMutationError({ message: msg, retry });
      } else {
        setWatchedActionError(msg);
        setWatchedActionRetry(retry);
      }
    } else {
      onPersistActionErrorRef.current?.(ticket, { tab, message: msg, retry });
    }
  };

  if (selectedId) {
    const activeSnap = cachedSnapshots[selectedId];
    const watchedRec = watched.find((w) => w.portfolio_id === selectedId);

    if (!activeSnap) {
      return (
        <LeadDetailLoadingSkeleton
          onBack={handleBackToLobby}
          focusOnMount={detailFocusSeq > 0}
          backBtnRef={detailErrorBackBtnRef}
          errorText={!loadingDetail ? detailError : null}
          isEmptyFallback={!loadingDetail && !detailError}
          onRetry={() => void openTraderDetail(selectedId, detailRange)}
          onOpenNetworkSettings={onOpenNetworkSettings}
        />
      );
    }

    return (
      <>
        {detailError && (
          <div
            role="alert"
            style={{
              maxWidth: 1248,
              margin: '12px auto 0',
              padding: '8px 14px',
              borderRadius: 8,
              background: 'var(--color-DepthSellBg)',
              border: '1px solid var(--color-Sell)',
              color: 'var(--color-Sell)',
              fontSize: 12,
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'space-between',
              gap: 10,
              flexWrap: 'wrap',
            }}
          >
            <span>切换周期刷新失败：{detailError}</span>
            <span style={{ display: 'inline-flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
              <button
                type="button"
                className="bn-tiny-btn"
                disabled={loadingDetail}
                onClick={() => void openTraderDetail(selectedId, failedDetailRange ?? detailRange)}
              >
                重试刷新
              </button>
              {onOpenNetworkSettings && (
                <button
                  type="button"
                  className="bn-tiny-btn"
                  onClick={onOpenNetworkSettings}
                >
                  打开免梯网络
                </button>
              )}
            </span>
          </div>
        )}
        <ErrorBoundary
          scope="page"
          pageLabel="带单员详情面板"
          resetKey={`${selectedId}:${detailBoundaryResetSeq}`}
          cacheKeys={[]}
          onReset={() => setDetailBoundaryResetSeq((n) => n + 1)}
          onBackHome={handleBackToLobby}
          backLabel="返回带单列表"
        >
          <Suspense
            fallback={
              <div
                ref={(el) => {
                  if (el && detailFocusSeq > 0) {
                    el.focus({ preventScroll: true });
                  }
                }}
                tabIndex={-1}
                className="ct-container"
                style={{ color: 'var(--color-SecondaryText)', fontSize: 13, outline: 'none' }}
              >
                正在加载带单员详情面板...
              </div>
            }
          >
            <LazyLeadTraderDetailView
              snapshot={activeSnap}
              timeRange={detailRange}
              loadingTimeRange={loadingDetail && Boolean(activeSnap.time_range && activeSnap.time_range !== detailRange)}
              onChangeTimeRange={(nextRange) => {
                void openTraderDetail(selectedId, nextRange);
              }}
              watchedRecord={watchedRec}
              proxyMode={proxyMode}
              voicePhoneEnabled={voicePhoneEnabled}
              onOpenNotifySettings={onOpenNotifySettings}
              onUpsertWatch={async (tier: WatchTier, phoneEnabled: boolean) => {
                const mutSeq = ++watchMutationSeqRef.current;
                const ticket = onWatchMutationStartRef.current
                  ? onWatchMutationStartRef.current()
                  : null;
                const record: WatchedTraderRecord = {
                  portfolio_id: activeSnap.portfolio_id,
                  nickname: activeSnap.nickname,
                  avatar_url: activeSnap.avatar_url,
                  tier,
                  alerts_enabled: true,
                  phone_call_enabled: phoneEnabled,
                  added_at_ms: watchedRec?.added_at_ms ?? Date.now(),
                };
                try {
                  const nextList = await bridge.upsertWatchedTrader(record);
                  commitWatchedMutationSuccess(ticket, mutSeq, nextList);
                } catch (err) {
                  const msg = formatUserErrorZh(err, { proxyMode: proxyModeRef.current });
                  const retry: CopyActionRetryPayload = {
                    kind: 'upsert',
                    portfolioId: activeSnap.portfolio_id,
                    record,
                  };
                  if (!mountedRef.current) {
                    onPersistActionErrorRef.current?.(ticket, {
                      tab: lobbyTabRef.current,
                      message: msg,
                      retry,
                    });
                  } else if (selectedIdRef.current !== activeSnap.portfolio_id) {
                    reportWatchMutationError(lobbyTabRef.current, ticket, msg, retry);
                  }
                  throw new Error(msg);
                }
              }}
              onRemoveWatch={async () => {
                const mutSeq = ++watchMutationSeqRef.current;
                const ticket = onWatchMutationStartRef.current
                  ? onWatchMutationStartRef.current()
                  : null;
                try {
                  const nextList = await bridge.removeWatchedTrader(activeSnap.portfolio_id);
                  commitWatchedMutationSuccess(ticket, mutSeq, nextList);
                } catch (err) {
                  const msg = formatUserErrorZh(err, { proxyMode: proxyModeRef.current });
                  const retry: CopyActionRetryPayload = {
                    kind: 'remove',
                    portfolioId: activeSnap.portfolio_id,
                  };
                  if (!mountedRef.current) {
                    onPersistActionErrorRef.current?.(ticket, {
                      tab: lobbyTabRef.current,
                      message: msg,
                      retry,
                    });
                  } else if (selectedIdRef.current !== activeSnap.portfolio_id) {
                    reportWatchMutationError(lobbyTabRef.current, ticket, msg, retry);
                  }
                  throw new Error(msg);
                }
              }}
              onBack={handleBackToLobby}
              onJumpToFuturesChart={(sym) => onSelectTraderForFutures(activeSnap.portfolio_id, sym)}
              focusBackSeq={detailFocusSeq}
            />
          </Suspense>
        </ErrorBoundary>
      </>
    );
  }

  const handleRetryWatchedMutation = async (retry: CopyActionRetryPayload) => {
    if (retryingActionRef.current || isPidMutating(retry.portfolioId)) {
      return;
    }
    retryingActionRef.current = true;
    setRetryingAction(true);
    const ticket = onWatchMutationStartRef.current ? onWatchMutationStartRef.current() : null;
    const mutSeq = ++watchMutationSeqRef.current;
    const activeTab = lobbyTabRef.current;
    try {
      const nextList =
        retry.kind === 'upsert' && retry.record
          ? await bridge.upsertWatchedTrader(retry.record)
          : await bridge.removeWatchedTrader(retry.portfolioId);
      commitWatchedMutationSuccess(ticket, mutSeq, nextList);
      if (mountedRef.current) {
        setLobbyMutationError(null);
        setWatchedActionError(null);
        setWatchedActionRetry(null);
      }
    } catch (err) {
      const msg = formatUserErrorZh(err, { proxyMode: proxyModeRef.current });
      reportWatchMutationError(activeTab, ticket, msg, retry);
    } finally {
      retryingActionRef.current = false;
      if (mountedRef.current) {
        setRetryingAction(false);
      }
    }
  };

  const handleConfirmUnwatch = async (portfolioId: string) => {
    if (isPidMutating(portfolioId)) {
      return;
    }
    pendingCardWatchRef.current.add(portfolioId);
    setPendingCardWatchPids((prev) => ({ ...prev, [portfolioId]: true }));
    setLobbyError(null);
    setLobbyMutationError(null);
    const mutSeq = ++watchMutationSeqRef.current;
    const ticket = onWatchMutationStartRef.current ? onWatchMutationStartRef.current() : null;
    try {
      const nextList = await bridge.removeWatchedTrader(portfolioId);
      commitWatchedMutationSuccess(ticket, mutSeq, nextList);
      if (mountedRef.current) {
        restoreUnwatchFocusPidRef.current = portfolioId;
        setConfirmUnwatchPid((prev) => (prev === portfolioId ? null : prev));
        setWatchFeedback((prev) => (prev?.card.portfolio_id === portfolioId ? null : prev));
      }
    } catch (err) {
      const msg = formatUserErrorZh(err, { proxyMode: proxyModeRef.current });
      reportWatchMutationError('all', ticket, msg, { kind: 'remove', portfolioId });
    } finally {
      pendingCardWatchRef.current.delete(portfolioId);
      if (mountedRef.current) {
        setPendingCardWatchPids((prev) => {
          const next = { ...prev };
          delete next[portfolioId];
          return next;
        });
      }
    }
  };

  const handleToggleCardWatch = async (
    card: LobbyTraderCard,
    isWatched: boolean,
    overrideTier?: WatchTier,
  ) => {
    if (isWatched && !overrideTier) {
      setConfirmUnwatchPid(card.portfolio_id);
      return;
    }
    if (isPidMutating(card.portfolio_id)) {
      return;
    }
    pendingCardWatchRef.current.add(card.portfolio_id);
    setPendingCardWatchPids((prev) => ({ ...prev, [card.portfolio_id]: true }));
    setLobbyError(null);
    setLobbyMutationError(null);
    const existing = watched.find((w) => w.portfolio_id === card.portfolio_id);
    const tier: WatchTier = overrideTier ?? 'StandardSilent';
    const nextPhoneEnabled =
      overrideTier === 'VipSubSecond'
        ? true
        : (existing?.phone_call_enabled ?? false);
    const record: WatchedTraderRecord = {
      portfolio_id: card.portfolio_id,
      nickname: card.nickname,
      avatar_url: card.avatar_url,
      tier,
      alerts_enabled: existing?.alerts_enabled ?? true,
      phone_call_enabled: nextPhoneEnabled,
      added_at_ms: existing?.added_at_ms ?? Date.now(),
    };
    const mutSeq = ++watchMutationSeqRef.current;
    const ticket = onWatchMutationStartRef.current ? onWatchMutationStartRef.current() : null;
    try {
      const nextList = await bridge.upsertWatchedTrader(record);
      commitWatchedMutationSuccess(ticket, mutSeq, nextList);
      if (mountedRef.current) {
        setConfirmUnwatchPid(null);
        setWatchFeedback({ card, tier });
      }
    } catch (err) {
      const msg = formatUserErrorZh(err, { proxyMode: proxyModeRef.current });
      reportWatchMutationError('all', ticket, msg, {
        kind: 'upsert',
        portfolioId: card.portfolio_id,
        record,
      });
    } finally {
      pendingCardWatchRef.current.delete(card.portfolio_id);
      if (mountedRef.current) {
        setPendingCardWatchPids((prev) => {
          const next = { ...prev };
          delete next[card.portfolio_id];
          return next;
        });
      }
    }
  };

  const handleInlineUpdateWatch = async (
    record: WatchedTraderRecord,
    patch: Partial<Pick<WatchedTraderRecord, 'tier' | 'phone_call_enabled'>>,
  ) => {
    const pid = record.portfolio_id;
    if (isPidMutating(pid)) {
      return;
    }
    pendingUpdateRef.current.add(pid);
    setUpdatingWatchedPids((prev) => ({ ...prev, [pid]: true }));
    setWatchedActionError(null);
    setWatchedActionRetry(null);
    const nextRecord: WatchedTraderRecord = { ...record, ...patch };
    const mutSeq = ++watchMutationSeqRef.current;
    const ticket = onWatchMutationStartRef.current ? onWatchMutationStartRef.current() : null;
    try {
      const nextList = await bridge.upsertWatchedTrader(nextRecord);
      if (!pendingRemoveRef.current.has(pid)) {
        commitWatchedMutationSuccess(ticket, mutSeq, nextList);
      }
    } catch (err) {
      const msg = formatUserErrorZh(err, { proxyMode: proxyModeRef.current });
      reportWatchMutationError('watched', ticket, msg, {
        kind: 'upsert',
        portfolioId: pid,
        record: nextRecord,
      });
    } finally {
      pendingUpdateRef.current.delete(pid);
      if (mountedRef.current) {
        setUpdatingWatchedPids((prev) => {
          const next = { ...prev };
          delete next[pid];
          return next;
        });
      }
    }
  };

  const handleQuickUnwatch = async (portfolioId: string) => {
    if (isPidMutating(portfolioId)) {
      return;
    }
    const removeIdx = watched.findIndex((w) => w.portfolio_id === portfolioId);
    pendingRemoveRef.current.add(portfolioId);
    setRemovingPids((prev) => ({ ...prev, [portfolioId]: true }));
    setWatchedActionError(null);
    setWatchedActionRetry(null);
    pendingQuickUnwatchIdxRef.current = removeIdx >= 0 ? removeIdx : 0;
    const mutSeq = ++watchMutationSeqRef.current;
    const ticket = onWatchMutationStartRef.current ? onWatchMutationStartRef.current() : null;
    try {
      const nextList = await bridge.removeWatchedTrader(portfolioId);
      commitWatchedMutationSuccess(ticket, mutSeq, nextList);
      if (mountedRef.current) {
        setConfirmWatchedTabUnwatchPid((prev) => (prev === portfolioId ? null : prev));
      }
    } catch (err) {
      pendingQuickUnwatchIdxRef.current = null;
      const msg = formatUserErrorZh(err, { proxyMode: proxyModeRef.current });
      reportWatchMutationError('watched', ticket, msg, { kind: 'remove', portfolioId });
    } finally {
      pendingRemoveRef.current.delete(portfolioId);
      if (mountedRef.current) {
        setRemovingPids((prev) => {
          const next = { ...prev };
          delete next[portfolioId];
          return next;
        });
      }
    }
  };

  const renderTraderCard = (card: LobbyTraderCard, cardTimeRange: string) => {
    const isWatched = watchedByPortfolioId.has(card.portfolio_id);
    const localizedTags = formatTraderTagEntries(card.tags);
    const roiText = formatSignedPct(card.roi, 2);
    const pnlPositive = isDisplayNonNegative(card.pnl, 0);
    const pnlText = isFiniteNumber(card.pnl)
      ? `${pnlPositive ? '+' : ''}${formatLocaleNumber(card.pnl, { maximumFractionDigits: 0 })} USDT`
      : '--';
    const aumText = formatLobbyAum(card.aum);
    const mddText = formatPct(card.mdd, 1);
    return (
      <div
        key={card.portfolio_id}
        ref={(el) => {
          if (el) {
            cardRootRefs.current[card.portfolio_id] = el;
          } else {
            delete cardRootRefs.current[card.portfolio_id];
          }
        }}
        className="ct-card"
        style={{ cursor: 'pointer' }}
        onClick={() => void openTraderDetail(card.portfolio_id, '30D', 'card')}
      >
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'flex-start' }}>
          <div style={{ display: 'flex', gap: 10, alignItems: 'center', minWidth: 0, flex: 1 }}>
            <Avatar name={card.nickname} url={card.avatar_url} size={44} borderWidth={1.5} />
            <div style={{ minWidth: 0, flex: 1 }}>
              <div style={{ fontSize: 15, fontWeight: 700, overflowWrap: 'anywhere' }}>{card.nickname}</div>
              <div
                style={{
                  color: 'var(--color-TertiaryText)',
                  fontSize: 11,
                  marginTop: 2,
                  display: 'flex',
                  alignItems: 'center',
                  gap: 4,
                }}
              >
                <svg width="12" height="12" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                  <path d="M16 11c1.66 0 2.99-1.34 2.99-3S17.66 5 16 5s-3 1.34-3 3 1.34 3 3 3zm-8 0c1.66 0 2.99-1.34 2.99-3S9.66 5 8 5 5 6.34 5 8s1.34 3 3 3zm0 2c-2.33 0-7 1.17-7 3.5V19h14v-2.5c0-2.33-4.67-3.5-7-3.5z" />
                </svg>
                <span>
                  {card.current_copy_count}/{card.max_copy_count}
                </span>
                {isWatched && (
                  <span style={{ color: 'var(--color-PrimaryYellow)', marginLeft: 4 }}>
                    ● 监控中
                  </span>
                )}
              </div>
            </div>
          </div>
        </div>

        <div
          className="ct-card-tags"
          aria-hidden={localizedTags.length === 0 || undefined}
        >
          {localizedTags.map((tag) => (
            <span
              key={tag.label}
              className="micro-badge"
              title={tag.title}
              style={
                traderTagColor(tag.tone)
                  ? { color: traderTagColor(tag.tone) }
                  : undefined
              }
            >
              {tag.label}
            </span>
          ))}
        </div>

        <div className="ct-card-bottom">
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}>
            <div style={{ minWidth: 0, flex: '1 1 auto' }}>
              <div style={{ color: 'var(--color-TertiaryText)', fontSize: 11 }}>
                收益率 ({formatTimeRangeZh(cardTimeRange)})
              </div>
              <div
                style={{
                  fontSize: 20,
                  fontWeight: 700,
                  color: isFiniteNumber(card.roi)
                    ? isDisplayNonNegative(card.roi, 2)
                      ? 'var(--color-Buy)'
                      : 'var(--color-Sell)'
                    : 'var(--color-SecondaryText)',
                  lineHeight: '24px',
                  overflowWrap: 'anywhere',
                }}
              >
                {roiText}
              </div>
              <div style={{ color: 'var(--color-SecondaryText)', fontSize: 11, overflowWrap: 'anywhere' }}>
                净盈亏 {pnlText}
              </div>
            </div>
            <MiniDualSparkline points={card.sparkline} />
          </div>

          <div
            style={{
              display: 'grid',
              gridTemplateColumns: 'repeat(3, minmax(0, 1fr))',
              gap: 6,
              paddingTop: 10,
              borderTop: '1px solid var(--color-LineSubtle)',
              fontSize: 11,
            }}
          >
            <div>
              <div style={{ color: 'var(--color-TertiaryText)', display: 'inline-flex', alignItems: 'center', gap: 3 }}>
                <span>资产规模</span>
                <HelpTip
                  label="资产规模"
                  text="带单员当前带单项目管理的资金体量（含跟单资金），反映策略承载容量，不等于带单员个人自有保证金。"
                />
              </div>
              <div><b>{aumText}</b></div>
            </div>
            <div>
              <div style={{ color: 'var(--color-TertiaryText)', display: 'inline-flex', alignItems: 'center', gap: 3 }}>
                <span>最大回撤</span>
                <HelpTip
                  label="最大回撤"
                  text="统计周期内账户净值从最高点跌到后续最低点的最大跌幅百分比；数值越小代表抗风险与回撤控制能力越强。"
                />
              </div>
              <div><b>{mddText}</b></div>
            </div>
            <div style={{ textAlign: 'right' }}>
              <div style={{ color: 'var(--color-TertiaryText)', display: 'inline-flex', alignItems: 'center', gap: 3, justifyContent: 'flex-end' }}>
                <span>夏普比率</span>
                <HelpTip
                  label="夏普比率"
                  text="衡量承担每单位波动风险换取的超额收益；数值越高通常代表收益越稳健，大于 1.5 较优，负值说明跑输无风险基准。"
                />
              </div>
              <div><b>{formatFixed(card.sharp_ratio, 2)}</b></div>
            </div>
          </div>

          <div
            className={`ct-card-actions${isWatched && confirmUnwatchPid === card.portfolio_id ? ' is-confirming' : ''}`}
            onClick={(e) => e.stopPropagation()}
          >
            {isWatched && confirmUnwatchPid === card.portfolio_id ? (
              <div
                style={{ display: 'flex', gap: 6, flexWrap: 'wrap', minWidth: 0 }}
                onKeyDown={(e) => {
                  if (pendingCardWatchPids[card.portfolio_id] || isImeComposing(e)) return;
                  if (e.key === 'Escape') {
                    e.preventDefault();
                    e.stopPropagation();
                    e.nativeEvent?.stopImmediatePropagation?.();
                    restoreUnwatchFocusPidRef.current = card.portfolio_id;
                    setConfirmUnwatchPid(null);
                  }
                }}
              >
                <button
                  type="button"
                  className="bn-btn-gray"
                  aria-label={`确认移除 ${card.nickname}`}
                  disabled={Boolean(pendingCardWatchPids[card.portfolio_id])}
                  style={{
                    height: 34,
                    flex: 1,
                    minWidth: 0,
                    padding: '0 8px',
                    fontWeight: 600,
                    ...(pendingCardWatchPids[card.portfolio_id]
                      ? {}
                      : { color: 'var(--color-Sell)', border: '1px solid var(--color-Sell)' }),
                  }}
                  onClick={() => void handleConfirmUnwatch(card.portfolio_id)}
                >
                  确认移除
                </button>
                <button
                  ref={confirmCancelBtnRef}
                  type="button"
                  className="bn-btn-gray"
                  aria-label={`取消移除 ${card.nickname}`}
                  disabled={Boolean(pendingCardWatchPids[card.portfolio_id])}
                  style={{ height: 34, padding: '0 8px' }}
                  onClick={() => {
                    restoreUnwatchFocusPidRef.current = card.portfolio_id;
                    setConfirmUnwatchPid(null);
                  }}
                >
                  取消
                </button>
              </div>
            ) : (
              <button
                ref={(el) => {
                  if (el) {
                    unwatchTriggerRefs.current[card.portfolio_id] = el;
                  } else {
                    delete unwatchTriggerRefs.current[card.portfolio_id];
                  }
                }}
                type="button"
                className="bn-btn-gray"
                aria-label={isWatched ? `已监控 ${card.nickname}，点击取消监控` : `加入监控 ${card.nickname}`}
                title={isWatched ? '点击取消监控' : '加入观察池 (15s 静默轮询，不拨打电话)'}
                disabled={Boolean(pendingCardWatchPids[card.portfolio_id])}
                style={{ height: 34, fontWeight: 600 }}
                onClick={() => void handleToggleCardWatch(card, isWatched)}
              >
                {isWatched ? '已监控' : '加入监控'}
              </button>
            )}
            <button
              ref={(el) => {
                if (el) {
                  cardDetailBtnRefs.current[card.portfolio_id] = el;
                } else {
                  delete cardDetailBtnRefs.current[card.portfolio_id];
                }
              }}
              type="button"
              className="bn-btn-yellow"
              aria-label={`穿透详情 ${card.nickname}`}
              style={{ height: 34 }}
              onClick={() => void openTraderDetail(card.portfolio_id, '30D', 'card-detail')}
            >
              穿透详情
            </button>
          </div>
        </div>
      </div>
    );
  };

  return (
    <main ref={lobbyContainerRef} tabIndex={-1} className="ct-container ct-lobby" style={{ outline: 'none' }}>
      <div className="ct-hero">
        <div>
          <h1 className="ct-hero-title">合约跟单交易</h1>
          <div className="ct-hero-sub" style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
            <span>公开仓位直读 + 隐藏仓位通过 60 天成交与历史平仓记录自动回放穿透 · 三层真实杠杆透视</span>
            <HelpTip
              label="三层真实杠杆"
              text="同时展示带单员的①账户动态权益有效杠杆、②静态本金名义杠杆、③单币种持仓杠杆；避免被“面板 50x”或历史浮盈掩盖真实爆仓风险。"
            />
          </div>
        </div>

        <div className="ct-hero-card">
          <div className="ct-hero-card-head">
            <div>
              <div style={{ fontSize: 15, fontWeight: 700, color: 'var(--color-PrimaryText)', display: 'inline-flex', alignItems: 'center', gap: 5 }}>
                <span>热门带单员直达穿透</span>
                <HelpTip
                  label="穿透隐藏持仓"
                  text="当带单员关闭公开持仓展示时，系统会通过近 60 天公开成交与平仓历史回放反推当前移动开仓均价与净持仓；点击任意带单员或粘贴币安带单链接即可直达查看。"
                />
              </div>
              <div style={{ fontSize: 12, color: 'var(--color-SecondaryText)', marginTop: 3 }}>
                一键查看真实有效杠杆与 60 天操作时间线
              </div>
            </div>
            <svg width="36" height="36" viewBox="0 0 36 36" fill="none" aria-hidden="true">
              <rect x="2" y="2" width="32" height="32" rx="8" fill="var(--color-Input)" />
              <path d="M9 23L15 17L19 20L27 12" stroke="#FCD535" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="M22 12H27V17" stroke="#0ECB81" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
          </div>
          <div className="ct-presets-bar" style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap' }}>
            {PRESET_TRADERS.map((p) => (
              <button
                key={p.id}
                ref={(el) => {
                  if (el) {
                    presetBtnRefs.current[p.id] = el;
                  } else {
                    delete presetBtnRefs.current[p.id];
                  }
                }}
                type="button"
                className="bn-tiny-btn"
                onClick={() => void openTraderDetail(p.id, '30D', 'preset')}
              >
                {`直达: ${p.label}`}
              </button>
            ))}
          </div>
        </div>
      </div>

      <div
        className="bn-line-tabs ct-tabs-bar"
        role="tablist"
        aria-label="跟单列表分类"
        onKeyDown={handleTablistKeyDown}
        style={{ paddingLeft: 0, paddingRight: 0 }}
      >
        <button
          type="button"
          role="tab"
          aria-selected={lobbyTab === 'all'}
          tabIndex={lobbyTab === 'all' ? 0 : -1}
          className={`bn-line-tab ${lobbyTab === 'all' ? 'active' : ''}`}
          onClick={() => {
            setWatchedActionError(null);
            setWatchedActionRetry(null);
            setLobbyMutationError(null);
            onPersistActionErrorRef.current?.(null, null);
            setLobbyTab('all');
          }}
        >
          全部公域项目
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={lobbyTab === 'watched'}
          tabIndex={lobbyTab === 'watched' ? 0 : -1}
          className={`bn-line-tab num ${lobbyTab === 'watched' ? 'active' : ''}`}
          onClick={() => {
            setWatchedActionError(null);
            setWatchedActionRetry(null);
            setLobbyMutationError(null);
            onPersistActionErrorRef.current?.(null, null);
            restoreUnwatchFocusPidRef.current = null;
            setConfirmUnwatchPid(null);
            setLobbyTab('watched');
          }}
        >
          我的监控 ({watched.length})
        </button>
      </div>

      {lobbyTab === 'all' ? (
        <>
          <div className="ct-filter-row">
            <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
              <select
                aria-label="时间范围"
                className="ct-select"
                value={timeRange}
                onChange={(e) => setTimeRange(e.target.value)}
              >
                <option value="7D">7天</option>
                <option value="30D">30天</option>
                <option value="90D">90天</option>
              </select>
              <select
                aria-label="排序维度"
                className="ct-select"
                value={dataType}
                onChange={(e) => setDataType(e.target.value)}
              >
                <option value="PNL">盈亏额（由高到低）</option>
                <option value="ROI">收益率（由高到低）</option>
                <option value="MDD">最大回撤（由低到高）</option>
                <option value="AUM">资产规模（由高到低）</option>
              </select>
              <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
                <input
                  type="checkbox"
                  checked={hideFull}
                  onChange={(e) => setHideFull(e.target.checked)}
                  style={{ accentColor: '#FCD535' }}
                />
                <span>隐藏满员项目</span>
              </label>
            </div>

            <div className="ct-search-wrap" style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
              <div
                className="bn-field ct-search-field"
                style={{ width: 320, height: 38, background: 'var(--color-BasicBg)', borderColor: 'var(--color-Line)' }}
              >
                <input
                  ref={searchInputRef}
                  aria-label="搜索交易员昵称或粘贴带单主页链接或 ID"
                  aria-keyshortcuts="/ Control+k Meta+k"
                  title="快捷键：Ctrl+K 或 / 聚焦搜索，Esc 清空并失焦"
                  placeholder="搜索交易员昵称或粘贴带单主页链接或 ID"
                  maxLength={256}
                  value={searchInput}
                  onChange={(e) => setSearchInput(e.target.value.slice(0, 256))}
                  onKeyDown={(e) =>
                    handleSearchInputKeyDown(e, {
                      hasValue: Boolean(searchInput),
                      onClear: () => setSearchInput(''),
                      onEnter: () => {
                        if (directPortfolioId) {
                          void openTraderDetail(directPortfolioId, '30D', 'search');
                        }
                      },
                    })
                  }
                />
              </div>
              {directPortfolioId && (
                <button
                  type="button"
                  className="bn-btn-yellow"
                  style={{ height: 38 }}
                  onClick={() => void openTraderDetail(directPortfolioId, '30D', 'search')}
                >
                  直达穿透
                </button>
              )}
              <button
                type="button"
                className="bn-tiny-btn ct-refresh-btn"
                disabled={loadingLobby}
                onClick={() => void loadLobby(true)}
              >
                {loadingLobby ? '刷新中...' : '刷新榜单'}
              </button>
            </div>
          </div>

          {searchFormatHint && (
            <div
              role="status"
              style={{
                marginBottom: 12,
                padding: '8px 12px',
                borderRadius: 6,
                background: 'var(--color-CardBg)',
                border: '1px solid var(--color-PrimaryYellow)',
                color: 'var(--color-PrimaryYellow)',
                fontSize: 12,
              }}
            >
              {searchFormatHint}
            </div>
          )}

          {watchFeedback && (() => {
            const feedbackMessage =
              watchFeedback.tier === 'VipSubSecond'
                ? `已将「${watchFeedback.card.nickname}」升级为 1s 重点监控（已开启语音电话直呼${voicePhoneEnabled === false ? '；需在「通知与电话」开启总开关后生效' : ''}${popupEnabled === false ? '；桌面弹窗当前未开启' : ''}）。`
                : popupEnabled === false
                  ? `已将「${watchFeedback.card.nickname}」加入 15s 观察池（未开电话；桌面弹窗当前未开启，新信号暂仅写入提醒记录）。如需 1s 重点监控并开启语音电话，可点击右侧升级或进入详情页调整。`
                  : `已将「${watchFeedback.card.nickname}」加入 15s 观察池（仅弹窗提醒，未开电话）。如需 1s 重点监控并开启语音电话，可点击右侧升级或进入详情页调整。`;
            return (
            <div
              role="status"
              className="ct-watch-feedback"
              style={{
                marginBottom: 14,
                padding: '10px 14px',
                borderRadius: 8,
                background: 'var(--color-CardBg)',
                border: '1px solid var(--color-PrimaryYellow)',
                color: 'var(--color-PrimaryText)',
                fontSize: 12,
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 10,
                flexWrap: 'wrap',
              }}
            >
              <span>{feedbackMessage}</span>
              <div style={{ display: 'flex', gap: 6, flexShrink: 0, flexWrap: 'wrap' }}>
                {watchFeedback.tier !== 'VipSubSecond' && (
                  <button
                    type="button"
                    className="bn-btn-yellow"
                    style={{ height: 26, padding: '0 10px', fontSize: 11 }}
                    disabled={Boolean(pendingCardWatchPids[watchFeedback.card.portfolio_id])}
                    onClick={() =>
                      void handleToggleCardWatch(watchFeedback.card, true, 'VipSubSecond')
                    }
                  >
                    升级 1s 重点监控
                  </button>
                )}
                {popupEnabled === false && onEnablePopup && (
                  <button
                    type="button"
                    className="bn-btn-yellow"
                    style={{ height: 26, padding: '0 10px', fontSize: 11 }}
                    onClick={() => void onEnablePopup()}
                  >
                    开启桌面弹窗
                  </button>
                )}
                {watchFeedback.tier === 'VipSubSecond' &&
                  voicePhoneEnabled === false &&
                  onOpenNotifySettings && (
                    <button
                      type="button"
                      className="bn-btn-yellow"
                      style={{ height: 26, padding: '0 10px', fontSize: 11 }}
                      onClick={onOpenNotifySettings}
                    >
                      开启电话总开关
                    </button>
                  )}
                <button
                  type="button"
                  className="bn-tiny-btn"
                  onClick={() => void openTraderDetail(watchFeedback.card.portfolio_id)}
                >
                  打开详情设置
                </button>
                <button
                  type="button"
                  className="bn-tiny-btn"
                  onClick={() => setWatchFeedback(null)}
                >
                  关闭
                </button>
              </div>
            </div>
            );
          })()}

          {pollerSyncError && !lobbyError && (
            <div
              role="alert"
              className="ct-empty-msg ct-error-banner"
              style={{
                color: 'var(--color-Sell)',
                marginBottom: 14,
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 12,
                flexWrap: 'wrap',
              }}
            >
              <span>后台监控同步异常：{pollerSyncError}</span>
              {onOpenNetworkSettings && (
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

          {lobbyMutationError && (
            <div
              className="ct-empty-msg ct-error-banner"
              role="alert"
              style={{
                color: 'var(--color-Sell)',
                marginBottom: 14,
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 12,
                flexWrap: 'wrap',
              }}
            >
              <span>监控操作失败：{lobbyMutationError.message}</span>
              <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
                {lobbyMutationError.retry && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={retryingAction}
                    onClick={() => void handleRetryWatchedMutation(lobbyMutationError.retry!)}
                  >
                    {retryingAction ? '重试中...' : '重试操作'}
                  </button>
                )}
                {onOpenNetworkSettings && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    onClick={onOpenNetworkSettings}
                  >
                    打开免梯网络
                  </button>
                )}
                <button
                  type="button"
                  className="bn-tiny-btn"
                  onClick={() => {
                    setLobbyMutationError(null);
                    onPersistActionErrorRef.current?.(null, null);
                  }}
                >
                  关闭
                </button>
              </div>
            </div>
          )}

          {lobbyError && (
            <div
              className="ct-empty-msg ct-error-banner"
              role="alert"
              style={{
                color: 'var(--color-Sell)',
                marginBottom: 14,
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 12,
                flexWrap: 'wrap',
              }}
            >
              <span>大厅加载异常：{lobbyError}</span>
              <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
                {onOpenNetworkSettings && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    onClick={onOpenNetworkSettings}
                  >
                    打开免梯网络
                  </button>
                )}
                <button
                  type="button"
                  className="bn-tiny-btn"
                  onClick={() => void loadLobby(true)}
                >
                  重新加载
                </button>
              </div>
            </div>
          )}

          {loadingLobby && displayedItems.length > 0 && (
            <div
              className="ct-empty-msg"
              style={{ color: 'var(--color-SecondaryText)', marginBottom: 12, fontSize: 12 }}
            >
              正在同步最新公域带单榜单...
            </div>
          )}

          {loadingLobby && displayedItems.length === 0 && (
            <div aria-busy="true" aria-live="polite">
              <h2 className="ct-section-title" style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
                <span>{sectionTitle}</span>
                <span style={{ fontSize: 12, fontWeight: 400, color: 'var(--color-SecondaryText)' }}>
                  正在加载公域带单项目...
                </span>
              </h2>
              <div className="ct-cards-grid">
                {[0, 1, 2, 3].map((idx) => (
                  <div key={idx} className="ct-skeleton-card">
                    <div style={{ display: 'flex', gap: 10, alignItems: 'center' }}>
                      <div className="ct-skeleton-line" style={{ width: 44, height: 44, borderRadius: '50%' }} />
                      <div style={{ flex: 1, display: 'grid', gap: 6 }}>
                        <div className="ct-skeleton-line" style={{ width: '58%', height: 14 }} />
                        <div className="ct-skeleton-line" style={{ width: '36%', height: 10 }} />
                      </div>
                    </div>
                    <div className="ct-card-tags">
                      <div className="ct-skeleton-line" style={{ width: 64, height: 16 }} />
                      <div className="ct-skeleton-line" style={{ width: 52, height: 16 }} />
                    </div>
                    <div className="ct-card-bottom">
                      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}>
                        <div style={{ display: 'grid', gap: 6, minWidth: 0 }}>
                          <div className="ct-skeleton-line" style={{ width: 68, height: 11 }} />
                          <div className="ct-skeleton-line" style={{ width: 96, height: 24 }} />
                          <div className="ct-skeleton-line" style={{ width: 78, height: 11 }} />
                        </div>
                        <div className="ct-skeleton-line" style={{ width: 92, height: 42, flexShrink: 0 }} />
                      </div>
                      <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, minmax(0, 1fr))', gap: 6, paddingTop: 10, borderTop: '1px solid var(--color-LineSubtle)' }}>
                        <div className="ct-skeleton-line" style={{ height: 28 }} />
                        <div className="ct-skeleton-line" style={{ height: 28 }} />
                        <div className="ct-skeleton-line" style={{ height: 28 }} />
                      </div>
                      <div className="ct-card-actions">
                        <div className="ct-skeleton-line" style={{ height: 34 }} />
                        <div className="ct-skeleton-line" style={{ height: 34 }} />
                      </div>
                    </div>
                  </div>
                ))}
              </div>
            </div>
          )}

          {sortedCards.length > 0 && (
            <section aria-label={sectionTitle}>
              <h2 className="ct-section-title">{sectionTitle}</h2>
              <div className="ct-cards-grid num">
                {sortedCards.map((card) => renderTraderCard(card, displayTimeRange))}
              </div>
              {hasMoreLobby && (
                <div style={{ marginTop: 18, textAlign: 'center' }}>
                  <button
                    type="button"
                    className="bn-btn-gray"
                    disabled={loadingMoreLobby}
                    onClick={() => void handleLoadMoreLobby()}
                  >
                    {loadingMoreLobby
                      ? '加载更多中...'
                      : `加载更多带单员 (${lobbyState.items.length}/${lobbyState.total})`}
                  </button>
                </div>
              )}
            </section>
          )}

          {!loadingLobby && sortedCards.length === 0 && !lobbyError && (() => {
            const hasActiveLobbyFilters =
              timeRange !== '30D' ||
              dataType !== 'PNL' ||
              hideFull ||
              searchInput.trim() !== '';
            return (
              <div
                className="ct-empty-msg"
                style={{
                  color: 'var(--color-TertiaryText)',
                  display: 'flex',
                  flexDirection: 'column',
                  alignItems: 'center',
                  gap: 10,
                }}
              >
                <span>未查询到符合筛选条件的带单项目</span>
                {hasActiveLobbyFilters && (
                  <button
                    type="button"
                    className="bn-btn-yellow"
                    style={{ height: 32, fontSize: 12 }}
                    onClick={() => {
                      setTimeRange('30D');
                      setDataType('PNL');
                      setHideFull(false);
                      setSearchInput('');
                      setDebouncedNickname('');
                    }}
                  >
                    清空筛选条件
                  </button>
                )}
              </div>
            );
          })()}
        </>
      ) : (
        <div className="ct-table-wrap" style={{ marginTop: 16 }}>
          {watchedActionError && (
            <div
              role="alert"
              style={{
                marginBottom: 10,
                padding: '8px 12px',
                borderRadius: 6,
                background: 'var(--color-DepthSellBg)',
                border: '1px solid var(--color-Sell)',
                color: 'var(--color-Sell)',
                fontSize: 12,
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 10,
                flexWrap: 'wrap',
              }}
            >
              <span>监控操作失败：{watchedActionError}</span>
              <span style={{ display: 'inline-flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
                {watchedActionRetry && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={retryingAction}
                    onClick={() => void handleRetryWatchedMutation(watchedActionRetry)}
                  >
                    {retryingAction ? '重试中...' : '重试操作'}
                  </button>
                )}
                {onOpenNetworkSettings && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    onClick={onOpenNetworkSettings}
                  >
                    打开免梯网络
                  </button>
                )}
                <button
                  type="button"
                  className="bn-tiny-btn"
                  onClick={() => {
                    setWatchedActionError(null);
                    setWatchedActionRetry(null);
                    onPersistActionErrorRef.current?.(null, null);
                  }}
                >
                  关闭
                </button>
              </span>
            </div>
          )}
          {watched.length > 0 && popupEnabled === false && onEnablePopup && (
            <div
              role="status"
              style={{
                marginBottom: 10,
                padding: '8px 12px',
                borderRadius: 6,
                background: 'var(--color-CardBg)',
                border: '1px solid var(--color-PrimaryYellow)',
                color: 'var(--color-PrimaryText)',
                fontSize: 12,
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 10,
                flexWrap: 'wrap',
              }}
            >
              <span>桌面弹窗当前未开启，带单员开平仓新信号暂仅写入提醒记录，不会自动弹窗。</span>
              <button type="button" className="bn-tiny-btn" onClick={() => void onEnablePopup()}>
                开启桌面弹窗
              </button>
            </div>
          )}
          {watched.length > 0 &&
            voicePhoneEnabled === false &&
            watched.some((w) => w.phone_call_enabled) &&
            onOpenNotifySettings && (
              <div
                role="status"
                style={{
                  marginBottom: 10,
                  padding: '8px 12px',
                  borderRadius: 6,
                  background: 'var(--color-CardBg)',
                  border: '1px solid var(--color-PrimaryYellow)',
                  color: 'var(--color-PrimaryYellow)',
                  fontSize: 12,
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  gap: 10,
                  flexWrap: 'wrap',
                }}
              >
                <span>部分监控带单员已开启语音电话直呼，但全局语音电话总开关当前处于关闭状态。</span>
                <button type="button" className="bn-tiny-btn" onClick={onOpenNotifySettings}>
                  去开启电话总开关
                </button>
              </div>
            )}
          {watched.length === 0 ? (
            <div
              style={{
                background: 'var(--color-CardBg)',
                border: '1px solid var(--color-Line)',
                borderRadius: 10,
                padding: 18,
                color: 'var(--color-TertiaryText)',
                display: 'flex',
                flexDirection: 'column',
                gap: 12,
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', flexWrap: 'wrap', gap: 12 }}>
                <span>
                  尚未添加监控带单员，可在公域榜单点击任意交易员，或直接粘贴币安带单主页链接 / Portfolio ID 直达穿透并加入监控。
                </span>
                <button
                  ref={goToAllLobbyBtnRef}
                  type="button"
                  className="bn-btn-yellow"
                  onClick={() => setLobbyTab('all')}
                >
                  去公域榜单挑选
                </button>
              </div>
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
                <div
                  className="bn-field"
                  style={{ width: 320, maxWidth: '100%', height: 34, background: 'var(--color-BasicBg)', borderColor: 'var(--color-Line)' }}
                >
                  <input
                    aria-label="在我的监控粘贴带单主页链接或 Portfolio ID"
                    placeholder="粘贴带单主页链接或 15 位以上 Portfolio ID"
                    maxLength={256}
                    value={watchedEmptyInput}
                    onChange={(e) => {
                      setWatchedEmptyInput(e.target.value.slice(0, 256));
                      setWatchedEmptyEnterHint(false);
                    }}
                    onKeyDown={(e) => {
                      if (isImeComposing(e) || hasModifierKey(e)) return;
                      if (e.key === 'Enter') {
                        if (watchedEmptyPortfolioId) {
                          void openTraderDetail(watchedEmptyPortfolioId);
                        } else {
                          setWatchedEmptyEnterHint(true);
                        }
                      }
                    }}
                  />
                </div>
                {watchedEmptyPortfolioId ? (
                  <button
                    type="button"
                    className="bn-btn-yellow"
                    style={{ height: 34 }}
                    onClick={() => void openTraderDetail(watchedEmptyPortfolioId)}
                  >
                    直达穿透
                  </button>
                ) : (
                  trimmedWatchedEmptyInput &&
                  !watchedEmptyHint && (
                    <button
                      type="button"
                      className="bn-tiny-btn"
                      style={{ height: 34 }}
                      onClick={() => {
                        setSearchInput(trimmedWatchedEmptyInput);
                        setWatchedEmptyEnterHint(false);
                        setLobbyTab('all');
                      }}
                    >
                      带关键词去公域榜单搜索
                    </button>
                  )
                )}
              </div>
              {(watchedEmptyHint ||
                (trimmedWatchedEmptyInput && !watchedEmptyPortfolioId) ||
                watchedEmptyEnterHint) && (
                <div
                  role={watchedEmptyEnterHint ? 'status' : undefined}
                  style={{ fontSize: 12, color: 'var(--color-PrimaryYellow)' }}
                >
                  {watchedEmptyHint ??
                    (trimmedWatchedEmptyInput
                      ? '支持输入带单主页链接或 15 位以上 Portfolio ID；搜索昵称请点上方「去公域榜单挑选」或点击「带关键词去公域榜单搜索」。'
                      : '请输入带单主页链接或 15 位以上 Portfolio ID。')}
                </div>
              )}
            </div>
          ) : (
          <div className="bn-table-scroll">
            <table className="bn-tbl num">
              <thead>
                <tr>
                  <th>带单员</th>
                  <th>
                    <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                      <span>监控档位</span>
                      <HelpTip
                        label="监控档位"
                        text="重点 (1s)：每秒轮询持仓与开平仓变动；观察池 (15s)：每 15 秒巡检，适合长线观察。"
                      />
                    </span>
                  </th>
                  <th className="num-col">持仓数</th>
                  <th className="num-col">名义 / 实际杠杆</th>
                  <th>语音电话直呼</th>
                  <th>操作</th>
                </tr>
              </thead>
              <tbody>
                {watched.map((w) => {
                  const snap = cachedSnapshots[w.portfolio_id];
                  const levDisplay = formatLeverageSummaryDisplay(snap);
                  const displayName = w.nickname.trim() || w.portfolio_id;
                  const unwatchLabel = `取消监控 ${displayName}`;
                  const isRemoving = Boolean(removingPids[w.portfolio_id]);
                  const isConfirmingRemove = confirmWatchedTabUnwatchPid === w.portfolio_id;
                  return (
                    <tr key={w.portfolio_id}>
                      <td style={{ whiteSpace: 'nowrap', maxWidth: 200 }}>
                        <button
                          type="button"
                          className="ct-trader-link-btn"
                          title={displayName}
                          style={{
                            display: 'inline-flex',
                            alignItems: 'center',
                            maxWidth: '100%',
                            minWidth: 0,
                          }}
                          onClick={() => void openTraderDetail(w.portfolio_id, '30D', 'watched')}
                        >
                          <span
                            style={{
                              overflow: 'hidden',
                              textOverflow: 'ellipsis',
                              whiteSpace: 'nowrap',
                              minWidth: 0,
                            }}
                          >
                            {w.nickname}
                          </span>
                          <span style={{ flexShrink: 0 }}> →</span>
                        </button>
                      </td>
                      <td style={{ whiteSpace: 'nowrap' }}>
                        <button
                          type="button"
                          className="bn-tiny-btn"
                          disabled={Boolean(updatingWatchedPids[w.portfolio_id]) || isRemoving}
                          title="点击切换 1s 重点监控 / 15s 观察池"
                          style={
                            w.tier === 'VipSubSecond' &&
                            !updatingWatchedPids[w.portfolio_id] &&
                            !isRemoving
                              ? {
                                  color: 'var(--color-PrimaryYellow)',
                                  borderColor: 'var(--color-PrimaryYellow)',
                                }
                              : undefined
                          }
                          onClick={() =>
                            void handleInlineUpdateWatch(w, {
                              tier:
                                w.tier === 'VipSubSecond' ? 'StandardSilent' : 'VipSubSecond',
                            })
                          }
                        >
                          {w.tier === 'VipSubSecond' ? '重点 (1s)' : '观察池 (15s)'}
                        </button>
                      </td>
                      <td className="num-col" style={{ whiteSpace: 'nowrap' }}>{snap ? `${snap.positions.length} 个仓位` : '待同步'}</td>
                      <td className="num-col" style={{ whiteSpace: 'nowrap' }}>
                        <span style={snap ? { color: levDisplay.nominalColor } : undefined}>
                          {levDisplay.nominalText}
                        </span>{' '}
                        /{' '}
                        <b style={{ color: levDisplay.effectiveColor }}>
                          {levDisplay.effectiveText}
                        </b>
                      </td>
                      <td style={{ whiteSpace: 'nowrap' }}>
                        <button
                          type="button"
                          className="bn-tiny-btn"
                          disabled={Boolean(updatingWatchedPids[w.portfolio_id]) || isRemoving}
                          title="点击开关该带单员的语音电话直呼"
                          style={
                            w.phone_call_enabled &&
                            !updatingWatchedPids[w.portfolio_id] &&
                            !isRemoving
                              ? { color: 'var(--color-Buy)', borderColor: 'var(--color-Buy)' }
                              : undefined
                          }
                          onClick={() =>
                            void handleInlineUpdateWatch(w, {
                              phone_call_enabled: !w.phone_call_enabled,
                            })
                          }
                        >
                          {w.phone_call_enabled ? '已开启' : '关闭'}
                        </button>
                      </td>
                      <td style={{ whiteSpace: 'nowrap' }}>
                        <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center' }}>
                          <button
                            ref={(el) => {
                              if (el) {
                                watchedDetailBtnRefs.current[w.portfolio_id] = el;
                              } else {
                                delete watchedDetailBtnRefs.current[w.portfolio_id];
                              }
                            }}
                            type="button"
                            className="bn-tiny-btn"
                            onClick={() => void openTraderDetail(w.portfolio_id, '30D', 'watched')}
                          >
                            穿透详情与时间线
                          </button>
                          <button
                            type="button"
                            className="bn-tiny-btn"
                            aria-label={`在合约 K 线算仓查看 ${displayName}`}
                            onClick={() =>
                              onSelectTraderForFutures(w.portfolio_id, snap?.positions[0]?.symbol)
                            }
                          >
                            K线/算仓
                          </button>
                          {isConfirmingRemove ? (
                            <span
                              style={{ display: 'inline-flex', gap: 4, alignItems: 'center' }}
                              onKeyDown={(e) => {
                                if (isImeComposing(e)) return;
                                if (e.key === 'Escape') {
                                  e.preventDefault();
                                  e.stopPropagation();
                                  e.nativeEvent?.stopImmediatePropagation?.();
                                  restoreWatchedTabUnwatchFocusPidRef.current = w.portfolio_id;
                                  setConfirmWatchedTabUnwatchPid(null);
                                }
                              }}
                            >
                              <button
                                type="button"
                                className="bn-tiny-btn"
                                aria-label={`确认移除 ${displayName}`}
                                disabled={isRemoving || Boolean(updatingWatchedPids[w.portfolio_id])}
                                style={
                                  isRemoving || updatingWatchedPids[w.portfolio_id]
                                    ? undefined
                                    : { color: 'var(--color-Sell)', border: '1px solid var(--color-Sell)' }
                                }
                                onClick={() => void handleQuickUnwatch(w.portfolio_id)}
                              >
                                {isRemoving ? '移除中...' : '确认移除'}
                              </button>
                              <button
                                ref={watchedTabConfirmCancelBtnRef}
                                type="button"
                                className="bn-tiny-btn"
                                aria-label={`取消移除 ${displayName}`}
                                disabled={isRemoving || Boolean(updatingWatchedPids[w.portfolio_id])}
                                onClick={() => {
                                  restoreWatchedTabUnwatchFocusPidRef.current = w.portfolio_id;
                                  setConfirmWatchedTabUnwatchPid(null);
                                }}
                              >
                                取消
                              </button>
                            </span>
                          ) : (
                            <button
                              ref={(el) => {
                                if (el) {
                                  quickUnwatchBtnRefs.current[w.portfolio_id] = el;
                                  watchedTabUnwatchTriggerRefs.current[w.portfolio_id] = el;
                                } else {
                                  delete quickUnwatchBtnRefs.current[w.portfolio_id];
                                  delete watchedTabUnwatchTriggerRefs.current[w.portfolio_id];
                                }
                              }}
                              type="button"
                              className="bn-tiny-btn"
                              aria-label={unwatchLabel}
                              style={
                                isRemoving || updatingWatchedPids[w.portfolio_id]
                                  ? undefined
                                  : { color: 'var(--color-Sell)', border: '1px solid var(--color-Sell)' }
                              }
                              disabled={isRemoving || Boolean(updatingWatchedPids[w.portfolio_id])}
                              onClick={() => setConfirmWatchedTabUnwatchPid(w.portfolio_id)}
                            >
                              {isRemoving ? '移除中...' : '取消监控'}
                            </button>
                          )}
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
          )}
        </div>
      )}
    </main>
  );
});
