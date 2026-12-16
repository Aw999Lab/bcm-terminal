import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import zlib from 'node:zlib';
import { describe, expect, it } from 'vitest';
import { collectInvariantViolations } from './check-invariants.mjs';

function makeTmpRepo(files) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-invariants-'));
  for (const [relPath, content] of Object.entries(files)) {
    const full = path.join(root, relPath);
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, content, 'utf8');
  }
  return root;
}

function makeSolidPng(r, g, b) {
  const crcTable = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
    crcTable[n] = c >>> 0;
  }
  const crc32 = (buf) => {
    let c = 0xffffffff;
    for (let i = 0; i < buf.length; i++) c = crcTable[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
    return (c ^ 0xffffffff) >>> 0;
  };
  const chunk = (type, data) => {
    const len = Buffer.alloc(4);
    len.writeUInt32BE(data.length, 0);
    const typeBuf = Buffer.from(type, 'ascii');
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])), 0);
    return Buffer.concat([len, typeBuf, data, crc]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(2, 0);
  ihdr.writeUInt32BE(2, 4);
  ihdr[8] = 8;
  ihdr[9] = 2;
  const raw = Buffer.from([
    0, r, g, b, r, g, b,
    0, r, g, b, r, g, b,
  ]);
  const idat = zlib.deflateSync(raw);
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', ihdr),
    chunk('IDAT', idat),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

describe('scripts/check-invariants.mjs', () => {
  it('passes when all 7 invariants are satisfied', () => {
    const root = makeTmpRepo({
      'src-tauri/crates/bcm-strategy/bindings/Cfg.ts': 'export type Cfg = { timeout: number };',
      'src-tauri/crates/bcm-app/src/lib.rs':
        'fn run() { tauri::Builder::default().setup(|_app| { tauri::async_runtime::spawn(async {}); Ok(()) }); }',
      'src-tauri/crates/bcm-strategy/src/risk.rs':
        '#[derive(Serialize)]\n#[serde(default)]\npub struct MyConfig { pub x: f64 }\n',
      'src/features/strategy/Sample.tsx':
        '<input type="number" aria-label="单笔金额" value={10} />',
      'src/App.test.tsx':
        "it('multi step flow', async () => {\n  await userEvent.click(a);\n  await userEvent.type(b, '1');\n  await userEvent.click(c);\n}, 15000);\n",
      'docs/subsystems/README.md':
        '| **App** | `src-tauri/crates/bcm-app/src/lib.rs` | ok |\n| **Strategy** | `src-tauri/crates/bcm-strategy/src/risk.rs` | ok |\n',
    });
    try {
      expect(collectInvariantViolations(root)).toEqual([]);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('catches all 7 static invariant violations (Break check)', () => {
    const root = makeTmpRepo({
      'src-tauri/crates/bcm-strategy/bindings/Bad.ts': 'export type Bad = { id: bigint };',
      'src-tauri/crates/bcm-app/src/lib.rs':
        'fn run() { tauri::Builder::default().setup(|_app| { tokio::spawn(async {}); Ok(()) }); }',
      'src-tauri/crates/bcm-strategy/src/risk.rs':
        '#[derive(Serialize)]\npub struct BrokenConfig { pub x: f64 }\n',
      'src/features/strategy/BadInput.tsx':
        '<input type="number" value={10} /><a href="https://example.com" target="_blank">go</a>',
      'src/App.test.tsx':
        "it('flaky unguarded flow', async () => {\n  await userEvent.click(a);\n  await userEvent.type(b, '1');\n  await userEvent.click(c);\n});\n",
      'docs/subsystems/README.md': '| **App** | `src-tauri/crates/bcm-app/src/lib.rs` | ok |\n',
    });
    try {
      const rules = collectInvariantViolations(root).map((v) => v.rule).sort();
      expect(rules).toEqual([
        'labelled-number-inputs',
        'multistep-test-explicit-timeout',
        'no-bare-tokio-spawn-in-setup',
        'no-bigint-ts-bindings',
        'no-uncontrolled-external-open',
        'strategy-config-serde-default',
        'subsystems-readme-sync',
      ]);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('catches expanded invariant coverage: critical-ipc-empty-catch, setup helper spawn, App/windows number inputs, and feature tests (#373)', () => {
    const root = makeTmpRepo({
      'src-tauri/crates/bcm-app/src/lib.rs':
        'fn spawn_helper() { tokio::spawn(async {}); }\nfn run() { tauri::Builder::default().setup(|_app| { /* } */ let _s = "}"; spawn_helper(); Ok(()) }); }',
      'src/App.tsx': '<input type="number" value={5} />',
      'src/windows/alert-overlay/AlertOverlayApp.tsx':
        'void bridge.getSettings().then((s) => {\n  const x = "a".repeat(130);\n  return s ?? x;\n}).catch(() => {});',
      'src/features/settings/Drawer.tsx':
        'try { await refreshSecrets(); } catch { /* silent */ }',
      'src/features/strategy/Sample.test.tsx':
        "it('multi step feature flow', async () => {\n  await userEvent.click(a);\n  await userEvent.type(b, '1');\n  await userEvent.click(c);\n});\n",
      'docs/subsystems/README.md': '| **App** | `src-tauri/crates/bcm-app/src/lib.rs` | ok |\n',
    });
    try {
      const violations = collectInvariantViolations(root);
      const rules = violations.map((v) => v.rule).sort();
      expect(rules).toContain('no-bare-tokio-spawn-in-setup');
      expect(rules).toContain('labelled-number-inputs');
      expect(rules).toContain('multistep-test-explicit-timeout');
      expect(rules.filter((r) => r === 'critical-ipc-empty-catch').length).toBe(2);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('preserves Rust lifetimes (`\'_`, `\'static`) and ignores raw strings in setup helper checks', () => {
    const root = makeTmpRepo({
      'src-tauri/crates/bcm-app/src/lib.rs':
        'fn run() {\n  let _s: &\'static str = r#"tokio::spawn(async {}); "#;\n  let _c = \'}\';\n  tauri::Builder::default().setup(|_app| { spawn_after_lifetime(); Ok(()) });\n}\n',
      'src-tauri/crates/bcm-app/src/commands.rs':
        'pub fn cmd_one(_st: &\'_ str) {}\npub fn spawn_after_lifetime() {\n  let _dummy: &\'static str = "ok";\n  tokio::spawn(async {});\n}\n',
      'docs/subsystems/README.md': '| **App** | `src-tauri/crates/bcm-app/src/lib.rs` | ok |\n',
    });
    try {
      const violations = collectInvariantViolations(root);
      expect(violations.map((v) => v.rule)).toEqual(['no-bare-tokio-spawn-in-setup']);
      expect(violations[0].file).toContain('commands.rs');
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('catches multiline bridge chains, >450-char callbacks, ?.then empty rejects, and getEndpointHealth/checkAppUpdate/getFuturesWsStatus (#408)', () => {
    const longBody = 'x += 1;\n'.repeat(80); // > 600 chars
    const root = makeTmpRepo({
      'src/App.tsx': [
        'void bridge',
        '  .getEndpointHealth()',
        '  .then((res) => setOk(res))',
        '  .catch(() => {});',
        'void bridge.checkAppUpdate().then((u) => setU(u)).catch(() => {});',
      ].join('\n'),
      'src/features/futures/FuturesWorkspaceView.tsx': [
        'void bridge',
        '  .onFuturesKlineUpdate((upd) => {',
        longBody,
        '  })',
        '  .then((fn) => { unlisten = fn; }, () => {},)',
        '  .catch(() => {});',
        'void bridge.getFuturesWsStatus?.().then((s) => setS(s)).catch(() => {});',
        'void bridge.onFuturesWsStatus?.((s) => { setS(s); })?.then((fn) => { unlisten = fn; }, () => {});',
        'void bridge.getRuntimeProfile().then((p) => { try { window.localStorage.getItem("k"); } catch { /* storage */ } setP(p); }).catch((e) => console.warn(e));',
      ].join('\n'),
      'docs/subsystems/README.md': '| **App** | `src-tauri/crates/bcm-app/src/lib.rs` | ok |\n',
    });
    try {
      const violations = collectInvariantViolations(root).filter(
        (v) => v.rule === 'critical-ipc-empty-catch',
      );
      // App.tsx: 2 (.catch) + FuturesWorkspaceView.tsx: 4 (.then reject, .catch, getFuturesWsStatus .catch, ?.then reject) = 6
      expect(violations.length).toBe(6);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('catches multiline/long-callback critical IPC empty catches, JSX closing tag safety, and expanded IPC names (#413)', () => {
    const pad = 'const x = "'.concat('a'.repeat(520), '";');
    const root = makeTmpRepo({
      'src/features/futures/View.tsx': [
        'void bridge',
        '  .onFuturesKlineUpdate((upd) => {',
        `    ${pad}`,
        '    return upd;',
        '  })',
        '  .then(',
        '    (fn) => {',
        `      ${pad}`,
        '      return fn;',
        '    },',
        '    () => {},',
        '  )',
        '  .catch(() => {});',
        'void bridge.onFuturesWsStatus?.((st) => { return st; })?.then((fn) => fn, () => {});',
        'void bridge',
        '  .getFuturesWsStatus?.()',
        '  .then((s) => s)',
        '  .catch(() => {});',
      ].join('\n'),
      'src/features/strategy/Strat.tsx':
        `void onStrategyStateUpdated((st) => { ${pad} return st; }).then((fn) => fn, () => {});`,
      'src/App.tsx': [
        'void bridge',
        '  .getEndpointHealth()',
        '  .then((h) => h)',
        '  .catch(() => {});',
        `try { ${pad} await checkAppUpdate(); } catch {}`,
        'export const Btn = () => <div><span>x</span><button onClick={() => void bridge.getSettings().catch(() => {})}>y</button></div>;',
      ].join('\n'),
      'docs/subsystems/README.md': '| **App** | `src-tauri/crates/bcm-app/src/lib.rs` | ok |\n',
    });
    try {
      const violations = collectInvariantViolations(root).filter(
        (v) => v.rule === 'critical-ipc-empty-catch',
      );
      expect(violations.length).toBe(8);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('flags partial prefers-color-scheme <picture> split and mixed light/dark README screenshots', () => {
    const root = makeTmpRepo({
      'README.md': [
        '<picture>',
        '  <source media="(prefers-color-scheme: light)" srcset="./docs/screenshots/hero-light.png">',
        '  <img src="./docs/screenshots/hero-light.png">',
        '</picture>',
        '<img src="./docs/screenshots/panel-dark-1.png">',
        '<img src="./docs/screenshots/panel-dark-2.png">',
      ].join('\n'),
      'docs/subsystems/README.md': '',
    });
    fs.mkdirSync(path.join(root, 'docs', 'screenshots'), { recursive: true });
    fs.writeFileSync(path.join(root, 'docs', 'screenshots', 'hero-light.png'), makeSolidPng(250, 250, 250));
    fs.writeFileSync(path.join(root, 'docs', 'screenshots', 'panel-dark-1.png'), makeSolidPng(24, 26, 32));
    fs.writeFileSync(path.join(root, 'docs', 'screenshots', 'panel-dark-2.png'), makeSolidPng(24, 26, 32));
    try {
      const violations = collectInvariantViolations(root).filter(
        (v) => v.rule === 'readme-screenshot-theme-consistency',
      );
      expect(violations.length).toBe(2);
      expect(violations.some((v) => v.message.includes('Partial prefers-color-scheme'))).toBe(true);
      expect(violations.some((v) => v.message.includes('hero-light.png'))).toBe(true);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('catches multi-hop cross-crate tokio::spawn in .setup(fn_ref), misplaced enter(), long signatures, and #[cfg(test)] interleaving (#472)', () => {
    const longWhere = 'where ' + Array.from({ length: 12 }, (_, i) => `T${i}: Clone + Send + Sync + 'static`).join(', ');
    const root = makeTmpRepo({
      'src-tauri/crates/bcm-app/src/lib.rs': [
        'fn init_one() { launch_worker(); }',
        'fn launch_worker() { bcm_binance::ws_spawn(); }',
        'fn init_bad_enter_after() {',
        '  tokio::spawn(async {});',
        '  let _g = tauri::async_runtime::handle().inner().enter();',
        '}',
        'fn init_bad_enter_underscore() {',
        '  let _ = tauri::async_runtime::handle().inner().enter();',
        '  tokio::spawn(async {});',
        '}',
        'fn init_fn_bound<F: Fn() -> usize>(_f: F) {',
        '  tokio::spawn(async {});',
        '}',
        'fn init_bad_enter_branch(flag: bool) {',
        '  if flag { let _g = tauri::async_runtime::handle().inner().enter(); }',
        '  tokio::spawn(async {});',
        '}',
        `fn init_long_sig<${Array.from({ length: 12 }, (_, i) => `T${i}`).join(', ')}>() ${longWhere} {`,
        '  tokio::spawn(async {});',
        '}',
        'fn init_safe_enter() {',
        '  let _g = tauri::async_runtime::handle().inner().enter();',
        '  bcm_binance::safe_ws_spawn();',
        '}',
        'fn run() {',
        '  tauri::Builder::default().setup(init_one);',
        '  tauri::Builder::default().setup(|_app| {',
        '    init_bad_enter_after();',
        '    init_bad_enter_underscore();',
        '    init_fn_bound(|| 1);',
        '    init_bad_enter_branch(true);',
        '    init_long_sig::<(),(),(),(),(),(),(),(),(),(),(),()>();',
        '    init_safe_enter();',
        '    Ok(())',
        '  });',
        '}',
      ].join('\n'),
      'src-tauri/crates/bcm-binance/src/ws.rs': [
        '#[cfg(test)]',
        'fn test_only_helper() {}',
        'pub fn ws_spawn() { tokio::spawn(async {}); }',
        'pub fn safe_ws_spawn() { tokio::spawn(async {}); }',
        '#[cfg(test)]',
        'mod tests {',
        '  fn unused_test_fn() { tokio::spawn(async {}); }',
        '}',
      ].join('\n'),
      'docs/subsystems/README.md':
        '| **App** | `src-tauri/crates/bcm-app/src/lib.rs` | ok |\n| **Net** | `src-tauri/crates/bcm-binance/src/ws.rs` | ok |\n',
    });
    try {
      const violations = collectInvariantViolations(root).filter(
        (v) => v.rule === 'no-bare-tokio-spawn-in-setup',
      );
      // Should catch: ws_spawn, init_bad_enter_after, init_bad_enter_underscore, init_fn_bound, init_bad_enter_branch, init_long_sig = 6
      // Should NOT catch: safe_ws_spawn (protected by top-level enter() before call) or mod tests
      expect(violations.length).toBe(6);
      expect(violations.some((v) => v.file.includes('bcm-binance/src/ws.rs') && v.line === 3)).toBe(true);
      expect(violations.some((v) => v.line === 4)).toBe(true);
      expect(violations.some((v) => v.line === 9)).toBe(true);
      expect(violations.some((v) => v.line === 12)).toBe(true);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('catches comment-bypassed, pub(crate), and non-*Config persistent structs in bcm-strategy (#472)', () => {
    const root = makeTmpRepo({
      'src-tauri/crates/bcm-strategy/src/risk.rs': [
        '// #[serde(default)]',
        '#[derive(Serialize, Deserialize)]',
        'pub struct CommentBypassConfig { pub a: i32 }',
        '#[derive(Serialize, Deserialize)]',
        'pub(crate) struct InternalConfig { pub b: i32 }',
        '#[derive(Serialize, Deserialize)]',
        'pub struct StrategySettings { pub c: i32 }',
        '#[derive(Serialize, Deserialize)]',
        'pub struct PaperPortfolio { pub d: i32 }',
        '#[derive(Serialize, Deserialize)]',
        'pub struct StrategyState { pub e: i32 }',
        '#[derive(\n  Serialize,\n  Deserialize,\n)]',
        'pub struct MultilineState { pub m: i32 }',
        '#[serde(\n  default\n)]',
        '#[derive(Serialize, Deserialize)]',
        'pub struct MultilineSafeConfig { pub ok: i32 }',
        '#[derive(Default)]',
        'struct RuntimeOnlyState { pub f: i32 }',
      ].join('\n'),
      'docs/subsystems/README.md': '| **Strategy** | `src-tauri/crates/bcm-strategy/src/risk.rs` | ok |\n',
    });
    try {
      const violations = collectInvariantViolations(root).filter(
        (v) => v.rule === 'strategy-config-serde-default',
      );
      expect(violations.length).toBe(6);
      expect(violations.some((v) => v.message.includes('MultilineState'))).toBe(true);
      expect(violations.some((v) => v.message.includes('MultilineSafeConfig'))).toBe(false);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('catches JSX => arrow truncation and type={"number"} in labelled-number-inputs, plus it.each/afterEach/user.paste in multistep tests (#472)', () => {
    const root = makeTmpRepo({
      'src/features/strategy/Inputs.tsx': [
        'export const Inputs = () => (',
        '  <>',
        '    <input onChange={(e) => console.log(e.target.value)} type="number" value={1} />',
        '    <input type={"number"} data-id="not-a-real-id" value={2} />',
        '    // <input type="number" value={99} />',
        '    <input onChange={(e) => console.log(e.target.value)} type={"number"} aria-label="合法" value={3} />',
        '  </>',
        ');',
      ].join('\n'),
      'src/features/strategy/Cases.test.tsx': [
        "describe('suite', () => {",
        "  it('missing timeout before afterEach', async () => {",
        '    await userEvent.click(a);',
        '    await userEvent.type(b, "1");',
        '    await userEvent.click(c);',
        '  });',
        '  afterEach(() => { cleanup(); }, 15000);',
        "  it.each([1, 2])('case %s', async () => {",
        '    await userEvent.click(a);',
        '    await userEvent.type(b, "1");',
        '    await userEvent.click(c);',
        '  });',
        "  it.concurrent('many user ops with paste/upload/tripleClick', async () => {",
        '    await user.click(a); await user.click(a); await user.click(a); await user.click(a);',
        '    await user.click(a); await user.click(a); await user.click(a); await user.click(a);',
        '    await user.click(a); await user.paste("x"); await user.upload(b, f); await user.tripleClick(c);',
        '  });',
        "  it.each`",
        '    a | b',
        '  `(\'tagged template %s\', async () => {',
        '    await userEvent.click(a);',
        '    await userEvent.type(b, "1");',
        '    await userEvent.click(c);',
        '  });',
        "  it.each([1])('valid each %s', async () => {",
        '    await userEvent.click(a);',
        '    await userEvent.type(b, "1");',
        '    await userEvent.click(c);',
        '  }, 15000);',
        '});',
      ].join('\n'),
      'docs/subsystems/README.md': '',
    });
    try {
      const violations = collectInvariantViolations(root);
      const numViolations = violations.filter((v) => v.rule === 'labelled-number-inputs');
      const testViolations = violations.filter((v) => v.rule === 'multistep-test-explicit-timeout');
      expect(numViolations.length).toBe(2);
      expect(testViolations.length).toBe(4);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('requires crates in docs/subsystems/README.md table, catches expanded IPC silent catches and globalThis/self/JSX external opens (#472)', () => {
    const root = makeTmpRepo({
      'src-tauri/crates/bcm-foo/src/lib.rs': 'pub fn x() {}',
      'docs/subsystems/README.md': [
        '# Subsystems',
        '| Subsystem | Primary Files | Core Invariants |',
        '| --- | --- | --- |',
        '| **Core** | `src-tauri/crates/bcm-core/src/lib.rs` | ok |',
        '',
        'Mention bcm-foo only in prose and <!-- bcm-foo --> comment, not in the table.',
      ].join('\n'),
      'src/features/settings/Net.tsx': [
        'export async function bad() {',
        '  await bridge?.getSettings().catch(() => {});',
        '  await defaultBridge.getSettings().catch(() => void 0);',
        '  await invoke<Array<string>>("get_settings").catch(async () => {});',
        '  await listen("evt", () => {}).catch(() => []);',
        '  try { await invoke("save_settings"); } catch { return null; }',
        '  try { await defaultBridge.getSettings(); } catch (e) { return []; }',
        '  try { await bridge?.getSettings(); } catch { return void 0; }',
        '  globalThis.open("https://example.com");',
        '  self.open("https://example.com");',
        "  return <a href=\"https://example.com\" target={'_blank'}>go</a>;",
        '}',
      ].join('\n'),
    });
    try {
      const violations = collectInvariantViolations(root);
      const readmeViolations = violations.filter((v) => v.rule === 'subsystems-readme-sync');
      const ipcViolations = violations.filter((v) => v.rule === 'critical-ipc-empty-catch');
      const openViolations = violations.filter((v) => v.rule === 'no-uncontrolled-external-open');
      expect(readmeViolations.length).toBe(1);
      expect(ipcViolations.length).toBe(7);
      expect(openViolations.length).toBe(3);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('catches unlabelled inputMode="decimal|numeric" and ts(optional) without skip_serializing_if (#481)', () => {
    const root = makeTmpRepo({
      'src/features/strategy/NumericInputs.tsx': [
        'export const NumericInputs = () => (',
        '  <>',
        '    <input type="text" inputMode="decimal" onChange={(e) => console.log(e.target.value)} value="1" />',
        '    <input type="text" inputMode={cond ? "numeric" : "decimal"} value="2" />',
        '    <input type="text" inputMode="numeric" aria-label="合法" value="3" />',
        '  </>',
        ');',
      ].join('\n'),
      'src-tauri/crates/bcm-core/src/lib.rs': [
        'pub struct BadDto {',
        '  #[serde(default)]',
        '  #[cfg_attr(feature = "ts-export", ts(optional))]',
        '  pub missing_skip: Option<String>,',
        '  #[serde(default, skip_serializing_if = "Option::is_none")]',
        '  #[cfg_attr(feature = "ts-export", ts(optional))]',
        '  pub ok_field: Option<String>,',
        '}',
      ].join('\n'),
      'docs/subsystems/README.md': '| **Core** | `src-tauri/crates/bcm-core/src/lib.rs` | ok |\n',
    });
    try {
      const violations = collectInvariantViolations(root);
      const numViolations = violations.filter((v) => v.rule === 'labelled-number-inputs');
      const tsOptViolations = violations.filter((v) => v.rule === 'ts-optional-skip-serializing-if');
      expect(numViolations.length).toBe(2);
      expect(tsOptViolations).toHaveLength(1);
      expect(tsOptViolations[0].message).toContain('missing_skip');
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('catches tokio::task::spawn/spawn_blocking in setup, cross-crate & nested serde(default), destructured new IPC catches, and markdown/no-dot screenshots (#601)', () => {
    const root = makeTmpRepo({
      'src-tauri/crates/bcm-app/src/lib.rs': [
        'fn setup_helper() {',
        '  tokio::task::spawn(async {});',
        '  tokio::spawn_blocking(|| {});',
        '}',
        'pub fn run() {',
        '  tauri::Builder::default().setup(|_app| { setup_helper(); Ok(()) });',
        '}',
      ].join('\n'),
      'src-tauri/crates/bcm-core/src/lib.rs': [
        '#[derive(Deserialize)]',
        'pub struct AppSettings { pub x: i32 }',
      ].join('\n'),
      'src-tauri/crates/bcm-strategy/src/paper.rs': [
        '#[derive(Deserialize)]',
        'pub struct AutoPosition { pub qty: f64 }',
      ].join('\n'),
      'src-tauri/crates/bcm-strategy/src/onchain.rs': [
        '#[derive(Deserialize)]',
        'pub struct PaperMemePosition { pub qty: f64 }',
        '#[derive(Deserialize)]',
        'pub struct ClosedMemeTrade { pub pnl: f64 }',
      ].join('\n'),
      'src/features/settings/DestructuredIpc.tsx': [
        'export async function bad(b: any) {',
        '  const { saveSecretsBatch, getPersonalAccountSnapshot, comparePersonalWithTrader, getMobileMonitoringStatus } = b;',
        '  await saveSecretsBatch([]).catch(() => {});',
        '  await getPersonalAccountSnapshot().catch(() => null);',
        '  await comparePersonalWithTrader("1", 1).catch(() => {});',
        '  await getMobileMonitoringStatus().catch(() => void 0);',
        '}',
      ].join('\n'),
      'README.md': [
        '![dark](docs/screenshots/dark.png)',
        '<img src="docs/screenshots/light.png" alt="light" />',
      ].join('\n'),
      'docs/subsystems/README.md': '| **Core** | `bcm-core`, `bcm-strategy`, `bcm-app` | ok |\n',
    });
    fs.mkdirSync(path.join(root, 'docs', 'screenshots'), { recursive: true });
    fs.writeFileSync(path.join(root, 'docs', 'screenshots', 'dark.png'), makeSolidPng(24, 26, 32));
    fs.writeFileSync(path.join(root, 'docs', 'screenshots', 'light.png'), makeSolidPng(250, 250, 250));
    try {
      const violations = collectInvariantViolations(root);
      const setupViolations = violations.filter((v) => v.rule === 'no-bare-tokio-spawn-in-setup');
      const serdeViolations = violations.filter((v) => v.rule === 'strategy-config-serde-default');
      const ipcViolations = violations.filter((v) => v.rule === 'critical-ipc-empty-catch');
      const readmeThemeViolations = violations.filter(
        (v) => v.rule === 'readme-screenshot-theme-consistency',
      );
      expect(setupViolations.length).toBe(2);
      expect(serdeViolations.length).toBe(4);
      expect(ipcViolations.length).toBe(4);
      expect(readmeThemeViolations.length).toBeGreaterThanOrEqual(1);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
