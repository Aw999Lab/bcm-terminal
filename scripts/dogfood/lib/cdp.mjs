import { chromium } from 'playwright-core';
import { connectBridgePage, probeSandboxBridge } from './sandbox-bridge.mjs';

export async function connectMainPage(port = 9333, timeoutMs = 15000, options = {}) {
  const endpoint = `http://127.0.0.1:${port}`;
  const deadline = Date.now() + timeoutMs;
  const onPageAttached =
    typeof options === 'function' ? options : options?.onPageAttached;
  let lastErr = null;

  while (Date.now() < deadline) {
    try {
      const bridgeProbe = await probeSandboxBridge(port, {
        token: options?.token || '',
        timeoutMs: 1200,
        includeDom: true,
      });
      if (bridgeProbe && bridgeProbe.windowReady && bridgeProbe.summary?.rootTextLength > 0) {
        return await connectBridgePage(port, Math.max(2000, deadline - Date.now()), options);
      }
    } catch (err) {
      lastErr = err;
    }

    try {
      const browser = await chromium.connectOverCDP(endpoint, { timeout: 5000 });
      const pages = browser.contexts().flatMap((ctx) => ctx.pages());
      const mainPage =
        pages.find((p) => {
          const u = p.url();
          return !u.includes('#alert-overlay') && (u.includes('localhost') || u.includes('tauri') || u.includes('index.html'));
        }) || pages.find((p) => !p.url().includes('#alert-overlay'));

      if (mainPage) {
        if (typeof onPageAttached === 'function') {
          onPageAttached(mainPage);
        }
        await mainPage.bringToFront().catch(() => { /* best-effort window focus during CDP attach */ });
        await mainPage.waitForLoadState('domcontentloaded', { timeout: 5000 }).catch(() => { /* best-effort load wait during CDP attach */ });
        const hasRoot = await mainPage
          .evaluate(() => {
            const root = document.getElementById('root');
            return Boolean(root && root.innerText && root.innerText.trim().length > 0);
          })
          .catch(() => false);
        if (hasRoot) {
          return { browser, page: mainPage };
        }
      }
      await browser.close().catch(() => { /* best-effort close before retry */ });
    } catch (err) {
      lastErr = err;
    }
    await new Promise((r) => setTimeout(r, 500));
  }

  throw new Error(
    `Failed to attach to WebView2 main page over CDP (${endpoint}) within ${timeoutMs}ms: ${lastErr ? String(lastErr) : 'main page #root empty or not found'}`,
  );
}

export const DEFAULT_DESKTOP_VIEWPORT = { width: 1440, height: 900 };
export const MOBILE_VIEWPORT = { width: 390, height: 844, mobile: true };

// Keep CDP sessions alive per page because detaching a CDPSession reverts
// session-scoped Emulation.setDeviceMetricsOverride in Chromium/WebView2.
const desktopViewportSessions = new WeakMap();

function firstLocator(loc) {
  return loc && typeof loc.first === 'function' ? loc.first() : loc;
}

async function isLocatorVisible(loc) {
  const target = firstLocator(loc);
  return Boolean(
    target && typeof target.isVisible === 'function' && (await target.isVisible().catch(() => false)),
  );
}

async function pressEscape(page) {
  if (page?.keyboard && typeof page.keyboard.press === 'function') {
    await page.keyboard.press('Escape').catch(() => { /* best-effort dismiss popover */ });
  }
}

async function getOrCreateViewportCdpSession(page) {
  const cached = desktopViewportSessions.get(page);
  if (cached) return cached;
  if (typeof page.context !== 'function') return null;
  const ctx = page.context();
  if (!ctx || typeof ctx.newCDPSession !== 'function') return null;
  const cdp = await ctx.newCDPSession(page);
  desktopViewportSessions.set(page, cdp);
  if (typeof page.once === 'function') {
    page.once('close', () => {
      desktopViewportSessions.delete(page);
      if (typeof cdp.detach === 'function') {
        cdp.detach().catch(() => { /* best-effort CDP detach on page close */ });
      }
    });
  }
  return cdp;
}

export async function setScenarioViewport(
  page,
  { width, height, mobile = false } = DEFAULT_DESKTOP_VIEWPORT,
) {
  let cdp = null;
  let applied = false;
  let lastErr = null;
  try {
    cdp = await getOrCreateViewportCdpSession(page);
    if (cdp) {
      await cdp.send('Emulation.clearDeviceMetricsOverride').catch(() => { /* ignore if no active override */ });
      await cdp.send('Emulation.setDeviceMetricsOverride', {
        width,
        height,
        deviceScaleFactor: 1,
        mobile: Boolean(mobile),
      });
      applied = true;
    }
  } catch (err) {
    lastErr = err;
    desktopViewportSessions.delete(page);
    if (cdp && typeof cdp.detach === 'function') {
      await cdp.detach().catch(() => { /* best-effort CDP detach after failure */ });
    }
  }

  if (!applied && typeof page.setViewportSize === 'function') {
    try {
      await page.setViewportSize({ width, height });
      applied = true;
    } catch (err) {
      lastErr = err;
    }
  }

  return { applied, lastErr };
}

async function restoreDesktopViewport(page) {
  const { applied, lastErr } = await setScenarioViewport(page, {
    ...DEFAULT_DESKTOP_VIEWPORT,
    mobile: false,
  });

  if (!applied && lastErr !== null) {
    throw new Error(
      `Failed to restore desktop viewport (${DEFAULT_DESKTOP_VIEWPORT.width}x${DEFAULT_DESKTOP_VIEWPORT.height}): ${String(lastErr)}`,
    );
  }

  if (applied && typeof page.evaluate === 'function') {
    let width = await page
      .evaluate(() => (typeof window !== 'undefined' ? window.innerWidth : undefined))
      .catch(() => undefined);
    if (typeof width === 'number' && width < 1200) {
      if (typeof page.setViewportSize === 'function') {
        await page.setViewportSize(DEFAULT_DESKTOP_VIEWPORT).catch(() => { /* best-effort fallback before explicit width assertion */ });
        width = await page
          .evaluate(() => (typeof window !== 'undefined' ? window.innerWidth : undefined))
          .catch(() => width);
      }
      if (typeof width === 'number' && width < 1200) {
        throw new Error(
          `Desktop viewport restoration check failed: expected innerWidth >= 1200, got ${width}`,
        );
      }
    }
  }
}

async function dismissDialogContainer(page, containerLoc) {
  const container = firstLocator(containerLoc);
  if (!(await isLocatorVisible(container))) return;
  const closeBtn =
    typeof container.getByRole === 'function'
      ? firstLocator(container.getByRole('button', { name: '关闭', exact: true }))
      : null;
  if (await isLocatorVisible(closeBtn)) {
    await closeBtn.click({ timeout: 5000 }).catch((err) => {
      console.warn(`[cdp] Failed to click dialog close button: ${err instanceof Error ? err.message : String(err)}`);
    });
  } else {
    await pressEscape(page);
  }
}

export async function prepareScenarioPage(page) {
  if (!page || (typeof page.isClosed === 'function' && page.isClosed())) return;
  await page.bringToFront().catch(() => { /* best-effort window focus before scenario */ });
  await restoreDesktopViewport(page);

  if (typeof page.locator === 'function') {
    const lightboxClose = firstLocator(page.locator('.sq-lightbox-backdrop button', { hasText: '关闭' }));
    const lightboxBackdrop = firstLocator(page.locator('.sq-lightbox-backdrop'));
    if (await isLocatorVisible(lightboxClose)) {
      await lightboxClose.click({ timeout: 5000 }).catch((err) => {
        console.warn(`[cdp] Failed to click lightbox close button: ${err instanceof Error ? err.message : String(err)}`);
      });
    } else if (await isLocatorVisible(lightboxBackdrop)) {
      await pressEscape(page);
    }

    await dismissDialogContainer(page, page.locator('aside[aria-label="通知与网络配置抽屉"]'));
    await dismissDialogContainer(page, page.locator('[role="dialog"]:visible, [aria-modal="true"]:visible'));
  }

  // Fallback Escape clears residual popovers, tooltips, or search input focus
  await pressEscape(page);

  if (typeof page.evaluate === 'function') {
    await page
      .evaluate(() => {
        if (typeof window !== 'undefined' && typeof window.scrollTo === 'function') {
          window.scrollTo(0, 0);
        }
      })
      .catch(() => { /* best-effort scroll reset */ });
  }
}

export async function getRenderedSummary(page) {
  return page.evaluate(() => {
    const root = document.getElementById('root');
    const text = root ? root.innerText.trim() : '';
    const theme = document.documentElement.getAttribute('data-theme') || 'dark';
    const bg = getComputedStyle(document.body).backgroundColor;
    const headerBg = document.querySelector('.bn-header')
      ? getComputedStyle(document.querySelector('.bn-header')).backgroundColor
      : '';
    const hasSandboxBadge = Boolean(
      Array.from(document.querySelectorAll('.bn-h-right .micro-badge')).find(
        (el) => el.textContent?.trim() === '试用分身',
      ),
    );
    return {
      url: window.location.href,
      title: document.title,
      theme,
      bodyBg: bg,
      headerBg,
      hasSandboxBadge,
      rootTextLength: text.length,
      preview: text.slice(0, 120),
    };
  });
}
