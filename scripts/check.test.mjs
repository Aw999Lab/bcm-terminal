import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const SCRIPTS_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPTS_DIR, '..');
const CHECK_PS1 = path.join(SCRIPTS_DIR, 'check.ps1');
const CHECK_ENV_PS1 = path.join(SCRIPTS_DIR, 'lib', 'check-env.ps1');
const GITIGNORE_PATH = path.join(REPO_ROOT, '.gitignore');
const isWindows = process.platform === 'win32';

function findPwshOrNull() {
  const candidates = isWindows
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

const PWSH_BIN = findPwshOrNull();

function resolvePwsh() {
  return PWSH_BIN || (isWindows ? 'powershell' : 'pwsh');
}

function escapePsSingleQuote(value) {
  return String(value).replace(/'/g, "''");
}

function runGit(cwd, args) {
  return execFileSync('git', ['-C', cwd, ...args], {
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  }).trim();
}

function initGitRepoWithCommit(repoDir, files = {}) {
  fs.mkdirSync(repoDir, { recursive: true });
  runGit(repoDir, ['init', '-b', 'main']);
  runGit(repoDir, ['config', 'user.email', 'test@example.com']);
  runGit(repoDir, ['config', 'user.name', 'Test User']);
  for (const [relPath, content] of Object.entries(files)) {
    const absPath = path.join(repoDir, relPath);
    fs.mkdirSync(path.dirname(absPath), { recursive: true });
    fs.writeFileSync(absPath, content, 'utf8');
  }
  runGit(repoDir, ['add', '.']);
  runGit(repoDir, ['commit', '-m', 'init']);
}

function createCheckStubFiles() {
  const pkgJson = JSON.stringify(
    {
      name: 'bcm-check-test',
      private: true,
      scripts: {
        typecheck: "node -e \"console.log('CHILD_TARGET=' + (process.env.CARGO_TARGET_DIR || '<EMPTY>') + ' CHILD_JOBS=' + (process.env.CARGO_BUILD_JOBS || '<EMPTY>'))\"",
        test: 'node -e "process.exit(0)"',
        build: 'node -e "process.exit(0)"',
      },
    },
    null,
    2,
  );
  return {
    'package.json': pkgJson,
    'scripts/check.ps1': fs.readFileSync(CHECK_PS1, 'utf8'),
    'scripts/check-invariants.mjs': fs.readFileSync(path.join(SCRIPTS_DIR, 'check-invariants.mjs'), 'utf8'),
    'scripts/lib/check-env.ps1': fs.readFileSync(CHECK_ENV_PS1, 'utf8'),
    'scripts/dogfood/lib/redact.test.mjs': 'process.exit(0);\n',
    'src-tauri/.gitkeep': '',
  };
}

function makeTmpBase(prefix) {
  return fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
}

describe.skipIf(!isWindows)('scripts/check.ps1 shared CARGO_TARGET_DIR resolution', () => {
  it('returns empty for main repo and resolves shared src-tauri/target for worktrees including spaces/Unicode paths regardless of PWD', () => {
    const tmpBase = makeTmpBase('bcm-check-env-');
    try {
      const mainRepo = path.join(tmpBase, '测试 目录', 'main repo');
      initGitRepoWithCommit(mainRepo, {
        'README.md': 'main\n',
        'src-tauri/.gitkeep': '',
      });

      const nestedWt = path.join(mainRepo, '.worktrees', 'issue-256');
      runGit(mainRepo, ['worktree', 'add', '-b', 'fix/issue-256', nestedWt]);

      const siblingWt = path.join(tmpBase, 'sibling wt');
      runGit(mainRepo, ['worktree', 'add', '-b', 'fix/sibling', siblingWt]);

      const nonGitDir = path.join(tmpBase, 'not-a-repo');
      fs.mkdirSync(nonGitDir, { recursive: true });

      const expectedShared = path.join(mainRepo, 'src-tauri', 'target');
      const psCmd = `
        $ErrorActionPreference = 'Stop';
        . '${escapePsSingleQuote(CHECK_ENV_PS1)}';
        Set-Location '${escapePsSingleQuote(nonGitDir)}';
        $rMain = Resolve-SharedCargoTargetDir -RepoRoot '${escapePsSingleQuote(mainRepo)}' -CurrentTargetDir '';
        $rNested = Resolve-SharedCargoTargetDir -RepoRoot '${escapePsSingleQuote(nestedWt)}\\' -CurrentTargetDir '';
        $rSibling = Resolve-SharedCargoTargetDir -RepoRoot '${escapePsSingleQuote(siblingWt)}' -CurrentTargetDir '';
        $global:LASTEXITCODE = 7;
        $rPreset = Resolve-SharedCargoTargetDir -RepoRoot '${escapePsSingleQuote(nestedWt)}' -CurrentTargetDir 'D:\\custom-target';
        $codeAfterPreset = $LASTEXITCODE;
        $rNonGit = Resolve-SharedCargoTargetDir -RepoRoot '${escapePsSingleQuote(nonGitDir)}' -CurrentTargetDir '';
        $codeAfterNonGit = $LASTEXITCODE;
        [pscustomobject]@{
          main = $rMain
          nested = $rNested
          sibling = $rSibling
          preset = $rPreset
          codeAfterPreset = $codeAfterPreset
          nonGit = $rNonGit
          codeAfterNonGit = $codeAfterNonGit
        } | ConvertTo-Json -Compress
      `;

      const res = spawnSync(resolvePwsh(), ['-NoProfile', '-Command', psCmd], {
        encoding: 'utf8',
        timeout: 25000,
      });

      expect(res.status, res.stderr || res.stdout).toBe(0);
      const parsed = JSON.parse((res.stdout || '').trim());
      expect(parsed.main).toBeNull();
      expect(parsed.nested).toBe(expectedShared);
      expect(parsed.sibling).toBe(expectedShared);
      expect(parsed.preset).toBeNull();
      expect(parsed.codeAfterPreset).toBe(0);
      expect(parsed.nonGit).toBeNull();
      expect(parsed.codeAfterNonGit).toBe(0);
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 60000);

  it('handles non-git dirs under Windows PowerShell 5.1 ErrorActionPreference=Stop and missing git in PATH', () => {
    const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-check-ps51-'));
    try {
      const nonGitDir = path.join(tmpBase, 'plain-dir');
      fs.mkdirSync(nonGitDir, { recursive: true });

      const noGitEnv = { ...process.env, PATH: '' };
      const noGitCmd = `
        $ErrorActionPreference = 'Stop';
        . '${escapePsSingleQuote(CHECK_ENV_PS1)}';
        $r = Resolve-SharedCargoTargetDir -RepoRoot '${escapePsSingleQuote(nonGitDir)}' -CurrentTargetDir '';
        [pscustomobject]@{ res = $r; code = $LASTEXITCODE } | ConvertTo-Json -Compress
      `;
      const noGitRes = spawnSync(resolvePwsh(), ['-NoProfile', '-Command', noGitCmd], {
        encoding: 'utf8',
        env: noGitEnv,
        timeout: 20000,
      });
      expect(noGitRes.status, noGitRes.stderr || noGitRes.stdout).toBe(0);
      expect(JSON.parse((noGitRes.stdout || '').trim())).toEqual({ res: null, code: 0 });

      const winPs = spawnSync('powershell.exe', ['-NoProfile', '-Command', noGitCmd], {
        encoding: 'utf8',
        timeout: 20000,
      });
      if (!winPs.error) {
        expect(winPs.status, winPs.stderr || winPs.stdout).toBe(0);
        expect(JSON.parse((winPs.stdout || '').trim())).toEqual({ res: null, code: 0 });
      }
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 60000);

  it('ignores bare-repo worktrees (including bare dirs named .git) instead of pointing CARGO_TARGET_DIR outside the repo', () => {
    const tmpBase = makeTmpBase('bcm-check-bare-');
    try {
      const seedRepo = path.join(tmpBase, 'seed');
      initGitRepoWithCommit(seedRepo, createCheckStubFiles());

      const bareRepo = path.join(tmpBase, 'bare-container', '.git');
      fs.mkdirSync(path.dirname(bareRepo), { recursive: true });
      execFileSync('git', ['clone', '--bare', seedRepo, bareRepo], { stdio: 'pipe' });

      const bareWt = path.join(tmpBase, 'bare-wt');
      runGit(bareRepo, ['worktree', 'add', '-b', 'wt-bare', bareWt]);

      const cleanEnv = { ...process.env };
      delete cleanEnv.CARGO_TARGET_DIR;
      delete cleanEnv.CARGO_BUILD_JOBS;
      delete cleanEnv.BCM_VITEST_MAX_WORKERS;
      delete cleanEnv.BCM_BG_THROTTLE;

      const res = spawnSync(
        resolvePwsh(),
        ['-NoProfile', '-File', path.join(bareWt, 'scripts', 'check.ps1'), '-SkipRust'],
        { encoding: 'utf8', env: cleanEnv, timeout: 45000 },
      );

      const combined = `${res.stdout || ''}\n${res.stderr || ''}`;
      expect(res.status, combined).toBe(0);
      expect(combined).toContain('CHILD_TARGET=<EMPTY>');
      expect(combined).not.toContain('Auto-reusing shared CARGO_TARGET_DIR');
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 60000);

  it('end-to-end: scripts/check.ps1 sets shared CARGO_TARGET_DIR in worktree, restores caller env, skips in main, and respects caller override', () => {
    const tmpBase = makeTmpBase('bcm-check-e2e-');
    try {
      const mainRepo = path.join(tmpBase, 'repo-main');
      initGitRepoWithCommit(mainRepo, createCheckStubFiles());

      const worktreeRepo = path.join(mainRepo, '.worktrees', 'issue-256');
      runGit(mainRepo, ['worktree', 'add', '-b', 'fix/issue-256', worktreeRepo]);

      const expectedShared = path.join(mainRepo, 'src-tauri', 'target');
      const cleanEnv = { ...process.env };
      delete cleanEnv.CARGO_TARGET_DIR;
      delete cleanEnv.CARGO_BUILD_JOBS;
      delete cleanEnv.BCM_VITEST_MAX_WORKERS;
      delete cleanEnv.BCM_BG_THROTTLE;

      const mainRes = spawnSync(
        resolvePwsh(),
        ['-NoProfile', '-File', path.join(mainRepo, 'scripts', 'check.ps1'), '-SkipRust'],
        { encoding: 'utf8', env: cleanEnv, timeout: 45000 },
      );
      const mainOut = `${mainRes.stdout || ''}\n${mainRes.stderr || ''}`;
      expect(mainRes.status, mainOut).toBe(0);
      expect(mainOut).toContain('CHILD_TARGET=<EMPTY>');
      expect(mainOut).not.toContain('Auto-reusing shared CARGO_TARGET_DIR');

      const wtCheckScript = path.join(worktreeRepo, 'scripts', 'check.ps1');
      const wtInvokeAndRestoreCmd = `
        Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue;
        & '${escapePsSingleQuote(wtCheckScript)}' -SkipRust;
        $exit = $LASTEXITCODE;
        $afterExists = Test-Path Env:CARGO_TARGET_DIR;
        Write-Output "AFTER_EXISTS=$afterExists";
        exit $exit
      `;
      const wtRes = spawnSync(resolvePwsh(), ['-NoProfile', '-Command', wtInvokeAndRestoreCmd], {
        encoding: 'utf8',
        env: cleanEnv,
        timeout: 45000,
      });
      const wtOut = `${wtRes.stdout || ''}\n${wtRes.stderr || ''}`;
      expect(wtRes.status, wtOut).toBe(0);
      expect(wtOut).toContain(`Auto-reusing shared CARGO_TARGET_DIR: ${expectedShared}`);
      expect(wtOut).toContain(`CHILD_TARGET=${expectedShared}`);
      expect(wtOut).toContain('CHILD_JOBS=2');
      expect(wtOut).toContain('AFTER_EXISTS=False');

      const customTarget = path.join(tmpBase, 'custom-target');
      const presetRes = spawnSync(
        resolvePwsh(),
        ['-NoProfile', '-File', wtCheckScript, '-SkipRust'],
        {
          encoding: 'utf8',
          env: { ...cleanEnv, CARGO_TARGET_DIR: customTarget },
          timeout: 45000,
        },
      );
      const presetOut = `${presetRes.stdout || ''}\n${presetRes.stderr || ''}`;
      expect(presetRes.status, presetOut).toBe(0);
      expect(presetOut).toContain(`CHILD_TARGET=${customTarget}`);
      expect(presetOut).not.toContain('Auto-reusing shared CARGO_TARGET_DIR');
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 90000);

  it('deduplicates tsc --noEmit by preferring build:vite in check.ps1 and propagates step failures (#308)', () => {
    const tmpBase = makeTmpBase('bcm-check-dedup-');
    try {
      const markerDir = path.join(tmpBase, 'markers');
      fs.mkdirSync(markerDir, { recursive: true });
      const pkg = {
        name: 'bcm-check-dedup',
        private: true,
        scripts: {
          typecheck: `node -e "require('fs').appendFileSync('${markerDir.replace(/\\/g, '\\\\')}/runs.txt', 'typecheck\\n')"`,
          test: `node -e "require('fs').appendFileSync('${markerDir.replace(/\\/g, '\\\\')}/runs.txt', 'test\\n')"`,
          build: `node -e "require('fs').appendFileSync('${markerDir.replace(/\\/g, '\\\\')}/runs.txt', 'build-with-tsc\\n')"`,
          'build:vite': `node -e "require('fs').appendFileSync('${markerDir.replace(/\\/g, '\\\\')}/runs.txt', 'build:vite\\n')"`,
        },
      };
      const mainRepo = path.join(tmpBase, 'repo');
      initGitRepoWithCommit(mainRepo, {
        ...createCheckStubFiles(),
        'package.json': JSON.stringify(pkg, null, 2),
      });

      const res = spawnSync(
        resolvePwsh(),
        ['-NoProfile', '-File', path.join(mainRepo, 'scripts', 'check.ps1'), '-SkipRust'],
        { encoding: 'utf8', timeout: 45000 },
      );
      const out = `${res.stdout || ''}\n${res.stderr || ''}`;
      expect(res.status, out).toBe(0);
      const ran = fs.readFileSync(path.join(markerDir, 'runs.txt'), 'utf8').trim().split(/\r?\n/).sort();
      expect(ran).toEqual(['build:vite', 'test', 'typecheck']);

      // Failure in typecheck must still fail check.ps1 even when test & build:vite succeed
      const origTypecheck = pkg.scripts.typecheck;
      pkg.scripts.typecheck = 'node -e "process.exit(3)"';
      fs.writeFileSync(path.join(mainRepo, 'package.json'), JSON.stringify(pkg, null, 2), 'utf8');
      const failRes = spawnSync(
        resolvePwsh(),
        ['-NoProfile', '-File', path.join(mainRepo, 'scripts', 'check.ps1'), '-SkipRust'],
        { encoding: 'utf8', timeout: 45000 },
      );
      expect(failRes.status).toBe(3);

      // Failure in build:vite while typecheck succeeds must fail under both pwsh and Windows PowerShell 5.1
      pkg.scripts.typecheck = origTypecheck;
      pkg.scripts['build:vite'] = 'node -e "process.exit(4)"';
      fs.writeFileSync(path.join(mainRepo, 'package.json'), JSON.stringify(pkg, null, 2), 'utf8');
      const buildFailRes = spawnSync(
        resolvePwsh(),
        ['-NoProfile', '-File', path.join(mainRepo, 'scripts', 'check.ps1'), '-SkipRust'],
        { encoding: 'utf8', timeout: 45000 },
      );
      expect(buildFailRes.status).toBe(4);

      const winPsBuildFail = spawnSync(
        'powershell.exe',
        ['-NoProfile', '-File', path.join(mainRepo, 'scripts', 'check.ps1'), '-SkipRust'],
        { encoding: 'utf8', timeout: 45000 },
      );
      if (!winPsBuildFail.error) {
        expect(winPsBuildFail.status).toBe(4);
      }
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 60000);

  it('resolves SCCACHE_BASEDIRS for linked worktrees and wires Resolve-RustAffectedCrates into -Fast', () => {
    const tmpBase = makeTmpBase('bcm-check-sccache-');
    try {
      const mainRepo = path.join(tmpBase, 'repo-main');
      initGitRepoWithCommit(mainRepo, {
        'README.md': 'main\n',
        'src-tauri/.gitkeep': '',
      });
      const wtRepo = path.join(mainRepo, '.worktrees', 'issue-999');
      runGit(mainRepo, ['worktree', 'add', '-b', 'fix/issue-999', wtRepo]);

      const psCmd = `
        $ErrorActionPreference = 'Stop';
        . '${escapePsSingleQuote(CHECK_ENV_PS1)}';
        $bMain = Resolve-SccacheBaseDirs -RepoRoot '${escapePsSingleQuote(mainRepo)}' -CurrentBaseDirs '';
        $bWt = Resolve-SccacheBaseDirs -RepoRoot '${escapePsSingleQuote(wtRepo)}' -CurrentBaseDirs '';
        $bPreset = Resolve-SccacheBaseDirs -RepoRoot '${escapePsSingleQuote(wtRepo)}' -CurrentBaseDirs 'D:\\preset';
        [pscustomobject]@{ main = $bMain; wt = $bWt; preset = $bPreset } | ConvertTo-Json -Compress
      `;
      const res = spawnSync(resolvePwsh(), ['-NoProfile', '-Command', psCmd], {
        encoding: 'utf8',
        timeout: 20000,
      });
      expect(res.status, res.stderr || res.stdout).toBe(0);
      const parsed = JSON.parse((res.stdout || '').trim());
      expect(parsed.main).toBeNull();
      expect(parsed.wt).toBe(`${wtRepo}${path.delimiter}${mainRepo}`);
      expect(parsed.preset).toBeNull();

      const checkPs1Text = fs.readFileSync(CHECK_PS1, 'utf8');
      expect(checkPs1Text).toContain('Resolve-RustAffectedCrates');
      expect(checkPs1Text).toContain('Resolve-SccacheBaseDirs');
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 30000);

  it('computes transitive reverse crate dependencies for -Fast so non-leaf crates test downstream dependents (#347)', () => {
    const psCmd = `
      $ErrorActionPreference = 'Stop';
      . '${escapePsSingleQuote(CHECK_ENV_PS1)}';
      $repo = '${escapePsSingleQuote(path.resolve(SCRIPTS_DIR, '..'))}';
      $anom = @(Resolve-RustAffectedCrates -RepoRoot $repo -ChangedCrates @('bcm-anomaly')) -join ',';
      $strat = @(Resolve-RustAffectedCrates -RepoRoot $repo -ChangedCrates @('bcm-strategy')) -join ',';
      $app = @(Resolve-RustAffectedCrates -RepoRoot $repo -ChangedCrates @('bcm-app')) -join ',';
      $android = @(Resolve-RustAffectedCrates -RepoRoot $repo -ChangedCrates @('tauri-plugin-bcm-android')) -join ',';
      "$anom|$strat|$app|$android"
    `;
    const res = spawnSync(resolvePwsh(), ['-NoProfile', '-Command', psCmd], {
      encoding: 'utf8',
      timeout: 15000,
    });
    expect(res.status, res.stderr || res.stdout).toBe(0);
    const [anom, strat, app, android] = (res.stdout || '').trim().split('|');
    expect(anom.split(',')).toEqual([
      'bcm-anomaly',
      'bcm-app',
      'bcm-binance',
      'bcm-notify',
      'bcm-storage',
      'bcm-strategy',
    ]);
    expect(strat.split(',')).toEqual(['bcm-app', 'bcm-strategy']);
    expect(app.split(',')).toEqual(['bcm-app']);
    expect(android.split(',')).toEqual(['bcm-app', 'tauri-plugin-bcm-android']);
  });
});

describe('cross-platform scripts/check.ps1 hygiene (#443)', () => {
  it('uses cross-platform CARGO_HOME/HOME PATH injection without duplicate sccache backup or backslash Join-Path', () => {
    const checkPs1 = fs.readFileSync(CHECK_PS1, 'utf8');
    expect(checkPs1).not.toContain('$env:USERPROFILE\\.cargo\\bin;');
    expect(checkPs1).toContain('PathSeparator');
    expect(checkPs1).not.toMatch(/Join-Path\s+[^\r\n]*\\[^\r\n]*["']/);
    expect(checkPs1.match(/\$hadSccacheBaseDirs\s*=/g) || []).toHaveLength(1);
    expect(checkPs1.match(/if\s*\(\$hadSccacheBaseDirs\)/g) || []).toHaveLength(1);
  });
});

describe('worktree node_modules symlink gitignore hygiene (#498)', () => {
  it('ignores node_modules symlinks and junctions in git status', () => {
    const tmpBase = makeTmpBase('bcm-gitignore-');
    try {
      const targetModules = path.join(tmpBase, 'shared-node-modules');
      fs.mkdirSync(targetModules, { recursive: true });
      fs.writeFileSync(path.join(targetModules, 'marker.txt'), 'ok\n', 'utf8');

      const wtRepo = path.join(tmpBase, 'wt');
      initGitRepoWithCommit(wtRepo, {
        '.gitignore': fs.readFileSync(GITIGNORE_PATH, 'utf8'),
        'README.md': 'wt\n',
      });
      fs.symlinkSync(targetModules, path.join(wtRepo, 'node_modules'), isWindows ? 'junction' : 'dir');

      const status = runGit(wtRepo, ['status', '--porcelain']);
      expect(status).toBe('');
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  });
});

describe.skipIf(!PWSH_BIN)('scripts/check.ps1 sccache normalization, CARGO_INCREMENTAL fallback & host concurrency caps (#498)', () => {
  it('computes memory-aware concurrency caps via Resolve-CheckConcurrencyLimits and detects sccache via Test-SccacheEnabled', () => {
    const tmpBase = makeTmpBase('bcm-check-limits-');
    try {
      const repoWithCargo = path.join(tmpBase, 'repo');
      const cargoHome = path.join(tmpBase, 'cargo-home');
      fs.mkdirSync(path.join(repoWithCargo, 'src-tauri', '.cargo'), { recursive: true });
      fs.mkdirSync(cargoHome, { recursive: true });
      fs.writeFileSync(path.join(cargoHome, 'config.toml'), '[build]\nrustc-wrapper = "sccache"\n', 'utf8');

      const emptyCargoHome = path.join(tmpBase, 'empty-cargo-home');
      fs.mkdirSync(emptyCargoHome, { recursive: true });

      const psCmd = `
        $ErrorActionPreference = 'Stop';
        . '${escapePsSingleQuote(CHECK_ENV_PS1)}';
        $l8 = Resolve-CheckConcurrencyLimits -ProcessorCount 12 -TotalMemoryBytes (8GB);
        $l16 = Resolve-CheckConcurrencyLimits -ProcessorCount 12 -TotalMemoryBytes (16GB);
        $l32 = Resolve-CheckConcurrencyLimits -ProcessorCount 16 -TotalMemoryBytes (32GB);
        $lBg = Resolve-CheckConcurrencyLimits -BgThrottle -ProcessorCount 12 -TotalMemoryBytes (32GB);
        Remove-Item Env:RUSTC_WRAPPER -ErrorAction SilentlyContinue;
        Remove-Item Env:CARGO_BUILD_RUSTC_WRAPPER -ErrorAction SilentlyContinue;
        $sDisabled = Test-SccacheEnabled -RepoRoot '${escapePsSingleQuote(repoWithCargo)}' -CargoHomeDir '${escapePsSingleQuote(emptyCargoHome)}';
        $sHomeCfg = Test-SccacheEnabled -RepoRoot '${escapePsSingleQuote(repoWithCargo)}' -CargoHomeDir '${escapePsSingleQuote(cargoHome)}';
        $env:RUSTC_WRAPPER = '   ';
        $sEnvBlank = Test-SccacheEnabled -RepoRoot '${escapePsSingleQuote(repoWithCargo)}' -CargoHomeDir '${escapePsSingleQuote(cargoHome)}';
        $env:RUSTC_WRAPPER = 'ccache';
        $sEnvOther = Test-SccacheEnabled -RepoRoot '${escapePsSingleQuote(repoWithCargo)}' -CargoHomeDir '${escapePsSingleQuote(cargoHome)}';
        $env:RUSTC_WRAPPER = '/opt/bin/sccache';
        $sEnvSet = Test-SccacheEnabled -RepoRoot '${escapePsSingleQuote(repoWithCargo)}' -CargoHomeDir '${escapePsSingleQuote(emptyCargoHome)}';
        [pscustomobject]@{
          l8 = $l8
          l16 = $l16
          l32 = $l32
          lBg = $lBg
          sDisabled = $sDisabled
          sHomeCfg = $sHomeCfg
          sEnvBlank = $sEnvBlank
          sEnvOther = $sEnvOther
          sEnvSet = $sEnvSet
        } | ConvertTo-Json -Compress -Depth 4
      `;

      const res = spawnSync(resolvePwsh(), ['-NoProfile', '-Command', psCmd], {
        encoding: 'utf8',
        timeout: 20000,
      });
      expect(res.status, res.stderr || res.stdout).toBe(0);
      const parsed = JSON.parse((res.stdout || '').trim());
      expect(parsed.l8).toEqual({ CargoBuildJobs: 2, VitestMaxWorkers: 2 });
      expect(parsed.l16).toEqual({ CargoBuildJobs: 4, VitestMaxWorkers: 4 });
      expect(parsed.l32).toEqual({ CargoBuildJobs: 8, VitestMaxWorkers: 6 });
      expect(parsed.lBg).toEqual({ CargoBuildJobs: 2, VitestMaxWorkers: 2 });
      expect(parsed.sDisabled).toBe(false);
      expect(parsed.sHomeCfg).toBe(true);
      expect(parsed.sEnvBlank).toBe(false);
      expect(parsed.sEnvOther).toBe(false);
      expect(parsed.sEnvSet).toBe(true);

      if (isWindows) {
        const winPs = spawnSync('powershell.exe', ['-NoProfile', '-Command', psCmd], {
          encoding: 'utf8',
          timeout: 20000,
        });
        if (!winPs.error) {
          expect(winPs.status, winPs.stderr || winPs.stdout).toBe(0);
          const winParsed = JSON.parse((winPs.stdout || '').trim());
          expect(winParsed.sEnvBlank).toBe(false);
          expect(winParsed.sEnvOther).toBe(false);
          expect(winParsed.sHomeCfg).toBe(true);
        }
      }
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 45000);

  it('end-to-end: activates Resolve-SccacheBaseDirs in worktree, sets CARGO_INCREMENTAL=0 only when sccache is enabled, and caps main-repo concurrency', () => {
    const tmpBase = makeTmpBase('bcm-check-498-e2e-');
    try {
      const stubFiles = createCheckStubFiles();
      const stubPkg = JSON.parse(stubFiles['package.json']);
      stubPkg.scripts.typecheck =
        'node -e "console.log(' +
        "'CHILD_TARGET=' + (process.env.CARGO_TARGET_DIR || '<EMPTY>') + " +
        "' CHILD_SCCACHE_BASEDIRS=' + (process.env.SCCACHE_BASEDIRS || '<EMPTY>') + " +
        "' CHILD_CARGO_INCREMENTAL=' + (process.env.CARGO_INCREMENTAL ?? '<UNSET>') + " +
        "' CHILD_JOBS=' + (process.env.CARGO_BUILD_JOBS || '<EMPTY>') + " +
        "' CHILD_VITEST_WORKERS=' + (process.env.BCM_VITEST_MAX_WORKERS || '<EMPTY>')" +
        ')"';
      stubFiles['package.json'] = JSON.stringify(stubPkg, null, 2);

      const mainRepo = path.join(tmpBase, 'repo-main');
      initGitRepoWithCommit(mainRepo, stubFiles);

      const wtRepo = path.join(mainRepo, '.worktrees', 'issue-498-test');
      runGit(mainRepo, ['worktree', 'add', '-b', 'fix/issue-498-test', wtRepo]);

      const emptyCargoHome = path.join(tmpBase, 'empty-cargo-home');
      fs.mkdirSync(emptyCargoHome, { recursive: true });

      const cleanEnv = { ...process.env, CARGO_HOME: emptyCargoHome };
      delete cleanEnv.CARGO_TARGET_DIR;
      delete cleanEnv.SCCACHE_BASEDIRS;
      delete cleanEnv.CARGO_INCREMENTAL;
      delete cleanEnv.CARGO_BUILD_JOBS;
      delete cleanEnv.BCM_VITEST_MAX_WORKERS;
      delete cleanEnv.BCM_BG_THROTTLE;
      delete cleanEnv.RUSTC_WRAPPER;
      delete cleanEnv.CARGO_BUILD_RUSTC_WRAPPER;

      // 1. Worktree with sccache enabled via RUSTC_WRAPPER and no preset SCCACHE_BASEDIRS / CARGO_TARGET_DIR
      const wtCheckScript = path.join(wtRepo, 'scripts', 'check.ps1');
      const wtCmd = `
        Remove-Item Env:SCCACHE_BASEDIRS -ErrorAction SilentlyContinue;
        Remove-Item Env:CARGO_INCREMENTAL -ErrorAction SilentlyContinue;
        & '${escapePsSingleQuote(wtCheckScript)}' -SkipRust;
        $exit = $LASTEXITCODE;
        Write-Output ("AFTER_SCCACHE_EXISTS=" + (Test-Path Env:SCCACHE_BASEDIRS));
        Write-Output ("AFTER_INCREMENTAL_EXISTS=" + (Test-Path Env:CARGO_INCREMENTAL));
        exit $exit
      `;
      const wtRes = spawnSync(resolvePwsh(), ['-NoProfile', '-Command', wtCmd], {
        encoding: 'utf8',
        env: { ...cleanEnv, RUSTC_WRAPPER: 'sccache' },
        timeout: 45000,
      });
      const wtOut = `${wtRes.stdout || ''}\n${wtRes.stderr || ''}`;
      expect(wtRes.status, wtOut).toBe(0);
      expect(wtOut).toContain(`CHILD_SCCACHE_BASEDIRS=${wtRepo}${path.delimiter}${mainRepo}`);
      expect(wtOut).toContain('CHILD_CARGO_INCREMENTAL=0');
      expect(wtOut).toContain('CHILD_JOBS=2');
      expect(wtOut).toContain('CHILD_VITEST_WORKERS=2');
      expect(wtOut).toContain('AFTER_SCCACHE_EXISTS=False');
      expect(wtOut).toContain('AFTER_INCREMENTAL_EXISTS=False');

      // 2. Worktree with preset CARGO_TARGET_DIR still resolves dual SCCACHE_BASEDIRS, and skips CARGO_INCREMENTAL when sccache is off
      const presetTarget = path.join(mainRepo, 'src-tauri', 'target');
      const wtPresetTargetRes = spawnSync(resolvePwsh(), ['-NoProfile', '-File', wtCheckScript, '-SkipRust'], {
        encoding: 'utf8',
        env: { ...cleanEnv, CARGO_TARGET_DIR: presetTarget },
        timeout: 45000,
      });
      const wtPresetTargetOut = `${wtPresetTargetRes.stdout || ''}\n${wtPresetTargetRes.stderr || ''}`;
      expect(wtPresetTargetRes.status, wtPresetTargetOut).toBe(0);
      expect(wtPresetTargetOut).toContain(`CHILD_SCCACHE_BASEDIRS=${wtRepo}${path.delimiter}${mainRepo}`);
      expect(wtPresetTargetOut).toContain('CHILD_CARGO_INCREMENTAL=<UNSET>');

      // 3. Respects caller CARGO_INCREMENTAL=1 and SCCACHE_BASEDIRS overrides
      const overrideRes = spawnSync(resolvePwsh(), ['-NoProfile', '-File', wtCheckScript, '-SkipRust'], {
        encoding: 'utf8',
        env: {
          ...cleanEnv,
          RUSTC_WRAPPER: 'sccache',
          CARGO_INCREMENTAL: '1',
          SCCACHE_BASEDIRS: mainRepo,
        },
        timeout: 45000,
      });
      const overrideOut = `${overrideRes.stdout || ''}\n${overrideRes.stderr || ''}`;
      expect(overrideRes.status, overrideOut).toBe(0);
      expect(overrideOut).toContain(`CHILD_SCCACHE_BASEDIRS=${mainRepo}`);
      expect(overrideOut).toContain('CHILD_CARGO_INCREMENTAL=1');

      // 4. Main repo applies host concurrency cap (non-empty) and sets SCCACHE_BASEDIRS to mainRepo
      const mainRes = spawnSync(
        resolvePwsh(),
        ['-NoProfile', '-File', path.join(mainRepo, 'scripts', 'check.ps1'), '-SkipRust'],
        {
          encoding: 'utf8',
          env: cleanEnv,
          timeout: 45000,
        },
      );
      const mainOut = `${mainRes.stdout || ''}\n${mainRes.stderr || ''}`;
      expect(mainRes.status, mainOut).toBe(0);
      expect(mainOut).toContain(`CHILD_SCCACHE_BASEDIRS=${mainRepo}`);
      const jobsMatch = mainOut.match(/CHILD_JOBS=(\d+)/);
      const workersMatch = mainOut.match(/CHILD_VITEST_WORKERS=(\d+)/);
      expect(jobsMatch, mainOut).not.toBeNull();
      expect(workersMatch, mainOut).not.toBeNull();
      expect(Number(jobsMatch[1])).toBeGreaterThanOrEqual(1);
      expect(Number(jobsMatch[1])).toBeLessThanOrEqual(12);
      expect(Number(workersMatch[1])).toBeGreaterThanOrEqual(1);
      expect(Number(workersMatch[1])).toBeLessThanOrEqual(8);
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 90000);
});

describe.skipIf(!PWSH_BIN)('Resolve-RustAffectedCrates cross-platform workspace coverage (#587)', () => {
  it('propagates reverse dependencies from tauri-plugin-bcm-android to bcm-app', () => {
    const psCmd = `
      $ErrorActionPreference = 'Stop';
      . '${escapePsSingleQuote(CHECK_ENV_PS1)}';
      $repo = '${escapePsSingleQuote(REPO_ROOT)}';
      $android = @(Resolve-RustAffectedCrates -RepoRoot $repo -ChangedCrates @('tauri-plugin-bcm-android')) -join ',';
      $anom = @(Resolve-RustAffectedCrates -RepoRoot $repo -ChangedCrates @('bcm-anomaly')) -join ',';
      "$android|$anom"
    `;
    const res = spawnSync(resolvePwsh(), ['-NoProfile', '-Command', psCmd], {
      encoding: 'utf8',
      timeout: 15000,
    });
    expect(res.status, res.stderr || res.stdout).toBe(0);
    const [android, anom] = (res.stdout || '').trim().split('|');
    expect(android.split(',')).toEqual(['bcm-app', 'tauri-plugin-bcm-android']);
    expect(anom.split(',')).toEqual([
      'bcm-anomaly',
      'bcm-app',
      'bcm-binance',
      'bcm-notify',
      'bcm-storage',
      'bcm-strategy',
    ]);
  }, 20000);
});

describe.skipIf(!PWSH_BIN)('scripts/check.ps1 stale ts-rs bindings detection (#613)', () => {
  it('clears bindings before cargo test and catches stale ghost .ts files not regenerated', () => {
    const tmpBase = makeTmpBase('bcm-check-stale-bindings-');
    try {
      const repoDir = path.join(tmpBase, 'repo');
      const stubCargoHome = path.join(tmpBase, 'stub-cargo-home');
      const stubBin = path.join(stubCargoHome, 'bin');
      fs.mkdirSync(stubBin, { recursive: true });
      const files = {
        ...createCheckStubFiles(),
        'src-tauri/crates/bcm-core/bindings/LiveType.ts': 'export type LiveType = { a: number };\n',
        'src-tauri/crates/bcm-core/bindings/StaleGhost.ts': 'export type StaleGhost = { old: string };\n',
        'docs/subsystems/README.md': '| **Core** | `bcm-core` | ok |\n',
      };
      initGitRepoWithCommit(repoDir, files);

      // Stub cargo: only regenerates LiveType.ts, omitting deleted/renamed StaleGhost.ts
      const liveOutPath = path.join(repoDir, 'src-tauri', 'crates', 'bcm-core', 'bindings', 'LiveType.ts');
      if (isWindows) {
        fs.writeFileSync(
          path.join(stubBin, 'cargo.cmd'),
          `@echo off\r\nif "%1"=="test" (\r\n  node -e "require('fs').writeFileSync(process.argv[1], 'export type LiveType = { a: number };\\n', 'utf8')" "${liveOutPath}"\r\n  exit /b 0\r\n)\r\nexit /b 0\r\n`,
          'utf8',
        );
      } else {
        const cargoShim = path.join(stubBin, 'cargo');
        fs.writeFileSync(
          cargoShim,
          `#!/bin/sh\nif [ "$1" = "test" ]; then\n  printf 'export type LiveType = { a: number };\\n' > '${liveOutPath}'\nfi\nexit 0\n`,
          'utf8',
        );
        fs.chmodSync(cargoShim, 0o755);
      }

      const env = { ...process.env, CARGO_HOME: stubCargoHome };
      const pathKey = Object.keys(env).find((k) => k.toLowerCase() === 'path') || 'PATH';
      env[pathKey] = `${stubBin}${path.delimiter}${env[pathKey] || ''}`;

      const res = spawnSync(
        resolvePwsh(),
        ['-NoProfile', '-File', path.join(repoDir, 'scripts', 'check.ps1')],
        { cwd: repoDir, env, encoding: 'utf8', timeout: 45000 },
      );
      const out = `${res.stdout || ''}\n${res.stderr || ''}`;
      expect(res.status, out).not.toBe(0);
      expect(out).toContain('TS-RS BINDINGS DRIFT DETECTED');
      expect(out).toContain('StaleGhost.ts');
      expect(
        fs.existsSync(path.join(repoDir, 'src-tauri', 'crates', 'bcm-core', 'bindings', 'StaleGhost.ts')),
      ).toBe(true);
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 60000);

  it('restores caller $env:PATH in finally after prepending $CARGO_HOME/bin (#620)', () => {
    const tmpBase = makeTmpBase('bcm-check-path-restore-');
    try {
      const repoDir = path.join(tmpBase, 'repo');
      const stubCargoHome = path.join(tmpBase, 'stub-cargo-home');
      const stubBin = path.join(stubCargoHome, 'bin');
      fs.mkdirSync(stubBin, { recursive: true });
      initGitRepoWithCommit(repoDir, createCheckStubFiles());

      const checkScript = path.join(repoDir, 'scripts', 'check.ps1');
      const psCmd = `
        $ErrorActionPreference = 'Stop';
        $beforePath = $env:PATH;
        & '${escapePsSingleQuote(checkScript)}' -SkipRust;
        $exit = $LASTEXITCODE;
        $afterPath = $env:PATH;
        [pscustomobject]@{
          exit = $exit
          same = ($beforePath -eq $afterPath)
          leaked = $afterPath.Contains('${escapePsSingleQuote(stubBin)}')
        } | ConvertTo-Json -Compress
      `;
      const res = spawnSync(resolvePwsh(), ['-NoProfile', '-Command', psCmd], {
        cwd: repoDir,
        env: { ...process.env, CARGO_HOME: stubCargoHome },
        encoding: 'utf8',
        timeout: 45000,
      });
      const out = `${res.stdout || ''}\n${res.stderr || ''}`;
      expect(res.status, out).toBe(0);
      const lastJsonLine = (res.stdout || '').trim().split(/\r?\n/).pop();
      const parsed = JSON.parse(lastJsonLine);
      expect(parsed.exit).toBe(0);
      expect(parsed.same).toBe(true);
      expect(parsed.leaked).toBe(false);
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  }, 60000);
});
