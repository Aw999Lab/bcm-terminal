import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { describe, expect, it, vi } from 'vitest';

describe('dogfood scenario runner disconnect handling', () => {
  it('stops executing remaining scenarios once the CDP browser connection drops', async () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-run-scenarios-'));
    try {
      const screenshotsDir = path.join(tmpDir, 'screenshots');
      fs.mkdirSync(screenshotsDir, { recursive: true });

      let connected = true;
      let neverRunCalled = false;
      const bringToFront = vi.fn(async () => {});
      const screenshot = vi.fn(async () => {
        throw new Error('Target page, context or browser has been closed');
      });
      const fakePage = {
        __drop: async () => {
          connected = false;
        },
        isClosed: () => !connected,
        url: () => 'http://tauri.localhost/',
        locator: () => ({ isVisible: async () => false }),
        evaluate: async () => ({}),
        bringToFront,
        screenshot,
        keyboard: { press: async () => {} },
      };
      const fakeBrowser = {
        isConnected: () => connected,
      };

      const { executeScenarios, isBrowserConnectionLost } = await import('./run-scenarios.mjs');
      expect(typeof executeScenarios).toBe('function');
      expect(isBrowserConnectionLost(null, { isConnected: () => true }, { isClosed: () => true })).toBe(true);

      const report = await executeScenarios({
        browser: fakeBrowser,
        page: fakePage,
        scenarios: [
          { file: '01-first.mjs', name: 'first', run: async () => ({ ok: true }) },
          {
            file: '02-crash.mjs',
            name: 'crash',
            run: async (p) => {
              await p.__drop();
              throw new Error('page.waitForTimeout: Target page, context or browser has been closed');
            },
          },
          {
            file: '03-never-run.mjs',
            name: 'never-run',
            run: async () => {
              neverRunCalled = true;
              throw new Error('should not run after browser closed');
            },
          },
        ],
        screenshotsDir,
        version: 'v0.4.7',
        runId: 'test-run',
      });

      expect(neverRunCalled).toBe(false);
      expect(report.status).toBe('failed');
      expect(report.scenarios.map((s) => s.name)).toEqual(['first', 'crash']);
      // Must not attempt bringToFront/screenshot on an already-closed page after scenario failure (#410)
      expect(screenshot).toHaveBeenCalledTimes(0);
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('ignores *.test.mjs files when scanning scenariosDir', async () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-scan-scenarios-'));
    try {
      const scenariosDir = path.join(tmpDir, 'scenarios');
      fs.mkdirSync(scenariosDir, { recursive: true });

      fs.writeFileSync(
        path.join(scenariosDir, '01-real.mjs'),
        "export const name = 'real-scenario';\nexport async function run() { return { ok: true }; }\n",
        'utf8',
      );
      fs.writeFileSync(
        path.join(scenariosDir, '01-real.test.mjs'),
        "throw new Error('test file must never be imported by scenario runner');\n",
        'utf8',
      );

      const { listScenarioFiles } = await import('./run-scenarios.mjs');
      const entries = listScenarioFiles(scenariosDir);

      expect(entries.map((e) => e.file)).toEqual(['01-real.mjs']);
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('fails scenario and overall report when CSP violation or undeclared console.error occurs (#350)', async () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-csp-console-'));
    try {
      const screenshotsDir = path.join(tmpDir, 'screenshots');
      fs.mkdirSync(screenshotsDir, { recursive: true });

      const fakePage = {
        url: () => 'http://tauri.localhost/',
        locator: () => ({ isVisible: async () => false }),
        evaluate: async () => ({}),
        bringToFront: async () => {},
        screenshot: async () => {},
        keyboard: { press: async () => {} },
      };
      const fakeBrowser = { isConnected: () => true };
      const currentConsoleErrors = [];
      const currentPageErrors = [];

      const { executeScenarios } = await import('./run-scenarios.mjs');
      const report = await executeScenarios({
        browser: fakeBrowser,
        page: fakePage,
        scenarios: [
          {
            file: '02-copy-trading.mjs',
            name: 'copy-trading',
            run: async () => {
              currentConsoleErrors.push({
                at: '2026-12-10T07:19:11.460Z',
                text: "Loading the image 'https://public-1306379396.file.myqcloud.com/image/pgc/202508/a.png' violates the following Content Security Policy directive: \"img-src 'self'\". The action has been blocked.",
              });
              return { ok: true };
            },
          },
          {
            file: '05-academy.mjs',
            name: 'academy',
            run: async () => ({ ok: true }),
          },
        ],
        screenshotsDir,
        version: 'v0.5.21',
        runId: 'csp-red-check',
        currentConsoleErrors,
        currentPageErrors,
      });

      expect(report.status).toBe('failed');
      expect(report.scenarios[0].status).toBe('failed');
      expect(report.scenarios[0].error).toMatch(/Content Security Policy/i);
      expect(report.scenarios[0].consoleErrors).toHaveLength(1);
      expect(report.scenarios[1].status).toBe('passed');
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('supports declared non-CSP consoleError exemptions while never exempting CSP violations (#350)', async () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-console-allow-'));
    try {
      const screenshotsDir = path.join(tmpDir, 'screenshots');
      fs.mkdirSync(screenshotsDir, { recursive: true });

      const fakePage = {
        url: () => 'http://tauri.localhost/',
        locator: () => ({ isVisible: async () => false }),
        evaluate: async () => ({}),
        bringToFront: async () => {},
        screenshot: async () => {},
        keyboard: { press: async () => {} },
      };
      const fakeBrowser = { isConnected: () => true };
      const currentConsoleErrors = [];

      const { executeScenarios } = await import('./run-scenarios.mjs');
      const report = await executeScenarios({
        browser: fakeBrowser,
        page: fakePage,
        scenarios: [
          {
            file: '01-benign.mjs',
            name: 'benign-exempt',
            allowedConsoleErrorPatterns: [/^benign-transient-warning$/],
            run: async () => {
              currentConsoleErrors.push({ at: '2026-12-10T07:19:11.000Z', text: 'benign-transient-warning' });
              return { ok: true };
            },
          },
          {
            file: '02-csp-not-exempt.mjs',
            name: 'csp-never-exempt',
            allowedConsoleErrorPatterns: [/Content Security Policy/i],
            run: async () => {
              currentConsoleErrors.push({
                at: '2026-12-10T07:19:12.000Z',
                text: 'Refused to load image because it violates the following Content Security Policy directive',
              });
              return { ok: true };
            },
          },
        ],
        screenshotsDir,
        version: 'v0.5.21',
        runId: 'console-exempt-check',
        currentConsoleErrors,
        currentPageErrors: [],
      });

      expect(report.scenarios[0].status).toBe('passed');
      expect(report.scenarios[1].status).toBe('failed');
      expect(report.status).toBe('failed');
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('keeps run passed when all scenarios only emit declared non-CSP exemptions and fails on pre-scenario CSP errors (#350)', async () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-startup-csp-'));
    try {
      const screenshotsDir = path.join(tmpDir, 'screenshots');
      fs.mkdirSync(screenshotsDir, { recursive: true });

      const fakePage = {
        url: () => 'http://tauri.localhost/',
        locator: () => ({ isVisible: async () => false }),
        evaluate: async () => ({}),
        bringToFront: async () => {},
        screenshot: async () => {},
        keyboard: { press: async () => {} },
      };
      const fakeBrowser = { isConnected: () => true };

      const { executeScenarios } = await import('./run-scenarios.mjs');

      // 1. Passing scenario with declared non-CSP exemption must NOT be re-flagged by console-errors-gate
      const exemptErrors = [];
      const passReport = await executeScenarios({
        browser: fakeBrowser,
        page: fakePage,
        scenarios: [
          {
            file: '01-benign.mjs',
            name: 'benign-only',
            allowedConsoleErrorPatterns: [/^benign-transient-warning$/],
            run: async () => {
              exemptErrors.push({ at: '2026-12-10T07:19:11.000Z', text: 'benign-transient-warning' });
              return { ok: true };
            },
          },
        ],
        screenshotsDir,
        version: 'v0.5.21',
        runId: 'exempt-only-pass',
        currentConsoleErrors: exemptErrors,
        currentPageErrors: [],
      });
      expect(passReport.status).toBe('passed');
      expect(passReport.scenarios.map((s) => s.name)).toEqual(['benign-only']);

      // 2. Pre-scenario startup CSP error must emit console-errors-gate even when another scenario fails
      const startupErrors = [
        {
          at: '2026-12-10T07:19:09.000Z',
          text: "Loading the image 'https://evil.example/a.png' violates the following Content Security Policy directive: \"img-src 'self'\".",
        },
      ];
      const startupReport = await executeScenarios({
        browser: fakeBrowser,
        page: fakePage,
        scenarios: [
          {
            file: '01-fail.mjs',
            name: 'other-fail',
            run: async () => {
              throw new Error('timeout');
            },
          },
        ],
        screenshotsDir,
        version: 'v0.5.21',
        runId: 'startup-csp-fail',
        currentConsoleErrors: startupErrors,
        currentPageErrors: [],
      });
      expect(startupReport.status).toBe('failed');
      const gate = startupReport.scenarios.find((s) => s.name === 'console-errors-gate');
      expect(gate).toBeDefined();
      expect(gate.status).toBe('failed');
      expect(gate.error).toMatch(/Content Security Policy/i);
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('marks report failed and records unexecuted scenarios when browser disconnects between scenarios (#496)', async () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-inter-disconnect-'));
    try {
      const screenshotsDir = path.join(tmpDir, 'screenshots');
      fs.mkdirSync(screenshotsDir, { recursive: true });

      let connected = true;
      let secondScenarioCalled = false;
      const fakePage = {
        isClosed: () => !connected,
        url: () => 'http://tauri.localhost/',
        locator: () => ({ isVisible: async () => false }),
        evaluate: async () => ({}),
        bringToFront: async () => {},
        screenshot: async () => {},
        keyboard: { press: async () => {} },
      };
      const fakeBrowser = {
        isConnected: () => connected,
      };

      const { executeScenarios } = await import('./run-scenarios.mjs');
      const report = await executeScenarios({
        browser: fakeBrowser,
        page: fakePage,
        scenarios: [
          {
            file: '01-first.mjs',
            name: 'first',
            run: async () => {
              // Browser dies right after first scenario finishes cleanly
              connected = false;
              return { ok: true };
            },
          },
          {
            file: '02-second.mjs',
            name: 'second',
            run: async () => {
              secondScenarioCalled = true;
              return { ok: true };
            },
          },
          {
            file: '03-third.mjs',
            name: 'third',
            run: async () => ({ ok: true }),
          },
        ],
        screenshotsDir,
        version: 'v0.5.26',
        runId: 'inter-disconnect-test',
      });

      expect(secondScenarioCalled).toBe(false);
      expect(report.status).toBe('failed');
      const failEntry = report.scenarios.find((s) => s.status === 'failed');
      expect(failEntry).toBeDefined();
      expect(failEntry.error).toMatch(/disconnected|closed/i);
      expect(failEntry.error).toContain('second');
      expect(failEntry.error).toContain('third');
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('fails scenario on critical local requestfailed while tolerating external CDN noise (#496)', async () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-reqfailed-'));
    try {
      const screenshotsDir = path.join(tmpDir, 'screenshots');
      fs.mkdirSync(screenshotsDir, { recursive: true });

      const fakePage = {
        url: () => 'http://tauri.localhost/',
        locator: () => ({ isVisible: async () => false }),
        evaluate: async () => ({}),
        bringToFront: async () => {},
        screenshot: async () => {},
        keyboard: { press: async () => {} },
      };
      const fakeBrowser = { isConnected: () => true };
      const currentRequestFailures = [];

      const { executeScenarios } = await import('./run-scenarios.mjs');
      const report = await executeScenarios({
        browser: fakeBrowser,
        page: fakePage,
        scenarios: [
          {
            file: '01-ext-cdn-noise.mjs',
            name: 'ext-cdn-noise',
            run: async () => {
              currentRequestFailures.push({
                at: '2026-12-11T00:00:00.000Z',
                url: 'https://bin.bnbstatic.com/static/fonts/bn/v2/BinanceNova-Regular.woff2',
                resourceType: 'font',
                method: 'GET',
                failureText: 'net::ERR_CONNECTION_TIMED_OUT',
              });
              return { ok: true };
            },
          },
          {
            file: '02-local-asset-fail.mjs',
            name: 'local-asset-fail',
            run: async () => {
              currentRequestFailures.push({
                at: '2026-12-11T00:00:01.000Z',
                url: 'http://tauri.localhost/assets/AutoStrategyView-chunk.js',
                resourceType: 'script',
                method: 'GET',
                failureText: 'net::ERR_FAILED',
              });
              return { ok: true };
            },
          },
        ],
        screenshotsDir,
        version: 'v0.5.26',
        runId: 'reqfailed-test',
        currentConsoleErrors: [],
        currentPageErrors: [],
        currentRequestFailures,
      });

      expect(report.scenarios[0].status).toBe('passed');
      expect(report.scenarios[1].status).toBe('failed');
      expect(report.scenarios[1].error).toMatch(/requestfailed|AutoStrategyView-chunk\.js/i);
      expect(report.status).toBe('failed');
      expect(report.requestFailures).toHaveLength(2);
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('preserves unhandled pageerror emitted just before browser disconnect (#496)', async () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-disconnect-pageerr-'));
    try {
      const screenshotsDir = path.join(tmpDir, 'screenshots');
      fs.mkdirSync(screenshotsDir, { recursive: true });

      let connected = true;
      const fakePage = {
        url: () => 'http://tauri.localhost/',
        locator: () => ({ isVisible: async () => false }),
        evaluate: async () => ({}),
        bringToFront: async () => {},
        screenshot: async () => {},
        keyboard: { press: async () => {} },
      };
      const fakeBrowser = { isConnected: () => connected };
      const currentPageErrors = [];

      const { executeScenarios } = await import('./run-scenarios.mjs');
      const report = await executeScenarios({
        browser: fakeBrowser,
        page: fakePage,
        scenarios: [
          {
            file: '01-first.mjs',
            run: async () => {
              connected = false;
              currentPageErrors.push({ at: '2026-12-11T00:00:00.000Z', text: 'Uncaught crash right before exit' });
              throw new Error('Target page, context or browser has been closed');
            },
          },
          {
            file: '02-copy-trading.mjs',
            run: async () => ({ ok: true }),
          },
        ],
        screenshotsDir,
        version: 'v0.5.27',
        runId: 'disconnect-pageerr-test',
        currentConsoleErrors: [],
        currentPageErrors,
        currentRequestFailures: [],
      });

      expect(report.status).toBe('failed');
      const gateEntry = report.scenarios.find((s) => s.name === 'console-errors-gate');
      expect(gateEntry).toBeDefined();
      expect(gateEntry.error).toContain('Uncaught crash right before exit');
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('writes failure report.json and summary.md when connectMainPage throws (#539)', async () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-connect-fail-report-'));
    const prevExitCode = process.exitCode;
    try {
      const { runCli } = await import('./run-scenarios.mjs');
      await runCli(['--port', '19555', '--out', tmpDir, '--version', 'v0.5.36'], {
        connectMainPage: async () => {
          throw new Error('CDP endpoint http://127.0.0.1:19555 unreachable within 15000ms');
        },
      });

      const reportPath = path.join(tmpDir, 'report.json');
      const summaryPath = path.join(tmpDir, 'summary.md');
      expect(fs.existsSync(reportPath)).toBe(true);
      expect(fs.existsSync(summaryPath)).toBe(true);
      const report = JSON.parse(fs.readFileSync(reportPath, 'utf8'));
      expect(report.status).toBe('failed');
      expect(report.version).toBe('v0.5.36');
      expect(report.scenarios).toHaveLength(1);
      expect(report.scenarios[0].status).toBe('failed');
      expect(report.scenarios[0].error).toContain('CDP endpoint http://127.0.0.1:19555 unreachable');
      expect(process.exitCode).toBe(1);
    } finally {
      process.exitCode = prevExitCode;
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('attaches listeners via onPageAttached before hydration and catches cold-start reload CSP/page errors (#614)', async () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-cold-start-reload-'));
    const prevExitCode = process.exitCode;
    try {
      const listeners = {};
      let reloaded = false;
      const fakePage = {
        on: vi.fn((event, handler) => {
          listeners[event] = listeners[event] || [];
          listeners[event].push(handler);
        }),
        reload: vi.fn(async () => {
          reloaded = true;
          for (const fn of listeners.console || []) {
            fn({
              type: () => 'error',
              text: () =>
                "Refused to load the script 'https://evil.example/boot.js' because it violates the following Content Security Policy directive",
            });
          }
        }),
        waitForFunction: vi.fn(async () => {}),
        url: () => 'http://tauri.localhost/',
        locator: () => ({ isVisible: async () => false }),
        evaluate: async () => ({}),
        bringToFront: async () => {},
        screenshot: async () => {},
        keyboard: { press: async () => {} },
      };
      const fakeBrowser = {
        isConnected: () => true,
        close: vi.fn(async () => {}),
      };

      const { runCli, executeScenarios } = await import('./run-scenarios.mjs');
      await runCli(['--port', '19556', '--out', tmpDir, '--version', 'v0.5.37'], {
        connectMainPage: async (_port, _timeout, opts) => {
          opts?.onPageAttached?.(fakePage);
          expect(fakePage.on).toHaveBeenCalledWith('console', expect.any(Function));
          expect(fakePage.on).toHaveBeenCalledWith('pageerror', expect.any(Function));
          expect(fakePage.on).toHaveBeenCalledWith('requestfailed', expect.any(Function));
          return { browser: fakeBrowser, page: fakePage };
        },
        executeScenarios: (params) =>
          executeScenarios({
            ...params,
            scenarios: [{ file: '01-ok.mjs', name: 'ok', run: async () => ({ ok: true }) }],
          }),
      });

      expect(reloaded).toBe(true);
      const report = JSON.parse(fs.readFileSync(path.join(tmpDir, 'report.json'), 'utf8'));
      expect(report.status).toBe('failed');
      const gate = report.scenarios.find((s) => s.name === 'console-errors-gate');
      expect(gate).toBeDefined();
      expect(gate.error).toMatch(/Content Security Policy/i);
      expect(process.exitCode).toBe(1);
    } finally {
      process.exitCode = prevExitCode;
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });
});
