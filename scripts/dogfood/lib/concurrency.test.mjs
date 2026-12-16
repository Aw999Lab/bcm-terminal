import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const LIB_DIR = path.dirname(fileURLToPath(import.meta.url));
const DOGFOOD_DIR = path.resolve(LIB_DIR, '..');
const isWindows = process.platform === 'win32';

function escapePsSingleQuote(value) {
  return String(value).replace(/'/g, "''");
}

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

describe.skipIf(!isWindows)('dogfood PowerShell dependency pre-flight', () => {
  it('detects missing playwright-core and exits 2 (BLOCKED) instead of filing a false P0 launch-smoke failure', () => {
    const tmpRepo = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-smoke-dep-'));
    try {
      const tmpLib = path.join(tmpRepo, 'scripts', 'dogfood', 'lib');
      fs.mkdirSync(tmpLib, { recursive: true });
      fs.copyFileSync(
        path.join(DOGFOOD_DIR, 'launch-smoke.ps1'),
        path.join(tmpRepo, 'scripts', 'dogfood', 'launch-smoke.ps1'),
      );
      fs.copyFileSync(path.join(LIB_DIR, 'concurrency.ps1'), path.join(tmpLib, 'concurrency.ps1'));
      fs.copyFileSync(path.join(LIB_DIR, 'check-cdp.mjs'), path.join(tmpLib, 'check-cdp.mjs'));
      fs.copyFileSync(path.join(LIB_DIR, 'cdp.mjs'), path.join(tmpLib, 'cdp.mjs'));

      const dummyExe = path.join(tmpRepo, 'binance-copy-monitor.exe');
      fs.writeFileSync(dummyExe, 'not-a-real-binary', 'utf8');

      const res = spawnSync(
        resolvePwsh(),
        [
          '-NoProfile',
          '-File',
          path.join(tmpRepo, 'scripts', 'dogfood', 'launch-smoke.ps1'),
          '-Exe',
          dummyExe,
          '-Seconds',
          '1',
          '-Port',
          '19333',
          '-Sandbox',
        ],
        {
          encoding: 'utf8',
          env: { ...process.env, BCM_DOGFOOD_NO_NPM_INSTALL: '1' },
          timeout: 35000,
        },
      );

      const combined = `${res.stdout || ''}\n${res.stderr || ''}`;
      expect(res.status).toBe(2);
      expect(combined).toMatch(/playwright-core/i);
      expect(combined).toMatch(/BLOCKED/i);
    } finally {
      fs.rmSync(tmpRepo, { recursive: true, force: true });
    }
  });

  it('resolves playwright-core from main repo root when invoked inside a .worktrees/<slug> directory', () => {
    const tmpMain = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-wt-dep-'));
    try {
      const pwPkg = path.join(tmpMain, 'node_modules', 'playwright-core', 'package.json');
      fs.mkdirSync(path.dirname(pwPkg), { recursive: true });
      fs.writeFileSync(pwPkg, '{"name":"playwright-core"}', 'utf8');
      const worktreeRoot = path.join(tmpMain, '.worktrees', 'issue-60');
      fs.mkdirSync(worktreeRoot, { recursive: true });

      const scriptPath = path.join(LIB_DIR, 'concurrency.ps1');
      const psCmd = `. '${escapePsSingleQuote(scriptPath)}'; $ok = Ensure-DogfoodNodeDeps -RepoRoot '${escapePsSingleQuote(worktreeRoot)}'; if ($ok) { 'OK' } else { 'FAIL' }`;
      const res = spawnSync(resolvePwsh(), ['-NoProfile', '-Command', psCmd], {
        encoding: 'utf8',
        env: { ...process.env, BCM_DOGFOOD_NO_NPM_INSTALL: '1' },
        timeout: 35000,
      });

      expect(res.status).toBe(0);
      expect((res.stdout || '').trim()).toBe('OK');
    } finally {
      fs.rmSync(tmpMain, { recursive: true, force: true });
    }
  });

  it('classifies scripts/release.ps1 and ensure-sandbox.ps1 as concurrent dogfood processes', () => {
    const scriptPath = path.join(LIB_DIR, 'concurrency.ps1');
    const psCmd = `
      . '${escapePsSingleQuote(scriptPath)}';
      $hits = @(
        (Test-DogfoodProcessCommandLine 'pwsh -File scripts/release.ps1 -Tag v0.4.8'),
        (Test-DogfoodProcessCommandLine 'pwsh -File scripts\\dogfood\\ensure-sandbox.ps1'),
        (Test-DogfoodProcessCommandLine 'pwsh -File scripts\\dogfood\\run.ps1'),
        (Test-DogfoodProcessCommandLine 'pwsh -File scripts\\other.ps1'),
        (Test-DogfoodProcessCommandLine 'pwsh -File scripts\\dogfood\\run.ps1 -Port 9333' -Port 9334),
        (Test-DogfoodProcessCommandLine 'pwsh -File scripts\\dogfood\\run.ps1 -Port 9334' -Port 9334)
      );
      $hits -join ','
    `;
    const res = spawnSync(resolvePwsh(), ['-NoProfile', '-Command', psCmd], {
      encoding: 'utf8',
      timeout: 35000,
    });

    expect(res.status).toBe(0);
    expect((res.stdout || '').trim()).toBe('True,True,True,False,False,True');
  });

  it('rejects reusing a sandbox instance whose exe_path or port differs from the requested binary', () => {
    const scriptPath = path.join(LIB_DIR, 'concurrency.ps1');
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-sandbox-match-'));
    try {
      const exeA = path.join(tmpDir, 'v0.4.7', 'binance-copy-monitor.exe');
      const exeB = path.join(tmpDir, 'v0.4.8-rc', 'binance-copy-monitor.exe');
      const psCmd = `
        . '${escapePsSingleQuote(scriptPath)}';
        $inst = [pscustomobject]@{ pid = 1234; port = 9333; exe_path = '${escapePsSingleQuote(exeB)}' };
        $same = Test-SandboxInstanceMatches -Instance $inst -ExePath '${escapePsSingleQuote(exeB)}' -Port 9333;
        $diffExe = Test-SandboxInstanceMatches -Instance $inst -ExePath '${escapePsSingleQuote(exeA)}' -Port 9333;
        $diffPort = Test-SandboxInstanceMatches -Instance $inst -ExePath '${escapePsSingleQuote(exeB)}' -Port 9334;
        "$same,$diffExe,$diffPort"
      `;
      const res = spawnSync(resolvePwsh(), ['-NoProfile', '-Command', psCmd], {
        encoding: 'utf8',
        timeout: 15000,
      });

      expect(res.status).toBe(0);
      expect((res.stdout || '').trim()).toBe('True,False,False');
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('scopes Test-SandboxExePath strictly to dogfood-runs/bin and rejects user client paths', () => {
    const scriptPath = path.join(LIB_DIR, 'concurrency.ps1');
    const tmpRepo = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-sandbox-exe-'));
    try {
      const sandboxExe = path.join(tmpRepo, 'dogfood-runs', 'bin', 'v0.5.3', 'binance-copy-monitor.exe');
      const userExe = path.join(tmpRepo, 'AppData', 'Local', 'Binance', 'binance-copy-monitor.exe');
      const psCmd = `
        . '${escapePsSingleQuote(scriptPath)}';
        $a = Test-SandboxExePath -ExecutablePath '${escapePsSingleQuote(sandboxExe)}' -RepoRoot '${escapePsSingleQuote(tmpRepo)}';
        $b = Test-SandboxExePath -ExecutablePath '${escapePsSingleQuote(userExe)}' -RepoRoot '${escapePsSingleQuote(tmpRepo)}';
        $c = Test-SandboxExePath -ExecutablePath '' -RepoRoot '${escapePsSingleQuote(tmpRepo)}';
        "$a,$b,$c"
      `;
      const res = spawnSync(resolvePwsh(), ['-NoProfile', '-Command', psCmd], {
        encoding: 'utf8',
        timeout: 15000,
      });

      expect(res.status).toBe(0);
      expect((res.stdout || '').trim()).toBe('True,False,False');
    } finally {
      fs.rmSync(tmpRepo, { recursive: true, force: true });
    }
  });

  it('detects active vs expired .ai-user.lock via Test-AiUserLockActive', () => {
    const scriptPath = path.join(LIB_DIR, 'concurrency.ps1');
    const tmpRepo = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-ai-lock-'));
    try {
      const aiDir = path.join(tmpRepo, 'dogfood-runs', 'ai-user');
      fs.mkdirSync(aiDir, { recursive: true });
      const lockFile = path.join(aiDir, '.ai-user.lock');

      const freshIso = new Date(Date.now() - 2 * 60 * 1000).toISOString();
      const staleIso = new Date(Date.now() - 40 * 60 * 1000).toISOString();

      const psCmd = `
        . '${escapePsSingleQuote(scriptPath)}';
        $missing = Test-AiUserLockActive -RepoRoot '${escapePsSingleQuote(tmpRepo)}' -MaxAgeMinutes 20;
        '{"conversationId":"conv-1","acquiredAtUtc":"${freshIso}"}' | Set-Content -LiteralPath '${escapePsSingleQuote(lockFile)}' -Encoding UTF8;
        $fresh = Test-AiUserLockActive -RepoRoot '${escapePsSingleQuote(tmpRepo)}' -MaxAgeMinutes 20;
        '{"conversationId":"conv-2","acquiredAtUtc":"${staleIso}"}' | Set-Content -LiteralPath '${escapePsSingleQuote(lockFile)}' -Encoding UTF8;
        $stale = Test-AiUserLockActive -RepoRoot '${escapePsSingleQuote(tmpRepo)}' -MaxAgeMinutes 20;
        'not-json' | Set-Content -LiteralPath '${escapePsSingleQuote(lockFile)}' -Encoding UTF8;
        $badFresh = Test-AiUserLockActive -RepoRoot '${escapePsSingleQuote(tmpRepo)}' -MaxAgeMinutes 20;
        (Get-Item -LiteralPath '${escapePsSingleQuote(lockFile)}').LastWriteTimeUtc = (Get-Date).ToUniversalTime().AddMinutes(-40);
        $badStale = Test-AiUserLockActive -RepoRoot '${escapePsSingleQuote(tmpRepo)}' -MaxAgeMinutes 20;
        "$missing,$fresh,$stale,$badFresh,$badStale"
      `;
      const offlineEnv = { ...process.env };
      delete offlineEnv.ANTIGRAVITY_LS_ADDRESS;
      delete offlineEnv.ANTIGRAVITY_CSRF_TOKEN;
      const res = spawnSync(resolvePwsh(), ['-NoProfile', '-Command', psCmd], {
        encoding: 'utf8',
        env: offlineEnv,
        timeout: 35000,
      });

      expect(res.status).toBe(0);
      const outLines = (res.stdout || '').trim().split(/\r?\n/);
      expect(outLines.at(-1)?.trim()).toBe('False,True,False,True,False');
    } finally {
      fs.rmSync(tmpRepo, { recursive: true, force: true });
    }
  });

  it('evaluates Test-AiUserLockActive across top-level, nested, grace-window, background-task, and empty-state GetConversation responses', async () => {
    const http = await import('node:http');
    const { spawn } = await import('node:child_process');
    const scriptPath = path.join(LIB_DIR, 'concurrency.ps1');
    const tmpRepo = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-ai-lock-api-'));
    const brainRoot = path.join(tmpRepo, 'brain');
    let nextPayload = { id: 'conv-idle', state: { runState: 'RUN_STATE_IDLE' } };
    const server = http.createServer((req, res) => {
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify(nextPayload));
    });
    await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
    const runCheck = (convId, ageMin) =>
      new Promise((resolve, reject) => {
        const aiDir = path.join(tmpRepo, 'dogfood-runs', 'ai-user');
        fs.mkdirSync(aiDir, { recursive: true });
        const lockFile = path.join(aiDir, '.ai-user.lock');
        const tsIso = new Date(Date.now() - ageMin * 60 * 1000).toISOString();
        fs.writeFileSync(lockFile, JSON.stringify({ conversationId: convId, acquiredAtUtc: tsIso }), 'utf8');
        const psCmd = `. '${escapePsSingleQuote(scriptPath)}'; Test-AiUserLockActive -RepoRoot '${escapePsSingleQuote(tmpRepo)}' -MaxAgeMinutes 20`;
        const child = spawn(resolvePwsh(), ['-NoProfile', '-Command', psCmd], {
          env: {
            ...process.env,
            ANTIGRAVITY_LS_ADDRESS: `127.0.0.1:${server.address().port}`,
            ANTIGRAVITY_CSRF_TOKEN: 'test-token',
            BCM_BRAIN_ROOT: brainRoot,
          },
        });
        let stdout = '';
        let stderr = '';
        const timer = setTimeout(() => {
          child.kill();
          reject(new Error('pwsh timed out'));
        }, 35000);
        child.stdout.on('data', (d) => { stdout += d.toString(); });
        child.stderr.on('data', (d) => { stderr += d.toString(); });
        child.on('error', (err) => { clearTimeout(timer); reject(err); });
        child.on('close', (status) => { clearTimeout(timer); resolve({ status, stdout, stderr }); });
      });

    try {
      // 1. Top-level RUN_STATE_IDLE after 3m grace -> False
      nextPayload = { id: 'conv-idle', state: { runState: 'RUN_STATE_IDLE' } };
      let res = await runCheck('conv-idle', 5);
      expect(res.status).toBe(0);
      expect(res.stdout.trim()).toBe('False');

      // 2. Nested conversation RUN_STATE_IDLE after 3m grace -> False
      nextPayload = { conversation: { id: 'conv-nested', state: { runState: 'RUN_STATE_IDLE' } } };
      res = await runCheck('conv-nested', 5);
      expect(res.stdout.trim()).toBe('False');

      // 3. RUN_STATE_IDLE within <3m startup grace -> True
      res = await runCheck('conv-grace', 1);
      expect(res.stdout.trim()).toBe('True');

      // 4. RUN_STATE_IDLE >=3m but waiting on RUNNING background task in transcript -> True
      const tpDir = path.join(brainRoot, 'conv-bg', '.system_generated', 'logs');
      fs.mkdirSync(tpDir, { recursive: true });
      fs.writeFileSync(
        path.join(tpDir, 'transcript.jsonl'),
        JSON.stringify({ source: 'MODEL', type: 'GENERIC', status: 'RUNNING', content: 'task id: conv-bg/task-1' }) + '\n',
        'utf8',
      );
      res = await runCheck('conv-bg', 6);
      expect(res.stdout.trim()).toBe('True');

      // 5. RUN_STATE_RUNNING >=3m -> True
      nextPayload = { id: 'conv-run', state: { runState: 'RUN_STATE_RUNNING' } };
      res = await runCheck('conv-run', 8);
      expect(res.stdout.trim()).toBe('True');

      // 6. Empty state {} without runState -> conservative True (do not clear unknown state)
      nextPayload = { id: 'conv-empty', state: {} };
      res = await runCheck('conv-empty', 5);
      expect(res.stdout.trim()).toBe('True');
    } finally {
      server.close();
      fs.rmSync(tmpRepo, { recursive: true, force: true });
    }
  }, 90000);

  it('causes run.ps1 to exit 2 (BLOCKED) when .ai-user.lock is actively held', () => {
    const tmpRepo = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-run-ailock-'));
    try {
      const tmpLib = path.join(tmpRepo, 'scripts', 'dogfood', 'lib');
      const aiDir = path.join(tmpRepo, 'dogfood-runs', 'ai-user');
      fs.mkdirSync(tmpLib, { recursive: true });
      fs.mkdirSync(aiDir, { recursive: true });
      fs.copyFileSync(path.join(DOGFOOD_DIR, 'run.ps1'), path.join(tmpRepo, 'scripts', 'dogfood', 'run.ps1'));
      fs.copyFileSync(path.join(LIB_DIR, 'concurrency.ps1'), path.join(tmpLib, 'concurrency.ps1'));
      fs.copyFileSync(path.join(LIB_DIR, 'cleanup.ps1'), path.join(tmpLib, 'cleanup.ps1'));

      const freshIso = new Date().toISOString();
      fs.writeFileSync(
        path.join(aiDir, '.ai-user.lock'),
        JSON.stringify({ conversationId: 'conv-active', acquiredAtUtc: freshIso }),
        'utf8',
      );

      const offlineEnv = { ...process.env };
      delete offlineEnv.ANTIGRAVITY_LS_ADDRESS;
      delete offlineEnv.ANTIGRAVITY_CSRF_TOKEN;
      const res = spawnSync(
        resolvePwsh(),
        ['-NoProfile', '-File', path.join(tmpRepo, 'scripts', 'dogfood', 'run.ps1'), '-SkipInstall'],
        { encoding: 'utf8', env: offlineEnv, timeout: 35000 },
      );

      const combined = `${res.stdout || ''}\n${res.stderr || ''}`;
      expect(res.status).toBe(2);
      expect(combined).toMatch(/BLOCKED:.*ai-user\.lock/i);
    } finally {
      fs.rmSync(tmpRepo, { recursive: true, force: true });
    }
  });

  it('waits and retries in ensure-sandbox.ps1 when launch-smoke exits 2 due to concurrent dogfood', () => {
    const tmpRepo = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-ensure-retry-'));
    try {
      const tmpLib = path.join(tmpRepo, 'scripts', 'dogfood', 'lib');
      const pwDir = path.join(tmpRepo, 'node_modules', 'playwright-core');
      fs.mkdirSync(tmpLib, { recursive: true });
      fs.mkdirSync(pwDir, { recursive: true });
      fs.writeFileSync(path.join(pwDir, 'package.json'), '{"name":"playwright-core"}', 'utf8');

      fs.copyFileSync(
        path.join(DOGFOOD_DIR, 'ensure-sandbox.ps1'),
        path.join(tmpRepo, 'scripts', 'dogfood', 'ensure-sandbox.ps1'),
      );
      fs.copyFileSync(path.join(LIB_DIR, 'concurrency.ps1'), path.join(tmpLib, 'concurrency.ps1'));
      fs.copyFileSync(path.join(LIB_DIR, 'cleanup.ps1'), path.join(tmpLib, 'cleanup.ps1'));

      const marker = path.join(tmpRepo, 'smoke-count.txt');
      fs.writeFileSync(
        path.join(tmpRepo, 'scripts', 'dogfood', 'launch-smoke.ps1'),
        `param([string]$Exe,[int]$Seconds,[int]$Port,[switch]$Sandbox)
$c = if (Test-Path '${escapePsSingleQuote(marker)}') { [int](Get-Content '${escapePsSingleQuote(marker)}' -Raw) } else { 0 }
$c++
Set-Content '${escapePsSingleQuote(marker)}' -Value "$c" -NoNewline
if ($c -eq 1) {
  Write-Host "BLOCKED: Concurrent dogfood/smoke process detected (PID=99999)."
  exit 2
}
Write-Host "LAUNCH SMOKE PASSED"
exit 0
`,
        'utf8',
      );
      fs.writeFileSync(
        path.join(tmpLib, 'check-cdp.mjs'),
        'process.exit(0);\n',
        'utf8',
      );
      const dummyExe = path.join(tmpRepo, 'binance-copy-monitor.exe');
      fs.writeFileSync(dummyExe, 'dummy', 'utf8');

      const res = spawnSync(
        resolvePwsh(),
        [
          '-NoProfile',
          '-File',
          path.join(tmpRepo, 'scripts', 'dogfood', 'ensure-sandbox.ps1'),
          '-Exe',
          dummyExe,
          '-Port',
          '19333',
          '-Seconds',
          '1',
          '-WaitConcurrentSeconds',
          '20',
          '-PollConcurrentSeconds',
          '1',
        ],
        { encoding: 'utf8', timeout: 60000 },
      );

      expect(res.status).toBe(0);
      expect(fs.readFileSync(marker, 'utf8')).toBe('2');
      expect(res.stdout || '').toContain('"sandbox":true');
    } finally {
      fs.rmSync(tmpRepo, { recursive: true, force: true });
    }
  }, 90000);

  it('rejects invalid -Tag arguments across install-latest.ps1, run.ps1, and ensure-sandbox.ps1', () => {
    const badTags = ['../evil', 'v1.0.0;calc', 'v1.0.0-alpha', 'latest'];
    for (const scriptName of ['install-latest.ps1', 'run.ps1', 'ensure-sandbox.ps1']) {
      const scriptPath = path.join(DOGFOOD_DIR, scriptName);
      for (const badTag of badTags) {
        const res = spawnSync(
          resolvePwsh(),
          ['-NoProfile', '-File', scriptPath, '-Tag', badTag],
          { encoding: 'utf8', timeout: 30000 },
        );
        expect(res.status, `${scriptName} accepted invalid -Tag ${badTag}`).not.toBe(0);
        const combined = `${res.stdout || ''}\n${res.stderr || ''}`;
        expect(combined).toMatch(/ValidatePattern|Tag|v\\d|cannot validate argument/i);
      }
    }
  }, 60000);

  it('scopes Test-DogfoodProcessCommandLine -DefaultProfileOnly away from sandboxed dogfood runs (#316)', () => {
    const scriptPath = path.join(LIB_DIR, 'concurrency.ps1');
    const psCmd = `
      . '${escapePsSingleQuote(scriptPath)}';
      $hits = @(
        (Test-DogfoodProcessCommandLine 'pwsh -File scripts/release.ps1 -Tag v0.5.16' -DefaultProfileOnly),
        (Test-DogfoodProcessCommandLine 'pwsh -File scripts/smoke-launch.ps1 -Exe app.exe' -DefaultProfileOnly),
        (Test-DogfoodProcessCommandLine 'pwsh -File scripts\\dogfood\\run.ps1 -Port 9333' -DefaultProfileOnly),
        (Test-DogfoodProcessCommandLine 'pwsh -File scripts\\dogfood\\run.ps1 -Installer' -DefaultProfileOnly),
        (Test-DogfoodProcessCommandLine 'pwsh -File scripts\\dogfood\\ensure-sandbox.ps1 -Port 9333' -DefaultProfileOnly),
        (Test-DogfoodProcessCommandLine 'pwsh -File scripts\\dogfood\\launch-smoke.ps1 -Sandbox -Port 9333' -DefaultProfileOnly),
        (Test-DogfoodProcessCommandLine 'pwsh -File scripts\\dogfood\\launch-smoke.ps1 -Exe app.exe' -DefaultProfileOnly)
      );
      $hits -join ','
    `;
    const res = spawnSync(resolvePwsh(), ['-NoProfile', '-Command', psCmd], {
      encoding: 'utf8',
      timeout: 35000,
    });

    expect(res.status, res.stderr || res.stdout).toBe(0);
    expect((res.stdout || '').trim()).toBe('True,True,False,True,False,False,True');
  });

  it('verifies Stop-SandboxProcess defaults WaitSeconds >= 15 and throws if processes stay locked after timeout (#308)', () => {
    const scriptPath = path.join(LIB_DIR, 'concurrency.ps1');
    const tmpRepo = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-stop-sandbox-'));
    try {
      const psCmd = `
        $ErrorActionPreference = 'Stop';
        . '${escapePsSingleQuote(scriptPath)}';
        $fn = (Get-Command Stop-SandboxProcess);
        $defaultWait = $fn.Parameters['WaitSeconds'].Attributes |
          Where-Object { $_ -is [System.Management.Automation.ParameterAttribute] } |
          Select-Object -First 1;
        $defText = $fn.Definition;
        if ($defText -notmatch '\\[int\\]\\$WaitSeconds\\s*=\\s*(\\d+)' -or [int]$matches[1] -lt 15) {
          throw "Expected WaitSeconds default >= 15"
        }
        $stubCheck = {
          param([int]$Port, [System.Collections.Generic.HashSet[int]]$TargetPids)
          return [pscustomobject]@{
            AliveApp = @([pscustomobject]@{ Id = 999991 })
            AliveWv = @([pscustomobject]@{ ProcessId = 999992 })
          }
        };
        try {
          Stop-SandboxProcess -RepoRoot '${escapePsSingleQuote(tmpRepo)}' -Port 9333 -WaitSeconds 1 -CheckAliveOverride $stubCheck;
          Write-Output 'NO_THROW'
        } catch {
          Write-Output ("THREW:" + $_.Exception.Message)
        }
      `;
      const res = spawnSync(resolvePwsh(), ['-NoProfile', '-Command', psCmd], {
        encoding: 'utf8',
        timeout: 45000,
      });

      expect(res.status, res.stderr || res.stdout).toBe(0);
      expect((res.stdout || '').trim()).toMatch(/^THREW:.*999992|msedgewebview2/i);
    } finally {
      fs.rmSync(tmpRepo, { recursive: true, force: true });
    }
  }, 45000);

  it('verifies smoke-launch.ps1 loads concurrency.ps1 before Test-SandboxExePath and never masks stderr panics as BLOCKED (#316)', () => {
    const smokePs1 = fs.readFileSync(path.resolve(DOGFOOD_DIR, '..', 'smoke-launch.ps1'), 'utf8');
    const dotSourceIdx = smokePs1.indexOf('. $concurrencyLib');
    const firstTestSandboxIdx = smokePs1.indexOf('Test-SandboxExePath');
    expect(dotSourceIdx).toBeGreaterThan(-1);
    expect(firstTestSandboxIdx).toBeGreaterThan(dotSourceIdx);
    expect(smokePs1).toContain('-DefaultProfileOnly');
    expect(smokePs1).toContain('-IsPanic:$hasPanic');
    expect(smokePs1).toContain('AddSeconds(15)');
  });

  it('creates an isolated GUID temp subdirectory under TEMP and removes it on Start-Process failure (#414)', () => {
    const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-smoke-iso-'));
    try {
      const isolatedTemp = path.join(tmpBase, 'temp');
      fs.mkdirSync(isolatedTemp, { recursive: true });
      const dummyExe = path.join(tmpBase, 'not-a-pe.exe');
      fs.writeFileSync(dummyExe, 'not-an-executable', 'utf8');

      const smokeScript = path.resolve(DOGFOOD_DIR, '..', 'smoke-launch.ps1');
      const res = spawnSync(
        resolvePwsh(),
        ['-NoProfile', '-File', smokeScript, '-Exe', dummyExe, '-Seconds', '1'],
        {
          encoding: 'utf8',
          env: { ...process.env, TEMP: isolatedTemp, TMP: isolatedTemp },
          timeout: 35000,
        },
      );

      expect(res.status).not.toBe(0);
      expect(fs.readdirSync(isolatedTemp)).toEqual([]);
    } finally {
      fs.rmSync(tmpBase, { recursive: true, force: true });
    }
  });

  it('uses Write-Utf8Atomic in run.ps1, concurrency.ps1, and install-latest.ps1 and cleans portable temp dirs', () => {
    const runPs1 = fs.readFileSync(path.join(DOGFOOD_DIR, 'run.ps1'), 'utf8');
    const concPs1 = fs.readFileSync(path.join(LIB_DIR, 'concurrency.ps1'), 'utf8');
    const installPs1 = fs.readFileSync(path.join(DOGFOOD_DIR, 'install-latest.ps1'), 'utf8');

    expect(runPs1).toContain('Write-Utf8Atomic -Path $lockFile');
    expect(runPs1).toContain('Global\\BCM_DOGFOOD_RUN_LOCK');
    expect(runPs1).not.toMatch(/\bcatch\s*\{\s*\}/);
    expect(concPs1).toContain('Write-Utf8Atomic -Path $instPath');
    expect(concPs1).toContain('Move-Item -LiteralPath $tmp -Destination $Path -Force');
    expect(concPs1).toMatch(/\[int\]\$MaxAgeMinutes\s*=\s*30/);
    expect(installPs1).toContain('Remove-Item -LiteralPath $dlDir -Recurse -Force');
    expect(installPs1).not.toMatch(/Set-Content\s+-Path\s+\$StateFile\b/);
    expect(installPs1).toContain('Write-Utf8Atomic -Path $StateFile');
  });

  it('defaults Test-AiUserLockActive MaxAgeMinutes to 30 and fails closed on transient read IO errors (#345, #378, #408)', () => {
    const scriptPath = path.join(LIB_DIR, 'concurrency.ps1');
    const tmpRepo = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-lock-35-'));
    try {
      const aiDir = path.join(tmpRepo, 'dogfood-runs', 'ai-user');
      fs.mkdirSync(aiDir, { recursive: true });
      const lockFile = path.join(aiDir, '.ai-user.lock');
      const age25MinIso = new Date(Date.now() - 25 * 60 * 1000).toISOString();
      fs.writeFileSync(lockFile, JSON.stringify({ conversationId: 'conv-25m', acquiredAtUtc: age25MinIso }), 'utf8');

      const offlineEnv = { ...process.env };
      delete offlineEnv.ANTIGRAVITY_LS_ADDRESS;
      delete offlineEnv.ANTIGRAVITY_CSRF_TOKEN;

      const escScript = scriptPath.replace(/'/g, "''");
      const escRepo = tmpRepo.replace(/'/g, "''");
      const escLock = lockFile.replace(/'/g, "''");
      const psCmd = `
        $ErrorActionPreference = 'Stop';
        . '${escScript}';
        $default25 = Test-AiUserLockActive -RepoRoot '${escRepo}';
        $fsLock = [System.IO.File]::Open('${escLock}', [System.IO.FileMode]::Open, [System.IO.FileAccess]::ReadWrite, [System.IO.FileShare]::None);
        try {
          $lockedRes = Test-AiUserLockActive -RepoRoot '${escRepo}';
        } finally {
          $fsLock.Close();
        }
        "$default25,$lockedRes"
      `;
      const res = spawnSync(resolvePwsh(), ['-NoProfile', '-Command', psCmd], {
        encoding: 'utf8',
        env: offlineEnv,
        timeout: 35000,
      });
      expect(res.status, res.stderr || res.stdout).toBe(0);
      const outLines = (res.stdout || '').trim().split(/\r?\n/);
      expect(outLines.at(-1)?.trim()).toBe('True,True');
      expect(res.stdout || '').toContain('AI-USER-LOCK-READ-WARN');
    } finally {
      fs.rmSync(tmpRepo, { recursive: true, force: true });
    }
  });
});

describe('smoke-launch.ps1 temp directory isolation (Issue #414)', () => {
  it('isolates smoke-launch.ps1 logs inside a random GUID temp subdirectory and cleans it up in finally', () => {
    const smokePath = path.resolve(DOGFOOD_DIR, '..', 'smoke-launch.ps1');
    const smokePs1 = fs.readFileSync(smokePath, 'utf8');
    expect(smokePs1).not.toMatch(/bcm_smoke_out_\{0\}\.log/);
    expect(smokePs1).toMatch(/NewGuid\(/);
    expect(smokePs1).toContain('$smokeTempDir');
    expect(smokePs1).toMatch(/try\s*\{[\s\S]*New-Item[\s\S]*\$smokeTempDir/);
    expect(smokePs1).toMatch(/finally\s*\{[\s\S]*Remove-Item[\s\S]*\$smokeTempDir/);

    if (PWSH_BIN) {
      const parseCmd = `
        $errors = $null;
        $tokens = $null;
        [void][System.Management.Automation.Language.Parser]::ParseFile('${escapePsSingleQuote(smokePath)}', [ref]$tokens, [ref]$errors);
        if ($errors.Count -gt 0) {
          $errors | ForEach-Object { Write-Error $_.Message }
          exit 1
        }
      `;
      const parseRes = spawnSync(PWSH_BIN, ['-NoProfile', '-Command', parseCmd], {
        encoding: 'utf8',
        timeout: 10000,
      });
      expect(parseRes.status, parseRes.stderr || parseRes.stdout).toBe(0);
    }
  });
});

describe.skipIf(!PWSH_BIN)('cross-platform dogfood lock TTL (30m), fail-closed recent corruption, and Global mutex (#408)', () => {
  it('enforces 30-minute default TTL and fails closed on recent corrupted .ai-user.lock while expiring stale ones', () => {
    const scriptPath = path.join(LIB_DIR, 'concurrency.ps1');
    const tmpRepo = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-lock-30-'));
    try {
      const aiDir = path.join(tmpRepo, 'dogfood-runs', 'ai-user');
      fs.mkdirSync(aiDir, { recursive: true });
      const lockFile = path.join(aiDir, '.ai-user.lock');

      const age25MinIso = new Date(Date.now() - 25 * 60 * 1000).toISOString();
      const age32MinIso = new Date(Date.now() - 32 * 60 * 1000).toISOString();

      const offlineEnv = { ...process.env };
      delete offlineEnv.ANTIGRAVITY_LS_ADDRESS;
      delete offlineEnv.ANTIGRAVITY_CSRF_TOKEN;

      const escScript = escapePsSingleQuote(scriptPath);
      const escRepo = escapePsSingleQuote(tmpRepo);
      const escLock = escapePsSingleQuote(lockFile);
      const psCmd = `
        $ErrorActionPreference = 'Stop';
        . '${escScript}';
        '{"conversationId":"conv-25m","acquiredAtUtc":"${age25MinIso}"}' | Set-Content -LiteralPath '${escLock}' -Encoding UTF8;
        $at25 = Test-AiUserLockActive -RepoRoot '${escRepo}';
        '{"conversationId":"conv-32m","acquiredAtUtc":"${age32MinIso}"}' | Set-Content -LiteralPath '${escLock}' -Encoding UTF8;
        $at32 = Test-AiUserLockActive -RepoRoot '${escRepo}';
        '{not-valid-json' | Set-Content -LiteralPath '${escLock}' -Encoding UTF8;
        $corruptRecent = Test-AiUserLockActive -RepoRoot '${escRepo}';
        (Get-Item -LiteralPath '${escLock}' -Force).LastWriteTimeUtc = (Get-Date).ToUniversalTime().AddMinutes(-35);
        $corruptStale = Test-AiUserLockActive -RepoRoot '${escRepo}';
        "$at25,$at32,$corruptRecent,$corruptStale"
      `;
      const res = spawnSync(PWSH_BIN, ['-NoProfile', '-Command', psCmd], {
        encoding: 'utf8',
        env: offlineEnv,
        timeout: 35000,
      });
      expect(res.status, res.stderr || res.stdout).toBe(0);
      const outLines = (res.stdout || '').trim().split(/\r?\n/);
      expect(outLines.at(-1)?.trim()).toBe('True,False,True,False');
    } finally {
      fs.rmSync(tmpRepo, { recursive: true, force: true });
    }
  });

  it('guards .dogfood.lock acquisition in run.ps1 with Global\\BCM_DOGFOOD_RUN_LOCK mutex', async () => {
    const { spawn } = await import('node:child_process');
    const tmpRepo = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-run-mutex-'));
    let holder = null;
    try {
      const tmpLib = path.join(tmpRepo, 'scripts', 'dogfood', 'lib');
      fs.mkdirSync(tmpLib, { recursive: true });
      fs.copyFileSync(path.join(DOGFOOD_DIR, 'run.ps1'), path.join(tmpRepo, 'scripts', 'dogfood', 'run.ps1'));
      fs.copyFileSync(path.join(LIB_DIR, 'concurrency.ps1'), path.join(tmpLib, 'concurrency.ps1'));
      fs.copyFileSync(path.join(LIB_DIR, 'cleanup.ps1'), path.join(tmpLib, 'cleanup.ps1'));

      const readyFile = path.join(tmpRepo, 'mutex-ready.txt');
      const releaseFile = path.join(tmpRepo, 'mutex-release.txt');
      const escReady = escapePsSingleQuote(readyFile);
      const escRelease = escapePsSingleQuote(releaseFile);

      holder = spawn(
        PWSH_BIN,
        [
          '-NoProfile',
          '-Command',
          `$c = $false; $m = New-Object System.Threading.Mutex($false, 'Global\\BCM_DOGFOOD_RUN_LOCK', [ref]$c); $null = $m.WaitOne(); Set-Content -LiteralPath '${escReady}' -Value '1'; while (-not (Test-Path -LiteralPath '${escRelease}')) { Start-Sleep -Milliseconds 100 }; $m.ReleaseMutex(); $m.Dispose()`,
        ],
        { stdio: ['ignore', 'pipe', 'pipe'] },
      );

      const deadline = Date.now() + 10000;
      while (!fs.existsSync(readyFile) && Date.now() < deadline) {
        await new Promise((r) => setTimeout(r, 50));
      }
      expect(fs.existsSync(readyFile)).toBe(true);

      const res = spawnSync(
        PWSH_BIN,
        ['-NoProfile', '-File', path.join(tmpRepo, 'scripts', 'dogfood', 'run.ps1'), '-SkipInstall'],
        { encoding: 'utf8', timeout: 25000 },
      );
      const combined = `${res.stdout || ''}\n${res.stderr || ''}`;
      expect(res.status).toBe(2);
      expect(combined).toMatch(/BCM_DOGFOOD_RUN_LOCK|BLOCKED/i);
    } finally {
      try {
        fs.writeFileSync(path.join(tmpRepo, 'mutex-release.txt'), '1', 'utf8');
      } catch {}
      if (holder && !holder.killed) {
        await new Promise((r) => {
          const t = setTimeout(() => {
            try { holder.kill(); } catch {}
            r();
          }, 2000);
          holder.once('close', () => { clearTimeout(t); r(); });
        });
      }
      fs.rmSync(tmpRepo, { recursive: true, force: true });
    }
  }, 45000);
});

describe('dogfood sandbox exit diagnostics & orphan cleanup (#410, #435)', () => {
  it.skipIf(!PWSH_BIN)('persists stdout/stderr log paths in sandbox-instance.json and extracts panic diagnostics via Get-SandboxExitDiagnostics', () => {
    const scriptPath = path.join(LIB_DIR, 'concurrency.ps1');
    const tmpRepo = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-exit-diag-'));
    try {
      const tmpLogDir = path.join(tmpRepo, 'dogfood-runs', 'tmp');
      fs.mkdirSync(tmpLogDir, { recursive: true });
      const stdoutLog = path.join(tmpLogDir, 'smoke-test.stdout.log');
      const stderrLog = path.join(tmpLogDir, 'smoke-test.stderr.log');
      fs.writeFileSync(stdoutLog, 'boot ok\nlistening on 9333\n', 'utf8');
      const backtraceLines = Array.from({ length: 25 }, (_, i) => `   ${i}: frame_${i}`).join('\n');
      fs.writeFileSync(
        stderrLog,
        `thread 'main' panicked at crates/bcm-app/src/lib.rs:123: oops\nstack backtrace:\n${backtraceLines}\n`,
        'utf8',
      );
      const exePath = path.join(tmpRepo, 'dogfood-runs', 'bin', 'v0.5.26', 'binance-copy-monitor.exe');

      const psCmd = `
        $ErrorActionPreference = 'Stop';
        . '${escapePsSingleQuote(scriptPath)}';
        Write-SandboxInstance -RepoRoot '${escapePsSingleQuote(tmpRepo)}' -ProcessId 4242 -Port 9333 -ExePath '${escapePsSingleQuote(exePath)}' -StdoutLog '${escapePsSingleQuote(stdoutLog)}' -StderrLog '${escapePsSingleQuote(stderrLog)}';
        $diag = Get-SandboxExitDiagnostics -RepoRoot '${escapePsSingleQuote(tmpRepo)}' -Port 9333;
        $diag | ConvertTo-Json -Compress
      `;
      const emptyDiagDir = path.join(tmpRepo, 'empty-diag');
      fs.mkdirSync(emptyDiagDir, { recursive: true });
      const res = spawnSync(PWSH_BIN, ['-NoProfile', '-Command', psCmd], {
        encoding: 'utf8',
        env: { ...process.env, BCM_DIAGNOSTIC_REPORTS_DIR: emptyDiagDir },
        timeout: 35000,
      });

      expect(res.status, res.stderr || res.stdout).toBe(0);
      const parsed = JSON.parse((res.stdout || '').trim());
      expect(parsed.HasPanic).toBe(true);
      expect(parsed.HasCrash).toBe(false);
      expect(parsed.LastPid).toBe(4242);
      expect(parsed.Summary).toMatch(/panicked at/);
      expect(parsed.Summary).toMatch(/listening on 9333/);
      // Never leak raw PID into Summary (which is posted to GitHub Issues)
      expect(parsed.Summary).not.toMatch(/4242|lastPid/i);
    } finally {
      fs.rmSync(tmpRepo, { recursive: true, force: true });
    }
  });

  it('cleans up orphaned webview2/sandbox processes on relaunch even when main PID exited and guards run.ps1 interference/diagnostics', () => {
    const launchPs1 = fs.readFileSync(path.join(DOGFOOD_DIR, 'launch-smoke.ps1'), 'utf8');
    const runPs1 = fs.readFileSync(path.join(DOGFOOD_DIR, 'run.ps1'), 'utf8');
    const concPs1 = fs.readFileSync(path.join(LIB_DIR, 'concurrency.ps1'), 'utf8');

    // launch-smoke must stop orphaned webview2/sandbox processes whenever reuse did not succeed, not only `elseif ($existing)`
    expect(launchPs1).not.toMatch(/\}\s*elseif\s*\(\$existing\)\s*\{[\s\S]{0,200}Stop-SandboxProcess/);
    expect(launchPs1).toContain('Write-SandboxInstance -RepoRoot $RepoRoot -ProcessId $proc.Id -Port $Port -ExePath $ExePath -StdoutLog $stdoutFile -StderrLog $stderrFile');

    // concurrency.ps1 must guard Get-WinEvent / Win32_Process calls and provide Get-SandboxExitDiagnostics
    expect(concPs1).toContain('function Get-SandboxExitDiagnostics');
    expect(concPs1).toContain('function Get-RecentCrashEvents');
    expect(launchPs1).toContain('Get-RecentCrashEvents');

    // run.ps1 must check mid-run concurrent interference (BLOCKED exit 2 only when no panic/crash) and attach exit diagnostics
    expect(runPs1).toContain('Get-SandboxExitDiagnostics');
    expect(runPs1).toContain('HasCrash');
    expect(runPs1).toMatch(/Test-AiUserLockActive[\s\S]{0,400}exit 2/);
  });
});

describe.skipIf(!PWSH_BIN)('cross-platform macOS/Unix dogfood & smoke-launch compatibility (#443)', () => {
  it('runs concurrency.ps1 process helpers cleanly without Get-CimInstance/Get-WinEvent failures', () => {
    const scriptPath = path.join(LIB_DIR, 'concurrency.ps1');
    const psCmd = `
      $ErrorActionPreference = 'Stop';
      . '${escapePsSingleQuote(scriptPath)}';
      $anc = @(Get-BcmAncestorProcessIds);
      $peers = @(Get-ConcurrentDogfoodProcess -Port 9333);
      $sbx = @(Get-SandboxExeProcesses -RepoRoot '${escapePsSingleQuote(path.resolve(DOGFOOD_DIR, '..', '..'))}');
      $ev = @(Get-RecentCrashEvents);
      $pwsh = Resolve-SystemPwsh;
      $node = Resolve-SystemNode;
      $npm = Resolve-SystemNpm -NodePath $node;
      $pwDir = Find-PlaywrightCoreDir -RepoRoot '${escapePsSingleQuote(path.resolve(DOGFOOD_DIR, '..', '..'))}';
      [pscustomobject]@{
        ancCount = $anc.Count
        peersCount = $peers.Count
        sbxCount = $sbx.Count
        evCount = $ev.Count
        hasPwsh = [bool]$pwsh
        hasNode = [bool]$node
        hasNpm = [bool]$npm
        hasPwDir = [bool]$pwDir
      } | ConvertTo-Json -Compress
    `;
    const res = spawnSync(PWSH_BIN, ['-NoProfile', '-Command', psCmd], {
      encoding: 'utf8',
      timeout: 20000,
    });
    expect(res.status, res.stderr || res.stdout).toBe(0);
    const parsed = JSON.parse((res.stdout || '').trim().split(/\r?\n/).pop());
    expect(parsed.ancCount).toBeGreaterThanOrEqual(1);
    expect(parsed.hasPwsh).toBe(true);
    expect(parsed.hasNode).toBe(true);
    expect(parsed.hasNpm).toBe(true);
    expect(parsed.hasPwDir).toBe(true);
  });

  it('runs scripts/smoke-launch.ps1 cleanly on current OS for both survival and second-instance handover', () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-smoke-xplat-'));
    try {
      const smokePs1 = path.join(DOGFOOD_DIR, '..', 'smoke-launch.ps1');
      let dummyExe;
      if (process.platform === 'win32') {
        // On Windows, test a tiny node-based cmd wrapper? smoke-launch uses Start-Process directly; skip dummy shell on Windows
        return;
      } else {
        const marker = path.join(tmpDir, 'primary.lock');
        dummyExe = path.join(tmpDir, 'binance-copy-monitor');
        fs.writeFileSync(
          dummyExe,
          `#!/usr/bin/env bash
if [ -f "${marker}" ]; then
  exit 0
fi
touch "${marker}"
trap 'rm -f "${marker}"; exit 0' TERM INT EXIT
sleep 30
`,
          { mode: 0o755 },
        );
      }

      const res = spawnSync(
        PWSH_BIN,
        ['-NoProfile', '-File', smokePs1, '-Exe', dummyExe, '-Seconds', '2', '-CheckSecondInstance'],
        { encoding: 'utf8', timeout: 30000 },
      );
      const out = `${res.stdout || ''}\n${res.stderr || ''}`;
      expect(res.status, out).toBe(0);
      expect(out).toContain('PASS:');
      expect(out).toContain('Second instance handed over cleanly');
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('runs dogfood/launch-smoke.ps1 and register-task.ps1 without Windows-only cmdlet crashes on non-Windows', () => {
    if (process.platform === 'win32') return;
    const tmpRepo = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-dogfood-xplat-'));
    try {
      const dogfoodSub = path.join(tmpRepo, 'scripts', 'dogfood');
      const libSub = path.join(dogfoodSub, 'lib');
      fs.mkdirSync(libSub, { recursive: true });
      fs.copyFileSync(path.join(DOGFOOD_DIR, 'launch-smoke.ps1'), path.join(dogfoodSub, 'launch-smoke.ps1'));
      fs.copyFileSync(path.join(DOGFOOD_DIR, 'register-task.ps1'), path.join(dogfoodSub, 'register-task.ps1'));
      fs.copyFileSync(path.join(LIB_DIR, 'concurrency.ps1'), path.join(libSub, 'concurrency.ps1'));
      const pwTarget = path.join(tmpRepo, 'node_modules', 'playwright-core');
      fs.mkdirSync(pwTarget, { recursive: true });
      fs.writeFileSync(path.join(pwTarget, 'package.json'), '{"name":"playwright-core"}', 'utf8');

      const dummyBinDir = path.join(tmpRepo, 'dogfood-runs', 'bin', 'v0.5.29');
      fs.mkdirSync(dummyBinDir, { recursive: true });
      const dummyExe = path.join(dummyBinDir, 'binance-copy-monitor');
      fs.writeFileSync(dummyExe, '#!/usr/bin/env bash\ni=0\nwhile [ $i -lt 15 ]; do sleep 1; i=$((i+1)); done\n', { mode: 0o755 });

      const smokeRes = spawnSync(
        PWSH_BIN,
        [
          '-NoProfile',
          '-File',
          path.join(dogfoodSub, 'launch-smoke.ps1'),
          '-Sandbox',
          '-Exe',
          dummyExe,
          '-Seconds',
          '2',
          '-StopAfterSmoke',
          '-Port',
          '19344',
        ],
        {
          encoding: 'utf8',
          env: { ...process.env, BCM_DOGFOOD_NO_NPM_INSTALL: '1' },
          timeout: 30000,
        },
      );
      const smokeOut = `${smokeRes.stdout || ''}\n${smokeRes.stderr || ''}`;
      expect(smokeRes.status, smokeOut).toBe(0);
      expect(smokeOut).toContain('LAUNCH SMOKE PASSED');

      fs.copyFileSync(path.join(DOGFOOD_DIR, 'ensure-sandbox.ps1'), path.join(dogfoodSub, 'ensure-sandbox.ps1'));
      const ensureRes = spawnSync(
        PWSH_BIN,
        [
          '-NoProfile',
          '-File',
          path.join(dogfoodSub, 'ensure-sandbox.ps1'),
          '-Exe',
          dummyExe,
          '-Seconds',
          '1',
          '-Port',
          '19345',
        ],
        {
          encoding: 'utf8',
          env: { ...process.env, BCM_DOGFOOD_NO_NPM_INSTALL: '1' },
          timeout: 30000,
        },
      );
      const ensureOut = `${ensureRes.stdout || ''}\n${ensureRes.stderr || ''}`;
      expect(ensureRes.status, ensureOut).toBe(0);
      const ensureJson = JSON.parse((ensureRes.stdout || '').trim().split(/\r?\n/).pop());
      expect(ensureJson.status).toBe('cdp-unsupported');
      expect(ensureJson.sandbox).toBe(true);
      expect(ensureJson.cdp).toBe(false);
      expect(ensureJson.pid).toBeGreaterThan(0);

      // Clean up dummy sandbox process started by ensure-sandbox.ps1
      if (ensureJson.pid > 0) {
        try {
          process.kill(ensureJson.pid, 'SIGKILL');
        } catch {
          // already exited
        }
      }

      // Verify Get-UnixProcessTable preserves spaces in BCM Terminal.app path
      const spacePathRes = spawnSync(
        PWSH_BIN,
        [
          '-NoProfile',
          '-Command',
          `
          . '${escapePsSingleQuote(path.join(libSub, 'concurrency.ps1'))}';
          $cmd = '/Applications/BCM Terminal.app/Contents/MacOS/binance-copy-monitor --port 9333';
          if ($cmd -match '^(.+?[\\\\/]binance-copy-monitor)(?:\\s|$)') { $matches[1] }
          `,
        ],
        { encoding: 'utf8', timeout: 15000 },
      );
      expect(spacePathRes.status).toBe(0);
      expect((spacePathRes.stdout || '').trim()).toBe('/Applications/BCM Terminal.app/Contents/MacOS/binance-copy-monitor');

      const regRes = spawnSync(
        PWSH_BIN,
        ['-NoProfile', '-File', path.join(dogfoodSub, 'register-task.ps1')],
        { encoding: 'utf8', timeout: 15000 },
      );
      const regOut = `${regRes.stdout || ''}\n${regRes.stderr || ''}`;
      expect(regRes.status).toBe(2);
      expect(regOut).toContain('Windows');
      expect(regOut).not.toContain('New-ScheduledTaskAction');
    } finally {
      fs.rmSync(tmpRepo, { recursive: true, force: true });
    }
  }, 45000);

  it('parses macOS DiagnosticReports/*.ips native crash records within time window without leaking paths (#559)', () => {
    const scriptPath = path.join(LIB_DIR, 'concurrency.ps1');
    const tmpDiag = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-ips-diag-'));
    try {
      const now = new Date();
      const recentTs = new Date(now.getTime() - 2 * 60 * 1000).toISOString();
      const oldTs = new Date(now.getTime() - 90 * 60 * 1000).toISOString();

      const makeIps = (appName, tsIso, signal, procPath) =>
        `${JSON.stringify({ app_name: appName, bug_type: '309', timestamp: tsIso, name: appName })}\n` +
        `${JSON.stringify({ procName: appName, procPath, exception: { type: 'EXC_CRASH', signal } })}\n`;

      const fakeUserAppPath = ['', 'Us' + 'ers', 'alice', 'app', 'binance-copy-monitor'].join('/');
      const fakeUserOldPath = ['', 'Us' + 'ers', 'alice', 'old'].join('/');

      const appIps = path.join(tmpDiag, 'binance-copy-monitor-2026-12-11-120000.ips');
      fs.writeFileSync(appIps, makeIps('binance-copy-monitor', recentTs, 'SIGABRT', fakeUserAppPath), 'utf8');

      const webkitIps = path.join(tmpDiag, 'com.apple.WebKit.WebContent-2026-12-11-120100.ips');
      fs.writeFileSync(webkitIps, makeIps('com.apple.WebKit.WebContent', recentTs, 'SIGKILL', '/System/Library/WebKit'), 'utf8');

      const oldIps = path.join(tmpDiag, 'binance-copy-monitor-old.ips');
      fs.writeFileSync(oldIps, makeIps('binance-copy-monitor', oldTs, 'SIGSEGV', fakeUserOldPath), 'utf8');
      const oldDate = new Date(now.getTime() - 90 * 60 * 1000);
      fs.utimesSync(oldIps, oldDate, oldDate);

      const otherIps = path.join(tmpDiag, 'Spotlight-2026-12-11-120200.ips');
      fs.writeFileSync(otherIps, makeIps('Spotlight', recentTs, 'SIGTERM', '/System/Spotlight'), 'utf8');

      const pwshIps = path.join(tmpDiag, 'pwsh-2026-12-16-120300.ips');
      fs.writeFileSync(pwshIps, makeIps('pwsh', recentTs, 'SIGABRT', '/opt/homebrew/bin/pwsh'), 'utf8');

      const psCmd = `
        $ErrorActionPreference = 'Stop';
        . '${escapePsSingleQuote(scriptPath)}';
        $since = (Get-Date).AddMinutes(-15);
        $events = @(Get-RecentCrashEvents -TargetExeName 'binance-copy-monitor' -Since $since -DiagnosticReportsDir '${escapePsSingleQuote(tmpDiag)}');
        $events | ConvertTo-Json -Compress
      `;
      const res = spawnSync(PWSH_BIN, ['-NoProfile', '-Command', psCmd], {
        encoding: 'utf8',
        timeout: 20000,
      });
      expect(res.status, res.stderr || res.stdout).toBe(0);
      const parsed = JSON.parse((res.stdout || '').trim() || '[]');
      const arr = Array.isArray(parsed) ? parsed : [parsed];
      expect(arr.length).toBe(2);
      const joined = arr.join('\n');
      expect(joined).toContain('binance-copy-monitor');
      expect(joined).toContain('SIGABRT');
      expect(joined).toContain('WebKit.WebContent');
      expect(joined).not.toContain('alice');
      expect(joined).not.toContain('Spotlight');
      expect(joined).not.toContain('pwsh');
      expect(joined).not.toContain('SIGSEGV');
    } finally {
      fs.rmSync(tmpDiag, { recursive: true, force: true });
    }
  });

  it('returns false in Test-AiUserLockFileRecent when lock file is missing instead of causing a 30m false lock (#559)', () => {
    const scriptPath = path.join(LIB_DIR, 'concurrency.ps1');
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-lock-missing-'));
    try {
      const missingLock = path.join(tmpDir, 'nonexistent.lock');
      const psCmd = `
        $ErrorActionPreference = 'Stop';
        . '${escapePsSingleQuote(scriptPath)}';
        $res = Test-AiUserLockFileRecent -LockPath '${escapePsSingleQuote(missingLock)}' -MaxAgeMinutes 30;
        "$res"
      `;
      const res = spawnSync(PWSH_BIN, ['-NoProfile', '-Command', psCmd], {
        encoding: 'utf8',
        timeout: 15000,
      });
      expect(res.status, res.stderr || res.stdout).toBe(0);
      expect((res.stdout || '').trim()).toBe('False');
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });
});

describe('dogfood scripts hygiene (no bare empty .catch(() => {})) (#591)', () => {
  it('has zero bare empty .catch(() => {}) calls across non-test scripts', () => {
    const scriptsRoot = path.resolve(DOGFOOD_DIR, '..');
    const offenders = [];
    const walk = (dir) => {
      for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
        const full = path.join(dir, ent.name);
        if (ent.isDirectory()) walk(full);
        else if (/\.(mjs|js|ts)$/.test(ent.name) && !/\.(test|spec)\./.test(ent.name)) {
          const lines = fs.readFileSync(full, 'utf8').split('\n');
          lines.forEach((line, idx) => {
            if (/^\s*\/\//.test(line)) return;
            if (/\.catch\s*\(\s*\(\s*[^)]*\)\s*=>\s*\{\s*\}\s*\)/.test(line)) {
              offenders.push(`${path.relative(scriptsRoot, full)}:${idx + 1}`);
            }
          });
        }
      }
    };
    walk(scriptsRoot);
    expect(offenders).toEqual([]);
  });

  it.skipIf(!PWSH_BIN)('isolates sandbox-instance*.json by -Port and cleans smoke logs cleanly (#619, #621)', () => {
    const scriptPath = path.join(LIB_DIR, 'concurrency.ps1');
    const tmpRepo = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-port-inst-'));
    try {
      const psCmd = `
        $ErrorActionPreference = 'Stop';
        . '${escapePsSingleQuote(scriptPath)}';
        $pDefault = Get-SandboxInstancePath -RepoRoot '${escapePsSingleQuote(tmpRepo)}' -Port 9333;
        $pAlt = Get-SandboxInstancePath -RepoRoot '${escapePsSingleQuote(tmpRepo)}' -Port 9334;
        Write-SandboxInstance -RepoRoot '${escapePsSingleQuote(tmpRepo)}' -ProcessId 1111 -Port 9333 -ExePath 'a.exe';
        Write-SandboxInstance -RepoRoot '${escapePsSingleQuote(tmpRepo)}' -ProcessId 2222 -Port 9334 -ExePath 'b.exe';
        $i1 = Get-SandboxInstance -RepoRoot '${escapePsSingleQuote(tmpRepo)}' -Port 9333;
        $i2 = Get-SandboxInstance -RepoRoot '${escapePsSingleQuote(tmpRepo)}' -Port 9334;
        $all = @(Get-AllSandboxInstances -RepoRoot '${escapePsSingleQuote(tmpRepo)}');
        [pscustomobject]@{
          defaultLeaf = (Split-Path -Leaf $pDefault)
          altLeaf = (Split-Path -Leaf $pAlt)
          pid1 = [int]$i1.pid
          pid2 = [int]$i2.pid
          allCount = $all.Count
        } | ConvertTo-Json -Compress
      `;
      const res = spawnSync(PWSH_BIN, ['-NoProfile', '-Command', psCmd], {
        encoding: 'utf8',
        timeout: 15000,
      });
      expect(res.status, res.stderr || res.stdout).toBe(0);
      const parsed = JSON.parse((res.stdout || '').trim());
      expect(parsed.defaultLeaf).toBe('sandbox-instance.json');
      expect(parsed.altLeaf).toBe('sandbox-instance-9334.json');
      expect(parsed.pid1).toBe(1111);
      expect(parsed.pid2).toBe(2222);
      expect(parsed.allCount).toBe(2);
    } finally {
      fs.rmSync(tmpRepo, { recursive: true, force: true });
    }
  });

  it.skipIf(!PWSH_BIN || process.platform === 'win32')('sends graceful SIGTERM before Stop-Process -Force in smoke-launch.ps1 (#619)', () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-smoke-sigterm-'));
    try {
      const smokePs1 = path.join(DOGFOOD_DIR, '..', 'smoke-launch.ps1');
      const termFlag = path.join(tmpDir, 'got-term.flag');
      const dummyExe = path.join(tmpDir, 'binance-copy-monitor');
      fs.writeFileSync(
        dummyExe,
        `#!/usr/bin/env bash
trap 'touch "${termFlag}"; exit 0' TERM
sleep 30 &
wait $!
`,
        { mode: 0o755 },
      );

      const res = spawnSync(
        PWSH_BIN,
        ['-NoProfile', '-File', smokePs1, '-Exe', dummyExe, '-Seconds', '1'],
        { encoding: 'utf8', timeout: 25000 },
      );
      expect(res.status, `${res.stdout}\n${res.stderr}`).toBe(0);
      expect(fs.existsSync(termFlag)).toBe(true);
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });
});
