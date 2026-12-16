import { useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { isImeComposing } from './a11y';

interface HelpTipProps {
  label: string;
  text: string;
  placement?: 'auto' | 'top' | 'left';
}

type TipState = {
  pinnedId: string | null;
  hoverId: string | null;
};

type TipListener = (state: TipState) => void;

let sharedTipState: TipState = { pinnedId: null, hoverId: null };
const tipListeners = new Set<TipListener>();

function updateSharedTipState(next: TipState) {
  if (sharedTipState.pinnedId === next.pinnedId && sharedTipState.hoverId === next.hoverId) {
    return;
  }
  sharedTipState = next;
  for (const listener of tipListeners) {
    listener(sharedTipState);
  }
}

/** Dismiss any currently pinned or hovered HelpTip popover (e.g. when focusing inputs or switching symbols). */
export function dismissHelpTips(): void {
  updateSharedTipState({ pinnedId: null, hoverId: null });
}

function getLocalTipMode(state: TipState, id: string): 0 | 1 | 2 {
  if (state.pinnedId === id) return 2;
  if (state.pinnedId === null && state.hoverId === id) return 1;
  return 0;
}

/** Compact inline `?` button that reveals a concise Binance-styled plain-language explanation. */
export function HelpTip({ label, text, placement = 'auto' }: HelpTipProps) {
  const id = useId();
  const tooltipId = `${id}-tip`;
  const [tipMode, setTipMode] = useState<0 | 1 | 2>(() => getLocalTipMode(sharedTipState, id));
  const [coords, setCoords] = useState<{ top?: number; bottom?: number; left: number }>({
    top: 0,
    left: 0,
  });
  const btnRef = useRef<HTMLButtonElement | null>(null);
  const popRef = useRef<HTMLDivElement | null>(null);
  const [canScrollOverflow, setCanScrollOverflow] = useState(false);

  const pinned = tipMode === 2;
  const open = tipMode !== 0;

  const updatePosition = (measuredHeight?: number) => {
    const el = btnRef.current;
    if (!el || typeof window === 'undefined') return;
    const rect = el.getBoundingClientRect();
    const width = 250;
    const tipHeight = measuredHeight && measuredHeight > 0 ? measuredHeight : 180;
    const vw = window.innerWidth || 1440;
    const vh = window.innerHeight || 900;
    if (placement === 'left' && rect.left >= width + 16) {
      const left = Math.max(8, rect.left - width - 8);
      const top = Math.max(8, Math.min(rect.top - 12, vh - tipHeight - 12));
      setCoords({ top, left });
      return;
    }
    const left = Math.max(8, Math.min(rect.left + rect.width / 2 - width / 2, vw - width - 8));
    const preferTop = placement === 'top' || placement === 'left';
    const spaceBelow = vh - rect.bottom - 12;
    const spaceAbove = rect.top - 12;
    const placeBelow = preferTop
      ? spaceAbove < tipHeight && spaceBelow > spaceAbove
      : spaceBelow >= tipHeight || spaceBelow >= spaceAbove;
    if (placeBelow) {
      setCoords({ top: Math.min(rect.bottom + 6, Math.max(8, vh - tipHeight - 8)), left });
    } else {
      setCoords({ bottom: Math.max(8, vh - rect.top + 6), left });
    }
  };

  useLayoutEffect(() => {
    if (!open) {
      setCanScrollOverflow(false);
      return;
    }
    const el = popRef.current;
    const measured = el?.getBoundingClientRect().height ?? 0;
    updatePosition(measured > 0 ? measured : undefined);
    setCanScrollOverflow(Boolean(pinned && el && el.scrollHeight > el.clientHeight + 1));
  }, [open, pinned, placement, text, label]);

  useEffect(() => {
    const syncMode = (next: TipState) => {
      const nextMode = getLocalTipMode(next, id);
      setTipMode((prev) => (prev === nextMode ? prev : nextMode));
    };
    tipListeners.add(syncMode);
    syncMode(sharedTipState);
    return () => {
      tipListeners.delete(syncMode);
      if (sharedTipState.pinnedId === id || sharedTipState.hoverId === id) {
        updateSharedTipState({
          pinnedId: sharedTipState.pinnedId === id ? null : sharedTipState.pinnedId,
          hoverId: sharedTipState.hoverId === id ? null : sharedTipState.hoverId,
        });
      }
    };
  }, [id]);

  useEffect(() => {
    if (!open) return;
    const onDocDown = (ev: MouseEvent) => {
      const target = ev.target as Node | null;
      if (btnRef.current?.contains(target) || (pinned && popRef.current?.contains(target))) return;
      updateSharedTipState({ pinnedId: null, hoverId: null });
    };
    const onDocFocusIn = (ev: FocusEvent) => {
      if (sharedTipState.pinnedId !== id) return;
      const target = ev.target as Node | null;
      if (btnRef.current?.contains(target)) return;
      updateSharedTipState({ pinnedId: null, hoverId: null });
    };
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.defaultPrevented || isImeComposing(ev)) return;
      if (ev.key === 'Escape') {
        ev.preventDefault();
        ev.stopPropagation();
        updateSharedTipState({ pinnedId: null, hoverId: null });
      }
    };
    document.addEventListener('mousedown', onDocDown);
    if (pinned) {
      document.addEventListener('focusin', onDocFocusIn);
    }
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('mousedown', onDocDown);
      if (pinned) {
        document.removeEventListener('focusin', onDocFocusIn);
      }
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [open, pinned]);

  return (
    <span className="bn-help-tip-wrap">
      <button
        ref={btnRef}
        type="button"
        className="bn-help-tip-btn"
        aria-label={`解释：${label}`}
        aria-expanded={open}
        aria-describedby={open ? tooltipId : undefined}
        onMouseEnter={() => {
          if (sharedTipState.pinnedId !== null) return;
          updatePosition();
          updateSharedTipState({ pinnedId: null, hoverId: id });
        }}
        onMouseLeave={() => {
          if (sharedTipState.hoverId === id) {
            updateSharedTipState({ ...sharedTipState, hoverId: null });
          }
        }}
        onFocus={() => {
          if (sharedTipState.pinnedId === id) return;
          updatePosition();
          updateSharedTipState({ pinnedId: null, hoverId: id });
        }}
        onBlur={() => {
          if (sharedTipState.hoverId === id) {
            updateSharedTipState({ ...sharedTipState, hoverId: null });
          }
        }}
        onClick={(e) => {
          e.preventDefault();
          e.stopPropagation();
          if (sharedTipState.pinnedId === id) {
            updateSharedTipState({ pinnedId: null, hoverId: null });
          } else {
            updatePosition();
            updateSharedTipState({ pinnedId: id, hoverId: null });
          }
        }}
      >
        ?
      </button>
      {open &&
        (() => {
          const popoverNode = (
            <div
              ref={popRef}
              id={tooltipId}
              role="tooltip"
              className="bn-help-tip-pop"
              style={{
                ...(coords.bottom !== undefined ? { bottom: coords.bottom } : { top: coords.top }),
                left: coords.left,
                maxHeight: 'calc(100dvh - 24px)',
                overflowY: 'auto',
                ...(pinned && canScrollOverflow
                  ? { pointerEvents: 'auto', overscrollBehavior: 'contain' }
                  : {}),
              }}
            >
              <div className="bn-help-tip-title">{label}</div>
              <div>{text}</div>
            </div>
          );
          return typeof document !== 'undefined'
            ? createPortal(popoverNode, document.body)
            : popoverNode;
        })()}
    </span>
  );
}
