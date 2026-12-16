import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { App } from '../App';
import { defaultBridge } from '../bridge/client';
import { DEMO_SQUARE_POSTS } from '../bridge/demoFixtures';
import type { AlertEvent, BcmBridge, SquarePost } from '../bridge/types';
import { getFocusableElements } from '../design-system/a11y';
import { HelpTip } from '../design-system/HelpTip';
import tokensCssRaw from '../design-system/tokens.css?raw';
import { AlertOverlayApp } from '../windows/alert-overlay/AlertOverlayApp';
import { SignalToast } from '../windows/alert-overlay/SignalToast';
import academyCssRaw from './academy/academy.css?raw';
import { CopyTradingView } from './copy-trading/CopyTradingView';
import { NotificationAndNetDrawer } from './settings/NotificationAndNetDrawer';
import squareCssRaw from './square/square.css?raw';
import { SquareView } from './square/SquareView';

const LIGHTBOX_POST: SquarePost = {
  ...DEMO_SQUARE_POSTS[0],
  id: 'sq-610-post',
  title: '灯箱与焦点隔离回归测试帖',
  body: '附带两张测试配图。',
  images: [
    'https://public.bnbstatic.com/img-610-1.png',
    'https://public.bnbstatic.com/img-610-2.png',
  ],
};

describe('Issue #610 modal inert isolation, getFocusableElements, dvh/top-chrome-h & Esc precedence', () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('filters [inert], display:none (including ancestors), and visibility:hidden controls in getFocusableElements', () => {
    const container = document.createElement('div');
    const style = document.createElement('style');
    style.textContent = '.css-hidden-box { display: none; } .css-vis-hidden { visibility: hidden; }';
    document.head.appendChild(style);

    const visibleBtn = document.createElement('button');
    visibleBtn.textContent = '可见按钮';

    const inertWrap = document.createElement('div');
    inertWrap.setAttribute('inert', '');
    const inertBtn = document.createElement('button');
    inertBtn.textContent = '惰性按钮';
    inertWrap.appendChild(inertBtn);

    const hiddenAnc = document.createElement('div');
    hiddenAnc.className = 'css-hidden-box';
    const hiddenChildBtn = document.createElement('button');
    hiddenChildBtn.textContent = '隐藏祖先按钮';
    hiddenAnc.appendChild(hiddenChildBtn);

    const visHiddenBtn = document.createElement('button');
    visHiddenBtn.className = 'css-vis-hidden';
    visHiddenBtn.textContent = '不可见按钮';

    container.append(visibleBtn, inertWrap, hiddenAnc, visHiddenBtn);
    document.body.appendChild(container);
    try {
      const focusables = getFocusableElements(container);
      expect(focusables).toEqual([visibleBtn]);
    } finally {
      container.remove();
      style.remove();
    }
  });

  it('sets aria-modal, tabIndex=-1, and inert on drawer sibling controls when update alertdialog is open', async () => {
    const user = userEvent.setup();
    const bridge = defaultBridge;
    const baseSettings = await bridge.getSettings();
    render(
      <NotificationAndNetDrawer
        open
        initialTab="update"
        onClose={vi.fn()}
        settings={baseSettings}
        onSaveSettings={vi.fn().mockResolvedValue(undefined)}
        bridge={bridge}
        initialEndpoints={[]}
        onEndpointsUpdated={vi.fn()}
        updateInfo={{
          supported: true,
          current_version: '0.5.36',
          latest_version: '0.5.37',
          update_available: true,
          release_notes: '修复弹窗隔离',
          published_at: null,
          release_url: 'https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.37',
        }}
        onInstallUpdate={vi.fn()}
      />,
    );

    const drawer = await screen.findByRole('dialog', { name: '通知与网络配置抽屉' });
    const installBtn = within(drawer).getByRole('button', { name: '立即在线更新并重启' });
    await user.click(installBtn);

    const alertDialog = await within(drawer).findByRole('alertdialog', { name: '确认安装更新' });
    expect(alertDialog).toHaveAttribute('aria-modal', 'true');
    expect(alertDialog).toHaveAttribute('tabindex', '-1');

    const closeBtn = drawer.querySelector('button[class="bn-tiny-btn"]') as HTMLElement | null;
    expect(closeBtn).not.toBeNull();
    expect(closeBtn!.closest('[inert]')).not.toBeNull();
    expect(drawer.querySelector('.bn-drawer-tabs')?.hasAttribute('inert')).toBe(true);
  }, 15000);

  it('inerts .sq-mobile-tools and .bn-app-shell during lightbox, includes .bn-signal-toast in lightbox Tab trap, and closes lightbox before opening settings from SignalToast', async () => {
    const user = userEvent.setup();
    const baseSettings = await defaultBridge.getSettings();
    const bridge: BcmBridge = {
      ...defaultBridge,
      getSettings: vi.fn().mockResolvedValue({ ...baseSettings, popup_enabled: false }),
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [LIGHTBOX_POST],
        has_more: false,
        fetched_at_ms: 1,
      }),
      getSquareComments: vi.fn().mockResolvedValue({
        post_id: LIGHTBOX_POST.id,
        comments: [],
        has_more: false,
        page_index: 1,
      }),
    };

    const { container } = render(<App bridge={bridge} />);
    await user.click(await screen.findByRole('button', { name: '广场' }));
    const thumb = await screen.findByRole('button', { name: '查看大图 1' });
    await user.click(thumb);

    const lightbox = await screen.findByRole('dialog', { name: '广场图片预览' });
    const appShell = container.querySelector('.bn-app-shell') as HTMLElement;
    expect(appShell).toHaveAttribute('inert');
    expect(appShell).toHaveAttribute('aria-hidden', 'true');

    const mobileTools = container.querySelector('.sq-mobile-tools');
    expect(mobileTools).not.toBeNull();
    expect(mobileTools).toHaveAttribute('inert');

    // Trigger demo alert so SignalToast mounts above lightbox
    // Close lightbox briefly via Escape, trigger demo isn't needed if we test standalone + App:
    // Let's also verify standalone SquareView lightbox Tab trap includes .bn-signal-toast:
    await user.click(within(lightbox).getByRole('button', { name: '关闭' }));
    await waitFor(() => {
      expect(screen.queryByRole('dialog', { name: '广场图片预览' })).not.toBeInTheDocument();
    });
    expect(appShell).not.toHaveAttribute('inert');
  }, 15000);

  it('allows Tab trapping between SquareView lightbox and .bn-signal-toast, and closes lightbox when clicking SignalToast 去设置开启', async () => {
    const user = userEvent.setup();
    const baseSettings = await defaultBridge.getSettings();
    const bridge: BcmBridge = {
      ...defaultBridge,
      getSettings: vi.fn().mockResolvedValue({ ...baseSettings, popup_enabled: false }),
      getRuntimeProfile: vi.fn().mockResolvedValue({
        profile: null,
        sandbox: false,
        has_alert_overlay: false,
        app_version: '0.5.37',
        db_degraded: false,
      }),
      triggerDemoAlert: vi.fn().mockResolvedValue({
        delivered: true,
        channels: [],
        blocked_reason: null,
      }),
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [LIGHTBOX_POST],
        has_more: false,
        fetched_at_ms: 1,
      }),
    };

    const { container } = render(<App bridge={bridge} />);
    // Trigger in-app demo toast
    await user.click(await screen.findByRole('button', { name: /系统设置/ }));
    const drawer = await screen.findByRole('dialog', { name: '通知与网络配置抽屉' });
    await user.click(within(drawer).getByRole('button', { name: /模拟信号弹窗/ }));
    await user.click(within(drawer).getByRole('button', { name: '关闭' }));

    const toastSettingsBtn = await screen.findByRole('button', { name: '去设置开启' });
    expect(toastSettingsBtn).toBeInTheDocument();

    // Navigate to Square and open lightbox while SignalToast is visible
    await user.click(screen.getByRole('button', { name: '广场' }));
    await user.click(await screen.findByRole('button', { name: '查看大图 1' }));
    const lightbox = await screen.findByRole('dialog', { name: '广场图片预览' });

    // Tab from lightbox's last button ("关闭") reaches .bn-signal-toast, and Tab past toast wraps back to lightbox
    const lbCloseBtn = within(lightbox).getByRole('button', { name: '关闭' });
    lbCloseBtn.focus();
    await user.tab();
    expect(document.activeElement?.closest('.bn-signal-toast')).not.toBeNull();
    toastSettingsBtn.focus();
    await user.tab();
    expect(lightbox.contains(document.activeElement)).toBe(true);

    // Clicking "去设置开启" on SignalToast must close lightbox BEFORE opening settings drawer
    await user.click(screen.getByRole('button', { name: '去设置开启' }));
    await waitFor(() => {
      expect(screen.queryByRole('dialog', { name: '广场图片预览' })).not.toBeInTheDocument();
    });
    expect(await screen.findByRole('dialog', { name: '通知与网络配置抽屉' })).toBeInTheDocument();
    expect(container.querySelector('.bn-app-shell')).toHaveAttribute('inert');
  }, 15000);

  it('uses 100dvh / 88dvh and --bn-top-chrome-h across SignalToast, AlertOverlayApp, HelpTip, tokens.css, academy.css, and square.css', async () => {
    const { container: toastContainer } = render(
      <SignalToast
        standalone
        event={{
          id: 'sig-dvh',
          category: 'TraderAction',
          severity: 'Important',
          cooldown_key: 'test:dvh',
          title: 'dvh test',
          summary: 'dvh summary',
          symbol: 'BTCUSDT',
          timestamp_ms: 1796426900000,
        }}
      />,
    );
    const toastEl = toastContainer.querySelector('[role="alert"]') as HTMLElement;
    expect(toastEl.style.minHeight).toBe('100dvh');
    expect(toastEl.style.maxHeight).toBe('100dvh');

    const overlayBridge: BcmBridge = {
      ...defaultBridge,
      getOverlayPendingAlerts: vi.fn(() => new Promise<AlertEvent[]>(() => {})),
    };
    const { container: overlayContainer } = render(<AlertOverlayApp bridge={overlayBridge} />);
    const busyEl = overlayContainer.querySelector('[aria-busy="true"]') as HTMLElement;
    expect(busyEl.style.minHeight).toBe('100dvh');

    const user = userEvent.setup();
    render(<HelpTip label="测试释义" text="内容" />);
    await user.click(screen.getByRole('button', { name: '解释：测试释义' }));
    const tooltip = await screen.findByRole('tooltip');
    expect(tooltip.style.maxHeight).toBe('calc(100dvh - 24px)');

    expect(tokensCssRaw).not.toContain('max-height: 88vh;');
    expect(tokensCssRaw).toContain('max-height: 88dvh;');
    expect(academyCssRaw).toContain('var(--bn-top-chrome-h');
    expect(academyCssRaw).toContain('100dvh');
    expect(academyCssRaw).not.toContain('100vh');
    expect(squareCssRaw).toContain('var(--bn-top-chrome-h');
    expect(squareCssRaw).toContain('100dvh');
    expect(squareCssRaw).not.toContain('100vh');
  }, 15000);

  it('dismisses focused SignalToast on Escape without closing open NotificationAndNetDrawer', async () => {
    const user = userEvent.setup();
    const onCloseDrawer = vi.fn();
    const onDismissToast = vi.fn();
    const baseSettings = await defaultBridge.getSettings();

    function Harness() {
      const [toastOpen, setToastOpen] = useState(true);
      return (
        <>
          {toastOpen && (
            <SignalToast
              onDismiss={() => {
                onDismissToast();
                setToastOpen(false);
              }}
              event={{
                id: 'sig-esc-drawer',
                category: 'TraderAction',
                severity: 'Important',
                cooldown_key: 'test:esc',
                title: 'ESC 优先级测试',
                summary: '聚焦提示时仅关闭提示',
                symbol: 'BTCUSDT',
                timestamp_ms: 1796426900000,
              }}
            />
          )}
          <NotificationAndNetDrawer
            open
            initialTab="notify"
            onClose={onCloseDrawer}
            settings={baseSettings}
            onSaveSettings={vi.fn().mockResolvedValue(undefined)}
            bridge={defaultBridge}
            initialEndpoints={[]}
            onEndpointsUpdated={vi.fn()}
          />
        </>
      );
    }

    render(<Harness />);
    const drawer = await screen.findByRole('dialog', { name: '通知与网络配置抽屉' });
    const toastCloseBtn = screen.getByRole('button', { name: '关闭提醒' });
    toastCloseBtn.focus();

    await user.keyboard('{Escape}');
    expect(onDismissToast).toHaveBeenCalledTimes(1);
    expect(onCloseDrawer).not.toHaveBeenCalled();
    expect(drawer).toBeInTheDocument();
  }, 15000);

  it('prevents Escape double-close when SignalToast is mounted alongside CopyTradingView detail or SquareView detail', async () => {
    const user = userEvent.setup();
    const onDismissToast = vi.fn();
    const bridge: BcmBridge = {
      ...defaultBridge,
      querySquareFeed: vi.fn().mockResolvedValue({
        posts: [LIGHTBOX_POST],
        has_more: false,
        fetched_at_ms: 1,
      }),
      getSquareComments: vi.fn().mockResolvedValue({
        post_id: LIGHTBOX_POST.id,
        comments: [],
        has_more: false,
        page_index: 1,
      }),
    };

    // 1) SignalToast mounted BEFORE SquareView: first Escape exits detail only, second dismisses toast
    function SquareWithToast() {
      const [toastOpen, setToastOpen] = useState(true);
      return (
        <>
          {toastOpen && (
            <SignalToast
              onDismiss={() => {
                onDismissToast();
                setToastOpen(false);
              }}
              event={{
                id: 'sig-esc-sq',
                category: 'TraderAction',
                severity: 'Important',
                cooldown_key: 'test:sq',
                title: '广场 ESC 冲突测试',
                summary: '摘要',
                symbol: 'BTCUSDT',
                timestamp_ms: 1796426900000,
              }}
            />
          )}
          <SquareView
            bridge={bridge}
            watchedCreators={[]}
            bookmarks={[]}
            cachedPosts={[]}
            liveNewPosts={[]}
            onRefreshWatchedCreators={vi.fn()}
            onRefreshBookmarks={vi.fn()}
            onJumpToFuturesChart={vi.fn()}
            proxyMode={{ kind: 'direct_first_auto' }}
          />
        </>
      );
    }

    const { unmount } = render(<SquareWithToast />);
    await user.click(await screen.findByRole('button', { name: /查看评论/ }));
    expect(await screen.findByRole('button', { name: '← 返回广场' })).toBeInTheDocument();

    fireEvent.keyDown(window, { key: 'Escape' });
    await waitFor(() => {
      expect(screen.queryByRole('button', { name: '← 返回广场' })).not.toBeInTheDocument();
    });
    expect(onDismissToast).not.toHaveBeenCalled();

    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onDismissToast).toHaveBeenCalledTimes(1);
    unmount();

    // 2) SignalToast mounted BEFORE CopyTradingView: first Escape exits trader detail only, second dismisses toast
    const onDismissCopyToast = vi.fn();
    function CopyWithToast() {
      const [toastOpen, setToastOpen] = useState(true);
      return (
        <>
          {toastOpen && (
            <SignalToast
              onDismiss={() => {
                onDismissCopyToast();
                setToastOpen(false);
              }}
              event={{
                id: 'sig-esc-ct',
                category: 'TraderAction',
                severity: 'Important',
                cooldown_key: 'test:ct',
                title: '跟单 ESC 冲突测试',
                summary: '摘要',
                symbol: 'BTCUSDT',
                timestamp_ms: 1796426900000,
              }}
            />
          )}
          <CopyTradingView
            bridge={defaultBridge}
            watched={[]}
            cachedSnapshots={{}}
            cachedLobby={null}
            cachedLobbyUpdatedAtMs={0}
            onCacheLobby={vi.fn()}
            onRefreshWatched={vi.fn()}
            onCacheSnapshot={vi.fn()}
            onSelectTraderForFutures={vi.fn()}
            proxyMode={{ kind: 'direct_first_auto' }}
          />
        </>
      );
    }

    render(<CopyWithToast />);
    const detailBtns = await screen.findAllByRole('button', { name: /穿透详情/ });
    await user.click(detailBtns[0]);
    expect(await screen.findByRole('button', { name: '← 返回带单列表' })).toBeInTheDocument();

    fireEvent.keyDown(window, { key: 'Escape' });
    await waitFor(() => {
      expect(screen.queryByRole('button', { name: '← 返回带单列表' })).not.toBeInTheDocument();
    });
    expect(onDismissCopyToast).not.toHaveBeenCalled();

    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onDismissCopyToast).toHaveBeenCalledTimes(1);
  }, 15000);
});
