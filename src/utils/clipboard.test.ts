import { afterEach, describe, expect, it, vi } from 'vitest';
import { copyTextToClipboard } from './clipboard';

describe('copyTextToClipboard (#357)', () => {
  const origClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard');
  const origExecCommand = Object.getOwnPropertyDescriptor(document, 'execCommand');

  afterEach(() => {
    if (origClipboard) {
      Object.defineProperty(navigator, 'clipboard', origClipboard);
    } else {
      delete (navigator as unknown as { clipboard?: unknown }).clipboard;
    }
    if (origExecCommand) {
      Object.defineProperty(document, 'execCommand', origExecCommand);
    } else {
      delete (document as unknown as { execCommand?: unknown }).execCommand;
    }
  });

  it('uses navigator.clipboard.writeText when available and returns true', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });

    await expect(copyTextToClipboard('0.125')).resolves.toBe(true);
    expect(writeText).toHaveBeenCalledWith('0.125');
  });

  it('falls back to textarea + execCommand when navigator.clipboard is missing or rejects', async () => {
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText: vi.fn().mockRejectedValue(new Error('NotAllowedError')) },
    });
    let capturedFontSize = '';
    const execCommand = vi.fn(() => {
      const active = document.activeElement as HTMLElement | null;
      if (active?.tagName === 'TEXTAREA') {
        capturedFontSize = active.style.fontSize;
      }
      return true;
    });
    Object.defineProperty(document, 'execCommand', {
      configurable: true,
      value: execCommand,
    });

    const btn = document.createElement('button');
    document.body.appendChild(btn);
    btn.focus();

    await expect(copyTextToClipboard('123456')).resolves.toBe(true);
    expect(execCommand).toHaveBeenCalledWith('copy');
    expect(capturedFontSize).toBe('16px');
    expect(document.querySelectorAll('textarea')).toHaveLength(0);
    expect(document.activeElement).toBe(btn);
    btn.remove();
  });

  it('returns false when both navigator.clipboard and execCommand fail or are absent', async () => {
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: undefined,
    });
    Object.defineProperty(document, 'execCommand', {
      configurable: true,
      value: vi.fn().mockReturnValue(false),
    });

    await expect(copyTextToClipboard('0xdeadbeef')).resolves.toBe(false);
    expect(document.querySelectorAll('textarea')).toHaveLength(0);
  });
});
