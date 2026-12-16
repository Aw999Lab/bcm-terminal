import { act, fireEvent, render, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { defaultBridge } from '../../bridge/client';
import type { BcmBridge } from '../../bridge/types';
import { AlertOverlayApp } from './AlertOverlayApp';
import { SignalToast } from './SignalToast';

describe('SignalToast theme contrast (#156) & Esc/overflow (#357)', () => {
  it('uses text-safe --color-PrimaryYellow instead of --color-BtnBg for CriticalPhone icon wrapper', () => {
    const { container } = render(
      <SignalToast
        event={{
          id: 'sig-156',
          category: 'TraderAction',
          severity: 'CriticalPhone',
          cooldown_key: 'test:BTCUSDT',
          title: 'BTCUSDT 重要告警',
          summary: '测试语音图标对比度',
          symbol: 'BTCUSDT',
          timestamp_ms: 1796426900000,
        }}
      />,
    );

    const iconSpan = container.querySelector('svg')?.parentElement;
    expect(iconSpan).not.toBeNull();
    expect(iconSpan).toHaveStyle({ color: 'var(--color-PrimaryYellow)' });
  });

  it('dismisses on Escape key and preserves overflowY: auto in standalone overlay (#357)', () => {
    const onDismiss = vi.fn();
    const { container } = render(
      <SignalToast
        standalone
        onDismiss={onDismiss}
        event={{
          id: 'sig-357',
          category: 'TraderAction',
          severity: 'Important',
          cooldown_key: 'test:ETHUSDT',
          title: 'ETHUSDT 突破提醒',
          summary: '长摘要溢出兜底校验',
          symbol: 'ETHUSDT',
          timestamp_ms: 1796426900000,
        }}
      />,
    );

    const alertEl = container.querySelector('[role="alert"]') as HTMLElement;
    expect(alertEl).toHaveStyle({ overflowY: 'auto', maxHeight: '100dvh' });

    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it('falls back to prefers-color-scheme in AlertOverlayApp when getOverlayTheme rejects (#357, #411)', async () => {
    const origMatchMedia = window.matchMedia;
    document.documentElement.removeAttribute('data-theme');
    window.matchMedia = vi.fn().mockImplementation((q: string) => ({
      matches: q.includes('light'),
      media: q,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }));

    try {
      const getSettings = vi.fn().mockRejectedValue(new Error('forbidden'));
      const getOverlayTheme = vi.fn().mockRejectedValue(new Error('IPC unavailable'));
      const bridge: BcmBridge = {
        ...defaultBridge,
        getSettings,
        getOverlayTheme,
      };
      render(<AlertOverlayApp bridge={bridge} />);
      await waitFor(() => {
        expect(document.documentElement.getAttribute('data-theme')).toBe('light');
      });
      expect(getOverlayTheme).toHaveBeenCalledTimes(1);
      expect(getSettings).not.toHaveBeenCalled();
    } finally {
      window.matchMedia = origMatchMedia;
      document.documentElement.removeAttribute('data-theme');
    }
  });

  it('yields Escape to open [role="dialog"] without stopPropagation hijacking, then dismisses toast on second Escape (#480)', () => {
    const onDismissToast = vi.fn();
    const onCloseDialog = vi.fn();
    const onWinKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape' && !ev.defaultPrevented) {
        onCloseDialog();
      }
    };
    window.addEventListener('keydown', onWinKeyDown);
    const dialogEl = document.createElement('div');
    dialogEl.setAttribute('role', 'dialog');
    document.body.appendChild(dialogEl);

    try {
      render(
        <SignalToast
          onDismiss={onDismissToast}
          event={{
            id: 'sig-480',
            category: 'TraderAction',
            severity: 'Important',
            cooldown_key: 'test:BTCUSDT',
            title: 'BTCUSDT 信号',
            summary: '测试 Escape 与设置抽屉协同',
            symbol: 'BTCUSDT',
            timestamp_ms: 1796426900000,
          }}
        />,
      );

      // When a modal dialog is open, Escape must reach the dialog listener and NOT dismiss the toast first
      fireEvent.keyDown(document, { key: 'Escape' });
      expect(onCloseDialog).toHaveBeenCalledTimes(1);
      expect(onDismissToast).not.toHaveBeenCalled();

      // Once the dialog closes, a second Escape dismisses the SignalToast
      dialogEl.remove();
      fireEvent.keyDown(document, { key: 'Escape' });
      expect(onDismissToast).toHaveBeenCalledTimes(1);
    } finally {
      window.removeEventListener('keydown', onWinKeyDown);
      dialogEl.remove();
    }
  });

  it('prevents horizontal overflow on long unbroken strings and guards standalone Escape against IME composition (#490)', () => {
    const onDismiss = vi.fn();
    const { container } = render(
      <SignalToast
        standalone
        onDismiss={onDismiss}
        event={{
          id: 'sig-490-wrap',
          category: 'TraderAction',
          severity: 'Important',
          cooldown_key: 'test:SOL',
          title: 'SOL_LONG_UNBROKEN_CONTRACT_0x1234567890abcdef1234567890abcdef',
          summary: 'https://example.com/very/long/unbroken/path/without/spaces/0xabcdef1234567890',
          symbol: 'SOLUSDT',
          timestamp_ms: 1796426900000,
        }}
      />,
    );

    const alertEl = container.querySelector('[role="alert"]') as HTMLElement;
    expect(alertEl.style.overflowX).toBe('hidden');
    const titleEl = container.querySelector('[data-testid="signal-toast-title"]') as HTMLElement | null;
    const summaryEl = container.querySelector('[data-testid="signal-toast-summary"]') as HTMLElement | null;
    expect(titleEl).not.toBeNull();
    expect(summaryEl).not.toBeNull();
    expect(titleEl!.style.overflowWrap).toBe('anywhere');
    expect(summaryEl!.style.overflowWrap).toBe('anywhere');

    // IME composing Escape must not dismiss standalone overlay
    fireEvent.keyDown(window, { key: 'Escape', isComposing: true });
    expect(onDismiss).not.toHaveBeenCalled();

    fireEvent.keyDown(window, { key: 'Escape', isComposing: false });
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it('hydrates pending alerts without flashing fallbackAlert on cold start and queues consecutive alerts (#490)', async () => {
    let resolvePending!: (alerts: Array<{
      id: string;
      category: 'TraderAction';
      severity: 'CriticalPhone';
      cooldown_key: string;
      title: string;
      summary: string;
      symbol: string | null;
      timestamp_ms: number;
    }>) => void;
    let syncCb: ((alerts: any[]) => void) | undefined;
    const dismissOverlay = vi.fn().mockResolvedValue(undefined);
    const getOverlayPendingAlerts = vi.fn().mockImplementation(
      () =>
        new Promise((resolve) => {
          resolvePending = resolve;
        }),
    );

    const coldAlert = {
      id: 'cold-1',
      category: 'TraderAction' as const,
      severity: 'CriticalPhone' as const,
      cooldown_key: 'cold:BTC',
      title: '冷启动首条真实告警 BTCUSDT',
      summary: '带单员开多 10 BTC',
      symbol: 'BTCUSDT',
      timestamp_ms: 1796426901000,
    };
    const secondAlert = {
      id: 'live-2',
      category: 'ShortTermElf' as const,
      severity: 'Important' as const,
      cooldown_key: 'live:ETH',
      title: '第二条排队告警 ETHUSDT',
      summary: 'ETH 1分钟急涨 3.2%',
      symbol: 'ETHUSDT',
      timestamp_ms: 1796426902000,
    };

    const bridge: BcmBridge = {
      ...defaultBridge,
      getOverlayTheme: vi.fn().mockResolvedValue('Dark'),
      getOverlayPendingAlerts,
      dismissOverlay,
      onAlertOverlaySync: vi.fn().mockImplementation(async (cb) => {
        syncCb = cb;
        return () => {};
      }),
    };

    const { queryByText, findByText, getByRole } = render(<AlertOverlayApp bridge={bridge} />);

    // While pending hydration is in flight, fallback placeholder must NOT flash
    expect(queryByText('置顶信号悬浮窗已就绪')).not.toBeInTheDocument();

    // Cold-start pending alert arrives via replay
    await act(async () => {
      resolvePending([coldAlert]);
    });

    expect(await findByText('冷启动首条真实告警 BTCUSDT')).toBeInTheDocument();
    expect(queryByText('置顶信号悬浮窗已就绪')).not.toBeInTheDocument();

    // Consecutive alert synced from Rust backend -> queued instead of overwriting unread first alert
    await waitFor(() => expect(syncCb).toBeDefined());
    act(() => {
      syncCb!([coldAlert, secondAlert]);
    });

    expect(await findByText(/还有 1 条/)).toBeInTheDocument();
    expect(queryByText('冷启动首条真实告警 BTCUSDT')).toBeInTheDocument();

    // Dismissing first notifies backend to remove cold-1 (renewing 6s timer) and advances to second
    fireEvent.click(getByRole('button', { name: '关闭提醒' }));
    expect(await findByText('第二条排队告警 ETHUSDT')).toBeInTheDocument();
    expect(dismissOverlay).toHaveBeenCalledWith('cold-1');

    // Backend 6s auto-hide clear event drops stale queued toast so future alert won't resurrect it
    act(() => {
      syncCb!([]);
    });
    expect(queryByText('第二条排队告警 ETHUSDT')).not.toBeInTheDocument();

    // Syncing new queue after clear shows only the fresh alert; final dismiss closes overlay
    act(() => {
      syncCb!([secondAlert]);
    });
    expect(await findByText('第二条排队告警 ETHUSDT')).toBeInTheDocument();
    fireEvent.click(getByRole('button', { name: '关闭提醒' }));
    await waitFor(() => expect(dismissOverlay).toHaveBeenLastCalledWith());
  });

  it('applies .num tabular-nums class to signal-toast-title and signal-toast-summary (#561)', () => {
    const { getByTestId } = render(
      <SignalToast
        event={{
          id: 'sig-561',
          category: 'TraderAction',
          severity: 'Important',
          cooldown_key: 'test:BTCUSDT',
          title: 'BTCUSDT 突破 102,450.00',
          summary: '24h 涨幅 +4.50%，成交额 12.3M USDT',
          symbol: 'BTCUSDT',
          timestamp_ms: 1796426900000,
        }}
      />,
    );

    expect(getByTestId('signal-toast-title')).toHaveClass('num');
    expect(getByTestId('signal-toast-summary')).toHaveClass('num');
  });
});
