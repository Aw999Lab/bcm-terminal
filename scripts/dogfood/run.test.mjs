import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const DOGFOOD_DIR = path.dirname(fileURLToPath(import.meta.url));
const RUN_SCRIPT = path.join(DOGFOOD_DIR, 'run.ps1');
const CONCURRENCY_SCRIPT = path.join(DOGFOOD_DIR, 'lib', 'concurrency.ps1');
const CLEANUP_SCRIPT = path.join(DOGFOOD_DIR, 'lib', 'cleanup.ps1');
const isWindows = process.platform === 'win32';

function resolvePwsh() {
  const candidates = isWindows
    ? ['C:\\Program Files\\PowerShell\\7\\pwsh.exe', 'pwsh']
    : [process.env.PWSH_BIN, '/opt/homebrew/bin/pwsh', '/usr/local/bin/pwsh', 'pwsh'].filter(Boolean);
  for (const cand of candidates) {
    const res = spawnSync(cand, ['-NoProfile', '-Command', '$PSVersionTable.PSVersion.Major'], {
      encoding: 'utf8',
      timeout: 5000,
    });
    if (res.status === 0) return cand;
  }
  return null;
}

const PWSH_BIN = resolvePwsh();

function runPwshAsync(args, { env = process.env, timeoutMs = 30000 } = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(PWSH_BIN, args, { env });
    let stdout = '';
    let stderr = '';
    const timer = setTimeout(() => {
      child.kill();
      reject(new Error(`pwsh timed out after ${timeoutMs}ms\nstdout:\n${stdout}\nstderr:\n${stderr}`));
    }, timeoutMs);
    child.stdout.on('data', (d) => {
      stdout += d.toString();
    });
    child.stderr.on('data', (d) => {
      stderr += d.toString();
    });
    child.on('error', (err) => {
      clearTimeout(timer);
      reject(err);
    });
    child.on('close', (status) => {
      clearTimeout(timer);
      resolve({ status, stdout, stderr });
    });
  });
}

function createMockRunRepo(tmpBase) {
  const repoDir = path.join(tmpBase, 'repo');
  const dogfoodDir = path.join(repoDir, 'scripts', 'dogfood');
  const libDir = path.join(dogfoodDir, 'lib');
  fs.mkdirSync(libDir, { recursive: true });
  fs.copyFileSync(RUN_SCRIPT, path.join(dogfoodDir, 'run.ps1'));
  fs.copyFileSync(CONCURRENCY_SCRIPT, path.join(libDir, 'concurrency.ps1'));
  if (fs.existsSync(CLEANUP_SCRIPT)) {
    fs.copyFileSync(CLEANUP_SCRIPT, path.join(libDir, 'cleanup.ps1'));
  }

  // Minimal playwright-core sentinel so Ensure-DogfoodNodeDeps succeeds offline
  const pwPkg = path.join(repoDir, 'node_modules', 'playwright-core', 'package.json');
  fs.mkdirSync(path.dirname(pwPkg), { recursive: true });
  fs.writeFileSync(pwPkg, '{"name":"playwright-core"}', 'utf8');

  // Mock launch-smoke.ps1: succeed immediately without spawning a real GUI app
  fs.writeFileSync(
    path.join(dogfoodDir, 'launch-smoke.ps1'),
    'param([string]$Exe,[int]$Seconds=30,[int]$Port=9333,[switch]$ForceRestart,[switch]$Sandbox)\nWrite-Output "MOCK LAUNCH SMOKE PASSED (port=$Port, sandbox=$Sandbox)"\nexit 0\n',
    'utf8',
  );

  // Mock lib/check-cdp.mjs: succeed immediately
  fs.writeFileSync(path.join(libDir, 'check-cdp.mjs'), 'process.exit(0);\n', 'utf8');

  // Mock run-scenarios.mjs: write a passing report.json and summary.md into --out dir
  fs.writeFileSync(
    path.join(dogfoodDir, 'run-scenarios.mjs'),
    [
      "import fs from 'node:fs';",
      "import path from 'node:path';",
      'const args = process.argv.slice(2);',
      "const outDir = args[args.indexOf('--out') + 1];",
      "const version = args[args.indexOf('--version') + 1] || 'unknown';",
      'fs.mkdirSync(outDir, { recursive: true });',
      "fs.writeFileSync(path.join(outDir, 'report.json'), JSON.stringify({ runId: path.basename(outDir), version, status: 'passed', scenarios: [{ name: '01-futures-kline', status: 'passed', durationMs: 10 }] }, null, 2));",
      "fs.writeFileSync(path.join(outDir, 'summary.md'), '| Scenario | Status |\\n| --- | --- |\\n| 01-futures-kline | passed |\\n');",
      'process.exit(0);',
    ].join('\n'),
    'utf8',
  );

  const dummyExe = path.join(repoDir, isWindows ? 'binance-copy-monitor.exe' : 'binance-copy-monitor');
  fs.writeFileSync(dummyExe, 'mock-exe', 'utf8');
  return { repoDir, dogfoodDir, dummyExe };
}

describe.skipIf(!PWSH_BIN)('scripts/dogfood/run.ps1 mode guards (#501)', () => {
  it.skipIf(!isWindows)(
    'does not false-fail -Installer runs with app-alive-after-scenarios when sandbox-instance.json is absent (#501)',
    () => {
      const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-run-installer-'));
      try {
        const { repoDir, dogfoodDir, dummyExe } = createMockRunRepo(tmpBase);
        const res = spawnSync(
          PWSH_BIN,
          [
            '-NoProfile',
            '-File',
            path.join(dogfoodDir, 'run.ps1'),
            '-Installer',
            '-SkipInstall',
            '-SkipFileIssues',
            '-Exe',
            dummyExe,
            '-Port',
            '19444',
          ],
          {
            encoding: 'utf8',
            env: { ...process.env, BCM_DOGFOOD_RUN_MUTEX: `Global\\BCM_TEST_RUN_INST_${process.pid}` },
            timeout: 30000,
          },
        );

        expect(res.status, `${res.stdout}\n${res.stderr}`).toBe(0);
        const runsDir = path.join(repoDir, 'dogfood-runs');
        const runFolders = fs.readdirSync(runsDir).filter((name) => /^\d{8}-\d{6}(?:-p\d+-[0-9a-f]+)?$/.test(name));
        expect(runFolders).toHaveLength(1);
        const report = JSON.parse(
          fs.readFileSync(path.join(runsDir, runFolders[0], 'report.json'), 'utf8'),
        );
        expect(report.status).toBe('passed');
        expect(report.scenarios.map((s) => s.name)).not.toContain('app-alive-after-scenarios');
      } finally {
        fs.rmSync(tmpBase, { recursive: true, force: true });
      }
    },
  );

  it('still flags app-alive-after-scenarios in sandbox mode when sandbox process is dead (#501)', async () => {
    const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-run-sandbox-dead-'));
    const cdpServer = http.createServer((req, res) => {
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end('[{"id":"page-1","type":"page","url":"http://localhost/"}]');
    });
    await new Promise((resolve) => cdpServer.listen(0, '127.0.0.1', resolve));
    const port = cdpServer.address().port;
    try {
      const { repoDir, dogfoodDir, dummyExe } = createMockRunRepo(tmpBase);
      const res = await runPwshAsync(
        [
          '-NoProfile',
          '-File',
          path.join(dogfoodDir, 'run.ps1'),
          '-SkipInstall',
          '-SkipFileIssues',
          '-Exe',
          dummyExe,
          '-Port',
          String(port),
        ],
        {
          env: { ...process.env, BCM_DOGFOOD_RUN_MUTEX: `Global\\BCM_TEST_RUN_DEAD_${process.pid}` },
        },
      );

      expect(res.status, `${res.stdout}\n${res.stderr}`).toBe(1);
      const runsDir = path.join(repoDir, 'dogfood-runs');
      const runFolders = fs.readdirSync(runsDir).filter((name) => /^\d{8}-\d{6}(?:-p\d+-[0-9a-f]+)?$/.test(name));
      expect(runFolders).toHaveLength(1);
      const report = JSON.parse(
        fs.readFileSync(path.join(runsDir, runFolders[0], 'report.json'), 'utf8'),
      );
      expect(report.status).toBe('failed');
      expect(report.scenarios.map((s) => s.name)).toContain('app-alive-after-scenarios');
    } finally {
      cdpServer.close();
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  });

  it('resolves version tag from macOS Info.plist when -SkipInstall -Exe omits -Tag (#559)', () => {
    const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-run-plist-ver-'));
    try {
      const { repoDir, dogfoodDir } = createMockRunRepo(tmpBase);
      const appMacOs = path.join(tmpBase, 'BCM Terminal.app', 'Contents', 'MacOS');
      const appContents = path.dirname(appMacOs);
      fs.mkdirSync(appMacOs, { recursive: true });
      const appBin = path.join(appMacOs, 'binance-copy-monitor');
      fs.writeFileSync(appBin, 'mock-bin', 'utf8');
      fs.writeFileSync(
        path.join(appContents, 'Info.plist'),
        '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>CFBundleShortVersionString</key><string>0.5.35</string></dict></plist>\n',
        'utf8',
      );
      const res = spawnSync(
        PWSH_BIN,
        [
          '-NoProfile',
          '-File',
          path.join(dogfoodDir, 'run.ps1'),
          '-SkipInstall',
          '-SkipFileIssues',
          '-Exe',
          appBin,
          '-Port',
          '19445',
        ],
        {
          encoding: 'utf8',
          env: { ...process.env, BCM_DOGFOOD_RUN_MUTEX: `Global\\BCM_TEST_RUN_PLIST_${process.pid}` },
          timeout: 30000,
        },
      );
      const runsDir = path.join(repoDir, 'dogfood-runs');
      const runFolders = fs.readdirSync(runsDir).filter((name) => /^\d{8}-\d{6}(?:-p\d+-[0-9a-f]+)?$/.test(name));
      expect(runFolders).toHaveLength(1);
      const report = JSON.parse(
        fs.readFileSync(path.join(runsDir, runFolders[0], 'report.json'), 'utf8'),
      );
      expect(report.version, `${res.stdout}\n${res.stderr}`).toBe('v0.5.35');
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  });

  it('does not leave empty 0-byte timestamp directory when target executable is missing (#591)', () => {
    const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-run-nodir-'));
    try {
      const { repoDir, dogfoodDir } = createMockRunRepo(tmpBase);
      const missingExe = path.join(tmpBase, 'missing-binance-copy-monitor');
      const res = spawnSync(
        PWSH_BIN,
        [
          '-NoProfile',
          '-File',
          path.join(dogfoodDir, 'run.ps1'),
          '-SkipInstall',
          '-SkipFileIssues',
          '-Exe',
          missingExe,
          '-Port',
          '19446',
        ],
        {
          encoding: 'utf8',
          env: { ...process.env, BCM_DOGFOOD_RUN_MUTEX: `Global\\BCM_TEST_RUN_EMPTY_${process.pid}` },
          timeout: 30000,
        },
      );
      expect(res.status).not.toBe(0);
      const runsDir = path.join(repoDir, 'dogfood-runs');
      const runFolders = fs.existsSync(runsDir)
        ? fs.readdirSync(runsDir).filter((name) => /^\d{8}-\d{6}(?:-p\d+-[0-9a-f]+)?$/.test(name))
        : [];
      expect(runFolders).toEqual([]);
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  });

  it('falls back to tauri.conf.json version when -Exe lacks Info.plist and -Tag (#539)', async () => {
    const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-run-tauri-conf-ver-'));
    const cdpServer = http.createServer((req, res) => {
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end('[{"id":"page-1","type":"page","url":"http://localhost/"}]');
    });
    await new Promise((resolve) => cdpServer.listen(0, '127.0.0.1', resolve));
    const port = cdpServer.address().port;
    try {
      const { repoDir, dogfoodDir, dummyExe } = createMockRunRepo(tmpBase);
      const tauriConfPath = path.join(repoDir, 'src-tauri', 'crates', 'bcm-app', 'tauri.conf.json');
      fs.mkdirSync(path.dirname(tauriConfPath), { recursive: true });
      fs.writeFileSync(tauriConfPath, JSON.stringify({ version: '0.5.36' }), 'utf8');

      const res = await runPwshAsync(
        [
          '-NoProfile',
          '-File',
          path.join(dogfoodDir, 'run.ps1'),
          '-SkipInstall',
          '-SkipFileIssues',
          '-Exe',
          dummyExe,
          '-Port',
          String(port),
        ],
        {
          env: { ...process.env, BCM_DOGFOOD_RUN_MUTEX: `Global\\BCM_TEST_RUN_CONF_${process.pid}` },
        },
      );
      const runsDir = path.join(repoDir, 'dogfood-runs');
      const runFolders = fs.readdirSync(runsDir).filter((name) => /^\d{8}-\d{6}(?:-p\d+-[0-9a-f]+)?$/.test(name));
      expect(runFolders).toHaveLength(1);
      const report = JSON.parse(
        fs.readFileSync(path.join(runsDir, runFolders[0], 'report.json'), 'utf8'),
      );
      expect(report.version, `${res.stdout}\n${res.stderr}`).toBe('v0.5.36');
    } finally {
      cdpServer.close();
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  });

  it.skipIf(isWindows)(
    'accepts macOS .app bundle directory as -Exe and resolves Info.plist version (#616)',
    async () => {
      const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-run-app-bundle-'));
      const cdpServer = http.createServer((req, res) => {
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end('[{"id":"page-1","type":"page","url":"http://localhost/"}]');
      });
      await new Promise((resolve) => cdpServer.listen(0, '127.0.0.1', resolve));
      const port = cdpServer.address().port;
      try {
        const { repoDir, dogfoodDir } = createMockRunRepo(tmpBase);
        const appBundle = path.join(tmpBase, 'BCM Terminal.app');
        const appMacOs = path.join(appBundle, 'Contents', 'MacOS');
        fs.mkdirSync(appMacOs, { recursive: true });
        fs.writeFileSync(path.join(appMacOs, 'binance-copy-monitor'), 'mock-bin', 'utf8');
        fs.writeFileSync(
          path.join(appBundle, 'Contents', 'Info.plist'),
          '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>CFBundleShortVersionString</key><string>0.5.36</string></dict></plist>\n',
          'utf8',
        );

        const res = await runPwshAsync(
          [
            '-NoProfile',
            '-File',
            path.join(dogfoodDir, 'run.ps1'),
            '-SkipInstall',
            '-SkipFileIssues',
            '-Exe',
            appBundle,
            '-Port',
            String(port),
          ],
          {
            env: { ...process.env, BCM_DOGFOOD_RUN_MUTEX: `Global\\BCM_TEST_RUN_APPBUNDLE_${process.pid}` },
          },
        );

        const runsDir = path.join(repoDir, 'dogfood-runs');
        const runFolders = fs.readdirSync(runsDir).filter((name) => /^\d{8}-\d{6}(?:-p\d+-[0-9a-f]+)?$/.test(name));
        expect(runFolders, `${res.stdout}\n${res.stderr}`).toHaveLength(1);
        const report = JSON.parse(
          fs.readFileSync(path.join(runsDir, runFolders[0], 'report.json'), 'utf8'),
        );
        expect(report.version, `${res.stdout}\n${res.stderr}`).toBe('v0.5.36');
      } finally {
        cdpServer.close();
        fs.rmSync(tmpBase, { recursive: true, force: true });
      }
    },
  );

  it('does not misattribute repo HEAD version to external standalone binary without version metadata (#616)', async () => {
    const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-run-external-bin-'));
    const cdpServer = http.createServer((req, res) => {
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end('[{"id":"page-1","type":"page","url":"http://localhost/"}]');
    });
    await new Promise((resolve) => cdpServer.listen(0, '127.0.0.1', resolve));
    const port = cdpServer.address().port;
    try {
      const { repoDir, dogfoodDir } = createMockRunRepo(tmpBase);
      const tauriConfPath = path.join(repoDir, 'src-tauri', 'crates', 'bcm-app', 'tauri.conf.json');
      fs.mkdirSync(path.dirname(tauriConfPath), { recursive: true });
      fs.writeFileSync(tauriConfPath, JSON.stringify({ version: '0.5.37' }), 'utf8');
      fs.writeFileSync(path.join(repoDir, 'package.json'), JSON.stringify({ version: '0.5.37' }), 'utf8');

      const externalExe = path.join(
        tmpBase,
        'external-old-build',
        isWindows ? 'binance-copy-monitor.exe' : 'binance-copy-monitor',
      );
      fs.mkdirSync(path.dirname(externalExe), { recursive: true });
      fs.writeFileSync(externalExe, 'stale-bin', 'utf8');

      const res = await runPwshAsync(
        [
          '-NoProfile',
          '-File',
          path.join(dogfoodDir, 'run.ps1'),
          '-SkipInstall',
          '-SkipFileIssues',
          '-Exe',
          externalExe,
          '-Port',
          String(port),
        ],
        {
          env: { ...process.env, BCM_DOGFOOD_RUN_MUTEX: `Global\\BCM_TEST_RUN_EXT_${process.pid}` },
        },
      );

      const runsDir = path.join(repoDir, 'dogfood-runs');
      const runFolders = fs.readdirSync(runsDir).filter((name) => /^\d{8}-\d{6}(?:-p\d+-[0-9a-f]+)?$/.test(name));
      expect(runFolders, `${res.stdout}\n${res.stderr}`).toHaveLength(1);
      const report = JSON.parse(
        fs.readFileSync(path.join(runsDir, runFolders[0], 'report.json'), 'utf8'),
      );
      expect(report.version, `${res.stdout}\n${res.stderr}`).toBe('unknown');
    } finally {
      cdpServer.close();
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  });

  it('fails when check-cdp.mjs --require-sandbox exits 1 instead of running scenarios (#621)', async () => {
    const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-run-cdp-fail-'));
    const cdpServer = http.createServer((req, res) => {
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end('[{"id":"page-1","type":"page","url":"http://localhost/"}]');
    });
    await new Promise((resolve) => cdpServer.listen(0, '127.0.0.1', resolve));
    const port = cdpServer.address().port;
    try {
      const { repoDir, dogfoodDir, dummyExe } = createMockRunRepo(tmpBase);
      const scenariosMarker = path.join(tmpBase, 'scenarios-ran.txt');
      fs.writeFileSync(
        path.join(dogfoodDir, 'lib', 'check-cdp.mjs'),
        'console.error("ROOT_EMPTY_CHECK_FAILED"); process.exit(1);\n',
        'utf8',
      );
      fs.writeFileSync(
        path.join(dogfoodDir, 'run-scenarios.mjs'),
        `import fs from 'node:fs'; fs.writeFileSync(${JSON.stringify(scenariosMarker)}, '1'); process.exit(0);\n`,
        'utf8',
      );

      const res = await runPwshAsync(
        [
          '-NoProfile',
          '-File',
          path.join(dogfoodDir, 'run.ps1'),
          '-SkipInstall',
          '-SkipFileIssues',
          '-Exe',
          dummyExe,
          '-Port',
          String(port),
        ],
        {
          env: { ...process.env, BCM_DOGFOOD_RUN_MUTEX: `Global\\BCM_TEST_CDP_FAIL_${process.pid}` },
        },
      );

      expect(res.status).toBe(1);
      expect(fs.existsSync(scenariosMarker)).toBe(false);
      const runsDir = path.join(repoDir, 'dogfood-runs');
      const runFolders = fs.readdirSync(runsDir).filter((name) => /^\d{8}-\d{6}(?:-p\d+-[0-9a-f]+)?$/.test(name));
      expect(runFolders).toHaveLength(1);
      const report = JSON.parse(fs.readFileSync(path.join(runsDir, runFolders[0], 'report.json'), 'utf8'));
      expect(report.status).toBe('failed');
      expect(report.launchFailure).toContain('ROOT_EMPTY_CHECK_FAILED');
    } finally {
      cdpServer.close();
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  });

  it('does not kill concurrent sandbox on -StopAfterRun when launch-smoke exits 2 BLOCKED (#621)', async () => {
    const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-run-blocked-nokill-'));
    let victim = null;
    try {
      const { repoDir, dogfoodDir, dummyExe } = createMockRunRepo(tmpBase);
      victim = spawn(process.execPath, ['-e', 'setTimeout(() => {}, 30000)'], { stdio: 'ignore' });
      const instPath = path.join(repoDir, 'dogfood-runs', 'sandbox-instance-19555.json');
      fs.mkdirSync(path.dirname(instPath), { recursive: true });
      fs.writeFileSync(
        instPath,
        JSON.stringify({ pid: victim.pid, port: 19555, exe_path: dummyExe, started_at: new Date().toISOString() }),
        'utf8',
      );
      fs.writeFileSync(
        path.join(dogfoodDir, 'launch-smoke.ps1'),
        'param([string]$Exe,[int]$Seconds=30,[int]$Port=9333,[switch]$ForceRestart,[switch]$Sandbox)\nWrite-Host "BLOCKED: concurrent"\nexit 2\n',
        'utf8',
      );

      const res = await runPwshAsync(
        [
          '-NoProfile',
          '-File',
          path.join(dogfoodDir, 'run.ps1'),
          '-SkipInstall',
          '-SkipFileIssues',
          '-StopAfterRun',
          '-Exe',
          dummyExe,
          '-Port',
          '19555',
        ],
        {
          env: { ...process.env, BCM_DOGFOOD_RUN_MUTEX: `Global\\BCM_TEST_BLOCKED_NOKILL_${process.pid}` },
        },
      );

      expect(res.status).toBe(2);
      expect(() => process.kill(victim.pid, 0)).not.toThrow();
    } finally {
      if (victim) {
        try { victim.kill('SIGKILL'); } catch {}
      }
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  });
});
