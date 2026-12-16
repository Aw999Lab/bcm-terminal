import { useEffect, useRef } from 'react';
import type { AlertEvent, FeishuAlarmStateSnapshot } from '../../bridge/types';
import { isImeComposing, isKeyboardEventInsideSelector } from '../../design-system/a11y';
import { CloseIcon } from '../../design-system/CloseIcon';
import { PhoneWaveIcon } from '../../design-system/PhoneWaveIcon';
import { formatTimeZh } from '../../utils/timeFormat';

interface SignalToastProps {
  event: AlertEvent;
  onDismiss?: () => void;
  standalone?: boolean;
  pendingQueueCount?: number;
  hint?: string;
  onOpenSettings?: () => void;
  onJumpToSymbol?: (symbol: string) => void;
  feishuAlarm?: FeishuAlarmStateSnapshot | null;
  onStopFeishuAlarm?: () => void;
}

export function SignalToast({
  event,
  onDismiss,
  standalone = false,
  pendingQueueCount = 0,
  hint,
  onOpenSettings,
  onJumpToSymbol,
  feishuAlarm,
  onStopFeishuAlarm,
}: SignalToastProps) {
  const accentColor =
    event.severity === 'CriticalPhone'
      ? 'var(--color-Sell)'
      : event.severity === 'Important'
        ? 'var(--color-PrimaryYellow)'
        : 'var(--color-Buy)';

  const toastRef = useRef<HTMLDivElement | null>(null);
  const timeStr = formatTimeZh(event.timestamp_ms);

  useEffect(() => {
    if (!onDismiss) return;
    const onCaptureKeyDown = (ev: KeyboardEvent) => {
      if (ev.defaultPrevented || isImeComposing(ev) || ev.key !== 'Escape') return;
      const el = toastRef.current;
      const insideToast = Boolean(
        el &&
          ((ev.target instanceof Node && el.contains(ev.target)) ||
            (document.activeElement && el.contains(document.activeElement)) ||
            (!standalone && isKeyboardEventInsideSelector(ev, '.bn-signal-toast'))),
      );
      if (!insideToast) return;
      ev.preventDefault();
      ev.stopPropagation();
      ev.stopImmediatePropagation?.();
      onDismiss();
      if (!standalone) {
        const activeModal =
          document.querySelector<HTMLElement>('[role="alertdialog"]') ??
          document.querySelector<HTMLElement>('[role="dialog"]');
        activeModal?.focus({ preventScroll: true });
      }
    };
    const onBubbleKeyDown = (ev: KeyboardEvent) => {
      if (ev.defaultPrevented || isImeComposing(ev)) return;
      if (ev.key !== 'Escape') return;
      if (!standalone && document.querySelector('[role="dialog"], [role="alertdialog"]')) return;
      ev.preventDefault();
      onDismiss();
    };
    window.addEventListener('keydown', onCaptureKeyDown, true);
    window.addEventListener('keydown', onBubbleKeyDown);
    return () => {
      window.removeEventListener('keydown', onCaptureKeyDown, true);
      window.removeEventListener('keydown', onBubbleKeyDown);
    };
  }, [onDismiss, standalone]);

  return (
    <div
      ref={toastRef}
      role="alert"
      className={standalone ? undefined : 'bn-signal-toast'}
      style={{
        position: standalone ? 'relative' : 'fixed',
        ...(standalone ? { top: 0, right: 0 } : { bottom: 36, right: 16 }),
        width: standalone ? '100%' : 'min(368px, calc(100vw - 32px))',
        maxWidth: standalone ? undefined : 'calc(100vw - 32px)',
        minHeight: standalone ? '100dvh' : undefined,
        maxHeight: standalone ? '100dvh' : 'calc(100dvh - 56px)',
        overflowY: 'auto',
        overflowX: 'hidden',
        boxSizing: 'border-box',
        background: 'var(--color-CardBg)',
        border: '1px solid var(--color-Line)',
        borderLeft: `4px solid ${accentColor}`,
        borderRadius: standalone ? 0 : 8,
        padding: '12px 14px',
        boxShadow: standalone ? 'none' : '0 4px 16px rgba(0, 0, 0, 0.2)',
        zIndex: 130,
        display: 'flex',
        flexDirection: 'column',
        gap: 6,
      }}
    >
      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, minWidth: 0 }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 6, minWidth: 0, flexWrap: 'wrap' }}>
          {event.severity === 'CriticalPhone' && (
            <span style={{ color: 'var(--color-PrimaryYellow)', display: 'inline-flex' }}>
              <PhoneWaveIcon size={14} />
            </span>
          )}
          <span className="micro-badge" style={{ color: accentColor, fontWeight: 700 }}>
            {event.symbol ?? '信号'}
          </span>
          <span className="num" style={{ color: 'var(--color-TertiaryText)', fontSize: 11 }}>
            {timeStr}
          </span>
          {pendingQueueCount > 0 && (
            <span
              className="micro-badge num"
              style={{
                color: 'var(--color-PrimaryYellow)',
                borderColor: 'rgba(240, 185, 11, 0.35)',
                fontWeight: 600,
              }}
            >
              还有 {pendingQueueCount} 条
            </span>
          )}
        </div>
        {onDismiss && (
          <button
            type="button"
            onClick={onDismiss}
            aria-label="关闭提醒"
            style={{
              background: 'none',
              border: 'none',
              color: 'var(--color-TertiaryText)',
              cursor: 'pointer',
              fontSize: 14,
              minWidth: 36,
              minHeight: 36,
              margin: '-8px -8px -8px 0',
              display: 'inline-flex',
              alignItems: 'center',
              justifyContent: 'center',
            }}
          >
            <CloseIcon size={14} />
          </button>
        )}
      </div>
      <div
        data-testid="signal-toast-title"
        className="num"
        style={{
          fontSize: 14,
          fontWeight: 700,
          color: 'var(--color-PrimaryText)',
          overflowWrap: 'anywhere',
          wordBreak: 'break-word',
          minWidth: 0,
        }}
      >
        {event.title}
      </div>
      <div
        data-testid="signal-toast-summary"
        className="num"
        style={{
          fontSize: 12,
          color: 'var(--color-SecondaryText)',
          lineHeight: '18px',
          overflowWrap: 'anywhere',
          wordBreak: 'break-word',
          minWidth: 0,
        }}
      >
        {event.summary}
      </div>
      {feishuAlarm?.active && onStopFeishuAlarm && (
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8, marginTop: 4 }}>
          <span className="num" style={{ fontSize: 11, color: 'var(--color-Sell)', fontWeight: 600 }}>
            飞书闹钟持续响铃中（每 {feishuAlarm.interval_secs}s · 第 {Math.max(1, feishuAlarm.ring_count)} 次）
          </span>
          <button
            type="button"
            data-testid="overlay-stop-feishu-alarm-btn"
            onClick={onStopFeishuAlarm}
            style={{
              background: 'var(--color-Sell)',
              color: '#FFFFFF',
              border: 'none',
              borderRadius: 4,
              padding: '5px 10px',
              fontSize: 12,
              fontWeight: 700,
              cursor: 'pointer',
              display: 'inline-flex',
              alignItems: 'center',
              gap: 5,
              flexShrink: 0,
            }}
          >
            <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <path d="M13.73 21a2 2 0 0 1-3.46 0" />
              <path d="M18.63 13A17.89 17.89 0 0 1 18 8" />
              <path d="M6.26 6.26A5.86 5.86 0 0 0 6 8c0 7-3 9-3 9h14" />
              <path d="M18 8a6 6 0 0 0-9.33-5" />
              <line x1="1" y1="1" x2="23" y2="23" />
            </svg>
            停止飞书连响
          </button>
        </div>
      )}
      {event.symbol && onJumpToSymbol && (
        <div style={{ display: 'flex', justifyContent: 'flex-end', marginTop: 2 }}>
          <button
            type="button"
            className="bn-tiny-btn"
            style={{ color: 'var(--color-PrimaryYellow)', borderColor: 'var(--color-PrimaryYellow)' }}
            onClick={() => onJumpToSymbol(event.symbol!)}
          >
            查看 {event.symbol} K线 →
          </button>
        </div>
      )}
      {hint && !standalone && (
        <div
          style={{
            marginTop: 4,
            padding: '6px 8px',
            borderRadius: 4,
            background: 'rgba(252, 213, 53, 0.1)',
            border: '1px solid rgba(252, 213, 53, 0.28)',
            color: 'var(--color-SecondaryText)',
            fontSize: 11,
            lineHeight: '16px',
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 8,
          }}
        >
          <span>{hint}</span>
          {onOpenSettings && (
            <button
              type="button"
              className="bn-tiny-btn"
              style={{
                flexShrink: 0,
                color: 'var(--color-PrimaryYellow)',
                borderColor: 'var(--color-PrimaryYellow)',
              }}
              onClick={onOpenSettings}
            >
              去设置开启
            </button>
          )}
        </div>
      )}
    </div>
  );
}
