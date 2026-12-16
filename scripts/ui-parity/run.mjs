import { execFileSync, execSync, spawn } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';
import { screenshotAtomic, writeFileAtomic } from '../lib/atomic-fs.mjs';
import { isCliEntrypoint, parseCliArgs } from '../lib/cli-args.mjs';
import {
  bandDiff,
  columnDiff,
  deriveBands,
  deriveColumns,
  deriveMainBand,
  isChallenge,
  matchBlocks,
  rgbToHex,
} from './layout.mjs';
import { BRAND_TOKENS, LIGHT_BRAND_TOKENS, PAGES, VIEWPORTS } from './pages.mjs';

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');

export function parseArgs(argv) {
  const { values } = parseCliArgs(argv, { flags: ['allow-official-blocked'] });
  const opts = {
    pages: PAGES.map((p) => p.id),
    viewport: 'all',
    theme: 'all',
    outDir: '',
    port: 0,
    allowOfficialBlocked: Boolean(values['allow-official-blocked']),
  };
  if (typeof values.pages === 'string' && values.pages) {
    opts.pages = values.pages.split(',').map((s) => s.trim()).filter(Boolean);
  }
  if (typeof values.viewport === 'string' && values.viewport) {
    opts.viewport = values.viewport.trim();
  }
  if (typeof values.theme === 'string' && values.theme) {
    opts.theme = values.theme.trim();
  }
  if (typeof values.out === 'string' && values.out) {
    opts.outDir = values.out.trim();
  }
  if (typeof values.port === 'string' && values.port) {
    const p = Number(values.port.trim());
    if (Number.isInteger(p) && p > 0 && p <= 65535) {
      opts.port = p;
    }
  }
  if (!opts.outDir) {
    const d = new Date();
    const pad = (n) => String(n).padStart(2, '0');
    const stamp = `${d.getFullYear()}${pad(d.getMonth() + 1)}${pad(d.getDate())}-${pad(d.getHours())}${pad(d.getMinutes())}${pad(d.getSeconds())}`;
    opts.outDir = path.join(REPO_ROOT, 'ui-parity-runs', stamp);
  } else if (!path.isAbsolute(opts.outDir)) {
    opts.outDir = path.resolve(REPO_ROOT, opts.outDir);
  }
  return opts;
}

export function allocateFreePort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.unref();
    srv.on('error', reject);
    srv.listen(0, '127.0.0.1', () => {
      const addr = srv.address();
      const port = typeof addr === 'object' && addr ? addr.port : 0;
      srv.close((closeErr) => {
        if (closeErr) reject(closeErr);
        else resolve(port);
      });
    });
  });
}

export function classifyOfficialCaptureError(err) {
  const msg = String(err?.message || err || '');
  if (
    /Target page, context or browser has been closed|Browser closed|Executable doesn't exist|Failed to launch|browserType\.launch|Protocol error/i.test(
      msg,
    )
  ) {
    return 'ENV_ERROR';
  }
  if (
    /Timeout|timed out|net::ERR_|Navigation failed|NS_ERROR_|ECONNRESET|ECONNREFUSED|ENOTFOUND|ERR_ABORTED/i.test(
      msg,
    )
  ) {
    return 'BLOCKED';
  }
  return 'ENV_ERROR';
}

function waitForHttp200(url, timeoutMs = 20000) {
  const deadline = Date.now() + timeoutMs;
  return new Promise((resolve, reject) => {
    const poll = () => {
      const req = http.get(url, (res) => {
        res.resume();
        if (res.statusCode && res.statusCode < 400) {
          resolve();
        } else if (Date.now() < deadline) {
          setTimeout(poll, 300);
        } else {
          reject(new Error(`Preview HTTP status ${res.statusCode}`));
        }
      });
      req.on('error', (err) => {
        if (Date.now() < deadline) {
          setTimeout(poll, 300);
        } else {
          reject(err);
        }
      });
    };
    poll();
  });
}

function newestMtimeMs(dirPath) {
  let newest = 0;
  if (!fs.existsSync(dirPath)) return newest;
  for (const ent of fs.readdirSync(dirPath, { withFileTypes: true })) {
    const full = path.join(dirPath, ent.name);
    if (ent.isDirectory()) {
      newest = Math.max(newest, newestMtimeMs(full));
    } else if (ent.isFile()) {
      newest = Math.max(newest, fs.statSync(full).mtimeMs);
    }
  }
  return newest;
}

export function isPidAlive(pid) {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return err?.code === 'EPERM';
  }
}

export { screenshotAtomic };

export async function withDistBuildLock(repoRoot, fn, options = {}) {
  const lockRoot = options.lockRoot ?? os.tmpdir();
  const resolvedRoot = path.resolve(repoRoot);
  const hashKey = process.platform === 'win32' ? resolvedRoot.toLowerCase() : resolvedRoot;
  const repoHash = crypto.createHash('sha256').update(hashKey).digest('hex').slice(0, 12);
  const lockDir = path.join(lockRoot, `bcm-dist-lock-${repoHash}`);
  const ownerFile = path.join(lockDir, 'owner.json');
  const ownerId = `${process.pid}-${crypto.randomUUID()}`;
  const timeoutMs = options.timeoutMs ?? 120000;
  const pollMs = options.pollMs ?? 100;
  const staleMs = options.staleMs ?? 10 * 60 * 1000;
  const pidAliveCheck = options.isPidAlive ?? isPidAlive;
  const rmOpts = { recursive: true, force: true, maxRetries: 5, retryDelay: 100 };
  const deadline = Date.now() + timeoutMs;

  fs.mkdirSync(lockRoot, { recursive: true });
  while (true) {
    try {
      fs.mkdirSync(lockDir);
      writeFileAtomic(ownerFile, JSON.stringify({ pid: process.pid, ownerId, createdAt: Date.now() }), 'utf8');
      break;
    } catch (err) {
      if (err?.code !== 'EEXIST') throw err;
      let shouldReclaim = false;
      try {
        if (fs.existsSync(ownerFile)) {
          const owner = JSON.parse(fs.readFileSync(ownerFile, 'utf8'));
          const ageMs = Date.now() - (Number(owner?.createdAt) || 0);
          if (!pidAliveCheck(Number(owner?.pid)) || ageMs > staleMs) {
            shouldReclaim = true;
          }
        } else {
          const dirStat = fs.statSync(lockDir);
          if (Date.now() - dirStat.mtimeMs > 5000) {
            shouldReclaim = true;
          }
        }
      } catch {
        // Owner metadata unreadable/racing; retry after short wait unless timed out
      }
      if (shouldReclaim) {
        const staleDir = `${lockDir}.stale.${process.pid}.${crypto.randomUUID().slice(0, 8)}`;
        try {
          fs.renameSync(lockDir, staleDir);
          fs.rmSync(staleDir, rmOpts);
        } catch {
          // Another process reclaimed or released the lock concurrently
        }
        continue;
      }
      if (Date.now() >= deadline) {
        throw new Error(`Timed out waiting for dist build lock (${lockDir}) after ${timeoutMs}ms.`);
      }
      await new Promise((resolve) => setTimeout(resolve, pollMs));
    }
  }

  try {
    return await fn();
  } finally {
    try {
      const currentOwner = fs.existsSync(ownerFile)
        ? JSON.parse(fs.readFileSync(ownerFile, 'utf8'))
        : null;
      if (!currentOwner || currentOwner.ownerId === ownerId) {
        fs.rmSync(lockDir, rmOpts);
      }
    } catch {
      // Ignore cleanup errors if lock was already reclaimed after staleMs
    }
  }
}

export function verifyDistSnapshot(distDir) {
  const indexHtmlPath = path.join(distDir, 'index.html');
  if (!fs.existsSync(indexHtmlPath)) {
    return { ok: false, missing: ['index.html'] };
  }
  const html = fs.readFileSync(indexHtmlPath, 'utf8');
  const missing = [];
  const assetAttrRe = /\b(?:src|href)=["']([^"']+)["']/gi;
  let match;
  while ((match = assetAttrRe.exec(html)) !== null) {
    const rawRef = match[1].trim();
    if (!rawRef || /^(?:https?:|data:|blob:|mailto:|#|\/\/)/i.test(rawRef)) continue;
    const cleanRef = rawRef.split(/[?#]/)[0].replace(/^\/+/, '');
    if (!cleanRef) continue;
    const resolved = path.resolve(distDir, cleanRef);
    const rel = path.relative(distDir, resolved);
    if (rel.startsWith('..') || path.isAbsolute(rel)) continue;
    if (!fs.existsSync(resolved)) {
      missing.push(cleanRef);
    }
  }
  return { ok: missing.length === 0, missing };
}

export function buildPreviewArgs(port, outDir) {
  const args = ['preview', '--port', String(port), '--strictPort', '--host', '127.0.0.1'];
  if (outDir) {
    args.push('--outDir', outDir);
  }
  return args;
}

export async function prepareIsolatedDistSnapshot(repoRoot, deps = {}) {
  const runBuild =
    deps.runBuild ??
    (() => execSync('npm run build', { cwd: repoRoot, stdio: 'inherit' }));
  const snapshotParent = deps.snapshotParent ?? os.tmpdir();
  return withDistBuildLock(
    repoRoot,
    () => {
      const distDir = path.join(repoRoot, 'dist');
      const distIndex = path.join(distDir, 'index.html');
      let latestSourceMtime = Math.max(
        newestMtimeMs(path.join(repoRoot, 'src')),
        newestMtimeMs(path.join(repoRoot, 'public')),
      );
      for (const extra of ['index.html', 'vite.config.ts', 'package.json']) {
        const extraPath = path.join(repoRoot, extra);
        if (fs.existsSync(extraPath)) {
          latestSourceMtime = Math.max(latestSourceMtime, fs.statSync(extraPath).mtimeMs);
        }
      }
      const distStale =
        !fs.existsSync(distIndex) ||
        fs.statSync(distIndex).mtimeMs < latestSourceMtime ||
        !verifyDistSnapshot(distDir).ok;
      if (distStale) {
        runBuild();
      }

      const rmOpts = { recursive: true, force: true, maxRetries: 5, retryDelay: 100 };
      const copyAndVerify = () => {
        const snapshotDir = fs.mkdtempSync(path.join(snapshotParent, 'bcm-ui-parity-dist-'));
        try {
          fs.cpSync(distDir, snapshotDir, { recursive: true });
          const check = verifyDistSnapshot(snapshotDir);
          if (!check.ok) {
            fs.rmSync(snapshotDir, rmOpts);
            return null;
          }
          return snapshotDir;
        } catch (err) {
          fs.rmSync(snapshotDir, rmOpts);
          if (err?.code === 'ENOENT') {
            return null;
          }
          throw err;
        }
      };

      let snapshotDir = copyAndVerify();
      if (!snapshotDir) {
        // An external unlocked vite build may have raced with dist/; rebuild under lock and re-snapshot.
        runBuild();
        snapshotDir = copyAndVerify();
        if (!snapshotDir) {
          throw new Error('Failed to create a consistent dist snapshot for vite preview.');
        }
      }
      return snapshotDir;
    },
    deps.lockOptions,
  );
}

export function cleanupIncompleteOutDir(outDir, { existedBefore = false, createdFiles = [] } = {}) {
  if (!outDir || !fs.existsSync(outDir)) return { cleaned: false };
  if (fs.existsSync(path.join(outDir, 'report.json'))) return { cleaned: false };
  const rmOpts = { recursive: true, force: true, maxRetries: 5, retryDelay: 100 };

  if (!existedBefore) {
    fs.rmSync(outDir, rmOpts);
    return { cleaned: true };
  }

  for (const filePath of createdFiles) {
    if (filePath && fs.existsSync(filePath)) {
      fs.rmSync(filePath, { force: true, maxRetries: 5, retryDelay: 100 });
    }
  }
  try {
    if (fs.readdirSync(outDir).length === 0) {
      fs.rmSync(outDir, rmOpts);
    }
  } catch {
    // ignore cleanup errors on pre-existing dirs
  }
  return { cleaned: true };
}

function startPreviewServer(port, previewOutDir) {
  const viteBin = path.join(REPO_ROOT, 'node_modules', 'vite', 'bin', 'vite.js');
  const previewArgs = buildPreviewArgs(port, previewOutDir);
  if (fs.existsSync(viteBin)) {
    return spawn(process.execPath, [viteBin, ...previewArgs], {
      cwd: REPO_ROOT,
      stdio: 'ignore',
    });
  }
  if (process.platform === 'win32') {
    const quotedArgs = previewArgs.map((a) => (/[\s"&|<>^()]/.test(a) ? `"${a.replace(/"/g, '\\"')}"` : a));
    return spawn('cmd.exe', ['/d', '/s', '/c', ['npx', 'vite', ...quotedArgs].join(' ')], {
      cwd: REPO_ROOT,
      stdio: 'ignore',
      windowsVerbatimArguments: true,
    });
  }
  return spawn('npx', ['vite', ...previewArgs], {
    cwd: REPO_ROOT,
    stdio: 'ignore',
  });
}

export function stopChild(child, deps = {}) {
  if (!child || child.killed) return;
  const platform = deps.platform ?? process.platform;
  const execFile = deps.execFile ?? execFileSync;
  try {
    if (platform === 'win32' && child.pid) {
      execFile('taskkill', ['/PID', String(child.pid), '/T', '/F'], { stdio: 'ignore' });
    } else {
      child.kill('SIGTERM');
    }
  } catch {
    // ignore cleanup errors
  }
}

export function evaluateBinanceNovaFontStatus({
  computedFontFamily = '',
  fontFaces = [],
  fontsCheckPassed = false,
} = {}) {
  const declared = /BinanceNova/i.test(String(computedFontFamily || ''));
  const normalizedFaces = Array.isArray(fontFaces)
    ? fontFaces.map((f) => ({
        family: String(f?.family || '').replace(/['"]/g, '').trim(),
        status: String(f?.status || '').trim().toLowerCase(),
      }))
    : [];
  const matchingFaces = normalizedFaces.filter((f) => /BinanceNova/i.test(f.family));
  const loadedCount = matchingFaces.filter((f) => f.status === 'loaded').length;
  const failedCount = matchingFaces.filter((f) => f.status === 'error').length;
  const loaded = Boolean(declared && fontsCheckPassed && loadedCount > 0);
  return {
    declared,
    fontsCheckPassed: Boolean(fontsCheckPassed),
    faceCount: matchingFaces.length,
    loadedCount,
    failedCount,
    loaded,
  };
}

async function extractPageProbe(page, tokens) {
  const raw = await page.evaluate(async (brandTokens) => {
    if (document.fonts && document.fonts.ready) {
      await Promise.race([
        document.fonts.ready,
        new Promise((resolve) => setTimeout(resolve, 3000)),
      ]).catch(() => { /* best-effort font settle wait */ });
    }
    const vw = window.innerWidth || 1;
    const vh = window.innerHeight || 1;
    const vpArea = vw * vh;

    const visibleRect = (el) => {
      const cs = getComputedStyle(el);
      if (cs.display === 'none' || cs.visibility === 'hidden' || Number(cs.opacity) === 0) {
        return null;
      }
      const r = el.getBoundingClientRect();
      if (r.width <= 0 || r.height <= 0) return null;
      const x1 = Math.max(0, r.left);
      const y1 = Math.max(0, r.top);
      const x2 = Math.min(vw, r.right);
      const y2 = Math.min(vh, r.bottom);
      const w = x2 - x1;
      const h = y2 - y1;
      if (w <= 0 || h <= 0) return null;
      return { x: x1, y: y1, w, h, cs };
    };

    const candidates = [];
    for (const el of document.querySelectorAll('body, body *')) {
      if (el === document.body) continue;
      const info = visibleRect(el);
      if (!info) continue;
      const area = info.w * info.h;
      const isLargePanel = area / vpArea >= 0.015;
      const isWideBar = info.w / vw >= 0.6 && info.h >= 20;
      if (!isLargePanel && !isWideBar) continue;
      // Skip full-viewport or full-width main layout containers that only wrap multi-column children
      if (info.w / vw > 0.88 && info.h / vh > 0.55 && el.children.length > 0) continue;

      const xn = info.x / vw;
      const yn = info.y / vh;
      const wn = info.w / vw;
      const hn = info.h / vh;
      const bottom = yn + hn;

      let role = 'panel';
      if (yn < 0.1 && wn > 0.8 && hn < 0.12) {
        role = 'topbar';
      } else if (bottom > 0.95 && wn > 0.8 && hn < 0.15) {
        role = 'bottombar';
      } else if (hn > 0.5 && wn < 0.3) {
        role = 'sidebar';
      }

      candidates.push({
        x: xn,
        y: yn,
        w: wn,
        h: hn,
        area: area / vpArea,
        bg: info.cs.backgroundColor,
        role,
        tag: el.tagName.toLowerCase(),
      });
    }

    candidates.sort((a, b) => b.area - a.area);
    const kept = [];
    for (const cand of candidates) {
      const covered = kept.some((k) => {
        const ix1 = Math.max(k.x, cand.x);
        const iy1 = Math.max(k.y, cand.y);
        const ix2 = Math.min(k.x + k.w, cand.x + cand.w);
        const iy2 = Math.min(k.y + k.h, cand.y + cand.h);
        const ia = Math.max(0, ix2 - ix1) * Math.max(0, iy2 - iy1);
        const candArea = cand.w * cand.h;
        return candArea > 0 && ia / candArea > 0.9;
      });
      if (!covered) {
        kept.push(cand);
        if (kept.length >= 40) break;
      }
    }

    const bodyStyle = getComputedStyle(document.body);
    const headerEl = document.querySelector('header') || Array.from(document.querySelectorAll('div, nav')).find((el) => {
      const r = el.getBoundingClientRect();
      return r.top >= 0 && r.top <= 16 && r.width >= vw * 0.8 && r.height >= 24 && r.height <= 110;
    });

    const rgbToHexNorm = (s) => {
      const m = String(s || '').match(/^rgba?\(\s*(\d+),\s*(\d+),\s*(\d+)/i);
      if (!m) return String(s || '').toUpperCase();
      return '#' + [m[1], m[2], m[3]].map((n) => Number(n).toString(16).padStart(2, '0').toUpperCase()).join('');
    };

    const tokenCounts = Object.fromEntries(brandTokens.map((t) => [t, 0]));
    const fontHist = {};
    for (const el of document.querySelectorAll('body *')) {
      const cs = getComputedStyle(el);
      if (cs.display === 'none' || cs.visibility === 'hidden') continue;
      const hexFg = rgbToHexNorm(cs.color);
      const hexBg = rgbToHexNorm(cs.backgroundColor);
      if (tokenCounts[hexFg] !== undefined) tokenCounts[hexFg] += 1;
      if (tokenCounts[hexBg] !== undefined) tokenCounts[hexBg] += 1;
      if (el.childElementCount === 0 && el.textContent && el.textContent.trim().length > 0) {
        const fsPx = cs.fontSize || 'unknown';
        fontHist[fsPx] = (fontHist[fsPx] || 0) + 1;
      }
    }

    const topFontSizes = Object.entries(fontHist)
      .sort((a, b) => b[1] - a[1])
      .slice(0, 5)
      .map(([size, count]) => ({ size, count }));

    const scrollWidth = document.documentElement.scrollWidth || vw;
    const clientWidth = document.documentElement.clientWidth || vw;
    const canvases = Array.from(document.querySelectorAll('canvas')).map((c) => {
      const cs = getComputedStyle(c);
      const r = c.getBoundingClientRect();
      return {
        visible: cs.display !== 'none' && cs.visibility !== 'hidden' && Number(cs.opacity) !== 0,
        width: Math.round(r.width),
        height: Math.round(r.height),
        attrWidth: c.width,
        attrHeight: c.height,
      };
    });

    const outOfBoundsOverlays = [];
    for (const el of document.querySelectorAll('[role="dialog"], [role="alertdialog"], .bn-drawer, .bn-signal-toast')) {
      const cs = getComputedStyle(el);
      if (cs.display === 'none' || cs.visibility === 'hidden' || Number(cs.opacity) === 0) continue;
      const r = el.getBoundingClientRect();
      if (r.width <= 0 || r.height <= 0) {
        outOfBoundsOverlays.push({ selector: el.getAttribute('role') || el.className || el.tagName, width: r.width, height: r.height });
        continue;
      }
      if (r.left < -2 || r.right > vw + 2 || r.top < -2 || r.bottom > vh + 2) {
        outOfBoundsOverlays.push({
          selector: el.getAttribute('role') || el.className || el.tagName,
          left: Math.round(r.left),
          top: Math.round(r.top),
          right: Math.round(r.right),
          bottom: Math.round(r.bottom),
        });
      }
    }

    const fontFaces = Array.from(document.fonts || []).map((f) => ({
      family: String(f.family || ''),
      status: String(f.status || ''),
    }));
    const fontsCheckPassed =
      typeof document.fonts?.check === 'function'
        ? document.fonts.check('12px "BinanceNova"')
        : false;

    return {
      vw,
      vh,
      scrollWidth,
      clientWidth,
      theme: document.documentElement.getAttribute('data-theme') || 'dark',
      canvases,
      outOfBoundsOverlays,
      blocks: kept.map((b) => ({
        x: Math.round(b.x * 1000) / 1000,
        y: Math.round(b.y * 1000) / 1000,
        w: Math.round(b.w * 1000) / 1000,
        h: Math.round(b.h * 1000) / 1000,
        bg: b.bg,
        role: b.role,
      })),
      body: {
        background: bodyStyle.backgroundColor,
        color: bodyStyle.color,
        fontFamily: bodyStyle.fontFamily,
        fontFaces,
        fontsCheckPassed,
      },
      headerHeightPx: headerEl ? Math.round(headerEl.getBoundingClientRect().height) : null,
      tokenCounts,
      topFontSizes,
    };
  }, tokens);

  const fontStatus = evaluateBinanceNovaFontStatus({
    computedFontFamily: raw.body.fontFamily,
    fontFaces: raw.body.fontFaces,
    fontsCheckPassed: raw.body.fontsCheckPassed,
  });

  return {
    ...raw,
    blocks: raw.blocks.map((b) => ({ ...b, bg: rgbToHex(b.bg) })),
    body: {
      background: rgbToHex(raw.body.background),
      color: rgbToHex(raw.body.color),
      fontFamily: raw.body.fontFamily,
      fontStatus,
      hasBinanceNova: fontStatus.loaded,
    },
  };
}

export function evaluateProbeChecks(probe, options = {}) {
  const vw = Math.max(Number(probe?.clientWidth) || 0, Number(probe?.vw) || 0);
  const scrollWidth = Number(probe?.scrollWidth) || 0;
  const overflowPx = Math.max(0, scrollWidth - vw);
  const hasHorizontalOverflow = vw > 0 && overflowPx > 1;
  const zeroSizedCanvases = (probe?.canvases || []).filter(
    (c) => c.visible && (c.width <= 0 || c.height <= 0 || c.attrWidth <= 0 || c.attrHeight <= 0),
  );
  const outOfBoundsOverlays = Array.isArray(probe?.outOfBoundsOverlays) ? probe.outOfBoundsOverlays : [];
  const hasFontProbe = Boolean(
    probe?.body && (probe.body.fontStatus !== undefined || probe.body.hasBinanceNova !== undefined),
  );
  const requireBinanceNova = options.requireBinanceNova ?? hasFontProbe;
  const binanceNovaLoaded = Boolean(probe?.body?.fontStatus?.loaded ?? probe?.body?.hasBinanceNova);
  const fontFailed = Boolean(requireBinanceNova && !binanceNovaLoaded);
  return {
    passed:
      !hasHorizontalOverflow &&
      zeroSizedCanvases.length === 0 &&
      outOfBoundsOverlays.length === 0 &&
      !fontFailed,
    hasHorizontalOverflow,
    overflowPx,
    zeroSizedCanvases,
    outOfBoundsOverlays,
    requireBinanceNova,
    binanceNovaLoaded,
    fontFailed,
  };
}

export function evaluateRuntimeErrors(consoleErrors = [], pageErrors = []) {
  const consoleList = Array.isArray(consoleErrors) ? consoleErrors : [];
  const pageList = Array.isArray(pageErrors) ? pageErrors : [];
  return {
    passed: consoleList.length === 0 && pageList.length === 0,
    consoleErrorCount: consoleList.length,
    pageErrorCount: pageList.length,
    consoleErrors: consoleList,
    pageErrors: pageList,
  };
}

export function resolveUiParityExitCode({
  checksFailedCount = 0,
  allOfficialBlocked = false,
  allowOfficialBlocked = false,
} = {}) {
  if (checksFailedCount > 0) return 1;
  if (allOfficialBlocked && !allowOfficialBlocked) return 1;
  return 0;
}

export function escapeHtml(value) {
  return String(value ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

export function buildWireframeHtml(blocks, vw, vh, title) {
  const safeVw = Math.max(1, Math.round(Number(vw) || 0));
  const safeVh = Math.max(1, Math.round(Number(vh) || 0));
  const roleColor = {
    topbar: '#FCD535',
    bottombar: '#3861FB',
    sidebar: '#A855F7',
    panel: '#2EBD85',
  };
  const divs = blocks
    .map((b) => {
      const left = Math.round((Number(b.x) || 0) * safeVw);
      const top = Math.round((Number(b.y) || 0) * safeVh);
      const width = Math.max(2, Math.round((Number(b.w) || 0) * safeVw));
      const height = Math.max(2, Math.round((Number(b.h) || 0) * safeVh));
      const color = Object.hasOwn(roleColor, b.role) ? roleColor[b.role] : '#EAECEF';
      const safeRole = escapeHtml(b.role);
      return `<div style="position:fixed;left:${left}px;top:${top}px;width:${width}px;height:${height}px;border:2px solid ${color};background:${color}1a;box-sizing:border-box;color:#EAECEF;font:600 11px/1.2 monospace;padding:2px 4px;overflow:hidden;">${safeRole} ${width}×${height}</div>`;
    })
    .join('\n');
  return `<!doctype html><html><body style="margin:0;width:${safeVw}px;height:${safeVh}px;background:#0B0E11;overflow:hidden;position:relative;">
    ${divs}
    <div style="position:fixed;right:8px;bottom:6px;background:#181A20CC;color:#EAECEF;font:600 12px monospace;padding:3px 8px;border:1px solid #333B47;border-radius:4px;">${escapeHtml(title)}</div>
  </body></html>`;
}

function toDataUrlPng(filePath) {
  const b64 = fs.readFileSync(filePath).toString('base64');
  return `data:image/png;base64,${b64}`;
}

async function launchCrossPlatformChromium() {
  const candidates = process.platform === 'win32'
    ? [{ channel: 'msedge', headless: true }, { channel: 'chrome', headless: true }, { headless: true }]
    : [{ headless: true }, { channel: 'chrome', headless: true }, { channel: 'chromium', headless: true }];
  let lastErr;
  for (const opts of candidates) {
    try {
      return await chromium.launch(opts);
    } catch (err) {
      lastErr = err;
    }
  }
  throw lastErr;
}

export function buildCompareGridHtml(title, quadW, quadH, cells) {
  const safeQuadW = Math.max(1, Math.round(Number(quadW) || 0));
  const safeQuadH = Math.max(1, Math.round(Number(quadH) || 0));
  return `<!doctype html><html><body style="margin:0;padding:12px;background:#0B0E11;color:#EAECEF;font-family:Arial,sans-serif;">
      <div style="font-size:16px;font-weight:700;margin-bottom:10px;">${escapeHtml(title)}</div>
      <div style="display:grid;grid-template-columns:${safeQuadW}px ${safeQuadW}px;gap:12px;">
        ${cells
          .map(
            (c) => {
              const dataUrl = c.dataUrl ?? (c.file ? toDataUrlPng(c.file) : '');
              return `<div style="border:1px solid #333B47;border-radius:6px;overflow:hidden;background:#181A20;">
              <div style="padding:5px 8px;font-size:12px;font-weight:600;background:#202630;border-bottom:1px solid #333B47;">${escapeHtml(c.label)}</div>
              ${dataUrl ? `<img src="${escapeHtml(dataUrl)}" style="display:block;width:${safeQuadW}px;height:${safeQuadH}px;object-fit:contain;background:#0B0E11;" />` : `<div style="width:${safeQuadW}px;height:${safeQuadH}px;display:flex;align-items:center;justify-content:center;color:#F6465D;font-size:14px;">BLOCKED / N/A</div>`}
            </div>`;
            },
          )
          .join('')}
      </div>
    </body></html>`;
}

async function renderCompareGrid(browser, outPath, title, vp, files, writeShot = screenshotAtomic) {
  const quadW = vp.width >= 1000 ? 720 : 390;
  const quadH = Math.round((quadW / vp.width) * vp.height);
  const pageW = quadW * 2 + 36;
  const pageH = quadH * 2 + 120;

  const ctx = await browser.newContext({ viewport: { width: pageW, height: pageH } });
  try {
    const page = await ctx.newPage();
    const cells = [
      { label: 'Official Screenshot', file: files.officialShot },
      { label: 'Ours Screenshot', file: files.oursShot },
      { label: 'Official Wireframe', file: files.officialWire },
      { label: 'Ours Wireframe', file: files.oursWire },
    ];
    const html = buildCompareGridHtml(title, quadW, quadH, cells);
    await page.setContent(html, { waitUntil: 'load' });
    await writeShot(page, outPath, { fullPage: true });
  } finally {
    await ctx.close();
  }
}

async function run() {
  const opts = parseArgs(process.argv.slice(2));

  const selectedPages = PAGES.filter((p) => opts.pages.includes(p.id));
  const viewportFilter = opts.viewport === 'all' ? null : opts.viewport.split(',').map((s) => s.trim()).filter(Boolean);
  const selectedViewports = VIEWPORTS.filter(
    (v) => !viewportFilter || viewportFilter.includes(v.name),
  );
  const selectedThemes = opts.theme === 'all'
    ? ['dark', 'light']
    : opts.theme.split(',').map((s) => s.trim()).filter((t) => t === 'dark' || t === 'light');
  if (selectedPages.length === 0 || selectedViewports.length === 0 || selectedThemes.length === 0) {
    throw new Error('No matching pages, viewports, or themes selected.');
  }

  let snapshotDir = '';
  let previewProc = null;
  let browser;
  let outDirExistedBefore = false;
  let outDirPrepared = false;
  let reportWritten = false;
  const createdFiles = [];
  const writeShot = async (page, outPath, shotOpts = {}) => {
    await screenshotAtomic(page, outPath, shotOpts);
    createdFiles.push(outPath);
  };
  try {
    snapshotDir = await prepareIsolatedDistSnapshot(REPO_ROOT);
    const previewPort = opts.port > 0 ? opts.port : await allocateFreePort();
    const previewBaseUrl = `http://127.0.0.1:${previewPort}/`;
    previewProc = startPreviewServer(previewPort, snapshotDir);
    await waitForHttp200(previewBaseUrl);
    browser = await launchCrossPlatformChromium();

    outDirExistedBefore = fs.existsSync(opts.outDir);
    fs.mkdirSync(opts.outDir, { recursive: true });
    outDirPrepared = true;

    const results = [];
    let oursRenderedCount = 0;

    for (const pg of selectedPages) {
      for (const vp of selectedViewports) {
        const officialShotName = `official-${pg.id}-${vp.name}.png`;
        const oursShotName = `ours-${pg.id}-${vp.name}.png`;
        const officialWireName = `wire-official-${pg.id}-${vp.name}.png`;
        const oursWireName = `wire-ours-${pg.id}-${vp.name}.png`;
        const compareName = `compare-${pg.id}-${vp.name}.png`;

        const officialShotPath = path.join(opts.outDir, officialShotName);
        const oursShotPath = path.join(opts.outDir, oursShotName);
        const officialWirePath = path.join(opts.outDir, officialWireName);
        const oursWirePath = path.join(opts.outDir, oursWireName);
        const comparePath = path.join(opts.outDir, compareName);

        // 1. Official logged-out capture
        let officialStatus = 'OK';
        let officialProbe = null;
        const offCtx = await browser.newContext({
          viewport: { width: vp.width, height: vp.height },
          locale: 'zh-CN',
        });
        try {
          const offPage = await offCtx.newPage();
          await offPage.goto(pg.officialUrl, { waitUntil: 'domcontentloaded', timeout: 25000 });
          await offPage.waitForSelector('canvas, [class*="orderbook"], [class*="card"], article', { timeout: 10000 }).catch((err) => {
            console.warn(`[ui-parity] Official selector wait timed out for ${pg.id} (${vp.name}): ${err instanceof Error ? err.message : String(err)}`);
          });
          await offPage.waitForTimeout(5000);
          for (const btnText of ['接受', 'Accept', '同意']) {
            const btn = offPage.getByRole('button', { name: btnText, exact: true }).first();
            if (await btn.isVisible().catch(() => false)) {
              await btn.click().catch(() => { /* best-effort cookie banner dismiss */ });
              await offPage.waitForTimeout(500);
              break;
            }
          }
          const challengeCheck = await offPage.evaluate(() => `${document.title}\n${(document.body?.innerText || '').slice(0, 1500)}`);
          if (isChallenge(challengeCheck)) {
            officialStatus = 'BLOCKED';
          } else {
            await writeShot(offPage, officialShotPath, { fullPage: false });
            officialProbe = await extractPageProbe(offPage, BRAND_TOKENS);
            const wireCtx = await browser.newContext({ viewport: { width: vp.width, height: vp.height } });
            try {
              const wp = await wireCtx.newPage();
              await wp.setContent(buildWireframeHtml(officialProbe.blocks, vp.width, vp.height, `Official ${pg.id} ${vp.name}`));
              await writeShot(wp, officialWirePath);
            } finally {
              await wireCtx.close();
            }
          }
        } catch (err) {
          if (classifyOfficialCaptureError(err) === 'BLOCKED') {
            console.warn(`WARN: Official capture blocked for ${pg.id} (${vp.name}): ${String(err?.message || err)}`);
            officialStatus = 'BLOCKED';
          } else {
            throw err;
          }
        } finally {
          await offCtx.close();
        }

        // 2. Ours vite-preview capture (dark + light themes & drawer gate)
        const ourCtx = await browser.newContext({
          viewport: { width: vp.width, height: vp.height },
          locale: 'zh-CN',
        });
        let oursProbe = null;
        let oursLightProbe = null;
        let oursChecks = null;
        let oursLightChecks = null;
        let drawerCheck = null;
        let runtimeCheck = null;
        const consoleErrors = [];
        const pageErrors = [];
        const oursLightShotName = `ours-${pg.id}-${vp.name}-light.png`;
        const oursLightShotPath = path.join(opts.outDir, oursLightShotName);
        try {
          const ourPage = await ourCtx.newPage();
          ourPage.on('console', (msg) => {
            if (msg.type() === 'error') {
              const loc = msg.location()?.url;
              consoleErrors.push(loc ? `${msg.text()} (${loc})` : msg.text());
            }
          });
          ourPage.on('pageerror', (err) => {
            pageErrors.push(err instanceof Error ? err.message : String(err));
          });
          await ourPage.goto(previewBaseUrl, { waitUntil: 'domcontentloaded', timeout: 15000 });
          await ourPage.waitForFunction(
            () => {
              const r = document.getElementById('root');
              return Boolean(r && r.innerText && r.innerText.trim().length > 0);
            },
            { timeout: 10000 },
          );
          const tabLabel = pg.oursTabs[vp.name] || pg.oursTabs.desktop;
          const tabBtn = ourPage.getByRole('button', { name: tabLabel, exact: true }).first();
          await tabBtn.click({ timeout: 5000 });
          if (pg.oursSubTab) {
            const subTabBtn = ourPage.getByRole('tab', { name: pg.oursSubTab, exact: true }).first();
            await subTabBtn.waitFor({ state: 'visible', timeout: 5000 });
            await subTabBtn.click({ timeout: 5000 });
            await ourPage
              .getByText(/链上 P 小将 · 枯坐抓金狗雷达/)
              .first()
              .waitFor({ state: 'visible', timeout: 8000 });
          }
          await ourPage.waitForTimeout(2000);

          if (selectedThemes.includes('dark')) {
            await writeShot(ourPage, oursShotPath, { fullPage: false });
            oursProbe = await extractPageProbe(ourPage, BRAND_TOKENS);
            oursChecks = evaluateProbeChecks(oursProbe, { requireBinanceNova: true });
            oursRenderedCount += 1;
            const wireCtx = await browser.newContext({ viewport: { width: vp.width, height: vp.height } });
            try {
              const wp = await wireCtx.newPage();
              await wp.setContent(buildWireframeHtml(oursProbe.blocks, vp.width, vp.height, `Ours ${pg.id} ${vp.name}`));
              await writeShot(wp, oursWirePath);
            } finally {
              await wireCtx.close();
            }
          }

          if (selectedThemes.includes('light')) {
            const themeBtn = ourPage.getByRole('button', { name: '切换主题', exact: true }).first();
            await themeBtn.click({ timeout: 5000 });
            await ourPage.waitForFunction(
              () => document.documentElement.getAttribute('data-theme') === 'light',
              { timeout: 5000 },
            );
            await ourPage.waitForTimeout(300);
            await writeShot(ourPage, oursLightShotPath, { fullPage: false });
            oursLightProbe = await extractPageProbe(ourPage, LIGHT_BRAND_TOKENS);
            oursLightChecks = evaluateProbeChecks(oursLightProbe, { requireBinanceNova: true });
            oursRenderedCount += 1;
            if (!fs.existsSync(oursWirePath)) {
              const wireCtx = await browser.newContext({ viewport: { width: vp.width, height: vp.height } });
              try {
                const wp = await wireCtx.newPage();
                await wp.setContent(buildWireframeHtml(oursLightProbe.blocks, vp.width, vp.height, `Ours ${pg.id} ${vp.name} light`));
                await writeShot(wp, oursWirePath);
              } finally {
                await wireCtx.close();
              }
            }
          }

          if (pg.id === 'futures') {
            const settingsBtn = ourPage.getByRole('button', { name: /系统设置.*网络|通知与语音电话配置/ }).first();
            await settingsBtn.click({ timeout: 5000 });
            await ourPage.waitForSelector('[role="dialog"]', { timeout: 5000 });
            const drawerProbe = await extractPageProbe(ourPage, selectedThemes.includes('light') ? LIGHT_BRAND_TOKENS : BRAND_TOKENS);
            drawerCheck = evaluateProbeChecks(drawerProbe, { requireBinanceNova: true });
            await ourPage.keyboard.press('Escape');
            await ourPage.waitForSelector('[role="dialog"]', { state: 'detached', timeout: 5000 }).catch((err) => {
              console.warn(`[ui-parity] Settings dialog detach wait timed out: ${err instanceof Error ? err.message : String(err)}`);
            });
          }
          runtimeCheck = evaluateRuntimeErrors(consoleErrors, pageErrors);
        } finally {
          await ourCtx.close();
        }

        const primaryProbe = oursProbe ?? oursLightProbe;
        await renderCompareGrid(
          browser,
          comparePath,
          `${pg.label} (${pg.id} · ${vp.name} ${vp.width}x${vp.height})`,
          vp,
          {
            officialShot: officialStatus === 'OK' && fs.existsSync(officialShotPath) ? officialShotPath : null,
            oursShot: fs.existsSync(oursShotPath)
              ? oursShotPath
              : fs.existsSync(oursLightShotPath)
                ? oursLightShotPath
                : null,
            officialWire: officialStatus === 'OK' && fs.existsSync(officialWirePath) ? officialWirePath : null,
            oursWire: fs.existsSync(oursWirePath) ? oursWirePath : null,
          },
          writeShot,
        );

        let comparison = null;
        if (officialStatus === 'OK' && officialProbe && primaryProbe) {
          const blockMatch = matchBlocks(officialProbe.blocks, primaryProbe.blocks);
          const offCols = deriveColumns(officialProbe.blocks, deriveMainBand(officialProbe.blocks), vp.width);
          const ourCols = deriveColumns(primaryProbe.blocks, deriveMainBand(primaryProbe.blocks), vp.width);
          const cols = columnDiff(offCols, ourCols, vp.width);
          const bands = bandDiff(
            deriveBands(officialProbe.blocks, vp.height),
            deriveBands(primaryProbe.blocks, vp.height),
          );
          comparison = {
            layoutScore: blockMatch.layoutScore,
            columns: cols,
            bands,
            missingInOurs: blockMatch.missingInOurs.slice(0, 8),
            extraInOurs: blockMatch.extraInOurs.slice(0, 8),
            tokens: {
              bodyBg: { official: officialProbe.body.background, ours: primaryProbe.body.background, match: officialProbe.body.background === primaryProbe.body.background },
              bodyColor: { official: officialProbe.body.color, ours: primaryProbe.body.color, match: officialProbe.body.color === primaryProbe.body.color },
              binanceNova: { official: officialProbe.body.hasBinanceNova, ours: primaryProbe.body.hasBinanceNova, match: officialProbe.body.hasBinanceNova === primaryProbe.body.hasBinanceNova },
              headerHeightPx: {
                official: officialProbe.headerHeightPx,
                ours: primaryProbe.headerHeightPx,
                deltaPx: officialProbe.headerHeightPx !== null && primaryProbe.headerHeightPx !== null ? primaryProbe.headerHeightPx - officialProbe.headerHeightPx : null,
              },
              tokenCounts: {
                official: officialProbe.tokenCounts,
                ours: primaryProbe.tokenCounts,
              },
              topFontSizes: {
                official: officialProbe.topFontSizes,
                ours: primaryProbe.topFontSizes,
              },
            },
          };
        }

        results.push({
          page: pg.id,
          label: pg.label,
          viewport: vp.name,
          size: `${vp.width}x${vp.height}`,
          officialStatus,
          images: {
            compare: compareName,
            officialShot: officialStatus === 'OK' ? officialShotName : null,
            oursShot: fs.existsSync(oursShotPath) ? oursShotName : null,
            oursLightShot: fs.existsSync(oursLightShotPath) ? oursLightShotName : null,
            officialWire: officialStatus === 'OK' ? officialWireName : null,
            oursWire: fs.existsSync(oursWirePath) ? oursWireName : null,
          },
          checks: {
            dark: oursChecks,
            light: oursLightChecks,
            drawer: drawerCheck,
            runtime: runtimeCheck,
          },
          probes: {
            dark: oursProbe ? { body: oursProbe.body, tokenCounts: oursProbe.tokenCounts, topFontSizes: oursProbe.topFontSizes, canvasCount: oursProbe.canvases.length } : null,
            light: oursLightProbe ? { body: oursLightProbe.body, tokenCounts: oursLightProbe.tokenCounts, topFontSizes: oursLightProbe.topFontSizes, canvasCount: oursLightProbe.canvases.length } : null,
          },
          comparison,
        });
      }
    }

    if (oursRenderedCount === 0) {
      throw new Error('Our app rendered blank across all requested views under vite preview.');
    }

    const comparedCount = results.filter((r) => r.officialStatus === 'OK' && r.comparison).length;
    const allOfficialBlocked = comparedCount === 0;
    const checksFailedCount = results.filter(
      (r) =>
        (r.checks.dark && !r.checks.dark.passed) ||
        (r.checks.light && !r.checks.light.passed) ||
        (r.checks.drawer && !r.checks.drawer.passed) ||
        (r.checks.runtime && !r.checks.runtime.passed),
    ).length;
    const runtimeErrorsCount = results.filter(
      (r) => r.checks.runtime && !r.checks.runtime.passed,
    ).length;
    const report = {
      generatedAt: new Date().toISOString(),
      comparedCount,
      allOfficialBlocked,
      checksFailedCount,
      runtimeErrorsCount,
      results,
    };
    const reportJsonPath = path.join(opts.outDir, 'report.json');
    writeFileAtomic(reportJsonPath, JSON.stringify(report, null, 2), 'utf8');
    createdFiles.push(reportJsonPath);

    const md = ['# UI Overall Layout Parity Report', '', `Generated: ${report.generatedAt}`, ''];
    for (const r of results) {
      md.push(`## ${r.label} (\`${r.page}\` · \`${r.viewport}\` ${r.size})`);
      md.push(`- Compare Image: \`${r.images.compare}\``);
      const checkBadges = [
        r.checks.dark ? `dark=${r.checks.dark.passed ? 'PASS' : `FAIL(overflow=${r.checks.dark.overflowPx}px,zeroCanvas=${r.checks.dark.zeroSizedCanvases.length},outOverlays=${r.checks.dark.outOfBoundsOverlays.length},fontFailed=${Boolean(r.checks.dark.fontFailed)})`}` : null,
        r.checks.light ? `light=${r.checks.light.passed ? 'PASS' : `FAIL(overflow=${r.checks.light.overflowPx}px,zeroCanvas=${r.checks.light.zeroSizedCanvases.length},outOverlays=${r.checks.light.outOfBoundsOverlays.length},fontFailed=${Boolean(r.checks.light.fontFailed)})`}` : null,
        r.checks.drawer ? `drawer=${r.checks.drawer.passed ? 'PASS' : `FAIL(fontFailed=${Boolean(r.checks.drawer.fontFailed)})`}` : null,
        r.checks.runtime ? `runtime=${r.checks.runtime.passed ? 'PASS' : `FAIL(console=${r.checks.runtime.consoleErrorCount},pageerror=${r.checks.runtime.pageErrorCount})`}` : null,
      ].filter(Boolean);
      if (checkBadges.length > 0) {
        md.push(`- Runtime Checks: ${checkBadges.join(' · ')}`);
      }
      if (r.probes?.dark?.topFontSizes?.length) {
        md.push(`- Dark Top Font Sizes: ${r.probes.dark.topFontSizes.map((f) => `${f.size}(${f.count})`).join(', ')}`);
      }
      if (r.probes?.light) {
        md.push(`- Light Body BG: \`${r.probes.light.body.background}\`, Top Font Sizes: ${(r.probes.light.topFontSizes || []).map((f) => `${f.size}(${f.count})`).join(', ')}`);
      }
      if (r.officialStatus !== 'OK' || !r.comparison) {
        md.push(`- Status: **${r.officialStatus}** (official page unavailable/challenge-gated without login)`);
        md.push('');
        continue;
      }
      const c = r.comparison;
      md.push(`- **layoutScore**: **${c.layoutScore}%**`);
      md.push(`- **Columns**: official=${c.columns.officialCount}, ours=${c.columns.oursCount}${c.columns.countMismatch ? ' (MISMATCH)' : ''}`);
      md.push('');
      md.push('| Probe / Region | Official | Ours | Δ / Match |');
      md.push('| --- | --- | --- | --- |');
      for (const col of c.columns.rows) {
        md.push(`| Column ${col.column} | ${col.official} | ${col.ours} | ${col.deltaPx === null ? 'missing/extra' : `${col.deltaPx >= 0 ? '+' : ''}${col.deltaPx}px`} (${col.mismatch ? 'MISMATCH' : 'OK'}) |`);
      }
      for (const b of c.bands) {
        md.push(`| Band ${b.name} | ${b.officialPx ?? 'none'}px | ${b.oursPx ?? 'none'}px | ${b.deltaPx === null ? 'missing/extra' : `${b.deltaPx >= 0 ? '+' : ''}${b.deltaPx}px`} (${b.mismatch ? 'MISMATCH' : 'OK'}) |`);
      }
      md.push(`| Body BG | ${c.tokens.bodyBg.official} | ${c.tokens.bodyBg.ours} | ${c.tokens.bodyBg.match ? 'OK' : 'MISMATCH'} |`);
      md.push(`| Body Text | ${c.tokens.bodyColor.official} | ${c.tokens.bodyColor.ours} | ${c.tokens.bodyColor.match ? 'OK' : 'MISMATCH'} |`);
      md.push(`| Font BinanceNova | ${c.tokens.binanceNova.official} | ${c.tokens.binanceNova.ours} | ${c.tokens.binanceNova.match ? 'OK' : 'MISMATCH'} |`);
      if (c.tokens.tokenCounts) {
        const topOurTokens = Object.entries(c.tokens.tokenCounts.ours || {})
          .filter(([, count]) => count > 0)
          .sort((a, b) => b[1] - a[1])
          .slice(0, 6)
          .map(([tok, count]) => `${tok}:${count}`)
          .join(', ');
        const topOffTokens = Object.entries(c.tokens.tokenCounts.official || {})
          .filter(([, count]) => count > 0)
          .sort((a, b) => b[1] - a[1])
          .slice(0, 6)
          .map(([tok, count]) => `${tok}:${count}`)
          .join(', ');
        md.push(`| Brand Tokens (Top) | ${topOffTokens || 'none'} | ${topOurTokens || 'none'} | INFO |`);
      }
      if (c.tokens.topFontSizes) {
        const offFs = (c.tokens.topFontSizes.official || []).map((f) => `${f.size}:${f.count}`).join(', ');
        const ourFs = (c.tokens.topFontSizes.ours || []).map((f) => `${f.size}:${f.count}`).join(', ');
        md.push(`| Top Font Sizes | ${offFs || 'none'} | ${ourFs || 'none'} | INFO |`);
      }
      md.push('');
      if (c.missingInOurs.length > 0) {
        md.push(`- Missing in ours (${c.missingInOurs.length}): ${c.missingInOurs.map((m) => `${m.role}@(${m.x},${m.y})[${m.w}x${m.h}]`).join(', ')}`);
      }
      if (c.extraInOurs.length > 0) {
        md.push(`- Extra in ours (${c.extraInOurs.length}): ${c.extraInOurs.map((m) => `${m.role}@(${m.x},${m.y})[${m.w}x${m.h}]`).join(', ')}`);
      }
      md.push('');
    }
    const reportMdPath = path.join(opts.outDir, 'report.md');
    writeFileAtomic(reportMdPath, md.join('\n'), 'utf8');
    createdFiles.push(reportMdPath);
    reportWritten = true;
    if (allOfficialBlocked) {
      console.warn('WARN: All official Binance pages were BLOCKED; 0 layout comparisons completed.');
    }
    if (checksFailedCount > 0) {
      console.warn(`WARN: ${checksFailedCount} page/viewport checks failed overflow/canvas/overlay/font/runtime assertions.`);
    }
    const exitCode = resolveUiParityExitCode({
      checksFailedCount,
      allOfficialBlocked,
      allowOfficialBlocked: opts.allowOfficialBlocked,
    });
    const ok = exitCode === 0;
    console.log(JSON.stringify({ ok, comparedCount, allOfficialBlocked, checksFailedCount, runtimeErrorsCount, count: results.length, outDir: path.relative(REPO_ROOT, opts.outDir) }, null, 2));
    if (exitCode !== 0) {
      process.exitCode = exitCode;
    }
  } finally {
    if (browser) {
      await browser.close().catch(() => { /* best-effort browser close */ });
    }
    stopChild(previewProc);
    if (snapshotDir && fs.existsSync(snapshotDir)) {
      fs.rmSync(snapshotDir, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
    }
    if (outDirPrepared && !reportWritten) {
      cleanupIncompleteOutDir(opts.outDir, { existedBefore: outDirExistedBefore, createdFiles });
    }
  }
}

const isMain =
  Boolean(process.argv[1]) &&
  isCliEntrypoint(import.meta.url, path.resolve(process.argv[1]));

if (isMain) {
  run().catch((err) => {
    console.error(err);
    process.exit(1);
  });
}
