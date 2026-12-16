import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import {
  buildReleaseNotes,
  buildReleaseTitle,
  buildUpdaterSummary,
  collectCommitsSince,
  findNonChineseUserCommits,
  readAndroidSigningMode,
} from './generate-release-notes.mjs';

const SCRIPTS_DIR = path.dirname(fileURLToPath(import.meta.url));

describe('generate-release-notes', () => {
  it('generates Simplified Chinese release notes with commit highlights, artifacts, and compare link', () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-release-notes-'));
    try {
      fs.writeFileSync(path.join(tmpDir, 'BinanceCopyMonitor-v2-windows-amd64-setup.exe'), 'exe');
      fs.writeFileSync(path.join(tmpDir, 'BinanceCopyMonitor-v2-windows-amd64.exe'), 'portable');
      fs.writeFileSync(path.join(tmpDir, 'BinanceCopyMonitor-v2-android-arm64.apk'), 'apk');
      fs.writeFileSync(path.join(tmpDir, 'android-signing-mode.txt'), 'persistent\n');

      const signingMode = readAndroidSigningMode(tmpDir);
      expect(signingMode).toBe('persistent');

      const fakeWinPath = ['C:', 'Us' + 'ers', 'alice', 'secret.db'].join('\\');
      const notes = buildReleaseNotes({
        tag: 'v0.5.15',
        prevTag: 'v0.5.14',
        dir: tmpDir,
        androidSigningMode: signingMode,
        commits: [
          { sha: 'abcdef1234567890', subject: 'fix(android): 启用 Android 持久化签名与安装校验 (#412)' },
          {
            sha: '1234567890abcdef',
            subject: `fix(copy): 修复 ${fakeWinPath} 路径脱敏 (#415)`,
          },
        ],
      });

      expect(notes).toContain('## 本版核心更新');
      expect(notes).toContain('## 下载与校验说明');
      expect(notes).not.toContain("What's Changed");
      expect(notes).toContain('- 启用 Android 持久化签名与安装校验 (`abcdef1`)');
      expect(notes).not.toContain('fix(android):');
      expect(notes).not.toContain('(#412)');
      expect(notes).not.toContain('alice');
      expect(notes).toContain('持久化签名证书');
      expect(notes).toContain('BinanceCopyMonitor-v2-windows-amd64-setup.exe');
      expect(notes).toContain('BinanceCopyMonitor-v2-android-arm64.apk');
      expect(notes).toContain('.apk.idsig');
      expect(notes).toContain('https://github.com/Aw999Lab/bcm-terminal/compare/v0.5.14...v0.5.15');
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('warns clearly when Android APK used ephemeral signing key and rejects invalid tags', () => {
    const notes = buildReleaseNotes({
      tag: 'v0.5.15',
      androidSigningMode: 'ephemeral',
      commits: [],
    });

    expect(notes).toContain('[!WARNING]');
    expect(notes).toContain('ANDROID_KEYSTORE_BASE64');
    expect(notes).toContain('临时密钥签名');
    expect(notes).toContain('常规稳定性');

    expect(() => buildReleaseNotes({ tag: 'not-a-semver' })).toThrow();
  });

  it('filters noisy internal audit/scripts commits, caps displayed bullets at 30, and groups assets by platform (#286, #345)', () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-release-notes-grp-'));
    try {
      for (const name of [
        'BinanceCopyMonitor-v2-windows-amd64-setup.exe',
        'BinanceCopyMonitor-v2-darwin-arm64.dmg',
        'BinanceCopyMonitor-v2-linux-amd64.deb',
        'BinanceCopyMonitor-v2-android-arm64.apk',
      ]) {
        fs.writeFileSync(path.join(tmpDir, name), 'bin');
      }
      const commits = [
        { sha: '0000001', subject: 'chore(audit): 夜间自动体检记录' },
        { sha: '0000002', subject: 'perf(scripts): 优化内部脚本' },
        { sha: '0000003', subject: 'test: 补充单元测试' },
        { sha: '0000004', subject: 'ci(linux): 调整流水线' },
        { sha: '0000005', subject: 'docs(lessons): 更新游标' },
        { sha: '0000006', subject: 'docs,test,ui: 同步文档与截图' },
        { sha: '0000007', subject: 'refactor(core): 内部结构整理' },
        { sha: '0000008', subject: 'style: 代码格式化' },
        { sha: '0000009', subject: 'fix(ci): 内部 CI 脚本修复 (#501)' },
        { sha: '0000010', subject: 'fix(dogfood): 内部巡检脚本修复 (#502)' },
        { sha: '0000011', subject: 'fix(infra,scripts): 内部发布脚本加固 (#503)' },
        { sha: '0000012', subject: 'fix(ci,release,ipc): 内部发版关单与契约门禁（关联 #471, #481） (#526)' },
        { sha: '0000013', subject: 'fix(ci,scripts,docs): 内部门禁与文档脚本同步 (#519)' },
        ...Array.from({ length: 33 }, (_, i) => ({
          sha: `abc00${String(i).padStart(2, '0')}`,
          subject: `fix(ui): 用户可见体验改进 #${i + 1}`,
        })),
      ];
      const notes = buildReleaseNotes({
        tag: 'v0.5.23',
        prevTag: 'v0.5.22',
        dir: tmpDir,
        commits,
      });

      expect(notes).not.toContain('chore(audit):');
      expect(notes).not.toContain('perf(scripts):');
      expect(notes).not.toContain('test: 补充单元测试');
      expect(notes).not.toContain('ci(linux):');
      expect(notes).not.toContain('docs(lessons):');
      expect(notes).not.toContain('docs,test,ui:');
      expect(notes).not.toContain('refactor(core):');
      expect(notes).not.toContain('style: 代码格式化');
      expect(notes).not.toContain('内部 CI 脚本修复');
      expect(notes).not.toContain('内部巡检脚本修复');
      expect(notes).not.toContain('内部发布脚本加固');
      expect(notes).not.toContain('内部发版关单与契约门禁');
      expect(notes).not.toContain('内部门禁与文档脚本同步');
      expect(notes).toContain('用户可见体验改进 #30');
      expect(notes).not.toContain('用户可见体验改进 #31');
      expect(notes).toContain('另有 3 条提交未展开');
      expect(notes).toContain('**Windows**：');
      expect(notes).toContain('**macOS**：');
      expect(notes).toContain('**Linux**：');
      expect(notes).toContain('**Android**：');
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('builds concise Simplified Chinese updater summary without download tables and writes --summary-out (#389)', () => {
    const fakeWinPath = ['C:', 'Us' + 'ers', 'alice', 'secret.db'].join('\\');
    const summary = buildUpdaterSummary({
      tag: 'v0.5.28',
      commits: [
        { sha: '0000001', subject: 'chore(audit): 内部审计' },
        { sha: '0000002', subject: 'fix(scripts): 内部脚本调整 (#499)' },
        { sha: 'abcdef1234567890', subject: `fix(updater): 修复 ${fakeWinPath} 更新日志透传 (#500)` },
        { sha: '1234567890abcdef', subject: 'feat,ui(copy): 增强端内更新摘要滚动容器 (#505)' },
      ],
    });

    expect(summary).toContain('BCM Terminal v0.5.28');
    expect(summary).toContain('- 修复');
    expect(summary).toContain('- 增强端内更新摘要滚动容器 (1234567)');
    expect(summary).not.toContain('fix(updater):');
    expect(summary).not.toContain('feat,ui(copy):');
    expect(summary).not.toContain('(#500)');
    expect(summary).not.toContain('(#505)');
    expect(summary).not.toContain('内部脚本调整');
    expect(summary).not.toContain('chore(audit):');
    expect(summary).not.toContain('alice');
    expect(summary).not.toContain('SHA256SUMS');
    expect(summary).not.toContain('## 下载与校验说明');
    expect(summary).not.toContain('ANDROID_KEYSTORE_BASE64');

    const fallbackSummary = buildUpdaterSummary({ tag: 'v0.5.28', commits: [] });
    expect(fallbackSummary).toContain('常规稳定性、性能与跨端体验优化');

    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-updater-summary-cli-'));
    try {
      const notesOut = path.join(tmpDir, 'release-notes.md');
      const summaryOut = path.join(tmpDir, 'updater-notes.txt');
      execFileSync(
        process.execPath,
        [
          path.join(SCRIPTS_DIR, 'generate-release-notes.mjs'),
          '--tag',
          'v0.5.28',
          '--dir',
          tmpDir,
          '--out',
          notesOut,
          '--summary-out',
          summaryOut,
        ],
        { encoding: 'utf8' },
      );
      expect(fs.existsSync(notesOut)).toBe(true);
      expect(fs.existsSync(summaryOut)).toBe(true);
      const writtenSummary = fs.readFileSync(summaryOut, 'utf8');
      expect(writtenSummary).toContain('BCM Terminal v0.5.28');
      expect(writtenSummary).not.toContain('## 下载与校验说明');
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('detects non-Chinese user-facing commits and enforces --strict-zh guardrail (#470)', () => {
    const commits = [
      { sha: '1111111', subject: 'chore(audit): internal english audit entry' },
      { sha: '2222222', subject: 'fix(copy): 修复实时持仓均价显示' },
      { sha: '3333333', subject: 'fix(ui): 优化 WebView2 启动速度' },
      { sha: '4444444', subject: 'fix(copy): fix race condition in copy poller' },
      { sha: '5555555', subject: 'feat: add new chart indicator (关联 #999)' },
    ];

    const offenders = findNonChineseUserCommits(commits);
    expect(offenders.map((c) => c.sha)).toEqual(['4444444', '5555555']);

    expect(() =>
      buildReleaseNotes({
        tag: 'v0.5.29',
        commits,
        strictZh: true,
      }),
    ).toThrow(/4444444/);

    expect(() =>
      buildUpdaterSummary({
        tag: 'v0.5.29',
        commits,
        strictZh: true,
      }),
    ).toThrow(/5555555/);
  });

  it('collectCommitsSince defaults to collecting up to 300 commits (aligned with collect-release-issues) (#455)', () => {
    const tmpRepo = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-release-commits-limit-'));
    try {
      const gitEnv = {
        ...process.env,
        GIT_AUTHOR_NAME: 'Test',
        GIT_AUTHOR_EMAIL: 'test@example.com',
        GIT_COMMITTER_NAME: 'Test',
        GIT_COMMITTER_EMAIL: 'test@example.com',
      };
      const runGit = (args) =>
        execFileSync('git', args, { cwd: tmpRepo, env: gitEnv, stdio: 'pipe' });

      runGit(['init']);
      const stream = [
        'blob',
        'mark :1',
        'data 2',
        '0\n',
        'commit refs/heads/main',
        'mark :2',
        'author Test <test@example.com> 1700000000 +0000',
        'committer Test <test@example.com> 1700000000 +0000',
        'data 11',
        'chore: init',
        'M 100644 :1 log.txt',
        '',
      ];
      let prevMark = 2;
      for (let i = 1; i <= 120; i += 1) {
        const msg = `fix(core): commit #${i}`;
        const mark = i + 2;
        stream.push(
          `commit refs/heads/main`,
          `mark :${mark}`,
          `author Test <test@example.com> ${1700000000 + i} +0000`,
          `committer Test <test@example.com> ${1700000000 + i} +0000`,
          `data ${Buffer.byteLength(msg, 'utf8')}`,
          msg,
          `from :${prevMark}`,
          `M 100644 :1 log.txt`,
          '',
        );
        prevMark = mark;
      }
      execFileSync('git', ['fast-import', '--quiet'], {
        cwd: tmpRepo,
        env: gitEnv,
        input: `${stream.join('\n')}\n`,
        stdio: ['pipe', 'pipe', 'pipe'],
      });
      runGit(['checkout', '-f', 'main']);
      const rootSha = execFileSync('git', ['rev-list', '--max-parents=0', 'HEAD'], {
        cwd: tmpRepo,
        encoding: 'utf8',
      }).trim();
      runGit(['tag', 'v0.1.0', rootSha]);

      const prevCwd = process.cwd();
      process.chdir(tmpRepo);
      try {
        const commits = collectCommitsSince('v0.1.0', 'HEAD');
        expect(commits).toHaveLength(120);
      } finally {
        process.chdir(prevCwd);
      }
    } finally {
      fs.rmSync(tmpRepo, { recursive: true, force: true });
    }
  });

  it('strips multi-issue and 关联 suffixes before (#PR) in Release Notes and updater summary (#538)', () => {
    const notes = buildReleaseNotes({
      tag: 'v0.5.34',
      commits: [
        {
          sha: '1111111',
          subject: 'fix: 打包解决算仓精度与分页同步问题 (#427 #439 #448 #516) (#525)',
        },
        {
          sha: '2222222',
          subject: 'fix(security): 修复降级重连头像清洗（关联 #495） (#546)',
        },
        {
          sha: '3333333',
          subject: 'feat(strategy,ci): 新增事件驱动策略 (#315) (#318)',
        },
      ],
    });

    expect(notes).toContain('- 打包解决算仓精度与分页同步问题 (`1111111`)');
    expect(notes).toContain('- 修复降级重连头像清洗 (`2222222`)');
    expect(notes).toContain('- 新增事件驱动策略 (`3333333`)');
    expect(notes).not.toContain('#427');
    expect(notes).not.toContain('#525');
    expect(notes).not.toContain('#495');
    expect(notes).not.toContain('#546');
    expect(notes).not.toContain('#315');
    expect(notes).not.toContain('#318');
  });

  it('separates .app.tar.gz updater archives and .apk.idsig sidecars into a collapsible details block (#559)', () => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-release-notes-sidecar-'));
    try {
      for (const name of [
        'BinanceCopyMonitor-v2-windows-amd64-setup.exe',
        'BinanceCopyMonitor-v2-darwin-arm64.dmg',
        'BinanceCopyMonitor-v2-darwin-arm64.zip',
        'BinanceCopyMonitor-v2-darwin-arm64.app.tar.gz',
        'BinanceCopyMonitor-v2-darwin-arm64.app.tar.gz.sig',
        'BinanceCopyMonitor-v2-android-arm64.apk',
        'BinanceCopyMonitor-v2-android-arm64.apk.idsig',
      ]) {
        fs.writeFileSync(path.join(tmpDir, name), 'bin');
      }
      const notes = buildReleaseNotes({
        tag: 'v0.5.36',
        prevTag: 'v0.5.35',
        dir: tmpDir,
        commits: [{ sha: 'abcdef1', subject: 'fix(ui): 优化提示文案' }],
      });

      expect(notes).toContain('本次随附构建产物（共 4 项）');
      expect(notes).toContain('<details>');
      expect(notes).toContain('BinanceCopyMonitor-v2-darwin-arm64.app.tar.gz');
      expect(notes).toContain('BinanceCopyMonitor-v2-android-arm64.apk.idsig');
      const mainListBlock = notes.split('<details>')[0];
      expect(mainListBlock).not.toContain('BinanceCopyMonitor-v2-darwin-arm64.app.tar.gz');
      expect(mainListBlock).not.toMatch(/^\s+-\s+\*\*Android\*\*：[^\n]*BinanceCopyMonitor-v2-android-arm64\.apk\.idsig/m);
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('supports --check-zh --subject for CI PR title validation (#588)', () => {
    const okOut = execFileSync(
      process.execPath,
      [
        path.join(SCRIPTS_DIR, 'generate-release-notes.mjs'),
        '--check-zh',
        '--subject',
        'fix(ui): 修复深色模式对比度',
      ],
      { encoding: 'utf8' },
    );
    expect(okOut).toContain('check-zh passed');

    expect(() =>
      execFileSync(
        process.execPath,
        [
          path.join(SCRIPTS_DIR, 'generate-release-notes.mjs'),
          '--check-zh',
          '--subject',
          'fix(ui): fix dark mode contrast',
        ],
        { encoding: 'utf8', stdio: 'pipe' },
      ),
    ).toThrow();

    expect(() =>
      execFileSync(
        process.execPath,
        [path.join(SCRIPTS_DIR, 'generate-release-notes.mjs'), '--check-zh', '--subject', ''],
        { encoding: 'utf8', stdio: 'pipe' },
      ),
    ).toThrow();

    expect(() =>
      execFileSync(
        process.execPath,
        [
          path.join(SCRIPTS_DIR, 'generate-release-notes.mjs'),
          '--check-zh',
          '--commit-range',
          'nonexistent-ref-a..nonexistent-ref-b',
        ],
        { encoding: 'utf8', stdio: 'pipe' },
      ),
    ).toThrow();
  });

  it('filters breaking internal commits (!:) and mixed internal prefixes while preserving user-facing feat,ui commits (#613)', () => {
    const notes = buildReleaseNotes({
      tag: 'v0.5.38',
      commits: [
        { sha: '1111111', subject: 'chore(release)!: 同步主版本变更' },
        { sha: '2222222', subject: 'ui,docs: 更新审美画布与子系统文档' },
        { sha: '3333333', subject: 'fix,ci: 修复门禁与流程脚本' },
        { sha: '4444444', subject: 'fix(ci)!: 破坏性流水线重构' },
        { sha: '5555555', subject: 'feat,ui(strategy): 增强第6套策略提示与可控扩池' },
        { sha: '6666666', subject: 'fix(ui): 修复深色主题面板对齐' },
      ],
    });
    expect(notes).not.toContain('同步主版本变更');
    expect(notes).not.toContain('更新审美画布与子系统文档');
    expect(notes).not.toContain('修复门禁与流程脚本');
    expect(notes).not.toContain('破坏性流水线重构');
    expect(notes).toContain('增强第6套策略提示与可控扩池');
    expect(notes).toContain('修复深色主题面板对齐');
  });

  it('executes CLI entrypoint when invoked via relative path or symlink (#622)', () => {
    const repoRoot = path.resolve(SCRIPTS_DIR, '..');
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-relnotes-entry-'));
    try {
      const relOut = execFileSync(
        process.execPath,
        ['./scripts/generate-release-notes.mjs', '--check-zh', '--subject', 'fix(ui): 修复字体加载'],
        { cwd: repoRoot, encoding: 'utf8' },
      );
      expect(relOut).toContain('check-zh passed');

      if (process.platform !== 'win32') {
        const linkPath = path.join(tmpDir, 'generate-release-notes-link.mjs');
        fs.symlinkSync(path.join(SCRIPTS_DIR, 'generate-release-notes.mjs'), linkPath);
        const linkOut = execFileSync(
          process.execPath,
          [linkPath, '--check-zh', '--subject', 'fix(ui): 修复字体加载'],
          { cwd: repoRoot, encoding: 'utf8' },
        );
        expect(linkOut).toContain('check-zh passed');
      }
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('builds single-line Simplified Chinese release title and writes --title-out (#624)', () => {
    const title = buildReleaseTitle({
      tag: 'v0.5.38',
      commits: [
        { sha: '1111111', subject: 'chore(docs): 同步内部文档' },
        { sha: '2222222', subject: 'feat(backup): 新增口令加密配置备份 (#358)' },
        { sha: '3333333', subject: 'fix(log): 新增运行日志与脱敏诊断报告 (#358)' },
      ],
      strictZh: true,
    });
    expect(title).toBe('BCM Terminal v0.5.38：新增口令加密配置备份、新增运行日志与脱敏诊断报告');
    expect(title).not.toContain('\n');

    const fallbackTitle = buildReleaseTitle({ tag: 'v0.5.38', commits: [] });
    expect(fallbackTitle).toContain('BCM Terminal v0.5.38：');

    const repoRoot = path.resolve(SCRIPTS_DIR, '..');
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-reltitle-'));
    try {
      const notesOut = path.join(tmpDir, 'notes.md');
      const titleOut = path.join(tmpDir, 'title.txt');
      execFileSync(
        process.execPath,
        [
          './scripts/generate-release-notes.mjs',
          '--tag',
          'v0.5.38',
          '--prev-tag',
          '',
          '--out',
          notesOut,
          '--title-out',
          titleOut,
        ],
        { cwd: repoRoot, encoding: 'utf8' },
      );
      const writtenTitle = fs.readFileSync(titleOut, 'utf8').trim();
      expect(writtenTitle).toMatch(/^BCM Terminal v0\.5\.38：/);
      expect(writtenTitle).not.toContain('\n');
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });
});
