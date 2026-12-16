import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const SCRIPTS_DIR = path.dirname(fileURLToPath(import.meta.url));
const RELEASE_PS1 = path.join(SCRIPTS_DIR, 'release.ps1');

function resolvePwsh() {
  const candidates =
    process.platform === 'win32'
      ? ['C:\\Program Files\\PowerShell\\7\\pwsh.exe', 'pwsh', 'powershell']
      : [process.env.PWSH_BIN, '/opt/homebrew/bin/pwsh', '/usr/local/bin/pwsh', 'pwsh'].filter(Boolean);
  for (const cand of candidates) {
    const probe = spawnSync(cand, ['-NoProfile', '-Command', '$PSVersionTable.PSVersion.Major'], {
      encoding: 'utf8',
      timeout: 5000,
    });
    if (probe.status === 0) return cand;
  }
  return null;
}

const PWSH_BIN = resolvePwsh();

function makeTmpBase(prefix) {
  return fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
}

function runGit(cwd, args) {
  return execFileSync('git', ['-C', cwd, ...args], {
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  }).trim();
}

function copyReleaseScriptsInto(repoDir) {
  const scriptsDir = path.join(repoDir, 'scripts');
  fs.mkdirSync(scriptsDir, { recursive: true });
  fs.copyFileSync(RELEASE_PS1, path.join(scriptsDir, 'release.ps1'));
}

function writeVersionManifests(repoDir, version) {
  fs.writeFileSync(path.join(repoDir, 'package.json'), JSON.stringify({ name: 'bcm', version }, null, 2) + '\n', 'utf8');
  fs.writeFileSync(
    path.join(repoDir, 'package-lock.json'),
    JSON.stringify({ name: 'bcm', version, lockfileVersion: 3, packages: { '': { name: 'bcm', version } } }, null, 2) + '\n',
    'utf8',
  );
  const srcTauri = path.join(repoDir, 'src-tauri');
  const appDir = path.join(srcTauri, 'crates', 'bcm-app');
  fs.mkdirSync(appDir, { recursive: true });
  fs.writeFileSync(
    path.join(srcTauri, 'Cargo.toml'),
    `[workspace]\nmembers = ["crates/bcm-app"]\n\n[workspace.package]\nversion = "${version}"\n`,
    'utf8',
  );
  const crates = [
    'bcm-core',
    'bcm-anomaly',
    'bcm-storage',
    'bcm-binance',
    'bcm-notify',
    'bcm-strategy',
    'bcm-app',
    'tauri-plugin-bcm-android',
  ];
  fs.writeFileSync(
    path.join(srcTauri, 'Cargo.lock'),
    crates.map((name) => `[[package]]\nname = "${name}"\nversion = "${version}"\n`).join('\n'),
    'utf8',
  );
  fs.writeFileSync(
    path.join(appDir, 'tauri.conf.json'),
    JSON.stringify({ productName: 'BCM Terminal', version }, null, 2) + '\n',
    'utf8',
  );
}

function setupTempOriginAndMain(tmpBase, initialVersion = '0.9.1') {
  const bareOrigin = path.join(tmpBase, 'origin.git');
  fs.mkdirSync(bareOrigin, { recursive: true });
  runGit(bareOrigin, ['init', '--bare', '-b', 'main']);

  const mainRepo = path.join(tmpBase, 'main-repo');
  fs.mkdirSync(mainRepo, { recursive: true });
  runGit(mainRepo, ['init', '-b', 'main']);
  runGit(mainRepo, ['config', 'user.email', 'test@example.com']);
  runGit(mainRepo, ['config', 'user.name', 'Test User']);
  copyReleaseScriptsInto(mainRepo);
  writeVersionManifests(mainRepo, initialVersion);
  fs.writeFileSync(path.join(mainRepo, 'README.md'), 'init\n', 'utf8');
  runGit(mainRepo, ['add', '.']);
  runGit(mainRepo, ['commit', '-m', 'init']);
  runGit(mainRepo, ['remote', 'add', 'origin', bareOrigin]);
  runGit(mainRepo, ['push', '-u', 'origin', 'main']);

  const stubBin = path.join(tmpBase, 'stub-bin');
  fs.mkdirSync(stubBin, { recursive: true });
  if (process.platform === 'win32') {
    fs.writeFileSync(
      path.join(stubBin, 'gh.cmd'),
      '@echo off\r\necho [{"status":"completed","conclusion":"success","url":"https://example.invalid/run/1"}]\r\nexit /b 0\r\n',
      'utf8',
    );
  } else {
    const ghSh = path.join(stubBin, 'gh');
    fs.writeFileSync(
      ghSh,
      '#!/bin/sh\necho \'[{"status":"completed","conclusion":"success","url":"https://example.invalid/run/1"}]\'\nexit 0\n',
      'utf8',
    );
    fs.chmodSync(ghSh, 0o755);
  }

  return { bareOrigin, mainRepo, stubBin };
}

function normalizePsOutput(res) {
  return `${res.stdout || ''}\n${res.stderr || ''}`
    .replace(/\u001b\[[0-9;]*m/g, '')
    .replace(/\r?\n\s*\|\s*/g, ' ')
    .replace(/\s+/g, ' ');
}

function runReleaseScript(workDir, tag, stubBin, shellExe = PWSH_BIN) {
  const env = { ...process.env };
  const pathKey = Object.keys(env).find((k) => k.toLowerCase() === 'path') || 'PATH';
  env[pathKey] = `${stubBin}${path.delimiter}${env[pathKey] || ''}`;
  return spawnSync(
    shellExe,
    ['-NoProfile', '-File', path.join(workDir, 'scripts', 'release.ps1'), '-Tag', tag],
    {
      cwd: workDir,
      env,
      encoding: 'utf8',
      timeout: 30000,
    },
  );
}

describe.skipIf(!PWSH_BIN)('scripts/release.ps1 branch, detached HEAD, worktree, and version checks (#401, #442)', () => {
  it('allows cutting a release tag from a clean detached HEAD worktree on origin/main and ancestor commits', () => {
    const tmpBase = makeTmpBase('bcm-release-detached-');
    try {
      const { bareOrigin, mainRepo, stubBin } = setupTempOriginAndMain(tmpBase, '0.9.0');

      writeVersionManifests(mainRepo, '0.9.1');
      fs.writeFileSync(path.join(mainRepo, 'README.md'), 'init\nsecond\n', 'utf8');
      runGit(mainRepo, ['add', '.']);
      runGit(mainRepo, ['commit', '-m', 'second']);
      runGit(mainRepo, ['push', 'origin', 'main']);

      const firstSha = runGit(mainRepo, ['rev-list', '--max-parents=0', 'HEAD']);
      const detachedWt = path.join(tmpBase, 'wt-detached-head');
      runGit(mainRepo, ['worktree', 'add', '--detach', detachedWt, 'origin/main']);

      const resAtHead = runReleaseScript(detachedWt, 'v0.9.1', stubBin);
      const outHead = `${resAtHead.stdout || ''}\n${resAtHead.stderr || ''}`;
      expect(resAtHead.status, outHead).toBe(0);
      expect(runGit(bareOrigin, ['tag', '-l', 'v0.9.1'])).toBe('v0.9.1');

      // Re-tagging the same HEAD must be refused
      const alreadyTaggedRes = runReleaseScript(detachedWt, 'v0.9.2', stubBin);
      const alreadyTaggedOut = normalizePsOutput(alreadyTaggedRes);
      expect(alreadyTaggedRes.status).not.toBe(0);
      expect(alreadyTaggedOut).toContain('is already tagged with');

      // Tagging an older ancestor while v0.9.1 already exists on a descendant must be refused
      const detachedAncestorWt = path.join(tmpBase, 'wt-detached-ancestor');
      runGit(mainRepo, ['worktree', 'add', '--detach', detachedAncestorWt, firstSha]);

      const blockedByNewerTag = runReleaseScript(detachedAncestorWt, 'v0.9.0', stubBin);
      const blockedOut = normalizePsOutput(blockedByNewerTag);
      expect(blockedByNewerTag.status).not.toBe(0);
      expect(blockedOut).toContain('newer release tag(s) already exist');

      // Remove v0.9.1 so ancestor commit becomes eligible for v0.9.0
      runGit(bareOrigin, ['tag', '-d', 'v0.9.1']);
      runGit(mainRepo, ['tag', '-d', 'v0.9.1']);

      const resAtAncestor = runReleaseScript(detachedAncestorWt, 'v0.9.0', stubBin);
      const outAncestor = normalizePsOutput(resAtAncestor);
      expect(resAtAncestor.status, outAncestor).toBe(0);
      expect(runGit(bareOrigin, ['tag', '-l', 'v0.9.0'])).toBe('v0.9.0');

      // Trying to reuse an existing tag name v0.9.0 on the newer untagged origin/main HEAD must be refused
      const duplicateTagRes = runReleaseScript(detachedWt, 'v0.9.0', stubBin);
      const duplicateTagOut = normalizePsOutput(duplicateTagRes);
      expect(duplicateTagRes.status).not.toBe(0);
      expect(duplicateTagOut).toContain("tag 'v0.9.0' already exists");
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 60000);

  it('refuses cutting a release tag when any manifest or lockfile version mismatches -Tag (#442)', () => {
    const tmpBase = makeTmpBase('bcm-release-ver-');
    try {
      const { bareOrigin, mainRepo, stubBin } = setupTempOriginAndMain(tmpBase, '0.9.1');
      // 1) All manifests are 0.9.1, trying to cut v0.9.2 must be rejected
      const mismatchRes = runReleaseScript(mainRepo, 'v0.9.2', stubBin);
      expect(mismatchRes.status).not.toBe(0);
      expect(normalizePsOutput(mismatchRes)).toContain('version mismatch');

      // 2) Drift only in package-lock.json packages[""].version must also be rejected
      const lockPath = path.join(mainRepo, 'package-lock.json');
      const lockJson = JSON.parse(fs.readFileSync(lockPath, 'utf8'));
      lockJson.packages[''].version = '0.9.0';
      fs.writeFileSync(lockPath, JSON.stringify(lockJson, null, 2) + '\n', 'utf8');
      runGit(mainRepo, ['add', 'package-lock.json']);
      runGit(mainRepo, ['commit', '-m', 'drift package-lock']);
      runGit(mainRepo, ['push', 'origin', 'main']);

      const lockDriftRes = runReleaseScript(mainRepo, 'v0.9.1', stubBin);
      expect(lockDriftRes.status).not.toBe(0);
      expect(normalizePsOutput(lockDriftRes)).toContain('package-lock.json');

      // 3) Restore package-lock.json and remove one crate from Cargo.lock -> must also be rejected
      writeVersionManifests(mainRepo, '0.9.1');
      const cargoLockPath = path.join(mainRepo, 'src-tauri', 'Cargo.lock');
      const cargoLockText = fs.readFileSync(cargoLockPath, 'utf8');
      fs.writeFileSync(
        cargoLockPath,
        cargoLockText.replace(/\[\[package\]\]\nname = "bcm-binance"\nversion = "0\.9\.1"\n\n/, ''),
        'utf8',
      );
      runGit(mainRepo, ['add', '.']);
      runGit(mainRepo, ['commit', '-m', 'drop bcm-binance from Cargo.lock']);
      runGit(mainRepo, ['push', 'origin', 'main']);

      const missingCrateRes = runReleaseScript(mainRepo, 'v0.9.1', stubBin);
      expect(missingCrateRes.status).not.toBe(0);
      expect(normalizePsOutput(missingCrateRes)).toContain('bcm-binance');

      // 4) Restore all crates and drop tauri-plugin-bcm-android from Cargo.lock -> must also be rejected (#587)
      writeVersionManifests(mainRepo, '0.9.1');
      const fullCargoLockText = fs.readFileSync(cargoLockPath, 'utf8');
      fs.writeFileSync(
        cargoLockPath,
        fullCargoLockText.replace(/\[\[package\]\]\nname = "tauri-plugin-bcm-android"\nversion = "0\.9\.1"\n?/, ''),
        'utf8',
      );
      runGit(mainRepo, ['add', '.']);
      runGit(mainRepo, ['commit', '-m', 'drop tauri-plugin-bcm-android from Cargo.lock']);
      runGit(mainRepo, ['push', 'origin', 'main']);

      const missingAndroidPluginRes = runReleaseScript(mainRepo, 'v0.9.1', stubBin);
      expect(missingAndroidPluginRes.status).not.toBe(0);
      expect(normalizePsOutput(missingAndroidPluginRes)).toContain('tauri-plugin-bcm-android');
      expect(runGit(bareOrigin, ['tag', '-l'])).toBe('');
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 60000);

  it('refuses dirty working tree, non-main named branches, and non-ancestor detached HEAD commits', () => {
    const tmpBase = makeTmpBase('bcm-release-guards-');
    try {
      const { bareOrigin, mainRepo, stubBin } = setupTempOriginAndMain(tmpBase);

      // 1) Non-main feature branch (even if pointing to origin/main) must be rejected
      const featureWt = path.join(tmpBase, 'wt-feature');
      runGit(mainRepo, ['worktree', 'add', '-b', 'fix/issue-999', featureWt, 'origin/main']);
      const featureRes = runReleaseScript(featureWt, 'v0.9.2', stubBin);
      const featureOut = normalizePsOutput(featureRes);
      expect(featureRes.status).not.toBe(0);
      expect(featureOut).toContain("current branch is 'fix/issue-999'");

      // 2) Dirty detached HEAD worktree must be rejected
      const dirtyWt = path.join(tmpBase, 'wt-dirty');
      runGit(mainRepo, ['worktree', 'add', '--detach', dirtyWt, 'origin/main']);
      fs.writeFileSync(path.join(dirtyWt, 'untracked.txt'), 'dirty\n', 'utf8');
      const dirtyRes = runReleaseScript(dirtyWt, 'v0.9.3', stubBin);
      const dirtyOut = normalizePsOutput(dirtyRes);
      expect(dirtyRes.status).not.toBe(0);
      expect(dirtyOut).toContain('working tree is not clean');

      // 3) Detached HEAD at a commit NOT in origin/main ancestry must be rejected
      const unmergedWt = path.join(tmpBase, 'wt-unmerged');
      runGit(mainRepo, ['worktree', 'add', '--detach', unmergedWt, 'origin/main']);
      fs.writeFileSync(path.join(unmergedWt, 'extra.txt'), 'unmerged\n', 'utf8');
      runGit(unmergedWt, ['add', 'extra.txt']);
      runGit(unmergedWt, ['commit', '-m', 'unmerged commit']);
      const unmergedRes = runReleaseScript(unmergedWt, 'v0.9.4', stubBin);
      const unmergedOut = normalizePsOutput(unmergedRes);
      expect(unmergedRes.status).not.toBe(0);
      expect(unmergedOut).toContain('is not an ancestor of origin/main');

      expect(runGit(bareOrigin, ['tag', '-l'])).toBe('');
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 60000);
});

describe('scripts/release.ps1 smoke gate strictness (#470, #559)', () => {
  it('never weakens sandbox launch-smoke with -CdpBestEffort', () => {
    const releasePs1 = fs.readFileSync(RELEASE_PS1, 'utf8');
    expect(releasePs1).not.toContain('-CdpBestEffort');
  });

  it.skipIf(!PWSH_BIN)('probes $env:CARGO_TARGET_DIR before default src-tauri/target during pre-flight smoke check (#559)', () => {
    const tmpBase = makeTmpBase('bcm-release-target-dir-');
    try {
      const { mainRepo, stubBin } = setupTempOriginAndMain(tmpBase, '0.9.1');
      fs.writeFileSync(
        path.join(mainRepo, 'scripts', 'smoke-launch.ps1'),
        'param([string]$Exe,[int]$Seconds=15,[switch]$CheckSecondInstance)\nWrite-Output "STUB_SMOKE_EXE=$Exe"\nexit 1\n',
        'utf8',
      );
      runGit(mainRepo, ['add', 'scripts/smoke-launch.ps1']);
      runGit(mainRepo, ['commit', '-m', 'add smoke stub']);
      runGit(mainRepo, ['push', 'origin', 'main']);

      const customTarget = path.join(tmpBase, 'shared-cargo-target');
      const binPath =
        process.platform === 'win32'
          ? path.join(customTarget, 'release', 'binance-copy-monitor.exe')
          : path.join(customTarget, 'release', 'binance-copy-monitor');
      fs.mkdirSync(path.dirname(binPath), { recursive: true });
      fs.writeFileSync(binPath, 'fresh-binary', 'utf8');
      const futureTime = new Date(Date.now() + 60000);
      fs.utimesSync(binPath, futureTime, futureTime);

      const env = { ...process.env, CARGO_TARGET_DIR: customTarget };
      const pathKey = Object.keys(env).find((k) => k.toLowerCase() === 'path') || 'PATH';
      env[pathKey] = `${stubBin}${path.delimiter}${env[pathKey] || ''}`;

      const res = spawnSync(
        PWSH_BIN,
        ['-NoProfile', '-File', path.join(mainRepo, 'scripts', 'release.ps1'), '-Tag', 'v0.9.1'],
        { cwd: mainRepo, env, encoding: 'utf8', timeout: 30000 },
      );
      const out = normalizePsOutput(res);
      expect(res.status).not.toBe(0);
      expect(out).toContain(`STUB_SMOKE_EXE=${binPath}`);
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 45000);

  it('includes aarch64-pc-windows-msvc/release in Windows smoke-launch candidate probing (#613)', () => {
    const releasePs1 = fs.readFileSync(RELEASE_PS1, 'utf8');
    expect(releasePs1).toContain('"x86_64-pc-windows-msvc", "release", "binance-copy-monitor.exe"');
    expect(releasePs1).toContain('"aarch64-pc-windows-msvc", "release", "binance-copy-monitor.exe"');
  });

  it.skipIf(!PWSH_BIN)('isolates local non-CI smoke-launch user data dir and captures Write-Error exit codes without throwing (#619, #621)', () => {
    const tmpBase = makeTmpBase('bcm-release-smoke-iso-');
    try {
      const { mainRepo, stubBin } = setupTempOriginAndMain(tmpBase, '0.9.1');
      const markerOut = path.join(tmpBase, 'smoke-env.txt');
      fs.writeFileSync(
        path.join(mainRepo, 'scripts', 'smoke-launch.ps1'),
        `param([string]$Exe,[int]$Seconds=15,[switch]$CheckSecondInstance)
Set-Content -LiteralPath ${JSON.stringify(markerOut)} -Value ($env:BCM_SMOKE_DATA_DIR + '|' + $env:HOME) -Encoding UTF8
Write-Error "simulated smoke fail"
exit 1
`,
        'utf8',
      );
      runGit(mainRepo, ['add', 'scripts/smoke-launch.ps1']);
      runGit(mainRepo, ['commit', '-m', 'add smoke env probe']);
      runGit(mainRepo, ['push', 'origin', 'main']);

      const customTarget = path.join(tmpBase, 'shared-cargo-target');
      const binPath =
        process.platform === 'win32'
          ? path.join(customTarget, 'release', 'binance-copy-monitor.exe')
          : path.join(customTarget, 'release', 'binance-copy-monitor');
      fs.mkdirSync(path.dirname(binPath), { recursive: true });
      fs.writeFileSync(binPath, 'fresh-binary', 'utf8');
      const futureTime = new Date(Date.now() + 60000);
      fs.utimesSync(binPath, futureTime, futureTime);

      const env = { ...process.env, CARGO_TARGET_DIR: customTarget };
      delete env.GITHUB_ACTIONS;
      const pathKey = Object.keys(env).find((k) => k.toLowerCase() === 'path') || 'PATH';
      env[pathKey] = `${stubBin}${path.delimiter}${env[pathKey] || ''}`;

      const res = spawnSync(
        PWSH_BIN,
        ['-NoProfile', '-File', path.join(mainRepo, 'scripts', 'release.ps1'), '-Tag', 'v0.9.1'],
        { cwd: mainRepo, env, encoding: 'utf8', timeout: 30000 },
      );
      const out = normalizePsOutput(res);
      expect(res.status).not.toBe(0);
      expect(out).toContain('smoke-launch failed (exit=1)');
      const recorded = fs.readFileSync(markerOut, 'utf8').trim();
      const [smokeDir, smokeHome] = recorded.split('|');
      expect(smokeDir).toContain('bcm-release-smoke-data-');
      expect(smokeHome).toBe(smokeDir);
      expect(fs.existsSync(smokeDir)).toBe(false);
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 45000);
});
