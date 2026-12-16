/**
 * Copies text to the system clipboard with an execCommand textarea fallback when
 * `navigator.clipboard.writeText` is unavailable or rejected in restricted contexts.
 * Returns `true` only when a copy path definitively succeeded.
 */
export async function copyTextToClipboard(text: string): Promise<boolean> {
  if (!text) return false;

  if (
    typeof navigator !== 'undefined' &&
    navigator.clipboard &&
    typeof navigator.clipboard.writeText === 'function'
  ) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      // Fall through to execCommand fallback for non-secure / restricted WebViews
    }
  }

  if (
    typeof document !== 'undefined' &&
    document.body &&
    typeof document.execCommand === 'function'
  ) {
    const textarea = document.createElement('textarea');
    textarea.value = text;
    textarea.setAttribute('readonly', '');
    textarea.style.position = 'fixed';
    textarea.style.top = '0';
    textarea.style.left = '0';
    textarea.style.width = '1px';
    textarea.style.height = '1px';
    textarea.style.opacity = '0';
    textarea.style.pointerEvents = 'none';
    textarea.style.fontSize = '16px';
    document.body.appendChild(textarea);

    const prevActive = document.activeElement as HTMLElement | null;
    try {
      textarea.focus({ preventScroll: true });
      textarea.select();
      textarea.setSelectionRange(0, text.length);
      return document.execCommand('copy') === true;
    } catch {
      return false;
    } finally {
      textarea.remove();
      if (prevActive && typeof prevActive.focus === 'function' && prevActive.isConnected) {
        prevActive.focus({ preventScroll: true });
      }
    }
  }

  return false;
}
