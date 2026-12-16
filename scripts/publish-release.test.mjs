import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import {
  classifyPublishError,
  collectPublishAssetPaths,
  extractSafeDiagnosticHeaders,
  publishGitHubRelease,
  resolveTokenCandidates,
} from './publish-release.mjs';

const SCRIPTS_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPTS_DIR, '..');

function makeReleaseFixture(baseDir) {
  const assetsDir = path.join(baseDir, 'release-assets');
  fs.mkdirSync(assetsDir, { recursive: true });
  fs.writeFileSync(path.join(assetsDir, 'BinanceCopyMonitor-v2-windows-amd64-setup.exe'), 'exe');
  fs.writeFileSync(path.join(assetsDir, 'SHA256SUMS'), 'abc  BinanceCopyMonitor-v2-windows-amd64-setup.exe\n');
  fs.writeFileSync(path.join(assetsDir, 'latest.json'), '{"version":"0.5.37"}');
  const notesFile = path.join(baseDir, 'release-notes.md');
  fs.writeFileSync(notesFile, '## 更新内容\n- 修复发布流程\n', 'utf8');
  return { assetsDir, notesFile };
}

describe('publish-release (#623)', () => {
  it('collects required release assets and rejects incomplete directories', () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-pub-assets-'));
    try {
      const { assetsDir } = makeReleaseFixture(tmpDir);
      const collected = collectPublishAssetPaths(assetsDir);
      expect(collected.map((p) => path.basename(p))).toEqual([
        'BinanceCopyMonitor-v2-windows-amd64-setup.exe',
        'SHA256SUMS',
        'latest.json',
      ]);

      fs.rmSync(path.join(assetsDir, 'latest.json'));
      expect(() => collectPublishAssetPaths(assetsDir)).toThrow(/latest\.json/);
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('deduplicates token candidates and extracts only safe diagnostic headers', () => {
    expect(resolveTokenCandidates({ GH_TOKEN: 'tok-a', GH_RELEASE_TOKEN: 'tok-a' })).toEqual([
      { source: 'GH_TOKEN', token: 'tok-a' },
    ]);
    expect(resolveTokenCandidates({ GITHUB_TOKEN: 'tok-a', GH_RELEASE_TOKEN: 'tok-b' })).toEqual([
      { source: 'GITHUB_TOKEN', token: 'tok-a' },
      { source: 'GH_RELEASE_TOKEN', token: 'tok-b' },
    ]);

    const diag = extractSafeDiagnosticHeaders(
      [
        'HTTP/2.0 403 Forbidden',
        'x-github-request-id: REQ-1234',
        'x-accepted-github-permissions: contents=write',
        'authorization: Bearer secret-should-not-appear',
        'set-cookie: secret=1',
        '',
        '{"message":"Resource not accessible by integration"}',
      ].join('\r\n'),
    );
    expect(diag).toEqual({
      statusLine: 'HTTP/2.0 403 Forbidden',
      headers: {
        'x-github-request-id': 'REQ-1234',
        'x-accepted-github-permissions': 'contents=write',
      },
    });
    expect(classifyPublishError('HTTP 403: Resource not accessible by integration')).toBe('permission_403');
    expect(classifyPublishError('HTTP 502 Bad Gateway')).toBe('transient');
  });

  it('retries 403 with diagnostics and falls back to GH_RELEASE_TOKEN when GITHUB_TOKEN keeps returning 403', async () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-pub-403-'));
    try {
      const { assetsDir, notesFile } = makeReleaseFixture(tmpDir);
      const calls = [];
      const warns = [];
      const res = await publishGitHubRelease(
        {
          tag: 'v0.5.37',
          repo: 'Aw999Lab/bcm-terminal',
          targetCommitish: 'deadbeef',
          notesFile,
          assetsDir,
          verifyTag: true,
          maxAttempts: 2,
          backoffMs: [0],
          env: { GH_TOKEN: 'primary-tok', GH_RELEASE_TOKEN: 'fallback-tok' },
        },
        {
          sleep: async () => {},
          logger: {
            log: () => {},
            warn: (m) => warns.push(m),
            error: () => {},
          },
          execGh: (args, env) => {
            calls.push({ token: env.GH_TOKEN, args });
            if (args[0] === 'api' && args[2].includes('immutable-releases')) {
              return 'HTTP/2.0 200 OK\r\n\r\n{"enabled":false}';
            }
            if (args[0] === 'api') {
              return 'HTTP/2.0 200 OK\r\nx-github-request-id: ABCD-999\r\n\r\n[]';
            }
            if (args[0] === 'release' && args[1] === 'view') {
              throw new Error('release not found');
            }
            if (args[0] === 'release' && args[1] === 'create' && env.GH_TOKEN === 'primary-tok') {
              throw new Error('HTTP 403: Resource not accessible by integration');
            }
            if (args[0] === 'release' && args[1] === 'create' && env.GH_TOKEN === 'fallback-tok') {
              return 'https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.37\n';
            }
            throw new Error(`Unexpected gh call: ${args.join(' ')}`);
          },
        },
      );

      expect(res).toEqual({
        ok: true,
        mode: 'created',
        tag: 'v0.5.37',
        url: 'https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.37',
        tokenSource: 'GH_RELEASE_TOKEN',
        attempt: 1,
      });
      expect(warns.some((w) => w.includes('ABCD-999') && w.includes('immutableReleases=enabled=false'))).toBe(true);
      expect(calls.some((c) => c.token === 'fallback-tok' && c.args.includes('--verify-tag'))).toBe(true);
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('recovers idempotently via release edit + upload --clobber when release already exists after partial upload', async () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-pub-resume-'));
    try {
      const { assetsDir, notesFile } = makeReleaseFixture(tmpDir);
      let createdOnce = false;
      const executed = [];
      const res = await publishGitHubRelease(
        {
          tag: 'v0.5.37',
          repo: 'Aw999Lab/bcm-terminal',
          targetCommitish: 'deadbeef',
          notesFile,
          assetsDir,
          prerelease: true,
          maxAttempts: 2,
          backoffMs: [0],
          env: { GH_TOKEN: 'tok' },
        },
        {
          sleep: async () => {},
          logger: { log: () => {}, warn: () => {}, error: () => {} },
          execGh: (args) => {
            executed.push(args.slice(0, 3).join(' '));
            if (args[0] === 'release' && args[1] === 'view') {
              if (!createdOnce) throw new Error('release not found');
              return JSON.stringify({
                url: 'https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.37',
                isDraft: false,
                isPrerelease: true,
              });
            }
            if (args[0] === 'release' && args[1] === 'create') {
              createdOnce = true;
              throw new Error('HTTP 502 Bad Gateway during asset upload');
            }
            if (args[0] === 'release' && args[1] === 'edit') {
              return '';
            }
            if (args[0] === 'release' && args[1] === 'upload') {
              expect(args).toContain('--clobber');
              return '';
            }
            throw new Error(`Unexpected gh call: ${args.join(' ')}`);
          },
        },
      );

      expect(res.mode).toBe('updated');
      expect(res.attempt).toBe(2);
      expect(executed).toContain('release edit v0.5.37');
      expect(executed).toContain('release upload v0.5.37');
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('recovers workflow_dispatch prerelease across GH_TOKEN -> GH_RELEASE_TOKEN fallback and clears prerelease flag on stable recovery', async () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-pub-wf-fallback-'));
    try {
      const { assetsDir, notesFile } = makeReleaseFixture(tmpDir);
      let createdByPrimary = false;
      const warnings = [];
      const res = await publishGitHubRelease(
        {
          tag: 'v0.5.37',
          repo: 'Aw999Lab/bcm-terminal',
          targetCommitish: 'deadbeef',
          notesFile,
          assetsDir,
          prerelease: true,
          maxAttempts: 1,
          backoffMs: [0],
          env: { GH_TOKEN: 'secret_primary_tok', GH_RELEASE_TOKEN: 'secret_fallback_tok' },
        },
        {
          sleep: async () => {},
          logger: { log: () => {}, warn: (m) => warnings.push(m), error: () => {} },
          execGh: (args, env) => {
            if (args[0] === 'release' && args[1] === 'view') {
              if (!createdByPrimary) throw new Error('release not found');
              return JSON.stringify({
                url: 'https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.37',
                isDraft: false,
                isPrerelease: true,
              });
            }
            if (args[0] === 'release' && args[1] === 'create') {
              createdByPrimary = true;
              throw new Error(`HTTP 403 upload error using token ${env.GH_TOKEN}`);
            }
            if (args[0] === 'api') {
              return 'HTTP/2.0 200 OK\r\n\r\n{"enabled":false}';
            }
            if (args[0] === 'release' && (args[1] === 'edit' || args[1] === 'upload')) {
              return '';
            }
            throw new Error(`Unexpected gh call: ${args.join(' ')}`);
          },
        },
      );
      expect(res.mode).toBe('updated');
      expect(res.tokenSource).toBe('GH_RELEASE_TOKEN');
      expect(warnings.some((w) => w.includes('secret_primary_tok'))).toBe(false);
      expect(warnings.some((w) => w.includes('<REDACTED_TOKEN>'))).toBe(true);

      // Stable recovery over an existing prerelease passes --prerelease=false
      const editArgsSeen = [];
      const stableRes = await publishGitHubRelease(
        {
          tag: 'v0.5.37',
          repo: 'Aw999Lab/bcm-terminal',
          notesFile,
          assetsDir,
          prerelease: false,
          maxAttempts: 1,
          backoffMs: [0],
          env: { GH_TOKEN: 'tok' },
        },
        {
          sleep: async () => {},
          logger: { log: () => {}, warn: () => {}, error: () => {} },
          execGh: (args) => {
            if (args[0] === 'release' && args[1] === 'view') {
              return JSON.stringify({
                url: 'https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.37',
                isDraft: false,
                isPrerelease: true,
              });
            }
            if (args[0] === 'release' && args[1] === 'edit') {
              editArgsSeen.push(...args);
              return '';
            }
            if (args[0] === 'release' && args[1] === 'upload') {
              return '';
            }
            throw new Error(`Unexpected call: ${args.join(' ')}`);
          },
        },
      );
      expect(stableRes.mode).toBe('updated');
      expect(editArgsSeen).toContain('--prerelease=false');
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('rejects existing draft release without overwriting', async () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-pub-draft-'));
    try {
      const { assetsDir, notesFile } = makeReleaseFixture(tmpDir);
      await expect(
        publishGitHubRelease(
          {
            tag: 'v0.5.37',
            repo: 'Aw999Lab/bcm-terminal',
            notesFile,
            assetsDir,
            maxAttempts: 2,
            backoffMs: [0],
            env: { GH_TOKEN: 'tok' },
          },
          {
            sleep: async () => {},
            logger: { log: () => {}, warn: () => {}, error: () => {} },
            execGh: (args) => {
              if (args[0] === 'release' && args[1] === 'view') {
                return JSON.stringify({ url: 'https://example.com', isDraft: true, isPrerelease: false });
              }
              throw new Error(`Unexpected call: ${args.join(' ')}`);
            },
          },
        ),
      ).rejects.toThrow(/草稿 Release/);
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('activates CLI entrypoint via relative path without silently exiting', () => {
    const res = spawnSync(
      process.execPath,
      [
        './scripts/publish-release.mjs',
        '--tag',
        'v0.5.37',
        '--repo',
        'Aw999Lab/bcm-terminal',
        '--notes-file',
        'nonexistent-notes.md',
        '--assets-dir',
        'nonexistent-dir',
      ],
      { cwd: REPO_ROOT, encoding: 'utf8', env: { ...process.env, GH_TOKEN: 'dummy' } },
    );
    expect(res.status).not.toBe(0);
    expect(res.stderr).toContain('Release notes file does not exist');
  });

  it('passes custom Simplified Chinese --title (from title option) to gh release create and edit (#624)', async () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-pub-title-'));
    try {
      const { assetsDir, notesFile } = makeReleaseFixture(tmpDir);
      const calls = [];
      const customTitle = 'BCM Terminal v0.5.38：配置备份与脱敏诊断闭环';
      await publishGitHubRelease(
        {
          tag: 'v0.5.38',
          title: customTitle,
          repo: 'Aw999Lab/bcm-terminal',
          targetCommitish: 'deadbeef',
          notesFile,
          assetsDir,
          env: { GH_TOKEN: 'tok' },
        },
        {
          sleep: async () => {},
          logger: { log: () => {}, warn: () => {}, error: () => {} },
          execGh: (args) => {
            calls.push(args);
            if (args[0] === 'release' && args[1] === 'view') {
              throw new Error('release not found');
            }
            if (args[0] === 'release' && args[1] === 'create') {
              return 'https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.38\n';
            }
            throw new Error(`Unexpected call: ${args.join(' ')}`);
          },
        },
      );
      const createCall = calls.find((a) => a[0] === 'release' && a[1] === 'create');
      expect(createCall).toBeDefined();
      const titleIdx = createCall.indexOf('--title');
      expect(titleIdx).toBeGreaterThan(-1);
      expect(createCall[titleIdx + 1]).toBe(customTitle);
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });
});
