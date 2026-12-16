import type { KeyboardEvent as ReactKeyboardEvent } from 'react';

type KeyboardLikeEvent = {
  isComposing?: boolean;
  keyCode?: number;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  nativeEvent?: {
    isComposing?: boolean;
    keyCode?: number;
  };
};

/** Returns true while an IME composition session is active (e.g. Chinese/Japanese candidate selection). */
export function isImeComposing(ev: KeyboardLikeEvent): boolean {
  return Boolean(
    ev.isComposing ||
      ev.nativeEvent?.isComposing ||
      ev.keyCode === 229 ||
      ev.nativeEvent?.keyCode === 229,
  );
}

/** Returns true when Ctrl/Meta/Alt modifiers are held so browser/OS shortcuts are not hijacked. */
export function hasModifierKey(ev: KeyboardLikeEvent): boolean {
  return Boolean(ev.ctrlKey || ev.metaKey || ev.altKey);
}

/** Returns true when keyboard focus/target is an editable text control. */
export function isEditableKeyboardTarget(el: Element | null): boolean {
  if (!el) return false;
  const tagName = el.tagName?.toUpperCase();
  if (tagName === 'INPUT' || tagName === 'TEXTAREA' || tagName === 'SELECT') {
    return true;
  }
  const htmlEl = el as HTMLElement;
  if (htmlEl.isContentEditable === true) {
    return true;
  }
  return typeof el.closest === 'function' ? Boolean(el.closest('[contenteditable="true"]')) : false;
}

const INTERACTIVE_KEY_TARGET_SELECTOR = [
  'button',
  'a[href]',
  'summary',
  '[role="button"]',
  '[role="tab"]',
  '[role="link"]',
  '[role="menuitem"]',
  '[role="checkbox"]',
  '[role="switch"]',
  '[role="radio"]',
  '[role="slider"]',
  '[role="tablist"]',
  '.diamond-slider',
].join(', ');

/**
 * Returns true when focus/event target is an interactive widget (inputs, buttons, links, tabs,
 * sliders, or focusable table rows) so page-level single-key shortcuts do not hijack native keys.
 */
export function isInteractiveKeyTarget(
  el: Element | null,
  exemptContainer?: Element | null,
): boolean {
  if (!el) return false;
  if (isEditableKeyboardTarget(el)) {
    return true;
  }
  if (typeof el.closest !== 'function') {
    return false;
  }
  if (el.closest(INTERACTIVE_KEY_TARGET_SELECTOR)) {
    return true;
  }
  const focusableAncestor = el.closest('[tabindex]:not([tabindex="-1"])');
  return Boolean(focusableAncestor && focusableAncestor !== exemptContainer);
}

/** Returns true when a drawer or modal dialog is open and owns keyboard focus. */
export function hasBlockingOverlayOpen(): boolean {
  if (typeof document === 'undefined') return false;
  if (document.documentElement.classList.contains('bn-drawer-open')) {
    return true;
  }
  return Boolean(document.querySelector('[role="dialog"], [role="alertdialog"]'));
}

/** Returns true for Ctrl+K / Cmd+K global search focus shortcut. */
export function isGlobalSearchShortcut(
  ev: KeyboardLikeEvent & { key: string; shiftKey?: boolean },
): boolean {
  return Boolean(
    (ev.ctrlKey || ev.metaKey) &&
      !ev.altKey &&
      !ev.shiftKey &&
      ev.key.toLowerCase() === 'k',
  );
}

/** Returns true when a global search shortcut target is outside multiline/rich-text editors. */
export function canTriggerGlobalSearchFromTarget(targetEl: Element | null): boolean {
  if (!targetEl) return true;
  const tag = targetEl.tagName?.toUpperCase();
  if (tag === 'TEXTAREA') return false;
  if ((targetEl as HTMLElement).isContentEditable === true) return false;
  return typeof targetEl.closest === 'function'
    ? !targetEl.closest('[contenteditable="true"]')
    : true;
}

/** Returns true when an input element and all of its ancestors are visible and focusable. */
function isElementVisibleForFocus(el: HTMLInputElement): boolean {
  if (!el.isConnected || el.disabled) return false;
  let cur: HTMLElement | null = el;
  while (cur) {
    if (cur.hasAttribute('hidden') || cur.getAttribute('aria-hidden') === 'true') {
      return false;
    }
    if (typeof window !== 'undefined' && typeof window.getComputedStyle === 'function') {
      const style = window.getComputedStyle(cur);
      if (style.display === 'none' || style.visibility === 'hidden') {
        return false;
      }
    }
    cur = cur.parentElement;
  }
  return true;
}

/**
 * Focuses and selects a page search/filter input on Ctrl+K / Cmd+K or '/' (when not on an
 * interactive element), returning true if the event was handled.
 * Accepts a single input ref or fallback list (e.g. desktop + mobile search inputs) and picks
 * the first currently visible input.
 */
export function tryFocusSearchInput(
  ev: KeyboardEvent,
  inputEl: HTMLInputElement | null | ReadonlyArray<HTMLInputElement | null>,
  options: { exemptContainer?: Element | null; allowSlash?: boolean } = {},
): boolean {
  if (ev.defaultPrevented || isImeComposing(ev) || hasBlockingOverlayOpen()) {
    return false;
  }
  const findVisibleInput = (): HTMLInputElement | undefined => {
    const candidates = Array.isArray(inputEl) ? inputEl : [inputEl];
    return candidates.find((el): el is HTMLInputElement => Boolean(el && isElementVisibleForFocus(el)));
  };
  const targetEl = ev.target as Element | null;
  if (isGlobalSearchShortcut(ev)) {
    if (!canTriggerGlobalSearchFromTarget(targetEl)) {
      return false;
    }
    const visibleInput = findVisibleInput();
    if (visibleInput) {
      ev.preventDefault();
      visibleInput.focus();
      visibleInput.select();
      return true;
    }
    return false;
  }
  if ((options.allowSlash ?? true) && ev.key === '/' && !hasModifierKey(ev)) {
    if (
      isInteractiveKeyTarget(targetEl, options.exemptContainer) ||
      isInteractiveKeyTarget(document.activeElement, options.exemptContainer)
    ) {
      return false;
    }
    const visibleInput = findVisibleInput();
    if (visibleInput) {
      ev.preventDefault();
      visibleInput.focus();
      visibleInput.select();
      return true;
    }
  }
  return false;
}

/**
 * Shared keydown handler for search/filter inputs: Escape clears active query/error and blurs
 * (or clears first while preserving focus when `clearBeforeBlur` is set, e.g. `<datalist>` inputs),
 * and optional Enter triggers submit action.
 */
export function handleSearchInputKeyDown(
  ev: ReactKeyboardEvent<HTMLInputElement>,
  options: {
    hasValue: boolean;
    onClear: () => void;
    onEnter?: () => void;
    clearBeforeBlur?: boolean;
  },
): void {
  if (isImeComposing(ev)) return;
  if (ev.key === 'Escape') {
    ev.stopPropagation();
    if (options.hasValue) {
      if (!options.clearBeforeBlur) {
        ev.preventDefault();
      }
      options.onClear();
      if (options.clearBeforeBlur) {
        return;
      }
    } else {
      ev.preventDefault();
    }
    ev.currentTarget.blur();
    return;
  }
  if (ev.key === 'Enter' && !hasModifierKey(ev) && options.onEnter) {
    options.onEnter();
  }
}

/**
 * Builds keyboard and accessibility props for clickable data-table rows so pure keyboard users
 * can focus the row (`Tab`) and activate it (`Enter` / `Space`) without altering table layout.
 */
export function interactiveRowProps(label: string, onActivate: () => void) {
  return {
    tabIndex: 0,
    className: 'bn-tbl-row-interactive',
    'aria-label': label,
    onClick: onActivate,
    onKeyDown: (ev: ReactKeyboardEvent<HTMLTableRowElement>) => {
      if (ev.target !== ev.currentTarget) return;
      if (isImeComposing(ev) || hasModifierKey(ev)) return;
      if (ev.key === 'Enter' || ev.key === ' ') {
        ev.preventDefault();
        onActivate();
      }
    },
  };
}

/**
 * Builds mouse click delegation props for cards that contain native interactive buttons
 * (avoiding WAI-ARIA `nested-interactive` `role="button"` masking of inner controls).
 */
export function interactiveCardProps(_label: string, onActivate: () => void) {
  return {
    onClick: onActivate,
  };
}

/**
 * Handles WAI-ARIA tablist arrow/Home/End keyboard navigation and activates the focused tab.
 */
export function handleTablistKeyDown(
  ev: ReactKeyboardEvent<HTMLElement>,
  options: { orientation?: 'horizontal' | 'vertical' } = {},
): void {
  if (isImeComposing(ev) || hasModifierKey(ev)) return;
  const orientation = options.orientation ?? 'horizontal';
  const nextKeys = orientation === 'vertical' ? ['ArrowDown', 'ArrowRight'] : ['ArrowRight'];
  const prevKeys = orientation === 'vertical' ? ['ArrowUp', 'ArrowLeft'] : ['ArrowLeft'];
  if (![...nextKeys, ...prevKeys, 'Home', 'End'].includes(ev.key)) {
    return;
  }

  const tabs = Array.from(
    ev.currentTarget.querySelectorAll<HTMLElement>('[role="tab"]:not([disabled]):not([aria-disabled="true"])'),
  );
  if (tabs.length === 0) return;

  const activeEl = ev.currentTarget.ownerDocument.activeElement as HTMLElement | null;
  const idx = activeEl ? tabs.indexOf(activeEl) : -1;
  if (idx === -1) return;

  let nextIdx = idx;
  if (nextKeys.includes(ev.key)) {
    nextIdx = (idx + 1) % tabs.length;
  } else if (prevKeys.includes(ev.key)) {
    nextIdx = (idx - 1 + tabs.length) % tabs.length;
  } else if (ev.key === 'Home') {
    nextIdx = 0;
  } else if (ev.key === 'End') {
    nextIdx = tabs.length - 1;
  }

  ev.preventDefault();
  const target = tabs[nextIdx];
  target.focus();
  target.click();
}

const FOCUSABLE_SELECTOR = [
  'button:not(:disabled):not([tabindex="-1"])',
  'a[href]:not([tabindex="-1"])',
  'input:not([type="hidden"]):not(:disabled):not([tabindex="-1"])',
  'select:not(:disabled):not([tabindex="-1"])',
  'textarea:not(:disabled):not([tabindex="-1"])',
  '[tabindex]:not([tabindex="-1"])',
].join(', ');

/**
 * Returns true when a keyboard event targets or originates from a focused element matching `selector`.
 */
export function isKeyboardEventInsideSelector(ev: KeyboardEvent, selector: string): boolean {
  const target = ev.target as Element | null;
  if (target?.closest?.(selector)) {
    return true;
  }
  const active =
    typeof document !== 'undefined' ? (document.activeElement as Element | null) : null;
  return Boolean(active?.closest?.(selector));
}

/**
 * Returns true when an interactive HelpTip tooltip popover is currently open.
 */
export function hasOpenHelpTip(): boolean {
  return typeof document !== 'undefined' && Boolean(document.querySelector('.bn-help-tip-pop'));
}

function isElementVisibleAndActive(el: HTMLElement): boolean {
  if (el.closest('[hidden], [aria-hidden="true"], [inert]')) {
    return false;
  }
  const doc = el.ownerDocument;
  const win = doc?.defaultView;
  if (win) {
    const elStyle = win.getComputedStyle(el);
    if (elStyle.visibility === 'hidden' || elStyle.visibility === 'collapse') {
      return false;
    }
  }
  let cur: HTMLElement | null = el;
  while (cur) {
    if ((cur as HTMLElement & { inert?: boolean }).inert === true) {
      return false;
    }
    if (win && win.getComputedStyle(cur).display === 'none') {
      return false;
    }
    cur = cur.parentElement;
  }
  return true;
}

/**
 * Collects visible, enabled, non-inert focusable descendants inside a modal/drawer container.
 */
export function getFocusableElements(container: HTMLElement): HTMLElement[] {
  return Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter(
    isElementVisibleAndActive,
  );
}

/**
 * Traps `Tab` / `Shift+Tab` keyboard focus inside an open modal dialog/drawer.
 */
export function trapFocusKeyDown(
  ev: KeyboardEvent,
  container: HTMLElement,
  extraContainers: HTMLElement[] = [],
): void {
  if (ev.key !== 'Tab') return;
  const containers = [container, ...extraContainers];
  const focusables = containers.flatMap((c) => getFocusableElements(c));
  if (focusables.length === 0) {
    ev.preventDefault();
    container.focus();
    return;
  }

  const first = focusables[0];
  const last = focusables[focusables.length - 1];
  const active = container.ownerDocument.activeElement as HTMLElement | null;

  if (!active || !containers.some((c) => c.contains(active)) || !focusables.includes(active)) {
    ev.preventDefault();
    (ev.shiftKey ? last : first).focus();
    return;
  }

  const idx = focusables.indexOf(active);
  if (idx === -1) {
    ev.preventDefault();
    (ev.shiftKey ? last : first).focus();
    return;
  }

  const nextIdx = ev.shiftKey
    ? (idx - 1 + focusables.length) % focusables.length
    : (idx + 1) % focusables.length;
  const nextEl = focusables[nextIdx];
  const sameContainer = containers.some((c) => c.contains(active) && c.contains(nextEl));

  if ((ev.shiftKey && active === first) || (!ev.shiftKey && active === last) || !sameContainer) {
    ev.preventDefault();
    nextEl.focus();
  }
}
