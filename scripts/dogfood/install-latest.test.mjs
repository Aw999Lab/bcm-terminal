import { spawn, spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const DOGFOOD_DIR = path.dirname(fileURLToPath(import.meta.url));
const INSTALL_SCRIPT = path.join(DOGFOOD_DIR, 'install-latest.ps1');
const CONCURRENCY_SCRIPT = path.join(DOGFOOD_DIR, 'lib', 'concurrency.ps1');

function resolvePwsh() {
  const candidates =
    process.platform === 'win32'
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

function escapePsSingleQuote(value) {
  return String(value).replace(/'/g, "''");
}

function resolvePlatformAssetName() {
  const arch = process.arch === 'arm64' ? 'arm64' : 'amd64';
  if (process.platform === 'win32') return `BinanceCopyMonitor-v2-windows-${arch}.exe`;
  if (process.platform === 'darwin') return `BinanceCopyMonitor-v2-darwin-${arch}.zip`;
  return `BinanceCopyMonitor-v2-linux-${arch}`;
}

function createFakeRepoWithMockGh(
  tmpBase,
  { payload = 'fake-exe-binary', shaMismatch = false, omitChecksums = false, delayMs = 0, checkMarker = false } = {},
) {
  const repoDir = path.join(tmpBase, 'repo');
  const dogfoodDir = path.join(repoDir, 'scripts', 'dogfood');
  const libDir = path.join(dogfoodDir, 'lib');
  fs.mkdirSync(libDir, { recursive: true });
  fs.copyFileSync(INSTALL_SCRIPT, path.join(dogfoodDir, 'install-latest.ps1'));
  fs.copyFileSync(CONCURRENCY_SCRIPT, path.join(libDir, 'concurrency.ps1'));
  const cleanupLib = path.join(DOGFOOD_DIR, 'lib', 'cleanup.ps1');
  if (fs.existsSync(cleanupLib)) {
    fs.copyFileSync(cleanupLib, path.join(libDir, 'cleanup.ps1'));
  }

  const binDir = path.join(tmpBase, 'mock-bin');
  fs.mkdirSync(binDir, { recursive: true });
  const assetName = resolvePlatformAssetName();
  let assetBytes;
  if (process.platform === 'darwin') {
    const stageDir = path.join(tmpBase, 'zip-stage');
    const appBin = path.join(stageDir, 'BCM Terminal.app', 'Contents', 'MacOS', 'binance-copy-monitor');
    fs.mkdirSync(path.dirname(appBin), { recursive: true });
    fs.writeFileSync(appBin, payload, 'utf8');
    fs.chmodSync(appBin, 0o755);
    const zipPath = path.join(tmpBase, assetName);
    spawnSync('ditto', ['-c', '-k', '--keepParent', path.join(stageDir, 'BCM Terminal.app'), zipPath], { stdio: 'pipe' });
    assetBytes = fs.readFileSync(zipPath);
  } else {
    assetBytes = Buffer.from(payload, 'utf8');
  }

  const prebuiltAssetPath = path.join(tmpBase, 'fixture-asset.bin');
  fs.writeFileSync(prebuiltAssetPath, assetBytes);
  const hash = crypto.createHash('sha256').update(assetBytes).digest('hex');
  const expectedHash = shaMismatch ? '0'.repeat(64) : hash;

  const mockGhJs = path.join(binDir, 'mock-gh.mjs');
  fs.writeFileSync(
    mockGhJs,
    [
      "import fs from 'node:fs';",
      "import path from 'node:path';",
      'const args = process.argv.slice(2);',
      "if (args[0] === 'release' && args[1] === 'download') {",
      "  const dirIdx = args.indexOf('--dir');",
      "  const patIdx = args.indexOf('--pattern');",
      '  const dir = args[dirIdx + 1];',
      '  const pattern = args[patIdx + 1];',
      '  fs.mkdirSync(dir, { recursive: true });',
      '  if (pattern === \'SHA256SUMS\') {',
      omitChecksums
        ? '    process.exit(1);'
        : `    fs.writeFileSync(path.join(dir, 'SHA256SUMS'), '${expectedHash}  ${assetName}\\n', 'utf8');`,
      '  } else {',
      `    const marker = path.join(dir, '.in-flight-marker');`,
      checkMarker ? `    fs.writeFileSync(marker, String(process.pid), 'utf8');` : '',
      delayMs > 0 ? `    await new Promise((r) => setTimeout(r, ${delayMs}));` : '',
      checkMarker
        ? `    if (!fs.existsSync(marker)) { console.error('IN_FLIGHT_DIR_WIPED'); process.exit(99); }`
        : '',
      `    fs.copyFileSync(${JSON.stringify(prebuiltAssetPath)}, path.join(dir, ${JSON.stringify(assetName)}));`,
      '  }',
      '  process.exit(0);',
      '}',
      "console.log(JSON.stringify({ tagName: 'v0.5.28' }));",
    ].join('\n'),
    'utf8',
  );

  if (process.platform === 'win32') {
    fs.writeFileSync(
      path.join(binDir, 'gh.cmd'),
      `@echo off\r\n"${process.execPath}" "${mockGhJs}" %*\r\n`,
      'utf8',
    );
  } else {
    const ghSh = path.join(binDir, 'gh');
    fs.writeFileSync(ghSh, `#!/bin/sh\nexec "${process.execPath}" "${mockGhJs}" "$@"\n`, 'utf8');
    fs.chmodSync(ghSh, 0o755);
  }

  return { repoDir, binDir, scriptPath: path.join(dogfoodDir, 'install-latest.ps1') };
}

describe.skipIf(!PWSH_BIN)('scripts/dogfood/install-latest.ps1 & sandbox hygiene (#380)', () => {
  it('installs portable binary cleanly, removes tmp/portable-* dir, and prunes stale portable/bin bloat', () => {
    const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-install-latest-'));
    try {
      const { repoDir, binDir, scriptPath } = createFakeRepoWithMockGh(tmpBase);
      const runsDir = path.join(repoDir, 'dogfood-runs');
      const staleTmp = path.join(runsDir, 'tmp', 'portable-v0.5.20');
      const staleBin = path.join(runsDir, 'bin', 'v0.5.20');
      fs.mkdirSync(staleTmp, { recursive: true });
      fs.mkdirSync(staleBin, { recursive: true });
      fs.writeFileSync(path.join(staleTmp, 'stale.exe'), 'old-tmp', 'utf8');
      fs.writeFileSync(path.join(staleBin, 'binance-copy-monitor.exe'), 'old-bin', 'utf8');
      const oldDate = new Date(Date.now() - 4 * 3600 * 1000);
      fs.utimesSync(staleTmp, oldDate, oldDate);

      const pathSep = process.platform === 'win32' ? ';' : ':';
      const res = spawnSync(
        PWSH_BIN,
        ['-NoProfile', '-File', scriptPath, '-Tag', 'v0.5.28', '-Portable', '-Json'],
        {
          encoding: 'utf8',
          env: { ...process.env, PATH: `${binDir}${pathSep}${process.env.PATH || ''}` },
          timeout: 30000,
        },
      );

      expect(res.status, res.stderr || res.stdout).toBe(0);
      const parsed = JSON.parse((res.stdout || '').trim().split(/\r?\n/).pop());
      expect(parsed.tag).toBe('v0.5.28');
      expect(fs.existsSync(parsed.exe_path)).toBe(true);
      expect(fs.existsSync(path.join(runsDir, 'tmp', 'portable-v0.5.28'))).toBe(false);
      expect(fs.existsSync(staleTmp)).toBe(false);
      expect(fs.existsSync(staleBin)).toBe(false);
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  });

  it('always removes tmp/portable-* directory in finally even when SHA256 verification fails', () => {
    const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-install-fail-'));
    try {
      const { repoDir, binDir, scriptPath } = createFakeRepoWithMockGh(tmpBase, { shaMismatch: true });
      const pathSep = process.platform === 'win32' ? ';' : ':';
      const res = spawnSync(
        PWSH_BIN,
        ['-NoProfile', '-File', scriptPath, '-Tag', 'v0.5.28', '-Portable'],
        {
          encoding: 'utf8',
          env: { ...process.env, PATH: `${binDir}${pathSep}${process.env.PATH || ''}` },
          timeout: 30000,
        },
      );

      expect(res.status).not.toBe(0);
      expect(fs.existsSync(path.join(repoDir, 'dogfood-runs', 'tmp', 'portable-v0.5.28'))).toBe(false);
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  });

  it('blocks by default when SHA256SUMS is missing and allows bypass only with -AllowMissingChecksums (#408)', () => {
    const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-install-nosums-'));
    try {
      const { repoDir, binDir, scriptPath } = createFakeRepoWithMockGh(tmpBase, { omitChecksums: true });
      const pathSep = process.platform === 'win32' ? ';' : ':';
      const env = { ...process.env, PATH: `${binDir}${pathSep}${process.env.PATH || ''}` };
      const expectedExe =
        process.platform === 'win32'
          ? path.join(repoDir, 'dogfood-runs', 'bin', 'v0.5.28', 'binance-copy-monitor.exe')
          : process.platform === 'darwin'
            ? path.join(repoDir, 'dogfood-runs', 'bin', 'v0.5.28', 'BCM Terminal.app', 'Contents', 'MacOS', 'binance-copy-monitor')
            : path.join(repoDir, 'dogfood-runs', 'bin', 'v0.5.28', 'binance-copy-monitor');

      const blockedRes = spawnSync(
        PWSH_BIN,
        ['-NoProfile', '-File', scriptPath, '-Tag', 'v0.5.28', '-Portable'],
        { encoding: 'utf8', env, timeout: 30000 },
      );
      expect(blockedRes.status).not.toBe(0);
      expect(`${blockedRes.stdout || ''}\n${blockedRes.stderr || ''}`).toMatch(/SHA256SUMS/i);
      expect(fs.existsSync(expectedExe)).toBe(false);

      const allowedRes = spawnSync(
        PWSH_BIN,
        ['-NoProfile', '-File', scriptPath, '-Tag', 'v0.5.28', '-Portable', '-AllowMissingChecksums', '-Json'],
        { encoding: 'utf8', env, timeout: 30000 },
      );
      expect(allowedRes.status, allowedRes.stderr || allowedRes.stdout).toBe(0);
      expect(fs.existsSync(expectedExe)).toBe(true);
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  });

  it('prunes empty run dirs, expired tmp logs, and aged ai-user screenshot folders while keeping active files', () => {
    const cleanupLib = path.join(DOGFOOD_DIR, 'lib', 'cleanup.ps1');
    expect(fs.existsSync(cleanupLib)).toBe(true);

    const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-cleanup-'));
    try {
      const runsDir = path.join(tmpBase, 'dogfood-runs');
      const tmpDir = path.join(runsDir, 'tmp');
      const emptyRun = path.join(runsDir, '20261208-060830');
      const validRun = path.join(runsDir, '20261208-070000');
      const oldAiDay = path.join(runsDir, 'ai-user', '20261201');
      const freshAiDay = path.join(runsDir, 'ai-user', '20261211');
      const oldLog = path.join(tmpDir, 'ensure-20261208-060830.stdout.log');
      const oldInstallerTmp = path.join(tmpDir, 'installer-v0.5.20');
      const oldLock = path.join(tmpDir, 'install-portable-v0.5.20.lock');
      const freshLog = path.join(tmpDir, 'ensure-fresh.stdout.log');
      const freshLock = path.join(tmpDir, 'install-portable-v0.5.28.lock');

      fs.mkdirSync(tmpDir, { recursive: true });
      fs.mkdirSync(oldInstallerTmp, { recursive: true });
      fs.mkdirSync(emptyRun, { recursive: true });
      fs.mkdirSync(validRun, { recursive: true });
      fs.mkdirSync(oldAiDay, { recursive: true });
      fs.mkdirSync(freshAiDay, { recursive: true });
      fs.writeFileSync(path.join(validRun, 'report.json'), '{"status":"passed"}', 'utf8');
      fs.writeFileSync(path.join(oldAiDay, 'shot.png'), 'png', 'utf8');
      fs.writeFileSync(path.join(freshAiDay, 'shot.png'), 'png', 'utf8');
      fs.writeFileSync(path.join(runsDir, 'ai-user', 'state.json'), '{}', 'utf8');
      fs.writeFileSync(path.join(oldInstallerTmp, 'setup.exe'), 'setup', 'utf8');
      fs.writeFileSync(oldLog, 'old', 'utf8');
      fs.writeFileSync(oldLock, '', 'utf8');
      fs.writeFileSync(freshLog, 'fresh', 'utf8');
      fs.writeFileSync(freshLock, '', 'utf8');

      const oldDate = new Date(Date.now() - 72 * 3600 * 1000);
      fs.utimesSync(emptyRun, oldDate, oldDate);
      fs.utimesSync(oldAiDay, oldDate, oldDate);
      fs.utimesSync(oldInstallerTmp, oldDate, oldDate);
      fs.utimesSync(oldLog, oldDate, oldDate);
      fs.utimesSync(oldLock, oldDate, oldDate);

      const psCmd = `
        $ErrorActionPreference = 'Stop';
        . '${escapePsSingleQuote(cleanupLib)}';
        Clear-DogfoodStaleArtifacts -RunsRoot '${escapePsSingleQuote(runsDir)}' -TmpMaxAgeHours 2 -AiUserMaxAgeDays 2;
      `;
      const res = spawnSync(PWSH_BIN, ['-NoProfile', '-Command', psCmd], {
        encoding: 'utf8',
        timeout: 20000,
      });

      expect(res.status, res.stderr || res.stdout).toBe(0);
      expect(fs.existsSync(emptyRun)).toBe(false);
      expect(fs.existsSync(validRun)).toBe(true);
      expect(fs.existsSync(oldAiDay)).toBe(false);
      expect(fs.existsSync(freshAiDay)).toBe(true);
      expect(fs.existsSync(path.join(runsDir, 'ai-user', 'state.json'))).toBe(true);
      expect(fs.existsSync(oldInstallerTmp)).toBe(false);
      expect(fs.existsSync(oldLog)).toBe(false);
      expect(fs.existsSync(oldLock)).toBe(false);
      expect(fs.existsSync(freshLog)).toBe(true);
      expect(fs.existsSync(freshLock)).toBe(true);
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  });

  it('isolates per-process download directories and serializes concurrent installs without wiping in-flight downloads (#501)', async () => {
    const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-install-concurrent-'));
    try {
      const { repoDir, binDir, scriptPath } = createFakeRepoWithMockGh(tmpBase, {
        delayMs: 2000,
        checkMarker: true,
      });
      const pathSep = process.platform === 'win32' ? ';' : ':';
      const env = { ...process.env, PATH: `${binDir}${pathSep}${process.env.PATH || ''}` };
      const runOne = () =>
        new Promise((resolve) => {
          const child = spawn(
            PWSH_BIN,
            ['-NoProfile', '-File', scriptPath, '-Tag', 'v0.5.28', '-Portable', '-Force', '-Json'],
            { env },
          );
          let stdout = '';
          let stderr = '';
          child.stdout.on('data', (d) => {
            stdout += d.toString();
          });
          child.stderr.on('data', (d) => {
            stderr += d.toString();
          });
          child.on('close', (code) => resolve({ code, stdout, stderr }));
        });

      const first = runOne();
      await new Promise((r) => setTimeout(r, 400));
      const second = runOne();
      const [res1, res2] = await Promise.all([first, second]);

      expect(res1.code, `proc1 failed: ${res1.stdout}\n${res1.stderr}`).toBe(0);
      expect(res2.code, `proc2 failed: ${res2.stdout}\n${res2.stderr}`).toBe(0);
      expect(res1.stderr).not.toContain('IN_FLIGHT_DIR_WIPED');
      expect(res2.stderr).not.toContain('IN_FLIGHT_DIR_WIPED');

      const tmpDir = path.join(repoDir, 'dogfood-runs', 'tmp');
      const leftover = fs.readdirSync(tmpDir).filter((n) => n.startsWith('portable-v0.5.28'));
      expect(leftover).toEqual([]);
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 30000);

  it('rejects malformed -Repo arguments via [ValidatePattern] before invoking gh and accepts valid owner.name/repo_1 (#545)', () => {
    const badRepos = [
      '',
      'noslash',
      '../evil',
      './evil',
      'owner/..',
      'owner/.',
      'a/b/c',
      'foo/bar;calc',
      'owner/repo name',
      'Aw999Lab/bcm-terminal\n',
    ];
    for (const badRepo of badRepos) {
      const res = spawnSync(
        PWSH_BIN,
        ['-NoProfile', '-File', INSTALL_SCRIPT, '-Repo', badRepo, '-Tag', 'v0.5.28'],
        { encoding: 'utf8', timeout: 20000 },
      );
      expect(res.status, `install-latest.ps1 accepted invalid -Repo ${JSON.stringify(badRepo)}`).not.toBe(0);
      const combined = `${res.stdout || ''}\n${res.stderr || ''}`;
      expect(combined).toMatch(/ValidatePattern|cannot validate argument/i);
    }

    const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-install-repo-ok-'));
    try {
      const { binDir, scriptPath } = createFakeRepoWithMockGh(tmpBase);
      const pathSep = process.platform === 'win32' ? ';' : ':';
      const res = spawnSync(
        PWSH_BIN,
        ['-NoProfile', '-File', scriptPath, '-Repo', 'owner.name/repo_1-test', '-Tag', 'v0.5.28', '-Portable', '-Json'],
        {
          encoding: 'utf8',
          env: { ...process.env, PATH: `${binDir}${pathSep}${process.env.PATH || ''}` },
          timeout: 30000,
        },
      );
      expect(res.status, res.stderr || res.stdout).toBe(0);
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 60000);

  it('invalidates cached state when asset name differs across platforms or is missing (#539)', () => {
    const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-install-asset-cache-'));
    try {
      const { repoDir, binDir, scriptPath } = createFakeRepoWithMockGh(tmpBase);
      const runsDir = path.join(repoDir, 'dogfood-runs');
      fs.mkdirSync(runsDir, { recursive: true });
      const wrongExe = path.join(tmpBase, 'wrong-platform-bin');
      fs.writeFileSync(wrongExe, 'wrong-platform', 'utf8');
      fs.writeFileSync(
        path.join(runsDir, 'sandbox.json'),
        JSON.stringify({
          tag: 'v0.5.28',
          exe_path: wrongExe,
          asset: 'BinanceCopyMonitor-v2-otheros-otherarch.bin',
          mode: 'portable',
          downloaded_at: new Date().toISOString(),
        }),
        'utf8',
      );

      const pathSep = process.platform === 'win32' ? ';' : ':';
      const res = spawnSync(
        PWSH_BIN,
        ['-NoProfile', '-File', scriptPath, '-Tag', 'v0.5.28', '-Portable', '-Json'],
        {
          encoding: 'utf8',
          env: { ...process.env, PATH: `${binDir}${pathSep}${process.env.PATH || ''}` },
          timeout: 30000,
        },
      );

      expect(res.status, res.stderr || res.stdout).toBe(0);
      const parsed = JSON.parse((res.stdout || '').trim().split(/\r?\n/).pop());
      expect(parsed.skipped).toBe(false);
      expect(parsed.exe_path).not.toBe(wrongExe);
      const savedState = JSON.parse(fs.readFileSync(path.join(runsDir, 'sandbox.json'), 'utf8'));
      expect(savedState.asset).toBe(resolvePlatformAssetName());
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  });

  it('removes install-portable.lock on completion and aborts hanging gh download within timeout (#625)', () => {
    const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-install-lock-timeout-'));
    try {
      const { repoDir, binDir, scriptPath } = createFakeRepoWithMockGh(tmpBase);
      const pathSep = process.platform === 'win32' ? ';' : ':';
      const okRes = spawnSync(
        PWSH_BIN,
        ['-NoProfile', '-File', scriptPath, '-Tag', 'v0.5.28', '-Portable', '-Json'],
        {
          encoding: 'utf8',
          env: { ...process.env, PATH: `${binDir}${pathSep}${process.env.PATH || ''}` },
          timeout: 30000,
        },
      );
      expect(okRes.status, okRes.stderr || okRes.stdout).toBe(0);
      const lockPath = path.join(repoDir, 'dogfood-runs', 'tmp', 'install-portable.lock');
      expect(fs.existsSync(lockPath)).toBe(false);

      // Now test hanging gh release download gets killed within configured timeout
      const hangBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-install-hang-'));
      try {
        const hangSetup = createFakeRepoWithMockGh(hangBase, { delayMs: 15000 });
        const started = Date.now();
        const hangRes = spawnSync(
          PWSH_BIN,
          ['-NoProfile', '-File', hangSetup.scriptPath, '-Tag', 'v0.5.28', '-Portable'],
          {
            encoding: 'utf8',
            env: {
              ...process.env,
              PATH: `${hangSetup.binDir}${pathSep}${process.env.PATH || ''}`,
              BCM_GH_DOWNLOAD_TIMEOUT_SECONDS: '2',
            },
            timeout: 12000,
          },
        );
        const elapsedMs = Date.now() - started;
        expect(hangRes.status).not.toBe(0);
        expect(elapsedMs).toBeLessThan(10000);
        expect(`${hangRes.stdout || ''}\n${hangRes.stderr || ''}`).toMatch(/timed out|超时/i);
        expect(
          fs.existsSync(path.join(hangSetup.repoDir, 'dogfood-runs', 'tmp', 'install-portable.lock')),
        ).toBe(false);
      } finally {
        fs.rmSync(hangBase, { recursive: true, force: true });
      }
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 45000);

  it('verifies install-latest.ps1 checks gh release view exit code and uses atomic macOS extraction staging (#621)', () => {
    const scriptText = fs.readFileSync(INSTALL_SCRIPT, 'utf8');
    expect(scriptText).toContain('gh release view failed');
    expect(scriptText).toContain('backup.app');
    expect(scriptText).toContain('Join-Path $dlDir "extract"');
  });
});
