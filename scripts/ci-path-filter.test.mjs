import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { classifyChangedFiles } from './ci-path-filter.mjs';

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

describe('ci-path-filter', () => {
  it('marks pure non-tested docs and meta changes as docsOnly without triggering Rust or frontend builds', () => {
    const res = classifyChangedFiles([
      'AGENTS.md',
      'docs/ai-user-journeys.md',
      'LICENSE',
      '.gitignore',
    ]);

    expect(res).toEqual({
      docsOnly: true,
      runFrontend: false,
      runRust: false,
      runAndroid: false,
      runWindowsScripts: false,
      reason: 'docs-only',
    });
  });

  it('triggers frontend checks when any readmeSync.test.ts doc, spec, prototype, or template dependency changes (#624)', () => {
    for (const file of [
      'CHANGELOG.md',
      'LESSONS.md',
      'docs/code-standards.md',
      'docs/contributors.md',
      'docs/dogfood.md',
      'docs/ui-spec/binance-extracted-tokens.md',
      'docs/superpowers/specs/2026-12-03-binance-fusion-terminal-design.md',
      'docs/superpowers/plans/2026-12-04-m1-foundation-network-notify.md',
      'docs/prototypes/visual-terminal-prototype.html',
      '.github/ISSUE_TEMPLATE/bug_report.yml',
      '.github/pull_request_template.md',
    ]) {
      const res = classifyChangedFiles([file]);
      expect(res, file).toEqual({
        docsOnly: false,
        runFrontend: true,
        runRust: false,
        runAndroid: false,
        runWindowsScripts: false,
        reason: 'frontend-only',
      });
    }
  });

  it('triggers frontend checks (for check-invariants.mjs) when docs/subsystems/README.md changes (#373)', () => {
    for (const file of ['docs/subsystems/README.md', 'docs\\subsystems\\README.md']) {
      const res = classifyChangedFiles([file]);
      expect(res, file).toEqual({
        docsOnly: false,
        runFrontend: true,
        runRust: false,
        runAndroid: false,
        runWindowsScripts: false,
        reason: 'frontend-only',
      });
    }
  });

  it('runs frontend checks without 4-platform Rust builds for scripts/dogfood/*.ps1 changes (#345)', () => {
    const dogfoodPs = classifyChangedFiles([
      'scripts/dogfood/run.ps1',
      'scripts/dogfood/lib/concurrency.ps1',
    ]);
    expect(dogfoodPs).toEqual({
      docsOnly: false,
      runFrontend: true,
      runRust: false,
      runAndroid: false,
      runWindowsScripts: true,
      reason: 'frontend-only',
    });
  });

  it('triggers frontend checks (for readmeSync.test.ts) when README.md or docs/screenshots/* change', () => {
    for (const file of ['README.md', 'docs/screenshots/hero-futures-dark.png']) {
      const res = classifyChangedFiles([file]);
      expect(res, file).toEqual({
        docsOnly: false,
        runFrontend: true,
        runRust: false,
        runAndroid: false,
        runWindowsScripts: false,
        reason: 'frontend-only',
      });
    }
  });

  it('runs frontend checks without Rust/Android builds for pure src/** or JS/dogfood script changes', () => {
    const srcOnly = classifyChangedFiles(['src/App.tsx', 'src/features/futures/FuturesWorkspaceView.tsx']);
    expect(srcOnly).toEqual({
      docsOnly: false,
      runFrontend: true,
      runRust: false,
      runAndroid: false,
      runWindowsScripts: false,
      reason: 'frontend-only',
    });

    const jsScriptOnly = classifyChangedFiles(['scripts/generate-release-notes.mjs']);
    expect(jsScriptOnly).toEqual({
      docsOnly: false,
      runFrontend: true,
      runRust: false,
      runAndroid: false,
      runWindowsScripts: false,
      reason: 'frontend-only',
    });

    const dogfoodPsOnly = classifyChangedFiles(['scripts/dogfood/run.ps1', 'scripts/dogfood/lib/concurrency.ps1']);
    expect(dogfoodPsOnly).toEqual({
      docsOnly: false,
      runFrontend: true,
      runRust: false,
      runAndroid: false,
      runWindowsScripts: true,
      reason: 'frontend-only',
    });

    for (const winTestFile of [
      'scripts/release.test.mjs',
      'scripts/check-invariants.mjs',
      'scripts/check-invariants.test.mjs',
      'scripts/dogfood/lib/concurrency.test.mjs',
      'scripts/dogfood/install-latest.test.mjs',
      'scripts/dogfood/run.test.mjs',
    ]) {
      const winTestRes = classifyChangedFiles([winTestFile]);
      expect(winTestRes, winTestFile).toEqual({
        docsOnly: false,
        runFrontend: true,
        runRust: false,
        runAndroid: false,
        runWindowsScripts: true,
        reason: 'frontend-only',
      });
    }
  });

  it('triggers frontend + windows scripts without Rust/Android builds when core ps1 scripts change (#588)', () => {
    for (const file of [
      'scripts/check.ps1',
      'scripts/release.ps1',
      'scripts/smoke-launch.ps1',
      'scripts/lib/check-env.ps1',
      'scripts/check.test.mjs',
    ]) {
      const res = classifyChangedFiles([file]);
      expect(res, file).toEqual({
        docsOnly: false,
        runFrontend: true,
        runRust: false,
        runAndroid: false,
        runWindowsScripts: true,
        reason: 'frontend-only',
      });
    }
  });

  it('triggers only frontend + Android checks without desktop Rust builds when Android shell scripts or install-tauri-cli.mjs change (#588)', () => {
    for (const file of [
      'scripts/sign-android-apk.sh',
      'scripts/configure-gradle-network.sh',
      'scripts/configure-android-env.sh',
      'scripts/install-tauri-cli.mjs',
    ]) {
      const res = classifyChangedFiles([file]);
      expect(res, file).toEqual({
        docsOnly: false,
        runFrontend: true,
        runRust: false,
        runAndroid: true,
        runWindowsScripts: false,
        reason: 'android-infra',
      });
    }
  });

  it('triggers full Rust, desktop, and Android checks when src-tauri/**, workflows, or manifests change', () => {
    for (const file of [
      'src-tauri/crates/bcm-app/src/lib.rs',
      '.github/workflows/ci.yml',
      '.github/workflows/release.yml',
      'package.json',
      'src-tauri/Cargo.toml',
    ]) {
      const res = classifyChangedFiles([file, 'README.md']);
      expect(res.docsOnly, file).toBe(false);
      expect(res.runFrontend, file).toBe(true);
      expect(res.runRust, file).toBe(true);
      expect(res.runAndroid, file).toBe(true);
    }
  });

  it('fails safe to full CI on empty diff, workflow_dispatch, or unknown files', () => {
    expect(classifyChangedFiles([])).toMatchObject({
      runRust: true,
      runFrontend: true,
      runAndroid: true,
      docsOnly: false,
    });
    expect(classifyChangedFiles(['README.md'], { eventName: 'workflow_dispatch' })).toMatchObject({
      runRust: true,
      runFrontend: true,
      runAndroid: true,
      docsOnly: false,
    });
    expect(classifyChangedFiles(['unknown-root-config.toml'])).toMatchObject({
      runRust: true,
      runFrontend: true,
      runAndroid: true,
      docsOnly: false,
    });
  });

  it('executes CLI entrypoint when invoked via relative path or symlink (#622)', () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-ci-filter-entry-'));
    try {
      const filesList = path.join(tmpDir, 'changed.txt');
      fs.writeFileSync(filesList, 'src/App.tsx\n', 'utf8');

      const relOut = execFileSync(
        process.execPath,
        ['./scripts/ci-path-filter.mjs', '--files-file', filesList],
        { cwd: REPO_ROOT, encoding: 'utf8' },
      );
      expect(JSON.parse(relOut.trim())).toMatchObject({ runFrontend: true, runRust: false });

      if (process.platform !== 'win32') {
        const linkPath = path.join(tmpDir, 'ci-path-filter-link.mjs');
        fs.symlinkSync(path.join(REPO_ROOT, 'scripts', 'ci-path-filter.mjs'), linkPath);
        const linkOut = execFileSync(
          process.execPath,
          [linkPath, '--files-file', filesList],
          { cwd: REPO_ROOT, encoding: 'utf8' },
        );
        expect(JSON.parse(linkOut.trim())).toMatchObject({ runFrontend: true, runRust: false });
      }
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });
});
