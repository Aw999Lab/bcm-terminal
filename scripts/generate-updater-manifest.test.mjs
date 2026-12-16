import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { buildUpdaterManifest, normalizeTagAndVersion } from './generate-updater-manifest.mjs';

const SCRIPTS_DIR = path.dirname(fileURLToPath(import.meta.url));

describe('generate-updater-manifest', () => {
  it('normalizes tag and semver cleanly', () => {
    expect(normalizeTagAndVersion('v0.4.5')).toEqual({ tag: 'v0.4.5', version: '0.4.5' });
    expect(normalizeTagAndVersion('0.4.5')).toEqual({ tag: 'v0.4.5', version: '0.4.5' });
    expect(() => normalizeTagAndVersion('')).toThrow();
  });

  it('builds Tauri latest.json manifest from .sig artifacts with trimmed signatures', () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-updater-manifest-'));
    try {
      fs.writeFileSync(path.join(tmpDir, 'BinanceCopyMonitor-v2-windows-amd64-setup.exe'), 'exe-bin');
      fs.writeFileSync(
        path.join(tmpDir, 'BinanceCopyMonitor-v2-windows-amd64-setup.exe.sig'),
        'sig-win-x64\n',
      );
      fs.writeFileSync(path.join(tmpDir, 'BinanceCopyMonitor-v2-darwin-arm64.app.tar.gz'), 'mac-bin');
      fs.writeFileSync(
        path.join(tmpDir, 'BinanceCopyMonitor-v2-darwin-arm64.app.tar.gz.sig'),
        '  sig-mac-arm64  ',
      );

      const manifest = buildUpdaterManifest({
        dir: tmpDir,
        rawTag: 'v0.4.5',
        pubDate: '2026-12-06T16:45:00.000Z',
      });

      expect(manifest.version).toBe('0.4.5');
      expect(manifest.notes).toContain('BCM Terminal v0.4.5');
      expect(manifest.notes).not.toContain('BinanceCopyMonitor-v2');
      expect(manifest.pub_date).toBe('2026-12-06T16:45:00.000Z');
      expect(manifest.platforms['windows-x86_64']).toEqual({
        signature: 'sig-win-x64',
        url: 'https://github.com/Aw999Lab/bcm-terminal/releases/download/v0.4.5/BinanceCopyMonitor-v2-windows-amd64-setup.exe',
      });
      expect(manifest.platforms['darwin-aarch64']).toEqual({
        signature: 'sig-mac-arm64',
        url: 'https://github.com/Aw999Lab/bcm-terminal/releases/download/v0.4.5/BinanceCopyMonitor-v2-darwin-arm64.app.tar.gz',
      });
      expect(manifest.platforms['windows-aarch64']).toBeUndefined();
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('passes --notes and --notes-file through CLI and redacts leaked home paths (#389)', () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-updater-notes-cli-'));
    try {
      const assetDir = path.join(tmpDir, 'assets');
      fs.mkdirSync(assetDir, { recursive: true });
      fs.writeFileSync(path.join(assetDir, 'BinanceCopyMonitor-v2-windows-amd64-setup.exe'), 'exe-bin');
      fs.writeFileSync(path.join(assetDir, 'BinanceCopyMonitor-v2-windows-amd64-setup.exe.sig'), 'sig-win-x64\n');

      const cliScript = path.join(SCRIPTS_DIR, 'generate-updater-manifest.mjs');
      const outInline = path.join(tmpDir, 'latest-inline.json');
      const fakeWinPath = ['C:', 'Us' + 'ers', 'alice', 'secret.txt'].join('\\');
      execFileSync(
        process.execPath,
        [
          cliScript,
          '--dir',
          assetDir,
          '--tag',
          'v0.5.28',
          '--notes',
          `修复端内更新日志透传 (${fakeWinPath})`,
          '--out',
          outInline,
        ],
        { encoding: 'utf8' },
      );
      const inlineManifest = JSON.parse(fs.readFileSync(outInline, 'utf8'));
      expect(inlineManifest.notes).toContain('修复端内更新日志透传');
      expect(inlineManifest.notes).not.toContain('alice');

      const notesFile = path.join(tmpDir, 'updater-notes.txt');
      fs.writeFileSync(notesFile, 'BCM Terminal v0.5.28 核心更新：\n- 新增实时更新摘要\n', 'utf8');
      const outFromFile = path.join(tmpDir, 'latest-file.json');
      execFileSync(
        process.execPath,
        [cliScript, '--dir', assetDir, '--tag', 'v0.5.28', '--notes-file', notesFile, '--out', outFromFile],
        { encoding: 'utf8' },
      );
      const fileManifest = JSON.parse(fs.readFileSync(outFromFile, 'utf8'));
      expect(fileManifest.notes).toBe('BCM Terminal v0.5.28 核心更新：\n- 新增实时更新摘要');

      const missingRes = spawnSync(
        process.execPath,
        [
          cliScript,
          '--dir',
          assetDir,
          '--tag',
          'v0.5.28',
          '--notes-file',
          path.join(tmpDir, 'nonexistent-notes.txt'),
          '--out',
          path.join(tmpDir, 'latest-missing.json'),
        ],
        { encoding: 'utf8' },
      );
      expect(missingRes.status).not.toBe(0);
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('executes CLI entrypoint when invoked via relative path or symlink (#622)', () => {
    const repoRoot = path.resolve(SCRIPTS_DIR, '..');
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-updater-entry-'));
    try {
      const assetDir = path.join(tmpDir, 'assets');
      fs.mkdirSync(assetDir, { recursive: true });
      fs.writeFileSync(path.join(assetDir, 'BinanceCopyMonitor-v2-windows-amd64-setup.exe'), 'exe-bin');
      fs.writeFileSync(path.join(assetDir, 'BinanceCopyMonitor-v2-windows-amd64-setup.exe.sig'), 'sig-win-x64\n');

      const outRel = path.join(tmpDir, 'latest-rel.json');
      execFileSync(
        process.execPath,
        ['./scripts/generate-updater-manifest.mjs', '--dir', assetDir, '--tag', 'v0.5.37', '--out', outRel],
        { cwd: repoRoot, encoding: 'utf8' },
      );
      expect(JSON.parse(fs.readFileSync(outRel, 'utf8')).version).toBe('0.5.37');

      if (process.platform !== 'win32') {
        const linkPath = path.join(tmpDir, 'generate-updater-manifest-link.mjs');
        fs.symlinkSync(path.join(SCRIPTS_DIR, 'generate-updater-manifest.mjs'), linkPath);
        const outLink = path.join(tmpDir, 'latest-link.json');
        execFileSync(
          process.execPath,
          [linkPath, '--dir', assetDir, '--tag', 'v0.5.37', '--out', outLink],
          { cwd: repoRoot, encoding: 'utf8' },
        );
        expect(JSON.parse(fs.readFileSync(outLink, 'utf8')).version).toBe('0.5.37');
      }
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });
});
