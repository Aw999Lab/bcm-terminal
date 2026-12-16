import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

function extractRunBlocks(ymlText) {
  const lines = ymlText.replace(/\r\n/g, '\n').split('\n');
  const blocks = [];
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    const match = line.match(/^(\s*)(?:-\s+)?run:\s*(.*)$/);
    if (!match) continue;
    const baseIndent = match[1].length + (line.includes('- run:') ? 2 : 0);
    const inlineVal = match[2].trim();
    if (inlineVal && !/^[|>][+-]?$/.test(inlineVal)) {
      blocks.push({ line: i + 1, content: inlineVal });
      continue;
    }
    const body = [];
    for (let j = i + 1; j < lines.length; j += 1) {
      const next = lines[j];
      if (!next.trim()) {
        body.push('');
        continue;
      }
      const nextIndent = next.match(/^(\s*)/)[1].length;
      if (nextIndent <= baseIndent) break;
      body.push(next);
      i = j;
    }
    blocks.push({ line: i + 1, content: body.join('\n') });
  }
  return blocks;
}

describe('CI & Release workflow safety invariants (Issue #237)', () => {
  it('enforces persistent Android signing, default-profile smoke-launch, and Chinese release notes in release.yml', () => {
    const releaseYml = fs
      .readFileSync(path.join(REPO_ROOT, '.github', 'workflows', 'release.yml'), 'utf8')
      .replace(/\r\n/g, '\n');

    expect(releaseYml).toContain('ANDROID_KEYSTORE_BASE64: ${{ secrets.ANDROID_KEYSTORE_BASE64 }}');
    expect(releaseYml).toContain('ANDROID_KEYSTORE_PASS: ${{ secrets.ANDROID_KEYSTORE_PASS }}');
    expect(releaseYml).toContain('scripts/sign-android-apk.sh');
    expect(releaseYml).not.toMatch(/^\s*keytool -genkeypair/m);
    expect(releaseYml).toContain("startsWith(github.ref, 'refs/tags/v')");
    expect(releaseYml).toContain('~/.gradle/caches');
    expect(releaseYml).toContain('~/.gradle/wrapper');

    expect(releaseYml).toContain(
      './scripts/smoke-launch.ps1 -Exe "dist-release/BinanceCopyMonitor-v2-windows-amd64.exe" -Seconds 15 -CheckSecondInstance\n          if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }',
    );
    expect(releaseYml).not.toContain('-CdpBestEffort');
    expect(releaseYml).toContain('-Seconds 20 -StopAfterSmoke -Port 9334');
    expect(releaseYml).toContain('-Seconds 20 -StopAfterSmoke -Port 9335');
    expect(releaseYml).toContain('$null -eq $setup');

    const launchSmokePs1 = fs.readFileSync(
      path.join(REPO_ROOT, 'scripts', 'dogfood', 'launch-smoke.ps1'),
      'utf8',
    );
    expect(launchSmokePs1).toContain('GITHUB_ACTIONS');
    expect(launchSmokePs1).toContain('HKLM:\\SOFTWARE\\Policies\\Microsoft\\Edge\\WebView2\\AdditionalBrowserArguments');
    expect(launchSmokePs1).toContain('HKLM:\\SOFTWARE\\Policies\\Microsoft\\Edge\\WebView2\\UserDataFolder');
    expect(releaseYml).not.toMatch(/codesign[^\n]*\|\|\s*true/);
    const codesignIdx = releaseYml.indexOf('codesign --force --deep --sign -');
    const hdiutilIdx = releaseYml.indexOf('hdiutil create');
    const signerIdx = releaseYml.indexOf('tauri signer sign');
    expect(codesignIdx).toBeGreaterThan(-1);
    expect(hdiutilIdx).toBeGreaterThan(codesignIdx);
    expect(signerIdx).toBeGreaterThan(codesignIdx);

    expect(releaseYml).toContain('publish-release:');
    expect(releaseYml).toContain('needs: [build-windows, build-macos, build-linux, build-android]');
    expect(releaseYml).toContain('build-frontend:');
    expect(releaseYml).toContain('pattern: assets-*');
    expect(releaseYml).not.toContain('generate_release_notes: true');
    expect(releaseYml).toContain('scripts/generate-release-notes.mjs');
    expect(releaseYml).toMatch(/scripts\/generate-release-notes\.mjs[^\n]*--strict-zh/);
    expect(releaseYml).toContain('--title-out release-title.txt');
    expect(releaseYml).toContain('scripts/collect-release-issues.mjs');
    expect(releaseYml).toContain('--summary-out');
    expect(releaseYml).toContain('--notes-file');
    const genNotesIdx = releaseYml.indexOf('scripts/generate-release-notes.mjs');
    const genManifestIdx = releaseYml.indexOf('scripts/generate-updater-manifest.mjs');
    expect(genNotesIdx).toBeGreaterThan(-1);
    expect(genManifestIdx).toBeGreaterThan(genNotesIdx);
    expect(releaseYml).toContain('--title-file release-title.txt');
    expect(releaseYml).toContain('--notes-file release-notes.md');
    expect(releaseYml).toContain('fetch-depth: 0');
    expect(releaseYml).toContain('node scripts/publish-release.mjs');
    expect(releaseYml).toContain('--assets-dir release-assets');
    expect(releaseYml).toMatch(
      /publish-release:\n[\s\S]*?\n\s+permissions:\n\s+contents:\s*write\n\s+issues:\s*write\b/,
    );
    expect(releaseYml).toContain('Check Existing Draft Release Conflict');
    expect(releaseYml).toContain('gh api --paginate --slurp');
    expect(releaseYml).not.toContain('"$RELEASES_JSON"');
    expect(releaseYml).toContain('--close-shipped');
    expect(releaseYml).toMatch(
      /Close Shipped Issues for Stable Release[\s\S]{0,200}github\.event_name != 'workflow_dispatch'/,
    );

    expect(releaseYml).toContain('scripts/configure-gradle-network.sh');
    expect(releaseYml).toContain('scripts/configure-android-env.sh');
    const androidEnvSh = fs.readFileSync(path.join(REPO_ROOT, 'scripts', 'configure-android-env.sh'), 'utf8');
    expect(androidEnvSh).toMatch(/sdkmanager[\s\S]{0,200}--install[\s\S]{0,300}attempt/);
    expect(androidEnvSh).toContain('platforms;android-36');
    expect(androidEnvSh).toContain('build-tools;36.0.0');
    expect(androidEnvSh).toContain('CC_aarch64_linux_android');
    expect(releaseYml).toMatch(/for attempt in 1 2 3;[\s\S]{0,200}tauri android init[^\n]*-c "\$CFG_JSON"/);
    expect(releaseYml).not.toMatch(/collect-release-issues\.mjs[^\n]*\|\|\s*true/);
  });

  it('skips redundant Rust builds on docs-only commits while gating Linux amd64+arm64 and Android aarch64 in ci.yml', () => {
    const ciYml = fs.readFileSync(
      path.join(REPO_ROOT, '.github', 'workflows', 'ci.yml'),
      'utf8',
    );

    expect(ciYml).toContain('detect-changes:');
    expect(ciYml).not.toContain('docs_only:');
    expect(ciYml).toContain('concurrency:');
    expect(ciYml).toContain("group: ${{ github.workflow }}-${{ github.ref == 'refs/heads/main' && github.run_id || github.ref }}");
    expect(ciYml).toContain("cancel-in-progress: ${{ github.ref != 'refs/heads/main' }}");
    expect(ciYml).toContain('scripts/ci-path-filter.mjs');
    const verifyPrivacyBlock = ciYml.match(/verify-privacy:[\s\S]*?(?=\n\s{2}verify-frontend:)/)?.[0] || '';
    expect(verifyPrivacyBlock).toContain('fetch-depth: 0');
    expect(verifyPrivacyBlock).toContain('scripts/generate-release-notes.mjs --check-zh');
    expect(verifyPrivacyBlock).toContain('node scripts/check-invariants.mjs');
    expect(verifyPrivacyBlock).toContain('node scripts/dogfood/lib/redact.test.mjs');
    const verifyFeBlock = ciYml.match(/verify-frontend:[\s\S]*?(?=\n\s{2}verify-windows)/)?.[0] || '';
    expect(verifyFeBlock).not.toContain('node scripts/check-invariants.mjs');
    expect(verifyFeBlock).not.toContain('node scripts/dogfood/lib/redact.test.mjs');
    expect(ciYml).toContain('verify-windows-scripts:');
    expect(ciYml).toContain("needs.detect-changes.outputs.run_windows_scripts == 'true'");
    expect(ciYml).toContain("needs.detect-changes.outputs.run_rust == 'true'");

    const verifyLinuxBlock = ciYml.match(/verify-linux:[\s\S]*?(?=\n\s{2}verify-macos:)/)?.[0] || '';
    expect(verifyLinuxBlock).toContain('ubuntu-22.04');
    expect(verifyLinuxBlock).toContain('ubuntu-22.04-arm');
    expect(verifyLinuxBlock).toContain('arch: arm64');
    expect(verifyLinuxBlock).toMatch(/^\s+needs:\s*detect-changes\b/m);
    expect(verifyLinuxBlock).not.toContain('npm ci');

    const verifyMacosBlock = ciYml.match(/verify-macos:[\s\S]*?(?=\n\s{2}verify-android:)/)?.[0] || '';
    expect(verifyMacosBlock).not.toContain('ci-linux');
    expect(verifyMacosBlock).not.toContain('matrix.arch');
    expect(verifyMacosBlock).toMatch(/^\s+needs:\s*detect-changes\b/m);
    expect(verifyMacosBlock).not.toContain('npm ci');

    const releaseYml = fs
      .readFileSync(path.join(REPO_ROOT, '.github', 'workflows', 'release.yml'), 'utf8')
      .replace(/\r\n/g, '\n');
    const releaseMacosBlock = releaseYml.match(/build-macos:[\s\S]*?(?=\n\s{2}build-linux:)/)?.[0] || '';
    expect(releaseMacosBlock).toContain('runs-on: ${{ matrix.os }}');
    expect(releaseMacosBlock).toMatch(/arch:\s*arm64[\s\S]*?target:\s*aarch64-apple-darwin[\s\S]*?os:\s*macos-latest/);
    expect(releaseMacosBlock).toMatch(/arch:\s*amd64[\s\S]*?target:\s*x86_64-apple-darwin[\s\S]*?os:\s*macos-15-intel/);

    expect(ciYml).toContain('verify-android:');
    expect(ciYml).toContain('aarch64-linux-android');
    const verifyAndroidBlock = ciYml.match(/verify-android:[\s\S]*$/)?.[0] || '';
    expect(verifyAndroidBlock).toContain('scripts/configure-android-env.sh');
    expect(verifyAndroidBlock).toContain('scripts/install-tauri-cli.mjs');
    expect(verifyAndroidBlock).not.toContain('cargo check --manifest-path src-tauri/Cargo.toml --target aarch64-linux-android');
    expect(verifyAndroidBlock).toContain(
      'cargo clippy --manifest-path src-tauri/Cargo.toml --target aarch64-linux-android --workspace --lib -- -D warnings',
    );
    expect(ciYml).toContain('scripts/configure-gradle-network.sh');
    expect(ciYml).toMatch(/for attempt in 1 2 3;[\s\S]{0,200}tauri android init/);
    expect(ciYml).toMatch(/verify-android:[\s\S]*?\n\s+needs:\s*detect-changes\b/);
    expect(ciYml).toMatch(/verify-android:[\s\S]*?\n\s+timeout-minutes:\s*\d+/);
    const verifyWinBlock = ciYml.match(/verify-windows:[\s\S]*?(?=\n\s{2}verify-linux:)/)?.[0] || '';
    expect(verifyWinBlock).toContain('x86_64-pc-windows-msvc');
    expect(verifyWinBlock).toContain('aarch64-pc-windows-msvc');
    expect(verifyWinBlock).toContain(
      'cargo clippy --manifest-path src-tauri/Cargo.toml --target $env:RUST_TARGET --workspace --all-targets -- -D warnings',
    );
    expect(ciYml.match(/src-tauri\/crates\/\*\/bindings/g) || []).toHaveLength(3);
  });

  it('configures Gradle network resilience timeouts, retries, worker cap, and Maven fallback mirror', async () => {
    const scriptPath = path.join(REPO_ROOT, 'scripts', 'configure-gradle-network.sh');
    const scriptText = fs.readFileSync(scriptPath, 'utf8');
    expect(scriptText).toContain('org.gradle.internal.http.connectionTimeout=60000');
    expect(scriptText).toContain('org.gradle.internal.http.socketTimeout=180000');
    expect(scriptText).toContain('org.gradle.internal.repository.max.retries=5');
    expect(scriptText).toContain('org.gradle.workers.max=4');
    expect(scriptText).toContain('maven-central.storage-download.googleapis.com/maven2/');

    if (process.platform !== 'win32') {
      const os = await import('node:os');
      const { execFileSync } = await import('node:child_process');
      const tmpHome = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-gradle-resilience-'));
      try {
        execFileSync('bash', [scriptPath], {
          env: { ...process.env, HOME: tmpHome, GRADLE_USER_HOME: path.join(tmpHome, '.gradle') },
          stdio: 'pipe',
        });
        execFileSync('bash', [scriptPath], {
          env: { ...process.env, HOME: tmpHome, GRADLE_USER_HOME: path.join(tmpHome, '.gradle') },
          stdio: 'pipe',
        });
        const props = fs.readFileSync(path.join(tmpHome, '.gradle', 'gradle.properties'), 'utf8');
        const initScript = fs.readFileSync(
          path.join(tmpHome, '.gradle', 'init.d', 'network-resilience.gradle'),
          'utf8',
        );
        expect(props.match(/BEGIN BCM GRADLE NETWORK RESILIENCE/g)).toHaveLength(1);
        expect(props).toContain('systemProp.org.gradle.internal.repository.max.retries=5');
        expect(initScript).toContain('gradlePluginPortal()');
        expect(initScript).toContain('GoogleMavenCentralMirror');
      } finally {
        fs.rmSync(tmpHome, { recursive: true, force: true });
      }
    }
  });

  it('keeps package/Cargo/tauri metadata versions, BCM Terminal branding, and compatibility docs in sync (Issue #263)', async () => {
    const pkg = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, 'package.json'), 'utf8'));
    const pkgLock = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, 'package-lock.json'), 'utf8'));
    const cargoToml = fs.readFileSync(path.join(REPO_ROOT, 'src-tauri', 'Cargo.toml'), 'utf8');
    const tauriConf = JSON.parse(
      fs.readFileSync(path.join(REPO_ROOT, 'src-tauri', 'crates', 'bcm-app', 'tauri.conf.json'), 'utf8'),
    );
    const indexHtml = fs.readFileSync(path.join(REPO_ROOT, 'index.html'), 'utf8');
    const readme = fs.readFileSync(path.join(REPO_ROOT, 'README.md'), 'utf8');
    const subsystemsReadme = fs.readFileSync(
      path.join(REPO_ROOT, 'docs', 'subsystems', 'README.md'),
      'utf8',
    );

    const workspaceVersionMatch = cargoToml.match(/^\[workspace\.package\](?:(?!^\[)[\s\S])*?^\s*version\s*=\s*"([^"]+)"/m);
    expect(workspaceVersionMatch).not.toBeNull();
    const cargoVersion = workspaceVersionMatch[1];

    expect(pkg.version).not.toBe('0.1.0');
    expect(pkg.version).not.toBe('0.5.16');
    expect(pkg.version).toBe(cargoVersion);
    expect(pkgLock.version).toBe(cargoVersion);
    expect(pkgLock.packages?.['']?.version).toBe(cargoVersion);
    expect(tauriConf.version).toBe(cargoVersion);

    const cargoLock = fs.readFileSync(path.join(REPO_ROOT, 'src-tauri', 'Cargo.lock'), 'utf8');
    for (const crateName of [
      'bcm-core',
      'bcm-anomaly',
      'bcm-storage',
      'bcm-binance',
      'bcm-notify',
      'bcm-strategy',
      'bcm-app',
      'tauri-plugin-bcm-android',
    ]) {
      const lockMatch = cargoLock.match(
        new RegExp(`\\[\\[package\\]\\]\\s+name = "${crateName}"\\s+version = "([^"]+)"`),
      );
      expect(lockMatch?.[1], `Cargo.lock ${crateName} version mismatch`).toBe(cargoVersion);
    }

    const { compareSemver, verifyReleaseManifestVersions, verifyTagNotLowerThanLatest } = await import(
      './verify-release-version.mjs'
    );
    expect(verifyReleaseManifestVersions(REPO_ROOT, cargoVersion)).toBe(cargoVersion);
    expect(compareSemver('0.5.30', '0.5.31')).toBeLessThan(0);
    expect(compareSemver('0.5.31', '0.5.31')).toBe(0);
    expect(compareSemver('0.5.32', '0.5.31')).toBeGreaterThan(0);

    const { execFileSync } = await import('node:child_process');
    const os = await import('node:os');
    const tmpGitRepo = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-ver-tag-'));
    try {
      const gitEnv = {
        ...process.env,
        GIT_AUTHOR_NAME: 'Test',
        GIT_AUTHOR_EMAIL: 'test@example.com',
        GIT_COMMITTER_NAME: 'Test',
        GIT_COMMITTER_EMAIL: 'test@example.com',
      };
      execFileSync('git', ['init'], { cwd: tmpGitRepo, env: gitEnv, stdio: 'pipe' });
      fs.writeFileSync(path.join(tmpGitRepo, 'README.md'), 'test\n', 'utf8');
      execFileSync('git', ['add', 'README.md'], { cwd: tmpGitRepo, env: gitEnv, stdio: 'pipe' });
      execFileSync('git', ['commit', '-m', 'init'], { cwd: tmpGitRepo, env: gitEnv, stdio: 'pipe' });
      execFileSync('git', ['tag', 'v0.5.31'], { cwd: tmpGitRepo, env: gitEnv, stdio: 'pipe' });

      expect(() => verifyTagNotLowerThanLatest(tmpGitRepo, '0.5.30')).toThrow(/lower than latest/i);
      expect(verifyTagNotLowerThanLatest(tmpGitRepo, '0.5.31')).toBe('0.5.31');
      expect(verifyTagNotLowerThanLatest(tmpGitRepo, '0.5.32')).toBe('0.5.32');
    } finally {
      fs.rmSync(tmpGitRepo, { recursive: true, force: true });
    }

    const signScript = fs.readFileSync(path.join(REPO_ROOT, 'scripts', 'sign-android-apk.sh'), 'utf8');
    expect(signScript).toContain('REQUIRE_ANDROID_KEYSTORE');
    expect(signScript).toContain('CN=BCM Terminal');
    expect(signScript).not.toContain('CN=BinanceCopyMonitor');

    const { PLATFORM_TARGETS } = await import('./generate-updater-manifest.mjs');
    const releaseYml = fs.readFileSync(path.join(REPO_ROOT, '.github', 'workflows', 'release.yml'), 'utf8');
    const releaseYmlCheckMatches = releaseYml.match(/scripts\/verify-release-version\.mjs/g) || [];
    expect(releaseYmlCheckMatches.length).toBeGreaterThanOrEqual(4);
    for (const target of PLATFORM_TARGETS) {
      const normalized = target.asset
        .replace('windows-amd64', 'windows-$($env:TARGET_ARCH)')
        .replace('windows-arm64', 'windows-$($env:TARGET_ARCH)')
        .replace('darwin-arm64', 'darwin-$TARGET_ARCH')
        .replace('darwin-amd64', 'darwin-$TARGET_ARCH');
      expect(releaseYml).toContain(normalized);
    }

    expect(tauriConf.productName).toBe('BCM Terminal');
    expect(tauriConf.bundle?.copyright).toBe('Copyright (c) 2026 BCM Terminal Contributors');
    expect(tauriConf.app?.windows?.[0]?.title).toBe('BCM Terminal');
    expect(tauriConf.identifier).toBe('com.bcm.terminal');
    expect(indexHtml).toContain('<title>BCM Terminal</title>');

    const hooksRel = tauriConf.bundle?.windows?.nsis?.installerHooks;
    expect(hooksRel).toBeTruthy();
    const hooksPath = path.join(REPO_ROOT, 'src-tauri', 'crates', 'bcm-app', hooksRel);
    expect(fs.existsSync(hooksPath)).toBe(true);
    const hooksContent = fs.readFileSync(hooksPath, 'utf8');
    expect(hooksContent).toContain('Software\\bcm\\Binance');
    expect(hooksContent).not.toContain('BUNDLEID');

    expect(readme).toContain('.apk.idsig');
    expect(readme).toContain('BinanceCopyMonitor-v2-');
    expect(subsystemsReadme).toContain('.apk.idsig');
    expect(subsystemsReadme).toContain('com.bcm.terminal');
  });
});

describe('CI & Release workflow security hardening (Issue #270)', () => {
  const workflowFiles = ['ci.yml', 'release.yml'];

  it('never interpolates ${{ ... }} expressions directly inside run: blocks', () => {
    for (const file of workflowFiles) {
      const yml = fs.readFileSync(path.join(REPO_ROOT, '.github', 'workflows', file), 'utf8');
      const runBlocks = extractRunBlocks(yml);
      expect(runBlocks.length).toBeGreaterThan(0);
      for (const blk of runBlocks) {
        expect(blk.content, `${file} line ${blk.line} contains inline \${{ }}`).not.toMatch(/\$\{\{/);
      }
    }
  });

  it('pins all third-party GitHub Actions to full 40-char commit SHAs', () => {
    for (const file of workflowFiles) {
      const yml = fs.readFileSync(path.join(REPO_ROOT, '.github', 'workflows', file), 'utf8');
      const usesMatches = [...yml.matchAll(/^\s*(?:-\s+)?uses:\s*([^\s#]+)/gm)];
      expect(usesMatches.length).toBeGreaterThan(0);
      for (const m of usesMatches) {
        expect(m[1], `${file} uses unpinned action ${m[1]}`).toMatch(
          /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+@[0-9a-f]{40}$/,
        );
      }
      const toolchainBlocks = yml.match(/uses:\s*dtolnay\/rust-toolchain@[0-9a-f]{40}[\s\S]{0,120}/g) || [];
      expect(toolchainBlocks.length).toBeGreaterThan(0);
      for (const blk of toolchainBlocks) {
        expect(blk, `${file} dtolnay/rust-toolchain step must set toolchain: stable`).toMatch(/toolchain:\s*stable\b/);
      }
    }
  });

  it('scopes release.yml top-level permissions to contents: read and grants contents: write only to publish-release', () => {
    const releaseYml = fs
      .readFileSync(path.join(REPO_ROOT, '.github', 'workflows', 'release.yml'), 'utf8')
      .replace(/\r\n/g, '\n');

    expect(releaseYml).toMatch(/^permissions:\n\s+contents:\s*read\b/m);
    expect(releaseYml).not.toMatch(/^permissions:\n\s+contents:\s*write\b/m);
    expect(releaseYml).toMatch(
      /publish-release:\n[\s\S]*?\n\s+permissions:\n\s+contents:\s*write\b/,
    );
  });

  it('strictly validates release tag format in release.yml', () => {
    const releaseYml = fs
      .readFileSync(path.join(REPO_ROOT, '.github', 'workflows', 'release.yml'), 'utf8')
      .replace(/\r\n/g, '\n');

    expect(releaseYml).toContain('^v\\d+\\.\\d+\\.\\d+$');
    const bashRegexMatches = releaseYml.match(/\^v\[0-9\]\+\\\.\[0-9\]\+\\\.\[0-9\]\+\$/g) || [];
    expect(bashRegexMatches.length).toBeGreaterThanOrEqual(4);
  });

  it('keeps Rust & frontend TRUSTED_BINANCE_MEDIA_DOMAINS 1:1 synced and locks tauri.conf.json img-src & font-src to local/data only (#350, #375, #628)', () => {
    const tauriConf = JSON.parse(
      fs.readFileSync(path.join(REPO_ROOT, 'src-tauri', 'crates', 'bcm-app', 'tauri.conf.json'), 'utf8'),
    );
    const coreLibRs = fs.readFileSync(
      path.join(REPO_ROOT, 'src-tauri', 'crates', 'bcm-core', 'src', 'lib.rs'),
      'utf8',
    );
    const binanceLibRs = fs.readFileSync(
      path.join(REPO_ROOT, 'src-tauri', 'crates', 'bcm-binance', 'src', 'lib.rs'),
      'utf8',
    );
    const frontendUrlTs = fs.readFileSync(
      path.join(REPO_ROOT, 'src', 'utils', 'url.ts'),
      'utf8',
    );

    expect(binanceLibRs).toContain('TRUSTED_BINANCE_MEDIA_DOMAINS');

    const domainBlockMatch = coreLibRs.match(
      /TRUSTED_BINANCE_MEDIA_DOMAINS\s*:\s*&\[&str\]\s*=\s*&\[([\s\S]*?)\];/,
    );
    expect(domainBlockMatch).not.toBeNull();
    const rustDomainsClean = domainBlockMatch[1].replace(/\/\/[^\n]*/g, '');
    const rustDomains = [...rustDomainsClean.matchAll(/"([^"]+)"/g)].map((m) => m[1]);
    expect(rustDomains).toContain('nftstatic.com');

    const exactBlockMatch = coreLibRs.match(
      /TRUSTED_BINANCE_MEDIA_EXACT_HOSTS\s*:\s*&\[&str\]\s*=\s*&\[([\s\S]*?)\];/,
    );
    expect(exactBlockMatch).not.toBeNull();
    const rustExactClean = exactBlockMatch[1].replace(/\/\/[^\n]*/g, '');
    const rustExactHosts = [...rustExactClean.matchAll(/"([^"]+)"/g)].map((m) => m[1]);
    expect(rustExactHosts).toContain('public-1306379396.file.myqcloud.com');

    const feDomainBlockMatch = frontendUrlTs.match(
      /TRUSTED_BINANCE_MEDIA_DOMAINS\s*=\s*\[([\s\S]*?)\]\s*as\s*const;/,
    );
    expect(feDomainBlockMatch).not.toBeNull();
    const feDomains = [...feDomainBlockMatch[1].matchAll(/'([^']+)'/g)].map((m) => m[1]);
    expect(feDomains).toEqual(rustDomains);

    const feExactBlockMatch = frontendUrlTs.match(
      /TRUSTED_BINANCE_MEDIA_EXACT_HOSTS\s*=\s*\[([\s\S]*?)\]\s*as\s*const;/,
    );
    expect(feExactBlockMatch).not.toBeNull();
    const feExactHosts = [...feExactBlockMatch[1].matchAll(/'([^']+)'/g)].map((m) => m[1]);
    expect(feExactHosts).toEqual(rustExactHosts);

    const rustExtBlockMatch = coreLibRs.match(
      /ALLOWED_EXTERNAL_DOMAINS\s*:\s*&\[&str\]\s*=\s*&\[([\s\S]*?)\];/,
    );
    expect(rustExtBlockMatch).not.toBeNull();
    const rustExtDomains = [...rustExtBlockMatch[1].replace(/\/\/[^\n]*/g, '').matchAll(/"([^"]+)"/g)].map((m) => m[1]);
    const feExtBlockMatch = frontendUrlTs.match(
      /ALLOWED_EXTERNAL_DOMAINS\s*=\s*\[([\s\S]*?)\]\s*as\s*const;/,
    );
    expect(feExtBlockMatch).not.toBeNull();
    const feExtDomains = [...feExtBlockMatch[1].matchAll(/'([^']+)'/g)].map((m) => m[1]);
    expect(feExtDomains).toEqual(rustExtDomains);

    const csp = String(tauriConf.app?.security?.csp || '');
    const imgSrcMatch = csp.match(/\bimg-src\s+([^;]+)/);
    expect(imgSrcMatch).not.toBeNull();
    const imgTokens = imgSrcMatch[1].trim().split(/\s+/);
    expect(imgTokens).toContain("'self'");
    expect(imgTokens).toContain('data:');
    expect(imgTokens).not.toContain('*');
    expect(imgTokens.some((t) => /^https?:/i.test(t))).toBe(false);

    const fontSrcMatch = csp.match(/\bfont-src\s+([^;]+)/);
    expect(fontSrcMatch).not.toBeNull();
    const fontTokens = fontSrcMatch[1].trim().split(/\s+/);
    expect(fontTokens).toContain("'self'");
    expect(fontTokens).toContain('data:');
    expect(fontTokens).not.toContain('*');
    expect(fontTokens.some((t) => /^https?:/i.test(t))).toBe(false);
  });
});

describe('Rust release optimization & single-stack reqwest/ts-rs gating (#280)', () => {
  it('configures [profile.release], unifies reqwest on 0.13 without 0.12 in Cargo.lock, and gates ts-rs behind ts-export feature', () => {
    const workspaceToml = fs.readFileSync(path.join(REPO_ROOT, 'src-tauri', 'Cargo.toml'), 'utf8');
    const appToml = fs.readFileSync(path.join(REPO_ROOT, 'src-tauri', 'crates', 'bcm-app', 'Cargo.toml'), 'utf8');
    const cargoLock = fs.readFileSync(path.join(REPO_ROOT, 'src-tauri', 'Cargo.lock'), 'utf8');

    expect(workspaceToml).toMatch(/\[profile\.release\]/);
    expect(workspaceToml).toMatch(/lto\s*=\s*"(?:thin|fat)"|lto\s*=\s*true/);
    expect(workspaceToml).toMatch(/codegen-units\s*=\s*1\b/);
    expect(workspaceToml).toMatch(/opt-level\s*=\s*3\b/);
    expect(workspaceToml).toMatch(/strip\s*=\s*"(?:debuginfo|symbols)"/);

    expect(workspaceToml).toMatch(/reqwest\s*=\s*\{[^}]*version\s*=\s*"0\.13"/);
    expect(appToml).not.toMatch(/^reqwest\s*=/m);

    const reqwestVersions = [...cargoLock.matchAll(/\[\[package\]\]\s+name = "reqwest"\s+version = "([^"]+)"/g)].map(
      (m) => m[1],
    );
    expect(reqwestVersions.length).toBe(1);
    expect(reqwestVersions[0]).toMatch(/^0\.13\./);

    for (const crateName of [
      'bcm-core',
      'bcm-anomaly',
      'bcm-storage',
      'bcm-binance',
      'bcm-notify',
      'bcm-strategy',
      'bcm-app',
      'tauri-plugin-bcm-android',
    ]) {
      const crateToml = fs.readFileSync(
        path.join(REPO_ROOT, 'src-tauri', 'crates', crateName, 'Cargo.toml'),
        'utf8',
      );
      expect(crateToml, `${crateName}/Cargo.toml must gate ts-rs as optional`).toMatch(
        /ts-rs\s*=\s*\{[^}]*optional\s*=\s*true/,
      );
      expect(crateToml, `${crateName}/Cargo.toml must declare ts-export feature`).toMatch(/\[features\][\s\S]*?ts-export\s*=/);
      expect(
        crateToml,
        `${crateName}/Cargo.toml must NOT self-enable ts-export in [dev-dependencies] (#620)`,
      ).not.toMatch(/\[dev-dependencies\][\s\S]*?features\s*=\s*\[\s*["']ts-export["']/);
    }

    expect(appToml, 'bcm-app/Cargo.toml must omit unused staticlib crate-type (#620)').not.toMatch(
      /crate-type\s*=\s*\[[^\]]*staticlib/,
    );
    expect(appToml, 'bcm-app/Cargo.toml must not enable tauri-plugin-updater on Linux (#620)').not.toMatch(
      /target_os\s*=\s*"linux"[^\]]*\](?:(?!^\[)[\s\S])*?tauri-plugin-updater/m,
    );
    expect(appToml, 'bcm-app/Cargo.toml must enable tauri-plugin-updater only on Windows/macOS (#620)').toMatch(
      /\[target\.'cfg\(any\(target_os\s*=\s*"windows",\s*target_os\s*=\s*"macos"\)\)'\.dependencies\](?:(?!^\[)[\s\S])*?tauri-plugin-updater/m,
    );

    const macosConf = JSON.parse(
      fs.readFileSync(path.join(REPO_ROOT, 'src-tauri', 'crates', 'bcm-app', 'tauri.macos.conf.json'), 'utf8'),
    );
    expect(macosConf.bundle?.targets).toEqual(['app']);

    // Ensure no Rust source file uses ungated #[ts(...)] or #[derive(..., TS)]
    const walkRs = (dir) => {
      const out = [];
      for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
        const full = path.join(dir, ent.name);
        if (ent.isDirectory()) out.push(...walkRs(full));
        else if (ent.isFile() && ent.name.endsWith('.rs')) out.push(full);
      }
      return out;
    };
    for (const rsFile of walkRs(path.join(REPO_ROOT, 'src-tauri', 'crates'))) {
      const text = fs.readFileSync(rsFile, 'utf8');
      expect(text, `${path.relative(REPO_ROOT, rsFile)} must gate #[ts(...)] under ts-export`).not.toMatch(/^\s*#\[ts\(/m);
      expect(text, `${path.relative(REPO_ROOT, rsFile)} must gate derive(TS) under ts-export`).not.toMatch(/^\s*#\[derive\([^)]*,\s*(?:ts_rs::)?TS\s*\)\]/m);
    }
  });
});

describe('Android ephemeral signing security hardening (Issue #414)', () => {
  it('never hardcodes bcmrelease or passes -storepass/-keypass values as CLI arguments, and passes random env passwords to keytool/apksigner', async () => {
    const signScriptPath = path.join(REPO_ROOT, 'scripts', 'sign-android-apk.sh');
    const signScript = fs.readFileSync(signScriptPath, 'utf8');

    expect(signScript).not.toContain('bcmrelease');
    expect(signScript).not.toMatch(/-storepass\s+["']?\$KS_PASS_VALUE/);
    expect(signScript).not.toMatch(/-keypass\s+["']?\$KEY_PASS_VALUE/);
    expect(signScript).toContain('-storepass:env BCM_KS_PASS');
    expect(signScript).toContain('-keypass:env BCM_KEY_PASS');

    if (process.platform !== 'win32') {
      const { execFileSync, spawnSync } = await import('node:child_process');
      const os = await import('node:os');
      const hasKeytool = spawnSync('which', ['keytool'], { encoding: 'utf8' }).status === 0;
      if (hasKeytool) {
        const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-sign-sec-'));
        try {
          const buildTools = path.join(tmpRoot, 'android-sdk', 'build-tools', '35.0.0');
          fs.mkdirSync(buildTools, { recursive: true });
          const rawApk = path.join(tmpRoot, 'app-release.apk');
          fs.writeFileSync(rawApk, 'dummy-apk-payload', 'utf8');

          const capturePassFile = path.join(tmpRoot, 'captured-passes.log');
          fs.writeFileSync(
            path.join(buildTools, 'zipalign'),
            '#!/usr/bin/env bash\ncp "$4" "$5"\n',
            { mode: 0o755 },
          );
          fs.writeFileSync(
            path.join(buildTools, 'apksigner'),
            `#!/usr/bin/env bash
if [ "$1" = "sign" ]; then
  if [ -z "\${BCM_KS_PASS:-}" ] || [ -z "\${BCM_KEY_PASS:-}" ]; then
    echo "missing env passwords" >&2
    exit 1
  fi
  printf '%s|%s\n' "$BCM_KS_PASS" "$BCM_KEY_PASS" >> "${capturePassFile}"
  cp "\${@: -1}" "$(printf '%s\n' "$@" | awk '/^--out$/{getline; print}')"
fi
`,
            { mode: 0o755 },
          );

          const cleanEnv = { ...process.env, ANDROID_HOME: path.join(tmpRoot, 'android-sdk') };
          delete cleanEnv.ANDROID_KEYSTORE_BASE64;
          delete cleanEnv.ANDROID_KEYSTORE_PASS;
          delete cleanEnv.ANDROID_KEY_PASS;
          delete cleanEnv.REQUIRE_ANDROID_KEYSTORE;
          delete cleanEnv.GITHUB_REF;
          delete cleanEnv.GITHUB_STEP_SUMMARY;

          execFileSync(
            'bash',
            [signScriptPath, rawApk, path.join(tmpRoot, 'out1.apk'), path.join(tmpRoot, 'mode1.txt')],
            { env: cleanEnv, stdio: 'pipe' },
          );
          execFileSync(
            'bash',
            [signScriptPath, rawApk, path.join(tmpRoot, 'out2.apk'), path.join(tmpRoot, 'mode2.txt')],
            { env: cleanEnv, stdio: 'pipe' },
          );

          const lines = fs.readFileSync(capturePassFile, 'utf8').trim().split(/\r?\n/);
          expect(lines).toHaveLength(2);
          const [ks1, key1] = lines[0].split('|');
          const [ks2, key2] = lines[1].split('|');
          expect(ks1.length).toBeGreaterThanOrEqual(32);
          expect(ks1).toBe(key1);
          expect(ks1).not.toBe('bcmrelease');
          expect(ks2).not.toBe(ks1);
          expect(fs.readFileSync(path.join(tmpRoot, 'mode1.txt'), 'utf8').trim()).toBe('ephemeral');
        } finally {
          fs.rmSync(tmpRoot, { recursive: true, force: true });
        }
      }
    }
  });

  it('routes verify-macos to self-hosted only for trusted internal PRs/main and falls back to macos-latest for external forks', () => {
    const ciYml = fs.readFileSync(path.join(process.cwd(), '.github', 'workflows', 'ci.yml'), 'utf8');
    const verifyMacosBlock = ciYml.match(/verify-macos:[\s\S]*?(?=\n\s{2}verify-android:)/)?.[0] || '';
    expect(verifyMacosBlock).toContain('github.event.pull_request.head.repo.full_name == github.repository');
    expect(verifyMacosBlock).toContain('macos-latest');
    expect(verifyMacosBlock).toContain('self-hosted');
  });

  it('enforces release.yml top-level concurrency lock, success-gated issue summary, and unique atomic-fs tmp paths (#500)', async () => {
    const releaseYml = fs
      .readFileSync(path.join(REPO_ROOT, '.github', 'workflows', 'release.yml'), 'utf8')
      .replace(/\r\n/g, '\n');

    expect(releaseYml).toMatch(/^concurrency:\n\s+group:\s*release-\$\{\{\s*github\.ref\s*\}\}\n\s+cancel-in-progress:\s*false\b/m);
    expect(releaseYml).not.toMatch(/Summarize Pending Linked Issues[\s\S]{0,120}if:\s*always\(\)/);
    expect(releaseYml).toMatch(/Summarize Pending Linked Issues[\s\S]{0,120}if:\s*success\(\)/);

    const os = await import('node:os');
    const { writeFileAtomic } = await import('./lib/atomic-fs.mjs');
    const atomicSrc = fs.readFileSync(path.join(REPO_ROOT, 'scripts', 'lib', 'atomic-fs.mjs'), 'utf8');
    expect(atomicSrc).toMatch(/randomUUID|randomBytes|tmpSeq|counter/i);

    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-atomic-fs-'));
    try {
      const target = path.join(tmpDir, 'state.json');
      await Promise.all(
        Array.from({ length: 25 }, (_, i) =>
          Promise.resolve().then(() => writeFileAtomic(target, JSON.stringify({ seq: i }), 'utf8')),
        ),
      );
      const finalObj = JSON.parse(fs.readFileSync(target, 'utf8'));
      expect(typeof finalObj.seq).toBe('number');
      const leftoverTmp = fs.readdirSync(tmpDir).filter((f) => f.includes('.tmp.'));
      expect(leftoverTmp).toEqual([]);
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('enforces release.yml job timeouts, shared frontend-dist, exact bundle version matching, dispatch ancestry/CI gate, and pending-issues ordering (#455)', () => {
    const releaseYml = fs
      .readFileSync(path.join(REPO_ROOT, '.github', 'workflows', 'release.yml'), 'utf8')
      .replace(/\r\n/g, '\n');

    for (const jobName of [
      'build-frontend',
      'build-windows',
      'build-macos',
      'build-linux',
      'build-android',
      'publish-release',
    ]) {
      const jobSection = releaseYml.match(new RegExp(`^  ${jobName}:[\\s\\S]*?(?=^  [a-z0-9-]+:|(?![\\s\\S]))`, 'm'))?.[0] || '';
      expect(jobSection, `${jobName} must declare timeout-minutes`).toMatch(/^\s+timeout-minutes:\s*\d+/m);
    }

    for (const buildJob of ['build-windows', 'build-macos', 'build-linux', 'build-android']) {
      const jobSection = releaseYml.match(new RegExp(`^  ${buildJob}:[\\s\\S]*?(?=^  [a-z0-9-]+:|(?![\\s\\S]))`, 'm'))?.[0] || '';
      expect(jobSection, `${buildJob} must depend on build-frontend`).toMatch(/^\s+needs:\s*\[?build-frontend\]?/m);
      expect(jobSection, `${buildJob} must download frontend-dist`).toContain('name: frontend-dist');
      expect(jobSection, `${buildJob} must disable duplicate beforeBuildCommand`).toContain('beforeBuildCommand');
    }

    // Release safety gate: origin/main ancestry + green ci.yml check + early --strict-zh preflight for BOTH push tags and workflow_dispatch (#588, #591)
    const feSection = releaseYml.match(/^  build-frontend:[\s\S]*?(?=^  build-windows:)/m)?.[0] || '';
    expect(feSection).toContain('actions: read');
    expect(feSection).toContain('merge-base --is-ancestor');
    expect(feSection).toContain('gh run list');
    expect(feSection).toContain('scripts/generate-release-notes.mjs');
    expect(feSection).toContain('--strict-zh');
    expect(feSection).not.toMatch(/GITHUB_EVENT_NAME[^\n]*workflow_dispatch[\s\S]{0,200}merge-base --is-ancestor/);

    // Bundle cleanup & exact version matching
    expect(releaseYml).toContain('CFBundleShortVersionString');
    expect(releaseYml).toMatch(/release\/bundle\/nsis/);
    expect(releaseYml).toMatch(/release\/bundle\/deb[\s\S]*?\$\{VER\}|\*\$VER\*\.deb/);

    // pending-issues.md must be generated BEFORE Upload combined release bundle artifact
    const pendingIdx = releaseYml.indexOf('Summarize Pending Linked Issues');
    const uploadCombinedIdx = releaseYml.indexOf('Upload combined release bundle artifact');
    expect(pendingIdx).toBeGreaterThan(-1);
    expect(uploadCombinedIdx).toBeGreaterThan(pendingIdx);
  });

  it('enforces verify-release-version.mjs unconditionally across all release jobs including workflow_dispatch (#545)', () => {
    const releaseYml = fs
      .readFileSync(path.join(REPO_ROOT, '.github', 'workflows', 'release.yml'), 'utf8')
      .replace(/\r\n/g, '\n');

    const releaseJobs = [
      'build-frontend',
      'build-windows',
      'build-macos',
      'build-linux',
      'build-android',
      'publish-release',
    ];
    for (const jobName of releaseJobs) {
      const jobSection =
        releaseYml.match(new RegExp(`^  ${jobName}:[\\s\\S]*?(?=^  [a-z0-9-]+:|(?![\\s\\S]))`, 'm'))?.[0] || '';
      expect(jobSection, `${jobName} must run scripts/verify-release-version.mjs`).toContain(
        'scripts/verify-release-version.mjs',
      );
      expect(
        jobSection,
        `${jobName} must NOT gate verify-release-version.mjs behind GITHUB_EVENT_NAME == push`,
      ).not.toMatch(/GITHUB_EVENT_NAME[^\n]*push[\s\S]{0,120}verify-release-version\.mjs/);
    }
    const feSection = releaseYml.match(/^  build-frontend:[\s\S]*?(?=^  build-windows:)/m)?.[0] || '';
    expect(feSection).toContain('git fetch origin main --tags --force');
  });

  it('rejects invalid non-boolean REQUIRE_ANDROID_KEYSTORE values fail-closed in sign-android-apk.sh (#545)', async () => {
    const signScriptPath = path.join(REPO_ROOT, 'scripts', 'sign-android-apk.sh');
    const signScript = fs.readFileSync(signScriptPath, 'utf8');
    expect(signScript).toMatch(/true\|false/);

    if (process.platform !== 'win32') {
      const { spawnSync } = await import('node:child_process');
      const os = await import('node:os');
      const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-sign-bool-'));
      try {
        const buildTools = path.join(tmpRoot, 'android-sdk', 'build-tools', '35.0.0');
        fs.mkdirSync(buildTools, { recursive: true });
        const rawApk = path.join(tmpRoot, 'app-release.apk');
        fs.writeFileSync(rawApk, 'dummy-apk-payload', 'utf8');

        const baseEnv = { ...process.env, ANDROID_HOME: path.join(tmpRoot, 'android-sdk') };
        delete baseEnv.ANDROID_KEYSTORE_BASE64;
        delete baseEnv.ANDROID_KEYSTORE_PASS;
        delete baseEnv.ANDROID_KEY_PASS;
        delete baseEnv.GITHUB_REF;
        delete baseEnv.GITHUB_STEP_SUMMARY;

        for (const badVal of ['1', 'yes', 'TRUE', 'no', ' ']) {
          const res = spawnSync(
            'bash',
            [signScriptPath, rawApk, path.join(tmpRoot, 'out.apk'), path.join(tmpRoot, 'mode.txt')],
            {
              env: { ...baseEnv, REQUIRE_ANDROID_KEYSTORE: badVal },
              encoding: 'utf8',
              stdio: 'pipe',
            },
          );
          expect(res.status, `REQUIRE_ANDROID_KEYSTORE=${JSON.stringify(badVal)} must fail`).not.toBe(0);
          expect(res.stderr || '').toContain('REQUIRE_ANDROID_KEYSTORE');
          expect(fs.existsSync(path.join(tmpRoot, 'out.apk'))).toBe(false);
        }

        const missingKsRes = spawnSync(
          'bash',
          [signScriptPath, rawApk, path.join(tmpRoot, 'out.apk'), path.join(tmpRoot, 'mode.txt')],
          {
            env: { ...baseEnv, REQUIRE_ANDROID_KEYSTORE: 'true' },
            encoding: 'utf8',
            stdio: 'pipe',
          },
        );
        expect(missingKsRes.status).not.toBe(0);
        expect(missingKsRes.stderr || '').toContain('ANDROID_KEYSTORE_BASE64');
        expect(fs.existsSync(path.join(tmpRoot, 'out.apk'))).toBe(false);
      } finally {
        fs.rmSync(tmpRoot, { recursive: true, force: true });
      }
    }
  });
});

describe('CI/Release cache unification, deduplication, and icon hygiene (#443, #470, #588)', () => {
  it('runs check-invariants once in verify-privacy, aligns verify-linux packages, and unifies Rust/Gradle cache keys', () => {
    const ciYml = fs.readFileSync(path.join(REPO_ROOT, '.github', 'workflows', 'ci.yml'), 'utf8');
    const releaseYml = fs.readFileSync(path.join(REPO_ROOT, '.github', 'workflows', 'release.yml'), 'utf8');
    const checkPs1 = fs.readFileSync(path.join(REPO_ROOT, 'scripts', 'check.ps1'), 'utf8');

    expect(ciYml.match(/node scripts\/check-invariants\.mjs/g) || []).toHaveLength(1);
    expect(checkPs1).not.toContain('|^Cargo\\.toml$');

    const verifyWinBlock = ciYml.match(/verify-windows:[\s\S]*?(?=\n\s{2}verify-linux:)/)?.[0] || '';
    expect(verifyWinBlock).toContain('timeout-minutes:');
    expect(verifyWinBlock).toMatch(/^\s+needs:\s*detect-changes\b/m);
    expect(verifyWinBlock).toContain('key: win-${{ matrix.arch }}');
    expect(verifyWinBlock).not.toContain('./scripts/check.ps1');

    const verifyLinuxBlock = ciYml.match(/verify-linux:[\s\S]*?(?=\n\s{2}verify-macos:)/)?.[0] || '';
    expect(verifyLinuxBlock).toMatch(/\bfile\b/);
    expect(verifyLinuxBlock).toContain('key: linux-${{ matrix.arch }}');
    expect(verifyLinuxBlock).not.toContain('ci-linux-');

    const verifyMacosBlock = ciYml.match(/verify-macos:[\s\S]*?(?=\n\s{2}verify-android:)/)?.[0] || '';
    expect(verifyMacosBlock).toContain('key: macos-arm64');

    const verifyAndroidBlock = ciYml.match(/verify-android:[\s\S]*$/)?.[0] || '';
    expect(verifyAndroidBlock).toContain('key: android-arm64');
    expect(verifyAndroidBlock).not.toContain('ci-android-arm64');

    const expectedGradleKey =
      "android-gradle-${{ runner.os }}-${{ hashFiles('src-tauri/Cargo.lock', 'package-lock.json', 'scripts/configure-gradle-network.sh', 'src-tauri/crates/bcm-app/tauri.conf.json') }}";
    expect(ciYml).toContain(expectedGradleKey);
    expect(releaseYml).toContain(expectedGradleKey);
    expect(releaseYml).not.toContain('release-gradle-');
  });

  it('removes -CdpBestEffort from release.ps1 and removes unreferenced root icon PNGs from bcm-app/icons', () => {
    const releasePs1 = fs.readFileSync(path.join(REPO_ROOT, 'scripts', 'release.ps1'), 'utf8');
    expect(releasePs1).not.toContain('-CdpBestEffort');

    const tauriConf = JSON.parse(
      fs.readFileSync(path.join(REPO_ROOT, 'src-tauri', 'crates', 'bcm-app', 'tauri.conf.json'), 'utf8'),
    );
    const referencedIcons = new Set((tauriConf.bundle?.icon || []).map((rel) => path.basename(rel)));
    const iconsDir = path.join(REPO_ROOT, 'src-tauri', 'crates', 'bcm-app', 'icons');
    const topLevelFiles = fs
      .readdirSync(iconsDir, { withFileTypes: true })
      .filter((ent) => ent.isFile())
      .map((ent) => ent.name);
    const unreferenced = topLevelFiles.filter((name) => !referencedIcons.has(name));
    expect(unreferenced).toEqual([]);
  });
});

describe('Tauri CSP & NSIS installer-hooks security hardening (#543)', () => {
  it('narrows CSP connect-src to IPC origins and enforces base-uri/form-action/object-src none without direct frontend fetch/WS', () => {
    const tauriConf = JSON.parse(
      fs.readFileSync(path.join(REPO_ROOT, 'src-tauri', 'crates', 'bcm-app', 'tauri.conf.json'), 'utf8'),
    );
    const csp = String(tauriConf.app?.security?.csp || '');
    const directives = new Map();
    for (const part of csp.split(';')) {
      const trimmed = part.trim();
      if (!trimmed) continue;
      const [name, ...values] = trimmed.split(/\s+/);
      directives.set(name, values);
    }

    expect([...(directives.get('connect-src') || [])].sort()).toEqual([
      "'self'",
      'http://ipc.localhost',
      'ipc:',
    ]);
    expect(directives.get('base-uri')).toEqual(["'none'"]);
    expect(directives.get('form-action')).toEqual(["'none'"]);
    expect(directives.get('object-src')).toEqual(["'none'"]);

    const directNetCalls = [];
    const scanDir = (dir) => {
      for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
        const full = path.join(dir, ent.name);
        if (ent.isDirectory()) {
          scanDir(full);
        } else if (
          ent.isFile() &&
          /\.(ts|tsx|js|jsx|mjs)$/.test(ent.name) &&
          !/\.(test|spec)\./.test(ent.name)
        ) {
          const text = fs.readFileSync(full, 'utf8');
          if (/\b(?:fetch|WebSocket|XMLHttpRequest|EventSource)\s*\(|navigator\.sendBeacon\s*\(/.test(text)) {
            directNetCalls.push(path.relative(REPO_ROOT, full));
          }
        }
      }
    };
    scanDir(path.join(REPO_ROOT, 'src'));
    expect(directNetCalls).toEqual([]);
  });

  it('validates legacy NSIS install paths against allowed install roots and traversal before cleaning (#543)', () => {
    const nshPath = path.join(REPO_ROOT, 'src-tauri', 'crates', 'bcm-app', 'nsis', 'installer-hooks.nsh');
    const nsh = fs.readFileSync(nshPath, 'utf8').replace(/\r\n/g, '\n');

    // Balanced NSIS macro and LogicLib blocks
    const macroStarts = (nsh.match(/^\s*!macro\b/gm) || []).length;
    const macroEnds = (nsh.match(/^\s*!macroend\b/gm) || []).length;
    expect(macroStarts).toBeGreaterThan(0);
    expect(macroStarts).toBe(macroEnds);

    const ifStarts = (nsh.match(/\$\{(?:If|IfNot)\}/g) || []).length;
    const ifEnds = (nsh.match(/\$\{EndIf\}/g) || []).length;
    expect(ifStarts).toBeGreaterThan(0);
    expect(ifStarts).toBe(ifEnds);

    const doStarts = (nsh.match(/\$\{Do\}/g) || []).length;
    const doEnds = (nsh.match(/\$\{Loop\}/g) || []).length;
    expect(doStarts).toBe(doEnds);

    expect(nsh).toContain('!macro _ValidateLegacyInstallDir');
    expect(nsh).toContain('$LOCALAPPDATA');
    expect(nsh).toContain('$PROGRAMFILES');
    expect(nsh).toContain('$PROGRAMFILES64');
    expect(nsh).toContain('$LegacyRootClean\\');
    expect(nsh).toContain('\\..\\');
    expect(nsh).toContain('com.bcm.terminal');

    const preinstallBlock = nsh.match(/!macro NSIS_HOOK_PREINSTALL[\s\S]*?!macroend/)?.[0] || '';
    expect(preinstallBlock).toContain('!insertmacro _ValidateLegacyInstallDir "$LegacyBinanceInstallDir" $LegacyBinanceInstallDir');
    expect(preinstallBlock).toContain('!insertmacro _ValidateLegacyInstallDir "$LegacyBinanceHklmDir" $LegacyBinanceHklmDir');

    const cleanMacroBlock = nsh.match(/!macro _CleanLegacyBinanceDir[\s\S]*?!macroend/)?.[0] || '';
    expect(cleanMacroBlock).toContain('!insertmacro _ValidateLegacyInstallDir "${_dir}" $LegacyValidatedDir');
    expect(cleanMacroBlock).toContain('${If} $LegacyValidatedDir != ""');
    expect(cleanMacroBlock).toContain('Delete "$LegacyValidatedDir\\${MAINBINARYNAME}.exe"');
    expect(cleanMacroBlock).toContain('Delete "$LegacyValidatedDir\\uninstall.exe"');
    expect(cleanMacroBlock).toContain('RMDir "$LegacyValidatedDir"');
    expect(cleanMacroBlock).not.toContain('Delete "${_dir}');
    expect(cleanMacroBlock).not.toContain('RMDir "${_dir}');
  });

  it('validates configure-android-env.sh and install-tauri-cli.mjs lockfile pin resolution (#588)', async () => {
    const { resolveLockedPackageVersion } = await import('./install-tauri-cli.mjs');
    const cliVer = resolveLockedPackageVersion(REPO_ROOT, '@tauri-apps/cli');
    expect(cliVer).toMatch(/^\d+\.\d+\.\d+/);

    if (process.platform !== 'win32') {
      const { execFileSync } = await import('node:child_process');
      execFileSync('bash', ['-n', path.join(REPO_ROOT, 'scripts', 'configure-android-env.sh')], {
        stdio: 'pipe',
      });
    }
  });

  it('configures Chinese NSIS wizard, cross-platform bundle metadata, macOS Info.plist, Linux deb deps, Android round adaptive icon, and full workspace crate checks (#587)', async () => {
    const tauriConf = JSON.parse(
      fs.readFileSync(path.join(REPO_ROOT, 'src-tauri', 'crates', 'bcm-app', 'tauri.conf.json'), 'utf8'),
    );
    const workspaceToml = fs.readFileSync(path.join(REPO_ROOT, 'src-tauri', 'Cargo.toml'), 'utf8');
    const appToml = fs.readFileSync(path.join(REPO_ROOT, 'src-tauri', 'crates', 'bcm-app', 'Cargo.toml'), 'utf8');

    // 1. Windows NSIS Chinese + English installer languages
    expect(tauriConf.bundle?.windows?.nsis?.languages).toEqual(['SimpChinese', 'English']);

    // 2. Cross-platform bundle metadata in tauri.conf.json & Cargo.toml
    expect(tauriConf.bundle?.category).toBe('Finance');
    expect((tauriConf.bundle?.shortDescription || '').trim().length).toBeGreaterThan(0);
    expect((tauriConf.bundle?.longDescription || '').trim().length).toBeGreaterThan(0);
    expect((tauriConf.bundle?.copyright || '').trim().length).toBeGreaterThan(0);
    expect(tauriConf.bundle?.publisher).toBe('Aw999Lab');
    expect(tauriConf.bundle?.homepage).toBe('https://github.com/Aw999Lab/bcm-terminal');

    expect(workspaceToml).toMatch(/^\[workspace\.package\](?:(?!^\[)[\s\S])*?^\s*authors\s*=\s*\[/m);
    expect(workspaceToml).toMatch(/^\[workspace\.package\](?:(?!^\[)[\s\S])*?^\s*description\s*=\s*"/m);
    expect(workspaceToml).toMatch(/^\[workspace\.package\](?:(?!^\[)[\s\S])*?^\s*homepage\s*=\s*"https:\/\/github\.com\/Aw999Lab\/bcm-terminal"/m);

    expect(appToml).toMatch(/^authors\.workspace\s*=\s*true\b/m);
    expect(appToml).toMatch(/^description\.workspace\s*=\s*true\b/m);
    expect(appToml).toMatch(/^homepage\.workspace\s*=\s*true\b/m);

    // 3. macOS Info.plist localization & category
    expect(tauriConf.bundle?.macOS?.infoPlist).toBe('Info.plist');
    const infoPlistPath = path.join(REPO_ROOT, 'src-tauri', 'crates', 'bcm-app', 'Info.plist');
    expect(fs.existsSync(infoPlistPath)).toBe(true);
    const infoPlist = fs.readFileSync(infoPlistPath, 'utf8');
    expect(infoPlist).toMatch(/<key>CFBundleDevelopmentRegion<\/key>\s*<string>zh_CN<\/string>/);
    expect(infoPlist).toMatch(/<key>CFBundleLocalizations<\/key>\s*<array>[\s\S]*?<string>zh_CN<\/string>[\s\S]*?<string>en<\/string>[\s\S]*?<\/array>/);
    expect(infoPlist).toMatch(/<key>LSApplicationCategoryType<\/key>\s*<string>public\.app-category\.finance<\/string>/);

    // 4. Linux .deb runtime dependencies (including tray library)
    const debDepends = tauriConf.bundle?.linux?.deb?.depends || [];
    expect(debDepends).toContain('libwebkit2gtk-4.1-0');
    expect(debDepends).toContain('libgtk-3-0');
    expect(debDepends).toContain('libayatana-appindicator3-1');

    // 5. Android adaptive round icon XML
    const roundIconXmlPath = path.join(
      REPO_ROOT,
      'src-tauri',
      'crates',
      'bcm-app',
      'icons',
      'android',
      'mipmap-anydpi-v26',
      'ic_launcher_round.xml',
    );
    expect(fs.existsSync(roundIconXmlPath)).toBe(true);
    const roundIconXml = fs.readFileSync(roundIconXmlPath, 'utf8');
    expect(roundIconXml).toContain('<adaptive-icon');
    expect(roundIconXml).toContain('@mipmap/ic_launcher_foreground');
    expect(roundIconXml).toContain('@color/ic_launcher_background');

    // 6. All workspace crates (including tauri-plugin-bcm-android) checked by verify-release-version.mjs & release.ps1
    const crateDirs = fs
      .readdirSync(path.join(REPO_ROOT, 'src-tauri', 'crates'), { withFileTypes: true })
      .filter((d) => d.isDirectory())
      .map((d) => d.name)
      .sort();
    const { WORKSPACE_CRATES, verifyReleaseManifestVersions } = await import('./verify-release-version.mjs');
    expect([...WORKSPACE_CRATES].sort()).toEqual(crateDirs);

    const releasePs1 = fs.readFileSync(path.join(REPO_ROOT, 'scripts', 'release.ps1'), 'utf8');
    for (const crateName of crateDirs) {
      expect(releasePs1, `release.ps1 missing Cargo.lock version check for ${crateName}`).toContain(
        `"${crateName}"`,
      );
    }

    // Behavioral check: verifyReleaseManifestVersions rejects Cargo.lock missing tauri-plugin-bcm-android
    const os = await import('node:os');
    const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-ver-android-'));
    try {
      const appDir = path.join(tmpRoot, 'src-tauri', 'crates', 'bcm-app');
      fs.mkdirSync(appDir, { recursive: true });
      fs.writeFileSync(path.join(tmpRoot, 'package.json'), JSON.stringify({ version: '1.0.0' }), 'utf8');
      fs.writeFileSync(
        path.join(tmpRoot, 'package-lock.json'),
        JSON.stringify({ version: '1.0.0', packages: { '': { version: '1.0.0' } } }),
        'utf8',
      );
      fs.writeFileSync(
        path.join(tmpRoot, 'src-tauri', 'Cargo.toml'),
        '[workspace.package]\nversion = "1.0.0"\n',
        'utf8',
      );
      fs.writeFileSync(
        path.join(tmpRoot, 'src-tauri', 'Cargo.lock'),
        crateDirs
          .filter((c) => c !== 'tauri-plugin-bcm-android')
          .map((c) => `[[package]]\nname = "${c}"\nversion = "1.0.0"\n`)
          .join('\n'),
        'utf8',
      );
      fs.writeFileSync(path.join(appDir, 'tauri.conf.json'), JSON.stringify({ version: '1.0.0' }), 'utf8');
      expect(() => verifyReleaseManifestVersions(tmpRoot, '1.0.0')).toThrow(/tauri-plugin-bcm-android/);
    } finally {
      fs.rmSync(tmpRoot, { recursive: true, force: true });
    }
  });

  it('blocks workflow_dispatch from overwriting published/draft releases and clears stale ts-rs bindings before cargo test (#613)', () => {
    const releaseYml = fs.readFileSync(path.join(REPO_ROOT, '.github', 'workflows', 'release.yml'), 'utf8');
    expect(releaseYml).toContain('拒绝手动 workflow_dispatch');
    expect(releaseYml).toContain('eventName === "workflow_dispatch" && !r.draft');

    const ciYml = fs.readFileSync(path.join(REPO_ROOT, '.github', 'workflows', 'ci.yml'), 'utf8');
    expect(ciYml).toMatch(/verify-windows-scripts:[\s\S]*?npm ci\s*\r?\n\s*if \(\$LASTEXITCODE -ne 0\)/);
    expect(ciYml).toContain('Remove-Item -Force');
    expect((ciYml.match(/find src-tauri\/crates -path '\*\/bindings\/\*\.ts' -type f -delete/g) || [])).toHaveLength(2);
  });

  it('publishes GitHub releases via scripts/publish-release.mjs with retry, diagnostics, and GH_RELEASE_TOKEN fallback (#623)', () => {
    const releaseYml = fs
      .readFileSync(path.join(REPO_ROOT, '.github', 'workflows', 'release.yml'), 'utf8')
      .replace(/\r\n/g, '\n');

    expect(releaseYml).toContain('node scripts/publish-release.mjs');
    expect(releaseYml).toContain('GH_RELEASE_TOKEN: ${{ secrets.GH_RELEASE_TOKEN }}');
    expect(releaseYml).not.toMatch(/uses:\s*softprops\/action-gh-release/);
  });
});
