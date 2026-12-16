import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it, vi } from 'vitest';
import { PAGES, VIEWPORTS } from './pages.mjs';
import * as uiParity from './run.mjs';
import { allocateFreePort, classifyOfficialCaptureError, parseArgs } from './run.mjs';

const RUN_MJS_PATH = path.join(path.dirname(fileURLToPath(import.meta.url)), 'run.mjs');

describe('ui-parity runner isolation and error classification (#316)', () => {
  it('allocates a free ephemeral port instead of hardcoding 4173 and parses --port', async () => {
    const portA = await allocateFreePort();
    const portB = await allocateFreePort();
    expect(Number.isInteger(portA)).toBe(true);
    expect(portA).toBeGreaterThan(1024);
    expect(portB).toBeGreaterThan(1024);

    const parsed = parseArgs(['--pages', 'futures', '--port', '49123']);
    expect(parsed.port).toBe(49123);

    const parsedMulti = parseArgs(['--pages', 'futures,square', '--viewport', 'desktop', '--out', 'custom-out', '--port', '49124']);
    expect(parsedMulti.pages).toEqual(['futures', 'square']);
    expect(parsedMulti.viewport).toBe('desktop');
    expect(parsedMulti.port).toBe(49124);
    expect(parsedMulti.outDir.endsWith('custom-out')).toBe(true);

    // Flag value resembling another flag token must be skipped after being consumed
    const parsedStep = parseArgs(['--out', '--port', '--viewport', 'mobile']);
    expect(parsedStep.outDir.endsWith('--port')).toBe(true);
    expect(parsedStep.port).toBe(0);
    expect(parsedStep.viewport).toBe('mobile');

    const parsedDefault = parseArgs(['--pages', 'futures']);
    expect(parsedDefault.port).toBe(0);
  });

  it('distinguishes network/challenge blocks from local Playwright/Edge failures', () => {
    expect(classifyOfficialCaptureError(new Error('page.goto: Timeout 25000ms exceeded.'))).toBe('BLOCKED');
    expect(classifyOfficialCaptureError(new Error('page.goto: net::ERR_CONNECTION_TIMED_OUT'))).toBe('BLOCKED');
    expect(classifyOfficialCaptureError(new Error('page.goto: net::ERR_NAME_NOT_RESOLVED'))).toBe('BLOCKED');
    expect(classifyOfficialCaptureError(new Error('browser.newContext: Target page, context or browser has been closed'))).toBe('ENV_ERROR');
    expect(classifyOfficialCaptureError(new Error("browserType.launch: Executable doesn't exist"))).toBe('ENV_ERROR');
  });

  it('escapes HTML interpolation in wireframe and compare-grid templates and avoids shell-based taskkill (#414)', () => {
    const runSrc = fs.readFileSync(RUN_MJS_PATH, 'utf8');
    expect(runSrc).not.toMatch(/execSync\s*\(\s*`taskkill/);
    expect(runSrc).toContain('execFileSync');
    expect(runSrc).toContain("'taskkill'");

    expect(typeof uiParity.escapeHtml).toBe('function');
    expect(typeof uiParity.buildWireframeHtml).toBe('function');
    expect(typeof uiParity.buildCompareGridHtml).toBe('function');
    expect(typeof uiParity.stopChild).toBe('function');

    expect(uiParity.escapeHtml('<script>alert("x\'&")</script>')).toBe(
      '&lt;script&gt;alert(&quot;x&#39;&amp;&quot;)&lt;/script&gt;',
    );

    const wireHtml = uiParity.buildWireframeHtml(
      [
        { x: 0.1, y: 0.2, w: 0.5, h: 0.3, role: '<img src=x onerror=alert(1)>' },
        { x: 0.1, y: 0.2, w: 0.2, h: 0.2, role: 'constructor' },
      ],
      1280,
      720,
      '<script>alert(1)</script>',
    );
    expect(wireHtml).not.toContain('<script>alert(1)</script>');
    expect(wireHtml).not.toContain('<img src=x onerror=alert(1)>');
    expect(wireHtml).not.toContain('function Object');
    expect(wireHtml).toContain('&lt;script&gt;alert(1)&lt;/script&gt;');
    expect(wireHtml).toContain('&lt;img src=x onerror=alert(1)&gt;');

    const gridHtml = uiParity.buildCompareGridHtml(
      '<b>&"unsafe\'</b>',
      720,
      405,
      [{ label: '<svg onload=alert(2)>', file: null }],
    );
    expect(gridHtml).not.toContain('<b>&"unsafe\'</b>');
    expect(gridHtml).not.toContain('<svg onload=alert(2)>');
    expect(gridHtml).toContain('&lt;b&gt;&amp;&quot;unsafe&#39;&lt;/b&gt;');
    expect(gridHtml).toContain('&lt;svg onload=alert(2)&gt;');

    const execFileCalls = [];
    uiParity.stopChild(
      { killed: false, pid: 43210, kill: vi.fn() },
      {
        platform: 'win32',
        execFile: (cmd, args, opts) => execFileCalls.push({ cmd, args, opts }),
      },
    );
    expect(execFileCalls).toEqual([
      { cmd: 'taskkill', args: ['/PID', '43210', '/T', '/F'], opts: { stdio: 'ignore' } },
    ]);
  });

  it('covers 1280x720, 1180x800, data/academy pages, fixed mobile AI 策略 selector, light theme args, and probe checks/tokens (#440)', () => {
    expect(VIEWPORTS.map((v) => `${v.width}x${v.height}`)).toEqual(
      expect.arrayContaining(['1440x900', '1280x720', '1180x800', '390x844']),
    );

    const byId = Object.fromEntries(PAGES.map((p) => [p.id, p]));
    expect(byId.strategy.oursTabs.mobile).toBe('AI 策略');
    expect(byId.data?.oursTabs.desktop).toBe('数据与异动');
    expect(byId.data?.oursTabs.mobile).toBe('数据与异动');
    expect(byId.academy?.oursTabs.desktop).toBe('学院');
    expect(byId.academy?.oursTabs.mobile).toBe('学院');

    const parsedTheme = parseArgs(['--pages', 'data,academy', '--viewport', 'laptop,mobile', '--theme', 'light']);
    expect(parsedTheme.pages).toEqual(['data', 'academy']);
    expect(parsedTheme.viewport).toBe('laptop,mobile');
    expect(parsedTheme.theme).toBe('light');

    const parsedDefaultTheme = parseArgs(['--pages', 'futures']);
    expect(parsedDefaultTheme.theme).toBe('all');

    expect(typeof uiParity.evaluateProbeChecks).toBe('function');
    const badCheck = uiParity.evaluateProbeChecks({
      vw: 390,
      vh: 844,
      scrollWidth: 420,
      clientWidth: 390,
      canvases: [{ visible: true, width: 0, height: 300, attrWidth: 0, attrHeight: 300 }],
      outOfBoundsOverlays: [{ selector: '[role="dialog"]', right: 410, bottom: 200 }],
    });
    expect(badCheck.passed).toBe(false);
    expect(badCheck.hasHorizontalOverflow).toBe(true);
    expect(badCheck.zeroSizedCanvases).toHaveLength(1);
    expect(badCheck.outOfBoundsOverlays).toHaveLength(1);

    const goodCheck = uiParity.evaluateProbeChecks({
      vw: 1280,
      vh: 720,
      scrollWidth: 1280,
      clientWidth: 1280,
      canvases: [{ visible: true, width: 800, height: 320, attrWidth: 800, attrHeight: 320 }],
      outOfBoundsOverlays: [],
    });
    expect(goodCheck.passed).toBe(true);
  });

  it('requires loaded @font-face + document.fonts.check instead of CSS string regex for BinanceNova (#481)', () => {
    expect(typeof uiParity.evaluateBinanceNovaFontStatus).toBe('function');

    // Declared in CSS, but woff2 404/offline so no loaded face -> must fail!
    const failedDownload = uiParity.evaluateBinanceNovaFontStatus({
      computedFontFamily: "BinanceNova, 'Inter', sans-serif",
      fontFaces: [{ family: 'BinanceNova', status: 'error' }],
      fontsCheckPassed: true,
    });
    expect(failedDownload.declared).toBe(true);
    expect(failedDownload.loadedCount).toBe(0);
    expect(failedDownload.failedCount).toBe(1);
    expect(failedDownload.loaded).toBe(false);

    // Declared in CSS, no @font-face registered -> must fail!
    const missingFaces = uiParity.evaluateBinanceNovaFontStatus({
      computedFontFamily: 'BinanceNova, Arial',
      fontFaces: [],
      fontsCheckPassed: true,
    });
    expect(missingFaces.loaded).toBe(false);

    // Actually loaded face + fonts.check passed -> must pass!
    const ok = uiParity.evaluateBinanceNovaFontStatus({
      computedFontFamily: "BinanceNova, 'Inter', sans-serif",
      fontFaces: [{ family: "'BinanceNova'", status: 'loaded' }],
      fontsCheckPassed: true,
    });
    expect(ok.loaded).toBe(true);
    expect(ok.loadedCount).toBe(1);
  });

  it('enforces BinanceNova font loading, runtime console/pageerror checks, MemeRadarTab page coverage, and non-zero exit codes (#614)', () => {
    // 1. evaluateProbeChecks fails when BinanceNova font fails to load or is required
    const fontFailFromProbe = uiParity.evaluateProbeChecks({
      vw: 1440,
      vh: 900,
      scrollWidth: 1440,
      clientWidth: 1440,
      canvases: [],
      outOfBoundsOverlays: [],
      body: {
        hasBinanceNova: false,
        fontStatus: { declared: true, loadedCount: 0, failedCount: 1, loaded: false },
      },
    });
    expect(fontFailFromProbe.passed).toBe(false);
    expect(fontFailFromProbe.fontFailed).toBe(true);

    const fontRequiredMissingBody = uiParity.evaluateProbeChecks(
      {
        vw: 1440,
        vh: 900,
        scrollWidth: 1440,
        clientWidth: 1440,
        canvases: [],
        outOfBoundsOverlays: [],
      },
      { requireBinanceNova: true },
    );
    expect(fontRequiredMissingBody.passed).toBe(false);
    expect(fontRequiredMissingBody.fontFailed).toBe(true);

    const fontPass = uiParity.evaluateProbeChecks(
      {
        vw: 1440,
        vh: 900,
        scrollWidth: 1440,
        clientWidth: 1440,
        canvases: [],
        outOfBoundsOverlays: [],
        body: {
          hasBinanceNova: true,
          fontStatus: { declared: true, loadedCount: 2, failedCount: 0, loaded: true },
        },
      },
      { requireBinanceNova: true },
    );
    expect(fontPass.passed).toBe(true);
    expect(fontPass.fontFailed).toBe(false);

    // 2. Runtime console.error / pageerror capture helper
    expect(uiParity.evaluateRuntimeErrors([], []).passed).toBe(true);
    const badRuntime = uiParity.evaluateRuntimeErrors(['CSP violation'], ['Uncaught TypeError']);
    expect(badRuntime.passed).toBe(false);
    expect(badRuntime.consoleErrorCount).toBe(1);
    expect(badRuntime.pageErrorCount).toBe(1);

    // 3. Non-zero exit code on check failures or allOfficialBlocked (unless --allow-official-blocked)
    expect(uiParity.resolveUiParityExitCode({ checksFailedCount: 1, allOfficialBlocked: false })).toBe(1);
    expect(uiParity.resolveUiParityExitCode({ checksFailedCount: 0, allOfficialBlocked: true })).toBe(1);
    expect(
      uiParity.resolveUiParityExitCode({
        checksFailedCount: 0,
        allOfficialBlocked: true,
        allowOfficialBlocked: true,
      }),
    ).toBe(0);
    expect(uiParity.resolveUiParityExitCode({ checksFailedCount: 0, allOfficialBlocked: false })).toBe(0);

    const parsedAllow = parseArgs(['--pages', 'strategy-meme', '--allow-official-blocked']);
    expect(parsedAllow.allowOfficialBlocked).toBe(true);
    expect(parsedAllow.pages).toEqual(['strategy-meme']);

    // 4. MemeRadarTab sub-page is included in PAGES
    const memePage = PAGES.find((p) => p.id === 'strategy-meme');
    expect(memePage).toBeDefined();
    expect(memePage.oursTabs.desktop).toBe('AI 策略');
    expect(memePage.oursSubTab).toBe('链上 P 小将 · 枯坐抓金狗');
  });
});
