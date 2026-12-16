import { useEffect, useState } from 'react';
import { defaultBridge } from '../../bridge/client';
import type { AlertEvent, BcmBridge, FeishuAlarmStatus } from '../../bridge/types';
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
  const [alarmStatus, setAlarmStatus] = useState<FeishuAlarmStatus | null>(null);

  useEffect(() => {
    let mounted = true;
    let settingsEventReceived = false;
    let syncReceived = false;
    let unlistenOverlaySync: (() => void) | undefined;
    let unlistenAlerts: (() => void) | undefined;
    let unlistenSilentAlerts: (() => void) | undefined;
    let unlistenSettingsUpdated: (() => void) | undefined;
    let unlistenAlarmState: (() => void) | undefined;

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

    if (typeof bridge.getFeishuAlarmStatus === 'function') {
      void bridge
        .getFeishuAlarmStatus()
        .then((status) => {
          if (mounted) setAlarmStatus(status);
        })
        .catch((err) => {
          console.warn('[bcm] alert-overlay getFeishuAlarmStatus failed:', err);
        });
    }

    if (typeof bridge.onFeishuAlarmState === 'function') {
      void bridge
        .onFeishuAlarmState((status) => {
          if (mounted) setAlarmStatus(status);
        })
        .then(
          (fn) => {
            if (!mounted) {
              fn();
            } else {
              unlistenAlarmState = fn;
            }
          },
          (err) => {
            console.warn('[bcm] alert-overlay onFeishuAlarmState subscribe failed:', err);
          },
        );
    }

    return () => {
      mounted = false;
      unlistenSettingsUpdated?.();
      unlistenOverlaySync?.();
      unlistenAlerts?.();
      unlistenSilentAlerts?.();
      unlistenAlarmState?.();
    };
  }, [bridge]);

  const activeToast =
    queue[0] ??
    (alarmStatus?.active
      ? {
          id: alarmStatus.alarm_id || 'feishu-alarm-active',
          category: 'TraderAction' as const,
          severity: 'CriticalPhone' as const,
          cooldown_key: 'feishu-alarm',
          title: alarmStatus.title || '飞书强提醒闹钟连响中',
          summary: alarmStatus.summary || '请点击停止闹钟结束循环强提醒。',
          symbol: alarmStatus.symbol,
          timestamp_ms: alarmStatus.started_at_ms || Date.now(),
        }
      : null);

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
      alarmStatus={alarmStatus}
      onStopAlarm={() => {
        setQueue([]);
        setAlarmStatus((prev) => (prev ? { ...prev, active: false } : prev));
        if (bridge.stopFeishuAlarm) {
          void bridge.stopFeishuAlarm().catch((err) => {
            console.warn('[bcm] alert-overlay stopFeishuAlarm failed:', err);
          });
        } else {
          void bridge.dismissOverlay().catch((err) => {
            console.warn('[bcm] alert-overlay stop fallback dismissOverlay failed:', err);
          });
        }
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
        if (alarmStatus?.active && bridge.stopFeishuAlarm) {
          setQueue([]);
          setAlarmStatus((prev) => (prev ? { ...prev, active: false } : prev));
          void bridge.stopFeishuAlarm().catch((err) => {
            console.warn('[bcm] alert-overlay onDismiss stopFeishuAlarm failed:', err);
          });
          return;
        }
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
