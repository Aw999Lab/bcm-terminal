import { memo, Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { defaultBridge } from './bridge/client';
import { formatUserErrorZh, sanitizeUiErrorText } from './bridge/formatZh';
import { createCoalescedBridge, invalidateCoalescedBridge } from './bridge/requestCoalescer';
import { summarizeUndecryptableKeys } from './bridge/secretFormat';
import { snapshotPositionsFetchedAt } from './features/copy-trading/traderDisplay';
import type {
  AlertEvent,
  AnomalyRuleConfig,
  AppSettings,
  AppUpdateInfo,
  AppUpdateProgress,
  BcmBridge,
  DerivativesOverview,
  ElfAnomalyItem,
  EndpointHealth,
  FeishuAlarmStatus,
  LobbyPage,
  PriceAlertRule,
  RuntimeProfileInfo,
  SecretStatus,
  SquarePost,
  StoredAlertRecord,
  TickerTick,
  TraderFullSnapshot,
  WatchedSquareCreatorRecord,
  WatchedTraderRecord,
} from './bridge/types';
import {
  hasBlockingOverlayOpen,
  isEditableKeyboardTarget,
  isImeComposing,
  isInteractiveKeyTarget,
  trapFocusKeyDown,
} from './design-system/a11y';
import { ErrorBoundary } from './design-system/ErrorBoundary';
import { PhoneWaveIcon } from './design-system/PhoneWaveIcon';
import { clearFrontendMediaProxyCache, MediaProxyProvider } from './utils/mediaProxy';
import { lazyWithRetry } from './design-system/lazyWithRetry';
import { HelpTip } from './design-system/HelpTip';
import {
  BinanceLogoSvg,
  CloseIcon,
  KeyboardShortcutsIcon,
  MobileTabIcon,
  SettingsHexIcon,
  ThemeMoonIcon,
  ThemeSunIcon,
} from './design-system/icons';
import type { AcademyJumpTarget } from './features/academy/lessons';
import type { AcademyViewContext } from './features/academy/AcademyView';
import type { CopyPersistedActionError } from './features/copy-trading/CopyTradingView';
import { mergeElfAnomalies, mergeElfAnomaly } from './features/anomaly-radar/elfFeed';
import type {
  FuturesDerivativesCacheEntry,
  FuturesInterval,
  FuturesMarketCacheEntry,
  FuturesViewPrefs,
} from './features/futures/FuturesWorkspaceView';
import type { DrawerTabKind } from './features/settings/NotificationAndNetDrawer';
import { analyzeNetworkHealth } from './features/settings/networkDiagnostics';
import { installAudioUnlockListeners, playAlertAudio } from './utils/alertAudio';
import type { SquareViewContext } from './features/square/SquareView';
import type { StrategyViewCache } from './features/strategy/AutoStrategyView';
import type { MemeRadarViewCache } from './features/strategy/MemeRadarTab';
import { createAnomalyStore } from './stores/anomalyStore';
import { createTickerStore, type TickerStore, useTicker } from './stores/tickerStore';
import { formatFixed, formatSymbolPrice, isDisplayNonNegative } from './utils/priceFormat';
import { resetWindowScrollTop } from './utils/scroll';
import { getLruMapEntry, setLruMapEntry } from './utils/lruCache';
import {
  getProfileScopedStorageKey,
  setActiveRuntimeStorageProfile,
} from './utils/storageNamespace';
import { mapSymbolToUsdmChart, parseFuturesSymbolInput, resolveFuturesSymbolInput } from './utils/symbolInput';

const FuturesWorkspaceView = lazyWithRetry(() =>
  import('./features/futures/FuturesWorkspaceView').then((m) => ({
    default: m.FuturesWorkspaceView,
  })),
);
const CopyTradingView = lazyWithRetry(() =>
  import('./features/copy-trading/CopyTradingView').then((m) => ({
    default: m.CopyTradingView,
  })),
);
const AnomalyRadarView = lazyWithRetry(() =>
  import('./features/anomaly-radar/AnomalyRadarView').then((m) => ({
    default: m.AnomalyRadarView,
  })),
);
const SquareView = lazyWithRetry(() =>
  import('./features/square/SquareView').then((m) => ({
    default: m.SquareView,
  })),
);
const AcademyView = lazyWithRetry(() =>
  import('./features/academy/AcademyView').then((m) => ({
    default: m.AcademyView,
  })),
);
const AutoStrategyView = lazyWithRetry(() =>
  import('./features/strategy/AutoStrategyView').then((m) => ({
    default: m.AutoStrategyView,
  })),
);
const NotificationAndNetDrawer = lazyWithRetry(() =>
  import('./features/settings/NotificationAndNetDrawer').then((m) => ({
    default: m.NotificationAndNetDrawer,
  })),
);
const SignalToast = lazyWithRetry(() =>
  import('./windows/alert-overlay/SignalToast').then((m) => ({
    default: m.SignalToast,
  })),
);

type NavSection = 'futures' | 'copy' | 'data' | 'square' | 'academy' | 'strategy';

function mergeSquarePosts(
  primary: SquarePost[],
  secondary: SquarePost[],
  limit = 60,
): SquarePost[] {
  const merged = new Map<string, SquarePost>();
  for (const p of [...primary, ...secondary]) {
    if (!merged.has(p.id)) merged.set(p.id, p);
  }
  return Array.from(merged.values()).slice(0, limit);
}

const DEFAULT_ANOMALY_CONFIG: AnomalyRuleConfig = {
  rapid_move_1m_pct: 2.2,
  rapid_move_5m_pct: 4.0,
  volume_surge_mult: 3.5,
  whale_trade_usdt: 500_000,
  single_liq_usdt: 100_000,
  cascade_liq_60s_usdt: 500_000,
  extreme_funding_pct: 0.1,
  oi_surge_5m_pct: 3.0,
  symbol_cooldown_secs: 300,
  phone_on_rapid_move: true,
  phone_on_liquidation_cascade: true,
  phone_on_oi_funding: false,
};

const INITIAL_SETTINGS: AppSettings = {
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
  android_bg_keepalive_enabled: false,
  global_phone_cooldown_secs: 60,
  text_cooldown_secs: 30,
  dnd_enabled: false,
  dnd_start_minute: 23 * 60,
  dnd_end_minute: 7 * 60,
  dnd_allow_priority: false,
  feishu_continuous_alarm_enabled: false,
  feishu_alarm_interval_secs: 15,
};

const TAPE_SYMBOLS = ['BTCUSDT', 'ETHUSDT', 'SOLUSDT', 'BNBUSDT', 'DOGEUSDT', 'XRPUSDT', 'SUIUSDT'];

function calcChangePct(tick: TickerTick): number {
  if (
    !Number.isFinite(tick.last_price) ||
    !Number.isFinite(tick.open_price) ||
    tick.open_price <= 0
  ) {
    return 0;
  }
  const pct = ((tick.last_price - tick.open_price) / tick.open_price) * 100;
  return Number.isFinite(pct) ? pct : 0;
}

const MAX_FUTURES_MARKET_CACHE_ENTRIES = 16;
const MAX_FUTURES_DERIV_CACHE_ENTRIES = 20;
const MAX_UNWATCHED_TRADER_SNAPSHOTS = 8;

function redactProxyUrlUserinfo(rawUrl: string): string {
  const trimmed = rawUrl.trim();
  const schemeEnd = trimmed.indexOf('://');
  if (schemeEnd < 0) return trimmed;
  const rest = trimmed.slice(schemeEnd + 3);
  const slashIdx = rest.indexOf('/');
  const authority = slashIdx >= 0 ? rest.slice(0, slashIdx) : rest;
  const pathSuffix = slashIdx >= 0 ? rest.slice(slashIdx) : '';
  const atIdx = authority.lastIndexOf('@');
  if (atIdx < 0) return trimmed;
  const hostPort = authority.slice(atIdx + 1);
  return `${trimmed.slice(0, schemeEnd + 3)}***:***@${hostPort}${pathSuffix}`;
}

function isSameProxyMode(a: AppSettings['proxy_mode'], b: AppSettings['proxy_mode']): boolean {
  if (a.kind !== b.kind) return false;
  if (a.kind === 'custom_proxy' && b.kind === 'custom_proxy') {
    const ua = a.url.trim();
    const ub = b.url.trim();
    if (ua === ub) return true;
    return redactProxyUrlUserinfo(ua) === redactProxyUrlUserinfo(ub);
  }
  return true;
}

function areEndpointListsEqual(a: EndpointHealth[], b: EndpointHealth[]): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    const x = a[i];
    const y = b[i];
    if (
      x.base_url !== y.base_url ||
      x.healthy !== y.healthy ||
      x.via_proxy !== y.via_proxy ||
      x.latency_ms !== y.latency_ms ||
      x.last_error !== y.last_error
    ) {
      return false;
    }
  }
  return true;
}

function pruneTraderSnapshots(
  map: Record<string, TraderFullSnapshot>,
  watchedList: WatchedTraderRecord[],
  benchmarkId: string | null,
  activeTraderId: string | null = null,
): Record<string, TraderFullSnapshot> {
  const watchedIds = new Set(watchedList.map((w) => w.portfolio_id));
  const kept: Record<string, TraderFullSnapshot> = {};
  const unwatched: Array<[string, TraderFullSnapshot]> = [];

  for (const [pid, snap] of Object.entries(map)) {
    if (
      watchedIds.has(pid) ||
      pid === benchmarkId ||
      (activeTraderId !== null && pid === activeTraderId)
    ) {
      kept[pid] = snap;
    } else {
      unwatched.push([pid, snap]);
    }
  }

  if (unwatched.length > MAX_UNWATCHED_TRADER_SNAPSHOTS) {
    unwatched.sort((a, b) => b[1].fetched_at_ms - a[1].fetched_at_ms);
  }
  for (let i = 0; i < Math.min(unwatched.length, MAX_UNWATCHED_TRADER_SNAPSHOTS); i += 1) {
    kept[unwatched[i][0]] = unwatched[i][1];
  }
  return kept;
}

function mergeIncomingTraderSnapshot(
  prev: Record<string, TraderFullSnapshot>,
  snap: TraderFullSnapshot,
  preserveDifferentRangeMetrics: boolean,
): Record<string, TraderFullSnapshot> {
  const existing = prev[snap.portfolio_id];
  const incomingPosTs = snapshotPositionsFetchedAt(snap);
  const existingPosTs = existing ? snapshotPositionsFetchedAt(existing) : 0;
  if (existing && incomingPosTs < existingPosTs) {
    if (
      preserveDifferentRangeMetrics ||
      !existing.time_range ||
      !snap.time_range ||
      existing.time_range === snap.time_range
    ) {
      return prev;
    }
    if (snap.status === 'Closed' || existing.status === 'Closed') {
      return prev;
    }
    // Preserve newer live positions/timeline/leverage from `existing` while applying only the requested time_range metrics.
    return {
      ...prev,
      [snap.portfolio_id]: {
        ...existing,
        time_range: snap.time_range,
        roi_30d: snap.roi_30d,
        pnl_30d: snap.pnl_30d,
        copier_pnl_usdt: snap.copier_pnl_usdt,
        mdd_30d: snap.mdd_30d,
        win_rate_30d: snap.win_rate_30d,
        sharp_ratio: snap.sharp_ratio,
        win_orders: snap.win_orders,
        total_orders: snap.total_orders,
        roi_curve: snap.roi_curve,
        coin_preferences: snap.coin_preferences,
        fetched_at_ms: Math.max(existing.fetched_at_ms, snap.fetched_at_ms),
      },
    };
  }
  if (
    preserveDifferentRangeMetrics &&
    existing &&
    snap.status !== 'Closed' &&
    existing.time_range &&
    snap.time_range &&
    existing.time_range !== snap.time_range
  ) {
    return {
      ...prev,
      [snap.portfolio_id]: {
        ...existing,
        status: snap.status,
        current_copy_count: snap.current_copy_count,
        max_copy_count: snap.max_copy_count,
        aum_usdt: snap.aum_usdt,
        copy_aum_usdt: snap.copy_aum_usdt,
        margin_balance_usdt: snap.margin_balance_usdt,
        leverage_summary: snap.leverage_summary,
        positions: snap.positions,
        timeline: snap.timeline,
        recent_orders: snap.recent_orders,
        position_history: snap.position_history,
        fetched_at_ms: Math.max(existing.fetched_at_ms, snap.fetched_at_ms),
        positions_fetched_at_ms: incomingPosTs,
      },
    };
  }
  return { ...prev, [snap.portfolio_id]: snap };
}

const TickerTapeButton = memo(function TickerTapeButton({
  store,
  symbol,
  isActive,
  onSelect,
}: {
  store: TickerStore;
  symbol: string;
  isActive: boolean;
  onSelect: (sym: string) => void;
}) {
  const item = useTicker(store, symbol);
  if (!item) {
    return (
      <button
        type="button"
        className={`ticker-tape-btn ${isActive ? 'active' : ''}`}
        style={{ color: 'var(--color-TertiaryText)' }}
        onClick={() => onSelect(symbol)}
      >
        {symbol} --
      </button>
    );
  }
  const pct = calcChangePct(item);
  const up = isDisplayNonNegative(pct, 2);
  return (
    <button
      type="button"
      className={`ticker-tape-btn ${isActive ? 'active' : ''}`}
      onClick={() => onSelect(symbol)}
    >
      <b style={{ color: 'var(--color-SecondaryText)', marginRight: 4 }}>{symbol}</b>
      <span style={{ color: up ? 'var(--color-Buy)' : 'var(--color-Sell)', marginRight: 4 }}>
        {formatSymbolPrice(item.last_price, symbol)}
      </span>
      <span style={{ color: up ? 'var(--color-Buy)' : 'var(--color-Sell)' }}>
        {up ? '+' : ''}
        {formatFixed(pct, 2)}%
      </span>
    </button>
  );
});

function isDebugHeaderToolsEnabled(): boolean {
  if (typeof window === 'undefined') return false;
  try {
    return new URLSearchParams(window.location.search).get('debug') === '1';
  } catch {
    return false;
  }
}

const TickerTapeBar = memo(function TickerTapeBar({
  store,
  activeSymbol,
  onSelectSymbol,
}: {
  store: TickerStore;
  activeSymbol: string;
  onSelectSymbol: (sym: string) => void;
}) {
  const tapeRef = useRef<HTMLDivElement | null>(null);
  const overflowRafRef = useRef<number | null>(null);
  const [overflow, setOverflow] = useState<{ left: boolean; right: boolean }>({
    left: false,
    right: false,
  });

  const syncOverflow = useCallback(() => {
    const el = tapeRef.current;
    if (!el) return;
    const left = el.scrollLeft > 2;
    const right = el.scrollWidth - el.clientWidth - el.scrollLeft > 2;
    setOverflow((prev) => (prev.left === left && prev.right === right ? prev : { left, right }));
  }, []);

  const scheduleSyncOverflow = useCallback(() => {
    if (overflowRafRef.current !== null) return;
    overflowRafRef.current = window.requestAnimationFrame(() => {
      overflowRafRef.current = null;
      syncOverflow();
    });
  }, [syncOverflow]);

  useEffect(() => {
    syncOverflow();
    const el = tapeRef.current;
    if (!el) return;
    window.addEventListener('resize', scheduleSyncOverflow);
    let observer: ResizeObserver | null = null;
    if (typeof ResizeObserver !== 'undefined') {
      observer = new ResizeObserver(scheduleSyncOverflow);
      observer.observe(el);
    }
    let mutObserver: MutationObserver | null = null;
    if (typeof MutationObserver !== 'undefined') {
      mutObserver = new MutationObserver(scheduleSyncOverflow);
      mutObserver.observe(el, { childList: true, characterData: true, subtree: true });
    }
    return () => {
      if (overflowRafRef.current !== null) {
        window.cancelAnimationFrame(overflowRafRef.current);
        overflowRafRef.current = null;
      }
      window.removeEventListener('resize', scheduleSyncOverflow);
      observer?.disconnect();
      mutObserver?.disconnect();
    };
  }, [syncOverflow, scheduleSyncOverflow]);

  return (
    <div
      ref={tapeRef}
      className="ticker-tape num"
      data-overflow-left={overflow.left ? 'true' : undefined}
      data-overflow-right={overflow.right ? 'true' : undefined}
      onScroll={scheduleSyncOverflow}
    >
      {TAPE_SYMBOLS.map((sym) => (
        <TickerTapeButton
          key={sym}
          store={store}
          symbol={sym}
          isActive={activeSymbol === sym}
          onSelect={onSelectSymbol}
        />
      ))}
    </div>
  );
});

const FooterBtcTicker = memo(function FooterBtcTicker({ store }: { store: TickerStore }) {
  const btcTick = useTicker(store, 'BTCUSDT');
  return (
    <span style={{ whiteSpace: 'nowrap', flexShrink: 0 }}>
      BTCUSDT{' '}
      <span style={{ color: btcTick ? 'var(--color-Buy)' : 'var(--color-TertiaryText)' }}>
        {btcTick ? formatSymbolPrice(btcTick.last_price, 'BTCUSDT') : '--'}
      </span>
    </span>
  );
});

export function App({ bridge = defaultBridge }: { bridge?: BcmBridge }) {
  return <MainTerminalApp bridge={bridge} />;
}

function MainTerminalApp({ bridge: rawBridge }: { bridge: BcmBridge }) {
  const bridge = useMemo(() => createCoalescedBridge(rawBridge), [rawBridge]);
  const [tickerStore] = useState(() => createTickerStore());
  const [anomalyStore] = useState(() => createAnomalyStore());
  const [settings, setSettings] = useState<AppSettings>(INITIAL_SETTINGS);
  const settingsRef = useRef<AppSettings>(INITIAL_SETTINGS);
  const lastPersistedSettingsRef = useRef<AppSettings>(INITIAL_SETTINGS);
  const hasPersistedUserSaveRef = useRef(false);
  const lastPersistedSeqRef = useRef(0);
  const settingsHydratedRef = useRef(false);
  const settingsTempUnlockedRef = useRef(false);
  const [settingsTempUnlocked, setSettingsTempUnlocked] = useState(false);
  const [settingsReady, setSettingsReady] = useState(false);
  const [settingsLoadError, setSettingsLoadError] = useState<string | null>(null);
  const [partialLoadWarnings, setPartialLoadWarnings] = useState<string[]>([]);
  const [retryingDb, setRetryingDb] = useState(false);
  const [resettingCorruptSettings, setResettingCorruptSettings] = useState(false);
  const [resettingCorruptAnomalyCfg, setResettingCorruptAnomalyCfg] = useState(false);
  const [dismissedStartupBanner, setDismissedStartupBanner] = useState(false);
  const [themePersistWarning, setThemePersistWarning] = useState<string | null>(null);
  const [actionPersistWarning, setActionPersistWarning] = useState<string | null>(null);
  const [secretStatus, setSecretStatus] = useState<SecretStatus | null>(null);
  const [personalApiEpoch, setPersonalApiEpoch] = useState(0);
  const secretStatusUpdatedAtMsRef = useRef(0);
  const [lazyResetSeq, setLazyResetSeq] = useState(0);
  const [resumeResyncSeq, setResumeResyncSeq] = useState(0);
  const [onlineResyncSeq, setOnlineResyncSeq] = useState(0);
  const [sleepWakeEpoch, setSleepWakeEpoch] = useState(0);
  const [isOffline, setIsOffline] = useState<boolean>(
    () => typeof navigator !== 'undefined' && navigator.onLine === false,
  );
  const [wsSubscribeFailures, setWsSubscribeFailures] = useState<string[]>([]);
  const [mobileStatus, setMobileStatus] = useState<import('./bridge/types').MobileMonitoringStatus | null>(null);
  const [androidNotifWarning, setAndroidNotifWarning] = useState<string | null>(null);
  const [dismissedMobileAlertBanner, setDismissedMobileAlertBanner] = useState(false);
  const lastResumeSyncAtRef = useRef(Date.now());
  const isMountedRef = useRef(true);
  const settingsDirtyRef = useRef(false);
  const pendingThemeOverrideRef = useRef<AppSettings['theme'] | null>(null);
  const settingsSaveSeqRef = useRef(0);
  const settingsSaveInFlightRef = useRef(0);
  const lastSettingsOpKindRef = useRef<'save' | 'theme'>('save');
  const alertsSeqRef = useRef(0);
  const priceRulesSeqRef = useRef(0);
  const watchedTradersSeqRef = useRef(0);
  const anomalyConfigSeqRef = useRef(0);
  const watchedSquareCreatorsSeqRef = useRef(0);
  const squareBookmarksSeqRef = useRef(0);
  const endpointsUpdatedByUserRef = useRef(false);
  const endpointPeriodicInFlightRef = useRef(false);
  const endpointHealthSeqRef = useRef(0);
  const [section, setSection] = useState<NavSection>('futures');
  const sectionRef = useRef<NavSection>('futures');
  const [squareResetSeq, setSquareResetSeq] = useState(0);
  const [squareCloseLightboxSeq, setSquareCloseLightboxSeq] = useState(0);
  const [squareLightboxOpen, setSquareLightboxOpen] = useState(false);
  const prevSectionRef = useRef<NavSection>(section);
  const squareCacheBootstrappedRef = useRef(false);
  const coldTabHydratedRef = useRef<{ square: boolean; copy: boolean }>({
    square: false,
    copy: false,
  });
  const coldSquareLoadingRef = useRef(false);
  const coldSquareCacheLoadingRef = useRef(false);
  const coreLoadWarningsRef = useRef<string[]>([]);
  const coldLoadWarningsRef = useRef<string[]>([]);
  const dbReconnectWarningsRef = useRef<string[]>([]);
  const settingsUnlockWarningsRef = useRef<string[]>([]);
  const anomalyUnlockWarningsRef = useRef<string[]>([]);
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [shortcutHelpOpen, setShortcutHelpOpen] = useState(false);
  const drawerOpenRef = useRef(drawerOpen);
  drawerOpenRef.current = drawerOpen;
  const squareLightboxOpenRef = useRef(squareLightboxOpen);
  squareLightboxOpenRef.current = squareLightboxOpen;
  const shortcutHelpOpenRef = useRef(shortcutHelpOpen);
  shortcutHelpOpenRef.current = shortcutHelpOpen;
  const shortcutDialogRef = useRef<HTMLDivElement | null>(null);
  const shortcutCloseBtnRef = useRef<HTMLButtonElement | null>(null);
  const shortcutPrevFocusRef = useRef<HTMLElement | null>(null);
  const appShellRef = useRef<HTMLDivElement | null>(null);
  const headerRef = useRef<HTMLElement | null>(null);
  const topBannersRef = useRef<HTMLDivElement | null>(null);
  const blockingShellInert = drawerOpen || squareLightboxOpen || shortcutHelpOpen;
  const [drawerMounted, setDrawerMounted] = useState(false);
  const [drawerTab, setDrawerTab] = useState<DrawerTabKind>('notify');
  const [updateInfo, setUpdateInfo] = useState<AppUpdateInfo | null>(null);
  const [runtimeProfile, setRuntimeProfile] = useState<RuntimeProfileInfo>({
    profile: null,
    sandbox: false,
    has_alert_overlay: false,
    app_version: '',
    db_degraded: false,
  });
  const [runtimeProfileLoaded, setRuntimeProfileLoaded] = useState(false);
  const runtimeProfileRef = useRef<RuntimeProfileInfo>({
    profile: null,
    sandbox: false,
    has_alert_overlay: false,
    app_version: '',
    db_degraded: false,
  });
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [backgroundCheckingUpdate, setBackgroundCheckingUpdate] = useState(false);
  const [installingUpdate, setInstallingUpdate] = useState(false);
  const [updateProgress, setUpdateProgress] = useState<AppUpdateProgress | null>(null);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const [updateNotice, setUpdateNotice] = useState<string | null>(null);
  const [ignoredUpdateVersion, setIgnoredUpdateVersion] = useState<string | null>(() => {
    try {
      const v = window.localStorage.getItem(
        getProfileScopedStorageKey('bcm.ignored_update_version', null),
      );
      return v && v.trim() ? v.trim() : null;
    } catch {
      return null;
    }
  });
  const updateInfoRef = useRef<AppUpdateInfo | null>(null);
  updateInfoRef.current = updateInfo;
  const updateCheckSeqRef = useRef(0);
  const updateInFlightSeqRef = useRef(0);
  const checkingUpdateInFlightRef = useRef(false);
  const installingUpdateInFlightRef = useRef(false);
  const initialUpdateCheckFailedRef = useRef(false);
  const [activeToast, setActiveToast] = useState<{
    event: AlertEvent;
    explicitDemo: boolean;
    overlayFallback?: boolean;
  } | null>(null);
  const [feishuAlarmStatus, setFeishuAlarmStatus] = useState<FeishuAlarmStatus | null>(null);
  const [alertHistory, setAlertHistory] = useState<StoredAlertRecord[]>([]);
  const [endpoints, setEndpoints] = useState<EndpointHealth[]>([]);
  const [proxySwitching, setProxySwitching] = useState(false);
  const proxySwitchingRef = useRef(false);
  const [watchedTraders, setWatchedTraders] = useState<WatchedTraderRecord[]>([]);
  const [watchedTradersHydrated, setWatchedTradersHydrated] = useState(false);
  const [onboardingDismissed, setOnboardingDismissed] = useState<boolean>(() => {
    try {
      return (
        window.localStorage.getItem(
          getProfileScopedStorageKey('bcm.onboarding_dismissed_v1', null),
        ) === '1'
      );
    } catch {
      return false;
    }
  });
  const watchedTradersRef = useRef<WatchedTraderRecord[]>([]);
  const [traderSnapshots, setTraderSnapshots] = useState<Record<string, TraderFullSnapshot>>({});
  const [cachedCopyLobbyEntry, setCachedCopyLobbyEntry] = useState<{
    page: LobbyPage;
    updatedAtMs: number;
  } | null>(null);
  const traderSnapshotsRef = useRef<Record<string, TraderFullSnapshot>>({});
  const pendingDeltaHydrateRef = useRef<Set<string>>(new Set());
  const [benchmarkTraderId, setBenchmarkTraderId] = useState<string | null>(null);
  const benchmarkTraderIdRef = useRef<string | null>(null);
  const activeCopyTraderIdRef = useRef<string | null>(null);
  const [elfAnomalies, setElfAnomalies] = useState<ElfAnomalyItem[]>([]);
  const [priceRules, setPriceRules] = useState<PriceAlertRule[]>([]);
  const [anomalyConfig, setAnomalyConfig] = useState<AnomalyRuleConfig>(DEFAULT_ANOMALY_CONFIG);
  const [btcDerivatives, setBtcDerivatives] = useState<DerivativesOverview | null>(null);
  const [btcDerivativesUpdatedAtMs, setBtcDerivativesUpdatedAtMs] = useState<number>(0);
  const [bottomTab, setBottomTab] = useState<'alerts' | 'watched_positions' | 'personal_compare'>(
    'watched_positions',
  );
  const [futuresTraderOverlayJumpSeq, setFuturesTraderOverlayJumpSeq] = useState(0);
  const [futuresTraderOverlayClearSeq, setFuturesTraderOverlayClearSeq] = useState(0);
  const [futuresBottomJumpSeq, setFuturesBottomJumpSeq] = useState(0);
  const skipNextSectionScrollResetRef = useRef(false);
  const [activeSymbol, setActiveSymbol] = useState<string>('BTCUSDT');
  const activeSymbolRef = useRef<string>('BTCUSDT');
  const [dataSymbol, setDataSymbol] = useState<string>('BTCUSDT');
  const [dataSubTabRequest, setDataSubTabRequest] = useState<{
    tab: 'dashboard' | 'rules';
    seq: number;
  }>({ tab: 'dashboard', seq: 0 });
  const [futuresInterval, setFuturesInterval] = useState<FuturesInterval>('15m');
  const futuresMarketCacheRef = useRef<Map<string, FuturesMarketCacheEntry>>(new Map());
  const futuresDerivCacheRef = useRef<Map<string, FuturesDerivativesCacheEntry>>(new Map());
  const futuresViewPrefsRef = useRef<Partial<FuturesViewPrefs>>({});
  const [strategyBacktestSyncSeq, setStrategyBacktestSyncSeq] = useState(0);
  const strategyBacktestTicketRef = useRef(0);
  const strategyMutationTicketRef = useRef(0);
  const memeScanTicketRef = useRef(0);
  const [memeScanSyncSeq, setMemeScanSyncSeq] = useState(0);
  const copyWatchTicketRef = useRef(0);
  const copyActionErrorSeqRef = useRef(0);
  const [copyPendingActionError, setCopyPendingActionError] =
    useState<CopyPersistedActionError | null>(null);
  const btcDerivEpochRef = useRef(0);
  const [proxyCacheEpoch, setProxyCacheEpoch] = useState(0);
  const strategyCacheRef = useRef<StrategyViewCache>({
    state: null,
    secretStatus: null,
    reports: [],
    selectedReportPreset: 'RegimeAdaptive',
    btSymbol: 'BTCUSDT',
    btInterval: '15m',
    btLimit: 500,
  });
  const [watchedSquareCreators, setWatchedSquareCreators] = useState<WatchedSquareCreatorRecord[]>([]);
  const [squareBookmarks, setSquareBookmarks] = useState<SquarePost[]>([]);
  const [cachedSquarePosts, setCachedSquarePosts] = useState<SquarePost[]>([]);
  const cachedSquarePostsRef = useRef<SquarePost[]>([]);
  const [liveSquarePosts, setLiveSquarePosts] = useState<SquarePost[]>([]);
  const squareContextRef = useRef<SquareViewContext>({
    leftTab: 'discover',
    selectedCoin: '全部',
    keywordFilter: '',
    selectedCreatorFilter: null,
    feedPosts: [],
    pageIndex: 1,
    hasMoreFeed: false,
    detailPost: null,
    comments: [],
    commentPage: 1,
    hasMoreComments: false,
    feedScrollY: 0,
  });
  const academyContextRef = useRef<Partial<AcademyViewContext>>({});
  const [isMobile, setIsMobile] = useState<boolean>(() =>
    typeof window !== 'undefined' && typeof window.matchMedia === 'function'
      ? window.matchMedia('(max-width: 767px)').matches
      : false,
  );

  traderSnapshotsRef.current = traderSnapshots;
  activeSymbolRef.current = activeSymbol;
  watchedTradersRef.current = watchedTraders;
  benchmarkTraderIdRef.current = benchmarkTraderId;
  cachedSquarePostsRef.current = cachedSquarePosts;
  sectionRef.current = section;

  useEffect(() => {
    if (typeof document !== 'undefined') {
      document.body.setAttribute('data-section', section);
    }
    if (prevSectionRef.current !== section) {
      prevSectionRef.current = section;
      const restoringSquareFeed =
        section === 'square' &&
        squareContextRef.current.detailPost === null &&
        (squareContextRef.current.feedScrollY ?? 0) > 0;
      if (skipNextSectionScrollResetRef.current) {
        skipNextSectionScrollResetRef.current = false;
      } else if (!restoringSquareFeed) {
        resetWindowScrollTop();
      }
    }
    if (section !== 'futures') {
      setFuturesBottomJumpSeq(0);
    }
  }, [section]);

  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return;
    const mql = window.matchMedia('(max-width: 767px)');
    const onChange = (ev: MediaQueryListEvent) => setIsMobile(ev.matches);
    mql.addEventListener?.('change', onChange);
    return () => mql.removeEventListener?.('change', onChange);
  }, []);

  const applyPartialLoadWarnings = useCallback(
    (
      source: 'core' | 'cold' | 'dbReconnect' | 'settingsUnlock' | 'anomalyUnlock',
      labels: string[],
    ) => {
      if (source === 'core') {
        coreLoadWarningsRef.current = labels;
      } else if (source === 'cold') {
        coldLoadWarningsRef.current = labels;
      } else if (source === 'dbReconnect') {
        dbReconnectWarningsRef.current = labels;
      } else if (source === 'settingsUnlock') {
        settingsUnlockWarningsRef.current = labels;
      } else {
        anomalyUnlockWarningsRef.current = labels;
      }
      const next = Array.from(
        new Set([
          ...coreLoadWarningsRef.current,
          ...coldLoadWarningsRef.current,
          ...dbReconnectWarningsRef.current,
          ...settingsUnlockWarningsRef.current,
          ...anomalyUnlockWarningsRef.current,
        ]),
      );
      setPartialLoadWarnings((prev) =>
        prev.length === next.length && prev.every((v, idx) => v === next[idx]) ? prev : next,
      );
    },
    [],
  );

  const loadColdTabPersistedLists = useCallback(
    (options?: {
      preferDiskAuthority?: boolean;
      target?: 'all' | 'square' | 'copy';
      force?: boolean;
      markEmptySquareChecked?: boolean;
    }) => {
      const target = options?.target ?? 'all';
      const force = Boolean(options?.force);
      const wantSquare = target === 'all' || target === 'square';
      const wantCopy = target === 'all' || target === 'copy';

      const fetchSquare =
        wantSquare && (force || !coldTabHydratedRef.current.square) && !coldSquareLoadingRef.current;
      const fetchSquareCache =
        wantSquare &&
        (force ||
          (!squareCacheBootstrappedRef.current &&
            cachedSquarePostsRef.current.length === 0 &&
            !coldSquareCacheLoadingRef.current));
      const fetchCopy = wantCopy && (force || !coldTabHydratedRef.current.copy);

      if (!fetchSquare && !fetchSquareCache && !fetchCopy) {
        return Promise.resolve();
      }

      const startupCreatorsSeq = fetchSquare ? ++watchedSquareCreatorsSeqRef.current : 0;
      const startupBookmarksSeq = fetchSquare ? ++squareBookmarksSeqRef.current : 0;
      if (fetchSquare) {
        coldSquareLoadingRef.current = true;
        coldTabHydratedRef.current.square = true;
      }
      if (fetchSquareCache) {
        coldSquareCacheLoadingRef.current = true;
      }
      if (fetchCopy) {
        coldTabHydratedRef.current.copy = true;
      }

      const creatorsP = fetchSquare
        ? bridge.listWatchedSquareCreators()
        : Promise.resolve<WatchedSquareCreatorRecord[] | null>(null);
      const bookmarksP = fetchSquare
        ? bridge.listSquareBookmarks()
        : Promise.resolve<SquarePost[] | null>(null);
      const sqCachedP = fetchSquareCache
        ? bridge.listCachedSquarePosts(60)
        : Promise.resolve<SquarePost[] | null>(null);
      const lobbyP = fetchCopy
        ? bridge.getCachedCopyLobby()
        : Promise.resolve<LobbyPage | null | undefined>(undefined);

      return Promise.allSettled([creatorsP, bookmarksP, sqCachedP, lobbyP]).then(
        ([sqCreatorsRes, sqBookmarksRes, sqCachedRes, cachedLobbyRes]) => {
          if (fetchSquare) {
            coldSquareLoadingRef.current = false;
          }
          if (fetchSquareCache) {
            coldSquareCacheLoadingRef.current = false;
          }
          if (!isMountedRef.current) return;
          const nextColdWarnings: string[] = [];

          if (fetchSquare) {
            if (
              sqCreatorsRes.status === 'fulfilled' &&
              sqCreatorsRes.value !== null &&
              startupCreatorsSeq === watchedSquareCreatorsSeqRef.current
            ) {
              setWatchedSquareCreators(sqCreatorsRes.value);
            } else if (sqCreatorsRes.status === 'rejected') {
              nextColdWarnings.push('广场关注博主');
            }
            if (
              sqBookmarksRes.status === 'fulfilled' &&
              sqBookmarksRes.value !== null &&
              startupBookmarksSeq === squareBookmarksSeqRef.current
            ) {
              setSquareBookmarks(sqBookmarksRes.value);
            } else if (sqBookmarksRes.status === 'rejected') {
              nextColdWarnings.push('广场帖子收藏');
            }
          }

          if (fetchSquareCache) {
            if (sqCachedRes.status === 'fulfilled' && sqCachedRes.value !== null) {
              if (sqCachedRes.value.length > 0 || options?.markEmptySquareChecked) {
                squareCacheBootstrappedRef.current = true;
              }
              if (sqCachedRes.value.length > 0) {
                setCachedSquarePosts((prev) => mergeSquarePosts(prev, sqCachedRes.value!, 60));
              }
            } else if (sqCachedRes.status === 'rejected') {
              nextColdWarnings.push('广场缓存动态');
            }
          }

          if (fetchCopy) {
            if (cachedLobbyRes.status === 'fulfilled') {
              const warmPage = cachedLobbyRes.value;
              if (warmPage) {
                setCachedCopyLobbyEntry((prev) =>
                  options?.preferDiskAuthority
                    ? { page: warmPage, updatedAtMs: 0 }
                    : (prev ?? { page: warmPage, updatedAtMs: 0 }),
                );
              }
            } else if (cachedLobbyRes.status === 'rejected') {
              nextColdWarnings.push('带单大厅缓存');
            }
          }

          // Preserve warnings for cold sub-groups that did not run in this invocation.
          const kept = coldLoadWarningsRef.current.filter((w) => {
            if (!fetchSquare && (w === '广场关注博主' || w === '广场帖子收藏')) return true;
            if (!fetchSquareCache && w === '广场缓存动态') return true;
            if (!fetchCopy && w === '带单大厅缓存') return true;
            return false;
          });
          applyPartialLoadWarnings('cold', [...kept, ...nextColdWarnings]);
        },
      );
    },
    [applyPartialLoadWarnings, bridge],
  );

  useEffect(() => {
    if (section === 'square') {
      void loadColdTabPersistedLists({ target: 'square', markEmptySquareChecked: true });
    } else if (section === 'copy') {
      // CopyTradingView lazily calls getCachedCopyLobby() on mount when cachedLobby is null.
      coldTabHydratedRef.current.copy = true;
    }
  }, [loadColdTabPersistedLists, section]);

  const loadSettingsFromBridge = useCallback(
    (options?: { forceDiskRefresh?: boolean }) => {
      setSettingsLoadError(null);
      return bridge
        .getSettings()
        .then((s) => {
          if (!isMountedRef.current) return;
          settingsHydratedRef.current = true;
          settingsTempUnlockedRef.current = false;
          setSettingsTempUnlocked(false);
          setSettingsReady(true);
          setSettingsLoadError(null);
          if (options?.forceDiskRefresh && settingsSaveInFlightRef.current === 0) {
            settingsDirtyRef.current = false;
            hasPersistedUserSaveRef.current = false;
          }
          const pendingTheme = pendingThemeOverrideRef.current;
          if (pendingTheme !== null) {
            pendingThemeOverrideRef.current = null;
            if (!hasPersistedUserSaveRef.current) {
              lastPersistedSettingsRef.current = s;
            }
            const merged: AppSettings = { ...s, theme: pendingTheme };
            const seq = ++settingsSaveSeqRef.current;
            lastSettingsOpKindRef.current = 'theme';
            settingsDirtyRef.current = true;
            settingsRef.current = merged;
            setSettings(merged);
            document.documentElement.setAttribute(
              'data-theme',
              merged.theme === 'Light' ? 'light' : 'dark',
            );
            settingsSaveInFlightRef.current += 1;
            void bridge
              .saveSettings(merged)
              .then(() => {
                hasPersistedUserSaveRef.current = true;
                setThemePersistWarning(null);
                if (seq > lastPersistedSeqRef.current) {
                  lastPersistedSeqRef.current = seq;
                  lastPersistedSettingsRef.current = merged;
                }
                if (seq === settingsSaveSeqRef.current) {
                  settingsDirtyRef.current = false;
                }
              })
              .catch((err) => {
                console.warn('[bcm] deferred theme saveSettings failed:', err);
                if (!isMountedRef.current) return;
                if (seq === settingsSaveSeqRef.current) {
                  pendingThemeOverrideRef.current = pendingTheme;
                  if (!hasPersistedUserSaveRef.current) {
                    settingsDirtyRef.current = false;
                  }
                  setThemePersistWarning(
                    '主题切换已即时生效，但写入本地配置失败，重启后可能恢复原主题',
                  );
                }
              })
              .finally(() => {
                settingsSaveInFlightRef.current = Math.max(0, settingsSaveInFlightRef.current - 1);
              });
            return;
          }
          if (!settingsDirtyRef.current || (options?.forceDiskRefresh && settingsSaveInFlightRef.current === 0)) {
            settingsDirtyRef.current = false;
            document.documentElement.setAttribute(
              'data-theme',
              s.theme === 'Light' ? 'light' : 'dark',
            );
            if (!hasPersistedUserSaveRef.current) {
              lastPersistedSettingsRef.current = s;
            }
            settingsRef.current = s;
            setSettings(s);
          } else if (!hasPersistedUserSaveRef.current) {
            lastPersistedSettingsRef.current = s;
          }
        })
        .catch((err) => {
          console.warn('[bcm] startup getSettings failed:', err);
          if (!isMountedRef.current) return;
          setSettingsLoadError(formatUserErrorZh(err));
        });
    },
    [bridge],
  );

  const handleUnlockDefaultSettings = useCallback(() => {
    settingsTempUnlockedRef.current = true;
    setSettingsTempUnlocked(true);
    setSettingsReady(true);
    setSettingsLoadError(null);
  }, []);

  const handleConfirmOverwriteDefaultSettings = useCallback(async () => {
    const next = settingsRef.current;
    const seq = ++settingsSaveSeqRef.current;
    lastSettingsOpKindRef.current = 'save';
    settingsSaveInFlightRef.current += 1;
    try {
      await bridge.saveSettings(next);
      hasPersistedUserSaveRef.current = true;
      settingsHydratedRef.current = true;
      settingsTempUnlockedRef.current = false;
      setSettingsTempUnlocked(false);
      setSettingsReady(true);
      setSettingsLoadError(null);
      setThemePersistWarning(null);
      if (seq > lastPersistedSeqRef.current) {
        lastPersistedSeqRef.current = seq;
        lastPersistedSettingsRef.current = next;
      }
      settingsDirtyRef.current = false;
    } finally {
      settingsSaveInFlightRef.current = Math.max(0, settingsSaveInFlightRef.current - 1);
    }
  }, [bridge]);

  const loadStartupPersistedLists = useCallback(
    (
      onNeedsEndpointPoll?: () => void,
      options?: { preferDiskAuthority?: boolean; includeCold?: boolean },
    ) => {
      const startupAlertsSeq = ++alertsSeqRef.current;
      const startupPriceRulesSeq = ++priceRulesSeqRef.current;
      const startupWatchedSeq = ++watchedTradersSeqRef.current;
      const startupAnomalyCfgSeq = ++anomalyConfigSeqRef.current;
      const startupEndpointSeq = ++endpointHealthSeqRef.current;

      const corePromise = Promise.allSettled([
        bridge.getInitialTicks(),
        bridge.listAlerts(10),
        bridge.getEndpointHealth(),
        bridge.listWatchedTraders(),
        bridge.getCachedTraderSnapshots(),
        bridge.listElfAnomalies(120),
        bridge.listPriceAlertRules(),
        bridge.getAnomalyRuleConfig(),
      ]).then(
        ([
          initialRes,
          rowsRes,
          epsRes,
          watchedRes,
          snapsRes,
          elfsRes,
          pRulesRes,
          aCfgRes,
        ]) => {
          if (!isMountedRef.current) return;
          const failedLabels: string[] = [];
          if (initialRes.status === 'fulfilled') {
            tickerStore.setInitial(initialRes.value);
          }
          if (rowsRes.status === 'fulfilled' && startupAlertsSeq === alertsSeqRef.current) {
            setAlertHistory(rowsRes.value);
          } else if (rowsRes.status === 'rejected') {
            failedLabels.push('历史告警记录');
          }
          if (epsRes.status === 'fulfilled' && startupEndpointSeq === endpointHealthSeqRef.current) {
            const eps = epsRes.value;
            if (!endpointsUpdatedByUserRef.current && !proxySwitchingRef.current) {
              setEndpoints((prev) => (areEndpointListsEqual(prev, eps) ? prev : eps));
              if (eps.length === 0 || eps.some((e) => e.latency_ms === null)) {
                onNeedsEndpointPoll?.();
              }
            }
          }
          const watchedFresh =
            watchedRes.status === 'fulfilled' && startupWatchedSeq === watchedTradersSeqRef.current;
          const resolvedWatched = watchedFresh ? watchedRes.value : watchedTradersRef.current;
          const resolvedBench =
            watchedFresh && watchedRes.value.length > 0
              ? (benchmarkTraderIdRef.current ?? watchedRes.value[0].portfolio_id)
              : benchmarkTraderIdRef.current;
          if (watchedFresh) {
            const watched = watchedRes.value;
            watchedTradersRef.current = watched;
            setWatchedTraders(watched);
            setWatchedTradersHydrated(true);
            if (watched.length > 0) {
              setBenchmarkTraderId((prev) => prev ?? watched[0].portfolio_id);
              setOnboardingDismissed(true);
            }
          } else if (watchedRes.status === 'rejected') {
            failedLabels.push('监控带单员列表');
          }
          if (snapsRes.status === 'fulfilled') {
            const nextSnaps: Record<string, TraderFullSnapshot> = {};
            for (const sn of snapsRes.value) {
              nextSnaps[sn.portfolio_id] = sn;
            }
            setTraderSnapshots((prev) =>
              pruneTraderSnapshots(
                options?.preferDiskAuthority ? { ...prev, ...nextSnaps } : { ...nextSnaps, ...prev },
                resolvedWatched,
                resolvedBench,
                activeCopyTraderIdRef.current,
              ),
            );
          } else if (snapsRes.status === 'rejected') {
            failedLabels.push('带单员快照缓存');
          }
          if (elfsRes.status === 'fulfilled') {
            setElfAnomalies((prev) => mergeElfAnomalies(elfsRes.value, prev, 120));
          } else if (elfsRes.status === 'rejected') {
            failedLabels.push('历史异动记录');
          }
          if (pRulesRes.status === 'fulfilled' && startupPriceRulesSeq === priceRulesSeqRef.current) {
            setPriceRules(pRulesRes.value);
          } else if (pRulesRes.status === 'rejected') {
            failedLabels.push('价格预警规则');
          }
          if (aCfgRes.status === 'fulfilled' && startupAnomalyCfgSeq === anomalyConfigSeqRef.current) {
            setAnomalyConfig(aCfgRes.value);
          } else if (aCfgRes.status === 'rejected') {
            failedLabels.push('异动阈值配置');
          }
          applyPartialLoadWarnings('core', failedLabels);
        },
      );

      if (options?.includeCold) {
        return Promise.all([
          corePromise,
          loadColdTabPersistedLists({
            preferDiskAuthority: options.preferDiskAuthority,
            target: 'all',
            force: true,
          }),
        ]).then(() => undefined);
      }
      return corePromise;
    },
    [applyPartialLoadWarnings, bridge, loadColdTabPersistedLists, tickerStore],
  );

  const handleRetryOpenDb = useCallback(async () => {
    if (!bridge.retryOpenPersistentDb || retryingDb) return;
    setRetryingDb(true);
    try {
      const nextProf = await bridge.retryOpenPersistentDb();
      if (!isMountedRef.current) return;
      runtimeProfileRef.current = nextProf;
      setActiveRuntimeStorageProfile(nextProf.profile);
      setRuntimeProfile(nextProf);
      setRuntimeProfileLoaded(true);
      setDismissedStartupBanner(false);
      applyPartialLoadWarnings('dbReconnect', []);
      const diskAuthority = !nextProf.db_degraded;
      await loadSettingsFromBridge({ forceDiskRefresh: diskAuthority });
      await loadStartupPersistedLists(undefined, {
        preferDiskAuthority: diskAuthority,
        includeCold: true,
      });
      if (diskAuthority) {
        strategyCacheRef.current = {
          ...strategyCacheRef.current,
          state: null,
          memeRadarState: null,
          memeRadarUpdatedAtMs: 0,
        };
      }
      void bridge
        .getSecretStatus()
        .then((st) => {
          if (!isMountedRef.current) return;
          const now = Date.now();
          secretStatusUpdatedAtMsRef.current = now;
          setSecretStatus(st);
          strategyCacheRef.current = {
            ...strategyCacheRef.current,
            secretStatus: st,
            secretStatusUpdatedAtMs: now,
          };
        })
        .catch((err) => {
          console.warn('[bcm] handleRetryOpenDb getSecretStatus failed:', err);
        });
    } catch (err) {
      if (!isMountedRef.current) return;
      const errLabel = `磁盘数据库重连(${formatUserErrorZh(err)})`;
      applyPartialLoadWarnings('dbReconnect', [errLabel]);
    } finally {
      if (isMountedRef.current) {
        setRetryingDb(false);
      }
    }
  }, [applyPartialLoadWarnings, bridge, loadSettingsFromBridge, loadStartupPersistedLists, retryingDb]);

  useEffect(() => installAudioUnlockListeners(), []);

  useEffect(() => {
    isMountedRef.current = true;
    let mounted = true;
    let unlistenTicks: (() => void) | undefined;
    let unlistenAlerts: (() => void) | undefined;
    let unlistenSilentAlerts: (() => void) | undefined;
    let unlistenOverlayFallback: (() => void) | undefined;
    let unlistenSnapshots: (() => void) | undefined;
    let unlistenPositionDeltas: (() => void) | undefined;
    let unlistenElf: (() => void) | undefined;
    let unlistenLiq: (() => void) | undefined;
    let unlistenAnomalyWsStatus: (() => void) | undefined;
    let unlistenDeriv: (() => void) | undefined;
    let unlistenSquarePost: (() => void) | undefined;
    let unlistenUpdateProgress: (() => void) | undefined;
    let unlistenMobileStatus: (() => void) | undefined;
    let unlistenAndroidNotifStatus: (() => void) | undefined;
    let unlistenFeishuAlarmState: (() => void) | undefined;
    let endpointRefreshTimer: number | undefined;
    let endpointPeriodicTimer: number | undefined;
    let cancelColdIdle: (() => void) | undefined;
    setWsSubscribeFailures([]);
    const recordListenFailure = (label: string, err: unknown) => {
      console.warn(`[bcm] ${label} subscribe failed:`, err);
      if (!mounted) return;
      setWsSubscribeFailures((prev) => (prev.includes(label) ? prev : [...prev, label]));
    };

    void loadSettingsFromBridge();

    void loadStartupPersistedLists(() => {
      endpointRefreshTimer = window.setTimeout(() => {
        if (!mounted || endpointsUpdatedByUserRef.current || proxySwitchingRef.current) return;
        const epSeq = ++endpointHealthSeqRef.current;
        void bridge
          .getEndpointHealth()
          .then((fresh) => {
            if (
              mounted &&
              !endpointsUpdatedByUserRef.current &&
              !proxySwitchingRef.current &&
              epSeq === endpointHealthSeqRef.current
            ) {
              setEndpoints(fresh);
            }
          })
          .catch((err) => {
            console.warn('[bcm] delayed getEndpointHealth failed:', err);
          });
      }, 3500);
    });

    if (typeof window !== 'undefined' && typeof window.requestIdleCallback === 'function') {
      const idleId = window.requestIdleCallback(
        () => {
          if (mounted) {
            void loadColdTabPersistedLists({ target: 'all' });
          }
        },
        { timeout: 250 },
      );
      cancelColdIdle = () => window.cancelIdleCallback?.(idleId);
    } else if (typeof window !== 'undefined') {
      const coldTimerId = window.setTimeout(() => {
        if (mounted) {
          void loadColdTabPersistedLists({ target: 'all' });
        }
      }, 25);
      cancelColdIdle = () => window.clearTimeout(coldTimerId);
    }

    // Fetch live BTC derivatives overview independently so slow network calls never block theme/settings hydration.
    const initialBtcDerivEpoch = btcDerivEpochRef.current;
    void bridge
      .getDerivativesOverview('BTCUSDT', '5m')
      .then((btcOv) => {
        if (mounted && btcOv && btcDerivEpochRef.current === initialBtcDerivEpoch) {
          const now = Date.now();
          setLruMapEntry(
            futuresDerivCacheRef.current,
            'BTCUSDT',
            { overview: btcOv, updatedAtMs: now },
            MAX_FUTURES_DERIV_CACHE_ENTRIES,
          );
          setBtcDerivatives(btcOv);
          setBtcDerivativesUpdatedAtMs(now);
        }
      })
      .catch((err) => {
        console.warn('[bcm] initial getDerivativesOverview failed:', err);
      });

    void bridge
      .onTickerBatch((batch) => {
        if (!mounted) return;
        tickerStore.applyBatch(batch);
      })
      .then(
        (fn) => {
          if (!mounted) fn();
          else unlistenTicks = fn;
        },
        (err) => {
          recordListenFailure('实时行情推送', err);
        },
      );

    void bridge
      .onAlertEvent((ev) => {
        if (!mounted) return;
        const isExplicitDemo = ev.category === 'SystemTest';
        const overlayHandlesIt =
          settingsRef.current.popup_enabled && runtimeProfileRef.current.has_alert_overlay;
        if (!overlayHandlesIt && (settingsRef.current.popup_enabled || isExplicitDemo)) {
          setActiveToast({ event: ev, explicitDemo: isExplicitDemo });
        }
        if (settingsRef.current.tts_enabled) {
          playAlertAudio(ev, settingsRef.current.alert_sound_mode);
        }
        const alertsSeq = ++alertsSeqRef.current;
        void bridge
          .listAlerts(10)
          .then((rows) => {
            if (mounted && alertsSeq === alertsSeqRef.current) setAlertHistory(rows);
          })
          .catch((err) => {
            console.warn('[bcm] listAlerts after alert event failed:', err);
          });
      })
      .then(
        (fn) => {
          if (!mounted) fn();
          else unlistenAlerts = fn;
        },
        (err) => {
          recordListenFailure('告警事件推送', err);
        },
      );

    void bridge
      .onAlertToastSilentUpdate((ev) => {
        if (!mounted) return;
        setActiveToast((prev) => {
          const overlayHandlesIt =
            settingsRef.current.popup_enabled && runtimeProfileRef.current.has_alert_overlay;
          if (!prev || (overlayHandlesIt && !prev.overlayFallback)) return null;
          if (!settingsRef.current.popup_enabled) {
            return prev.explicitDemo ? prev : null;
          }
          return {
            event: ev,
            explicitDemo: prev.explicitDemo,
            overlayFallback: prev.overlayFallback,
          };
        });
        const alertsSeq = ++alertsSeqRef.current;
        void bridge
          .listAlerts(10)
          .then((rows) => {
            if (mounted && alertsSeq === alertsSeqRef.current) setAlertHistory(rows);
          })
          .catch((err) => {
            console.warn('[bcm] listAlerts after silent alert update failed:', err);
          });
      })
      .then(
        (fn) => {
          if (!mounted) fn();
          else unlistenSilentAlerts = fn;
        },
        (err) => {
          recordListenFailure('静默告警更新', err);
        },
      );

    void bridge
      .onAlertOverlayFallback?.((ev) => {
        if (!mounted) return;
        const isExplicitDemo = ev.category === 'SystemTest';
        if (settingsRef.current.popup_enabled || isExplicitDemo) {
          setActiveToast({
            event: ev,
            explicitDemo: isExplicitDemo,
            overlayFallback: true,
          });
        }
      })
      ?.then(
        (fn) => {
          if (!mounted) fn();
          else unlistenOverlayFallback = fn;
        },
        (err) => {
          console.warn('[bcm] onAlertOverlayFallback subscribe failed:', err);
        },
      );

    void bridge
      .onTraderSnapshotUpdated((snap) => {
        if (!mounted) return;
        setTraderSnapshots((prev) =>
          pruneTraderSnapshots(
            mergeIncomingTraderSnapshot(prev, snap, true),
            watchedTradersRef.current,
            benchmarkTraderIdRef.current,
            activeCopyTraderIdRef.current,
          ),
        );
      })
      .then(
        (fn) => {
          if (!mounted) fn();
          else unlistenSnapshots = fn;
        },
        (err) => {
          recordListenFailure('带单员快照推送', err);
        },
      );

    void bridge
      .onTraderPositionsDelta?.((delta) => {
        if (!mounted) return;
        const hasCached = Boolean(traderSnapshotsRef.current[delta.portfolio_id]);
        if (!hasCached) {
          if (!pendingDeltaHydrateRef.current.has(delta.portfolio_id)) {
            pendingDeltaHydrateRef.current.add(delta.portfolio_id);
            void bridge
              .getTraderSnapshot(delta.portfolio_id, '30D')
              .then((snap) => {
                if (!mounted) return;
                setTraderSnapshots((prev) =>
                  pruneTraderSnapshots(
                    mergeIncomingTraderSnapshot(prev, snap, true),
                    watchedTradersRef.current,
                    benchmarkTraderIdRef.current,
                    activeCopyTraderIdRef.current,
                  ),
                );
              })
              .catch((err) => {
                console.warn('[bcm] hydrate getTraderSnapshot from position delta failed:', err);
              })
              .finally(() => {
                pendingDeltaHydrateRef.current.delete(delta.portfolio_id);
              });
          }
          return;
        }
        setTraderSnapshots((prev) => {
          const existing = prev[delta.portfolio_id];
          if (!existing || delta.fetched_at_ms < snapshotPositionsFetchedAt(existing)) {
            return prev;
          }
          return {
            ...prev,
            [delta.portfolio_id]: {
              ...existing,
              fetched_at_ms: Math.max(existing.fetched_at_ms, delta.fetched_at_ms),
              positions_fetched_at_ms: delta.fetched_at_ms,
              margin_balance_usdt: delta.margin_balance_usdt,
              leverage_summary: delta.leverage_summary,
              positions: delta.positions,
            },
          };
        });
      })
      ?.then(
        (fn) => {
          if (!mounted) fn?.();
          else unlistenPositionDeltas = fn;
        },
        (err) => {
          recordListenFailure('带单员持仓增量', err);
        },
      );

    void bridge
      .onElfAnomalyEvent((item) => {
        if (!mounted) return;
        setElfAnomalies((prev) => mergeElfAnomaly(prev, item, 120));
        if (item.kind === 'PriceTargetHit') {
          const rulesSeq = ++priceRulesSeqRef.current;
          void bridge
            .listPriceAlertRules()
            .then((nextRules) => {
              if (mounted && rulesSeq === priceRulesSeqRef.current) setPriceRules(nextRules);
            })
            .catch((err) => {
              console.warn('[bcm] listPriceAlertRules after PriceTargetHit failed:', err);
            });
        }
      })
      .then(
        (fn) => {
          if (!mounted) fn();
          else unlistenElf = fn;
        },
        (err) => {
          recordListenFailure('短线精灵异动', err);
        },
      );

    void bridge
      .getAnomalyWsStatus?.()
      .then((status) => {
        if (mounted && status) anomalyStore.setWsStatus(status);
      })
      .catch((err) => {
        console.warn('[bcm] startup getAnomalyWsStatus failed:', err);
      });

    void bridge
      .onLiquidationTick((liq) => {
        if (!mounted) return;
        anomalyStore.pushLiquidation(liq);
      })
      .then(
        (fn) => {
          if (!mounted) fn();
          else unlistenLiq = fn;
        },
        (err) => {
          recordListenFailure('全网爆仓流', err);
        },
      );

    void bridge
      .onAnomalyWsStatus?.((status) => {
        if (!mounted) return;
        anomalyStore.setWsStatus(status);
      })
      .then(
        (fn) => {
          if (!mounted) fn();
          else unlistenAnomalyWsStatus = fn;
        },
        (err) => {
          recordListenFailure('异动通道状态', err);
        },
      );

    void bridge
      .onDerivativesOverviewUpdated((ov) => {
        if (!mounted || ov.period !== '5m') return;
        const sym = ov.symbol.toUpperCase();
        const now = Date.now();
        setLruMapEntry(
          futuresDerivCacheRef.current,
          sym,
          { overview: ov, updatedAtMs: now },
          MAX_FUTURES_DERIV_CACHE_ENTRIES,
        );
        if (sym === 'BTCUSDT') {
          btcDerivEpochRef.current += 1;
          setBtcDerivatives(ov);
          setBtcDerivativesUpdatedAtMs(now);
        }
      })
      .then(
        (fn) => {
          if (!mounted) fn();
          else unlistenDeriv = fn;
        },
        (err) => {
          recordListenFailure('衍生品指标推送', err);
        },
      );

    void bridge
      .onSquareNewPost((post) => {
        if (!mounted) return;
        setLiveSquarePosts((prev) => [post, ...prev.filter((p) => p.id !== post.id)].slice(0, 60));
      })
      .then(
        (fn) => {
          if (!mounted) fn();
          else unlistenSquarePost = fn;
        },
        (err) => {
          recordListenFailure('币安广场动态', err);
        },
      );

    void bridge
      .onAppUpdateProgress((progress) => {
        if (!mounted || !installingUpdateInFlightRef.current) return;
        setUpdateProgress(progress);
      })
      .then(
        (fn) => {
          if (!mounted) fn();
          else unlistenUpdateProgress = fn;
        },
        (err) => {
          recordListenFailure('更新下载进度', err);
        },
      );

    void bridge
      .onMobileMonitoringStatus?.((st) => {
        if (!mounted) return;
        setMobileStatus(st);
        if (st.postNotificationsGranted) {
          setAndroidNotifWarning(null);
        }
        if (st.lastStopReason === 'timeout_data_sync_6h' && !st.foregroundServiceActive) {
          setDismissedMobileAlertBanner(false);
        }
      })
      ?.then(
        (fn) => {
          if (!mounted) fn();
          else unlistenMobileStatus = fn;
        },
        (err) => {
          console.warn('[bcm] onMobileMonitoringStatus subscribe failed:', err);
        },
      );

    void bridge
      .onAndroidNotificationStatus?.((ev) => {
        if (!mounted) return;
        if (ev.posted) {
          setAndroidNotifWarning(null);
          setMobileStatus((prev) =>
            prev ? { ...prev, postNotificationsGranted: true } : prev,
          );
        } else if (ev.error) {
          setAndroidNotifWarning(ev.error);
          setDismissedMobileAlertBanner(false);
          if (!ev.permissionGranted) {
            setMobileStatus((prev) =>
              prev ? { ...prev, postNotificationsGranted: false } : prev,
            );
          }
        }
      })
      ?.then(
        (fn) => {
          if (!mounted) fn();
          else unlistenAndroidNotifStatus = fn;
        },
        (err) => {
          console.warn('[bcm] onAndroidNotificationStatus subscribe failed:', err);
        },
      );

    void bridge
      .getFeishuAlarmStatus?.()
      .then((status) => {
        if (mounted) setFeishuAlarmStatus(status);
      })
      .catch((err) => {
        console.warn('[bcm] startup getFeishuAlarmStatus failed:', err);
      });

    void bridge
      .onFeishuAlarmState?.((status) => {
        if (mounted) setFeishuAlarmStatus(status);
      })
      ?.then(
        (fn) => {
          if (!mounted) fn();
          else unlistenFeishuAlarmState = fn;
        },
        (err) => {
          console.warn('[bcm] onFeishuAlarmState subscribe failed:', err);
        },
      );

    endpointPeriodicTimer = window.setInterval(() => {
      if (!mounted || proxySwitchingRef.current || endpointPeriodicInFlightRef.current) return;
      if (typeof document !== 'undefined' && document.hidden) return;
      endpointPeriodicInFlightRef.current = true;
      const epSeq = ++endpointHealthSeqRef.current;
      void bridge
        .getEndpointHealth()
        .then((fresh) => {
          if (
            mounted &&
            !proxySwitchingRef.current &&
            epSeq === endpointHealthSeqRef.current
          ) {
            setEndpoints((prev) => (areEndpointListsEqual(prev, fresh) ? prev : fresh));
          }
        })
        .catch((err) => {
          console.warn('[bcm] periodic getEndpointHealth failed:', err);
        })
        .finally(() => {
          if (mounted) {
            endpointPeriodicInFlightRef.current = false;
          }
        });
    }, 45_000);

    void bridge
      .getRuntimeProfile()
      .then((prof) => {
        if (!mounted) return;
        runtimeProfileRef.current = prof;
        setActiveRuntimeStorageProfile(prof.profile);
        setRuntimeProfile(prof);
        setRuntimeProfileLoaded(true);
        try {
          const scopedKey = getProfileScopedStorageKey('bcm.ignored_update_version', prof.profile);
          const v = window.localStorage.getItem(scopedKey);
          setIgnoredUpdateVersion(v && v.trim() ? v.trim() : null);
          const dismissedOnboardingKey = getProfileScopedStorageKey(
            'bcm.onboarding_dismissed_v1',
            prof.profile,
          );
          if (window.localStorage.getItem(dismissedOnboardingKey) === '1') {
            setOnboardingDismissed(true);
          } else if (watchedTradersRef.current.length === 0) {
            setOnboardingDismissed(false);
          }
        } catch {
          // Ignore storage read errors
        }
        if (!prof.sandbox && bridge.getMobileMonitoringStatus) {
          void bridge
            .getMobileMonitoringStatus()
            .then(async (mst) => {
              if (!mounted) return;
              setMobileStatus(mst);
              if (mst.supported && !mst.postNotificationsGranted && mst.sdkInt >= 33) {
                let alreadyPrompted = false;
                const promptKey = getProfileScopedStorageKey(
                  'bcm.android_notif_perm_prompted',
                  prof.profile,
                );
                try {
                  alreadyPrompted = window.localStorage.getItem(promptKey) === '1';
                } catch {
                  // Ignore storage access errors
                }
                if (!alreadyPrompted && bridge.requestMobileNotificationPermission) {
                  try {
                    window.localStorage.setItem(promptKey, '1');
                  } catch {
                    // Ignore storage write errors
                  }
                  try {
                    const updated = await bridge.requestMobileNotificationPermission();
                    if (mounted) {
                      setMobileStatus(updated);
                      if (updated.postNotificationsGranted) {
                        setAndroidNotifWarning(null);
                      }
                    }
                  } catch (err) {
                    console.warn('[bcm] startup requestMobileNotificationPermission failed:', err);
                  }
                }
              }
            })
            .catch((err) => {
              console.warn('[bcm] startup getMobileMonitoringStatus failed:', err);
            });
        }
        if (!prof.sandbox && !checkingUpdateInFlightRef.current) {
          const seq = ++updateCheckSeqRef.current;
          setBackgroundCheckingUpdate(true);
          void bridge
            .checkAppUpdate()
            .then((info) => {
              if (!mounted || seq !== updateCheckSeqRef.current) return;
              initialUpdateCheckFailedRef.current = false;
              setUpdateInfo(info);
              setUpdateError(null);
            })
            .catch((err) => {
              console.warn('[bcm] background checkAppUpdate failed:', err);
              if (mounted && seq === updateCheckSeqRef.current) {
                initialUpdateCheckFailedRef.current = true;
                setUpdateError(
                  formatUserErrorZh(err, { proxyMode: settingsRef.current.proxy_mode, source: 'github' }),
                );
              }
            })
            .finally(() => {
              if (mounted && seq === updateCheckSeqRef.current) {
                setBackgroundCheckingUpdate(false);
              }
            });
        }
      })
      .catch((err) => {
        console.warn('[bcm] getRuntimeProfile failed:', err);
        if (!mounted) return;
        setActiveRuntimeStorageProfile(null);
        setRuntimeProfileLoaded(true);
        if (!checkingUpdateInFlightRef.current) {
          const seq = ++updateCheckSeqRef.current;
          setBackgroundCheckingUpdate(true);
          void bridge
            .checkAppUpdate()
            .then((info) => {
              if (!mounted || seq !== updateCheckSeqRef.current) return;
              initialUpdateCheckFailedRef.current = false;
              setUpdateInfo(info);
              setUpdateError(null);
            })
            .catch((err) => {
              console.warn('[bcm] background checkAppUpdate fallback failed:', err);
              if (mounted && seq === updateCheckSeqRef.current) {
                initialUpdateCheckFailedRef.current = true;
                setUpdateError(
                  formatUserErrorZh(err, { proxyMode: settingsRef.current.proxy_mode, source: 'github' }),
                );
              }
            })
            .finally(() => {
              if (mounted && seq === updateCheckSeqRef.current) {
                setBackgroundCheckingUpdate(false);
              }
            });
        }
      });

    void bridge
      .getSecretStatus()
      .then((st) => {
        if (!mounted) return;
        const now = Date.now();
        secretStatusUpdatedAtMsRef.current = now;
        setSecretStatus(st);
        strategyCacheRef.current = {
          ...strategyCacheRef.current,
          secretStatus: st,
          secretStatusUpdatedAtMs: now,
        };
      })
      .catch((err) => {
        console.warn('[bcm] startup getSecretStatus failed:', err);
      });

    return () => {
      mounted = false;
      isMountedRef.current = false;
      endpointPeriodicInFlightRef.current = false;
      endpointHealthSeqRef.current += 1;
      if (endpointRefreshTimer !== undefined) {
        window.clearTimeout(endpointRefreshTimer);
      }
      if (endpointPeriodicTimer !== undefined) {
        window.clearInterval(endpointPeriodicTimer);
      }
      cancelColdIdle?.();
      unlistenTicks?.();
      unlistenAlerts?.();
      unlistenSilentAlerts?.();
      unlistenOverlayFallback?.();
      unlistenSnapshots?.();
      unlistenPositionDeltas?.();
      unlistenElf?.();
      unlistenLiq?.();
      unlistenAnomalyWsStatus?.();
      unlistenDeriv?.();
      unlistenSquarePost?.();
      unlistenUpdateProgress?.();
      unlistenMobileStatus?.();
      unlistenAndroidNotifStatus?.();
      unlistenFeishuAlarmState?.();
    };
  }, [bridge, loadColdTabPersistedLists, loadSettingsFromBridge, loadStartupPersistedLists, tickerStore]);

  const handleStopFeishuAlarm = useCallback(async () => {
    setFeishuAlarmStatus((prev) => (prev ? { ...prev, active: false } : prev));
    try {
      if (bridge.stopFeishuAlarm) {
        const next = await bridge.stopFeishuAlarm();
        setFeishuAlarmStatus(next);
      }
    } catch (err) {
      console.warn('[bcm] stopFeishuAlarm failed:', err);
    }
  }, [bridge]);

  const invalidateCrossTabCaches = useCallback(() => {
    invalidateCoalescedBridge(bridge);
    clearFrontendMediaProxyCache();
    futuresMarketCacheRef.current.clear();
    futuresDerivCacheRef.current.clear();
    setBtcDerivativesUpdatedAtMs(0);
    setCachedCopyLobbyEntry((prev) => (prev ? { page: prev.page, updatedAtMs: 0 } : null));
    strategyCacheRef.current = {
      ...strategyCacheRef.current,
      memeRadarState: null,
      memeRadarUpdatedAtMs: 0,
    };
    squareContextRef.current = {
      ...squareContextRef.current,
      feedFetchedAtMs: 0,
      pageIndex: 1,
      hasMoreFeed: false,
    };
  }, [bridge]);

  useEffect(() => {
    if (typeof window === 'undefined' || typeof document === 'undefined') return;
    const refreshBtcAndAnomaly = (label: string) => {
      const resyncBtcEpoch = btcDerivEpochRef.current;
      void bridge
        .getDerivativesOverview('BTCUSDT', '5m', true)
        .then((btcOv) => {
          if (isMountedRef.current && btcOv && btcDerivEpochRef.current === resyncBtcEpoch) {
            const resyncNow = Date.now();
            setLruMapEntry(
              futuresDerivCacheRef.current,
              'BTCUSDT',
              { overview: btcOv, updatedAtMs: resyncNow },
              MAX_FUTURES_DERIV_CACHE_ENTRIES,
            );
            setBtcDerivatives(btcOv);
            setBtcDerivativesUpdatedAtMs(resyncNow);
          }
        })
        .catch((err) => {
          console.warn(`[bcm] ${label} getDerivativesOverview failed:`, err);
        });
      void bridge
        .getAnomalyWsStatus?.()
        .then((status) => {
          if (isMountedRef.current && status) {
            anomalyStore.setWsStatus(status);
          }
        })
        .catch((err) => {
          console.warn(`[bcm] ${label} getAnomalyWsStatus failed:`, err);
        });
    };
    const triggerResumeResync = (forceImmediate: boolean) => {
      const now = Date.now();
      const elapsed = now - lastResumeSyncAtRef.current;
      if (!forceImmediate && elapsed < 10_000) {
        return;
      }
      lastResumeSyncAtRef.current = now;
      if (!settingsHydratedRef.current) {
        void loadSettingsFromBridge();
      }
      if (forceImmediate) {
        invalidateCrossTabCaches();
        void loadStartupPersistedLists(undefined, { includeCold: true });
        refreshBtcAndAnomaly('online resync');
        if (
          initialUpdateCheckFailedRef.current &&
          !runtimeProfileRef.current.sandbox &&
          !checkingUpdateInFlightRef.current
        ) {
          checkingUpdateInFlightRef.current = true;
          const inFlightSeq = ++updateInFlightSeqRef.current;
          const seq = ++updateCheckSeqRef.current;
          setBackgroundCheckingUpdate(true);
          void bridge
            .checkAppUpdate()
            .then((info) => {
              if (!isMountedRef.current || seq !== updateCheckSeqRef.current) return;
              initialUpdateCheckFailedRef.current = false;
              setUpdateInfo(info);
              setUpdateError(null);
            })
            .catch((err) => {
              console.warn('[bcm] online resync checkAppUpdate failed:', err);
              if (isMountedRef.current && seq === updateCheckSeqRef.current) {
                setUpdateError(
                  formatUserErrorZh(err, { proxyMode: settingsRef.current.proxy_mode, source: 'github' }),
                );
              }
            })
            .finally(() => {
              if (inFlightSeq === updateInFlightSeqRef.current) {
                checkingUpdateInFlightRef.current = false;
              }
              if (isMountedRef.current && seq === updateCheckSeqRef.current) {
                setBackgroundCheckingUpdate(false);
              }
            });
        }
        setOnlineResyncSeq((n) => n + 1);
        return;
      }
      if (elapsed >= 120_000) {
        invalidateCrossTabCaches();
        void bridge
          .getInitialTicks()
          .then((ticks) => {
            if (isMountedRef.current) {
              tickerStore.setInitial(ticks);
            }
          })
          .catch((err) => {
            console.warn('[bcm] resume getInitialTicks failed:', err);
          });
        refreshBtcAndAnomaly('resume');
        const resyncAlertsSeq = ++alertsSeqRef.current;
        void bridge
          .listAlerts(10)
          .then((rows) => {
            if (isMountedRef.current && resyncAlertsSeq === alertsSeqRef.current) {
              setAlertHistory(rows);
            }
          })
          .catch((err) => {
            console.warn('[bcm] resume listAlerts failed:', err);
          });
        const resumeEpSeq = ++endpointHealthSeqRef.current;
        void bridge
          .getEndpointHealth()
          .then((fresh) => {
            if (
              isMountedRef.current &&
              !proxySwitchingRef.current &&
              resumeEpSeq === endpointHealthSeqRef.current
            ) {
              setEndpoints((prev) => (areEndpointListsEqual(prev, fresh) ? prev : fresh));
            }
          })
          .catch((err) => {
            console.warn('[bcm] resume getEndpointHealth failed:', err);
          });
        setSleepWakeEpoch((n) => n + 1);
      }
      if (sectionRef.current === 'futures') {
        setResumeResyncSeq((n) => n + 1);
      }
    };
    const onVisibilityChange = () => {
      if (document.visibilityState === 'visible') {
        triggerResumeResync(false);
      }
    };
    const onFocus = () => {
      triggerResumeResync(false);
    };
    const onOnline = () => {
      setIsOffline(false);
      triggerResumeResync(true);
    };
    const onOffline = () => {
      setIsOffline(true);
    };
    document.addEventListener('visibilitychange', onVisibilityChange);
    window.addEventListener('focus', onFocus);
    window.addEventListener('online', onOnline);
    window.addEventListener('offline', onOffline);
    return () => {
      document.removeEventListener('visibilitychange', onVisibilityChange);
      window.removeEventListener('focus', onFocus);
      window.removeEventListener('online', onOnline);
      window.removeEventListener('offline', onOffline);
    };
  }, [anomalyStore, bridge, invalidateCrossTabCaches, loadSettingsFromBridge, loadStartupPersistedLists, tickerStore]);

  useEffect(() => {
    const overlayHandlesIt = settings.popup_enabled && runtimeProfile.has_alert_overlay;
    if (
      (overlayHandlesIt && !activeToast?.overlayFallback) ||
      (!settings.popup_enabled && !activeToast?.explicitDemo)
    ) {
      if (activeToast) setActiveToast(null);
      return;
    }
    if (!activeToast) return;
    const timer = window.setTimeout(() => {
      setActiveToast(null);
    }, 6000);
    return () => window.clearTimeout(timer);
  }, [activeToast, runtimeProfile.has_alert_overlay, settings.popup_enabled]);

  const applyThemeAttribute = useCallback((theme: AppSettings['theme']) => {
    document.documentElement.setAttribute(
      'data-theme',
      theme === 'Light' ? 'light' : 'dark',
    );
  }, []);

  const handleIgnoreUpdateVersion = useCallback((version: string) => {
    const clean = version.trim();
    if (!clean) return;
    setIgnoredUpdateVersion(clean);
    try {
      window.localStorage.setItem(
        getProfileScopedStorageKey('bcm.ignored_update_version', runtimeProfileRef.current.profile),
        clean,
      );
    } catch {
      // Ignore storage quota errors in restricted webviews.
    }
  }, []);

  const handleClearIgnoredUpdateVersion = useCallback(() => {
    setIgnoredUpdateVersion(null);
    try {
      window.localStorage.removeItem(
        getProfileScopedStorageKey('bcm.ignored_update_version', runtimeProfileRef.current.profile),
      );
    } catch {
      // Ignore storage quota errors in restricted webviews.
    }
  }, []);

  const handleCheckUpdate = useCallback(async () => {
    if (checkingUpdateInFlightRef.current) return;
    checkingUpdateInFlightRef.current = true;
    const inFlightSeq = ++updateInFlightSeqRef.current;
    const seq = ++updateCheckSeqRef.current;
    setBackgroundCheckingUpdate(false);
    setCheckingUpdate(true);
    setUpdateError(null);
    setUpdateNotice(null);
    try {
      const info = await bridge.checkAppUpdate();
      if (!isMountedRef.current || seq !== updateCheckSeqRef.current) return;
      initialUpdateCheckFailedRef.current = false;
      setUpdateInfo(info);
    } catch (err) {
      if (!isMountedRef.current || seq !== updateCheckSeqRef.current) return;
      setUpdateError(formatUserErrorZh(err, { proxyMode: settingsRef.current.proxy_mode, source: 'github' }));
    } finally {
      if (inFlightSeq === updateInFlightSeqRef.current) {
        checkingUpdateInFlightRef.current = false;
      }
      if (isMountedRef.current && seq === updateCheckSeqRef.current) {
        setCheckingUpdate(false);
      }
    }
  }, [bridge]);

  const handleProxyReapplied = useCallback(() => {
    endpointHealthSeqRef.current += 1;
    invalidateCrossTabCaches();
    setProxyCacheEpoch((n) => n + 1);
  }, [invalidateCrossTabCaches]);

  const handleResetCorruptSettingsAndUnlock = useCallback(async () => {
    if (!bridge.resetCorruptSettingsAndUnlock || resettingCorruptSettings) return;
    setResettingCorruptSettings(true);
    try {
      const next = await bridge.resetCorruptSettingsAndUnlock();
      if (!isMountedRef.current) return;
      const prevProxyMode = lastPersistedSettingsRef.current.proxy_mode;
      const seq = ++settingsSaveSeqRef.current;
      hasPersistedUserSaveRef.current = true;
      settingsDirtyRef.current = false;
      lastPersistedSeqRef.current = seq;
      lastPersistedSettingsRef.current = next;
      settingsRef.current = next;
      settingsTempUnlockedRef.current = false;
      setSettingsTempUnlocked(false);
      settingsHydratedRef.current = true;
      setSettingsReady(true);
      setSettingsLoadError(null);
      setSettings(next);
      applyThemeAttribute(next.theme);
      pendingThemeOverrideRef.current = null;
      setThemePersistWarning(null);
      setActionPersistWarning(null);
      applyPartialLoadWarnings('settingsUnlock', []);
      setRuntimeProfile((prev) => {
        if (!prev.startup_warnings?.length) return prev;
        const filtered = prev.startup_warnings.filter(
          (w) =>
            !w.includes('启动读取基础配置失败') &&
            !w.startsWith('自定义代理凭据') &&
            !w.startsWith('自定义代理配置加载失败'),
        );
        return filtered.length === prev.startup_warnings.length
          ? prev
          : { ...prev, startup_warnings: filtered.length > 0 ? filtered : undefined };
      });
      if (!isSameProxyMode(prevProxyMode, next.proxy_mode)) {
        handleProxyReapplied();
      }
    } catch (err) {
      if (!isMountedRef.current) return;
      const errLabel = `基础配置持久化解锁(${formatUserErrorZh(err)})`;
      applyPartialLoadWarnings('settingsUnlock', [errLabel]);
    } finally {
      if (isMountedRef.current) {
        setResettingCorruptSettings(false);
      }
    }
  }, [applyPartialLoadWarnings, bridge, handleProxyReapplied, resettingCorruptSettings]);

  const handleResetCorruptAnomalyConfigAndUnlock = useCallback(async () => {
    if (!bridge.resetCorruptAnomalyConfigAndUnlock || resettingCorruptAnomalyCfg) return;
    setResettingCorruptAnomalyCfg(true);
    try {
      const nextCfg = await bridge.resetCorruptAnomalyConfigAndUnlock();
      if (!isMountedRef.current) return;
      anomalyConfigSeqRef.current += 1;
      setAnomalyConfig(nextCfg);
      applyPartialLoadWarnings('anomalyUnlock', []);
      setRuntimeProfile((prev) => {
        if (!prev.startup_warnings?.length) return prev;
        const filtered = prev.startup_warnings.filter(
          (w) => !w.includes('启动读取异动规则配置失败'),
        );
        return filtered.length === prev.startup_warnings.length
          ? prev
          : { ...prev, startup_warnings: filtered.length > 0 ? filtered : undefined };
      });
    } catch (err) {
      if (!isMountedRef.current) return;
      const errLabel = `异动规则持久化解锁(${formatUserErrorZh(err)})`;
      applyPartialLoadWarnings('anomalyUnlock', [errLabel]);
    } finally {
      if (isMountedRef.current) {
        setResettingCorruptAnomalyCfg(false);
      }
    }
  }, [applyPartialLoadWarnings, bridge, resettingCorruptAnomalyCfg]);

  const handleSaveSettings = useCallback(
    async (next: AppSettings) => {
      if (settingsTempUnlockedRef.current) {
        throw new Error(
          '当前处于未读取磁盘原配置的临时默认浏览态，已阻止自动落盘以防覆盖真实设置；请先点击「重试读取」或「确认覆盖磁盘配置」',
        );
      }
      if (!settingsHydratedRef.current) {
        throw new Error('本地配置尚在加载中，请稍候再试');
      }
      const seq = ++settingsSaveSeqRef.current;
      lastSettingsOpKindRef.current = 'save';
      settingsRef.current = next;
      setSettings(next);
      applyThemeAttribute(next.theme);
      pendingThemeOverrideRef.current = null;
      settingsDirtyRef.current = true;
      try {
        const prevProxyMode = lastPersistedSettingsRef.current.proxy_mode;
        settingsSaveInFlightRef.current += 1;
        await bridge.saveSettings(next);
        hasPersistedUserSaveRef.current = true;
        setThemePersistWarning(null);
        setActionPersistWarning(null);
        if (seq > lastPersistedSeqRef.current) {
          lastPersistedSeqRef.current = seq;
          lastPersistedSettingsRef.current = next;
        }
        if (seq === settingsSaveSeqRef.current) {
          settingsDirtyRef.current = false;
        }
        setRuntimeProfile((prev) => {
          if (!prev.startup_warnings?.length) return prev;
          const filtered = prev.startup_warnings.filter(
            (w) => !w.startsWith('自定义代理凭据') && !w.startsWith('自定义代理配置加载失败'),
          );
          return filtered.length === prev.startup_warnings.length
            ? prev
            : { ...prev, startup_warnings: filtered.length > 0 ? filtered : undefined };
        });
        if (!isSameProxyMode(prevProxyMode, next.proxy_mode)) {
          handleProxyReapplied();
          if (
            !updateInfoRef.current &&
            !runtimeProfileRef.current.sandbox &&
            !checkingUpdateInFlightRef.current
          ) {
            checkingUpdateInFlightRef.current = true;
            const inFlightSeq = ++updateInFlightSeqRef.current;
            const checkSeq = ++updateCheckSeqRef.current;
            setBackgroundCheckingUpdate(false);
            setCheckingUpdate(true);
            setUpdateError(null);
            void bridge
              .checkAppUpdate()
              .then((info) => {
                if (isMountedRef.current && checkSeq === updateCheckSeqRef.current) {
                  initialUpdateCheckFailedRef.current = false;
                  setUpdateInfo(info);
                  setUpdateError(null);
                }
              })
              .catch((err) => {
                console.warn('[bcm] proxy-switch checkAppUpdate failed:', err);
                if (isMountedRef.current && checkSeq === updateCheckSeqRef.current) {
                  setUpdateError(formatUserErrorZh(err, { proxyMode: next.proxy_mode, source: 'github' }));
                }
              })
              .finally(() => {
                if (inFlightSeq === updateInFlightSeqRef.current) {
                  checkingUpdateInFlightRef.current = false;
                }
                if (isMountedRef.current && checkSeq === updateCheckSeqRef.current) {
                  setCheckingUpdate(false);
                }
              });
          }
        }
      } catch (err) {
        if (seq === settingsSaveSeqRef.current) {
          const rollback = lastPersistedSettingsRef.current;
          settingsRef.current = rollback;
          setSettings(rollback);
          applyThemeAttribute(rollback.theme);
        }
        throw err;
      } finally {
        settingsSaveInFlightRef.current = Math.max(0, settingsSaveInFlightRef.current - 1);
        if (
          settingsSaveInFlightRef.current === 0 &&
          lastSettingsOpKindRef.current === 'save' &&
          settingsRef.current !== lastPersistedSettingsRef.current
        ) {
          const confirmed = lastPersistedSettingsRef.current;
          settingsRef.current = confirmed;
          setSettings(confirmed);
          applyThemeAttribute(confirmed.theme);
        }
      }
    },
    [applyThemeAttribute, bridge, handleProxyReapplied],
  );

  const handleToggleTheme = async () => {
    const current = settingsRef.current;
    const baseTheme = pendingThemeOverrideRef.current ?? current.theme;
    const nextTheme = baseTheme === 'Dark' ? 'Light' : 'Dark';
    const next: AppSettings = { ...current, theme: nextTheme };
    const seq = ++settingsSaveSeqRef.current;
    lastSettingsOpKindRef.current = 'theme';
    settingsRef.current = next;
    setSettings(next);
    applyThemeAttribute(nextTheme);
    if (!settingsHydratedRef.current) {
      // Defer disk persistence until initial getSettings() hydrates so we never clobber saved user settings with INITIAL_SETTINGS.
      pendingThemeOverrideRef.current = nextTheme;
      return;
    }
    pendingThemeOverrideRef.current = null;
    settingsDirtyRef.current = true;
    settingsSaveInFlightRef.current += 1;
    try {
      await bridge.saveSettings(next);
      hasPersistedUserSaveRef.current = true;
      setThemePersistWarning(null);
      if (seq > lastPersistedSeqRef.current) {
        lastPersistedSeqRef.current = seq;
        lastPersistedSettingsRef.current = next;
      }
      if (seq === settingsSaveSeqRef.current) {
        settingsDirtyRef.current = false;
      }
    } catch {
      // If an unpersisted invalid draft (e.g. pending custom proxy) rode along, fall back to
      // persisting the theme change on top of the last known valid settings so invalid drafts don't stick.
      if (seq === settingsSaveSeqRef.current) {
        const fallback: AppSettings = { ...lastPersistedSettingsRef.current, theme: nextTheme };
        try {
          await bridge.saveSettings(fallback);
          hasPersistedUserSaveRef.current = true;
          setThemePersistWarning(null);
          if (seq > lastPersistedSeqRef.current) {
            lastPersistedSeqRef.current = seq;
            lastPersistedSettingsRef.current = fallback;
          }
          if (seq === settingsSaveSeqRef.current) {
            settingsDirtyRef.current = false;
            settingsRef.current = fallback;
            setSettings(fallback);
            applyThemeAttribute(nextTheme);
          }
        } catch (fallbackErr) {
          // Keep immediate visual theme switch responsive even if backend persistence fails transiently,
          // and surface a non-blocking warning so the user knows the theme may revert on restart.
          console.warn('[bcm] handleToggleTheme fallback saveSettings failed:', fallbackErr);
          if (seq === settingsSaveSeqRef.current) {
            setThemePersistWarning('主题切换已即时生效，但写入本地配置失败，重启后可能恢复原主题');
          }
        }
      }
    } finally {
      settingsSaveInFlightRef.current = Math.max(0, settingsSaveInFlightRef.current - 1);
    }
  };

  const handleTriggerDemo = useCallback(async () => {
    try {
      await bridge.triggerDemoAlert();
      const alertsSeq = ++alertsSeqRef.current;
      const rows = await bridge.listAlerts(10);
      if (alertsSeq === alertsSeqRef.current) {
        setAlertHistory(rows);
      }
      const overlayHandlesIt =
        settingsRef.current.popup_enabled && runtimeProfileRef.current.has_alert_overlay;
      if (!overlayHandlesIt) {
        const demoRow = rows.find((r) => r.event.category === 'SystemTest');
        const demoEvent: AlertEvent = demoRow?.event ?? {
          id: `demo-${Date.now()}`,
          category: 'SystemTest',
          severity: 'CriticalPhone',
          cooldown_key: 'DEMO:BTCUSDT',
          title: 'BTCUSDT 重点信号置顶与语音联动演示',
          summary: '带单员建仓 / 短线精灵急跌触发时将置顶弹出并按配置拨打国内直呼语音电话。',
          symbol: 'BTCUSDT',
          timestamp_ms: Date.now(),
        };
        setActiveToast((prev) =>
          prev?.explicitDemo && prev.event.id === demoEvent.id
            ? prev
            : { event: demoEvent, explicitDemo: true },
        );
      }
    } catch (err) {
      console.warn('[bcm] handleTriggerDemo failed:', err);
      const errMsg = formatUserErrorZh(err, { proxyMode: settingsRef.current.proxy_mode });
      setActiveToast({
        event: {
          id: `demo-err-${Date.now()}`,
          category: 'SystemTest',
          severity: 'Important',
          cooldown_key: 'DEMO:ERROR',
          title: '模拟信号演示触发失败',
          summary: errMsg,
          symbol: null,
          timestamp_ms: Date.now(),
        },
        explicitDemo: true,
      });
    }
  }, [bridge]);

  const openDrawer = useCallback((tab: DrawerTabKind = 'notify') => {
    setSquareCloseLightboxSeq((n) => n + 1);
    setSquareLightboxOpen(false);
    setShortcutHelpOpen(false);
    setDrawerTab(tab);
    setDrawerMounted(true);
    setDrawerOpen(true);
  }, []);

  const handleCloseDrawer = useCallback(() => {
    setDrawerOpen(false);
  }, []);

  const handleOpenSettingsDrawer = useCallback(() => {
    openDrawer('notify');
  }, [openDrawer]);

  const handleOpenNetworkDrawer = useCallback(() => {
    openDrawer('network');
  }, [openDrawer]);

  const handleRetryLoadSettings = useCallback(() => {
    void loadSettingsFromBridge();
  }, [loadSettingsFromBridge]);

  const handleRetryOpenDbAction = useCallback(() => {
    void handleRetryOpenDb();
  }, [handleRetryOpenDb]);

  const handleInstallUpdate = useCallback(async () => {
    if (installingUpdateInFlightRef.current) return;
    installingUpdateInFlightRef.current = true;
    setInstallingUpdate(true);
    setUpdateError(null);
    setUpdateNotice(null);
    setUpdateProgress({ downloaded_bytes: 0, total_bytes: null, percent: null });
    try {
      const installed = await bridge.installAppUpdate();
      if (!isMountedRef.current) return;
      setInstallingUpdate(false);
      setUpdateProgress(null);
      if (!installed) {
        setUpdateInfo((prev) =>
          prev
            ? {
                ...prev,
                update_available: false,
                latest_version: null,
                release_notes: null,
                published_at: null,
              }
            : prev,
        );
        setUpdateNotice('当前暂无可安装的在线更新（远端版本清单未返回可用更新或已是最新版本）');
      } else {
        setUpdateNotice('已启动安装程序，请按系统提示完成更新；若已取消安装或被拦截，可随时点击重试');
      }
    } catch (err) {
      if (!isMountedRef.current) return;
      setUpdateError(formatUserErrorZh(err, { proxyMode: settingsRef.current.proxy_mode, source: 'github' }));
      setInstallingUpdate(false);
      setUpdateProgress(null);
    } finally {
      installingUpdateInFlightRef.current = false;
    }
  }, [bridge]);

  const handleSelectTapeSymbol = useCallback((sym: string) => {
    setActiveSymbol(sym);
    setSection('futures');
  }, []);

  const getCachedMarket = useCallback(
    (key: string) => getLruMapEntry(futuresMarketCacheRef.current, key),
    [],
  );
  const handleCacheMarket = useCallback((key: string, entry: FuturesMarketCacheEntry) => {
    setLruMapEntry(
      futuresMarketCacheRef.current,
      key,
      entry,
      MAX_FUTURES_MARKET_CACHE_ENTRIES,
    );
  }, []);
  const getCachedDerivatives = useCallback(
    (sym: string) => getLruMapEntry(futuresDerivCacheRef.current, sym),
    [],
  );
  const handleCacheDerivatives = useCallback((sym: string, entry: FuturesDerivativesCacheEntry) => {
    setLruMapEntry(
      futuresDerivCacheRef.current,
      sym,
      entry,
      MAX_FUTURES_DERIV_CACHE_ENTRIES,
    );
  }, []);
  const handleBtcDerivativesLoaded = useCallback((ov: DerivativesOverview) => {
    const now = Date.now();
    setLruMapEntry(
      futuresDerivCacheRef.current,
      ov.symbol.toUpperCase(),
      { overview: ov, updatedAtMs: now },
      MAX_FUTURES_DERIV_CACHE_ENTRIES,
    );
    if (ov.symbol.toUpperCase() === 'BTCUSDT' && ov.period === '5m') {
      setBtcDerivatives(ov);
      setBtcDerivativesUpdatedAtMs(now);
    }
  }, []);
  const handleCacheLobby = useCallback((page: LobbyPage, isLive = true) => {
    setCachedCopyLobbyEntry((prev) =>
      isLive ? { page, updatedAtMs: Date.now() } : (prev ?? { page, updatedAtMs: 0 }),
    );
  }, []);
  const handleChangeViewPrefs = useCallback((prefs: Partial<FuturesViewPrefs>) => {
    futuresViewPrefsRef.current = prefs;
  }, []);
  const handleNavigateCopy = useCallback(() => setSection('copy'), []);
  const handleSelectDataSection = useCallback(() => {
    setDataSubTabRequest((prev) =>
      prev.tab === 'dashboard' ? prev : { tab: 'dashboard', seq: prev.seq + 1 },
    );
    setSection('data');
  }, []);
  const handleNavigateData = useCallback((sym?: string, targetTab: 'dashboard' | 'rules' = 'dashboard') => {
    const resolved = sym ? (mapSymbolToUsdmChart(sym) ?? resolveFuturesSymbolInput(sym)?.symbol ?? null) : null;
    const fallback = parseFuturesSymbolInput(activeSymbolRef.current) ?? 'BTCUSDT';
    setDataSymbol(resolved ?? fallback);
    setDataSubTabRequest((prev) => ({ tab: targetTab, seq: prev.seq + 1 }));
    setSection('data');
  }, []);
  const handleOpenFuturesDrawer = useCallback(
    (tab?: 'notify' | 'network' | 'api') => openDrawer(tab ?? 'notify'),
    [openDrawer],
  );
  const dismissOnboarding = useCallback(() => {
    setOnboardingDismissed(true);
    try {
      window.localStorage.setItem(
        getProfileScopedStorageKey(
          'bcm.onboarding_dismissed_v1',
          runtimeProfileRef.current.profile,
        ),
        '1',
      );
    } catch {
      // Ignore storage write errors
    }
  }, []);

  useEffect(() => {
    if (!runtimeProfileLoaded || !watchedTradersHydrated || watchedTraders.length === 0) return;
    dismissOnboarding();
  }, [runtimeProfileLoaded, watchedTradersHydrated, watchedTraders.length, dismissOnboarding]);

  const handleRefreshWatched = useCallback((next: WatchedTraderRecord[]) => {
    watchedTradersSeqRef.current += 1;
    const prevWatched = watchedTradersRef.current;
    const nextIds = new Set(next.map((w) => w.portfolio_id));
    const removedIds = new Set(
      prevWatched.filter((w) => !nextIds.has(w.portfolio_id)).map((w) => w.portfolio_id),
    );
    const hasRemoved = removedIds.size > 0;
    const curBench = benchmarkTraderIdRef.current;
    const nextBench =
      curBench && (nextIds.has(curBench) || !removedIds.has(curBench))
        ? curBench
        : (next[0]?.portfolio_id ?? null);
    watchedTradersRef.current = next;
    benchmarkTraderIdRef.current = nextBench;
    setWatchedTraders(next);
    setWatchedTradersHydrated(true);
    setBenchmarkTraderId(nextBench);
    if (next.length > 0) {
      dismissOnboarding();
    }
    if (hasRemoved) {
      setTraderSnapshots((prev) =>
        pruneTraderSnapshots(prev, next, nextBench, activeCopyTraderIdRef.current),
      );
    }
  }, [dismissOnboarding]);
  const handleActiveCopyTraderChange = useCallback((pid: string | null) => {
    const prevPid = activeCopyTraderIdRef.current;
    activeCopyTraderIdRef.current = pid;
    if (prevPid && pid !== prevPid) {
      setTraderSnapshots((prev) =>
        pruneTraderSnapshots(
          prev,
          watchedTradersRef.current,
          benchmarkTraderIdRef.current,
          pid,
        ),
      );
    }
  }, []);
  const handleCacheSnapshot = useCallback((snap: TraderFullSnapshot) => {
    setTraderSnapshots((prev) =>
      pruneTraderSnapshots(
        mergeIncomingTraderSnapshot(prev, snap, false),
        watchedTradersRef.current,
        benchmarkTraderIdRef.current,
        activeCopyTraderIdRef.current,
      ),
    );
  }, []);
  const handleSelectTraderForFutures = useCallback((pid: string, sym?: string) => {
    setBenchmarkTraderId(pid);
    const preferred = sym
      ? (mapSymbolToUsdmChart(sym) ?? resolveFuturesSymbolInput(sym)?.symbol ?? null)
      : null;
    const firstPosSym = traderSnapshotsRef.current[pid]?.positions[0]?.symbol;
    const validPosSym =
      preferred ??
      (firstPosSym ? (mapSymbolToUsdmChart(firstPosSym) ?? parseFuturesSymbolInput(firstPosSym)) : null);
    if (validPosSym) {
      setActiveSymbol(validPosSym);
    }
    futuresViewPrefsRef.current = {
      ...futuresViewPrefsRef.current,
      showTraderOverlay: true,
    };
    setFuturesTraderOverlayJumpSeq((n) => n + 1);
    setBottomTab('watched_positions');
    setSection('futures');
  }, []);
  const handleCachePosts = useCallback((posts: SquarePost[]) => {
    setCachedSquarePosts((prev) => mergeSquarePosts(posts, prev, 60));
  }, []);
  const handleJumpToFuturesChart = useCallback((sym: string) => {
    futuresViewPrefsRef.current = {
      ...futuresViewPrefsRef.current,
      showTraderOverlay: false,
    };
    setFuturesTraderOverlayClearSeq((n) => n + 1);
    setActiveSymbol(mapSymbolToUsdmChart(sym) ?? resolveFuturesSymbolInput(sym)?.symbol ?? 'BTCUSDT');
    setSection('futures');
  }, []);
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    void bridge
      .onOverlayJumpSymbol?.((sym) => {
        if (active) {
          handleJumpToFuturesChart(sym);
        }
      })
      ?.then(
        (fn) => {
          if (!active) fn();
          else unlisten = fn;
        },
        (err) => {
          console.warn('[bcm] onOverlayJumpSymbol subscribe failed:', err);
        },
      );
    return () => {
      active = false;
      unlisten?.();
    };
  }, [bridge, handleJumpToFuturesChart]);
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    void bridge
      .onSettingsUpdated?.((updated) => {
        if (!active) return;
        if (
          settingsSaveInFlightRef.current > 0 ||
          settingsDirtyRef.current ||
          pendingThemeOverrideRef.current !== null ||
          settingsTempUnlockedRef.current
        ) {
          return;
        }
        const prevProxyMode = lastPersistedSettingsRef.current.proxy_mode;
        let normalizedUpdated = updated;
        if (
          updated.proxy_mode.kind === 'custom_proxy' &&
          prevProxyMode.kind === 'custom_proxy' &&
          updated.proxy_mode.url.includes('***') &&
          redactProxyUrlUserinfo(prevProxyMode.url) ===
            redactProxyUrlUserinfo(updated.proxy_mode.url)
        ) {
          normalizedUpdated = {
            ...updated,
            proxy_mode: { kind: 'custom_proxy', url: prevProxyMode.url },
          };
        }
        settingsHydratedRef.current = true;
        setSettingsReady(true);
        setSettingsLoadError(null);
        lastPersistedSettingsRef.current = normalizedUpdated;
        settingsRef.current = normalizedUpdated;
        setSettings(normalizedUpdated);
        applyThemeAttribute(normalizedUpdated.theme);
        if (!isSameProxyMode(prevProxyMode, normalizedUpdated.proxy_mode)) {
          handleProxyReapplied();
        }
      })
      ?.then(
        (fn) => {
          if (!active) fn();
          else unlisten = fn;
        },
        (err) => {
          console.warn('[bcm] onSettingsUpdated subscribe failed:', err);
        },
      );
    return () => {
      active = false;
      unlisten?.();
    };
  }, [applyThemeAttribute, bridge, handleProxyReapplied]);
  const handleNavigateFromAcademy = useCallback((target: AcademyJumpTarget) => {
    if (target === 'futures_personal_compare') {
      setBottomTab('personal_compare');
      skipNextSectionScrollResetRef.current = true;
      setFuturesBottomJumpSeq((n) => n + 1);
      setSection('futures');
      return;
    }
    setSection(target);
  }, []);
  const handleSecretStatusChange = useCallback((next: SecretStatus) => {
    const now = Date.now();
    secretStatusUpdatedAtMsRef.current = now;
    setSecretStatus(next);
    strategyCacheRef.current = {
      ...strategyCacheRef.current,
      secretStatus: next,
      secretStatusUpdatedAtMs: now,
    };
  }, []);

  const handleBackupRestored = useCallback(() => {
    strategyCacheRef.current = {
      ...strategyCacheRef.current,
      state: null,
      reports: [],
    };
    void loadSettingsFromBridge({ forceDiskRefresh: true });
    void loadStartupPersistedLists(undefined, {
      preferDiskAuthority: true,
      includeCold: true,
    });
    void bridge
      .getSecretStatus()
      .then((next) => {
        if (isMountedRef.current) {
          handleSecretStatusChange(next);
        }
      })
      .catch((err) => {
        console.warn('[bcm] refresh secretStatus after backup import failed:', err);
      });
    void bridge
      .getRuntimeProfile()
      .then((prof) => {
        if (!isMountedRef.current) return;
        runtimeProfileRef.current = prof;
        setRuntimeProfile(prof);
      })
      .catch((err) => {
        console.warn('[bcm] refresh runtimeProfile after backup import failed:', err);
      });
    handleProxyReapplied();
  }, [
    bridge,
    handleProxyReapplied,
    handleSecretStatusChange,
    loadSettingsFromBridge,
    loadStartupPersistedLists,
  ]);

  const handlePersonalReadonlySecretsMutated = useCallback(() => {
    setPersonalApiEpoch((n) => n + 1);
  }, []);
  const handleEnablePopup = useCallback(async () => {
    const cur = settingsRef.current;
    if (cur.popup_enabled) return;
    setActionPersistWarning(null);
    try {
      await handleSaveSettings({ ...cur, popup_enabled: true });
    } catch (err) {
      const safeMsg = sanitizeUiErrorText(err instanceof Error ? err.message : String(err ?? ''));
      console.warn('[bcm] enable popup failed:', safeMsg);
      if (isMountedRef.current) {
        setActionPersistWarning(
          `开启桌面信号弹窗失败：${formatUserErrorZh(err, { proxyMode: cur.proxy_mode })}`,
        );
      }
    }
  }, [handleSaveSettings]);
  const handleCacheStrategyUpdate = useCallback((next: StrategyViewCache) => {
    strategyCacheRef.current = next;
  }, []);
  const handleStartStrategyBacktest = useCallback(() => {
    strategyBacktestTicketRef.current += 1;
    strategyCacheRef.current = {
      ...strategyCacheRef.current,
      backtestError: null,
      backtestStatusMessage: null,
    };
    return strategyBacktestTicketRef.current;
  }, []);
  const handlePatchStrategyBacktest = useCallback(
    (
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
    ) => {
      if (ticket !== strategyBacktestTicketRef.current) return;
      strategyCacheRef.current = {
        ...strategyCacheRef.current,
        ...patch,
      };
      setStrategyBacktestSyncSeq((n) => n + 1);
    },
    [],
  );
  const handleStartStrategyMutation = useCallback(() => {
    strategyMutationTicketRef.current += 1;
    strategyCacheRef.current = {
      ...strategyCacheRef.current,
      mutationError: null,
      mutationStatusMessage: null,
    };
    return strategyMutationTicketRef.current;
  }, []);
  const handlePatchStrategyMutation = useCallback(
    (
      ticket: number,
      patch: Partial<
        Pick<StrategyViewCache, 'state' | 'stateUpdatedAtMs' | 'mutationError' | 'mutationStatusMessage'>
      >,
    ) => {
      if (ticket !== strategyMutationTicketRef.current) return;
      strategyCacheRef.current = {
        ...strategyCacheRef.current,
        ...patch,
      };
      setStrategyBacktestSyncSeq((n) => n + 1);
    },
    [],
  );
  const handleStartMemeScan = useCallback(() => {
    memeScanTicketRef.current += 1;
    strategyCacheRef.current = {
      ...strategyCacheRef.current,
      memeRadarScanError: null,
      memeRadarScanErrorAllowNetwork: false,
      memeRadarScanStatus: null,
    };
    return memeScanTicketRef.current;
  }, []);
  const handlePatchMemeScan = useCallback(
    (ticket: number, patch: Partial<MemeRadarViewCache>) => {
      if (ticket !== memeScanTicketRef.current) return;
      strategyCacheRef.current = {
        ...strategyCacheRef.current,
        ...(patch.state !== undefined ? { memeRadarState: patch.state } : {}),
        ...(patch.updatedAtMs !== undefined ? { memeRadarUpdatedAtMs: patch.updatedAtMs } : {}),
        ...(patch.scanError !== undefined ? { memeRadarScanError: patch.scanError } : {}),
        ...(patch.scanErrorAllowNetwork !== undefined
          ? { memeRadarScanErrorAllowNetwork: patch.scanErrorAllowNetwork }
          : {}),
        ...(patch.scanStatus !== undefined ? { memeRadarScanStatus: patch.scanStatus } : {}),
      };
      setMemeScanSyncSeq((n) => n + 1);
    },
    [],
  );
  const handleStartCopyWatchMutation = useCallback(() => {
    copyWatchTicketRef.current += 1;
    setCopyPendingActionError(null);
    return copyWatchTicketRef.current;
  }, []);
  const handleWatchMutationSuccess = useCallback(
    (ticket: number | null, list: WatchedTraderRecord[]) => {
      if (ticket !== null && ticket !== copyWatchTicketRef.current) return;
      setCopyPendingActionError(null);
      handleRefreshWatched(list);
    },
    [handleRefreshWatched],
  );
  const handlePersistCopyActionError = useCallback(
    (ticket: number | null, err: Omit<CopyPersistedActionError, 'id'> | null) => {
      if (ticket !== null && ticket !== copyWatchTicketRef.current) return;
      if (!err) {
        setCopyPendingActionError(null);
        return;
      }
      copyActionErrorSeqRef.current += 1;
      setCopyPendingActionError({ ...err, id: copyActionErrorSeqRef.current });
    },
    [],
  );
  const handleSquareContextChange = useCallback((next: SquareViewContext) => {
    squareContextRef.current = next;
  }, []);
  const handleAcademyContextChange = useCallback((next: AcademyViewContext) => {
    academyContextRef.current = next;
  }, []);
  const handleSelectSquareSection = useCallback(() => {
    if (section === 'square') {
      setSquareResetSeq((n) => n + 1);
      return;
    }
    setSection('square');
  }, [section]);
  const handleEndpointsUpdated = useCallback((next: EndpointHealth[]) => {
    endpointsUpdatedByUserRef.current = true;
    endpointHealthSeqRef.current += 1;
    setEndpoints(next);
  }, []);
  const handleProxySwitchingChange = useCallback((switching: boolean) => {
    proxySwitchingRef.current = switching;
    setProxySwitching(switching);
  }, []);
  const handleRefreshPriceRules = useCallback((next: PriceAlertRule[]) => {
    priceRulesSeqRef.current += 1;
    setPriceRules(next);
  }, []);
  const handleRefreshAnomalyConfig = useCallback((next: AnomalyRuleConfig) => {
    anomalyConfigSeqRef.current += 1;
    setAnomalyConfig(next);
  }, []);
  const handleRefreshWatchedCreators = useCallback((next: WatchedSquareCreatorRecord[]) => {
    watchedSquareCreatorsSeqRef.current += 1;
    setWatchedSquareCreators(next);
  }, []);
  const handleRefreshSquareBookmarks = useCallback((next: SquarePost[]) => {
    squareBookmarksSeqRef.current += 1;
    setSquareBookmarks(next);
  }, []);

  const handleDismissToast = useCallback(() => setActiveToast(null), []);

  useEffect(() => {
    if (!shortcutHelpOpen) return;
    shortcutPrevFocusRef.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    shortcutCloseBtnRef.current?.focus({ preventScroll: true });
    const onShortcutModalKeyDown = (ev: KeyboardEvent) => {
      if (ev.defaultPrevented || isImeComposing(ev)) return;
      if (ev.key === 'Escape') {
        ev.preventDefault();
        ev.stopPropagation();
        ev.stopImmediatePropagation?.();
        setShortcutHelpOpen(false);
        return;
      }
      if (ev.key === 'Tab' && shortcutDialogRef.current) {
        trapFocusKeyDown(ev, shortcutDialogRef.current);
      }
    };
    window.addEventListener('keydown', onShortcutModalKeyDown, true);
    return () => {
      window.removeEventListener('keydown', onShortcutModalKeyDown, true);
      const prev = shortcutPrevFocusRef.current;
      shortcutPrevFocusRef.current = null;
      if (prev && prev.isConnected) {
        prev.focus({ preventScroll: true });
      }
    };
  }, [shortcutHelpOpen]);

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onGlobalKeyDown = (ev: KeyboardEvent) => {
      if (ev.defaultPrevented || isImeComposing(ev)) return;
      const targetEl = ev.target as Element | null;

      if (ev.altKey && !ev.ctrlKey && !ev.metaKey && !ev.shiftKey) {
        if (ev.key === ',' || ev.code === 'Comma') {
          if (isEditableKeyboardTarget(targetEl)) return;
          if (squareLightboxOpenRef.current || shortcutHelpOpenRef.current) return;
          if (drawerOpenRef.current) {
            ev.preventDefault();
            handleCloseDrawer();
            return;
          }
          if (!hasBlockingOverlayOpen()) {
            ev.preventDefault();
            openDrawer('notify');
          }
          return;
        }
        if (hasBlockingOverlayOpen() || isEditableKeyboardTarget(targetEl)) {
          return;
        }
        if (ev.key === '1' || ev.code === 'Digit1') {
          ev.preventDefault();
          setSection('futures');
        } else if (ev.key === '2' || ev.code === 'Digit2') {
          ev.preventDefault();
          setSection('copy');
        } else if (ev.key === '3' || ev.code === 'Digit3') {
          ev.preventDefault();
          handleSelectDataSection();
        } else if (ev.key === '4' || ev.code === 'Digit4') {
          ev.preventDefault();
          handleSelectSquareSection();
        } else if (ev.key === '5' || ev.code === 'Digit5') {
          ev.preventDefault();
          setSection('academy');
        } else if (ev.key === '6' || ev.code === 'Digit6') {
          ev.preventDefault();
          setSection('strategy');
        }
        return;
      }

      if (ev.key === '?' && !ev.ctrlKey && !ev.metaKey && !ev.altKey) {
        if (shortcutHelpOpenRef.current) {
          ev.preventDefault();
          setShortcutHelpOpen(false);
          return;
        }
        if (
          hasBlockingOverlayOpen() ||
          isInteractiveKeyTarget(targetEl) ||
          isInteractiveKeyTarget(document.activeElement)
        ) {
          return;
        }
        ev.preventDefault();
        setShortcutHelpOpen(true);
      }
    };
    window.addEventListener('keydown', onGlobalKeyDown);
    return () => window.removeEventListener('keydown', onGlobalKeyDown);
  }, [handleCloseDrawer, handleSelectDataSection, handleSelectSquareSection, openDrawer]);

  const undecryptableSummary = useMemo(
    () => summarizeUndecryptableKeys(secretStatus?.undecryptable_keys),
    [secretStatus?.undecryptable_keys],
  );
  const startupWarningsList = runtimeProfile.startup_warnings ?? [];
  const hasProxyStartupWarning = startupWarningsList.some(
    (w) => w.includes('自定义代理') || w.includes('代理'),
  );
  const hasLockedSettingsStartupWarning = startupWarningsList.some((w) =>
    w.includes('启动读取基础配置失败'),
  );
  const hasLockedAnomalyCfgStartupWarning = startupWarningsList.some((w) =>
    w.includes('启动读取异动规则配置失败'),
  );
  const showUndecryptableSummaryLine =
    undecryptableSummary.hasAny &&
    !(undecryptableSummary.hasOnlyCustomProxy && hasProxyStartupWarning);

  const netSummary = useMemo(
    () =>
      analyzeNetworkHealth(endpoints, settings.proxy_mode, {
        proxySwitchPending: proxySwitching,
      }),
    [endpoints, settings.proxy_mode, proxySwitching],
  );

  useLayoutEffect(() => {
    const shell = appShellRef.current;
    if (!shell) return;
    const syncTopChromeHeight = () => {
      const headerH = headerRef.current?.getBoundingClientRect().height ?? 0;
      const bannersH = topBannersRef.current?.getBoundingClientRect().height ?? 0;
      const total = Math.ceil(headerH + bannersH);
      if (total > 0) {
        shell.style.setProperty('--bn-top-chrome-h', `${total}px`);
      } else {
        shell.style.removeProperty('--bn-top-chrome-h');
      }
    };
    syncTopChromeHeight();
    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(syncTopChromeHeight);
    if (headerRef.current) ro.observe(headerRef.current);
    if (topBannersRef.current) ro.observe(topBannersRef.current);
    return () => ro.disconnect();
  }, [
    runtimeProfile.db_degraded,
    partialLoadWarnings.length,
    dismissedStartupBanner,
    androidNotifWarning,
    dismissedMobileAlertBanner,
    isOffline,
    wsSubscribeFailures.length,
    themePersistWarning,
    actionPersistWarning,
  ]);

  return (
    <MediaProxyProvider
      fetchMediaImage={bridge.fetchTrustedMediaImage}
      proxyModeKey={`${JSON.stringify(settings.proxy_mode)}#${proxyCacheEpoch + onlineResyncSeq + sleepWakeEpoch}`}
    >
    <div>
      <div
        ref={appShellRef}
        className="bn-app-shell"
        inert={blockingShellInert || undefined}
        aria-hidden={blockingShellInert || undefined}
      >
        <header ref={headerRef} className="bn-header">
        <div className="bn-h-left">
          <button
            type="button"
            className="bn-futures-logo"
            onClick={() => setSection('futures')}
          >
            <BinanceLogoSvg size={24} />
            <div className="bn-logo-stack">
              <span className="bn-logo-top">BINANCE</span>
              <span className="bn-logo-bot">FUTURES</span>
            </div>
          </button>

          {!isMobile && (
            <nav className="bn-nav" aria-label="主导航">
              <button
                type="button"
                className={`bn-nav-item ${section === 'futures' ? 'active' : ''}`}
                aria-current={section === 'futures' ? 'page' : undefined}
                aria-keyshortcuts="Alt+1"
                title="合约工作台 (Alt+1)"
                onClick={() => setSection('futures')}
              >
                合约
              </button>
              <button
                type="button"
                className={`bn-nav-item ${section === 'copy' ? 'active' : ''}`}
                aria-current={section === 'copy' ? 'page' : undefined}
                aria-keyshortcuts="Alt+2"
                title="跟单交易 (Alt+2)"
                onClick={() => setSection('copy')}
              >
                跟单交易
              </button>
              <button
                type="button"
                className={`bn-nav-item ${section === 'data' ? 'active' : ''}`}
                aria-current={section === 'data' ? 'page' : undefined}
                aria-keyshortcuts="Alt+3"
                title="数据与异动 (Alt+3)"
                onClick={handleSelectDataSection}
              >
                数据与异动
              </button>
              <button
                type="button"
                className={`bn-nav-item ${section === 'square' ? 'active' : ''}`}
                aria-current={section === 'square' ? 'page' : undefined}
                aria-keyshortcuts="Alt+4"
                title="币安广场 (Alt+4)"
                onClick={handleSelectSquareSection}
              >
                广场
              </button>
              <button
                type="button"
                className={`bn-nav-item ${section === 'academy' ? 'active' : ''}`}
                aria-current={section === 'academy' ? 'page' : undefined}
                aria-keyshortcuts="Alt+5"
                title="交易学院 (Alt+5)"
                onClick={() => setSection('academy')}
              >
                学院
              </button>
              <button
                type="button"
                className={`bn-nav-item ${section === 'strategy' ? 'active' : ''}`}
                aria-current={section === 'strategy' ? 'page' : undefined}
                aria-keyshortcuts="Alt+6"
                title="AI 策略 (Alt+6)"
                onClick={() => setSection('strategy')}
              >
                AI 策略
              </button>
            </nav>
          )}
        </div>

        <div className="bn-h-right">
          {runtimeProfile.sandbox && (
            <span
              className="micro-badge"
              style={{ color: 'var(--color-PrimaryYellow)', borderColor: 'var(--color-PrimaryYellow)' }}
              title={runtimeProfile.profile ? `沙箱配置: ${runtimeProfile.profile}` : '试用分身模式'}
            >
              试用分身
            </span>
          )}
          {!runtimeProfile.sandbox &&
            updateInfo?.update_available &&
            updateInfo.latest_version &&
            ignoredUpdateVersion !== updateInfo.latest_version && (
            <button
              type="button"
              className="bn-btn-yellow bn-update-btn num"
              onClick={() => openDrawer('update')}
            >
              更新 v{updateInfo.latest_version}
            </button>
          )}
          {(isMobile || section !== 'futures') && (
            <button
              type="button"
              className="bn-tiny-btn num"
              aria-label={`网络状态：${netSummary.proxyModeDetail}，点击打开免梯网络诊断`}
              title={`当前网络策略：${netSummary.proxyModeDetail}，点击打开免梯网络诊断`}
              onClick={() => openDrawer('network')}
              style={{
                display: 'inline-flex',
                alignItems: 'center',
                gap: 5,
                color:
                  isOffline || netSummary.status === 'down'
                    ? 'var(--color-Sell)'
                    : netSummary.status === 'switching' || netSummary.status === 'probing'
                      ? 'var(--color-PrimaryYellow)'
                      : netSummary.status === 'healthy' || netSummary.status === 'fallback'
                        ? 'var(--color-Buy)'
                        : 'var(--color-SecondaryText)',
              }}
            >
              <span>●</span>
              <span>
                {isOffline
                  ? isMobile
                    ? '离线'
                    : '网络已离线'
                  : netSummary.status === 'down'
                    ? isMobile
                      ? '异常'
                      : '网络异常'
                    : netSummary.bestHealthy && netSummary.bestHealthy.latency_ms !== null
                      ? `${netSummary.bestHealthy.via_proxy ? '代理' : '直连'} ${netSummary.bestHealthy.latency_ms}ms`
                      : isMobile
                        ? '免梯'
                        : netSummary.proxyModeLabel}
              </span>
            </button>
          )}
          {(runtimeProfile.sandbox || isDebugHeaderToolsEnabled()) && (
            <button
              type="button"
              className="bn-tiny-btn"
              onClick={() => void handleTriggerDemo()}
            >
              {isMobile ? '模拟信号' : '模拟信号弹窗'}
            </button>
          )}
          <button
            type="button"
            className="util-icon"
            aria-label="快捷键速查 (?)"
            title="全终端键盘快捷键速查 (?)"
            aria-keyshortcuts="?"
            onClick={() => setShortcutHelpOpen((v) => !v)}
          >
            <KeyboardShortcutsIcon />
          </button>
          <button
            type="button"
            className="util-icon"
            aria-label="系统设置（通知、网络代理、只读 API 与版本更新）"
            title="系统设置（通知、网络代理、只读 API 与版本更新 · Alt+,）"
            aria-keyshortcuts="Alt+Comma"
            onClick={() => openDrawer('notify')}
          >
            <SettingsHexIcon />
          </button>
          <button
            type="button"
            className="util-icon"
            aria-label="切换主题"
            title={settings.theme === 'Light' ? '切换为深色主题' : '切换为浅色主题'}
            onClick={() => void handleToggleTheme()}
          >
            {settings.theme === 'Light' ? <ThemeSunIcon /> : <ThemeMoonIcon />}
          </button>
        </div>
      </header>

      <div ref={topBannersRef}>
      {feishuAlarmStatus?.active && (
        <div
          role="alert"
          data-testid="feishu-alarm-banner"
          style={{
            padding: '8px 16px',
            background: 'var(--color-DepthSellBg)',
            borderBottom: '1px solid var(--color-Sell)',
            color: 'var(--color-PrimaryText)',
            fontSize: 12,
            display: 'flex',
            flexWrap: 'wrap',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 10,
          }}
        >
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 0, flexWrap: 'wrap' }}>
            <span style={{ color: 'var(--color-Sell)', display: 'inline-flex', flexShrink: 0 }}>
              <PhoneWaveIcon size={15} />
            </span>
            <span
              className="micro-badge num"
              style={{
                color: 'var(--color-Sell)',
                borderColor: 'var(--color-Sell)',
                fontWeight: 700,
              }}
            >
              飞书强提醒闹钟连响中（第 {Math.max(1, feishuAlarmStatus.ring_count)} 次 · 每 {feishuAlarmStatus.interval_secs}s）
            </span>
            <strong style={{ color: 'var(--color-PrimaryText)' }}>
              {feishuAlarmStatus.title}
            </strong>
            {feishuAlarmStatus.summary && (
              <span style={{ color: 'var(--color-SecondaryText)' }}>
                {feishuAlarmStatus.summary}
              </span>
            )}
            {feishuAlarmStatus.last_error && (
              <span style={{ color: 'var(--color-PrimaryYellow)' }}>
                （发送重试中：{feishuAlarmStatus.last_error}）
              </span>
            )}
          </div>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexShrink: 0 }}>
            {feishuAlarmStatus.symbol && (
              <button
                type="button"
                className="bn-tiny-btn"
                style={{ color: 'var(--color-PrimaryYellow)', borderColor: 'var(--color-PrimaryYellow)' }}
                onClick={() => handleJumpToFuturesChart(feishuAlarmStatus.symbol!)}
              >
                查看 {feishuAlarmStatus.symbol} K线
              </button>
            )}
            <button
              type="button"
              className="bn-tiny-btn"
              data-testid="top-banner-stop-alarm-btn"
              style={{
                background: 'var(--color-Sell)',
                borderColor: 'var(--color-Sell)',
                color: '#FFFFFF',
                fontWeight: 700,
              }}
              onClick={() => void handleStopFeishuAlarm()}
            >
              停止飞书闹钟
            </button>
          </div>
        </div>
      )}
      {(runtimeProfile.db_degraded ||
        partialLoadWarnings.length > 0 ||
        (!dismissedStartupBanner &&
          (startupWarningsList.length > 0 || undecryptableSummary.hasAny))) && (
        <div
          role="alert"
          data-testid="startup-recovery-banner"
          style={{
            padding: '8px 16px',
            background: runtimeProfile.db_degraded
              ? 'rgba(246, 70, 93, 0.14)'
              : 'rgba(240, 185, 11, 0.12)',
            borderBottom: '1px solid var(--color-Line)',
            color: runtimeProfile.db_degraded
              ? 'var(--color-Sell)'
              : 'var(--color-PrimaryYellow)',
            fontSize: 12,
            display: 'flex',
            flexWrap: 'wrap',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 8,
          }}
        >
          <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
            {runtimeProfile.db_degraded && (
              <span>
                只读保护模式：{runtimeProfile.db_error_summary ?? '本地数据库打开失败'}
                （为防配置与密钥丢失，已拦截写入操作）
              </span>
            )}
            {partialLoadWarnings.length > 0 && (
              <span>部分本地持久化数据读取失败（{partialLoadWarnings.join('、')}），请重试加载</span>
            )}
            {!runtimeProfile.db_degraded &&
              !dismissedStartupBanner &&
              startupWarningsList.map((w, idx) => <span key={idx}>{w}</span>)}
            {!runtimeProfile.db_degraded &&
              !dismissedStartupBanner &&
              showUndecryptableSummaryLine && (
                <span>
                  本地加密凭据解密失败（{undecryptableSummary.allLabels.join('、')}
                  ），原密文记录已保护，请前往对应设置重新保存。
                </span>
              )}
          </div>
          <div style={{ display: 'flex', gap: 8, flexShrink: 0, flexWrap: 'wrap' }}>
            {runtimeProfile.db_degraded && bridge.retryOpenPersistentDb && (
              <button
                type="button"
                className="bn-tiny-btn"
                disabled={retryingDb}
                onClick={() => void handleRetryOpenDb()}
              >
                {retryingDb ? '重连中...' : '重试打开磁盘库'}
              </button>
            )}
            {partialLoadWarnings.length > 0 && (
              <button
                type="button"
                className="bn-tiny-btn"
                onClick={() => void loadStartupPersistedLists(undefined, { includeCold: true })}
              >
                重试读取
              </button>
            )}
            {!runtimeProfile.db_degraded &&
              !dismissedStartupBanner &&
              hasLockedSettingsStartupWarning &&
              bridge.resetCorruptSettingsAndUnlock && (
                <button
                  type="button"
                  className="bn-tiny-btn"
                  disabled={resettingCorruptSettings}
                  onClick={() => void handleResetCorruptSettingsAndUnlock()}
                >
                  {resettingCorruptSettings ? '解锁基础配置中...' : '确认重置并解锁基础配置'}
                </button>
              )}
            {!runtimeProfile.db_degraded &&
              !dismissedStartupBanner &&
              hasLockedAnomalyCfgStartupWarning &&
              bridge.resetCorruptAnomalyConfigAndUnlock && (
                <button
                  type="button"
                  className="bn-tiny-btn"
                  disabled={resettingCorruptAnomalyCfg}
                  onClick={() => void handleResetCorruptAnomalyConfigAndUnlock()}
                >
                  {resettingCorruptAnomalyCfg ? '解锁异动规则中...' : '确认重置并解锁异动规则'}
                </button>
              )}
            {!runtimeProfile.db_degraded &&
              !dismissedStartupBanner &&
              (undecryptableSummary.networkLabels.length > 0 || hasProxyStartupWarning) && (
                <button
                  type="button"
                  className="bn-tiny-btn"
                  onClick={() => openDrawer('network')}
                >
                  前往免梯网络
                </button>
              )}
            {!runtimeProfile.db_degraded &&
              !dismissedStartupBanner &&
              undecryptableSummary.notifyLabels.length > 0 && (
                <button
                  type="button"
                  className="bn-tiny-btn"
                  onClick={() => openDrawer('notify')}
                >
                  前往通知与密钥设置
                </button>
              )}
            {!runtimeProfile.db_degraded &&
              !dismissedStartupBanner &&
              undecryptableSummary.readonlyLabels.length > 0 && (
                <button
                  type="button"
                  className="bn-tiny-btn"
                  onClick={() => openDrawer('api')}
                >
                  前往只读 API 设置
                </button>
              )}
            {!runtimeProfile.db_degraded &&
              !dismissedStartupBanner &&
              undecryptableSummary.strategyLabels.length > 0 && (
                <button
                  type="button"
                  className="bn-tiny-btn"
                  onClick={() => setSection('strategy')}
                >
                  前往策略密钥设置
                </button>
              )}
            {!runtimeProfile.db_degraded && partialLoadWarnings.length === 0 && (
              <button
                type="button"
                className="bn-tiny-btn"
                onClick={() => setDismissedStartupBanner(true)}
              >
                知道了
              </button>
            )}
          </div>
        </div>
      )}

      {!dismissedMobileAlertBanner &&
        (androidNotifWarning ||
          (mobileStatus?.supported &&
            ((!mobileStatus.postNotificationsGranted && mobileStatus.sdkInt >= 33) ||
              (mobileStatus.lastStopReason === 'timeout_data_sync_6h' &&
                !mobileStatus.foregroundServiceActive)))) && (
          <div
            role="status"
            data-testid="android-mobile-alert-banner"
            style={{
              padding: '8px 16px',
              background: 'rgba(240, 185, 11, 0.12)',
              borderBottom: '1px solid var(--color-Line)',
              color: 'var(--color-PrimaryYellow)',
              fontSize: 12,
              display: 'flex',
              flexWrap: 'wrap',
              alignItems: 'center',
              justifyContent: 'space-between',
              gap: 8,
            }}
          >
            <span>
              {mobileStatus?.lastStopReason === 'timeout_data_sync_6h' &&
              !mobileStatus.foregroundServiceActive
                ? '安卓后台保活已达到 Android 15+ dataSync 每 24 小时 6 小时系统限制并暂停，请重新开启保活或配置 ntfy/微信强提醒。'
                : androidNotifWarning ||
                  'Android 系统通知权限未授予，切后台后将无法弹出状态栏行情与跟单告警，请授予通知权限。'}
            </span>
            <div style={{ display: 'flex', gap: 8, flexShrink: 0, flexWrap: 'wrap' }}>
              {mobileStatus?.supported &&
                !mobileStatus.postNotificationsGranted &&
                bridge.requestMobileNotificationPermission && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    onClick={() => {
                      void bridge
                        .requestMobileNotificationPermission!()
                        .then((st) => {
                          setMobileStatus(st);
                          if (st.postNotificationsGranted) {
                            setAndroidNotifWarning(null);
                          }
                        })
                        .catch((err) => {
                          console.warn('[bcm] banner requestMobileNotificationPermission failed:', err);
                        });
                    }}
                  >
                    开启通知权限
                  </button>
                )}
              {mobileStatus?.lastStopReason === 'timeout_data_sync_6h' &&
                !mobileStatus.foregroundServiceActive &&
                bridge.setMobileBackgroundService && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    onClick={() => {
                      void bridge
                        .setMobileBackgroundService!(true)
                        .then((st) => {
                          setMobileStatus(st);
                        })
                        .catch((err) => {
                          console.warn('[bcm] banner resume keepalive failed:', err);
                        });
                    }}
                  >
                    恢复后台保活
                  </button>
                )}
              <button
                type="button"
                className="bn-tiny-btn"
                onClick={() => openDrawer('notify')}
              >
                前往通知设置
              </button>
              <button
                type="button"
                className="bn-tiny-btn"
                onClick={() => setDismissedMobileAlertBanner(true)}
              >
                知道了
              </button>
            </div>
          </div>
        )}

      {isOffline && (
        <div
          role="status"
          data-testid="network-offline-banner"
          style={{
            padding: '8px 16px',
            background: 'var(--color-DepthSellBg)',
            borderBottom: '1px solid var(--color-Line)',
            color: 'var(--color-Sell)',
            fontSize: 12,
            display: 'flex',
            flexWrap: 'wrap',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 8,
          }}
        >
          <span>当前网络已离线，实时行情与推送已暂停（网络恢复后将自动重连刷新）</span>
          <button
            type="button"
            className="bn-tiny-btn"
            onClick={() => openDrawer('network')}
          >
            打开免梯网络
          </button>
        </div>
      )}

      {wsSubscribeFailures.length > 0 && (
        <div
          role="status"
          data-testid="ws-subscribe-warning-banner"
          style={{
            padding: '8px 16px',
            background: 'rgba(240, 185, 11, 0.12)',
            borderBottom: '1px solid var(--color-Line)',
            color: 'var(--color-PrimaryYellow)',
            fontSize: 12,
            display: 'flex',
            flexWrap: 'wrap',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 8,
          }}
        >
          <span>
            部分实时推送通道订阅失败（{wsSubscribeFailures.join('、')}），实时数据可能无法自动更新
          </span>
          <button
            type="button"
            className="bn-tiny-btn"
            onClick={() => setWsSubscribeFailures([])}
          >
            知道了
          </button>
        </div>
      )}

      {themePersistWarning && (
        <div
          role="alert"
          data-testid="theme-persist-warning"
          style={{
            padding: '8px 16px',
            background: 'rgba(240, 185, 11, 0.12)',
            borderBottom: '1px solid var(--color-Line)',
            color: 'var(--color-PrimaryYellow)',
            fontSize: 12,
            display: 'flex',
            flexWrap: 'wrap',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 8,
          }}
        >
          <span>{themePersistWarning}</span>
          <button
            type="button"
            className="bn-tiny-btn"
            onClick={() => setThemePersistWarning(null)}
          >
            知道了
          </button>
        </div>
      )}

      {actionPersistWarning && (
        <div
          role="alert"
          data-testid="action-persist-warning"
          style={{
            padding: '8px 16px',
            background: 'rgba(246, 70, 93, 0.12)',
            borderBottom: '1px solid var(--color-Line)',
            color: 'var(--color-Sell)',
            fontSize: 12,
            display: 'flex',
            flexWrap: 'wrap',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 8,
          }}
        >
          <span>{actionPersistWarning}</span>
          <button
            type="button"
            className="bn-tiny-btn"
            onClick={() => setActionPersistWarning(null)}
          >
            知道了
          </button>
        </div>
      )}
      </div>

      {section === 'futures' &&
        runtimeProfileLoaded &&
        settingsReady &&
        watchedTradersHydrated &&
        watchedTraders.length === 0 &&
        !onboardingDismissed &&
        !runtimeProfile.db_degraded && (
          <section
            role="region"
            aria-label="10 秒快速上手引导"
            data-testid="first-run-onboarding-banner"
            style={{
              padding: '8px 16px',
              background: 'var(--color-CardBg)',
              borderBottom: '1px solid var(--color-Line)',
              color: 'var(--color-PrimaryText)',
              fontSize: 12,
              display: 'flex',
              flexWrap: 'wrap',
              alignItems: 'center',
              justifyContent: 'space-between',
              gap: '8px 12px',
            }}
          >
            <div
              style={{
                display: 'flex',
                flexWrap: 'wrap',
                alignItems: 'center',
                gap: '6px 10px',
                minWidth: 0,
              }}
            >
              <span
                className="micro-badge"
                style={{
                  color: 'var(--color-PrimaryYellow)',
                  borderColor: 'var(--color-PrimaryYellow)',
                  fontWeight: 600,
                }}
              >
                10 秒上手
              </span>
              <span style={{ color: 'var(--color-SecondaryText)' }}>
                <b style={{ color: 'var(--color-PrimaryText)' }}>① 选一位带单员</b>实时盯盘
              </span>
              <span style={{ color: 'var(--color-TertiaryText)' }} aria-hidden="true">
                →
              </span>
              <span style={{ color: 'var(--color-SecondaryText)' }}>
                <b style={{ color: 'var(--color-PrimaryText)' }}>② 开启弹窗</b>/声音提醒
              </span>
              <span style={{ color: 'var(--color-TertiaryText)' }} aria-hidden="true">
                →
              </span>
              <span style={{ color: 'var(--color-SecondaryText)' }}>
                <b style={{ color: 'var(--color-PrimaryText)' }}>③ 回 K 线看叠图与算仓</b>
              </span>
            </div>
            <div
              style={{
                display: 'flex',
                flexWrap: 'wrap',
                alignItems: 'center',
                gap: 8,
                flexShrink: 0,
              }}
            >
              <button
                type="button"
                className="bn-btn-yellow"
                style={{ height: 24, padding: '0 10px', fontSize: 12, borderRadius: 4 }}
                onClick={() => setSection('copy')}
              >
                打开跟单大厅
              </button>
              {settings.popup_enabled ? (
                <span
                  className="micro-badge"
                  style={{
                    color: 'var(--color-Buy)',
                    borderColor: 'var(--color-Buy)',
                  }}
                >
                  已开启弹窗提醒
                </span>
              ) : (
                <button
                  type="button"
                  className="bn-tiny-btn"
                  disabled={settingsTempUnlocked}
                  onClick={() => void handleEnablePopup()}
                >
                  一键开启弹窗提醒
                </button>
              )}
              <button
                type="button"
                className="bn-tiny-btn"
                style={{ color: 'var(--color-SecondaryText)' }}
                onClick={dismissOnboarding}
              >
                不再提示
              </button>
            </div>
          </section>
        )}

      {section === 'futures' && (
        <ErrorBoundary
          scope="page"
          pageLabel="行情走马灯"
          resetKey={`${section}:${activeSymbol}:${lazyResetSeq}`}
          storageProfile={runtimeProfile.profile}
          cacheKeys={[]}
          onReset={() => setLazyResetSeq((n) => n + 1)}
        >
          <TickerTapeBar
            store={tickerStore}
            activeSymbol={activeSymbol}
            onSelectSymbol={handleSelectTapeSymbol}
          />
        </ErrorBoundary>
      )}

      {section === 'futures' && (
        <ErrorBoundary
          scope="page"
          pageLabel="合约图表工作台"
          resetKey={`${section}:${activeSymbol}:${futuresInterval}:${lazyResetSeq}`}
          storageProfile={runtimeProfile.profile}
          cacheKeys={['bcm_futures_copy_sizer_v1']}
          onClearCache={() => {
            futuresViewPrefsRef.current = {};
          }}
          onReset={() => setLazyResetSeq((n) => n + 1)}
        >
          <Suspense
            fallback={
              <div
                className="loading-state"
                style={{ padding: 24, textAlign: 'center', color: 'var(--color-SecondaryText)' }}
              >
                正在加载合约图表工作台...
              </div>
            }
          >
            <FuturesWorkspaceView
              bridge={bridge}
              settings={settings}
              activeSymbol={activeSymbol}
              onChangeSymbol={setActiveSymbol}
              interval={futuresInterval}
              onChangeInterval={setFuturesInterval}
              getCachedMarket={getCachedMarket}
              onCacheMarket={handleCacheMarket}
              getCachedDerivatives={getCachedDerivatives}
              onCacheDerivatives={handleCacheDerivatives}
              initialViewPrefs={futuresViewPrefsRef.current}
              onChangeViewPrefs={handleChangeViewPrefs}
              tickerStore={tickerStore}
              alertHistory={alertHistory}
              watchedTraders={watchedTraders}
              traderSnapshots={traderSnapshots}
              benchmarkTraderId={benchmarkTraderId}
              onChangeBenchmarkTrader={setBenchmarkTraderId}
              elfAnomalies={elfAnomalies}
              btcDerivatives={btcDerivatives}
              onBtcDerivativesLoaded={handleBtcDerivativesLoaded}
              bottomTab={bottomTab}
              onChangeBottomTab={setBottomTab}
              scrollToBottomSeq={futuresBottomJumpSeq}
              traderOverlayJumpSeq={futuresTraderOverlayJumpSeq}
              traderOverlayClearSeq={futuresTraderOverlayClearSeq}
              resumeResyncSeq={resumeResyncSeq}
              storageProfile={runtimeProfile.profile}
              storageProfileReady={runtimeProfileLoaded}
              onlineResyncSeq={onlineResyncSeq}
              cacheEpoch={proxyCacheEpoch}
              personalApiEpoch={personalApiEpoch}
              isOffline={isOffline}
              onNavigateCopy={handleNavigateCopy}
              onNavigateData={handleNavigateData}
              onOpenDrawer={handleOpenFuturesDrawer}
            />
          </Suspense>
        </ErrorBoundary>
      )}

      {section === 'copy' && (
        <ErrorBoundary
          scope="page"
          pageLabel="带单监控大厅"
          resetKey={`${section}:${lazyResetSeq}`}
          storageProfile={runtimeProfile.profile}
          cacheKeys={[]}
          onReset={() => setLazyResetSeq((n) => n + 1)}
          onBackHome={() => setSection('futures')}
        >
          <Suspense fallback={null}>
            <CopyTradingView
              bridge={bridge}
              watched={watchedTraders}
              cachedSnapshots={traderSnapshots}
              cachedLobby={cachedCopyLobbyEntry?.page ?? null}
              cachedLobbyUpdatedAtMs={cachedCopyLobbyEntry?.updatedAtMs ?? 0}
              onCacheLobby={handleCacheLobby}
              onRefreshWatched={handleRefreshWatched}
              onCacheSnapshot={handleCacheSnapshot}
              onActiveTraderChange={handleActiveCopyTraderChange}
              onSelectTraderForFutures={handleSelectTraderForFutures}
              proxyMode={settings.proxy_mode}
              cacheEpoch={proxyCacheEpoch + onlineResyncSeq + sleepWakeEpoch}
              onOpenNetworkSettings={handleOpenNetworkDrawer}
              voicePhoneEnabled={settings.voice_phone_enabled}
              onOpenNotifySettings={handleOpenSettingsDrawer}
              popupEnabled={settings.popup_enabled}
              onEnablePopup={handleEnablePopup}
              persistedActionError={copyPendingActionError}
              onWatchMutationStart={handleStartCopyWatchMutation}
              onWatchMutationSuccess={handleWatchMutationSuccess}
              onPersistActionError={handlePersistCopyActionError}
            />
          </Suspense>
        </ErrorBoundary>
      )}

      {section === 'data' && (
        <ErrorBoundary
          scope="page"
          pageLabel="衍生品筹码与短线精灵"
          resetKey={`${section}:${lazyResetSeq}`}
          storageProfile={runtimeProfile.profile}
          cacheKeys={[]}
          onReset={() => setLazyResetSeq((n) => n + 1)}
          onBackHome={() => setSection('futures')}
        >
          <Suspense fallback={null}>
            <AnomalyRadarView
              bridge={bridge}
              activeSymbol={dataSymbol}
              initialSubTabRequest={dataSubTabRequest}
              onChangeSymbol={setDataSymbol}
              onJumpToFuturesChart={handleJumpToFuturesChart}
              elfItems={elfAnomalies}
              anomalyStore={anomalyStore}
              tickerStore={tickerStore}
              rules={priceRules}
              ruleConfig={anomalyConfig}
              voicePhoneEnabled={settings.voice_phone_enabled}
              popupEnabled={settings.popup_enabled}
              onEnablePopup={handleEnablePopup}
              onOpenSettingsDrawer={handleOpenSettingsDrawer}
              onRefreshRules={handleRefreshPriceRules}
              onRefreshConfig={handleRefreshAnomalyConfig}
              onOverviewLoaded={handleBtcDerivativesLoaded}
              initialBtcOverview={btcDerivatives}
              initialBtcOverviewUpdatedAtMs={btcDerivativesUpdatedAtMs}
              getCachedDerivatives={getCachedDerivatives}
              onCacheDerivatives={handleCacheDerivatives}
              proxyMode={settings.proxy_mode}
              cacheEpoch={proxyCacheEpoch + onlineResyncSeq + sleepWakeEpoch}
              onOpenNetworkSettings={handleOpenNetworkDrawer}
            />
          </Suspense>
        </ErrorBoundary>
      )}

      {section === 'square' && (
        <ErrorBoundary
          scope="page"
          pageLabel="币安广场"
          resetKey={`${section}:${lazyResetSeq}`}
          storageProfile={runtimeProfile.profile}
          cacheKeys={[]}
          onReset={() => setLazyResetSeq((n) => n + 1)}
          onBackHome={() => setSection('futures')}
        >
          <Suspense fallback={null}>
            <SquareView
              bridge={bridge}
              watchedCreators={watchedSquareCreators}
              bookmarks={squareBookmarks}
              cachedPosts={cachedSquarePosts}
              liveNewPosts={liveSquarePosts}
              tickerStore={tickerStore}
              initialContext={squareContextRef.current}
              onContextChange={handleSquareContextChange}
              onRefreshWatchedCreators={handleRefreshWatchedCreators}
              onRefreshBookmarks={handleRefreshSquareBookmarks}
              onCachePosts={handleCachePosts}
              onJumpToFuturesChart={handleJumpToFuturesChart}
              proxyMode={settings.proxy_mode}
              resetToFeedSeq={squareResetSeq}
              closeLightboxSeq={squareCloseLightboxSeq}
              onLightboxOpenChange={setSquareLightboxOpen}
              cacheEpoch={proxyCacheEpoch + onlineResyncSeq + sleepWakeEpoch}
              popupEnabled={settings.popup_enabled}
              onEnablePopup={handleEnablePopup}
              onOpenNetworkSettings={handleOpenNetworkDrawer}
            />
          </Suspense>
        </ErrorBoundary>
      )}

      {section === 'academy' && (
        <ErrorBoundary
          scope="page"
          pageLabel="交易学院"
          resetKey={`${section}:${lazyResetSeq}`}
          storageProfile={runtimeProfile.profile}
          cacheKeys={['bcm_academy_completed_v1']}
          onReset={() => setLazyResetSeq((n) => n + 1)}
          onBackHome={() => setSection('futures')}
        >
          <Suspense fallback={null}>
            <AcademyView
              onNavigateTarget={handleNavigateFromAcademy}
              initialContext={academyContextRef.current}
              onContextChange={handleAcademyContextChange}
              storageProfile={runtimeProfile.profile}
              storageProfileReady={runtimeProfileLoaded}
            />
          </Suspense>
        </ErrorBoundary>
      )}

      {section === 'strategy' && (
        <ErrorBoundary
          scope="page"
          pageLabel="AI 策略与回测"
          resetKey={`${section}:${lazyResetSeq}`}
          storageProfile={runtimeProfile.profile}
          cacheKeys={[]}
          onReset={() => setLazyResetSeq((n) => n + 1)}
          onBackHome={() => setSection('futures')}
        >
          <Suspense fallback={null}>
            <AutoStrategyView
              bridge={bridge}
              initialCache={strategyCacheRef.current}
              onCacheUpdate={handleCacheStrategyUpdate}
              onBacktestStart={handleStartStrategyBacktest}
              onBacktestPatch={handlePatchStrategyBacktest}
              backtestSyncSeq={strategyBacktestSyncSeq}
              onStrategyMutationStart={handleStartStrategyMutation}
              onStrategyMutationPatch={handlePatchStrategyMutation}
              onMemeScanStart={handleStartMemeScan}
              onMemeScanPatch={handlePatchMemeScan}
              memeScanSyncSeq={memeScanSyncSeq}
              cacheEpoch={proxyCacheEpoch + onlineResyncSeq + sleepWakeEpoch}
              proxyMode={settings.proxy_mode}
              onOpenNetworkSettings={handleOpenNetworkDrawer}
              onSecretStatusChange={handleSecretStatusChange}
            />
          </Suspense>
        </ErrorBoundary>
      )}

      {!isMobile ? (
        section === 'futures' && (
          <footer className="bn-footer num">
            <div className="bn-footer-left">
              <button
                type="button"
                className="bn-footer-btn"
                title={`当前网络策略：${netSummary.proxyModeDetail}，点击打开免梯网络配置与诊断`}
                onClick={() => openDrawer('network')}
              >
                <span className="bn-footer-mode-pill">网络模式: {netSummary.proxyModeLabel}</span>
              </button>
              <button
                type="button"
                className="bn-footer-btn bn-footer-status-btn"
                title="点击打开免梯网络诊断节点健康度"
                onClick={() => openDrawer('network')}
              >
                {isOffline ? (
                  <span className="bn-footer-status-text" style={{ color: 'var(--color-Sell)' }}>
                    ● 网络已离线（等待恢复连接后自动重连）
                  </span>
                ) : netSummary.status === 'switching' ? (
                  <span className="bn-footer-status-text" style={{ color: 'var(--color-PrimaryYellow)' }}>
                    ● 网络策略切换重测中...
                  </span>
                ) : netSummary.status === 'probing' ? (
                  <span className="bn-footer-status-text" style={{ color: 'var(--color-PrimaryYellow)' }}>
                    ● 正在检测节点连通性...
                  </span>
                ) : netSummary.status === 'idle' ? (
                  <span className="bn-footer-status-text" style={{ color: 'var(--color-TertiaryText)' }}>
                    ● 节点连通性待检测 · 点击诊断
                  </span>
                ) : netSummary.status === 'down' ? (
                  <span className="bn-footer-status-text" style={{ color: 'var(--color-Sell)' }}>
                    ● 网络连接异常 ({netSummary.unhealthyCount}/{netSummary.totalCount} 节点不可用 · 点击诊断)
                  </span>
                ) : (
                  <span className="bn-footer-status-text" style={{ color: 'var(--color-Buy)' }}>
                    ● 系统连接稳定
                    {netSummary.bestHealthy && netSummary.bestHealthy.latency_ms !== null
                      ? ` (${netSummary.bestHealthy.via_proxy ? '代理连通' : '免梯直连'} ${netSummary.bestHealthy.latency_ms}ms)`
                      : ''}
                  </span>
                )}
                {netSummary.status === 'fallback' && (
                  <span className="bn-footer-alert">
                    节点告警: {netSummary.unhealthyCount}/{netSummary.totalCount}{' '}
                    {netSummary.hasRegionRestriction ? '受限' : '异常'}(已自动回落)
                  </span>
                )}
              </button>
              <FooterBtcTicker store={tickerStore} />
            </div>
            <div style={{ display: 'flex', gap: 16, flexShrink: 0 }}>
              <span>
                语音电话直呼: {settings.voice_phone_enabled ? '已开启' : '待启用'}
              </span>
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                <span>冷却锁: {settings.phone_cooldown_secs} 秒</span>
                <HelpTip
                  label="同币种电话冷却锁"
                  text="触发某币种语音电话通知后进入冷却期（默认 300 秒），期间同币种不再重复拨号，避免插针行情造成语音电话连环轰炸。"
                />
              </span>
            </div>
          </footer>
        )
      ) : (
        <nav className="m-tabbar" aria-label="手机端底部导航">
          <button
            type="button"
            className={`m-tab ${section === 'data' ? 'active' : ''}`}
            aria-current={section === 'data' ? 'page' : undefined}
            onClick={handleSelectDataSection}
          >
            <MobileTabIcon kind="data" />
            <span>数据与异动</span>
          </button>
          <button
            type="button"
            className={`m-tab ${section === 'copy' ? 'active' : ''}`}
            aria-current={section === 'copy' ? 'page' : undefined}
            onClick={() => setSection('copy')}
          >
            <MobileTabIcon kind="copy" />
            <span>跟单交易</span>
          </button>
          <button
            type="button"
            className={`m-tab ${section === 'futures' ? 'active' : ''}`}
            aria-current={section === 'futures' ? 'page' : undefined}
            onClick={() => setSection('futures')}
          >
            <MobileTabIcon kind="futures" />
            <span>合约</span>
          </button>
          <button
            type="button"
            className={`m-tab ${section === 'strategy' ? 'active' : ''}`}
            aria-current={section === 'strategy' ? 'page' : undefined}
            onClick={() => setSection('strategy')}
          >
            <MobileTabIcon kind="strategy" />
            <span>AI 策略</span>
          </button>
          <button
            type="button"
            className={`m-tab ${section === 'square' ? 'active' : ''}`}
            aria-current={section === 'square' ? 'page' : undefined}
            onClick={handleSelectSquareSection}
          >
            <MobileTabIcon kind="square" />
            <span>广场</span>
          </button>
          <button
            type="button"
            className={`m-tab ${section === 'academy' ? 'active' : ''}`}
            aria-current={section === 'academy' ? 'page' : undefined}
            onClick={() => setSection('academy')}
          >
            <MobileTabIcon kind="academy" />
            <span>学院</span>
          </button>
        </nav>
      )}
      </div>

      {activeToast &&
        (!(settings.popup_enabled && runtimeProfile.has_alert_overlay) ||
          activeToast.overlayFallback) &&
        (settings.popup_enabled || activeToast.explicitDemo) && (
          <ErrorBoundary
            scope="page"
            pageLabel="信号弹窗"
            compact
            resetKey={`${activeToast.event.id}:${lazyResetSeq}`}
            storageProfile={runtimeProfile.profile}
            onReset={() => setLazyResetSeq((n) => n + 1)}
            onBackHome={handleDismissToast}
          >
            <Suspense fallback={null}>
              <SignalToast
                event={activeToast.event}
                onDismiss={handleDismissToast}
                alarmStatus={feishuAlarmStatus}
                onStopAlarm={() => void handleStopFeishuAlarm()}
                onJumpToSymbol={(sym) => {
                  setActiveToast(null);
                  setDrawerOpen(false);
                  handleJumpToFuturesChart(sym);
                }}
                hint={
                  !settings.popup_enabled
                    ? '后台自动弹窗当前默认关闭，如需实盘自动弹窗可在右上角设置中开启'
                    : undefined
                }
                onOpenSettings={
                  !settings.popup_enabled
                    ? () => {
                        setActiveToast(null);
                        openDrawer('notify');
                      }
                    : undefined
                }
              />
            </Suspense>
          </ErrorBoundary>
        )}

      {drawerMounted && (
        <ErrorBoundary
          scope="page"
          pageLabel="设置与网络诊断"
          resetKey={`${drawerTab}:${drawerOpen ? 'open' : 'closed'}:${lazyResetSeq}`}
          storageProfile={runtimeProfile.profile}
          cacheKeys={[]}
          onReset={() => setLazyResetSeq((n) => n + 1)}
          onBackHome={handleCloseDrawer}
        >
          <Suspense fallback={null}>
            <NotificationAndNetDrawer
              open={drawerOpen}
              initialTab={drawerTab}
              onClose={handleCloseDrawer}
              settings={settings}
              settingsReady={settingsReady}
              settingsLoadError={settingsLoadError}
              settingsTempUnlocked={settingsTempUnlocked}
              onRetryLoadSettings={handleRetryLoadSettings}
              onUnlockDefaultSettings={handleUnlockDefaultSettings}
              onConfirmOverwriteDefaultSettings={handleConfirmOverwriteDefaultSettings}
              dbDegraded={runtimeProfile.db_degraded}
              dbErrorSummary={runtimeProfile.db_error_summary}
              onRetryOpenDb={handleRetryOpenDbAction}
              onSaveSettings={handleSaveSettings}
              onProxyReapplied={handleProxyReapplied}
              bridge={bridge}
              initialEndpoints={endpoints}
              onEndpointsUpdated={handleEndpointsUpdated}
              onProxySwitchingChange={handleProxySwitchingChange}
              updateInfo={updateInfo}
              appVersion={runtimeProfile.app_version}
              checkingUpdate={checkingUpdate}
              backgroundCheckingUpdate={backgroundCheckingUpdate}
              installingUpdate={installingUpdate}
              updateProgress={updateProgress}
              updateError={updateError}
              updateNotice={updateNotice}
              ignoredUpdateVersion={ignoredUpdateVersion}
              onIgnoreUpdateVersion={handleIgnoreUpdateVersion}
              onClearIgnoredUpdateVersion={handleClearIgnoredUpdateVersion}
              onCheckUpdate={handleCheckUpdate}
              onInstallUpdate={handleInstallUpdate}
              initialSecretStatus={secretStatus}
              initialSecretStatusUpdatedAtMs={secretStatusUpdatedAtMsRef.current}
              onSecretStatusChange={handleSecretStatusChange}
              onPersonalReadonlySecretsMutated={handlePersonalReadonlySecretsMutated}
              onTriggerDemo={handleTriggerDemo}
              onBackupRestored={handleBackupRestored}
              feishuAlarmStatus={feishuAlarmStatus}
              onStopFeishuAlarm={handleStopFeishuAlarm}
            />
          </Suspense>
        </ErrorBoundary>
      )}
      {shortcutHelpOpen && (
        <div
          role="presentation"
          onClick={(e) => {
            if (e.target === e.currentTarget) {
              setShortcutHelpOpen(false);
            }
          }}
          style={{
            position: 'fixed',
            inset: 0,
            zIndex: 92,
            background: 'rgba(11, 14, 17, 0.72)',
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'center',
            padding: 16,
          }}
        >
          <div
            ref={shortcutDialogRef}
            role="dialog"
            aria-modal="true"
            aria-label="全终端键盘快捷键速查"
            style={{
              width: '100%',
              maxWidth: 520,
              maxHeight: '85dvh',
              overflowY: 'auto',
              background: 'var(--color-CardBg)',
              border: '1px solid var(--color-Line)',
              borderRadius: 12,
              padding: '16px 18px',
              display: 'flex',
              flexDirection: 'column',
              gap: 12,
              color: 'var(--color-PrimaryText)',
            }}
          >
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
              <div style={{ fontSize: 15, fontWeight: 700 }}>全终端键盘快捷键速查</div>
              <button
                ref={shortcutCloseBtnRef}
                type="button"
                className="util-icon"
                aria-label="关闭快捷键速查"
                onClick={() => setShortcutHelpOpen(false)}
              >
                <CloseIcon />
              </button>
            </div>
            <div className="num" style={{ display: 'flex', flexDirection: 'column', gap: 8, fontSize: 12 }}>
              {[
                ['Alt + 1~6', '直达 合约 / 跟单 / 异动 / 广场 / 学院 / AI 策略'],
                ['Alt + ,', '快速呼出或收起设置与免梯网络抽屉'],
                ['?', '打开或关闭本快捷键速查弹窗'],
                ['/ 或 Ctrl/Cmd + K', '各工作区快速聚焦搜索框（Esc 清空并失焦）'],
                ['Esc 或 Alt + ←', '从带单员详情 / 广场帖子详情快速返回列表'],
                ['盘口 / 成交 Enter 或点击', '一键复制卖盘、买盘或最新成交价格'],
                ['算仓 ↑ / ↓（Shift 加速）', '精调参考本金、止损幅度及跟单比例档位'],
                ['1~6 / C / M / + / - / 0 / [ / ]', '合约 K 线切周期、准星、均线、缩放、复位与轮换合约'],
                ['策略标的框 Enter', '直接拉取币安实盘 K 线并对比 6 套策略回测'],
              ].map(([keys, desc]) => (
                <div
                  key={keys}
                  style={{
                    display: 'flex',
                    justifyContent: 'space-between',
                    alignItems: 'center',
                    gap: 12,
                    padding: '6px 0',
                    borderBottom: '1px solid var(--color-LineSubtle)',
                  }}
                >
                  <code
                    style={{
                      background: 'var(--color-Input)',
                      border: '1px solid var(--color-Line)',
                      borderRadius: 4,
                      padding: '2px 7px',
                      color: 'var(--color-PrimaryYellow)',
                      fontSize: 11,
                      whiteSpace: 'nowrap',
                    }}
                  >
                    {keys}
                  </code>
                  <span style={{ color: 'var(--color-SecondaryText)', textAlign: 'right' }}>{desc}</span>
                </div>
              ))}
            </div>
          </div>
        </div>
      )}
    </div>
    </MediaProxyProvider>
  );
}
