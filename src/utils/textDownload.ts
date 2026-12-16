/**
 * Triggers a client-side UTF-8 text/CSV/JSON download via an ephemeral Blob anchor.
 * Returns `false` if Blob URL APIs are unavailable in the current environment.
 */
export function triggerTextDownload(filename: string, content: string, mimeType: string): boolean {
  try {
    if (typeof document === 'undefined' || typeof URL.createObjectURL !== 'function') {
      return false;
    }
    const blob = new Blob([content], { type: mimeType });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = filename;
    a.style.display = 'none';
    document.body.appendChild(a);
    if (typeof navigator === 'undefined' || !navigator.userAgent.includes('jsdom')) {
      a.click();
    }
    document.body.removeChild(a);
    setTimeout(() => {
      URL.revokeObjectURL(url);
    }, 1000);
    return true;
  } catch {
    return false;
  }
}
