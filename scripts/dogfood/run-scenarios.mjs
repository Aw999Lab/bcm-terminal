import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { connectMainPage, prepareScenarioPage } from './lib/cdp.mjs';
import { screenshotAtomic, writeFileAtomic } from '../lib/atomic-fs.mjs';
import { isCliEntrypoint, parseCliArgs } from '../lib/cli-args.mjs';

function parseArgs(argv) {
  const { values } = parseCliArgs(argv);
  const args = {
    port: values.port ? Number(values.port) : 9333,
    outDir: typeof values.out === 'string' ? values.out : '',
    version: typeof values.version === 'string' ? values.version : 'unknown',
  };
  if (!args.outDir) {
    throw new Error('--out <runDir> is required');
  }
  return args;
}

export function isBrowserConnectionLost(err, browser, page = null) {
  if (browser && typeof browser.isConnected === 'function' && !browser.isConnected()) {
    return true;
  }
  if (page && typeof page.isClosed === 'function' && page.isClosed()) {
    return true;
  }
  const msg = err instanceof Error ? err.message : String(err || '');
  return /Target page, context or browser has been closed|Browser has been closed/i.test(msg);
}

export function listScenarioFiles(scenariosDir) {
  return fs
    .readdirSync(scenariosDir)
    .filter((f) => f.endsWith('.mjs') && !f.endsWith('.test.mjs'))
    .sort()
    .map((file) => ({ file, path: path.join(scenariosDir, file) }));
}

export function isCspConsoleError(text) {
  return /Content Security Policy/i.test(String(text || ''));
}

export function filterUnexpectedConsoleErrors(errors, allowedPatterns = []) {
  const patterns = Array.isArray(allowedPatterns) ? allowedPatterns : [];
  return (errors || []).filter((entry) => {
    const text = String(entry?.text ?? entry ?? '');
    // CSP violations are never exemptable
    if (isCspConsoleError(text)) {
      return true;
    }
    return !patterns.some((pat) => {
      if (pat instanceof RegExp) return pat.test(text);
      return typeof pat === 'string' && pat.length > 0 && text.includes(pat);
    });
  });
}

export function isCriticalLocalRequestUrl(url) {
  return /^(?:https?:\/\/(?:tauri\.localhost|asset\.localhost|localhost|127\.0\.0\.1)(?::\d+)?\/|tauri:\/\/)/i.test(
    String(url || ''),
  );
}

const TRANSIENT_EXTERNAL_NET_ERR_RE =
  /ERR_NAME_NOT_RESOLVED|ERR_CONNECTION_|ERR_TIMED_OUT|ERR_INTERNET_DISCONNECTED|ERR_PROXY_CONNECTION_FAILED|ERR_ADDRESS_UNREACHABLE|ERR_SSL_|ERR_HTTP2_|ERR_QUIC_PROTOCOL_ERROR|ERR_NETWORK_CHANGED/i;

export function filterUnexpectedRequestFailures(failures, allowedPatterns = []) {
  const patterns = Array.isArray(allowedPatterns) ? allowedPatterns : [];
  return (failures || []).filter((entry) => {
    const url = String(entry?.url ?? '');
    const failureText = String(entry?.failureText ?? '');
    const resourceType = String(entry?.resourceType ?? '');
    if (/net::ERR_ABORTED/i.test(failureText)) {
      return false;
    }
    // Local app chunks/assets/IPC resources must never fail silently
    if (isCriticalLocalRequestUrl(url)) {
      return true;
    }
    if (
      patterns.some((pat) => {
        if (pat instanceof RegExp) return pat.test(url) || pat.test(failureText);
        return typeof pat === 'string' && pat.length > 0 && (url.includes(pat) || failureText.includes(pat));
      })
    ) {
      return false;
    }
    // External CDN fonts/images may fail in isolated/offline sandboxes without being an app bug
    if ((resourceType === 'font' || resourceType === 'image') && TRANSIENT_EXTERNAL_NET_ERR_RE.test(failureText)) {
      return false;
    }
    return true;
  });
}

export async function executeScenarios({
  browser,
  page,
  scenariosDir,
  scenarios = null,
  screenshotsDir,
  version = 'unknown',
  runId = 'unknown',
  currentConsoleErrors = [],
  currentPageErrors = [],
  currentRequestFailures = [],
  reportConsoleErrors = currentConsoleErrors,
  reportPageErrors = currentPageErrors,
  reportRequestFailures = currentRequestFailures,
  allowedConsoleErrorPatterns = [],
  allowedRequestFailurePatterns = [],
}) {
  const scenarioEntries = scenarios ?? listScenarioFiles(scenariosDir);

  const report = {
    runId,
    version,
    startedAt: new Date().toISOString(),
    finishedAt: null,
    status: 'passed',
    consoleErrors: reportConsoleErrors,
    pageErrors: reportPageErrors,
    requestFailures: reportRequestFailures,
    scenarios: [],
  };

  const preOrInterConsoleErrors = [];
  const preOrInterPageErrors = [];
  const preOrInterRequestFailures = [];
  let checkedConsoleCursor = 0;
  let checkedPageCursor = 0;
  let checkedReqFailCursor = 0;

  for (let idx = 0; idx < scenarioEntries.length; idx += 1) {
    const entry = scenarioEntries[idx];
    if (isBrowserConnectionLost(null, browser, page)) {
      const remaining = scenarioEntries
        .slice(idx)
        .map((e) => e.name || (e.file ? e.file.replace(/^\d+-/, '').replace(/\.mjs$/, '') : 'unknown'));
      const firstRemaining = scenarioEntries[idx];
      const firstName = remaining[0] || 'browser-disconnect';
      if (currentPageErrors.length > checkedPageCursor) {
        preOrInterPageErrors.push(...currentPageErrors.slice(checkedPageCursor));
      }
      if (currentRequestFailures.length > checkedReqFailCursor) {
        preOrInterRequestFailures.push(...currentRequestFailures.slice(checkedReqFailCursor));
      }
      report.status = 'failed';
      report.scenarios.push({
        name: firstName,
        file: firstRemaining?.file || 'runtime',
        status: 'failed',
        durationMs: 0,
        error: `Target page, context or browser has been closed: disconnected before running remaining scenario(s): ${remaining.join(', ')}`,
        screenshot: null,
        consoleErrors: currentConsoleErrors.slice(checkedConsoleCursor),
      });
      checkedConsoleCursor = currentConsoleErrors.length;
      checkedPageCursor = currentPageErrors.length;
      checkedReqFailCursor = currentRequestFailures.length;
      break;
    }
    const mod = entry.run ? entry : await import(pathToFileURL(entry.path).href);
    const file = entry.file || `${mod.name || 'scenario'}.mjs`;
    const scenarioName = mod.name || file.replace(/\.mjs$/, '');
    const t0 = Date.now();
    const cErrStart = currentConsoleErrors.length;
    const pErrStart = currentPageErrors.length;
    const rErrStart = currentRequestFailures.length;
    if (cErrStart > checkedConsoleCursor) {
      preOrInterConsoleErrors.push(...currentConsoleErrors.slice(checkedConsoleCursor, cErrStart));
    }
    if (pErrStart > checkedPageCursor) {
      preOrInterPageErrors.push(...currentPageErrors.slice(checkedPageCursor, pErrStart));
    }
    if (rErrStart > checkedReqFailCursor) {
      preOrInterRequestFailures.push(...currentRequestFailures.slice(checkedReqFailCursor, rErrStart));
    }
    const scenarioAllowed = [
      ...allowedConsoleErrorPatterns,
      ...(Array.isArray(entry.allowedConsoleErrorPatterns) ? entry.allowedConsoleErrorPatterns : []),
      ...(Array.isArray(mod.allowedConsoleErrorPatterns) ? mod.allowedConsoleErrorPatterns : []),
    ];
    const scenarioReqAllowed = [
      ...allowedRequestFailurePatterns,
      ...(Array.isArray(entry.allowedRequestFailurePatterns) ? entry.allowedRequestFailurePatterns : []),
      ...(Array.isArray(mod.allowedRequestFailurePatterns) ? mod.allowedRequestFailurePatterns : []),
    ];

    const ctx = {
      screenshot: async (label) => {
        const dest = path.join(screenshotsDir, `${label}.png`);
        await screenshotAtomic(page, dest, { fullPage: false });
        return dest;
      },
    };

    try {
      await prepareScenarioPage(page);
      const details = await mod.run(page, ctx);
      const durationMs = Date.now() - t0;
      const newPageErrors = currentPageErrors.slice(pErrStart);
      const newConsoleErrors = currentConsoleErrors.slice(cErrStart);
      const newRequestFailures = currentRequestFailures.slice(rErrStart);
      const unexpectedConsoleErrors = filterUnexpectedConsoleErrors(newConsoleErrors, scenarioAllowed);
      const unexpectedReqFailures = filterUnexpectedRequestFailures(newRequestFailures, scenarioReqAllowed);
      if (newPageErrors.length > 0) {
        throw new Error(`Uncaught pageerror during scenario: ${newPageErrors.map((e) => e.text).join('; ')}`);
      }
      if (unexpectedConsoleErrors.length > 0) {
        const cspCount = unexpectedConsoleErrors.filter((e) => isCspConsoleError(e.text)).length;
        const prefix = cspCount > 0
          ? `Content Security Policy violation during scenario (${cspCount} CSP / ${unexpectedConsoleErrors.length} console errors)`
          : `Unexpected console.error during scenario (${unexpectedConsoleErrors.length})`;
        throw new Error(`${prefix}: ${unexpectedConsoleErrors.slice(0, 3).map((e) => e.text).join('; ')}`);
      }
      if (unexpectedReqFailures.length > 0) {
        throw new Error(
          `Critical requestfailed during scenario (${unexpectedReqFailures.length}): ${unexpectedReqFailures
            .slice(0, 3)
            .map((r) => `${r.url} (${r.failureText})`)
            .join('; ')}`,
        );
      }
      report.scenarios.push({
        name: scenarioName,
        file,
        status: 'passed',
        durationMs,
        consoleErrorCount: newConsoleErrors.length,
        details: details ?? null,
      });
    } catch (err) {
      const durationMs = Date.now() - t0;
      const connectionLost = isBrowserConnectionLost(err, browser, page);
      const failShot = path.join(screenshotsDir, `${scenarioName}-FAIL.png`);
      if (!connectionLost) {
        await page.bringToFront().catch((bringErr) => {
          console.warn(`[run-scenarios] bringToFront failed for ${scenarioName}: ${bringErr instanceof Error ? bringErr.message : String(bringErr)}`);
        });
        await screenshotAtomic(page, failShot, { fullPage: false, timeout: 8000 }).catch((shotErr) => {
          console.warn(`[run-scenarios] Failure screenshot failed for ${scenarioName}: ${shotErr instanceof Error ? shotErr.message : String(shotErr)}`);
        });
      }
      report.status = 'failed';
      report.scenarios.push({
        name: scenarioName,
        file,
        status: 'failed',
        durationMs,
        error: err instanceof Error ? err.message : String(err),
        screenshot: !connectionLost && fs.existsSync(failShot) ? failShot : null,
        consoleErrors: currentConsoleErrors.slice(cErrStart),
      });
      if (connectionLost) {
        if (currentPageErrors.length > pErrStart) {
          preOrInterPageErrors.push(...currentPageErrors.slice(pErrStart));
        }
        if (currentRequestFailures.length > rErrStart) {
          preOrInterRequestFailures.push(...currentRequestFailures.slice(rErrStart));
        }
        checkedConsoleCursor = currentConsoleErrors.length;
        checkedPageCursor = currentPageErrors.length;
        checkedReqFailCursor = currentRequestFailures.length;
        break;
      }
      // Dismiss any leftover modal/drawer so one scenario failure doesn't block subsequent scenarios
      await page.keyboard.press('Escape').catch(() => { /* best-effort cleanup after scenario */ });
    }
    checkedConsoleCursor = currentConsoleErrors.length;
    checkedPageCursor = currentPageErrors.length;
    checkedReqFailCursor = currentRequestFailures.length;
  }

  if (currentConsoleErrors.length > checkedConsoleCursor) {
    preOrInterConsoleErrors.push(...currentConsoleErrors.slice(checkedConsoleCursor));
  }
  if (currentPageErrors.length > checkedPageCursor) {
    preOrInterPageErrors.push(...currentPageErrors.slice(checkedPageCursor));
  }
  if (currentRequestFailures.length > checkedReqFailCursor) {
    preOrInterRequestFailures.push(...currentRequestFailures.slice(checkedReqFailCursor));
  }
  if (reportConsoleErrors !== currentConsoleErrors) {
    for (const entry of reportConsoleErrors || []) {
      if (!currentConsoleErrors.includes(entry)) {
        preOrInterConsoleErrors.push(entry);
      }
    }
  }
  if (reportPageErrors !== currentPageErrors) {
    for (const entry of reportPageErrors || []) {
      if (!currentPageErrors.includes(entry)) {
        preOrInterPageErrors.push(entry);
      }
    }
  }
  if (reportRequestFailures !== currentRequestFailures) {
    for (const entry of reportRequestFailures || []) {
      if (!currentRequestFailures.includes(entry)) {
        preOrInterRequestFailures.push(entry);
      }
    }
  }

  const outOfScenarioUnexpectedConsole = filterUnexpectedConsoleErrors(
    preOrInterConsoleErrors,
    allowedConsoleErrorPatterns,
  );
  const outOfScenarioUnexpectedReqFailures = filterUnexpectedRequestFailures(
    preOrInterRequestFailures,
    allowedRequestFailurePatterns,
  );
  if (
    outOfScenarioUnexpectedConsole.length > 0 ||
    preOrInterPageErrors.length > 0 ||
    outOfScenarioUnexpectedReqFailures.length > 0
  ) {
    report.status = 'failed';
    const cspCount = outOfScenarioUnexpectedConsole.filter((e) => isCspConsoleError(e.text)).length;
    const parts = [];
    if (preOrInterPageErrors.length > 0) {
      parts.push(
        `Uncaught pageerror outside scenario (${preOrInterPageErrors.length}): ${preOrInterPageErrors.slice(0, 3).map((e) => e.text).join('; ')}`,
      );
    }
    if (outOfScenarioUnexpectedConsole.length > 0) {
      const prefix = cspCount > 0
        ? `Content Security Policy violation during startup/run (${cspCount} CSP / ${outOfScenarioUnexpectedConsole.length} console errors)`
        : `Unexpected console.error during startup/run (${outOfScenarioUnexpectedConsole.length})`;
      parts.push(`${prefix}: ${outOfScenarioUnexpectedConsole.slice(0, 3).map((e) => e.text).join('; ')}`);
    }
    if (outOfScenarioUnexpectedReqFailures.length > 0) {
      parts.push(
        `Critical requestfailed outside scenario (${outOfScenarioUnexpectedReqFailures.length}): ${outOfScenarioUnexpectedReqFailures
          .slice(0, 3)
          .map((r) => `${r.url} (${r.failureText})`)
          .join('; ')}`,
      );
    }
    report.scenarios.push({
      name: 'console-errors-gate',
      file: 'runtime',
      status: 'failed',
      durationMs: 0,
      error: parts.join(' | '),
      screenshot: null,
      consoleErrors: outOfScenarioUnexpectedConsole,
    });
  }

  report.finishedAt = new Date().toISOString();
  return report;
}

export async function runCli(argv = process.argv.slice(2), deps = {}) {
  const args = parseArgs(argv);
  const connectFn = deps.connectMainPage || connectMainPage;
  const executeFn = deps.executeScenarios || executeScenarios;
  const scenariosDir = path.join(path.dirname(fileURLToPath(import.meta.url)), 'scenarios');
  const screenshotsDir = path.join(args.outDir, 'screenshots');
  fs.mkdirSync(screenshotsDir, { recursive: true });

  const startedAt = new Date().toISOString();
  const consoleErrors = [];
  const pageErrors = [];
  const requestFailures = [];
  const attachedPages = new WeakSet();
  const attachPageListeners = (targetPage) => {
    if (!targetPage || typeof targetPage.on !== 'function' || attachedPages.has(targetPage)) {
      return;
    }
    attachedPages.add(targetPage);
    targetPage.on('console', (msg) => {
      if (msg.type() === 'error') {
        consoleErrors.push({ at: new Date().toISOString(), text: msg.text() });
      }
    });
    targetPage.on('pageerror', (err) => {
      pageErrors.push({ at: new Date().toISOString(), text: String(err) });
    });
    targetPage.on('requestfailed', (req) => {
      const failureText = req.failure()?.errorText || 'unknown';
      if (/net::ERR_ABORTED/i.test(failureText)) return;
      requestFailures.push({
        at: new Date().toISOString(),
        url: req.url(),
        resourceType: req.resourceType(),
        method: req.method(),
        failureText,
      });
    });
  };
  let browser;
  let report;

  try {
    const conn = await connectFn(args.port, 15000, { onPageAttached: attachPageListeners });
    browser = conn.browser;
    const page = conn.page;
    attachPageListeners(page);

    if (!deps.skipColdStartReload && typeof page?.reload === 'function') {
      await page.reload({ waitUntil: 'domcontentloaded', timeout: 15000 });
      if (typeof page.waitForFunction === 'function') {
        await page.waitForFunction(
          () => {
            const root = document.getElementById('root');
            return Boolean(root && root.innerText && root.innerText.trim().length > 0);
          },
          null,
          { timeout: 10000 },
        );
      }
    }

    report = await executeFn({
      browser,
      page,
      scenariosDir,
      screenshotsDir,
      version: args.version,
      runId: path.basename(args.outDir),
      currentConsoleErrors: consoleErrors,
      currentPageErrors: pageErrors,
      currentRequestFailures: requestFailures,
    });
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    report = {
      runId: path.basename(args.outDir),
      version: args.version,
      startedAt,
      finishedAt: new Date().toISOString(),
      status: 'failed',
      consoleErrors,
      pageErrors,
      requestFailures,
      scenarios: [
        {
          name: 'cdp-connect',
          file: 'runtime',
          status: 'failed',
          durationMs: 0,
          error: msg,
          screenshot: null,
          consoleErrors: [],
        },
      ],
    };
  } finally {
    if (browser) {
      await browser.close().catch(() => { /* best-effort CDP browser disconnect */ });
    }
  }

  const reportPath = path.join(args.outDir, 'report.json');
  writeFileAtomic(reportPath, JSON.stringify(report, null, 2), 'utf8');

  const lines = [
    `# Dogfood Run \`${report.runId}\``,
    ``,
    `- **Version**: \`${report.version}\``,
    `- **Status**: **${report.status.toUpperCase()}**`,
    `- **Started**: ${report.startedAt}`,
    `- **Finished**: ${report.finishedAt}`,
    `- **Console Errors**: ${report.consoleErrors.length}`,
    `- **Page Errors**: ${report.pageErrors.length}`,
    `- **Request Failures**: ${(report.requestFailures || []).length}`,
    ``,
    `| Scenario | Status | Duration | Details / Error |`,
    `| --- | --- | --- | --- |`,
  ];

  for (const s of report.scenarios) {
    const info = s.status === 'passed'
      ? (s.details ? JSON.stringify(s.details) : 'ok')
      : `**${s.error}**${s.screenshot ? ` (screenshot: \`${s.screenshot}\`)` : ''}`;
    lines.push(`| ${s.name} | ${s.status} | ${s.durationMs}ms | ${info.replace(/\|/g, '\\|')} |`);
  }

  writeFileAtomic(path.join(args.outDir, 'summary.md'), lines.join('\n') + '\n', 'utf8');
  console.log(JSON.stringify({ status: report.status, reportPath, scenarioCount: report.scenarios.length }));
  if (report.status !== 'passed') {
    process.exitCode = 1;
  }
}

const isMain =
  Boolean(process.argv[1]) &&
  isCliEntrypoint(import.meta.url, path.resolve(process.argv[1]));

if (isMain) {
  await runCli();
}
