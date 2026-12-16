import { useEffect, useState } from 'react';
import { defaultBridge } from '../../bridge/client';
import type { AlertEvent, BcmBridge, FeishuAlarmStateSnapshot } from '../../bridge/types';
import '../../design-system/base-tokens.css';
import { SignalToast } from './SignalToast';

const MAX_OVERLAY_QUEUE = 20;

function enqueueOverlayAlert(prev: AlertEvent[], incoming: AlertEvent): AlertEvent[] {
  const existingIdx = prev.findIndex((item) => item.id === incoming.id);
  if (existingIdx >= 0) {
    const next = [...prev];
    next[existingIdx] = incoming;
    return next;
  }
  const next = [...prev, incoming];
  return next.length > MAX_OVERLAY_QUEUE ? next.slice(next.length - MAX_OVERLAY_QUEUE) : next;
}

function normalizeOverlayQueue(alerts: AlertEvent[]): AlertEvent[] {
  const deduped: AlertEvent[] = [];
  for (const incoming of alerts) {
    const idx = deduped.findIndex((item) => item.id === incoming.id);
    if (idx >= 0) {
      deduped[idx] = incoming;
    } else {
      deduped.push(incoming);
    }
  }
  return deduped.length > MAX_OVERLAY_QUEUE
    ? deduped.slice(deduped.length - MAX_OVERLAY_QUEUE)
    : deduped;
}

/**
 * Lightweight standalone window entry for `#alert-overlay`.
 * Isolated from main terminal feature modules so the overlay window never parses or loads them.
 */
export function AlertOverlayApp({ bridge = defaultBridge }: { bridge?: BcmBridge }) {
  const [queue, setQueue] = useState<AlertEvent[]>([]);
  const [hydrated, setHydrated] = useState(() => typeof bridge.getOverlayPendingAlerts !== 'function');
  const [feishuAlarm, setFeishuAlarm] = useState<FeishuAlarmStateSnapshot | null>(null);

  useEffect(() => {
    let mounted = true;
    let settingsEventReceived = false;
    let syncReceived = false;
    let unlistenOverlaySync: (() => void) | undefined;
    let unlistenAlerts: (() => void) | undefined;
    let unlistenSilentAlerts: (() => void) | undefined;
    let unlistenSettingsUpdated: (() => void) | undefined;
    let unlistenFeishuAlarm: (() => void) | undefined;

    if (bridge.getFeishuAlarmState) {
      void bridge
        .getFeishuAlarmState()
        .then((st) => {
          if (mounted) setFeishuAlarm(st);
        })
        .catch((err) => {
          console.warn('[bcm] alert-overlay getFeishuAlarmState failed:', err);
        });
    }
    if (bridge.onFeishuAlarmState) {
      void bridge
        .onFeishuAlarmState((st) => {
          if (mounted) setFeishuAlarm(st);
        })
        .then(
          (fn) => {
            if (!mounted) fn();
            else unlistenFeishuAlarm = fn;
          },
          (err) => {
            console.warn('[bcm] alert-overlay onFeishuAlarmState subscribe failed:', err);
          },
        );
    }

    const loadTheme = bridge.getOverlayTheme
      ? bridge.getOverlayTheme()
      : bridge.getSettings().then((s) => s.theme);

    void loadTheme
      .then((theme) => {
        if (!mounted || settingsEventReceived) return;
        document.documentElement.setAttribute(
          'data-theme',
          theme === 'Light' ? 'light' : 'dark',
        );
      })
      .catch((err) => {
        console.warn('[bcm] alert-overlay getOverlayTheme failed:', err);
        if (!mounted || settingsEventReceived) return;
        const prefersLight =
          typeof window !== 'undefined' &&
          typeof window.matchMedia === 'function' &&
          window.matchMedia('(prefers-color-scheme: light)').matches;
        document.documentElement.setAttribute('data-theme', prefersLight ? 'light' : 'dark');
      });

    void bridge
      .onSettingsUpdated?.((s) => {
        if (!mounted) return;
        settingsEventReceived = true;
        document.documentElement.setAttribute(
          'data-theme',
          s.theme === 'Light' ? 'light' : 'dark',
        );
      })
      ?.then(
        (fn) => {
          if (!mounted) {
            fn();
          } else {
            unlistenSettingsUpdated = fn;
          }
        },
        (err) => {
          console.warn('[bcm] alert-overlay onSettingsUpdated subscribe failed:', err);
        },
      );

    if (typeof bridge.onAlertOverlaySync === 'function') {
      void bridge
        .onAlertOverlaySync((alerts) => {
          if (!mounted) return;
          syncReceived = true;
          setHydrated(true);
          setQueue(Array.isArray(alerts) ? normalizeOverlayQueue(alerts) : []);
        })
        .then(
          (fn) => {
            if (!mounted) {
              fn();
            } else {
              unlistenOverlaySync = fn;
            }
          },
          (err) => {
            console.warn('[bcm] alert-overlay onAlertOverlaySync subscribe failed:', err);
          },
        );
    } else {
      void bridge
        .onAlertEvent((ev) => {
          if (mounted) {
            setHydrated(true);
            setQueue((prev) => enqueueOverlayAlert(prev, ev));
          }
        })
        .then(
          (fn) => {
            if (!mounted) {
              fn();
            } else {
              unlistenAlerts = fn;
            }
          },
          (err) => {
            console.warn('[bcm] alert-overlay onAlertEvent subscribe failed:', err);
          },
        );

      void bridge
        .onAlertToastSilentUpdate((ev) => {
          if (!mounted) return;
          setHydrated(true);
          setQueue((prev) =>
            prev.some((item) => item.id === ev.id) ? enqueueOverlayAlert(prev, ev) : prev,
          );
        })
        .then(
          (fn) => {
            if (!mounted) {
              fn();
            } else {
              unlistenSilentAlerts = fn;
            }
          },
          (err) => {
            console.warn('[bcm] alert-overlay onAlertToastSilentUpdate subscribe failed:', err);
          },
        );
    }

    if (bridge.getOverlayPendingAlerts) {
      void bridge
        .getOverlayPendingAlerts()
        .then((pending) => {
          if (!mounted || syncReceived) return;
          if (Array.isArray(pending) && pending.length > 0) {
            // Preserve Rust pending queue order as base, then re-apply any live events queued earlier
            setQueue((prev) => normalizeOverlayQueue([...pending, ...prev]));
          }
        })
        .catch((err) => {
          console.warn('[bcm] alert-overlay getOverlayPendingAlerts failed:', err);
        })
        .finally(() => {
          if (mounted) setHydrated(true);
        });
    }

    return () => {
      mounted = false;
      unlistenSettingsUpdated?.();
      unlistenOverlaySync?.();
      unlistenAlerts?.();
      unlistenSilentAlerts?.();
      unlistenFeishuAlarm?.();
    };
  }, [bridge]);

  const activeToast = queue[0] ?? null;

  if (!activeToast && !hydrated) {
    return (
      <div
        aria-busy="true"
        style={{
          minHeight: '100dvh',
          width: '100%',
          background: 'var(--color-CardBg)',
        }}
      />
    );
  }

  const fallbackAlert: AlertEvent = activeToast ?? {
    id: 'overlay-ready',
    category: 'SystemTest',
    severity: 'CriticalPhone',
    cooldown_key: 'ready',
    title: '置顶信号悬浮窗已就绪',
    summary: '监控到带单员开平仓或短线精灵异动时将毫秒级置顶弹出。',
    symbol: 'BTCUSDT',
    timestamp_ms: Date.now(),
  };

  return (
    <SignalToast
      event={fallbackAlert}
      standalone
      pendingQueueCount={queue.length > 1 ? queue.length - 1 : 0}
      feishuAlarm={feishuAlarm}
      onStopFeishuAlarm={() => {
        setFeishuAlarm((prev) => (prev ? { ...prev, active: false, ring_count: 0 } : prev));
        setQueue([]);
        void bridge.stopFeishuAlarm?.().catch((err) => {
          console.warn('[bcm] alert-overlay stopFeishuAlarm failed:', err);
        });
      }}
      onJumpToSymbol={
        fallbackAlert.symbol
          ? (sym) => {
              const targetId = activeToast?.id;
              if (queue.length > 1 && targetId) {
                setQueue((prev) => prev.filter((item) => item.id !== targetId));
              } else {
                setQueue([]);
              }
              void bridge.dismissOverlay(targetId, sym).catch((err) => {
                console.warn('[bcm] alert-overlay jumpToSymbol dismissOverlay failed:', err);
              });
            }
          : undefined
      }
      onDismiss={() => {
        if (queue.length > 1 && activeToast) {
          const dismissedId = activeToast.id;
          setQueue((prev) => prev.filter((item) => item.id !== dismissedId));
          void bridge.dismissOverlay(dismissedId).catch((err) => {
            console.warn('[bcm] alert-overlay dismissOverlay(item) failed:', err);
          });
          return;
        }
        setQueue([]);
        void bridge.dismissOverlay().catch((err) => {
          console.warn('[bcm] alert-overlay dismissOverlay failed:', err);
        });
      }}
    />
  );
}
