import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import vm from 'node:vm';
import { afterEach, describe, expect, it } from 'vitest';
import { connectMainPage, getRenderedSummary, prepareScenarioPage } from './cdp.mjs';
import { probeSandboxBridge, resolveSandboxBridgeToken } from './sandbox-bridge.mjs';
import { executeScenarios } from '../run-scenarios.mjs';

const servers = [];

afterEach(async () => {
  while (servers.length > 0) {
    const srv = servers.pop();
    await new Promise((resolve) => srv.close(resolve));
  }
});

function startMockBridgeServer({ token = 'test-bridge-token', initialTheme = 'dark', hasSandboxBadge = true } = {}) {
  let theme = initialTheme;
  let width = 1440;
  let height = 900;
  let rootText = 'BCM Terminal 试用分身 合约 跟单交易';
  let consoleErrors = [];
  let pageErrors = [];
  let selectedPreset = 'RegimeAdaptive';
  let inputVal = '';
  const pngBytes = Buffer.from(
    '89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000a49444154789c63000100000500010d0a2db40000000049454e44ae426082',
    'hex',
  );

  // Minimal DOM shim evaluated inside Node vm to verify the real serialized scripts emitted by sandbox-bridge.mjs
  const createDomSandbox = () => {
    const makeEl = (tag, attrs = {}, text = '', children = []) => {
      const el = {
        tagName: tag.toUpperCase(),
        isConnected: true,
        innerText: text,
        textContent: text,
        value: attrs.value ?? '',
        type: attrs.type ?? '',
        children,
        attrs,
        getAttribute: (k) => (k in attrs ? attrs[k] : null),
        getBoundingClientRect: () => ({ x: 10, y: 20, left: 10, top: 20, width: 120, height: 32 }),
        scrollIntoView: () => {},
        focus: () => {},
        click: () => {
          if (attrs['aria-label'] === '切换主题') {
            theme = theme === 'dark' ? 'light' : 'dark';
          }
        },
        dispatchEvent: () => true,
        querySelector: () => null,
        querySelectorAll: () => [],
      };
      return el;
    };

    const badge = makeEl('span', { class: 'micro-badge' }, hasSandboxBadge ? '试用分身' : '');
    const themeBtn = makeEl('button', { 'aria-label': '切换主题' }, '主题');
    const presetSelect = makeEl('select', { 'aria-label': '主执行策略预设', value: selectedPreset });
    Object.defineProperty(presetSelect, 'value', {
      get: () => selectedPreset,
      set: (v) => {
        selectedPreset = v;
      },
    });
    const symbolInput = makeEl('input', { 'aria-label': '回测合约标的', value: inputVal });
    Object.defineProperty(symbolInput, 'value', {
      get: () => inputVal,
      set: (v) => {
        inputVal = v;
      },
    });
    const klineBadge = makeEl('span', {}, '500根实盘K线');
    const header = makeEl('header', { class: 'bn-header' }, '');
    const root = makeEl('div', { id: 'root' }, rootText, [themeBtn, presetSelect, symbolInput, klineBadge]);
    const allEls = [header, badge, themeBtn, presetSelect, symbolInput, klineBadge, root];

    const doc = {
      readyState: 'complete',
      title: 'BCM Terminal [试用分身]',
      body: {
        style: {},
        dispatchEvent: () => true,
      },
      activeElement: null,
      documentElement: {
        getAttribute: (k) => (k === 'data-theme' ? theme : null),
      },
      getElementById: (id) => (id === 'root' ? root : null),
      elementFromPoint: () => themeBtn,
      dispatchEvent: () => true,
      querySelector: (sel) => {
        if (sel === '.bn-header') return header;
        if (sel === '.bn-h-right .micro-badge') return badge;
        return null;
      },
      querySelectorAll: (sel) => {
        if (sel === '*') return allEls;
        if (sel.includes('select')) return [presetSelect];
        if (sel.includes('button')) return [themeBtn];
        if (sel.includes('input')) return [symbolInput];
        if (sel === '[aria-label]') return [themeBtn, presetSelect, symbolInput];
        if (sel === '.bn-h-right .micro-badge') return hasSandboxBadge ? [badge] : [];
        return [];
      },
    };

    const win = {
      location: { href: 'tauri://localhost' },
      innerWidth: width,
      innerHeight: height,
      scrollY: 0,
      scrollBy: (_x, y) => {
        win.scrollY += y;
      },
      scrollTo: (_x, y) => {
        win.scrollY = y;
      },
      dispatchEvent: () => true,
      getComputedStyle: () => ({
        display: 'block',
        visibility: 'visible',
        opacity: '1',
        backgroundColor: theme === 'dark' ? 'rgb(24, 26, 32)' : 'rgb(255, 255, 255)',
      }),
      Element: Object,
      Event: class Event {
        constructor(t) {
          this.type = t;
        }
      },
      KeyboardEvent: class KeyboardEvent {
        constructor(t) {
          this.type = t;
        }
      },
      MouseEvent: class MouseEvent {
        constructor(t) {
          this.type = t;
        }
      },
      PointerEvent: class PointerEvent {
        constructor(t) {
          this.type = t;
        }
      },
      HTMLInputElement: { prototype: Object.getOwnPropertyDescriptor(symbolInput, 'value') ? {} : {} },
      HTMLTextAreaElement: { prototype: {} },
      HTMLSelectElement: { prototype: {} },
      document: doc,
    };
    return { win, doc };
  };

  return new Promise((resolve) => {
    const server = http.createServer((req, res) => {
      if (req.headers.origin) {
        res.writeHead(403, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ ok: false, error: 'forbidden origin' }));
        return;
      }
      if (req.headers['x-bcm-bridge-token'] !== token) {
        res.writeHead(401, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ ok: false, error: 'unauthorized' }));
        return;
      }
      const chunks = [];
      req.on('data', (c) => chunks.push(c));
      req.on('end', async () => {
        const rawBody = Buffer.concat(chunks).toString('utf8');
        const urlPath = (req.url || '').split('?')[0];
        if (req.method === 'GET' && urlPath === '/health') {
          res.writeHead(200, { 'Content-Type': 'application/json' });
          res.end(
            JSON.stringify({
              ok: true,
              sandbox: true,
              profile: 'dogfood',
              version: '0.5.37',
              pid: 12345,
              platform: 'macos',
              windowReady: true,
              summary: {
                url: 'tauri://localhost',
                title: 'BCM Terminal [试用分身]',
                theme,
                bodyBg: 'rgb(24, 26, 32)',
                headerBg: 'rgb(24, 26, 32)',
                hasSandboxBadge,
                rootTextLength: rootText.length,
                preview: rootText.slice(0, 120),
              },
            }),
          );
          return;
        }
        if (req.method === 'POST' && urlPath === '/events') {
          const out = { consoleErrors: consoleErrors.splice(0), pageErrors: pageErrors.splice(0) };
          res.writeHead(200, { 'Content-Type': 'application/json' });
          res.end(JSON.stringify({ ok: true, events: out }));
          return;
        }
        if (req.method === 'POST' && urlPath === '/focus') {
          res.writeHead(200, { 'Content-Type': 'application/json' });
          res.end(JSON.stringify({ ok: true }));
          return;
        }
        if (req.method === 'POST' && urlPath === '/resize') {
          const parsed = JSON.parse(rawBody || '{}');
          width = Number(parsed.width);
          height = Number(parsed.height);
          res.writeHead(200, { 'Content-Type': 'application/json' });
          res.end(JSON.stringify({ ok: true, width, height }));
          return;
        }
        if (req.method === 'POST' && urlPath === '/screenshot') {
          res.writeHead(200, { 'Content-Type': 'image/png' });
          res.end(pngBytes);
          return;
        }
        if (req.method === 'POST' && urlPath === '/eval') {
          const parsed = JSON.parse(rawBody || '{}');
          const { win, doc } = createDomSandbox();
          const ctx = vm.createContext({
            ...win,
            window: win,
            document: doc,
            getComputedStyle: win.getComputedStyle,
            RegExp,
            Array,
            Object,
            String,
            Number,
            Boolean,
            JSON,
            Set,
            Error,
          });
          try {
            const val = await vm.runInContext(`(async () => {\n${parsed.script}\n})()`, ctx);
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ ok: true, value: val === undefined ? null : val, error: null }));
          } catch (err) {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ ok: false, value: null, error: String(err) }));
          }
          return;
        }
        res.writeHead(404);
        res.end();
      });
    });
    server.listen(0, '127.0.0.1', () => {
      servers.push(server);
      resolve({
        port: server.address().port,
        pushConsoleError: (text) => consoleErrors.push({ at: new Date().toISOString(), text }),
        getState: () => ({ theme, width, height, selectedPreset, inputVal }),
      });
    });
  });
}

describe('sandbox-bridge non-CDP driver (#497)', () => {
  it('resolves token from sandbox-instance-<port>.json and probes bridge health', async () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-bridge-tok-'));
    try {
      const runsDir = path.join(tmpDir, 'dogfood-runs');
      fs.mkdirSync(runsDir, { recursive: true });
      fs.writeFileSync(
        path.join(runsDir, 'sandbox-instance-19444.json'),
        JSON.stringify({ port: 19444, bridge_token: 'tok-from-file' }),
        'utf8',
      );
      expect(resolveSandboxBridgeToken(19444, '', tmpDir)).toBe('tok-from-file');

      const srv = await startMockBridgeServer({ token: 'tok-from-file' });
      expect(await probeSandboxBridge(srv.port, { token: 'wrong-token' })).toBeNull();
      const okProbe = await probeSandboxBridge(srv.port, { token: 'tok-from-file', includeDom: true });
      expect(okProbe?.ok).toBe(true);
      expect(okProbe?.summary?.hasSandboxBadge).toBe(true);
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('connects via connectMainPage fallback, drives locators, resizes viewport, and captures PNG screenshots', async () => {
    const srv = await startMockBridgeServer({ token: 'tok-e2e-123' });
    const tmpOut = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-bridge-run-'));
    try {
      const { browser, page } = await connectMainPage(srv.port, 5000, { token: 'tok-e2e-123' });
      expect(page.isSandboxBridge).toBe(true);
      expect(browser.isConnected()).toBe(true);

      const summary = await getRenderedSummary(page);
      expect(summary.hasSandboxBadge).toBe(true);
      expect(summary.rootTextLength).toBeGreaterThan(0);

      await prepareScenarioPage(page);
      await page.setViewportSize({ width: 390, height: 844 });
      expect(srv.getState().width).toBe(390);
      expect(srv.getState().height).toBe(844);

      await page.getByRole('button', { name: '切换主题', exact: true }).click();
      expect(srv.getState().theme).toBe('light');

      await page.getByLabel('回测合约标的').fill('ETHUSDT');
      expect(srv.getState().inputVal).toBe('ETHUSDT');

      await page.getByLabel('主执行策略预设').selectOption('EventDrivenAoying');
      expect(srv.getState().selectedPreset).toBe('EventDrivenAoying');

      const klineText = await page.locator('text=/\\d+根实盘K线/').first().innerText();
      expect(klineText).toBe('500根实盘K线');

      // Verify Playwright-compatible .or() combinator resolves fallback locator branches cleanly
      const orText = await page
        .locator('text=/不存在的占位文案/')
        .or(page.locator('text=/\\d+根实盘K线/'))
        .first()
        .innerText();
      expect(orText).toBe('500根实盘K线');

      const report = await executeScenarios({
        browser,
        page,
        scenarios: [
          {
            name: 'bridge-smoke',
            file: '00-bridge.mjs',
            run: async (p, ctx) => {
              const shot = await ctx.screenshot('bridge-ok');
              expect(fs.existsSync(shot)).toBe(true);
              expect(fs.readFileSync(shot).subarray(0, 4).toString('hex')).toBe('89504e47');
              return { theme: srv.getState().theme };
            },
          },
        ],
        screenshotsDir: path.join(tmpOut, 'screenshots'),
        version: 'v0.5.37',
        runId: 'test-bridge',
      });
      expect(report.status).toBe('passed');
      expect(report.scenarios[0].status).toBe('passed');

      // Also verify console.error captured via /events fails scenarios cleanly (no silent pass)
      const consoleErrors = [];
      page.on('console', (msg) => {
        if (msg.type() === 'error') consoleErrors.push({ text: msg.text() });
      });
      const failReport = await executeScenarios({
        browser,
        page,
        currentConsoleErrors: consoleErrors,
        scenarios: [
          {
            name: 'bridge-console-fail',
            file: '01-fail.mjs',
            run: async () => {
              srv.pushConsoleError('Content Security Policy violation in WKWebView');
              await page.drainEvents();
              return {};
            },
          },
        ],
        screenshotsDir: path.join(tmpOut, 'screenshots'),
        version: 'v0.5.37',
        runId: 'test-bridge-err',
      });
      expect(failReport.status).toBe('failed');
      expect(failReport.scenarios[0].error).toContain('Content Security Policy');

      await browser.close();
      expect(browser.isConnected()).toBe(false);
    } finally {
      fs.rmSync(tmpOut, { recursive: true, force: true });
    }
  });
});
