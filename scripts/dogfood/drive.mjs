import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { connectMainPage, DEFAULT_DESKTOP_VIEWPORT, setScenarioViewport } from './lib/cdp.mjs';
import { readJsonSafe, screenshotAtomic, writeFileAtomic } from '../lib/atomic-fs.mjs';
import { parseCliArgs } from '../lib/cli-args.mjs';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPT_DIR, '..', '..');
const AI_USER_DIR = path.join(REPO_ROOT, 'dogfood-runs', 'ai-user');
const VIEWPORT_FILE = path.join(AI_USER_DIR, 'viewport.json');
const PERF_FILE = path.join(AI_USER_DIR, 'last-perf.json');

const ELEMENT_SELECTOR =
  'button, a, input, select, textarea, [role="button"], [role="tab"], .ct-card, .sq-post-card, .ac-lesson-item';

function parseCli(argv) {
  const { values, positional } = parseCliArgs(argv);
  const port = values.port ? Number(values.port) : 9333;
  const [cmd, ...rest] = positional;
  if (!cmd) {
    throw new Error(
      'Usage: node scripts/dogfood/drive.mjs [--port 9333] <elements|click-index|click-text|type|press|scroll|text|shot|viewport|perf> [args]',
    );
  }
  return { port, cmd, args: rest };
}

function formatStamp() {
  const now = new Date();
  const pad = (n) => String(n).padStart(2, '0');
  const day = `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}`;
  const time = `${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`;
  return { day, time };
}

async function applyPersistedViewport(page) {
  if (!fs.existsSync(VIEWPORT_FILE)) return null;
  try {
    const vp = JSON.parse(fs.readFileSync(VIEWPORT_FILE, 'utf8'));
    if (Number(vp.width) > 0 && Number(vp.height) > 0) {
      const { applied } = await setScenarioViewport(page, {
        width: Number(vp.width),
        height: Number(vp.height),
        mobile: Number(vp.width) <= 600,
      });
      if (applied) return vp;
    }
  } catch (err) {
    console.warn(
      `[drive] Failed to apply persisted viewport from ${VIEWPORT_FILE}: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
  return null;
}

function recordLastPerf(cmd, durationMs) {
  writeFileAtomic(
    PERF_FILE,
    JSON.stringify({ cmd, durationMs, at: new Date().toISOString() }, null, 2),
    'utf8',
  );
}

const { port, cmd, args } = parseCli(process.argv.slice(2));
fs.mkdirSync(AI_USER_DIR, { recursive: true });

let browser;
const t0 = Date.now();
try {
  const conn = await connectMainPage(port, 15000);
  browser = conn.browser;
  const page = conn.page;
  await applyPersistedViewport(page);

  if (cmd === 'elements') {
    const items = await page.evaluate((sel) => {
      const nodes = Array.from(document.querySelectorAll(sel));
      const visible = [];
      for (const el of nodes) {
        const rect = el.getBoundingClientRect();
        const style = getComputedStyle(el);
        if (rect.width <= 0 || rect.height <= 0 || style.visibility === 'hidden' || style.display === 'none') {
          continue;
        }
        const text = (el.innerText || el.value || el.getAttribute('placeholder') || '').replace(/\s+/g, ' ').trim();
        const role = el.getAttribute('role') || el.tagName.toLowerCase();
        const ariaLabel = el.getAttribute('aria-label') || '';
        visible.push({
          index: visible.length,
          tag: el.tagName.toLowerCase(),
          role,
          text: text.slice(0, 80),
          ariaLabel: ariaLabel.slice(0, 60),
          rect: { x: Math.round(rect.x), y: Math.round(rect.y), w: Math.round(rect.width), h: Math.round(rect.height) },
        });
        if (visible.length >= 80) break;
      }
      return visible;
    }, ELEMENT_SELECTOR);
    console.log(JSON.stringify({ ok: true, count: items.length, elements: items }));
  } else if (cmd === 'click-index') {
    const idx = Number(args[0]);
    if (!Number.isInteger(idx) || idx < 0) {
      throw new Error(`Invalid index: ${args[0]}`);
    }
    const target = await page.evaluate(
      ({ sel, targetIdx }) => {
        const nodes = Array.from(document.querySelectorAll(sel));
        const visible = [];
        for (const el of nodes) {
          const rect = el.getBoundingClientRect();
          const style = getComputedStyle(el);
          if (rect.width <= 0 || rect.height <= 0 || style.visibility === 'hidden' || style.display === 'none') {
            continue;
          }
          if (visible.length === targetIdx) {
            el.scrollIntoView({ block: 'center', inline: 'nearest' });
            const r = el.getBoundingClientRect();
            return {
              x: r.left + r.width / 2,
              y: r.top + r.height / 2,
              text: (el.innerText || el.getAttribute('aria-label') || el.tagName).replace(/\s+/g, ' ').trim().slice(0, 80),
            };
          }
          visible.push(el);
        }
        return null;
      },
      { sel: ELEMENT_SELECTOR, targetIdx: idx },
    );
    if (!target) {
      throw new Error(`No visible element at index ${idx}`);
    }
    await page.mouse.click(target.x, target.y);
    await page.waitForTimeout(250);
    const durationMs = Date.now() - t0;
    recordLastPerf(cmd, durationMs);
    console.log(JSON.stringify({ ok: true, clickedIndex: idx, text: target.text, durationMs }));
  } else if (cmd === 'click-text') {
    const query = args.join(' ').trim();
    if (!query) throw new Error('click-text requires a text argument');
    const target = await page.evaluate(
      ({ sel, q }) => {
        const nodes = Array.from(document.querySelectorAll(sel));
        const visible = nodes.filter((el) => {
          const rect = el.getBoundingClientRect();
          const style = getComputedStyle(el);
          return rect.width > 0 && rect.height > 0 && style.visibility !== 'hidden' && style.display !== 'none';
        });
        const labelOf = (el) =>
          (el.innerText || el.getAttribute('aria-label') || el.getAttribute('title') || '')
            .replace(/\s+/g, ' ')
            .trim();
        const match =
          visible.find((el) => labelOf(el) === q) ||
          visible.find((el) => labelOf(el).includes(q));
        if (!match) return null;
        match.scrollIntoView({ block: 'center', inline: 'nearest' });
        const r = match.getBoundingClientRect();
        return { x: r.left + r.width / 2, y: r.top + r.height / 2, text: labelOf(match).slice(0, 80) };
      },
      { sel: ELEMENT_SELECTOR, q: query },
    );
    if (!target) {
      throw new Error(`No visible clickable element matching text: "${query}"`);
    }
    await page.mouse.click(target.x, target.y);
    await page.waitForTimeout(250);
    const durationMs = Date.now() - t0;
    recordLastPerf(cmd, durationMs);
    console.log(JSON.stringify({ ok: true, matched: target.text, durationMs }));
  } else if (cmd === 'type') {
    const css = args[0];
    const text = args.slice(1).join(' ');
    if (!css) throw new Error('type requires <css> <text>');
    const loc = page.locator(css).first();
    await loc.waitFor({ state: 'visible', timeout: 5000 });
    await loc.fill(text);
    const durationMs = Date.now() - t0;
    recordLastPerf(cmd, durationMs);
    console.log(JSON.stringify({ ok: true, selector: css, length: text.length, durationMs }));
  } else if (cmd === 'press') {
    const key = args[0];
    if (!key) throw new Error('press requires <Key>');
    await page.keyboard.press(key);
    await page.waitForTimeout(150);
    const durationMs = Date.now() - t0;
    recordLastPerf(cmd, durationMs);
    console.log(JSON.stringify({ ok: true, key, durationMs }));
  } else if (cmd === 'scroll') {
    const dy = Number(args[0] ?? 400);
    if (!Number.isFinite(dy)) throw new Error(`Invalid scroll delta: ${args[0]}`);
    await page.mouse.wheel(0, dy);
    await page.waitForTimeout(200);
    const scrollY = await page.evaluate(() => window.scrollY);
    console.log(JSON.stringify({ ok: true, dy, scrollY }));
  } else if (cmd === 'text') {
    const summary = await page.evaluate(() => {
      const root = document.getElementById('root');
      const raw = root ? root.innerText.trim() : '';
      return {
        title: document.title,
        url: window.location.href,
        totalLength: raw.length,
        text: raw.slice(0, 4000),
      };
    });
    console.log(JSON.stringify({ ok: true, ...summary }));
  } else if (cmd === 'shot') {
    const rawLabel = (args[0] || 'snap').replace(/[^a-zA-Z0-9_-]/g, '-').slice(0, 48) || 'snap';
    const { day, time } = formatStamp();
    const dayDir = path.join(AI_USER_DIR, day);
    fs.mkdirSync(dayDir, { recursive: true });
    const absPath = path.join(dayDir, `${time}-${rawLabel}.png`);
    await screenshotAtomic(page, absPath, { fullPage: false, timeout: 10000 });
    const relPath = path.relative(REPO_ROOT, absPath).replace(/\\/g, '/');
    console.log(JSON.stringify({ ok: true, path: relPath }));
  } else if (cmd === 'viewport') {
    const ctx = typeof page.context === 'function' ? page.context() : null;
    const cdp =
      ctx && typeof ctx.newCDPSession === 'function'
        ? await ctx.newCDPSession(page).catch(() => null)
        : null;
    if (args[0] === 'reset') {
      if (cdp) {
        await cdp.send('Emulation.clearDeviceMetricsOverride');
      } else if (typeof page.setViewportSize === 'function') {
        await page.setViewportSize(DEFAULT_DESKTOP_VIEWPORT);
      }
      if (fs.existsSync(VIEWPORT_FILE)) fs.unlinkSync(VIEWPORT_FILE);
      console.log(JSON.stringify({ ok: true, mode: 'reset' }));
    } else {
      const width = Number(args[0]);
      const height = Number(args[1]);
      if (!Number.isFinite(width) || !Number.isFinite(height) || width <= 0 || height <= 0) {
        throw new Error('viewport requires <width> <height> or reset');
      }
      if (cdp) {
        await cdp.send('Emulation.setDeviceMetricsOverride', {
          width,
          height,
          deviceScaleFactor: 1,
          mobile: width <= 600,
        });
      } else if (typeof page.setViewportSize === 'function') {
        await page.setViewportSize({ width, height });
      } else {
        throw new Error('Viewport resize is unsupported on this driver');
      }
      writeFileAtomic(VIEWPORT_FILE, JSON.stringify({ width, height }), 'utf8');
      await page.waitForTimeout(200);
      console.log(JSON.stringify({ ok: true, width, height }));
    }
  } else if (cmd === 'perf') {
    const nav = await page.evaluate(() => {
      const entry = performance.getEntriesByType('navigation')[0];
      if (!entry) return null;
      return {
        domContentLoadedMs: Math.round(entry.domContentLoadedEventEnd),
        loadEventMs: Math.round(entry.loadEventEnd),
        domInteractiveMs: Math.round(entry.domInteractive),
      };
    });
    const lastAction = readJsonSafe(PERF_FILE, null);
    console.log(JSON.stringify({ ok: true, navigation: nav, lastAction }));
  } else {
    throw new Error(`Unknown drive command: ${cmd}`);
  }
} finally {
  if (browser) {
    await browser.close().catch(() => { /* best-effort CDP browser disconnect */ });
  }
}
