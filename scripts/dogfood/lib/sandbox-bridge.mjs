import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPT_DIR, '..', '..', '..');

function readJsonQuiet(filePath) {
  try {
    if (!fs.existsSync(filePath)) return null;
    return JSON.parse(fs.readFileSync(filePath, 'utf8'));
  } catch {
    return null;
  }
}

/**
 * Resolves the sandbox bridge authentication token from env vars or `sandbox-instance*.json`.
 */
export function resolveSandboxBridgeToken(port = 9333, explicitToken = '', repoRoot = REPO_ROOT) {
  if (explicitToken && explicitToken.trim()) return explicitToken.trim();
  if (process.env.BCM_SANDBOX_BRIDGE_TOKEN && process.env.BCM_SANDBOX_BRIDGE_TOKEN.trim()) {
    return process.env.BCM_SANDBOX_BRIDGE_TOKEN.trim();
  }
  const runsDir = path.join(repoRoot, 'dogfood-runs');
  const candidates = [
    port === 9333
      ? path.join(runsDir, 'sandbox-instance.json')
      : path.join(runsDir, `sandbox-instance-${port}.json`),
    path.join(runsDir, 'sandbox-instance.json'),
  ];
  for (const cand of candidates) {
    const data = readJsonQuiet(cand);
    const tok = data?.bridge_token || data?.token;
    if (typeof tok === 'string' && tok.trim() && (!data?.port || Number(data.port) === Number(port))) {
      return tok.trim();
    }
  }
  return '';
}

function bridgeHttpRequest({ port, method = 'GET', reqPath = '/health', token = '', body = null, timeoutMs = 10000 }) {
  return new Promise((resolve, reject) => {
    const payload = body === null ? null : Buffer.from(JSON.stringify(body), 'utf8');
    const headers = {
      'X-BCM-Bridge-Token': token,
    };
    if (payload) {
      headers['Content-Type'] = 'application/json';
      headers['Content-Length'] = String(payload.length);
    }
    const req = http.request(
      {
        hostname: '127.0.0.1',
        port: Number(port),
        path: reqPath,
        method,
        headers,
        timeout: timeoutMs,
      },
      (res) => {
        const chunks = [];
        res.on('data', (c) => chunks.push(c));
        res.on('end', () => {
          const buf = Buffer.concat(chunks);
          const contentType = String(res.headers['content-type'] || '');
          resolve({
            statusCode: res.statusCode || 0,
            contentType,
            body: buf,
          });
        });
      },
    );
    req.on('timeout', () => {
      req.destroy(new Error(`Sandbox bridge ${method} ${reqPath} timed out after ${timeoutMs}ms`));
    });
    req.on('error', reject);
    if (payload) {
      req.write(payload);
    }
    req.end();
  });
}

export async function probeSandboxBridge(port = 9333, { token = '', timeoutMs = 3000, includeDom = false, repoRoot = REPO_ROOT } = {}) {
  const resolvedToken = resolveSandboxBridgeToken(port, token, repoRoot);
  if (!resolvedToken) return null;
  try {
    const reqPath = includeDom ? '/health?dom=1' : '/health';
    const res = await bridgeHttpRequest({
      port,
      method: 'GET',
      reqPath,
      token: resolvedToken,
      timeoutMs,
    });
    if (res.statusCode !== 200) return null;
    const parsed = JSON.parse(res.body.toString('utf8'));
    if (!parsed?.ok) return null;
    return parsed;
  } catch {
    return null;
  }
}

export function serializeMatcher(matcher) {
  if (matcher === undefined || matcher === null) return null;
  if (matcher instanceof RegExp) {
    return { kind: 're', value: matcher.source, flags: matcher.flags };
  }
  return { kind: 'str', value: String(matcher) };
}

// Browser-side locator & interaction helper stringified and evaluated inside WKWebView.
const BROWSER_DOM_HELPERS = `
const __domHelpers = (() => {
const __normalizeText = (s) => String(s ?? '').replace(/\\s+/g, ' ').trim();
const __matches = (actual, matcher, exact = false) => {
  if (!matcher) return true;
  const text = __normalizeText(actual);
  if (matcher.kind === 're') {
    const flags = (matcher.flags || '').replace('g', '');
    return new RegExp(matcher.value, flags).test(text);
  }
  const needle = __normalizeText(matcher.value);
  return exact ? text === needle : text.includes(needle);
};
const __isVisible = (el) => {
  if (!el || !(el instanceof Element) || !el.isConnected) return false;
  const style = getComputedStyle(el);
  if (style.display === 'none' || style.visibility === 'hidden' || style.opacity === '0') return false;
  const rect = el.getBoundingClientRect();
  return rect.width > 0 && rect.height > 0;
};
const __accessibleName = (el) => {
  const aria = el.getAttribute('aria-label');
  if (aria) return __normalizeText(aria);
  const labelledBy = el.getAttribute('aria-labelledby');
  if (labelledBy) {
    const parts = labelledBy.split(/\\s+/).map((id) => document.getElementById(id)?.innerText || '').join(' ');
    if (__normalizeText(parts)) return __normalizeText(parts);
  }
  if (el.tagName === 'INPUT' && (el.type === 'button' || el.type === 'submit' || el.type === 'reset')) {
    return __normalizeText(el.value);
  }
  const text = __normalizeText(el.innerText || el.textContent || '');
  if (text) return text;
  const title = el.getAttribute('title');
  return __normalizeText(title || '');
};
const __resolveChainFrom = (roots, steps) => {
  let current = roots;
  for (const step of steps) {
    current = __resolveStep(current, step);
    if (current.length === 0) break;
  }
  return current;
};
const __resolveStep = (roots, step) => {
  const out = [];
  const seen = new Set();
  const pushUnique = (el) => {
    if (el && !seen.has(el)) {
      seen.add(el);
      out.push(el);
    }
  };
  if (step.kind === 'or') {
    for (const el of __resolveChainFrom(roots, step.left || [])) pushUnique(el);
    for (const el of __resolveChainFrom(roots, step.right || [])) pushUnique(el);
  } else {
  for (const root of roots) {
    if (!root || typeof root.querySelectorAll !== 'function') continue;
    if (step.kind === 'css') {
      const sel = String(step.selector || '').trim();
      if (sel.startsWith('text=')) {
        const rawPat = sel.slice(5);
        let matcher;
        const reMatch = rawPat.match(/^\\/(.+)\\/([a-z]*)$/i);
        if (reMatch) {
          matcher = { kind: 're', value: reMatch[1], flags: reMatch[2] || '' };
        } else {
          matcher = { kind: 'str', value: rawPat.replace(/^["']|["']$/g, '') };
        }
        const candidates = Array.from(root.querySelectorAll('*')).filter((el) => {
          if (!__isVisible(el)) return false;
          const ownText = __normalizeText(el.innerText || el.textContent || '');
          if (!__matches(ownText, matcher, false)) return false;
          const childHas = Array.from(el.children).some((ch) => __isVisible(ch) && __matches(ch.innerText || ch.textContent || '', matcher, false));
          return !childHas;
        });
        for (const el of candidates) {
          if (!step.hasText || __matches(el.innerText || el.textContent || '', step.hasText, false)) {
            pushUnique(el);
          }
        }
        continue;
      }
      const branches = sel.split(',').map((s) => s.trim()).filter(Boolean);
      for (const branch of branches) {
        const needVisible = /:visible\\b/.test(branch);
        const cleanCss = branch.replace(/:visible\\b/g, '').trim() || '*';
        let found = [];
        try {
          found = Array.from(root.querySelectorAll(cleanCss));
        } catch (_) {
          found = [];
        }
        for (const el of found) {
          if (needVisible && !__isVisible(el)) continue;
          if (step.hasText && !__matches(el.innerText || el.textContent || '', step.hasText, false)) continue;
          pushUnique(el);
        }
      }
    } else if (step.kind === 'role') {
      const roleMap = {
        button: 'button, [role="button"], input[type="button"], input[type="submit"], input[type="reset"]',
        tab: '[role="tab"]',
        textbox: 'input:not([type="checkbox"]):not([type="radio"]):not([type="button"]):not([type="submit"]), textarea, [role="textbox"]',
        checkbox: 'input[type="checkbox"], [role="checkbox"]',
        link: 'a[href], [role="link"]',
      };
      const css = roleMap[step.role] || ('[role="' + step.role + '"]');
      for (const el of Array.from(root.querySelectorAll(css))) {
        if (step.name && !__matches(__accessibleName(el), step.name, Boolean(step.exact))) continue;
        pushUnique(el);
      }
    } else if (step.kind === 'text') {
      const all = Array.from(root.querySelectorAll('*')).filter((el) => {
        if (!__isVisible(el)) return false;
        const txt = el.innerText || el.textContent || '';
        if (!__matches(txt, step.text, Boolean(step.exact))) return false;
        const childMatches = Array.from(el.children).some((ch) => __isVisible(ch) && __matches(ch.innerText || ch.textContent || '', step.text, Boolean(step.exact)));
        return !childMatches;
      });
      for (const el of all) pushUnique(el);
    } else if (step.kind === 'label') {
      for (const lbl of Array.from(root.querySelectorAll('label'))) {
        if (!__matches(lbl.innerText || lbl.textContent || '', step.text, Boolean(step.exact))) continue;
        const forId = lbl.getAttribute('for');
        const target = forId ? document.getElementById(forId) : lbl.querySelector('input, select, textarea');
        if (target) pushUnique(target);
      }
      for (const el of Array.from(root.querySelectorAll('[aria-label]'))) {
        if (__matches(el.getAttribute('aria-label'), step.text, Boolean(step.exact))) {
          pushUnique(el);
        }
      }
    }
  }
  }
  if (typeof step.nth === 'number') {
    if (step.nth === -1) return out.length > 0 ? [out[out.length - 1]] : [];
    return out[step.nth] ? [out[step.nth]] : [];
  }
  return out;
};
const __resolveChain = (steps) => __resolveChainFrom([document], steps);
return { __resolveChain, __isVisible };
})();
`;

function createBridgeLocator(page, steps) {
  const cloneWith = (nextStep) => createBridgeLocator(page, [...steps, nextStep]);
  const evalDom = (bodyCode, args = {}) =>
    page.evaluate(
      `${BROWSER_DOM_HELPERS}\nconst { __resolveChain, __isVisible } = __domHelpers;\nconst __args = ${JSON.stringify(args)};\n${bodyCode}`,
    );
  const resolveFirst = async (timeout = 10000) => {
    const deadline = Date.now() + timeout;
    while (true) {
      const exists = await evalDom('return __resolveChain(__args.chain).length > 0;', { chain: steps });
      if (exists) return true;
      if (Date.now() >= deadline) {
        throw new Error(`Sandbox bridge locator timed out after ${timeout}ms: ${JSON.stringify(steps)}`);
      }
      await page.waitForTimeout(100);
    }
  };

  return {
    __steps: steps,
    first() {
      const next = [...steps];
      if (next.length > 0) {
        next[next.length - 1] = { ...next[next.length - 1], nth: 0 };
      }
      return createBridgeLocator(page, next);
    },
    last() {
      const next = [...steps];
      if (next.length > 0) {
        next[next.length - 1] = { ...next[next.length - 1], nth: -1 };
      }
      return createBridgeLocator(page, next);
    },
    nth(index) {
      const next = [...steps];
      if (next.length > 0) {
        next[next.length - 1] = { ...next[next.length - 1], nth: Number(index) };
      }
      return createBridgeLocator(page, next);
    },
    or(otherLocator) {
      const rightSteps = Array.isArray(otherLocator?.__steps) ? otherLocator.__steps : [];
      return createBridgeLocator(page, [{ kind: 'or', left: steps, right: rightSteps }]);
    },
    locator(selector, opts = {}) {
      return cloneWith({
        kind: 'css',
        selector,
        hasText: serializeMatcher(opts.hasText),
      });
    },
    getByRole(role, opts = {}) {
      return cloneWith({
        kind: 'role',
        role,
        name: serializeMatcher(opts.name),
        exact: Boolean(opts.exact),
      });
    },
    getByText(text, opts = {}) {
      return cloneWith({
        kind: 'text',
        text: serializeMatcher(text),
        exact: Boolean(opts.exact),
      });
    },
    getByLabel(text, opts = {}) {
      return cloneWith({
        kind: 'label',
        text: serializeMatcher(text),
        exact: Boolean(opts.exact),
      });
    },
    async count() {
      return evalDom('return __resolveChain(__args.chain).length;', { chain: steps });
    },
    async isVisible() {
      return evalDom('return __resolveChain(__args.chain).some((el) => __isVisible(el));', { chain: steps });
    },
    async waitFor({ state = 'visible', timeout = 10000 } = {}) {
      const deadline = Date.now() + timeout;
      while (true) {
        const matched = await evalDom(
          `const els = __resolveChain(__args.chain);
           if (__args.targetState === 'attached') return els.length > 0;
           if (__args.targetState === 'detached') return els.length === 0;
           if (__args.targetState === 'hidden') return els.length === 0 || !els.some((el) => __isVisible(el));
           return els.some((el) => __isVisible(el));`,
          { chain: steps, targetState: state },
        );
        if (matched) return;
        if (Date.now() >= deadline) {
          throw new Error(`waitFor(${state}) timed out after ${timeout}ms for locator: ${JSON.stringify(steps)}`);
        }
        await page.waitForTimeout(100);
      }
    },
    async innerText() {
      await resolveFirst();
      return evalDom(
        'const el = __resolveChain(__args.chain)[0]; return el ? String(el.innerText ?? el.textContent ?? "") : "";',
        { chain: steps },
      );
    },
    async textContent() {
      await resolveFirst();
      return evalDom(
        'const el = __resolveChain(__args.chain)[0]; return el ? (el.textContent ?? null) : null;',
        { chain: steps },
      );
    },
    async boundingBox() {
      const visible = await this.isVisible();
      if (!visible) return null;
      return evalDom(
        `const el = __resolveChain(__args.chain).find((node) => __isVisible(node)) || __resolveChain(__args.chain)[0];
         if (!el) return null;
         const r = el.getBoundingClientRect();
         return { x: r.x, y: r.y, width: r.width, height: r.height };`,
        { chain: steps },
      );
    },
    async click(opts = {}) {
      const timeout = opts?.timeout ?? 10000;
      await this.waitFor({ state: 'visible', timeout });
      const clicked = await evalDom(
        `const el = __resolveChain(__args.chain).find((node) => __isVisible(node)) || __resolveChain(__args.chain)[0];
         if (!el) return false;
         el.scrollIntoView({ block: 'center', inline: 'nearest' });
         const rect = el.getBoundingClientRect();
         const pos = __args.pos;
         const cx = pos && typeof pos.x === 'number' ? rect.left + pos.x : rect.left + rect.width / 2;
         const cy = pos && typeof pos.y === 'number' ? rect.top + pos.y : rect.top + rect.height / 2;
         const evOpts = { bubbles: true, cancelable: true, clientX: cx, clientY: cy, view: window };
         el.dispatchEvent(new PointerEvent('pointerdown', evOpts));
         el.dispatchEvent(new MouseEvent('mousedown', evOpts));
         if (typeof el.focus === 'function') el.focus();
         el.dispatchEvent(new PointerEvent('pointerup', evOpts));
         el.dispatchEvent(new MouseEvent('mouseup', evOpts));
         el.click();
         return true;`,
        { chain: steps, pos: opts?.position || null },
      );
      if (!clicked) {
        throw new Error(`Failed to click invisible/missing locator: ${JSON.stringify(steps)}`);
      }
      await page.drainEvents();
    },
    async fill(value, opts = {}) {
      const timeout = opts?.timeout ?? 10000;
      await this.waitFor({ state: 'visible', timeout });
      const ok = await evalDom(
        `const el = __resolveChain(__args.chain).find((node) => __isVisible(node)) || __resolveChain(__args.chain)[0];
         if (!el) return false;
         el.scrollIntoView({ block: 'center', inline: 'nearest' });
         el.focus();
         const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
         const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
         if (setter) {
           setter.call(el, String(__args.val));
         } else {
           el.value = String(__args.val);
         }
         el.dispatchEvent(new Event('input', { bubbles: true }));
         el.dispatchEvent(new Event('change', { bubbles: true }));
         return true;`,
        { chain: steps, val: String(value ?? '') },
      );
      if (!ok) {
        throw new Error(`Failed to fill locator: ${JSON.stringify(steps)}`);
      }
      await page.drainEvents();
    },
    async selectOption(value, opts = {}) {
      const timeout = opts?.timeout ?? 10000;
      await this.waitFor({ state: 'visible', timeout });
      const targetVal = typeof value === 'string' ? value : value?.value ?? '';
      const ok = await evalDom(
        `const el = __resolveChain(__args.chain).find((node) => __isVisible(node)) || __resolveChain(__args.chain)[0];
         if (!el || el.tagName !== 'SELECT') return false;
         el.scrollIntoView({ block: 'center', inline: 'nearest' });
         el.focus();
         const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value')?.set;
         if (setter) {
           setter.call(el, String(__args.val));
         } else {
           el.value = String(__args.val);
         }
         el.dispatchEvent(new Event('input', { bubbles: true }));
         el.dispatchEvent(new Event('change', { bubbles: true }));
         return true;`,
        { chain: steps, val: String(targetVal) },
      );
      if (!ok) {
        throw new Error(`Failed to selectOption(${targetVal}) on locator: ${JSON.stringify(steps)}`);
      }
      await page.drainEvents();
    },
  };
}

export async function connectBridgePage(port = 9333, timeoutMs = 15000, options = {}) {
  const token = resolveSandboxBridgeToken(port, options?.token || '', options?.repoRoot || REPO_ROOT);
  if (!token) {
    throw new Error(`Sandbox bridge token not found for port ${port}`);
  }
  const deadline = Date.now() + timeoutMs;
  let lastErr = null;
  let healthInfo = null;

  while (Date.now() < deadline) {
    try {
      const probe = await probeSandboxBridge(port, { token, timeoutMs: 4000, includeDom: true });
      if (probe && probe.windowReady && probe.summary && probe.summary.rootTextLength > 0) {
        healthInfo = probe;
        break;
      }
    } catch (err) {
      lastErr = err;
    }
    await new Promise((r) => setTimeout(r, 350));
  }

  if (!healthInfo) {
    throw new Error(
      `Failed to attach to sandbox automation bridge (127.0.0.1:${port}) within ${timeoutMs}ms: ${lastErr ? String(lastErr) : 'window #root empty or bridge unreachable'}`,
    );
  }

  let closed = false;
  let cachedUrl = healthInfo.summary?.url || 'tauri://localhost';
  const listeners = { console: [], pageerror: [], requestfailed: [] };
  let draining = false;

  const callBridge = async (method, reqPath, body = null, reqTimeoutMs = 15000) => {
    const res = await bridgeHttpRequest({
      port,
      method,
      reqPath,
      token,
      body,
      timeoutMs: reqTimeoutMs,
    });
    if (res.statusCode < 200 || res.statusCode >= 300) {
      let msg = res.body.toString('utf8');
      try {
        const j = JSON.parse(msg);
        if (j?.error) msg = j.error;
      } catch {
        // raw body fallback
      }
      throw new Error(`Sandbox bridge ${method} ${reqPath} failed (${res.statusCode}): ${msg}`);
    }
    return res;
  };

  const drainEvents = async () => {
    if (closed || draining) return;
    draining = true;
    try {
      const res = await callBridge('POST', '/events', {}, 5000);
      const parsed = JSON.parse(res.body.toString('utf8'));
      const evs = parsed?.events;
      if (evs && Array.isArray(evs.consoleErrors)) {
        for (const item of evs.consoleErrors) {
          const msgObj = { type: () => 'error', text: () => String(item?.text ?? '') };
          for (const cb of listeners.console) cb(msgObj);
        }
      }
      if (evs && Array.isArray(evs.pageErrors)) {
        for (const item of evs.pageErrors) {
          const errObj = new Error(String(item?.text ?? 'Unknown page error'));
          for (const cb of listeners.pageerror) cb(errObj);
        }
      }
    } catch {
      // Ignore transient drain errors during reload/teardown
    } finally {
      draining = false;
    }
  };

  const pollTimer = setInterval(() => {
    void drainEvents();
  }, 450);
  if (typeof pollTimer.unref === 'function') {
    pollTimer.unref();
  }

  const page = {
    isSandboxBridge: true,
    url() {
      return cachedUrl;
    },
    isClosed() {
      return closed;
    },
    context() {
      return {
        newCDPSession: async () => null,
      };
    },
    on(event, cb) {
      if (listeners[event] && typeof cb === 'function') {
        listeners[event].push(cb);
      }
    },
    once() {
      // no-op for bridge page
    },
    drainEvents,
    async bringToFront() {
      await callBridge('POST', '/focus', {}, 5000);
    },
    async waitForLoadState() {
      await page.waitForFunction(() => document.readyState !== 'loading', null, { timeout: 5000 });
    },
    async setViewportSize({ width, height }) {
      await callBridge('POST', '/resize', { width, height }, 5000);
    },
    async reload() {
      await callBridge('POST', '/reload', {}, 8000);
      const reloadDeadline = Date.now() + 15000;
      while (Date.now() < reloadDeadline) {
        const probe = await probeSandboxBridge(port, { token, timeoutMs: 3000, includeDom: true });
        if (probe?.summary?.rootTextLength > 0) {
          cachedUrl = probe.summary.url || cachedUrl;
          return;
        }
        await new Promise((r) => setTimeout(r, 250));
      }
      throw new Error('Timed out waiting for #root after sandbox bridge reload');
    },
    async screenshot(opts = {}) {
      const timeout = opts?.timeout ?? 12000;
      const res = await callBridge('POST', '/screenshot', {}, timeout);
      return res.body;
    },
    async evaluate(fn, arg) {
      const fnSource = typeof fn === 'function' ? fn.toString() : String(fn);
      const argExpr = arg === undefined ? '' : JSON.stringify(arg);
      const script =
        typeof fn === 'function'
          ? `return await (${fnSource})(${argExpr});`
          : `return await (async () => { ${fnSource} })();`;
      const res = await callBridge('POST', '/eval', { script, timeoutMs: 12000 }, 15000);
      const parsed = JSON.parse(res.body.toString('utf8'));
      if (!parsed.ok) {
        throw new Error(parsed.error || 'Sandbox bridge evaluation failed');
      }
      return parsed.value;
    },
    async waitForFunction(fn, arg = null, opts = {}) {
      const timeout = opts?.timeout ?? 15000;
      const polling = opts?.polling ?? 150;
      const deadlineWait = Date.now() + timeout;
      while (true) {
        const val = await page.evaluate(fn, arg);
        if (val) return val;
        if (Date.now() >= deadlineWait) {
          throw new Error(`waitForFunction timed out after ${timeout}ms`);
        }
        await page.waitForTimeout(polling);
      }
    },
    async waitForTimeout(ms) {
      await new Promise((r) => setTimeout(r, ms));
    },
    keyboard: {
      async press(key) {
        await page.evaluate((k) => {
          const target = document.activeElement || document.body;
          const evInit = {
            key: k,
            code: k,
            keyCode: k === 'Escape' ? 27 : k === 'Enter' ? 13 : 0,
            which: k === 'Escape' ? 27 : k === 'Enter' ? 13 : 0,
            bubbles: true,
            cancelable: true,
          };
          target.dispatchEvent(new KeyboardEvent('keydown', evInit));
          if (k === 'Escape') {
            document.dispatchEvent(new KeyboardEvent('keydown', evInit));
            window.dispatchEvent(new KeyboardEvent('keydown', evInit));
          }
          if (k === 'Enter' && target && typeof target.click === 'function' && target.tagName === 'BUTTON') {
            target.click();
          }
          target.dispatchEvent(new KeyboardEvent('keyup', evInit));
        }, key);
        await drainEvents();
      },
    },
    mouse: {
      async click(x, y) {
        await page.evaluate(
          ({ cx, cy }) => {
            const target = document.elementFromPoint(cx, cy) || document.body;
            const evOpts = { bubbles: true, cancelable: true, clientX: cx, clientY: cy, view: window };
            target.dispatchEvent(new PointerEvent('pointerdown', evOpts));
            target.dispatchEvent(new MouseEvent('mousedown', evOpts));
            if (typeof target.focus === 'function') target.focus();
            target.dispatchEvent(new PointerEvent('pointerup', evOpts));
            target.dispatchEvent(new MouseEvent('mouseup', evOpts));
            target.dispatchEvent(new MouseEvent('click', evOpts));
          },
          { cx: x, cy: y },
        );
        await drainEvents();
      },
      async wheel(dx, dy) {
        await page.evaluate(
          ({ sx, sy }) => {
            window.scrollBy(sx, sy);
          },
          { sx: dx, sy: dy },
        );
      },
    },
    locator(selector, opts = {}) {
      return createBridgeLocator(page, [
        { kind: 'css', selector, hasText: serializeMatcher(opts.hasText) },
      ]);
    },
    getByRole(role, opts = {}) {
      return createBridgeLocator(page, [
        { kind: 'role', role, name: serializeMatcher(opts.name), exact: Boolean(opts.exact) },
      ]);
    },
    getByText(text, opts = {}) {
      return createBridgeLocator(page, [
        { kind: 'text', text: serializeMatcher(text), exact: Boolean(opts.exact) },
      ]);
    },
    getByLabel(text, opts = {}) {
      return createBridgeLocator(page, [
        { kind: 'label', text: serializeMatcher(text), exact: Boolean(opts.exact) },
      ]);
    },
  };

  const browser = {
    isSandboxBridge: true,
    isConnected() {
      return !closed;
    },
    contexts() {
      return [{ pages: () => [page] }];
    },
    async close() {
      if (closed) return;
      await drainEvents();
      closed = true;
      clearInterval(pollTimer);
    },
  };

  if (typeof options?.onPageAttached === 'function') {
    options.onPageAttached(page);
  }
  await page.bringToFront().catch(() => { /* best-effort focus */ });

  return { browser, page };
}
