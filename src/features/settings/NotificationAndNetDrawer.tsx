import { memo, useEffect, useId, useRef, useState } from 'react';
import { formatUserErrorZh } from '../../bridge/formatZh';
import {
  formatSecretStatusLabel,
  saveSecretsAtomically,
  summarizeUndecryptableKeys,
} from '../../bridge/secretFormat';
import {
  handleTablistKeyDown,
  hasModifierKey,
  isImeComposing,
  isKeyboardEventInsideSelector,
  trapFocusKeyDown,
} from '../../design-system/a11y';
import { HelpTip } from '../../design-system/HelpTip';
import { formatLocaleNumber, isFiniteNumber, parseDecimalOrScientificInput } from '../../utils/priceFormat';
import {
  isSpeechSynthesisSupported,
  normalizeAlertSoundMode,
  playAlertAudio,
  stopAlertAudio,
} from '../../utils/alertAudio';
import { copyTextToClipboard } from '../../utils/clipboard';
import { prefersReducedMotion } from '../../utils/scroll';
import { getProfileScopedStorageKey } from '../../utils/storageNamespace';
import { triggerTextDownload } from '../../utils/textDownload';
import {
  normalizeTrustedReleaseUrl,
  validateCustomProxyUrl,
  validateSecretInput,
} from '../../utils/url';
import {
  analyzeNetworkHealth,
  hasRedactedProxyPlaceholder,
  redactProxyUrlUserinfo,
  type NetworkQuickActionKind,
} from './networkDiagnostics';
import type {
  AppSettings,
  AppUpdateInfo,
  AppUpdateProgress,
  BackupImportMode,
  BackupLocalPrefs,
  BackupPreviewResult,
  BcmBridge,
  ChannelKind,
  DiagnosticReport,
  EndpointHealth,
  FeishuAlarmStatus,
  MobileMonitoringStatus,
  ProxyMode,
  SecretKey,
  SecretStatus,
  VoicePhoneProvider,
} from '../../bridge/types';

export type DrawerTabKind = 'notify' | 'network' | 'api' | 'update';

const CANONICAL_ENDPOINT_ORDER = [
  'https://www.binance.com',
  'https://www.binance.info',
  'https://fapi.binance.com',
] as const;

function normalizeEndpointUrl(url: string): string {
  return url.trim().replace(/\/+$/, '');
}

function getEndpointRoleLabel(baseUrl: string): string | null {
  const norm = normalizeEndpointUrl(baseUrl);
  if (norm === 'https://fapi.binance.com') return '合约行情 / 盘口 / 只读持仓';
  if (norm === 'https://www.binance.com') return '跟单大厅 / 广场 / 备用行情';
  if (norm === 'https://www.binance.info') return '免梯备用镜像（带单 / 广场 / 行情）';
  return null;
}

export function sortEndpointsStable(list: EndpointHealth[]): EndpointHealth[] {
  const deduped = new Map<string, EndpointHealth>();
  for (const item of list) {
    const key = normalizeEndpointUrl(item.base_url);
    if (!deduped.has(key)) {
      deduped.set(key, item);
    }
  }
  return Array.from(deduped.values()).sort((a, b) => {
    const aNorm = normalizeEndpointUrl(a.base_url);
    const bNorm = normalizeEndpointUrl(b.base_url);
    const aIdx = CANONICAL_ENDPOINT_ORDER.indexOf(
      aNorm as (typeof CANONICAL_ENDPOINT_ORDER)[number],
    );
    const bIdx = CANONICAL_ENDPOINT_ORDER.indexOf(
      bNorm as (typeof CANONICAL_ENDPOINT_ORDER)[number],
    );
    if (aIdx !== -1 && bIdx !== -1) return aIdx - bIdx;
    if (aIdx !== -1) return -1;
    if (bIdx !== -1) return 1;
    return aNorm.localeCompare(bNorm);
  });
}

function formatMinuteOfDay(mins: number | undefined, fallback: number): string {
  const safe = Number.isFinite(mins) ? Math.min(1439, Math.max(0, Math.round(mins as number))) : fallback;
  const h = Math.floor(safe / 60);
  const m = safe % 60;
  return `${String(h).padStart(2, '0')}:${String(m).padStart(2, '0')}`;
}

function parseMinuteOfDay(raw: string, fallback: number): number {
  const m = /^(\d{2}):(\d{2})$/.exec(raw.trim());
  if (!m) return fallback;
  const hh = Number(m[1]);
  const mm = Number(m[2]);
  if (!Number.isInteger(hh) || !Number.isInteger(mm) || hh < 0 || hh > 23 || mm < 0 || mm > 59) {
    return fallback;
  }
  return hh * 60 + mm;
}

function readBackupLocalPrefs(): BackupLocalPrefs {
  try {
    return {
      academy_completed_json: window.localStorage.getItem(
        getProfileScopedStorageKey('bcm_academy_completed_v1'),
      ),
      futures_copy_sizer_json: window.localStorage.getItem(
        getProfileScopedStorageKey('bcm_futures_copy_sizer_v1'),
      ),
    };
  } catch {
    return { academy_completed_json: null, futures_copy_sizer_json: null };
  }
}

function applyRestoredLocalPrefs(localPrefs: BackupLocalPrefs, mode: BackupImportMode): void {
  try {
    if (localPrefs.academy_completed_json) {
      const academyKey = getProfileScopedStorageKey('bcm_academy_completed_v1');
      let parsedIncoming: {
        version?: number;
        completedIds?: unknown[];
        quizSelection?: Record<string, number>;
      } | null = null;
      try {
        const parsed = JSON.parse(localPrefs.academy_completed_json);
        if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
          parsedIncoming = parsed as {
            version?: number;
            completedIds?: unknown[];
            quizSelection?: Record<string, number>;
          };
        }
      } catch {
        parsedIncoming = null;
      }
      if (parsedIncoming) {
        if (mode === 'replace') {
          window.localStorage.setItem(academyKey, JSON.stringify(parsedIncoming));
        } else {
          const existingRaw = window.localStorage.getItem(academyKey);
          if (!existingRaw) {
            window.localStorage.setItem(academyKey, JSON.stringify(parsedIncoming));
          } else {
            try {
              const cur = JSON.parse(existingRaw) as {
                version?: number;
                completedIds?: unknown[];
                quizSelection?: Record<string, number>;
              };
              const mergedIds = Array.from(
                new Set([
                  ...(Array.isArray(cur.completedIds) ? cur.completedIds : []),
                  ...(Array.isArray(parsedIncoming.completedIds) ? parsedIncoming.completedIds : []),
                ]),
              );
              const mergedQuiz = {
                ...(parsedIncoming.quizSelection ?? {}),
                ...(cur.quizSelection ?? {}),
              };
              window.localStorage.setItem(
                academyKey,
                JSON.stringify({
                  version: cur.version ?? parsedIncoming.version ?? 1,
                  completedIds: mergedIds,
                  quizSelection: mergedQuiz,
                }),
              );
            } catch {
              // Preserve existing valid localStorage if local payload is non-JSON.
            }
          }
        }
      }
    }
    if (localPrefs.futures_copy_sizer_json) {
      const sizerKey = getProfileScopedStorageKey('bcm_futures_copy_sizer_v1');
      let validSizerJson: string | null = null;
      try {
        const parsed = JSON.parse(localPrefs.futures_copy_sizer_json);
        if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
          validSizerJson = JSON.stringify(parsed);
        }
      } catch {
        validSizerJson = null;
      }
      if (validSizerJson && (mode === 'replace' || !window.localStorage.getItem(sizerKey))) {
        window.localStorage.setItem(sizerKey, validSizerJson);
      }
    }
  } catch {
    // Ignore storage quota or restricted webview errors.
  }
}

function ProbeSpinnerSvg() {
  return (
    <svg
      className="bn-btn-spinner"
      width="12"
      height="12"
      viewBox="0 0 16 16"
      fill="none"
      aria-hidden="true"
    >
      <circle cx="8" cy="8" r="6" stroke="currentColor" strokeOpacity="0.28" strokeWidth="2" />
      <path d="M14 8a6 6 0 0 0-6-6" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
    </svg>
  );
}

interface DrawerProps {
  open: boolean;
  initialTab?: DrawerTabKind;
  onClose: () => void;
  settings: AppSettings;
  settingsReady?: boolean;
  settingsLoadError?: string | null;
  settingsTempUnlocked?: boolean;
  onRetryLoadSettings?: () => void;
  onUnlockDefaultSettings?: () => void;
  onConfirmOverwriteDefaultSettings?: () => Promise<void>;
  dbDegraded?: boolean;
  dbErrorSummary?: string | null;
  onRetryOpenDb?: () => void;
  onSaveSettings: (next: AppSettings) => Promise<void>;
  onProxyReapplied?: () => void;
  bridge: BcmBridge;
  initialEndpoints?: EndpointHealth[];
  onEndpointsUpdated?: (next: EndpointHealth[]) => void;
  onProxySwitchingChange?: (switching: boolean) => void;
  updateInfo?: AppUpdateInfo | null;
  appVersion?: string | null;
  checkingUpdate?: boolean;
  backgroundCheckingUpdate?: boolean;
  installingUpdate?: boolean;
  updateProgress?: AppUpdateProgress | null;
  updateError?: string | null;
  updateNotice?: string | null;
  ignoredUpdateVersion?: string | null;
  onIgnoreUpdateVersion?: (version: string) => void;
  onClearIgnoredUpdateVersion?: () => void;
  onCheckUpdate?: () => Promise<void>;
  onInstallUpdate?: () => Promise<void>;
  initialSecretStatus?: SecretStatus | null;
  initialSecretStatusUpdatedAtMs?: number;
  onSecretStatusChange?: (next: SecretStatus) => void;
  onPersonalReadonlySecretsMutated?: () => void;
  onTriggerDemo?: () => Promise<void> | void;
  onBackupRestored?: () => void;
  feishuAlarmStatus?: FeishuAlarmStatus | null;
  onStopFeishuAlarm?: () => Promise<void> | void;
}

function formatBytesMb(bytes: number): string {
  if (!isFiniteNumber(bytes) || bytes < 0) return '--';
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export const NotificationAndNetDrawer = memo(function NotificationAndNetDrawer({
  open,
  initialTab = 'notify',
  onClose,
  settings,
  settingsReady = true,
  settingsLoadError = null,
  settingsTempUnlocked = false,
  onRetryLoadSettings,
  onUnlockDefaultSettings,
  onConfirmOverwriteDefaultSettings,
  dbDegraded = false,
  dbErrorSummary = null,
  onRetryOpenDb,
  onSaveSettings,
  onProxyReapplied,
  bridge,
  initialEndpoints,
  onEndpointsUpdated,
  onProxySwitchingChange,
  updateInfo = null,
  appVersion = null,
  checkingUpdate = false,
  backgroundCheckingUpdate = false,
  installingUpdate = false,
  updateProgress = null,
  updateError = null,
  updateNotice = null,
  ignoredUpdateVersion = null,
  onIgnoreUpdateVersion,
  onClearIgnoredUpdateVersion,
  onCheckUpdate,
  onInstallUpdate,
  initialSecretStatus = null,
  initialSecretStatusUpdatedAtMs = 0,
  onSecretStatusChange,
  onPersonalReadonlySecretsMutated,
  onTriggerDemo,
  onBackupRestored,
  feishuAlarmStatus = null,
  onStopFeishuAlarm,
}: DrawerProps) {
  const [activeTab, setActiveTab] = useState<DrawerTabKind>(initialTab);
  const feishuToggleId = useId();
  const feishuAlarmToggleId = useId();
  const wxpusherToggleId = useId();
  const ntfyToggleId = useId();
  const [secretStatus, setSecretStatus] = useState<SecretStatus | null>(() => initialSecretStatus);

  const [pushplusInput, setPushplusInput] = useState('');
  const [feishuInput, setFeishuInput] = useState('');
  const [miaotixingInput, setMiaotixingInput] = useState('');
  const [ntfyInput, setNtfyInput] = useState('');
  const [wxAppTokenInput, setWxAppTokenInput] = useState('');
  const [wxUidInput, setWxUidInput] = useState('');
  const [coinglassKeyInput, setCoinglassKeyInput] = useState('');
  const [bnReadOnlyKeyInput, setBnReadOnlyKeyInput] = useState('');
  const [bnReadOnlySecretInput, setBnReadOnlySecretInput] = useState('');
  const [testingPersonalApi, setTestingPersonalApi] = useState(false);
  const [testingCoinGlass, setTestingCoinGlass] = useState(false);
  const [mobileStatus, setMobileStatus] = useState<MobileMonitoringStatus | null>(null);
  const [mobileBusy, setMobileBusy] = useState(false);
  const [customProxyUrl, setCustomProxyUrl] = useState(
    settings.proxy_mode.kind === 'custom_proxy' ? settings.proxy_mode.url : 'http://127.0.0.1:7890',
  );
  const [customProxyDraftSelected, setCustomProxyDraftSelected] = useState(false);
  const [cooldownText, setCooldownText] = useState(String(settings.phone_cooldown_secs));
  const [globalPhoneCooldownText, setGlobalPhoneCooldownText] = useState(
    String(settings.global_phone_cooldown_secs ?? 60),
  );
  const [textCooldownText, setTextCooldownText] = useState(
    String(settings.text_cooldown_secs ?? 30),
  );
  const [feishuAlarmIntervalText, setFeishuAlarmIntervalText] = useState(
    String(settings.feishu_alarm_interval_secs ?? 15),
  );
  const [confirmingInstall, setConfirmingInstall] = useState(false);
  type ClearSecretTarget =
    | 'pushplus'
    | 'miaotixing'
    | 'feishu'
    | 'wxpusher'
    | 'ntfy'
    | 'coinglass'
    | 'personal_api';
  const [confirmClearTarget, setConfirmClearTarget] = useState<ClearSecretTarget | null>(null);
  const confirmClearTargetRef = useRef<ClearSecretTarget | null>(confirmClearTarget);
  confirmClearTargetRef.current = confirmClearTarget;
  const clearTriggerRefs = useRef<Partial<Record<ClearSecretTarget, HTMLButtonElement | null>>>({});
  const clearCancelBtnRef = useRef<HTMLButtonElement | null>(null);
  const prevConfirmClearTargetRef = useRef<ClearSecretTarget | null>(null);
  const restoreClearFocusTargetRef = useRef<ClearSecretTarget | null>(null);
  const [secretActionPending, setSecretActionPending] = useState(false);

  useEffect(() => {
    const prev = prevConfirmClearTargetRef.current;
    if (confirmClearTarget && confirmClearTarget !== prev) {
      clearCancelBtnRef.current?.focus({ preventScroll: true });
    } else if (!confirmClearTarget && restoreClearFocusTargetRef.current) {
      const target = restoreClearFocusTargetRef.current;
      restoreClearFocusTargetRef.current = null;
      const trigger = clearTriggerRefs.current[target];
      if (trigger?.isConnected) {
        trigger.focus({ preventScroll: true });
      }
    }
    prevConfirmClearTargetRef.current = confirmClearTarget;
  }, [confirmClearTarget]);

  const renderClearSecretButton = (
    target: ClearSecretTarget,
    options: {
      ariaLabel: string;
      confirmAriaLabel?: string;
      initialLabel?: string;
      confirmLabel?: string;
      disabled?: boolean;
      onConfirm: () => void;
    },
  ) => {
    const {
      ariaLabel,
      confirmAriaLabel = `确认${ariaLabel}`,
      initialLabel = '清除',
      confirmLabel = '确认清除',
      disabled = false,
      onConfirm,
    } = options;
    const isDisabled = disabled || secretActionPending;
    if (confirmClearTarget === target) {
      return (
        <>
          <button
            type="button"
            className="bn-btn-gray"
            aria-label={confirmAriaLabel}
            disabled={isDisabled}
            style={{ color: 'var(--color-Sell)', borderColor: 'var(--color-Sell)', fontWeight: 700 }}
            onClick={() => {
              restoreClearFocusTargetRef.current = null;
              setConfirmClearTarget(null);
              onConfirm();
            }}
          >
            {confirmLabel}
          </button>
          <button
            ref={clearCancelBtnRef}
            type="button"
            className="bn-btn-gray"
            disabled={isDisabled}
            onClick={() => {
              restoreClearFocusTargetRef.current = target;
              setConfirmClearTarget(null);
            }}
          >
            取消
          </button>
        </>
      );
    }
    return (
      <button
        ref={(el) => {
          if (el) clearTriggerRefs.current[target] = el;
          else delete clearTriggerRefs.current[target];
        }}
        type="button"
        className="bn-btn-gray"
        aria-label={ariaLabel}
        disabled={isDisabled}
        onClick={() => setConfirmClearTarget(target)}
      >
        {initialLabel}
      </button>
    );
  };
  const [openReleaseError, setOpenReleaseError] = useState<string | null>(null);
  const openReleaseSeqRef = useRef(0);
  const [backupIncludeSettings, setBackupIncludeSettings] = useState(true);
  const [backupIncludeAnomaly, setBackupIncludeAnomaly] = useState(true);
  const [backupIncludeTraders, setBackupIncludeTraders] = useState(true);
  const [backupIncludeSquare, setBackupIncludeSquare] = useState(true);
  const [backupIncludeStrategy, setBackupIncludeStrategy] = useState(true);
  const [backupIncludeSecrets, setBackupIncludeSecrets] = useState(true);
  const [backupIncludeLocalPrefs, setBackupIncludeLocalPrefs] = useState(true);
  const [backupExportPassphrase, setBackupExportPassphrase] = useState('');
  const [backupBusy, setBackupBusy] = useState(false);
  const [backupStatusMsg, setBackupStatusMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [exportedBackupFallback, setExportedBackupFallback] = useState<{
    filename: string;
    content: string;
  } | null>(null);
  const [backupImportFilename, setBackupImportFilename] = useState<string | null>(null);
  const [backupImportContent, setBackupImportContent] = useState('');
  const [backupImportPassphrase, setBackupImportPassphrase] = useState('');
  const [backupPreview, setBackupPreview] = useState<BackupPreviewResult | null>(null);
  const [backupImportMode, setBackupImportMode] = useState<BackupImportMode>('merge');
  const [diagnosticBusy, setDiagnosticBusy] = useState(false);
  const [diagnosticReport, setDiagnosticReport] = useState<DiagnosticReport | null>(null);
  const [diagnosticStatusMsg, setDiagnosticStatusMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const backupFileInputRef = useRef<HTMLInputElement | null>(null);
  const backupActionSeqRef = useRef(0);
  const diagnosticSeqRef = useRef(0);
  const confirmInstallDialogRef = useRef<HTMLDivElement | null>(null);
  const confirmInstallCancelBtnRef = useRef<HTMLButtonElement | null>(null);
  const installUpdateBtnRef = useRef<HTMLButtonElement | null>(null);
  const restoreInstallTriggerFocusRef = useRef(false);
  const prevConfirmingInstallRef = useRef(false);
  const confirmInstallClickLockRef = useRef(false);
  const clampedUpdatePercent =
    updateProgress?.percent != null && Number.isFinite(updateProgress.percent)
      ? Math.max(0, Math.min(100, updateProgress.percent))
      : null;
  const confirmingInstallOpen = Boolean(
    confirmingInstall && updateInfo?.supported && updateInfo?.update_available && !installingUpdate,
  );
  const confirmingInstallOpenRef = useRef(confirmingInstallOpen);
  confirmingInstallOpenRef.current = confirmingInstallOpen;

  useEffect(() => {
    if (!open || activeTab !== 'update' || !updateInfo?.supported || !updateInfo?.update_available || installingUpdate) {
      restoreInstallTriggerFocusRef.current = false;
      setConfirmingInstall(false);
    }
    if (!open || activeTab !== 'update') {
      openReleaseSeqRef.current += 1;
      setOpenReleaseError(null);
    }
    if (!confirmingInstall && !installingUpdate) {
      confirmInstallClickLockRef.current = false;
    }
    if (!open) {
      backupActionSeqRef.current += 1;
      diagnosticSeqRef.current += 1;
      setConfirmClearTarget(null);
      setBackupBusy(false);
      setDiagnosticBusy(false);
      setBackupExportPassphrase('');
      setBackupImportPassphrase('');
      setBackupPreview(null);
      setBackupImportContent('');
      setBackupImportFilename(null);
      setExportedBackupFallback(null);
      if (backupFileInputRef.current) {
        backupFileInputRef.current.value = '';
      }
      setBackupStatusMsg(null);
      setDiagnosticStatusMsg(null);
    }
  }, [open, activeTab, updateInfo?.supported, updateInfo?.update_available, installingUpdate, confirmingInstall]);

  useEffect(() => {
    if (confirmingInstallOpen && !prevConfirmingInstallRef.current) {
      confirmInstallCancelBtnRef.current?.focus({ preventScroll: true });
    } else if (
      !confirmingInstallOpen &&
      prevConfirmingInstallRef.current &&
      restoreInstallTriggerFocusRef.current
    ) {
      restoreInstallTriggerFocusRef.current = false;
      if (installUpdateBtnRef.current?.isConnected && !installUpdateBtnRef.current.disabled) {
        installUpdateBtnRef.current.focus({ preventScroll: true });
      } else {
        drawerRef.current?.focus({ preventScroll: true });
      }
    }
    prevConfirmingInstallRef.current = confirmingInstallOpen;
  }, [confirmingInstallOpen]);

  const [feedbackMsg, setFeedbackMsg] = useState<string | null>(null);
  const [audioPreviewStatus, setAudioPreviewStatus] = useState<string | null>(null);
  const [endpoints, setEndpoints] = useState<EndpointHealth[]>(() =>
    sortEndpointsStable(initialEndpoints ?? []),
  );
  const [probing, setProbing] = useState(false);
  const [savingProxy, setSavingProxy] = useState(false);
  const [proxySwitchPending, setProxySwitchPending] = useState(false);
  const latestSettingsRef = useRef(settings);
  const confirmedSettingsRef = useRef(settings);
  const confirmedSeqRef = useRef(0);
  const settingsSaveInFlightRef = useRef(0);
  const probingRef = useRef(false);
  const savingProxyRef = useRef(false);
  const proxySwitchPendingRef = useRef(false);
  const probeSeqRef = useRef(0);
  const autoProbeInFlightSeqRef = useRef(0);
  const settingsSaveSeqRef = useRef(0);
  const proxySaveSeqRef = useRef(0);
  const secretActionSeqRef = useRef(0);
  const secretActionPendingRef = useRef(false);
  const personalApiTestSeqRef = useRef(0);
  const testingPersonalApiRef = useRef(false);
  const cgTestSeqRef = useRef(0);
  const testingCoinGlassRef = useRef(false);
  const testChannelSeqRef = useRef(0);
  const mobileActionSeqRef = useRef(0);
  const mobileActionPendingRef = useRef(false);
  const isMountedRef = useRef(true);
  const openRef = useRef(open);
  openRef.current = open;
  const openEpochRef = useRef(0);
  const prevOpenRef = useRef(open);
  if (prevOpenRef.current !== open) {
    prevOpenRef.current = open;
    openEpochRef.current += 1;
  }
  const hasLocalProbeRef = useRef(false);

  useEffect(() => {
    isMountedRef.current = true;
    return () => {
      isMountedRef.current = false;
      openEpochRef.current += 1;
    };
  }, []);

  const isDrawerEpochActive = (epoch: number) =>
    isMountedRef.current && openRef.current && openEpochRef.current === epoch;
  const customProxyInputRef = useRef<HTMLInputElement | null>(null);
  const drawerRef = useRef<HTMLElement | null>(null);
  const closeBtnRef = useRef<HTMLButtonElement | null>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const onCloseRef = useRef(onClose);
  const initialSecretStatusRef = useRef(initialSecretStatus);
  initialSecretStatusRef.current = initialSecretStatus;
  const initialSecretStatusUpdatedAtMsRef = useRef(initialSecretStatusUpdatedAtMs);
  initialSecretStatusUpdatedAtMsRef.current = initialSecretStatusUpdatedAtMs;
  const onSecretStatusChangeRef = useRef(onSecretStatusChange);
  onSecretStatusChangeRef.current = onSecretStatusChange;
  const lastSyncedCustomProxyUrlRef = useRef(
    settings.proxy_mode.kind === 'custom_proxy' ? settings.proxy_mode.url : '',
  );

  useEffect(() => {
    latestSettingsRef.current = settings;
    if (settingsReady && settingsSaveInFlightRef.current === 0) {
      confirmedSettingsRef.current = settings;
    }
  }, [settings, settingsReady]);

  useEffect(() => {
    onCloseRef.current = onClose;
  }, [onClose]);

  useEffect(() => {
    if (
      settings.proxy_mode.kind === 'custom_proxy' &&
      settings.proxy_mode.url !== lastSyncedCustomProxyUrlRef.current
    ) {
      lastSyncedCustomProxyUrlRef.current = settings.proxy_mode.url;
      setCustomProxyUrl(settings.proxy_mode.url);
    }
  }, [settings.proxy_mode]);

  useEffect(() => {
    hasLocalProbeRef.current = false;
  }, [settings.proxy_mode]);

  useEffect(() => {
    if (
      !hasLocalProbeRef.current &&
      !proxySwitchPendingRef.current &&
      initialEndpoints &&
      initialEndpoints.length > 0
    ) {
      setEndpoints(sortEndpointsStable(initialEndpoints));
    }
  }, [initialEndpoints]);

  useEffect(() => {
    setCooldownText(String(settings.phone_cooldown_secs));
  }, [settings.phone_cooldown_secs]);

  useEffect(() => {
    setGlobalPhoneCooldownText(String(settings.global_phone_cooldown_secs ?? 60));
  }, [settings.global_phone_cooldown_secs]);

  useEffect(() => {
    setTextCooldownText(String(settings.text_cooldown_secs ?? 30));
  }, [settings.text_cooldown_secs]);

  useEffect(() => {
    setFeishuAlarmIntervalText(String(settings.feishu_alarm_interval_secs ?? 15));
  }, [settings.feishu_alarm_interval_secs]);

  useEffect(() => {
    if (!open) return;
    setActiveTab(initialTab);
  }, [open, initialTab]);

  useEffect(() => {
    if (open) return;
    hasLocalProbeRef.current = false;
    setFeedbackMsg(null);
    setAudioPreviewStatus(null);
    setTestingPersonalApi(false);
    setTestingCoinGlass(false);
    setMobileBusy(false);
    setSecretActionPending(false);
    restoreClearFocusTargetRef.current = null;
    secretActionPendingRef.current = false;
    testingPersonalApiRef.current = false;
    testingCoinGlassRef.current = false;
    personalApiTestSeqRef.current += 1;
    cgTestSeqRef.current += 1;
    if (
      !savingProxyRef.current &&
      !proxySwitchPendingRef.current &&
      autoProbeInFlightSeqRef.current === 0
    ) {
      probeSeqRef.current += 1;
    }
    probingRef.current = false;
    setProbing(false);
    mobileActionPendingRef.current = false;
    setCustomProxyDraftSelected(false);
    setCustomProxyUrl(
      latestSettingsRef.current.proxy_mode.kind === 'custom_proxy'
        ? latestSettingsRef.current.proxy_mode.url
        : 'http://127.0.0.1:7890',
    );
    setPushplusInput('');
    setFeishuInput('');
    setMiaotixingInput('');
    setNtfyInput('');
    setWxAppTokenInput('');
    setWxUidInput('');
    setCoinglassKeyInput('');
    setBnReadOnlyKeyInput('');
    setBnReadOnlySecretInput('');
    setCooldownText(String(latestSettingsRef.current.phone_cooldown_secs));
    setGlobalPhoneCooldownText(String(latestSettingsRef.current.global_phone_cooldown_secs ?? 60));
    setTextCooldownText(String(latestSettingsRef.current.text_cooldown_secs ?? 30));
    setFeishuAlarmIntervalText(String(latestSettingsRef.current.feishu_alarm_interval_secs ?? 15));
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const now = Date.now();
    const curInitialSecretStatus = initialSecretStatusRef.current;
    const curUpdatedAtMs = initialSecretStatusUpdatedAtMsRef.current;
    const hasFreshInitial =
      curInitialSecretStatus !== null &&
      curUpdatedAtMs > 0 &&
      now - curUpdatedAtMs < 60_000;
    if (hasFreshInitial) {
      setSecretStatus(curInitialSecretStatus);
      return;
    }
    let cancelled = false;
    void bridge
      .getSecretStatus()
      .then((st) => {
        if (!cancelled) {
          setSecretStatus(st);
          onSecretStatusChangeRef.current?.(st);
        }
      })
      .catch((err) => {
        if (!cancelled) {
          setFeedbackMsg(
            `加载密钥状态失败：${formatUserErrorZh(err, { proxyMode: latestSettingsRef.current.proxy_mode })}`,
          );
        }
      });
    return () => {
      cancelled = true;
    };
  }, [open, bridge]);

  useEffect(() => {
    if (!open || !bridge.getMobileMonitoringStatus) return;
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void bridge
      .getMobileMonitoringStatus()
      .then((mst) => {
        if (!cancelled) setMobileStatus(mst);
      })
      .catch((err) => {
        console.warn('[bcm] getMobileMonitoringStatus failed:', err);
      });
    void bridge
      .onMobileMonitoringStatus?.((mst) => {
        if (!cancelled) setMobileStatus(mst);
      })
      ?.then(
        (fn) => {
          if (cancelled) fn();
          else unlisten = fn;
        },
        (err) => {
          console.warn('[bcm] onMobileMonitoringStatus failed:', err);
        },
      );
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [open, bridge]);

  useEffect(() => {
    if (!open) return;
    previousFocusRef.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    document.documentElement.classList.add('bn-drawer-open');
    if (drawerRef.current && !drawerRef.current.contains(document.activeElement)) {
      (closeBtnRef.current ?? drawerRef.current).focus({ preventScroll: true });
    }
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.defaultPrevented || isImeComposing(ev)) return;
      if (ev.key === 'Escape') {
        if (!confirmingInstallOpenRef.current && isKeyboardEventInsideSelector(ev, '.bn-signal-toast')) {
          return;
        }
        ev.preventDefault();
        ev.stopPropagation();
        if (confirmingInstallOpenRef.current) {
          restoreInstallTriggerFocusRef.current = true;
          setConfirmingInstall(false);
          return;
        }
        if (confirmClearTargetRef.current !== null) {
          restoreClearFocusTargetRef.current = confirmClearTargetRef.current;
          setConfirmClearTarget(null);
          return;
        }
        onCloseRef.current();
        return;
      }
      if (ev.key === 'Tab' && drawerRef.current) {
        if (confirmingInstallOpenRef.current && confirmInstallDialogRef.current) {
          trapFocusKeyDown(ev, confirmInstallDialogRef.current);
          return;
        }
        const toastEls = Array.from(document.querySelectorAll<HTMLElement>('.bn-signal-toast'));
        trapFocusKeyDown(ev, drawerRef.current, toastEls);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => {
      document.documentElement.classList.remove('bn-drawer-open');
      window.removeEventListener('keydown', onKeyDown);
      const prev = previousFocusRef.current;
      previousFocusRef.current = null;
      if (prev && prev.isConnected) {
        prev.focus({ preventScroll: true });
      }
    };
  }, [open]);

  if (!open) return null;

  const refreshSecrets = async (epoch: number): Promise<SecretStatus | null> => {
    const st = await bridge.getSecretStatus();
    if (!isDrawerEpochActive(epoch)) return null;
    setSecretStatus(st);
    onSecretStatusChange?.(st);
    return st;
  };

  const beginSecretAction = () => {
    const epoch = openEpochRef.current;
    const seq = ++secretActionSeqRef.current;
    secretActionPendingRef.current = true;
    setSecretActionPending(true);
    return { epoch, seq };
  };

  const endSecretAction = (seq: number) => {
    if (seq === secretActionSeqRef.current) {
      secretActionPendingRef.current = false;
      if (isMountedRef.current) {
        setSecretActionPending(false);
      }
    }
  };

  const saveSingleSecret = async (
    key: SecretKey,
    rawValue: string,
    emptyPrompt: string,
    formatSuccess: (
      st: SecretStatus,
      autoEnabled: boolean,
      appliedPatch: Partial<AppSettings> | null,
    ) => string,
    clearInput: () => void,
    errorPrefix = '保存失败',
    autoEnablePatch?: (st: SecretStatus) => Partial<AppSettings> | null,
  ) => {
    if (secretActionPendingRef.current) return;
    const trimmed = rawValue.trim();
    if (!trimmed) {
      setFeedbackMsg(emptyPrompt);
      return;
    }
    const isUrlSecret = key === 'feishu_webhook' || key === 'ntfy_topic_url';
    const validationErr = validateSecretInput(rawValue, {
      label: isUrlSecret ? '配置地址' : '密钥或令牌',
      isUrlSecret,
    });
    if (validationErr) {
      setFeedbackMsg(`${errorPrefix}：${validationErr}`);
      return;
    }
    const { epoch, seq } = beginSecretAction();
    try {
      await bridge.saveSecret(key, trimmed);
      if (!isDrawerEpochActive(epoch) || seq !== secretActionSeqRef.current) return;
      clearInput();
      const st = await refreshSecrets(epoch);
      if (!st || !isDrawerEpochActive(epoch) || seq !== secretActionSeqRef.current) return;
      let autoEnabled = false;
      const patch = autoEnablePatch?.(st) ?? null;
      if (patch && settingsReady) {
        autoEnabled = await applySettingsSafely(patch);
        if (!isDrawerEpochActive(epoch) || seq !== secretActionSeqRef.current) return;
        if (!autoEnabled) return;
      }
      setFeedbackMsg(formatSuccess(st, autoEnabled, patch));
    } catch (err) {
      if (!isDrawerEpochActive(epoch) || seq !== secretActionSeqRef.current) return;
      setFeedbackMsg(`${errorPrefix}：${formatUserErrorZh(err, { proxyMode: latestSettingsRef.current.proxy_mode })}`);
    } finally {
      endSecretAction(seq);
    }
  };

  const clearSecrets = async (
    keys: SecretKey[],
    successText: string,
    disablePatch?: () => Partial<AppSettings> | null,
  ) => {
    if (secretActionPendingRef.current) return;
    const { epoch, seq } = beginSecretAction();
    try {
      await saveSecretsAtomically(
        bridge,
        keys.map((k) => ({ key: k, value: '' })),
      );
      if (!isDrawerEpochActive(epoch) || seq !== secretActionSeqRef.current) return;
      const st = await refreshSecrets(epoch);
      if (!st || !isDrawerEpochActive(epoch) || seq !== secretActionSeqRef.current) return;
      const patch = disablePatch?.();
      if (patch && settingsReady) {
        const ok = await applySettingsSafely(patch);
        if (!isDrawerEpochActive(epoch) || seq !== secretActionSeqRef.current) return;
        if (!ok) return;
      }
      setFeedbackMsg(successText);
    } catch (err) {
      if (!isDrawerEpochActive(epoch) || seq !== secretActionSeqRef.current) return;
      setFeedbackMsg(`清除失败：${formatUserErrorZh(err, { proxyMode: latestSettingsRef.current.proxy_mode })}`);
    } finally {
      endSecretAction(seq);
    }
  };

  const handleSavePushPlus = () =>
    saveSingleSecret(
      'pushplus_token',
      pushplusInput,
      '请输入 PushPlus Token 后再保存',
      (st, autoEnabled, patch) => {
        const parts: string[] = [
          `PushPlus 密钥已通过 ${st.secret_storage_backend || '系统加密存储'} 保存`,
        ];
        if (autoEnabled && patch?.wechat_pushplus_enabled) {
          parts.push('并已自动开启个人微信推送（如需语音直呼请手动开启语音开关）');
        }
        if (autoEnabled && patch?.voice_phone_provider === 'PushPlusVoice') {
          parts.push('已自动将语音通道切换为 PushPlus 语音电话');
        }
        return parts.join('，');
      },
      () => setPushplusInput(''),
      '保存失败',
      (st) => {
        const patch: Partial<AppSettings> = {};
        if (!latestSettingsRef.current.wechat_pushplus_enabled) {
          patch.wechat_pushplus_enabled = true;
        }
        if (!st.has_miaotixing_id && latestSettingsRef.current.voice_phone_provider === 'Miaotixing') {
          patch.voice_phone_provider = 'PushPlusVoice';
        }
        return Object.keys(patch).length > 0 ? patch : null;
      },
    );

  const handleSaveFeishu = () =>
    saveSingleSecret(
      'feishu_webhook',
      feishuInput,
      '请输入飞书机器人 Webhook 地址后再保存',
      (_st, autoEnabled) =>
        autoEnabled ? '飞书机器人 Webhook 已加密保存，并已自动开启飞书推送' : '飞书机器人 Webhook 已加密保存',
      () => setFeishuInput(''),
      '保存飞书 Webhook 失败',
      () => (!latestSettingsRef.current.feishu_enabled ? { feishu_enabled: true } : null),
    );

  const handleSaveMiaotixing = () =>
    saveSingleSecret(
      'miaotixing_id',
      miaotixingInput,
      '请输入喵提醒码 ID 后再保存',
      (st, autoEnabled, patch) => {
        const switchedToMiaotixing = Boolean(autoEnabled && patch?.voice_phone_provider === 'Miaotixing');
        const enabledVoice = Boolean(autoEnabled && patch?.voice_phone_enabled);
        if (switchedToMiaotixing && enabledVoice) {
          return '喵提醒 ID 已加密保存，已自动切换语音通道为喵提醒并开启紧急语音电话呼叫';
        }
        if (switchedToMiaotixing) {
          return '喵提醒 ID 已加密保存，并已自动切换语音通道为喵提醒语音直呼';
        }
        if (!settingsReady) {
          return '喵提醒 ID 已加密保存（配置加载完成后将同步语音通道）';
        }
        if (st.has_pushplus_token && latestSettingsRef.current.voice_phone_provider !== 'Miaotixing') {
          return '喵提醒 ID 已加密保存（当前语音通道仍为 PushPlus，可在下方一键切换为喵提醒）';
        }
        return enabledVoice
          ? '喵提醒 ID 已加密保存，并已自动开启紧急语音电话呼叫'
          : '喵提醒 ID 已加密保存';
      },
      () => setMiaotixingInput(''),
      '保存失败',
      (st) => {
        const patch: Partial<AppSettings> = {};
        if (!latestSettingsRef.current.voice_phone_enabled) {
          patch.voice_phone_enabled = true;
        }
        if (!st.has_pushplus_token && latestSettingsRef.current.voice_phone_provider !== 'Miaotixing') {
          patch.voice_phone_provider = 'Miaotixing';
        }
        return Object.keys(patch).length > 0 ? patch : null;
      },
    );

  const handleSaveNtfy = () =>
    saveSingleSecret(
      'ntfy_topic_url',
      ntfyInput,
      '请输入 ntfy 私密频道名（如 bcm-my-secret）或完整地址后再保存',
      (_st, autoEnabled) =>
        autoEnabled ? 'ntfy 安卓免费强提醒频道已加密保存，并已自动开启 ntfy 推送' : 'ntfy 安卓免费强提醒频道已加密保存',
      () => setNtfyInput(''),
      '保存 ntfy 频道失败',
      () => (!latestSettingsRef.current.ntfy_enabled ? { ntfy_enabled: true } : null),
    );

  const handleSaveWxPusher = async () => {
    if (secretActionPendingRef.current) return;
    const token = wxAppTokenInput.trim();
    const uid = wxUidInput.trim();
    if (!token && !uid) {
      setFeedbackMsg('请输入 WxPusher AppToken 或 UID 后再保存');
      return;
    }
    if (token) {
      const err = validateSecretInput(wxAppTokenInput, { label: 'WxPusher AppToken' });
      if (err) {
        setFeedbackMsg(`保存 WxPusher 配置失败：${err}`);
        return;
      }
    }
    if (uid) {
      const err = validateSecretInput(wxUidInput, { label: 'WxPusher UID' });
      if (err) {
        setFeedbackMsg(`保存 WxPusher 配置失败：${err}`);
        return;
      }
    }
    const { epoch, seq } = beginSecretAction();
    const entries: Array<{ key: SecretKey; value: string }> = [];
    if (token) entries.push({ key: 'wxpusher_app_token', value: token });
    if (uid) entries.push({ key: 'wxpusher_uid', value: uid });
    try {
      await saveSecretsAtomically(bridge, entries);
      if (isDrawerEpochActive(epoch)) {
        if (token) setWxAppTokenInput('');
        if (uid) setWxUidInput('');
      }
      if (!isDrawerEpochActive(epoch) || seq !== secretActionSeqRef.current) return;
      const st = await refreshSecrets(epoch);
      if (!st || !isDrawerEpochActive(epoch) || seq !== secretActionSeqRef.current) return;
      if (st.has_wxpusher_app_token && st.has_wxpusher_uid) {
        let autoEnabled = false;
        if (settingsReady && !latestSettingsRef.current.wxpusher_enabled) {
          autoEnabled = await applySettingsSafely({ wxpusher_enabled: true });
          if (!isDrawerEpochActive(epoch) || seq !== secretActionSeqRef.current) return;
          if (!autoEnabled) return;
        }
        setFeedbackMsg(
          autoEnabled ? 'WxPusher 配置已加密保存，并已自动开启 WxPusher 推送' : 'WxPusher 配置已加密保存',
        );
      } else if (!st.has_wxpusher_app_token) {
        setFeedbackMsg('WxPusher UID 已加密保存（请继续补充 AppToken 后即可测试）');
      } else {
        setFeedbackMsg('WxPusher AppToken 已加密保存（请继续补充 UID 后即可测试）');
      }
    } catch (err) {
      if (!isDrawerEpochActive(epoch) || seq !== secretActionSeqRef.current) return;
      setFeedbackMsg(`保存 WxPusher 配置失败：${formatUserErrorZh(err, { proxyMode: latestSettingsRef.current.proxy_mode })}`);
    } finally {
      endSecretAction(seq);
    }
  };

  const handleSaveCoinGlass = () =>
    saveSingleSecret(
      'coinglass_api_key',
      coinglassKeyInput,
      '请输入 CoinGlass API Key 后再保存',
      (st) => `CoinGlass Open API Key 已通过 ${st.secret_storage_backend || '系统加密存储'} 保存`,
      () => setCoinglassKeyInput(''),
    );

  const handleSavePersonalReadOnlyApi = async () => {
    if (secretActionPendingRef.current) return;
    const key = bnReadOnlyKeyInput.trim();
    const sec = bnReadOnlySecretInput.trim();
    if (!key && !sec) {
      setFeedbackMsg('请输入只读 Binance API Key 或 Secret 后再保存');
      return;
    }
    if (key) {
      const err = validateSecretInput(bnReadOnlyKeyInput, { label: '只读 API Key' });
      if (err) {
        setFeedbackMsg(`保存只读 API 密钥失败：${err}`);
        return;
      }
    }
    if (sec) {
      const err = validateSecretInput(bnReadOnlySecretInput, { label: '只读 API Secret' });
      if (err) {
        setFeedbackMsg(`保存只读 API 密钥失败：${err}`);
        return;
      }
    }
    const { epoch, seq } = beginSecretAction();
    const entries: Array<{ key: SecretKey; value: string }> = [];
    if (key) entries.push({ key: 'binance_readonly_api_key', value: key });
    if (sec) entries.push({ key: 'binance_readonly_api_secret', value: sec });
    try {
      await saveSecretsAtomically(bridge, entries);
      if (isDrawerEpochActive(epoch)) {
        if (key) setBnReadOnlyKeyInput('');
        if (sec) setBnReadOnlySecretInput('');
      }
      onPersonalReadonlySecretsMutated?.();
      if (!isDrawerEpochActive(epoch) || seq !== secretActionSeqRef.current) return;
      const st = await refreshSecrets(epoch);
      if (!st || !isDrawerEpochActive(epoch) || seq !== secretActionSeqRef.current) return;
      const backend = st.secret_storage_backend || '系统加密存储';
      const switchHint = latestSettingsRef.current.personal_readonly_api_enabled
        ? ''
        : '（请开启上方「启用个人只读 API 仓位对照」开关后即可测试或对照）';
      setFeedbackMsg(`个人只读 Binance API 密钥已通过 ${backend} 加密保存${switchHint}`);
    } catch (err) {
      if (!isDrawerEpochActive(epoch) || seq !== secretActionSeqRef.current) return;
      setFeedbackMsg(`保存只读 API 密钥失败：${formatUserErrorZh(err, { proxyMode: latestSettingsRef.current.proxy_mode })}`);
    } finally {
      endSecretAction(seq);
    }
  };

  const handleClearPersonalReadOnlyApi = async () => {
    if (secretActionPendingRef.current) return;
    setConfirmClearTarget(null);
    if (!settingsReady) {
      setFeedbackMsg('本地配置尚在加载中，请稍候再试');
      return;
    }
    const { epoch, seq } = beginSecretAction();
    try {
      await saveSecretsAtomically(bridge, [
        { key: 'binance_readonly_api_key', value: '' },
        { key: 'binance_readonly_api_secret', value: '' },
      ]);
      onPersonalReadonlySecretsMutated?.();
      if (!isDrawerEpochActive(epoch) || seq !== secretActionSeqRef.current) return;
      await refreshSecrets(epoch);
      const ok = await applySettingsSafely({ personal_readonly_api_enabled: false });
      if (ok && isDrawerEpochActive(epoch) && seq === secretActionSeqRef.current) {
        setFeedbackMsg('已清除个人只读 API 密钥并关闭仓位对照开关');
      }
    } catch (err) {
      if (!isDrawerEpochActive(epoch) || seq !== secretActionSeqRef.current) return;
      setFeedbackMsg(`清除个人 API 密钥失败：${formatUserErrorZh(err, { proxyMode: latestSettingsRef.current.proxy_mode })}`);
    } finally {
      endSecretAction(seq);
    }
  };

  const handleTestPersonalReadOnlyApi = async () => {
    if (testingPersonalApiRef.current) return;
    const epoch = openEpochRef.current;
    const seq = ++personalApiTestSeqRef.current;
    testingPersonalApiRef.current = true;
    setTestingPersonalApi(true);
    try {
      const snap = await bridge.getPersonalAccountSnapshot();
      if (!isDrawerEpochActive(epoch) || seq !== personalApiTestSeqRef.current) return;
      const warnSuffix = snap.data_warning ? `（提示：${snap.data_warning}）` : '';
      setFeedbackMsg(
        `只读连接成功：账户保证金余额 $${formatLocaleNumber(snap.margin_balance_usdt, { maximumFractionDigits: 2 })}，当前活跃仓位 ${snap.positions.length} 个${warnSuffix}`,
      );
    } catch (err) {
      if (!isDrawerEpochActive(epoch) || seq !== personalApiTestSeqRef.current) return;
      setFeedbackMsg(
        `只读 API 连接检查失败：${formatUserErrorZh(err, { proxyMode: latestSettingsRef.current.proxy_mode })}`,
      );
    } finally {
      if (seq === personalApiTestSeqRef.current) {
        testingPersonalApiRef.current = false;
        if (isMountedRef.current) {
          setTestingPersonalApi(false);
        }
      }
    }
  };

  const handleTestCoinGlass = async () => {
    if (testingCoinGlassRef.current) return;
    const epoch = openEpochRef.current;
    const seq = ++cgTestSeqRef.current;
    testingCoinGlassRef.current = true;
    setTestingCoinGlass(true);
    setFeedbackMsg('正在验证 CoinGlass API 连通性...');
    try {
      const res = bridge.testCoinGlassApiKey
        ? await bridge.testCoinGlassApiKey()
        : await bridge.getDerivativesOverview('BTCUSDT', '5m').then((ov) => ({
            ok: ov.coinglass_api_enhanced,
            message: ov.coinglass_api_enhanced
              ? 'CoinGlass 接口连通正常（已补充全网 1 小时爆仓数据）'
              : ov.coinglass_error || 'CoinGlass 暂未生效，请检查 API Key 或网络',
          }));
      if (!isDrawerEpochActive(epoch) || seq !== cgTestSeqRef.current) return;
      setFeedbackMsg(formatUserErrorZh(res.message, { proxyMode: latestSettingsRef.current.proxy_mode }));
    } catch (err) {
      if (!isDrawerEpochActive(epoch) || seq !== cgTestSeqRef.current) return;
      setFeedbackMsg(
        `CoinGlass 测试失败：${formatUserErrorZh(err, { proxyMode: latestSettingsRef.current.proxy_mode })}`,
      );
    } finally {
      if (seq === cgTestSeqRef.current) {
        testingCoinGlassRef.current = false;
        if (isMountedRef.current) {
          setTestingCoinGlass(false);
        }
      }
    }
  };

  const handleTestChannel = async (kind: ChannelKind) => {
    const epoch = openEpochRef.current;
    const seq = ++testChannelSeqRef.current;
    setFeedbackMsg('正在请求通道测试...');
    try {
      const res = await bridge.testChannel(kind);
      if (!isDrawerEpochActive(epoch) || seq !== testChannelSeqRef.current) return;
      const s = latestSettingsRef.current;
      const channelEnabled =
        kind === 'FeishuWebhook'
          ? s.feishu_enabled
          : kind === 'WechatPushPlus'
            ? s.wechat_pushplus_enabled
            : kind === 'WechatWxPusher'
              ? s.wxpusher_enabled
              : kind === 'NtfyPush'
                ? s.ntfy_enabled
                : s.voice_phone_enabled;
      const msg = formatUserErrorZh(res.message, { proxyMode: s.proxy_mode, source: 'notify' });
      setFeedbackMsg(
        channelEnabled
          ? msg
          : `${msg}（提示：当前该通道实盘开关仍处于关闭状态，请开启上方开关后才会接收实盘推送）`,
      );
    } catch (err) {
      if (!isDrawerEpochActive(epoch) || seq !== testChannelSeqRef.current) return;
      setFeedbackMsg(
        `通道测试失败：${formatUserErrorZh(err, { proxyMode: latestSettingsRef.current.proxy_mode, source: 'notify' })}`,
      );
    }
  };

  const runMobileAction = async (
    op: () => Promise<MobileMonitoringStatus>,
    onDone?: (st: MobileMonitoringStatus) => string | null,
  ) => {
    if (mobileActionPendingRef.current) return;
    const epoch = openEpochRef.current;
    const seq = ++mobileActionSeqRef.current;
    mobileActionPendingRef.current = true;
    setMobileBusy(true);
    try {
      const next = await op();
      if (!isDrawerEpochActive(epoch) || seq !== mobileActionSeqRef.current) return;
      setMobileStatus(next);
      const msg = onDone?.(next);
      if (msg) {
        setFeedbackMsg(msg);
      }
    } catch (err) {
      if (!isDrawerEpochActive(epoch) || seq !== mobileActionSeqRef.current) return;
      setFeedbackMsg(`移动端配置失败：${formatUserErrorZh(err, { proxyMode: latestSettingsRef.current.proxy_mode })}`);
    } finally {
      if (seq === mobileActionSeqRef.current) {
        mobileActionPendingRef.current = false;
        if (isMountedRef.current) {
          setMobileBusy(false);
        }
      }
    }
  };

  const showingCustomProxy =
    settings.proxy_mode.kind === 'custom_proxy' || customProxyDraftSelected;
  const customProxyValidation =
    showingCustomProxy && customProxyUrl.trim()
      ? validateCustomProxyUrl(customProxyUrl)
      : null;
  const customProxySecurityWarning =
    customProxyValidation?.ok && customProxyValidation.warning
      ? customProxyValidation.warning
      : null;
  const hasUnappliedCustomProxy =
    (customProxyDraftSelected && settings.proxy_mode.kind !== 'custom_proxy') ||
    (settings.proxy_mode.kind === 'custom_proxy' &&
      customProxyUrl.trim() !== settings.proxy_mode.url.trim());
  const activeProxyLabel =
    settings.proxy_mode.kind === 'direct_first_auto'
      ? '免梯直连优先'
      : settings.proxy_mode.kind === 'system_proxy'
        ? '跟随本机系统代理'
        : `自定义代理 (${redactProxyUrlUserinfo(settings.proxy_mode.url)})`;

  const setProxySwitchState = (switching: boolean) => {
    proxySwitchPendingRef.current = switching;
    setProxySwitchPending(switching);
    onProxySwitchingChange?.(switching);
  };

  const handleProbe = async (options?: { successFeedback?: string | null; autoProbe?: boolean }) => {
    if (probingRef.current) return;
    const isAutoProbe = Boolean(options?.autoProbe);
    const epoch = openEpochRef.current;
    const seq = ++probeSeqRef.current;
    if (isAutoProbe) {
      autoProbeInFlightSeqRef.current = seq;
    }
    probingRef.current = true;
    setProbing(true);
    try {
      const report = await bridge.probeEndpoints();
      const canApply = isAutoProbe
        ? isMountedRef.current && seq === probeSeqRef.current
        : isDrawerEpochActive(epoch) && seq === probeSeqRef.current;
      if (!canApply) return;
      const sorted = sortEndpointsStable(report);
      hasLocalProbeRef.current = true;
      setEndpoints(sorted);
      onEndpointsUpdated?.(sorted);
      if (!savingProxyRef.current) {
        setProxySwitchState(false);
      }
      if (isDrawerEpochActive(epoch)) {
        if (options && 'successFeedback' in options) {
          setFeedbackMsg(options.successFeedback ?? null);
        } else if (hasUnappliedCustomProxy) {
          setFeedbackMsg(
            `自定义代理尚未点击「应用」，本次测速仍沿用当前已生效策略（${activeProxyLabel}）；如需测速新代理地址，请先点击「应用」`,
          );
        } else {
          setFeedbackMsg(null);
        }
      }
    } catch (err) {
      const canApply = isAutoProbe
        ? isMountedRef.current && seq === probeSeqRef.current
        : isDrawerEpochActive(epoch) && seq === probeSeqRef.current;
      if (!canApply) return;
      if (!savingProxyRef.current) {
        setProxySwitchState(false);
      }
      if (isDrawerEpochActive(epoch)) {
        const errPrefix = options?.successFeedback
          ? `${options.successFeedback}，但节点测速失败`
          : '节点测速失败';
        setFeedbackMsg(
          `${errPrefix}：${formatUserErrorZh(err, { proxyMode: latestSettingsRef.current.proxy_mode })}`,
        );
      }
    } finally {
      if (autoProbeInFlightSeqRef.current === seq) {
        autoProbeInFlightSeqRef.current = 0;
      }
      const canFinish = isAutoProbe
        ? isMountedRef.current && seq === probeSeqRef.current
        : isDrawerEpochActive(epoch) && seq === probeSeqRef.current;
      if (canFinish) {
        probingRef.current = false;
        setProbing(false);
      }
    }
  };

  const applySettingsSafely = async (
    patch: Partial<AppSettings>,
    successFeedback: string | null = null,
  ): Promise<boolean> => {
    if (!settingsReady) {
      setFeedbackMsg('本地配置尚在加载中，请稍候再试');
      return false;
    }
    const seq = ++settingsSaveSeqRef.current;
    const base = latestSettingsRef.current;
    const next: AppSettings = { ...base, ...patch };
    latestSettingsRef.current = next;
    settingsSaveInFlightRef.current += 1;
    try {
      await onSaveSettings(next);
      if (seq > confirmedSeqRef.current) {
        confirmedSeqRef.current = seq;
        confirmedSettingsRef.current = next;
      }
      if (seq === settingsSaveSeqRef.current) {
        setFeedbackMsg(successFeedback);
      }
      return true;
    } catch (err) {
      if (seq === settingsSaveSeqRef.current) {
        latestSettingsRef.current = confirmedSettingsRef.current;
        setFeedbackMsg(`保存配置失败：${formatUserErrorZh(err, { proxyMode: latestSettingsRef.current.proxy_mode })}`);
      }
      return false;
    } finally {
      settingsSaveInFlightRef.current = Math.max(0, settingsSaveInFlightRef.current - 1);
      if (settingsSaveInFlightRef.current === 0) {
        latestSettingsRef.current = confirmedSettingsRef.current;
      }
    }
  };

  const applyProxyModeNonBlocking = async (
    nextProxy: ProxyMode,
    options?: { successFeedback?: string | null; autoProbe?: boolean },
  ): Promise<boolean> => {
    if (!settingsReady) {
      setFeedbackMsg('本地配置尚在加载中，请稍候再试');
      return false;
    }
    // Invalidate any in-flight probe started under the previous proxy mode so stale
    // responses never overwrite newer results or keep the re-probe button locked.
    probeSeqRef.current += 1;
    probingRef.current = false;
    setProbing(false);
    const saveSeq = ++proxySaveSeqRef.current;
    savingProxyRef.current = true;
    setSavingProxy(true);
    setProxySwitchState(true);
    try {
      const ok = await applySettingsSafely(
        { proxy_mode: nextProxy },
        options?.successFeedback ?? null,
      );
      if (saveSeq !== proxySaveSeqRef.current) return false;
      if (!ok) {
        savingProxyRef.current = false;
        setProxySwitchState(false);
        return false;
      }
      // Supersede any manual probe started while saveSettings was still in flight.
      probeSeqRef.current += 1;
      probingRef.current = false;
      setProbing(false);
      if (nextProxy.kind === 'custom_proxy') {
        lastSyncedCustomProxyUrlRef.current = nextProxy.url;
        setCustomProxyDraftSelected(false);
      }
      void refreshSecrets(openEpochRef.current).catch((refreshErr) => {
        console.warn('[bcm] refreshSecrets after proxy save failed:', refreshErr);
      });
      savingProxyRef.current = false;
      setSavingProxy(false);
      if (options?.autoProbe) {
        setProxySwitchState(true);
        void handleProbe({ successFeedback: options.successFeedback ?? null, autoProbe: true });
      } else {
        setProxySwitchState(false);
      }
      return true;
    } finally {
      if (saveSeq === proxySaveSeqRef.current) {
        savingProxyRef.current = false;
        setSavingProxy(false);
      }
    }
  };

  const selectNonCustomProxyMode = async (kind: 'direct_first_auto' | 'system_proxy') => {
    setCustomProxyDraftSelected(false);
    if (latestSettingsRef.current.proxy_mode.kind === kind) {
      if (hasRedactedProxyPlaceholder(customProxyUrl)) {
        setCustomProxyUrl('');
      }
      setFeedbackMsg(null);
      return;
    }
    const modeLabel = kind === 'direct_first_auto' ? '免梯直连优先' : '跟随本机系统代理';
    const ok = await applyProxyModeNonBlocking(
      { kind },
      { successFeedback: `已切换至${modeLabel}`, autoProbe: true },
    );
    if (ok && hasRedactedProxyPlaceholder(customProxyUrl)) {
      setCustomProxyUrl('');
    }
  };

  const handleApplyCustomProxy = async () => {
    const trimmed = customProxyUrl.trim();
    if (!trimmed) {
      setFeedbackMsg(
        '自定义代理地址不能为空，请填写 http://、https://、socks5:// 或 socks5h:// 开头的代理地址',
      );
      return;
    }
    if (
      hasRedactedProxyPlaceholder(trimmed) &&
      (latestSettingsRef.current.proxy_mode.kind !== 'custom_proxy' ||
        trimmed !== latestSettingsRef.current.proxy_mode.url.trim())
    ) {
      setFeedbackMsg('代理凭据已脱敏，如需修改自定义代理请重新填写完整的用户名与密码');
      return;
    }
    const validation = validateCustomProxyUrl(trimmed);
    if (!validation.ok) {
      setFeedbackMsg(validation.error);
      return;
    }
    setCustomProxyUrl(validation.url);
    const appliedFeedback = `已应用自定义代理：${redactProxyUrlUserinfo(validation.url)}`;
    const appliedSameCustom =
      latestSettingsRef.current.proxy_mode.kind === 'custom_proxy' &&
      latestSettingsRef.current.proxy_mode.url.trim() === validation.url.trim();
    const ok = await applyProxyModeNonBlocking(
      { kind: 'custom_proxy', url: validation.url },
      { successFeedback: appliedFeedback, autoProbe: true },
    );
    if (ok && appliedSameCustom) {
      onProxyReapplied?.();
    }
  };

  const activeVoiceKind: ChannelKind =
    settings.voice_phone_provider === 'Miaotixing'
      ? 'VoicePhoneMiaotixing'
      : 'VoicePhonePushPlus';

  const voiceSecretConfigured =
    settings.voice_phone_provider === 'Miaotixing'
      ? Boolean(secretStatus?.has_miaotixing_id)
      : Boolean(secretStatus?.has_pushplus_token);
  const voiceReady = settings.voice_phone_enabled && voiceSecretConfigured;
  const pushplusConfigured = Boolean(secretStatus?.has_pushplus_token);
  const miaotixingConfigured = Boolean(secretStatus?.has_miaotixing_id);
  const ntfyConfigured = Boolean(secretStatus?.has_ntfy_topic_url);
  const feishuConfigured = Boolean(secretStatus?.has_feishu_webhook);
  const wxpusherConfigured = Boolean(
    secretStatus?.has_wxpusher_app_token && secretStatus?.has_wxpusher_uid,
  );
  const wxpusherAnyConfigured = Boolean(
    secretStatus?.has_wxpusher_app_token || secretStatus?.has_wxpusher_uid,
  );
  const coinglassConfigured = Boolean(secretStatus?.has_coinglass_api_key);
  const readOnlyKeysConfigured = Boolean(
    secretStatus?.has_binance_readonly_api_key && secretStatus?.has_binance_readonly_api_secret,
  );
  const readOnlyTestReady = settings.personal_readonly_api_enabled && readOnlyKeysConfigured;
  const undecryptableSummary = summarizeUndecryptableKeys(secretStatus?.undecryptable_keys);
  const displayVersion = (updateInfo?.current_version || appVersion || '').trim();
  const safeReleaseUrl = updateInfo
    ? normalizeTrustedReleaseUrl(updateInfo.release_url)
    : 'https://github.com/Aw999Lab/bcm-terminal/releases/latest';
  const isLatestVersionIgnored = Boolean(
    updateInfo?.update_available &&
      updateInfo.latest_version &&
      ignoredUpdateVersion === updateInfo.latest_version,
  );
  const netAnalysis = analyzeNetworkHealth(endpoints, settings.proxy_mode, {
    probing,
    proxySwitchPending,
  });

  const handleQuickNetworkAction = (kind: NetworkQuickActionKind) => {
    if (kind === 'switch_direct') {
      void selectNonCustomProxyMode('direct_first_auto');
    } else if (kind === 'switch_system') {
      void selectNonCustomProxyMode('system_proxy');
    } else {
      setCustomProxyDraftSelected(true);
      requestAnimationFrame(() => customProxyInputRef.current?.focus());
    }
  };

  const confirmingInstallActive = Boolean(
    confirmingInstall && updateInfo?.supported && updateInfo?.update_available && !installingUpdate,
  );

  return (
    <div className="bn-drawer-backdrop" onClick={onClose}>
      <aside
        ref={drawerRef}
        tabIndex={-1}
        className="bn-drawer"
        role="dialog"
        aria-modal="true"
        aria-label="通知与网络配置抽屉"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="bn-drawer-handle" aria-hidden="true" />
        <div
          inert={confirmingInstallActive || undefined}
          aria-hidden={confirmingInstallActive || undefined}
          style={{
            height: 54,
            padding: '0 18px',
            borderBottom: '1px solid var(--color-LineSubtle)',
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            flexShrink: 0,
          }}
        >
          <span style={{ fontSize: 16, fontWeight: 700 }}>通知电话与免梯网络中枢</span>
          <button ref={closeBtnRef} type="button" className="bn-tiny-btn" onClick={onClose}>
            关闭
          </button>
        </div>

        <div
          className="bn-line-tabs bn-drawer-tabs"
          role="tablist"
          aria-label="设置与网络分类"
          inert={confirmingInstallActive || undefined}
          aria-hidden={confirmingInstallActive || undefined}
          onKeyDown={handleTablistKeyDown}
          style={{ flexShrink: 0 }}
        >
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === 'notify'}
            tabIndex={activeTab === 'notify' ? 0 : -1}
            className={`bn-line-tab ${activeTab === 'notify' ? 'active' : ''}`}
            onClick={() => setActiveTab('notify')}
          >
            通知与电话
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === 'network'}
            tabIndex={activeTab === 'network' ? 0 : -1}
            className={`bn-line-tab ${activeTab === 'network' ? 'active' : ''}`}
            onClick={() => setActiveTab('network')}
          >
            免梯网络
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === 'api'}
            tabIndex={activeTab === 'api' ? 0 : -1}
            className={`bn-line-tab ${activeTab === 'api' ? 'active' : ''}`}
            onClick={() => setActiveTab('api')}
          >
            只读 API 对照
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === 'update'}
            tabIndex={activeTab === 'update' ? 0 : -1}
            className={`bn-line-tab ${activeTab === 'update' ? 'active' : ''}`}
            onClick={() => setActiveTab('update')}
          >
            版本更新
          </button>
        </div>

        <div className="bn-drawer-body">
        <div
          inert={confirmingInstallActive || undefined}
          aria-hidden={confirmingInstallActive || undefined}
        >
        {dbDegraded && (
          <div
            role="alert"
            style={{
              margin: '12px 18px 0',
              padding: '10px 12px',
              borderRadius: 6,
              background: 'rgba(246, 70, 93, 0.12)',
              border: '1px solid var(--color-Sell)',
              color: 'var(--color-Sell)',
              fontSize: 12,
              display: 'flex',
              flexDirection: 'column',
              gap: 8,
            }}
          >
            <div>
              本地数据库处于只读保护模式：{dbErrorSummary ?? '磁盘数据库启动加锁失败'}
              。为防止配置或密钥在退出后丢失，当前写入已暂停。
            </div>
            {onRetryOpenDb && (
              <div>
                <button type="button" className="bn-tiny-btn" onClick={onRetryOpenDb}>
                  重试打开磁盘库
                </button>
              </div>
            )}
          </div>
        )}
        {settingsTempUnlocked && (
          <div
            role="alert"
            style={{
              margin: '12px 18px 0',
              padding: '10px 12px',
              borderRadius: 6,
              background: 'rgba(252, 213, 53, 0.12)',
              border: '1px solid var(--color-PrimaryYellow)',
              color: 'var(--color-PrimaryYellow)',
              fontSize: 12,
              display: 'flex',
              flexDirection: 'column',
              gap: 8,
            }}
          >
            <div>
              当前处于临时默认配置浏览态（未成功读取磁盘原配置），为防误覆写真实设置已禁止自动落盘。
            </div>
            <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
              {onRetryLoadSettings && (
                <button type="button" className="bn-tiny-btn" onClick={onRetryLoadSettings}>
                  重试读取
                </button>
              )}
              {onConfirmOverwriteDefaultSettings && (
                <button
                  type="button"
                  className="bn-tiny-btn"
                  onClick={() => {
                    void onConfirmOverwriteDefaultSettings()
                      .then(() => {
                        setFeedbackMsg('已确认将当前默认配置写入本地磁盘');
                      })
                      .catch((err) => {
                        setFeedbackMsg(`覆盖写入失败：${formatUserErrorZh(err)}`);
                      });
                  }}
                >
                  确认覆盖磁盘配置
                </button>
              )}
            </div>
          </div>
        )}
        {!settingsReady && (
          settingsLoadError ? (
            <div
              role="alert"
              style={{
                margin: '12px 18px 0',
                padding: '10px 12px',
                borderRadius: 6,
                background: 'rgba(246, 70, 93, 0.12)',
                border: '1px solid var(--color-Sell)',
                color: 'var(--color-Sell)',
                fontSize: 12,
                display: 'flex',
                flexDirection: 'column',
                gap: 8,
              }}
            >
              <div>本地配置读取失败：{settingsLoadError}</div>
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                {onRetryLoadSettings && (
                  <button type="button" className="bn-tiny-btn" onClick={onRetryLoadSettings}>
                    重试读取
                  </button>
                )}
                {onUnlockDefaultSettings && (
                  <button type="button" className="bn-tiny-btn" onClick={onUnlockDefaultSettings}>
                    使用默认配置恢复解锁
                  </button>
                )}
              </div>
            </div>
          ) : (
            <div
              role="status"
              style={{
                margin: '12px 18px 0',
                padding: '8px 12px',
                borderRadius: 6,
                background: 'var(--color-CardBg)',
                border: '1px solid var(--color-Line)',
                color: 'var(--color-SecondaryText)',
                fontSize: 12,
              }}
            >
              正在读取本地已保存配置，就绪后即可修改...
            </div>
          )
        )}
        {feedbackMsg && (
          <div
            data-testid="drawer-feedback-banner"
            className={`bn-drawer-feedback-sticky${/失败|错误|无效|异常/.test(feedbackMsg) ? ' is-error' : ''}`}
            role={/失败|错误|无效|异常/.test(feedbackMsg) ? 'alert' : 'status'}
            aria-live={/失败|错误|无效|异常/.test(feedbackMsg) ? undefined : 'polite'}
          >
            <span style={{ flex: 1 }}>{feedbackMsg}</span>
            <button
              type="button"
              className="bn-tiny-btn"
              aria-label="关闭提示"
              onClick={() => setFeedbackMsg(null)}
            >
              ×
            </button>
          </div>
        )}
        </div>

        {activeTab === 'notify' && (
          <div style={{ padding: 18, display: 'flex', flexDirection: 'column', gap: 16 }}>
            {undecryptableSummary.notifyLabels.length > 0 && (
              <div
                role="alert"
                data-testid="notify-secrets-decrypt-warning"
                style={{
                  padding: '8px 10px',
                  borderRadius: 6,
                  background: 'rgba(246, 70, 93, 0.12)',
                  border: '1px solid rgba(246, 70, 93, 0.35)',
                  color: 'var(--color-Sell)',
                  fontSize: 12,
                  lineHeight: '18px',
                }}
              >
                检测到以下本地加密凭据解密失败（{undecryptableSummary.notifyLabels.join('、')}），可能因跨机迁移或系统密钥变化导致；原密文记录已保留保护，请重新填写并保存，或点击「清除」重置。
              </div>
            )}

            <div
              style={{
                background: 'var(--color-CardBg)',
                borderRadius: 8,
                padding: 14,
                display: 'flex',
                flexDirection: 'column',
                gap: 10,
              }}
            >
              <div style={{ fontWeight: 700, fontSize: 13, display: 'flex', alignItems: 'center', gap: 6 }}>
                <span>1. 零门槛即时提醒与外观（无需注册，打开即用）</span>
                <HelpTip
                  label="零门槛本地提醒"
                  text="无需注册任何第三方账号：开启声音即可在电脑或手机直接响铃与人声念单；开启桌面信号弹窗会在右下角置顶弹出提醒卡片。"
                />
              </div>
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
                <span style={{ color: 'var(--color-SecondaryText)' }}>界面外观主题</span>
                <div className="bn-theme-seg" role="group" aria-label="界面外观主题">
                  <button
                    type="button"
                    className={`bn-theme-seg-btn ${settings.theme === 'Dark' ? 'is-active' : ''}`}
                    aria-label="外观：深色模式"
                    aria-pressed={settings.theme === 'Dark'}
                    disabled={!settingsReady}
                    onClick={() => {
                      if (settings.theme !== 'Dark') {
                        void applySettingsSafely({ theme: 'Dark' }, '已切换为深色主题');
                      }
                    }}
                  >
                    深色
                  </button>
                  <button
                    type="button"
                    className={`bn-theme-seg-btn ${settings.theme === 'Light' ? 'is-active' : ''}`}
                    aria-label="外观：浅色模式"
                    aria-pressed={settings.theme === 'Light'}
                    disabled={!settingsReady}
                    onClick={() => {
                      if (settings.theme !== 'Light') {
                        void applySettingsSafely({ theme: 'Light' }, '已切换为浅色主题');
                      }
                    }}
                  >
                    浅色
                  </button>
                </div>
              </div>
              <label style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10 }}>
                <span>开启桌面信号弹窗（默认关闭，仅右下角单处弹出）</span>
                <input
                  type="checkbox"
                  disabled={!settingsReady}
                  checked={settings.popup_enabled}
                  onChange={(e) =>
                    void applySettingsSafely({ popup_enabled: e.target.checked })
                  }
                  style={{ accentColor: '#FCD535', flexShrink: 0 }}
                />
              </label>
              <label style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10 }}>
                <span>声音与语音播报（可在下方切换仅提示音或含人声念单）</span>
                <input
                  type="checkbox"
                  aria-label="声音与语音播报"
                  disabled={!settingsReady}
                  checked={settings.tts_enabled}
                  onChange={(e) => {
                    if (!e.target.checked) {
                      stopAlertAudio();
                      setAudioPreviewStatus(null);
                    }
                    void applySettingsSafely({ tts_enabled: e.target.checked });
                  }}
                  style={{ accentColor: '#FCD535', flexShrink: 0 }}
                />
              </label>
              <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
                <select
                  aria-label="声音提醒模式"
                  disabled={!settingsReady || !settings.tts_enabled}
                  value={normalizeAlertSoundMode(settings.alert_sound_mode)}
                  onChange={(e) =>
                    void applySettingsSafely({ alert_sound_mode: e.target.value })
                  }
                  style={{
                    flex: '1 1 180px',
                    height: 34,
                    borderRadius: 6,
                    border: '1px solid var(--color-Line)',
                    background: 'var(--color-Input)',
                    color: 'var(--color-PrimaryText)',
                    padding: '0 8px',
                    fontSize: 12,
                  }}
                >
                  <option value="chime_and_voice">清脆叮咚 + 自然人声（推荐）</option>
                  <option value="chime_only">仅清脆提示音（最安静）</option>
                  <option value="urgent_alarm">紧急强响铃 + 自然人声</option>
                  <option value="voice_only">
                    {isSpeechSynthesisSupported()
                      ? '仅自然人声播报'
                      : '仅自然人声播报（当前系统不支持，将自动回退提示音）'}
                  </option>
                </select>
                <button
                  type="button"
                  className="bn-btn-gray"
                  disabled={!settingsReady || !settings.tts_enabled}
                  title={!settings.tts_enabled ? '请先开启上方「声音与语音播报」开关' : undefined}
                  onClick={() => {
                    const outcome = playAlertAudio(
                      {
                        title: 'BTCUSDT 点位预警演示',
                        summary: '比特币已触发预设价格，请及时确认行情。',
                        symbol: 'BTCUSDT',
                      },
                      settings.alert_sound_mode,
                    );
                    if (outcome.audioUnavailable) {
                      setAudioPreviewStatus(
                        outcome.audioSuspended
                          ? '音频引擎尚未解锁（请先点击页面任意位置或检查系统静音状态后重试）'
                          : '当前设备无法播放音频提示，请检查浏览器或系统音量设置',
                      );
                    } else if (outcome.fallbackToTone) {
                      setAudioPreviewStatus('当前系统暂不支持人声朗读，已自动回退播放清脆提示音');
                    } else if (outcome.mode === 'chime_only') {
                      setAudioPreviewStatus('正在试听：清脆提示音');
                    } else if (outcome.mode === 'urgent_alarm') {
                      setAudioPreviewStatus(
                        outcome.speechAttempted
                          ? '正在试听：紧急强响铃 + 自然人声'
                          : '正在试听：紧急强响铃（当前系统暂不支持人声朗读）',
                      );
                    } else if (outcome.mode === 'voice_only') {
                      setAudioPreviewStatus('正在试听：自然人声播报');
                    } else {
                      setAudioPreviewStatus(
                        outcome.speechAttempted
                          ? '正在试听：清脆叮咚 + 自然人声'
                          : '正在试听：清脆叮咚（当前系统暂不支持人声朗读）',
                      );
                    }
                  }}
                >
                  试听声音
                </button>
                <button
                  type="button"
                  className="bn-btn-gray"
                  onClick={() => {
                    stopAlertAudio();
                    setAudioPreviewStatus('已停止试听');
                  }}
                >
                  停止
                </button>
              </div>
              {!settings.tts_enabled && (
                <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px' }}>
                  前置提示：请先开启上方「声音与语音播报」开关后即可试听声音与选择提示音模式。
                </div>
              )}
              {audioPreviewStatus && (
                <div
                  data-testid="audio-preview-status"
                  role="status"
                  aria-live="polite"
                  style={{ fontSize: 11, color: 'var(--color-PrimaryYellow)', lineHeight: '16px' }}
                >
                  {audioPreviewStatus}
                </div>
              )}
              {onTriggerDemo && (
                <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
                  <span style={{ fontSize: 11, color: 'var(--color-TertiaryText)' }}>
                    测试右下角置顶信号卡片与告警日志联动效果
                  </span>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    onClick={() => void onTriggerDemo()}
                  >
                    模拟信号弹窗
                  </button>
                </div>
              )}
              {(!isSpeechSynthesisSupported() || mobileStatus?.supported) && (
                <div
                  data-testid="speech-synthesis-unsupported-hint"
                  style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px' }}
                >
                  {mobileStatus?.supported
                    ? '当前移动端 WebView 人声朗读仅桌面端稳定可用，触发告警或选择「仅自然人声播报」时将自动回退为清脆提示音与系统通知提醒。'
                    : '当前设备暂不支持人声朗读，选择「仅自然人声播报」时将自动回退为清脆提示音与系统通知提醒。'}
                </div>
              )}
              {mobileStatus?.supported && (
                <div
                  data-testid="android-keepalive-card"
                  style={{
                    background: 'var(--color-BasicBg)',
                    border: '1px solid var(--color-Line)',
                    borderRadius: 6,
                    padding: 10,
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 8,
                  }}
                >
                  <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                    <span style={{ fontWeight: 700, fontSize: 12, minWidth: 0 }}>
                      安卓通知权限与后台持续监控（Android {mobileStatus.sdkInt >= 33 ? '13+' : '系统'}）
                    </span>
                    <span
                      className="micro-badge"
                      style={{
                        color: mobileStatus.postNotificationsGranted ? 'var(--color-Buy)' : 'var(--color-Sell)',
                        borderColor: mobileStatus.postNotificationsGranted ? 'var(--color-Buy)' : 'var(--color-Sell)',
                      }}
                    >
                      {mobileStatus.postNotificationsGranted ? '通知已授权' : '通知未授权'}
                    </span>
                  </div>
                  <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                    {!mobileStatus.postNotificationsGranted && bridge.requestMobileNotificationPermission && (
                      <button
                        type="button"
                        className="bn-btn-yellow"
                        disabled={mobileBusy}
                        onClick={() =>
                          void runMobileAction(
                            () => bridge.requestMobileNotificationPermission!(),
                            (st) =>
                              st.postNotificationsGranted
                                ? '已授予 Android 系统通知权限'
                                : '未获得系统通知权限，可点击「系统通知设置」手动开启',
                          )
                        }
                      >
                        开启系统通知权限
                      </button>
                    )}
                    {bridge.openMobileNotificationSettings && (
                      <button
                        type="button"
                        className="bn-btn-gray"
                        disabled={mobileBusy}
                        onClick={() =>
                          void runMobileAction(() => bridge.openMobileNotificationSettings!())
                        }
                      >
                        系统通知设置
                      </button>
                    )}
                    {bridge.openMobileBatteryOptimizationSettings && (
                      <button
                        type="button"
                        className="bn-btn-gray"
                        disabled={mobileBusy}
                        onClick={() =>
                          void runMobileAction(() => bridge.openMobileBatteryOptimizationSettings!())
                        }
                      >
                        {mobileStatus.ignoringBatteryOptimizations ? '已豁免电池优化' : '设置电池无限制'}
                      </button>
                    )}
                  </div>
                  {mobileStatus.lastStopReason === 'timeout_data_sync_6h' && !mobileStatus.foregroundServiceActive && (
                    <div
                      data-testid="android-timeout-warning"
                      style={{
                        fontSize: 11,
                        lineHeight: '16px',
                        color: 'var(--color-PrimaryYellow)',
                        background: 'rgba(240, 185, 11, 0.1)',
                        border: '1px solid rgba(240, 185, 11, 0.35)',
                        borderRadius: 4,
                        padding: '6px 8px',
                      }}
                    >
                      受 Android 15+ 系统 dataSync 前台服务每 24 小时 6 小时配额限制，后台保活已自动暂停；可点击下方开关尝试恢复，或配置下方 ntfy/微信强提醒兜底。
                    </div>
                  )}
                  <label style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10 }}>
                    <span>
                      开启后台保活前台服务（常驻通知防杀后台）
                      <span style={{ display: 'block', fontSize: 11, color: 'var(--color-TertiaryText)' }}>
                        状态：{mobileStatus.foregroundServiceActive ? '运行中（已开启防休眠与后台持续同步）' : '未开启（切后台/锁屏可能被系统暂停）'}
                      </span>
                    </span>
                    <input
                      type="checkbox"
                      aria-label="开启安卓后台保活前台服务"
                      disabled={!settingsReady || mobileBusy || !bridge.setMobileBackgroundService}
                      checked={mobileStatus.foregroundServiceActive}
                      onChange={(e) => {
                        const nextEnabled = e.target.checked;
                        void runMobileAction(
                          () => bridge.setMobileBackgroundService!(nextEnabled),
                          (st) => {
                            if (nextEnabled && st.foregroundServiceActive) {
                              return st.postNotificationsGranted
                                ? '已启动安卓后台持续监控服务'
                                : '已启动安卓后台持续监控服务，但系统通知权限未授予（请点击上方「开启系统通知权限」）';
                            }
                            if (nextEnabled && !st.foregroundServiceActive) {
                              return '安卓后台监控服务未能立即启动，请检查系统通知权限或稍后重试';
                            }
                            return '已停止安卓后台持续监控服务';
                          },
                        );
                      }}
                      style={{ accentColor: '#FCD535', flexShrink: 0 }}
                    />
                  </label>
                </div>
              )}
            </div>

            <div
              style={{
                background: 'var(--color-CardBg)',
                borderRadius: 8,
                padding: 14,
                display: 'flex',
                flexDirection: 'column',
                gap: 10,
              }}
            >
              <div style={{ fontWeight: 700, fontSize: 13 }}>2. 紧急语音电话直呼（国内免翻墙，防骚扰冷却锁）</div>
              <label style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10 }}>
                <span>启用紧急语音电话呼叫</span>
                <input
                  type="checkbox"
                  disabled={!settingsReady}
                  checked={settings.voice_phone_enabled}
                  onChange={(e) =>
                    void applySettingsSafely({ voice_phone_enabled: e.target.checked })
                  }
                  style={{ accentColor: '#FCD535', flexShrink: 0 }}
                />
              </label>
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
                <span style={{ color: 'var(--color-SecondaryText)' }}>运营商通道</span>
                <select
                  aria-label="语音电话运营商通道"
                  disabled={!settingsReady}
                  value={settings.voice_phone_provider}
                  onChange={(e) =>
                    void applySettingsSafely({
                      voice_phone_provider: e.target.value as VoicePhoneProvider,
                    })
                  }
                  style={{
                    height: 32,
                    background: 'var(--color-Input)',
                    color: 'var(--color-PrimaryText)',
                    border: '1px solid var(--color-Line)',
                    borderRadius: 6,
                    padding: '0 10px',
                  }}
                >
                  <option value="PushPlusVoice">PushPlus 语音电话</option>
                  <option value="Miaotixing">喵提醒语音直呼</option>
                </select>
              </div>
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
                <span style={{ color: 'var(--color-SecondaryText)' }}>同标的防轰炸冷却秒数</span>
                <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                  <input
                    type="text"
                    inputMode="numeric"
                    maxLength={6}
                    aria-label="同标的防轰炸冷却秒数"
                    disabled={!settingsReady}
                    value={cooldownText}
                    onChange={(e) => setCooldownText(e.target.value)}
                    onBlur={() => {
                      const trimmed = cooldownText.trim();
                      const parsed = parseDecimalOrScientificInput(cooldownText);
                      const nextSecs =
                        Number.isFinite(parsed) && trimmed !== ''
                          ? Math.min(86400, Math.max(60, Math.round(parsed)))
                          : 300;
                      if (trimmed !== '' && (!Number.isFinite(parsed) || parsed < 60 || parsed > 86400)) {
                        setFeedbackMsg('同标的防轰炸冷却秒数已调整至安全区间 60–86400 秒');
                      }
                      setCooldownText(String(nextSecs));
                      if (nextSecs !== settings.phone_cooldown_secs) {
                        void applySettingsSafely({ phone_cooldown_secs: nextSecs });
                      }
                    }}
                    onKeyDown={(e) => {
                      if (isImeComposing(e) || hasModifierKey(e)) return;
                      if (e.key === 'Enter') {
                        e.currentTarget.blur();
                      }
                    }}
                    className="num"
                    style={{
                      width: 88,
                      height: 30,
                      background: 'var(--color-Input)',
                      color: 'var(--color-PrimaryText)',
                      border: '1px solid var(--color-Line)',
                      borderRadius: 4,
                      padding: '0 8px',
                      textAlign: 'right',
                    }}
                  />
                  <span style={{ color: 'var(--color-TertiaryText)', fontSize: 12 }}>秒</span>
                </div>
              </div>
              <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px' }}>
                最小 60 秒（默认 300 秒）：仅用于防止同一币种重复拨打语音电话，与「数据与异动」页面的“同币种异动提示冷却”相互独立。
              </div>

              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
                <span style={{ color: 'var(--color-SecondaryText)' }}>全市场电话防风暴冷却秒数</span>
                <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                  <input
                    type="text"
                    inputMode="numeric"
                    maxLength={4}
                    aria-label="全市场电话防风暴冷却秒数"
                    disabled={!settingsReady}
                    value={globalPhoneCooldownText}
                    onChange={(e) => setGlobalPhoneCooldownText(e.target.value)}
                    onBlur={() => {
                      const trimmed = globalPhoneCooldownText.trim();
                      const parsed = parseDecimalOrScientificInput(globalPhoneCooldownText);
                      const nextSecs =
                        Number.isFinite(parsed) && trimmed !== ''
                          ? Math.min(3600, Math.max(0, Math.round(parsed)))
                          : 60;
                      if (trimmed !== '' && (!Number.isFinite(parsed) || parsed < 0 || parsed > 3600)) {
                        setFeedbackMsg('全市场电话防风暴冷却秒数已调整至安全区间 0–3600 秒');
                      }
                      setGlobalPhoneCooldownText(String(nextSecs));
                      if (nextSecs !== (settings.global_phone_cooldown_secs ?? 60)) {
                        void applySettingsSafely({ global_phone_cooldown_secs: nextSecs });
                      }
                    }}
                    onKeyDown={(e) => {
                      if (isImeComposing(e) || hasModifierKey(e)) return;
                      if (e.key === 'Enter') {
                        e.currentTarget.blur();
                      }
                    }}
                    className="num"
                    style={{
                      width: 88,
                      height: 30,
                      background: 'var(--color-Input)',
                      color: 'var(--color-PrimaryText)',
                      border: '1px solid var(--color-Line)',
                      borderRadius: 4,
                      padding: '0 8px',
                      textAlign: 'right',
                    }}
                  />
                  <span style={{ color: 'var(--color-TertiaryText)', fontSize: 12 }}>秒</span>
                </div>
              </div>
              <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px' }}>
                默认 60 秒（0 为关闭）：极端行情多币种同时闪崩时限制全市场异动电话频次，避免连环来电轰炸；您主动设定的到价预警与跟单提醒不受此限。
              </div>

              <div style={{ marginTop: 4 }}>
                <div style={{ color: 'var(--color-TertiaryText)', marginBottom: 4, display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                  <span>
                    PushPlus 个人密钥（微信推送 + 语音电话共用 · 当前：{formatSecretStatusLabel(secretStatus?.pushplus_token_masked)}）
                  </span>
                  <HelpTip
                    label="PushPlus 密钥"
                    text="PushPlus Token 是公众号提供的专属发送密钥（就像收信编号）。微信关注「PushPlus 推送加」公众号，进入「发送消息 → 个人Token」复制粘贴即可，微信推送和语音电话共用这一串密钥。"
                  />
                </div>
                <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                  <div className="bn-field" style={{ flex: '1 1 160px', minWidth: 160, height: 34 }}>
                    <input
                      type="password"
                      maxLength={512}
                      aria-label="PushPlus Token"
                      placeholder="输入 PushPlus Token"
                      value={pushplusInput}
                      onChange={(e) => setPushplusInput(e.target.value)}
                    />
                  </div>
                  <button type="button" className="bn-btn-gray" disabled={secretActionPending} onClick={() => void handleSavePushPlus()}>
                    保存 PushPlus 密钥
                  </button>
                  {pushplusConfigured &&
                    renderClearSecretButton('pushplus', {
                      ariaLabel: '清除 PushPlus 密钥',
                      onConfirm: () => {
                        void clearSecrets(['pushplus_token'], '已清除 PushPlus 密钥', () => {
                          const patch: Partial<AppSettings> = {};
                          if (latestSettingsRef.current.wechat_pushplus_enabled) {
                            patch.wechat_pushplus_enabled = false;
                          }
                          if (
                            latestSettingsRef.current.voice_phone_enabled &&
                            latestSettingsRef.current.voice_phone_provider === 'PushPlusVoice'
                          ) {
                            patch.voice_phone_enabled = false;
                          }
                          return Object.keys(patch).length > 0 ? patch : null;
                        });
                      },
                    })}
                </div>
                <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px', marginTop: 4 }}>
                  获取方式：微信关注“PushPlus 推送加”或官网复制个人发送密钥（微信推送与语音电话共用）。
                </div>
              </div>

              <div>
                <div style={{ color: 'var(--color-TertiaryText)', marginBottom: 4, display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                  <span>
                    喵提醒双保险 ID（与 PushPlus 语音电话二选一 · 当前：{formatSecretStatusLabel(secretStatus?.miaotixing_id_masked)}）
                  </span>
                  <HelpTip
                    label="喵提醒码"
                    text="喵提醒码是你新建提醒规则后生成的专属编码（不是手机号）。微信关注「喵提醒」公众号新建提醒并绑定语音电话后，复制提醒码粘贴到下方即可。"
                  />
                </div>
                <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                  <div className="bn-field" style={{ flex: '1 1 160px', minWidth: 160, height: 34 }}>
                    <input
                      type="password"
                      maxLength={512}
                      aria-label="喵提醒双保险 ID"
                      placeholder="输入喵提醒码 ID"
                      value={miaotixingInput}
                      onChange={(e) => setMiaotixingInput(e.target.value)}
                    />
                  </div>
                  <button type="button" className="bn-btn-gray" disabled={secretActionPending} onClick={() => void handleSaveMiaotixing()}>
                    保存喵提醒密钥
                  </button>
                  {miaotixingConfigured &&
                    renderClearSecretButton('miaotixing', {
                      ariaLabel: '清除喵提醒密钥',
                      onConfirm: () => {
                        void clearSecrets(['miaotixing_id'], '已清除喵提醒 ID', () =>
                          latestSettingsRef.current.voice_phone_enabled &&
                          latestSettingsRef.current.voice_phone_provider === 'Miaotixing'
                            ? { voice_phone_enabled: false }
                            : null,
                        );
                      },
                    })}
                </div>
                <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px', marginTop: 4 }}>
                  获取方式：微信“喵提醒”公众号新建提醒后获取提醒码（非手机号，仅作语音直呼凭据）。
                </div>
              </div>

              {miaotixingConfigured && settings.voice_phone_provider !== 'Miaotixing' && (
                <div style={{ fontSize: 11, color: 'var(--color-PrimaryYellow)', lineHeight: '16px', display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
                  <span>已保存喵提醒 ID，当前语音通道仍为 PushPlus 语音电话。</span>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={!settingsReady}
                    onClick={() =>
                      void applySettingsSafely(
                        { voice_phone_provider: 'Miaotixing' },
                        '已将语音电话通道切换为喵提醒语音直呼',
                      )
                    }
                  >
                    切换为喵提醒通道
                  </button>
                </div>
              )}
              {pushplusConfigured && settings.voice_phone_provider === 'Miaotixing' && (
                <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px', display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
                  <span>
                    {miaotixingConfigured
                      ? '当前语音通道为喵提醒直呼（同时已保存 PushPlus 密钥）。'
                      : '当前语音通道为喵提醒直呼，但尚未保存喵提醒 ID；可一键切回 PushPlus 通道。'}
                  </span>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={!settingsReady}
                    onClick={() =>
                      void applySettingsSafely(
                        { voice_phone_provider: 'PushPlusVoice' },
                        '已将语音电话通道切换为 PushPlus 语音电话',
                      )
                    }
                  >
                    切换为 PushPlus 通道
                  </button>
                </div>
              )}

              <div style={{ display: 'flex', gap: 8, marginTop: 4 }}>
                <button
                  type="button"
                  className={voiceReady ? 'bn-btn-yellow' : 'bn-btn-gray'}
                  disabled={!voiceSecretConfigured}
                  title={!voiceSecretConfigured ? '请先在上方保存语音通道密钥' : undefined}
                  style={{ flex: 1 }}
                  onClick={() => void handleTestChannel(activeVoiceKind)}
                >
                  拨打测试电话
                </button>
                <button
                  type="button"
                  className="bn-btn-gray"
                  disabled={!pushplusConfigured}
                  title={!pushplusConfigured ? '请先在上方保存 PushPlus Token' : undefined}
                  onClick={() => void handleTestChannel('WechatPushPlus')}
                >
                  发送微信测试
                </button>
              </div>
              {!voiceReady && (
                <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px', display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
                  <span>
                    {!voiceSecretConfigured
                      ? `前置提示：请先在上方保存 ${settings.voice_phone_provider === 'Miaotixing' ? '喵提醒双保险 ID' : 'PushPlus Token'}，即可拨打测试电话；实盘自动呼叫需开启上方「启用紧急语音电话呼叫」开关。`
                      : '提示：测试拨号已可用；当前「启用紧急语音电话呼叫」开关未开启，实盘异动不会自动拨打电话。'}
                  </span>
                  {voiceSecretConfigured && !settings.voice_phone_enabled && (
                    <button
                      type="button"
                      className="bn-tiny-btn"
                      disabled={!settingsReady}
                      onClick={() => void applySettingsSafely({ voice_phone_enabled: true }, '已开启紧急语音电话呼叫')}
                    >
                      立即开启语音呼叫
                    </button>
                  )}
                </div>
              )}
              {settings.voice_phone_provider === 'Miaotixing' && !pushplusConfigured && (
                <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px' }}>
                  微信测试前置提示：若需使用「发送微信测试」，请先在上方保存 PushPlus 个人密钥。
                </div>
              )}
              {pushplusConfigured && !settings.wechat_pushplus_enabled && (
                <div style={{ fontSize: 11, color: 'var(--color-PrimaryYellow)', lineHeight: '16px', display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
                  <span>PushPlus Token 已保存，但下方「个人微信推送」开关未开启，实盘暂不推送微信消息。</span>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={!settingsReady}
                    onClick={() => void applySettingsSafely({ wechat_pushplus_enabled: true }, '已开启个人微信推送')}
                  >
                    开启微信推送
                  </button>
                </div>
              )}
            </div>

            <div
              style={{
                background: 'var(--color-CardBg)',
                borderRadius: 8,
                padding: 14,
                display: 'flex',
                flexDirection: 'column',
                gap: 10,
              }}
            >
              <div style={{ fontWeight: 700, fontSize: 13 }}>3. 微信 / 飞书 / 安卓免费强提醒推送（可选扩展）</div>
              <label style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10 }}>
                <span>
                  个人微信推送 (PushPlus)
                  <span style={{ display: 'block', fontSize: 11, color: 'var(--color-TertiaryText)' }}>
                    与上方语音电话区共用同一 PushPlus 密钥（{pushplusConfigured ? '已配置' : '请先在上方填写并保存密钥'}）
                  </span>
                </span>
                <input
                  type="checkbox"
                  aria-label="个人微信推送 (PushPlus)"
                  disabled={!settingsReady}
                  checked={settings.wechat_pushplus_enabled}
                  onChange={(e) =>
                    void applySettingsSafely({ wechat_pushplus_enabled: e.target.checked })
                  }
                  style={{ accentColor: '#FCD535', flexShrink: 0 }}
                />
              </label>
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10 }}>
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                  <label htmlFor={feishuToggleId}>
                    飞书机器人富文本卡片（当前：{formatSecretStatusLabel(secretStatus?.feishu_webhook_masked)}）
                  </label>
                  <HelpTip
                    label="飞书群机器人地址"
                    text="Webhook 是飞书群用来接收提醒消息的专属网址。打开飞书群设置 → 群机器人 → 添加自定义机器人，复制生成的 https://open.feishu.cn/... 网址粘贴到下方即可。"
                  />
                </span>
                <input
                  id={feishuToggleId}
                  type="checkbox"
                  disabled={!settingsReady}
                  checked={settings.feishu_enabled}
                  onChange={(e) =>
                    void applySettingsSafely({ feishu_enabled: e.target.checked })
                  }
                  style={{ accentColor: '#FCD535', flexShrink: 0 }}
                />
              </div>

              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                <div className="bn-field" style={{ flex: '1 1 160px', minWidth: 160, height: 34 }}>
                  <input
                    type="password"
                    maxLength={2048}
                    aria-label="飞书 Webhook 地址"
                    placeholder="飞书 Webhook 地址"
                    value={feishuInput}
                    onChange={(e) => setFeishuInput(e.target.value)}
                  />
                </div>
                <button type="button" className="bn-btn-gray" disabled={secretActionPending} onClick={() => void handleSaveFeishu()}>
                  保存飞书配置
                </button>
                {feishuConfigured &&
                  renderClearSecretButton('feishu', {
                    ariaLabel: '清除飞书 Webhook',
                    onConfirm: () => {
                      void clearSecrets(['feishu_webhook'], '已清除飞书 Webhook', () =>
                        latestSettingsRef.current.feishu_enabled ||
                        latestSettingsRef.current.feishu_continuous_alarm_enabled
                          ? {
                              feishu_enabled: false,
                              feishu_continuous_alarm_enabled: false,
                            }
                          : null,
                      );
                    },
                  })}
                <button
                  type="button"
                  className="bn-btn-gray"
                  disabled={!feishuConfigured}
                  title={!feishuConfigured ? '请先保存飞书 Webhook 地址' : undefined}
                  onClick={() => void handleTestChannel('FeishuWebhook')}
                >
                  发送飞书测试
                </button>
                <button
                  type="button"
                  className="bn-btn-gray"
                  disabled={!feishuConfigured || !bridge.testFeishuAlarm}
                  title={!feishuConfigured ? '请先保存飞书 Webhook 地址' : undefined}
                  onClick={() => {
                    if (!bridge.testFeishuAlarm) return;
                    setFeedbackMsg('正在触发飞书持续连响闹钟演示...');
                    void bridge
                      .testFeishuAlarm()
                      .then((st) => {
                        setFeedbackMsg(
                          `已启动飞书持续闹钟演示（每 ${st.interval_secs} 秒发送一次红色 @所有人 卡片，请点击卡片按钮、悬浮窗或顶部横幅手动停止）`,
                        );
                      })
                      .catch((err) => {
                        setFeedbackMsg(
                          `触发飞书闹钟演示失败：${formatUserErrorZh(err, { proxyMode: latestSettingsRef.current.proxy_mode, source: 'notify' })}`,
                        );
                      });
                  }}
                >
                  测试飞书连响闹钟
                </button>
                {feishuAlarmStatus?.active && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    style={{
                      background: 'var(--color-Sell)',
                      borderColor: 'var(--color-Sell)',
                      color: '#FFFFFF',
                      fontWeight: 700,
                    }}
                    onClick={() => {
                      void (async () => {
                        try {
                          if (onStopFeishuAlarm) {
                            await onStopFeishuAlarm();
                          } else if (bridge.stopFeishuAlarm) {
                            await bridge.stopFeishuAlarm();
                          }
                          setFeedbackMsg('已手动停止飞书持续闹钟');
                        } catch (err) {
                          setFeedbackMsg(
                            `停止飞书闹钟失败：${formatUserErrorZh(err, { proxyMode: latestSettingsRef.current.proxy_mode, source: 'notify' })}`,
                          );
                        }
                      })();
                    }}
                  >
                    停止当前闹钟
                  </button>
                )}
              </div>
              <div
                style={{
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 6,
                  padding: '8px 10px',
                  borderRadius: 6,
                  background: 'var(--color-SecondaryBg)',
                  border: '1px solid var(--color-LineSubtle)',
                }}
              >
                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10 }}>
                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                    <label htmlFor={feishuAlarmToggleId} style={{ fontWeight: 600 }}>
                      飞书持续连响闹钟（带单操作 / 持仓异动 @所有人 循环强提醒）
                    </label>
                    <HelpTip
                      label="飞书持续连响闹钟"
                      text="开启后，监控带单员发生任意操作（开仓/加仓/减仓/平仓/反手/调杠杆/充提保证金）或当前持仓任意币种触发短线精灵异动时，将按设定间隔持续发送红色 @所有人 闹钟卡片，直到您从飞书卡片按钮、桌面悬浮窗或主界面顶部横幅手动停止。"
                    />
                  </span>
                  <input
                    id={feishuAlarmToggleId}
                    type="checkbox"
                    disabled={!settingsReady}
                    checked={Boolean(settings.feishu_continuous_alarm_enabled)}
                    onChange={(e) => {
                      const nextEnabled = e.target.checked;
                      void applySettingsSafely({
                        feishu_continuous_alarm_enabled: nextEnabled,
                      });
                    }}
                    style={{ accentColor: '#FCD535', flexShrink: 0 }}
                  />
                </div>
                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
                  <span style={{ color: 'var(--color-SecondaryText)', fontSize: 12 }}>
                    飞书连响间隔秒数（手动停止前循环发送）
                  </span>
                  <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                    <input
                      type="text"
                      inputMode="numeric"
                      maxLength={3}
                      aria-label="飞书连响间隔秒数"
                      disabled={!settingsReady}
                      value={feishuAlarmIntervalText}
                      onChange={(e) => setFeishuAlarmIntervalText(e.target.value)}
                      onBlur={() => {
                        const trimmed = feishuAlarmIntervalText.trim();
                        const parsed = parseDecimalOrScientificInput(feishuAlarmIntervalText);
                        const nextSecs =
                          Number.isFinite(parsed) && trimmed !== ''
                            ? Math.min(300, Math.max(5, Math.round(parsed)))
                            : 15;
                        if (trimmed !== '' && (!Number.isFinite(parsed) || parsed < 5 || parsed > 300)) {
                          setFeedbackMsg('飞书连响间隔已调整至安全区间 5–300 秒');
                        }
                        setFeishuAlarmIntervalText(String(nextSecs));
                        if (nextSecs !== (settings.feishu_alarm_interval_secs ?? 15)) {
                          void applySettingsSafely({ feishu_alarm_interval_secs: nextSecs });
                        }
                      }}
                      className="num"
                      style={{
                        width: 68,
                        height: 28,
                        background: 'var(--color-Input)',
                        border: '1px solid var(--color-InputLine)',
                        borderRadius: 4,
                        color: 'var(--color-PrimaryText)',
                        padding: '0 8px',
                        textAlign: 'right',
                      }}
                    />
                    <span style={{ fontSize: 12, color: 'var(--color-TertiaryText)' }}>秒</span>
                  </div>
                </div>
                {Boolean(settings.feishu_continuous_alarm_enabled) && !settings.feishu_enabled && (
                  <div style={{ fontSize: 11, color: 'var(--color-PrimaryYellow)', display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
                    <span>持续连响已勾选，但上方「飞书机器人富文本卡片」主开关尚未开启。</span>
                    <button
                      type="button"
                      className="bn-tiny-btn"
                      disabled={!settingsReady}
                      onClick={() => void applySettingsSafely({ feishu_enabled: true }, '已开启飞书推送')}
                    >
                      同时开启飞书
                    </button>
                  </div>
                )}
              </div>
              {!feishuConfigured && (
                <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px' }}>
                  前置提示：请先保存飞书群机器人地址后即可发送测试卡片。
                </div>
              )}
              {feishuConfigured && !settings.feishu_enabled && (
                <div style={{ fontSize: 11, color: 'var(--color-PrimaryYellow)', lineHeight: '16px', display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
                  <span>飞书群机器人地址已保存，但上方飞书开关未开启，实盘信号不会自动发送卡片。</span>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={!settingsReady}
                    onClick={() => void applySettingsSafely({ feishu_enabled: true }, '已开启飞书推送')}
                  >
                    开启飞书推送
                  </button>
                </div>
              )}
              <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px' }}>
                获取方式：飞书群设置 → 群机器人 → 添加自定义机器人，复制 https://open.feishu.cn/... 机器人地址。
              </div>

              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10 }}>
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                  <label htmlFor={wxpusherToggleId}>
                    WxPusher 微信通道（应用令牌：{formatSecretStatusLabel(secretStatus?.wxpusher_app_token_masked)} · 个人编号：{formatSecretStatusLabel(secretStatus?.wxpusher_uid_masked)}）
                  </label>
                  <HelpTip
                    label="WxPusher 应用令牌与 UID"
                    text="AppToken 是你在 WxPusher 后台创建应用获得的发送令牌；UID 是你的微信关注公众号后拿到的个人接收编号（类似微信号 ID），两项都保存后即可发微信推送。"
                  />
                </span>
                <input
                  id={wxpusherToggleId}
                  type="checkbox"
                  disabled={!settingsReady}
                  checked={settings.wxpusher_enabled}
                  onChange={(e) =>
                    void applySettingsSafely({ wxpusher_enabled: e.target.checked })
                  }
                  style={{ accentColor: '#FCD535', flexShrink: 0 }}
                />
              </div>
              <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                <div className="bn-wxpusher-inputs">
                  <div className="bn-field" style={{ height: 34 }}>
                    <input
                      type="password"
                      maxLength={512}
                      aria-label="WxPusher AppToken"
                      placeholder="输入 WxPusher 应用令牌"
                      value={wxAppTokenInput}
                      onChange={(e) => setWxAppTokenInput(e.target.value)}
                    />
                  </div>
                  <div className="bn-field" style={{ height: 34 }}>
                    <input
                      maxLength={512}
                      aria-label="WxPusher UID"
                      placeholder="输入 WxPusher 用户 UID"
                      value={wxUidInput}
                      onChange={(e) => setWxUidInput(e.target.value)}
                    />
                  </div>
                </div>
                <div className="bn-wxpusher-actions">
                  <button type="button" className="bn-btn-gray" disabled={secretActionPending} onClick={() => void handleSaveWxPusher()}>
                    保存 WxPusher 配置
                  </button>
                  {wxpusherAnyConfigured &&
                    renderClearSecretButton('wxpusher', {
                      ariaLabel: '清除 WxPusher 配置',
                      onConfirm: () => {
                        void clearSecrets(['wxpusher_app_token', 'wxpusher_uid'], '已清除 WxPusher 配置', () =>
                          latestSettingsRef.current.wxpusher_enabled ? { wxpusher_enabled: false } : null,
                        );
                      },
                    })}
                  <button
                    type="button"
                    className="bn-btn-gray"
                    disabled={!wxpusherConfigured}
                    title={!wxpusherConfigured ? '请先保存 WxPusher AppToken 与 UID' : undefined}
                    onClick={() => void handleTestChannel('WechatWxPusher')}
                  >
                    发送 WxPusher 测试
                  </button>
                </div>
              </div>
              {!wxpusherConfigured && (
                <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px' }}>
                  前置提示：请先保存 WxPusher 应用令牌与个人 UID 后即可发送测试消息。
                </div>
              )}
              {wxpusherConfigured && !settings.wxpusher_enabled && (
                <div style={{ fontSize: 11, color: 'var(--color-PrimaryYellow)', lineHeight: '16px', display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
                  <span>WxPusher 配置已保存，但上方开关未开启，实盘信号暂不推送。</span>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={!settingsReady}
                    onClick={() => void applySettingsSafely({ wxpusher_enabled: true }, '已开启 WxPusher 推送')}
                  >
                    开启 WxPusher 推送
                  </button>
                </div>
              )}
              <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px' }}>
                获取方式：登录 WxPusher 后台创建应用获得应用令牌（AppToken），微信扫码关注对应公众号后复制个人编号（UID）。
              </div>

              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10, marginTop: 4 }}>
                <div>
                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                    <label htmlFor={ntfyToggleId}>
                      安卓 0 元免费强叫醒 · ntfy（替代付费语音电话 · 当前：{formatSecretStatusLabel(secretStatus?.ntfy_topic_url_masked)}）
                    </label>
                    <HelpTip
                      label="ntfy 强提醒频道"
                      text="ntfy 是免费开源的手机强推送工具，不用注册账号或花钱买语音包。安卓安装 ntfy App 后自己起一个别人猜不到的长名字（如 bcm-8f3k9），两边填同一个名字即可按最高紧急度响铃叫醒。"
                    />
                  </span>
                  <span style={{ display: 'block', fontSize: 11, color: 'var(--color-TertiaryText)' }}>
                    紧急点位按最高优先级推送，安卓端可直接触发长响铃与震动
                  </span>
                </div>
                <input
                  id={ntfyToggleId}
                  type="checkbox"
                  aria-label="开启安卓 ntfy 免费强提醒"
                  disabled={!settingsReady}
                  checked={Boolean(settings.ntfy_enabled)}
                  onChange={(e) =>
                    void applySettingsSafely({ ntfy_enabled: e.target.checked })
                  }
                  style={{ accentColor: '#FCD535', flexShrink: 0 }}
                />
              </div>
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                <div className="bn-field" style={{ flex: '1 1 160px', minWidth: 160, height: 34 }}>
                  <input
                    type="password"
                    maxLength={2048}
                    aria-label="ntfy 私密频道名或地址"
                    placeholder="输入私密频道名（如 bcm-my-secret）或 https://ntfy.sh/..."
                    value={ntfyInput}
                    onChange={(e) => setNtfyInput(e.target.value)}
                  />
                </div>
                <button type="button" className="bn-btn-gray" disabled={secretActionPending} onClick={() => void handleSaveNtfy()}>
                  保存 ntfy 配置
                </button>
                {ntfyConfigured &&
                  renderClearSecretButton('ntfy', {
                    ariaLabel: '清除 ntfy 配置',
                    onConfirm: () => {
                      void clearSecrets(['ntfy_topic_url'], '已清除 ntfy 频道配置', () =>
                        latestSettingsRef.current.ntfy_enabled ? { ntfy_enabled: false } : null,
                      );
                    },
                  })}
                <button
                  type="button"
                  className={ntfyConfigured && settings.ntfy_enabled ? 'bn-btn-yellow' : 'bn-btn-gray'}
                  disabled={!ntfyConfigured}
                  title={!ntfyConfigured ? '请先保存 ntfy 私密频道名或地址' : undefined}
                  onClick={() => void handleTestChannel('NtfyPush')}
                >
                  发送安卓强提醒测试
                </button>
              </div>
              {!ntfyConfigured && (
                <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px' }}>
                  前置提示：请先保存 ntfy 私密频道名或地址后即可发送强提醒测试。
                </div>
              )}
              {ntfyConfigured && !settings.ntfy_enabled && (
                <div style={{ fontSize: 11, color: 'var(--color-PrimaryYellow)', lineHeight: '16px', display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
                  <span>ntfy 频道已保存，但上方开关未开启，实盘强提醒暂不触发。</span>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={!settingsReady}
                    onClick={() => void applySettingsSafely({ ntfy_enabled: true }, '已开启 ntfy 推送')}
                  >
                    开启 ntfy 推送
                  </button>
                </div>
              )}
              <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px' }}>
                0 元配对方法：安卓安装开源 ntfy App → 订阅同名私密频道（建议随机长串如 bcm-你的暗号）→ 将频道铃声设为强提醒。
              </div>

              <div style={{ borderTop: '1px solid var(--color-Line)', paddingTop: 10, marginTop: 4, display: 'flex', flexDirection: 'column', gap: 8 }}>
                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                  <span style={{ fontWeight: 700, fontSize: 12 }}>防刷屏聚合与夜间勿扰时段 (DND)</span>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={!settingsReady}
                    onClick={() => {
                      setCooldownText('300');
                      setGlobalPhoneCooldownText('60');
                      setTextCooldownText('30');
                      setFeishuAlarmIntervalText('15');
                      void applySettingsSafely(
                        {
                          phone_cooldown_secs: 300,
                          global_phone_cooldown_secs: 60,
                          text_cooldown_secs: 30,
                          dnd_enabled: false,
                          dnd_start_minute: 23 * 60,
                          dnd_end_minute: 7 * 60,
                          dnd_allow_priority: false,
                          feishu_continuous_alarm_enabled: false,
                          feishu_alarm_interval_secs: 15,
                        },
                        '已恢复默认防骚扰与勿扰参数',
                      );
                    }}
                  >
                    恢复默认防骚扰参数
                  </button>
                </div>

                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
                  <span style={{ color: 'var(--color-SecondaryText)' }}>文本通道高频聚合冷却秒数</span>
                  <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                    <input
                      type="text"
                      inputMode="numeric"
                      maxLength={4}
                      aria-label="文本通道高频聚合冷却秒数"
                      disabled={!settingsReady}
                      value={textCooldownText}
                      onChange={(e) => setTextCooldownText(e.target.value)}
                      onBlur={() => {
                        const trimmed = textCooldownText.trim();
                        const parsed = parseDecimalOrScientificInput(textCooldownText);
                        const nextSecs =
                          Number.isFinite(parsed) && trimmed !== ''
                            ? Math.min(3600, Math.max(0, Math.round(parsed)))
                            : 30;
                        if (trimmed !== '' && (!Number.isFinite(parsed) || parsed < 0 || parsed > 3600)) {
                          setFeedbackMsg('文本通道高频聚合冷却秒数已调整至安全区间 0–3600 秒');
                        }
                        setTextCooldownText(String(nextSecs));
                        if (nextSecs !== (settings.text_cooldown_secs ?? 30)) {
                          void applySettingsSafely({ text_cooldown_secs: nextSecs });
                        }
                      }}
                      onKeyDown={(e) => {
                        if (isImeComposing(e) || hasModifierKey(e)) return;
                        if (e.key === 'Enter') {
                          e.currentTarget.blur();
                        }
                      }}
                      className="num"
                      style={{
                        width: 88,
                        height: 30,
                        background: 'var(--color-Input)',
                        color: 'var(--color-PrimaryText)',
                        border: '1px solid var(--color-Line)',
                        borderRadius: 4,
                        padding: '0 8px',
                        textAlign: 'right',
                      }}
                    />
                    <span style={{ color: 'var(--color-TertiaryText)', fontSize: 12 }}>秒</span>
                  </div>
                </div>
                <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px' }}>
                  默认 30 秒（0 为关闭）：极端行情全市场并发异动时前 2 条立即送达，其余自动合并为摘要推送；跟单与到价预警始终实时直达。
                </div>

                <label style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10 }}>
                  <span>启用夜间勿扰时段（静默市场异动推送与语音）</span>
                  <input
                    type="checkbox"
                    aria-label="启用夜间勿扰时段"
                    disabled={!settingsReady}
                    checked={Boolean(settings.dnd_enabled)}
                    onChange={(e) =>
                      void applySettingsSafely({ dnd_enabled: e.target.checked })
                    }
                    style={{ accentColor: '#FCD535', flexShrink: 0 }}
                  />
                </label>

                {Boolean(settings.dnd_enabled) && (
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 8, paddingLeft: 4 }}>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap', fontSize: 12 }}>
                      <span style={{ color: 'var(--color-SecondaryText)' }}>勿扰区间</span>
                      <input
                        type="time"
                        aria-label="勿扰开始时间"
                        disabled={!settingsReady}
                        value={formatMinuteOfDay(settings.dnd_start_minute, 23 * 60)}
                        onChange={(e) => {
                          const mins = parseMinuteOfDay(e.target.value, 23 * 60);
                          void applySettingsSafely({ dnd_start_minute: mins });
                        }}
                        className="num"
                        style={{
                          height: 28,
                          background: 'var(--color-Input)',
                          color: 'var(--color-PrimaryText)',
                          border: '1px solid var(--color-Line)',
                          borderRadius: 4,
                          padding: '0 6px',
                        }}
                      />
                      <span style={{ color: 'var(--color-TertiaryText)' }}>至</span>
                      <input
                        type="time"
                        aria-label="勿扰结束时间"
                        disabled={!settingsReady}
                        value={formatMinuteOfDay(settings.dnd_end_minute, 7 * 60)}
                        onChange={(e) => {
                          const mins = parseMinuteOfDay(e.target.value, 7 * 60);
                          void applySettingsSafely({ dnd_end_minute: mins });
                        }}
                        className="num"
                        style={{
                          height: 28,
                          background: 'var(--color-Input)',
                          color: 'var(--color-PrimaryText)',
                          border: '1px solid var(--color-Line)',
                          borderRadius: 4,
                          padding: '0 6px',
                        }}
                      />
                    </div>
                    <label style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10, fontSize: 12 }}>
                      <span style={{ color: 'var(--color-SecondaryText)' }}>勿扰期间仍允许关注带单员与到价预警穿透</span>
                      <input
                        type="checkbox"
                        aria-label="勿扰期间允许高优预警穿透"
                        disabled={!settingsReady}
                        checked={Boolean(settings.dnd_allow_priority)}
                        onChange={(e) =>
                          void applySettingsSafely({ dnd_allow_priority: e.target.checked })
                        }
                        style={{ accentColor: '#FCD535', flexShrink: 0 }}
                      />
                    </label>
                  </div>
                )}
              </div>
            </div>

            <div
              style={{
                background: 'var(--color-CardBg)',
                borderRadius: 8,
                padding: 14,
                display: 'flex',
                flexDirection: 'column',
                gap: 8,
              }}
            >
              <div style={{ fontWeight: 700, fontSize: 13 }}>4. 衍生品爆仓数据源增强（可选）</div>
              <div style={{ color: 'var(--color-TertiaryText)', fontSize: 12, display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                <span>
                  可选 CoinGlass 开放接口密钥（爆仓增强 · 当前：{formatSecretStatusLabel(secretStatus?.coinglass_api_key_masked)}）
                </span>
                <HelpTip
                  label="CoinGlass 开放接口密钥"
                  text="CoinGlass 开放接口密钥（Open API Key）仅用于补充全网 1 小时历史爆仓统计图。不填写也完全不影响本机实时爆仓监听、行情异动与提醒功能。"
                />
              </div>
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
                <div className="bn-field" style={{ flex: '1 1 180px', minWidth: 0, height: 32 }}>
                  <input
                    type="password"
                    maxLength={512}
                    aria-label="CoinGlass API Key"
                    placeholder="选填 CoinGlass API Key"
                    value={coinglassKeyInput}
                    onChange={(e) => setCoinglassKeyInput(e.target.value)}
                  />
                </div>
                <button type="button" className="bn-btn-gray" disabled={secretActionPending} onClick={() => void handleSaveCoinGlass()}>
                  保存 CoinGlass 密钥
                </button>
                <button
                  type="button"
                  className="bn-btn-gray"
                  disabled={!coinglassConfigured || testingCoinGlass}
                  title={!coinglassConfigured ? '请先在上方保存 CoinGlass API Key' : undefined}
                  onClick={() => void handleTestCoinGlass()}
                >
                  {testingCoinGlass ? '验证中...' : '测试 CoinGlass 连通'}
                </button>
                {coinglassConfigured &&
                  renderClearSecretButton('coinglass', {
                    ariaLabel: '清除 CoinGlass Key',
                    onConfirm: () => {
                      void clearSecrets(['coinglass_api_key'], '已清除 CoinGlass API Key');
                    },
                  })}
              </div>
              {!coinglassConfigured && (
                <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px' }}>
                  前置提示：请先保存 CoinGlass 开放接口密钥后即可测试连通性。
                </div>
              )}
              <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px' }}>
                获取方式：登录 CoinGlass 开放平台注册并申请开放接口密钥（选填）；不填也能正常监控本地实时爆仓与异动，填写后可补充全网 1 小时历史爆仓统计。
              </div>
            </div>
          </div>
        )}

        {activeTab === 'network' && (
          <div style={{ padding: 18, display: 'flex', flexDirection: 'column', gap: 14 }}>
            <div
              style={{
                background: 'var(--color-CardBg)',
                borderRadius: 8,
                padding: 14,
                display: 'flex',
                flexDirection: 'column',
                gap: 10,
              }}
            >
              <div style={{ fontWeight: 700, fontSize: 13 }}>币安免梯子智能多域名连接策略</div>
              <label style={{ display: 'flex', alignItems: 'flex-start', gap: 8 }}>
                <input
                  type="radio"
                  name="proxy_mode"
                  disabled={!settingsReady}
                  checked={!customProxyDraftSelected && settings.proxy_mode.kind === 'direct_first_auto'}
                  onChange={() => void selectNonCustomProxyMode('direct_first_auto')}
                  style={{ accentColor: '#FCD535', marginTop: 3 }}
                />
                <span>
                  免梯直连优先（未开梯子首选）
                  <span style={{ display: 'block', fontSize: 11, color: 'var(--color-TertiaryText)' }}>
                    自动测速官方多域名，直连受限时自动切换备用域名或借用本机系统代理
                  </span>
                </span>
              </label>
              <label style={{ display: 'flex', alignItems: 'flex-start', gap: 8 }}>
                <input
                  type="radio"
                  name="proxy_mode"
                  aria-label="跟随本机系统代理"
                  disabled={!settingsReady}
                  checked={!customProxyDraftSelected && settings.proxy_mode.kind === 'system_proxy'}
                  onChange={() => void selectNonCustomProxyMode('system_proxy')}
                  style={{ accentColor: '#FCD535', marginTop: 3 }}
                />
                <span>
                  跟随本机系统代理
                  <span style={{ display: 'block', fontSize: 11, color: 'var(--color-TertiaryText)' }}>
                    已开启 Clash / v2rayN 等代理软件时选择此项，全部请求走系统代理；Android 仅读取 Wi-Fi HTTP 代理（VPN 分流未设 Wi-Fi 代理时请改用上方直连模式或下方手动端口），Linux 支持 GNOME / KDE / 环境变量代理
                  </span>
                </span>
              </label>
              <label style={{ display: 'flex', alignItems: 'flex-start', gap: 8 }}>
                <input
                  type="radio"
                  name="proxy_mode"
                  aria-label="固定自定义代理地址"
                  disabled={!settingsReady}
                  checked={showingCustomProxy}
                  onChange={() => setCustomProxyDraftSelected(true)}
                  style={{ accentColor: '#FCD535', marginTop: 3 }}
                />
                <span>
                  固定自定义代理地址
                  <span style={{ display: 'block', fontSize: 11, color: 'var(--color-TertiaryText)' }}>
                    需手动指定本地代理端口时选此项（如 Clash 常用 http://127.0.0.1:7890，v2rayN 常用 http://127.0.0.1:10808 或 socks5://127.0.0.1:10808）
                  </span>
                </span>
              </label>
              {showingCustomProxy && (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                  {secretStatus?.undecryptable_keys?.includes('custom_proxy_url') && (
                    <div
                      role="alert"
                      data-testid="custom-proxy-decrypt-warning"
                      style={{
                        padding: '8px 10px',
                        borderRadius: 6,
                        background: 'rgba(246, 70, 93, 0.12)',
                        border: '1px solid rgba(246, 70, 93, 0.35)',
                        color: 'var(--color-Sell)',
                        fontSize: 11,
                        lineHeight: '16px',
                      }}
                    >
                      自定义代理凭据解密失败或凭据记录缺失，已阻断直连以保护隐私；原加密配置已锁定保护，请重新填写完整代理地址并点击「应用」，或切换至其他网络模式。
                    </div>
                  )}
                  <div style={{ display: 'flex', gap: 8 }}>
                    <div className="bn-field" style={{ flex: 1, height: 34 }}>
                      <input
                        ref={customProxyInputRef}
                        maxLength={512}
                        aria-label="自定义代理地址"
                        disabled={!settingsReady}
                        value={customProxyUrl}
                        onChange={(e) => setCustomProxyUrl(e.target.value)}
                        onKeyDown={(e) => {
                          if (isImeComposing(e) || hasModifierKey(e)) return;
                          if (e.key === 'Enter') {
                            e.preventDefault();
                            void handleApplyCustomProxy();
                          }
                        }}
                        placeholder="如 http://127.0.0.1:7890 或 socks5://127.0.0.1:10808"
                      />
                    </div>
                    <button
                      type="button"
                      disabled={!settingsReady}
                      className={hasUnappliedCustomProxy ? 'bn-btn-yellow' : 'bn-btn-gray'}
                      onClick={() => void handleApplyCustomProxy()}
                    >
                      应用
                    </button>
                  </div>
                  {hasUnappliedCustomProxy && (
                    <div style={{ fontSize: 11, color: 'var(--color-PrimaryYellow)', lineHeight: '16px' }}>
                      待应用草稿：点击「应用」后保存并自动测速；未应用前测速与请求仍沿用当前有效策略（{activeProxyLabel}）
                    </div>
                  )}
                  {customProxySecurityWarning && (
                    <div
                      data-testid="custom-proxy-socks-warning"
                      style={{ fontSize: 11, color: 'var(--color-PrimaryYellow)', lineHeight: '16px' }}
                    >
                      {customProxySecurityWarning}
                    </div>
                  )}
                </div>
              )}
              {savingProxy && (
                <div style={{ fontSize: 11, color: 'var(--color-SecondaryText)' }}>
                  正在后台切换网络模式并重新测试节点连通性，抽屉操作可随时继续...
                </div>
              )}
            </div>

            <div style={{ background: 'var(--color-CardBg)', borderRadius: 8, padding: 14 }}>
              <div
                style={{
                  display: 'flex',
                  justifyContent: 'space-between',
                  alignItems: 'center',
                  flexWrap: 'wrap',
                  gap: 10,
                  marginBottom: 10,
                }}
              >
                <span style={{ fontWeight: 700, minWidth: 0 }}>节点健康度与实时延迟</span>
                <button
                  type="button"
                  className="bn-btn-yellow"
                  disabled={probing}
                  aria-busy={probing}
                  onClick={() => void handleProbe()}
                >
                  {probing ? (
                    <>
                      <ProbeSpinnerSvg />
                      <span>测速中...</span>
                    </>
                  ) : (
                    '立即测速'
                  )}
                </button>
              </div>
              {probing && (
                <div className="bn-net-probe-banner" role="status" aria-live="polite">
                  <ProbeSpinnerSvg />
                  <span>正在检测各节点直连与代理延迟，可随时切换策略或关闭抽屉...</span>
                </div>
              )}
              {!probing && !proxySwitchPending && endpoints.length > 0 && (
                <div
                  className={`bn-net-advice is-${netAnalysis.status}`}
                  role="status"
                  aria-live="polite"
                >
                  <div className="bn-net-advice-head">{netAnalysis.headline}</div>
                  {netAnalysis.guidance && (
                    <div className="bn-net-advice-body">{netAnalysis.guidance}</div>
                  )}
                  {netAnalysis.quickActions.length > 0 && (
                    <div className="bn-net-advice-actions">
                      {netAnalysis.quickActions.map((act) => (
                        <button
                          key={act.kind}
                          type="button"
                          disabled={!settingsReady}
                          className="bn-tiny-btn"
                          onClick={() => handleQuickNetworkAction(act.kind)}
                        >
                          {act.label}
                        </button>
                      ))}
                    </div>
                  )}
                </div>
              )}
              <div className="bn-table-scroll on-card">
                <table className="bn-tbl num bn-net-tbl">
                  <thead>
                    <tr>
                      <th className="bn-net-col-host">节点域名</th>
                      <th className="bn-net-col-status">状态</th>
                      <th
                        className="bn-net-col-latency"
                        style={{ whiteSpace: 'nowrap', textAlign: 'right' }}
                      >
                        延迟
                      </th>
                    </tr>
                  </thead>
                  <tbody>
                    {endpoints.map((ep) => {
                      const roleLabel = getEndpointRoleLabel(ep.base_url);
                      return (
                        <tr key={ep.base_url}>
                          <td className="bn-net-col-host" style={{ whiteSpace: 'nowrap' }}>
                            <div>{ep.base_url}</div>
                            {roleLabel && (
                              <div style={{ fontSize: 10, color: 'var(--color-TertiaryText)', marginTop: 1 }}>
                                {roleLabel}
                              </div>
                            )}
                          </td>
                        <td
                          className="bn-net-col-status"
                          style={{
                            color: proxySwitchPending
                              ? 'var(--color-PrimaryYellow)'
                              : ep.healthy
                                ? 'var(--color-Buy)'
                                : 'var(--color-Sell)',
                          }}
                        >
                          {proxySwitchPending
                            ? '切换重测中...'
                            : ep.healthy
                              ? ep.via_proxy
                                ? '代理连通'
                                : '免梯直连'
                              : ep.last_error
                                ? formatUserErrorZh(ep.last_error, {
                                    proxyMode: settings.proxy_mode,
                                    inNetworkDrawer: true,
                                    viaProxyFallback:
                                      settings.proxy_mode.kind === 'direct_first_auto' &&
                                      Boolean(netAnalysis.bestHealthy?.via_proxy),
                                  })
                                : '不可达'}
                        </td>
                        <td
                          className="bn-net-col-latency"
                          style={{
                            whiteSpace: 'nowrap',
                            textAlign: 'right',
                            fontVariantNumeric: 'tabular-nums',
                          }}
                        >
                          {proxySwitchPending
                            ? '--'
                            : ep.latency_ms !== null
                              ? `${ep.latency_ms} ms`
                              : '--'}
                        </td>
                      </tr>
                      );
                    })}
                    {endpoints.length === 0 && (
                      <tr>
                        <td colSpan={3} style={{ color: 'var(--color-TertiaryText)' }}>
                          {proxySwitchPending
                            ? '切换重测中，正在检测全部主备节点延迟...'
                            : probing
                              ? '正在检测全部主备节点延迟...'
                              : '点击上方“立即测速”测量全部主备节点延迟'}
                        </td>
                      </tr>
                    )}
                  </tbody>
                </table>
              </div>
            </div>
          </div>
        )}

        {activeTab === 'api' && (
          <div style={{ padding: 18, display: 'flex', flexDirection: 'column', gap: 14 }}>
            {undecryptableSummary.readonlyLabels.length > 0 && (
              <div
                role="alert"
                data-testid="readonly-secrets-decrypt-warning"
                style={{
                  padding: '8px 10px',
                  borderRadius: 6,
                  background: 'rgba(246, 70, 93, 0.12)',
                  border: '1px solid rgba(246, 70, 93, 0.35)',
                  color: 'var(--color-Sell)',
                  fontSize: 12,
                  lineHeight: '18px',
                }}
              >
                检测到个人只读 API 密钥解密失败（{undecryptableSummary.readonlyLabels.join('、')}），原密文已保护；请重新填写并点击「保存只读 API 密钥」。
              </div>
            )}
            <div
              style={{
                background: 'var(--color-CardBg)',
                borderRadius: 8,
                padding: 14,
                display: 'flex',
                flexDirection: 'column',
                gap: 10,
              }}
            >
              <div style={{ fontWeight: 700, fontSize: 13, display: 'flex', alignItems: 'center', gap: 6 }}>
                <span>可选个人只读 Binance API 持仓对照（默认关闭）</span>
                <HelpTip
                  label="币安只读 API 密钥"
                  text="API Key 和 Secret 是只看不管的观摩钥匙。创建时只保留「允许读取」，切勿勾选交易或提现权限，程序仅用于读取你的合约持仓并与带单员做比例对照。"
                />
              </div>
              <div
                style={{
                  fontSize: 12,
                  color: 'var(--color-SecondaryText)',
                  lineHeight: '18px',
                  padding: '8px 10px',
                  borderRadius: 6,
                  background: 'var(--color-BasicBg)',
                  border: '1px solid var(--color-Line)',
                }}
              >
                安全声明：仅在用户主动启用时调用只读查询接口（账户余额与持仓风险），程序内无任何下单或划转指令。当前系统加密后端：
                <b style={{ color: 'var(--color-PrimaryYellow)' }}>
                  {' '}
                  {secretStatus?.secret_storage_backend || '本机密钥保护'}
                </b>
                <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', marginTop: 4 }}>
                  权限要求：在币安网页端「API 管理」创建系统生成密钥时，仅保留默认勾选的“允许读取（只读）”即可查询合约持仓与余额；切勿勾选“允许合约”、“允许现货及杠杆交易”和“允许提现”。
                </div>
                <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', marginTop: 4 }}>
                  查询范围说明：仅读取您的主 U 本位合约账户，不包含币安官方跟单子账户持仓（自跟单或手动跟单仓位均在主合约账户内）。
                </div>
              </div>

              <label style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
                <span>启用个人只读 API 仓位对照</span>
                <input
                  type="checkbox"
                  aria-label="启用个人只读 API 仓位对照"
                  disabled={!settingsReady}
                  checked={settings.personal_readonly_api_enabled}
                  onChange={(e) =>
                    void applySettingsSafely({
                      personal_readonly_api_enabled: e.target.checked,
                    })
                  }
                  style={{ accentColor: '#FCD535' }}
                />
              </label>

              <div>
                <div style={{ color: 'var(--color-TertiaryText)', marginBottom: 4 }}>
                  Binance 只读 API Key（当前：{formatSecretStatusLabel(secretStatus?.binance_readonly_api_key_masked)}）
                </div>
                <div className="bn-field" style={{ height: 34 }}>
                  <input
                    type="password"
                    maxLength={512}
                    aria-label="Binance 只读 API Key"
                    placeholder="输入仅含读取权限的 Binance API Key"
                    value={bnReadOnlyKeyInput}
                    onChange={(e) => setBnReadOnlyKeyInput(e.target.value)}
                  />
                </div>
              </div>

              <div>
                <div style={{ color: 'var(--color-TertiaryText)', marginBottom: 4 }}>
                  Binance 只读 API Secret（当前：{formatSecretStatusLabel(secretStatus?.binance_readonly_api_secret_masked)}）
                </div>
                <div className="bn-field" style={{ height: 34 }}>
                  <input
                    type="password"
                    maxLength={512}
                    aria-label="Binance 只读 API Secret"
                    placeholder="输入 Binance API Secret（本机加密存储）"
                    value={bnReadOnlySecretInput}
                    onChange={(e) => setBnReadOnlySecretInput(e.target.value)}
                  />
                </div>
              </div>

              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', marginTop: 4 }}>
                <button
                  type="button"
                  className="bn-btn-yellow"
                  disabled={secretActionPending}
                  style={{ flex: 1, minWidth: 140 }}
                  onClick={() => void handleSavePersonalReadOnlyApi()}
                >
                  保存只读 API 密钥
                </button>
                <button
                  type="button"
                  className="bn-btn-gray"
                  disabled={!readOnlyTestReady || testingPersonalApi}
                  title={
                    !readOnlyKeysConfigured
                      ? '请先在上方保存 Binance 只读 API Key 与 Secret'
                      : !settings.personal_readonly_api_enabled
                        ? '请先开启上方「启用个人只读 API 仓位对照」开关'
                        : undefined
                  }
                  onClick={() => void handleTestPersonalReadOnlyApi()}
                >
                  {testingPersonalApi ? '连接中...' : '测试只读连接'}
                </button>
                {renderClearSecretButton('personal_api', {
                  ariaLabel: '清除个人 API 密钥',
                  initialLabel: '清除个人 API 密钥',
                  confirmLabel: '确认清除个人 API 密钥',
                  disabled: !settingsReady,
                  onConfirm: () => {
                    void handleClearPersonalReadOnlyApi();
                  },
                })}
              </div>
              {!readOnlyTestReady && (
                <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', lineHeight: '16px' }}>
                  {!readOnlyKeysConfigured
                    ? '前置提示：请先在上方保存 Binance 只读 API Key 与 Secret，并开启「启用个人只读 API 仓位对照」开关后即可测试连接。'
                    : '前置提示：密钥已保存，请开启上方「启用个人只读 API 仓位对照」开关后即可测试只读连接。'}
                </div>
              )}
            </div>
          </div>
        )}

        {activeTab === 'update' && (
          <div style={{ padding: 18, display: 'flex', flexDirection: 'column', gap: 16 }}>
            <div
              className="num"
              style={{
                background: 'var(--color-CardBg)',
                border: '1px solid var(--color-Line)',
                borderRadius: 10,
                padding: 16,
                display: 'flex',
                flexDirection: 'column',
                gap: 12,
              }}
            >
              <div
                inert={confirmingInstallActive || undefined}
                aria-hidden={confirmingInstallActive || undefined}
                style={{ display: 'flex', flexDirection: 'column', gap: 12 }}
              >
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                <div style={{ fontWeight: 700, fontSize: 14, minWidth: 0 }}>应用内安全签名在线更新</div>
                <span
                  style={{
                    background: 'rgba(14, 203, 129, 0.14)',
                    color: 'var(--color-Buy)',
                    padding: '2px 8px',
                    borderRadius: 4,
                    fontSize: 11,
                    fontWeight: 600,
                    whiteSpace: 'nowrap',
                  }}
                >
                  当前版本 {displayVersion ? `v${displayVersion}` : '未获取'}
                </span>
              </div>

              <div
                style={{
                  background: 'var(--color-Input)',
                  border: '1px solid var(--color-LineSubtle)',
                  borderRadius: 8,
                  padding: '10px 12px',
                  fontSize: 12,
                  lineHeight: 1.6,
                  color: 'var(--color-SecondaryText)',
                }}
              >
                <div style={{ color: 'var(--color-Buy)', fontWeight: 600, marginBottom: 2 }}>
                  升级仅替换程序本体，本地配置与数据库完整保留
                </div>
                所有语音电话/飞书密钥（本机系统加密存储）、VIP 跟单列表、异动阈值与点位闹钟均独立存于本机应用数据目录，在线升级或覆盖安装都不会丢失。
              </div>

              {updateInfo?.update_available && updateInfo.latest_version ? (
                <div
                  style={{
                    background: 'var(--color-Input)',
                    border: '1px solid var(--color-PrimaryYellow)',
                    borderRadius: 8,
                    padding: 12,
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 6,
                  }}
                >
                  <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                    <div style={{ fontWeight: 700, color: 'var(--color-PrimaryYellow)', fontSize: 13, minWidth: 0 }}>
                      发现新版本 v{updateInfo.latest_version}
                    </div>
                    {isLatestVersionIgnored ? (
                      <button
                        type="button"
                        className="bn-tiny-btn"
                        onClick={() => onClearIgnoredUpdateVersion?.()}
                      >
                        恢复顶栏提醒
                      </button>
                    ) : (
                      <button
                        type="button"
                        className="bn-tiny-btn"
                        onClick={() => {
                          if (updateInfo.latest_version) {
                            onIgnoreUpdateVersion?.(updateInfo.latest_version);
                          }
                        }}
                      >
                        忽略此版本
                      </button>
                    )}
                  </div>
                  {isLatestVersionIgnored && (
                    <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)' }}>
                      已忽略 v{updateInfo.latest_version} 的顶栏黄色提醒，仍可在此页面随时手动更新。
                    </div>
                  )}
                  {updateInfo.release_notes && (
                    <div
                      data-testid="update-release-notes"
                      style={{
                        color: 'var(--color-SecondaryText)',
                        fontSize: 12,
                        whiteSpace: 'pre-wrap',
                        lineHeight: 1.55,
                        maxHeight: 200,
                        overflowY: 'auto',
                        padding: '8px 10px',
                        borderRadius: 6,
                        background: 'var(--color-BasicBg)',
                        border: '1px solid var(--color-Line)',
                      }}
                    >
                      {updateInfo.release_notes}
                    </div>
                  )}
                  {!updateInfo.supported && (
                    <div style={{ fontSize: 11, color: 'var(--color-SecondaryText)', lineHeight: 1.5 }}>
                      当前运行环境（便携版 / Linux / 移动端 / 沙盒）不支持端内自动安装，请前往 GitHub Releases 下载对应安装包直接覆盖升级，本地配置与数据库完整保留。
                    </div>
                  )}
                </div>
              ) : (
                <div style={{ color: 'var(--color-TertiaryText)', fontSize: 12, lineHeight: 1.5 }}>
                  {updateInfo && !updateInfo.supported
                    ? '当前已是最新版本（当前运行环境暂不支持端内自动安装，后续新版可点击下方按钮前往 GitHub Releases 下载覆盖升级，本地配置完整保留）。'
                    : checkingUpdate || backgroundCheckingUpdate
                      ? '正在获取 GitHub Releases 最新安全版本信息...'
                      : !updateInfo
                        ? updateError
                          ? '自动检查在线更新失败，请查看下方错误原因或点击“检查更新”重试。'
                          : '尚未完成在线更新检查（可能处于试用预览模式或网络受限），请点击下方“检查更新”手动核验（会复用你配置的自定义代理）。'
                        : '当前已是最新版本（支持开机自动检查与下方“检查更新”手动触发，会复用你配置的自定义代理）。'}
                </div>
              )}

              {installingUpdate && (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                  <div style={{ display: 'flex', justifyContent: 'space-between', flexWrap: 'wrap', gap: 6, fontSize: 12 }}>
                    <span style={{ color: 'var(--color-SecondaryText)' }}>正在下载并校验更新包签名...</span>
                    <span className="num" style={{ color: 'var(--color-PrimaryYellow)', fontWeight: 600 }}>
                      {updateProgress?.total_bytes && clampedUpdatePercent !== null
                        ? `${clampedUpdatePercent}% · ${formatBytesMb(updateProgress.downloaded_bytes)} / ${formatBytesMb(updateProgress.total_bytes)}`
                        : updateProgress && updateProgress.downloaded_bytes > 0
                          ? `已下载 ${formatBytesMb(updateProgress.downloaded_bytes)}`
                          : '准备下载中...'}
                    </span>
                  </div>
                  <div
                    role="progressbar"
                    aria-label="在线更新下载进度"
                    aria-valuemin={0}
                    aria-valuemax={100}
                    {...(updateProgress?.total_bytes && clampedUpdatePercent !== null
                      ? { 'aria-valuenow': clampedUpdatePercent }
                      : {})}
                    style={{
                      height: 8,
                      borderRadius: 4,
                      background: 'var(--color-Input)',
                      overflow: 'hidden',
                    }}
                  >
                    {updateProgress?.total_bytes && clampedUpdatePercent !== null ? (
                      <div
                        style={{
                          width: `${clampedUpdatePercent}%`,
                          height: '100%',
                          background: 'var(--color-BtnBg)',
                          transition: prefersReducedMotion() ? 'none' : 'width 150ms linear',
                        }}
                      />
                    ) : (
                      <div className="bn-progress-indeterminate" />
                    )}
                  </div>
                </div>
              )}

              {updateNotice && !updateError && (
                <div
                  role="status"
                  style={{
                    background: 'var(--color-Input)',
                    border: '1px solid var(--color-Line)',
                    borderRadius: 8,
                    padding: '8px 12px',
                    color: 'var(--color-SecondaryText)',
                    fontSize: 12,
                    lineHeight: 1.5,
                  }}
                >
                  {updateNotice}
                </div>
              )}

              {updateError && (
                <div
                  role="alert"
                  style={{
                    background: 'rgba(246, 70, 93, 0.12)',
                    border: '1px solid var(--color-Sell)',
                    borderRadius: 8,
                    padding: '8px 12px',
                    color: 'var(--color-Sell)',
                    fontSize: 12,
                    lineHeight: 1.5,
                  }}
                >
                  <div>{updateError}</div>
                  <div style={{ color: 'var(--color-TertiaryText)', marginTop: 4 }}>
                    兜底方案：若网络无法直连 GitHub，可在“免梯网络”配置自定义代理后重试，或直接前往 GitHub Releases 页面下载安装包覆盖安装。
                  </div>
                </div>
              )}
              </div>

              {confirmingInstallActive && updateInfo?.latest_version && (
                <div
                  ref={confirmInstallDialogRef}
                  role="alertdialog"
                  aria-modal="true"
                  aria-label="确认安装更新"
                  tabIndex={-1}
                  style={{
                    background: 'var(--color-Input)',
                    border: '1px solid var(--color-PrimaryYellow)',
                    borderRadius: 8,
                    padding: '10px 12px',
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 8,
                  }}
                >
                  <div style={{ fontSize: 12, color: 'var(--color-PrimaryText)', lineHeight: 1.5 }}>
                    确认下载并安装 v{updateInfo.latest_version}？下载完成后将启动安装程序或自动重启客户端，未保存的页面编辑状态将被重置。
                  </div>
                  <div style={{ display: 'flex', gap: 8, justifyContent: 'flex-end' }}>
                    <button
                      ref={confirmInstallCancelBtnRef}
                      type="button"
                      className="bn-btn-gray"
                      onClick={() => {
                        restoreInstallTriggerFocusRef.current = true;
                        setConfirmingInstall(false);
                      }}
                    >
                      取消
                    </button>
                    <button
                      type="button"
                      className="bn-btn-yellow"
                      disabled={installingUpdate}
                      onClick={() => {
                        if (installingUpdate || confirmInstallClickLockRef.current) return;
                        confirmInstallClickLockRef.current = true;
                        restoreInstallTriggerFocusRef.current = false;
                        setConfirmingInstall(false);
                        drawerRef.current?.focus({ preventScroll: true });
                        void onInstallUpdate?.();
                      }}
                    >
                      确认下载并安装
                    </button>
                  </div>
                </div>
              )}

              <div
                inert={confirmingInstallActive || undefined}
                aria-hidden={confirmingInstallActive || undefined}
                style={{ display: 'flex', flexDirection: 'column', gap: 12 }}
              >
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', marginTop: 2 }}>
                <button
                  type="button"
                  className="bn-btn-gray"
                  disabled={checkingUpdate || installingUpdate}
                  onClick={() => void onCheckUpdate?.()}
                >
                  {checkingUpdate ? '检查中...' : '检查更新'}
                </button>
                {updateInfo?.supported && updateInfo?.update_available && !confirmingInstall && (
                  <button
                    ref={installUpdateBtnRef}
                    type="button"
                    className="bn-btn-yellow"
                    style={{ flex: 1, minWidth: 160 }}
                    disabled={checkingUpdate || installingUpdate}
                    onClick={() => {
                      confirmInstallClickLockRef.current = false;
                      setConfirmingInstall(true);
                    }}
                  >
                    {installingUpdate ? '正在下载并安装...' : '立即在线更新并重启'}
                  </button>
                )}
                {safeReleaseUrl && (updateInfo?.update_available || !updateInfo?.supported || updateError) && (
                  <button
                    type="button"
                    className={
                      updateInfo?.update_available && !updateInfo?.supported
                        ? 'bn-btn-yellow'
                        : 'bn-btn-gray'
                    }
                    style={
                      updateInfo?.update_available && !updateInfo?.supported
                        ? { flex: 1, minWidth: 160 }
                        : undefined
                    }
                    onClick={() => {
                      const openSeq = ++openReleaseSeqRef.current;
                      setOpenReleaseError(null);
                      void bridge.openExternalUrl(safeReleaseUrl).catch((err) => {
                        console.warn('[bcm] openExternalUrl failed:', err);
                        if (openSeq === openReleaseSeqRef.current) {
                          setOpenReleaseError(
                            `无法调用系统浏览器打开下载页：${formatUserErrorZh(err, { proxyMode: settings.proxy_mode })}`,
                          );
                        }
                      });
                    }}
                  >
                    前往 GitHub Releases 下载
                  </button>
                )}
              </div>
              {openReleaseError && (
                <div
                  role="alert"
                  style={{
                    background: 'rgba(246, 70, 93, 0.12)',
                    border: '1px solid var(--color-Sell)',
                    borderRadius: 8,
                    padding: '8px 12px',
                    color: 'var(--color-Sell)',
                    fontSize: 12,
                    lineHeight: 1.5,
                  }}
                >
                  {openReleaseError}
                </div>
              )}
              </div>
            </div>

            {bridge.exportConfigBackup && bridge.previewConfigBackup && bridge.importConfigBackup && (
              <div
                className="num"
                style={{
                  background: 'var(--color-CardBg)',
                  border: '1px solid var(--color-Line)',
                  borderRadius: 10,
                  padding: 16,
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 12,
                }}
              >
                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                  <div style={{ fontWeight: 700, fontSize: 14 }}>跨机配置加密备份与恢复（.bcmbackup）</div>
                  <span style={{ fontSize: 11, color: 'var(--color-TertiaryText)' }}>
                    PBKDF2 + ChaCha20-Poly1305
                  </span>
                </div>
                <div style={{ fontSize: 12, color: 'var(--color-SecondaryText)', lineHeight: 1.55 }}>
                  将通知/网络配置、关注列表、闹钟规则、广场收藏、AI 策略与加密密钥打包为可迁移备份文件，支持新设备一键还原。
                </div>

                <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(145px, 1fr))', gap: 6, fontSize: 12 }}>
                  {[
                    { label: '基础与网络设置', checked: backupIncludeSettings, set: setBackupIncludeSettings },
                    { label: '异动阈值规则', checked: backupIncludeAnomaly, set: setBackupIncludeAnomaly },
                    { label: '跟单与价格闹钟', checked: backupIncludeTraders, set: setBackupIncludeTraders },
                    { label: '广场关注与收藏', checked: backupIncludeSquare, set: setBackupIncludeSquare },
                    { label: '策略与金狗参数', checked: backupIncludeStrategy, set: setBackupIncludeStrategy },
                    { label: 'API 与通道密钥', checked: backupIncludeSecrets, set: setBackupIncludeSecrets },
                    { label: '学院与算仓偏好', checked: backupIncludeLocalPrefs, set: setBackupIncludeLocalPrefs },
                  ].map((item) => (
                    <label key={item.label} style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                      <input
                        type="checkbox"
                        checked={item.checked}
                        disabled={backupBusy}
                        onChange={(e) => item.set(e.target.checked)}
                        style={{ accentColor: '#FCD535' }}
                      />
                      <span>{item.label}</span>
                    </label>
                  ))}
                </div>

                <div>
                  <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', marginBottom: 4 }}>
                    备份加密口令{backupIncludeSecrets ? '（导出含密钥时必填）' : '（可选，留空则不加密）'}
                  </div>
                  <div className="bn-field" style={{ height: 34 }}>
                    <input
                      type="password"
                      maxLength={256}
                      aria-label="备份加密口令"
                      placeholder={backupIncludeSecrets ? '输入至少 6 位口令以加密全部配置与密钥' : '可选：输入口令以加密备份文件'}
                      value={backupExportPassphrase}
                      disabled={backupBusy}
                      onChange={(e) => setBackupExportPassphrase(e.target.value)}
                    />
                  </div>
                </div>

                <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                  <button
                    type="button"
                    className="bn-btn-yellow"
                    disabled={backupBusy || !settingsReady}
                    onClick={async () => {
                      if (!bridge.exportConfigBackup) return;
                      if (backupIncludeSecrets && !backupExportPassphrase.trim()) {
                        setBackupStatusMsg({ ok: false, text: '导出包含 API 或通道密钥时，必须填写备份加密口令。' });
                        return;
                      }
                      const seq = ++backupActionSeqRef.current;
                      setBackupBusy(true);
                      setBackupStatusMsg(null);
                      setExportedBackupFallback(null);
                      try {
                        const res = await bridge.exportConfigBackup({
                          include_settings: backupIncludeSettings,
                          include_anomaly: backupIncludeAnomaly,
                          include_traders: backupIncludeTraders,
                          include_square: backupIncludeSquare,
                          include_strategy: backupIncludeStrategy,
                          include_secrets: backupIncludeSecrets,
                          include_local_prefs: backupIncludeLocalPrefs,
                          passphrase: backupExportPassphrase.trim() || null,
                          local_prefs: backupIncludeLocalPrefs
                            ? readBackupLocalPrefs()
                            : { academy_completed_json: null, futures_copy_sizer_json: null },
                        });
                        if (!openRef.current || seq !== backupActionSeqRef.current) return;
                        const downloaded = triggerTextDownload(res.filename, res.content, 'application/json');
                        setBackupExportPassphrase('');
                        setExportedBackupFallback({ filename: res.filename, content: res.content });
                        setBackupStatusMsg({
                          ok: true,
                          text: downloaded
                            ? `已生成${res.encrypted ? '口令加密' : '未加密'}备份 ${res.filename}（含 ${res.summary.watched_traders_count} 名跟单员、${res.summary.secrets_count} 项密钥）。`
                            : `已生成${res.encrypted ? '口令加密' : '未加密'}备份 ${res.filename}（当前 WebView 不支持自动下载，请点击下方「复制备份内容」保存）。`,
                        });
                      } catch (err) {
                        if (!openRef.current || seq !== backupActionSeqRef.current) return;
                        setBackupStatusMsg({
                          ok: false,
                          text: formatUserErrorZh(err, { proxyMode: settings.proxy_mode }),
                        });
                      } finally {
                        if (seq === backupActionSeqRef.current) {
                          setBackupBusy(false);
                        }
                      }
                    }}
                  >
                    {backupBusy ? '处理中...' : '导出配置备份 (.bcmbackup)'}
                  </button>
                  {exportedBackupFallback && (
                    <button
                      type="button"
                      className="bn-btn-gray"
                      onClick={async () => {
                        const copied = await copyTextToClipboard(exportedBackupFallback.content);
                        setBackupStatusMsg(
                          copied
                            ? {
                                ok: true,
                                text: `已将备份内容（${exportedBackupFallback.filename}）复制到剪贴板，请妥善保存为 .bcmbackup 文件。`,
                              }
                            : {
                                ok: false,
                                text: '剪贴板写入受限，请直接重新点击导出或更换浏览器环境保存。',
                              },
                        );
                      }}
                    >
                      复制备份内容
                    </button>
                  )}
                </div>

                <div style={{ borderTop: '1px solid var(--color-Line)', paddingTop: 10, display: 'flex', flexDirection: 'column', gap: 8 }}>
                  <div style={{ fontSize: 12, fontWeight: 600 }}>从 .bcmbackup 文件恢复</div>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                    <input
                      ref={backupFileInputRef}
                      type="file"
                      accept=".bcmbackup,.json"
                      aria-label="选择备份文件"
                      disabled={backupBusy}
                      onChange={async (e) => {
                        const file = e.target.files?.[0];
                        if (!file) return;
                        const seq = ++backupActionSeqRef.current;
                        try {
                          const text =
                            typeof file.text === 'function'
                              ? await file.text()
                              : await new Promise<string>((resolve, reject) => {
                                  const reader = new FileReader();
                                  reader.onload = () => resolve(String(reader.result ?? ''));
                                  reader.onerror = () => reject(reader.error ?? new Error('文件读取失败'));
                                  reader.readAsText(file);
                                });
                          if (!openRef.current || seq !== backupActionSeqRef.current) return;
                          setBackupImportFilename(file.name);
                          setBackupImportContent(text);
                          setBackupPreview(null);
                          setBackupStatusMsg(null);
                        } catch (err) {
                          if (!openRef.current || seq !== backupActionSeqRef.current) return;
                          setBackupStatusMsg({
                            ok: false,
                            text: `读取备份文件失败：${formatUserErrorZh(err)}`,
                          });
                        }
                      }}
                      style={{ fontSize: 12, maxWidth: '100%' }}
                    />
                    {backupImportFilename && (
                      <span style={{ fontSize: 11, color: 'var(--color-SecondaryText)' }}>
                        已选：{backupImportFilename}
                      </span>
                    )}
                  </div>
                  <div className="bn-field" style={{ height: 34 }}>
                    <input
                      type="password"
                      maxLength={256}
                      aria-label="导入解密口令"
                      placeholder="若备份已加密，请输入导出时设置的口令"
                      value={backupImportPassphrase}
                      disabled={backupBusy}
                      onChange={(e) => setBackupImportPassphrase(e.target.value)}
                    />
                  </div>
                  <div style={{ display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap', fontSize: 12 }}>
                    <label style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
                      <input
                        type="radio"
                        name="bcm-backup-import-mode"
                        checked={backupImportMode === 'merge'}
                        disabled={backupBusy}
                        onChange={() => setBackupImportMode('merge')}
                        style={{ accentColor: '#FCD535' }}
                      />
                      <span>合并追加（保留本地已有项）</span>
                    </label>
                    <label style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
                      <input
                        type="radio"
                        name="bcm-backup-import-mode"
                        checked={backupImportMode === 'replace'}
                        disabled={backupBusy}
                        onChange={() => setBackupImportMode('replace')}
                        style={{ accentColor: '#FCD535' }}
                      />
                      <span>覆盖替换（以备份为准）</span>
                    </label>
                  </div>
                  <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                    <button
                      type="button"
                      className="bn-btn-gray"
                      disabled={backupBusy || !backupImportContent.trim()}
                      onClick={async () => {
                        if (!bridge.previewConfigBackup) return;
                        const seq = ++backupActionSeqRef.current;
                        setBackupBusy(true);
                        setBackupStatusMsg(null);
                        try {
                          const preview = await bridge.previewConfigBackup(
                            backupImportContent,
                            backupImportPassphrase.trim() || null,
                          );
                          if (!openRef.current || seq !== backupActionSeqRef.current) return;
                          setBackupPreview(preview);
                        } catch (err) {
                          if (!openRef.current || seq !== backupActionSeqRef.current) return;
                          setBackupPreview(null);
                          setBackupStatusMsg({
                            ok: false,
                            text: formatUserErrorZh(err, { proxyMode: settings.proxy_mode }),
                          });
                        } finally {
                          if (seq === backupActionSeqRef.current) {
                            setBackupBusy(false);
                          }
                        }
                      }}
                    >
                      预览备份内容
                    </button>
                    <button
                      type="button"
                      className="bn-btn-yellow"
                      disabled={backupBusy || !backupImportContent.trim() || !settingsReady}
                      onClick={async () => {
                        if (!bridge.importConfigBackup) return;
                        const seq = ++backupActionSeqRef.current;
                        setBackupBusy(true);
                        setBackupStatusMsg(null);
                        try {
                          const imported = await bridge.importConfigBackup(
                            backupImportContent,
                            backupImportPassphrase.trim() || null,
                            backupImportMode,
                          );
                          if (!openRef.current || seq !== backupActionSeqRef.current) return;
                          applyRestoredLocalPrefs(imported.local_prefs, imported.mode);
                          setBackupImportPassphrase('');
                          setBackupPreview(null);
                          setBackupImportContent('');
                          setBackupImportFilename(null);
                          if (backupFileInputRef.current) {
                            backupFileInputRef.current.value = '';
                          }
                          const proxyNotice = imported.proxy_reset_to_direct
                            ? ' 原自定义代理含加密凭据但备份未含密钥，代理已安全重置为「自动直连」。'
                            : '';
                          setBackupStatusMsg({
                            ok: true,
                            text: `备份导入成功（模式：${imported.mode === 'replace' ? '覆盖替换' : '合并追加'}，已重新加密导入 ${imported.imported_secrets_count} 项密钥）。${proxyNotice}`,
                          });
                          onBackupRestored?.();
                        } catch (err) {
                          if (!openRef.current || seq !== backupActionSeqRef.current) return;
                          setBackupStatusMsg({
                            ok: false,
                            text: formatUserErrorZh(err, { proxyMode: settings.proxy_mode }),
                          });
                        } finally {
                          if (seq === backupActionSeqRef.current) {
                            setBackupBusy(false);
                          }
                        }
                      }}
                    >
                      确认导入恢复
                    </button>
                  </div>

                  {backupPreview && (
                    <div
                      data-testid="backup-preview-summary"
                      style={{
                        background: 'var(--color-BasicBg)',
                        border: '1px solid var(--color-Line)',
                        borderRadius: 6,
                        padding: '8px 10px',
                        fontSize: 12,
                        color: 'var(--color-SecondaryText)',
                        lineHeight: 1.55,
                      }}
                    >
                      <div>
                        备份版本：v{backupPreview.app_version}（格式 v{backupPreview.format_version}）·{' '}
                        {backupPreview.encrypted
                          ? backupPreview.locked
                            ? '已加密（输入口令后可解锁密钥明细）'
                            : '已口令验证通过'
                          : '未加密'}
                      </div>
                      <div>
                        包含条目：跟单员 {backupPreview.summary.watched_traders_count} 名 · 价格闹钟{' '}
                        {backupPreview.summary.price_alert_rules_count} 条 · 广场收藏{' '}
                        {backupPreview.summary.square_bookmarks_count} 条 · 密钥{' '}
                        {backupPreview.summary.secrets_count} 项
                      </div>
                    </div>
                  )}

                  {backupStatusMsg && (
                    <div
                      role={backupStatusMsg.ok ? 'status' : 'alert'}
                      style={{
                        padding: '8px 10px',
                        borderRadius: 6,
                        fontSize: 12,
                        lineHeight: 1.5,
                        background: backupStatusMsg.ok
                          ? 'rgba(14, 203, 129, 0.12)'
                          : 'rgba(246, 70, 93, 0.12)',
                        border: `1px solid ${backupStatusMsg.ok ? 'var(--color-Buy)' : 'var(--color-Sell)'}`,
                        color: backupStatusMsg.ok ? 'var(--color-Buy)' : 'var(--color-Sell)',
                      }}
                    >
                      {backupStatusMsg.text}
                    </div>
                  )}
                </div>
              </div>
            )}

            {bridge.exportDiagnosticReport && (
              <div
                className="num"
                style={{
                  background: 'var(--color-CardBg)',
                  border: '1px solid var(--color-Line)',
                  borderRadius: 10,
                  padding: 16,
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 10,
                }}
              >
                <div style={{ fontWeight: 700, fontSize: 14 }}>运行日志与脱敏诊断报告</div>
                <div style={{ fontSize: 12, color: 'var(--color-SecondaryText)', lineHeight: 1.55 }}>
                  自动汇总版本、代理策略（已脱敏凭据）、WS 健康、SQLite 自检及近期脱敏错误日志，提交 GitHub Issue 时可直接附带。
                </div>
                <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                  <button
                    type="button"
                    className="bn-btn-gray"
                    disabled={diagnosticBusy}
                    onClick={async () => {
                      if (!bridge.exportDiagnosticReport) return;
                      const seq = ++diagnosticSeqRef.current;
                      setDiagnosticBusy(true);
                      setDiagnosticStatusMsg(null);
                      try {
                        const report = await bridge.exportDiagnosticReport();
                        if (!openRef.current || seq !== diagnosticSeqRef.current) return;
                        setDiagnosticReport(report);
                        setDiagnosticStatusMsg({
                          ok: true,
                          text: `已生成脱敏诊断报告（含 ${report.recent_logs_count} 条近期日志，已自动剔除本地路径与密钥）。`,
                        });
                      } catch (err) {
                        if (!openRef.current || seq !== diagnosticSeqRef.current) return;
                        setDiagnosticStatusMsg({
                          ok: false,
                          text: formatUserErrorZh(err, { proxyMode: settings.proxy_mode }),
                        });
                      } finally {
                        if (seq === diagnosticSeqRef.current) {
                          setDiagnosticBusy(false);
                        }
                      }
                    }}
                  >
                    {diagnosticBusy ? '收集中...' : '生成脱敏诊断报告'}
                  </button>
                  {diagnosticReport && (
                    <>
                      <button
                        type="button"
                        className="bn-btn-gray"
                        onClick={async () => {
                          const copied = await copyTextToClipboard(diagnosticReport.markdown_text);
                          setDiagnosticStatusMsg(
                            copied
                              ? { ok: true, text: '脱敏诊断报告已复制到剪贴板。' }
                              : { ok: false, text: '无法访问剪贴板，请点击「下载诊断报告」保存或手动选中下方报告文本复制。' },
                          );
                        }}
                      >
                        复制诊断报告
                      </button>
                      <button
                        type="button"
                        className="bn-btn-yellow"
                        onClick={() => {
                          const downloaded = triggerTextDownload(
                            diagnosticReport.filename,
                            diagnosticReport.markdown_text,
                            'text/markdown;charset=utf-8',
                          );
                          setDiagnosticStatusMsg(
                            downloaded
                              ? { ok: true, text: `已下载诊断文件 ${diagnosticReport.filename}。` }
                              : { ok: false, text: '当前运行环境不支持直接下载文件，请点击「复制诊断报告」获取完整文本。' },
                          );
                        }}
                      >
                        下载诊断报告 (.md)
                      </button>
                    </>
                  )}
                </div>

                {diagnosticReport && (
                  <pre
                    data-testid="diagnostic-report-preview"
                    style={{
                      margin: 0,
                      padding: '8px 10px',
                      borderRadius: 6,
                      background: 'var(--color-BasicBg)',
                      border: '1px solid var(--color-Line)',
                      color: 'var(--color-SecondaryText)',
                      fontSize: 11,
                      lineHeight: 1.45,
                      maxHeight: 180,
                      overflowY: 'auto',
                      whiteSpace: 'pre-wrap',
                      wordBreak: 'break-word',
                    }}
                  >
                    {diagnosticReport.markdown_text}
                  </pre>
                )}

                {diagnosticStatusMsg && (
                  <div
                    role={diagnosticStatusMsg.ok ? 'status' : 'alert'}
                    style={{
                      padding: '8px 10px',
                      borderRadius: 6,
                      fontSize: 12,
                      lineHeight: 1.5,
                      background: diagnosticStatusMsg.ok
                        ? 'rgba(14, 203, 129, 0.12)'
                        : 'rgba(246, 70, 93, 0.12)',
                      border: `1px solid ${diagnosticStatusMsg.ok ? 'var(--color-Buy)' : 'var(--color-Sell)'}`,
                      color: diagnosticStatusMsg.ok ? 'var(--color-Buy)' : 'var(--color-Sell)',
                    }}
                  >
                    {diagnosticStatusMsg.text}
                  </div>
                )}
              </div>
            )}
          </div>
        )}
        </div>
      </aside>
    </div>
  );
});
