import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { redactHomePaths } from './dogfood/lib/redact.mjs';
import { DEFAULT_REPO, normalizeTagAndVersion } from './generate-updater-manifest.mjs';
import { writeFileAtomic } from './lib/atomic-fs.mjs';
import { isCliEntrypoint, parseCliArgs } from './lib/cli-args.mjs';

export function readAndroidSigningMode(dir) {
  if (!dir) return 'unknown';
  const modeFile = path.join(dir, 'android-signing-mode.txt');
  if (!fs.existsSync(modeFile)) return 'unknown';
  const raw = fs.readFileSync(modeFile, 'utf8').trim();
  if (raw === 'persistent' || raw === 'ephemeral') {
    return raw;
  }
  return 'unknown';
}

export function collectReleaseAssets(dir) {
  if (!dir || !fs.existsSync(dir)) {
    return [];
  }
  return fs
    .readdirSync(dir, { withFileTypes: true })
    .filter(
      (entry) =>
        entry.isFile() &&
        entry.name.startsWith('BinanceCopyMonitor-v2-') &&
        !entry.name.endsWith('.sig'),
    )
    .map((entry) => entry.name)
    .sort();
}

export function findPreviousTag(currentTag) {
  try {
    let targetRef = 'HEAD';
    if (currentTag) {
      try {
        execFileSync('git', ['rev-parse', '--verify', '--quiet', `refs/tags/${currentTag}`], {
          stdio: 'ignore',
        });
        targetRef = `${currentTag}^`;
      } catch {
        console.warn(
          `[generate-release-notes] Tag refs/tags/${currentTag} not found locally; resolving previous tag from HEAD`,
        );
        targetRef = 'HEAD';
      }
    }
    const prev = execFileSync(
      'git',
      ['describe', '--tags', '--abbrev=0', '--match', 'v*', targetRef],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] },
    ).trim();
    if (prev && prev !== currentTag) {
      return prev;
    }
  } catch (err) {
    console.warn(
      `[generate-release-notes] git describe failed (${redactHomePaths(err instanceof Error ? err.message : String(err))}); falling back to sorted tags`,
    );
  }

  try {
    const out = execFileSync('git', ['tag', '--list', 'v*', '--sort=-v:refname'], {
      encoding: 'utf8',
    });
    const tags = out
      .split(/\r?\n/)
      .map((t) => t.trim())
      .filter(Boolean);
    const idx = tags.indexOf(currentTag);
    if (idx >= 0) {
      return tags[idx + 1] || '';
    }
    return tags.find((t) => t !== currentTag) || '';
  } catch (err) {
    console.warn(
      `[generate-release-notes] git tag --list failed: ${redactHomePaths(err instanceof Error ? err.message : String(err))}`,
    );
    return '';
  }
}

export function collectCommitsSince(prevTag, currentTag = '', limit = 300) {
  try {
    let endRef = 'HEAD';
    if (currentTag) {
      try {
        execFileSync('git', ['rev-parse', '--verify', '--quiet', `refs/tags/${currentTag}`], {
          stdio: 'ignore',
        });
        endRef = currentTag;
      } catch {
        console.warn(
          `[generate-release-notes] Tag refs/tags/${currentTag} not found locally; collecting commits up to HEAD`,
        );
        endRef = 'HEAD';
      }
    }
    const range = prevTag ? `${prevTag}..${endRef}` : endRef;
    const out = execFileSync(
      'git',
      ['log', '--no-merges', `-n`, String(limit), '--pretty=format:%H%x09%s', range],
      { encoding: 'utf8' },
    );
    return out
      .split(/\r?\n/)
      .filter(Boolean)
      .map((line) => {
        const tabIdx = line.indexOf('\t');
        if (tabIdx === -1) return { sha: '', subject: line.trim() };
        return {
          sha: line.slice(0, tabIdx).trim(),
          subject: line.slice(tabIdx + 1).trim(),
        };
      })
      .filter((c) => c.subject.length > 0);
  } catch (err) {
    console.warn(
      `[generate-release-notes] git log failed: ${redactHomePaths(err instanceof Error ? err.message : String(err))}`,
    );
    return [];
  }
}

const INTERNAL_COMMIT_SUBJECT_RE =
  /^(?:(?:(?:ui)(?:\s*\([^)]*\))?\s*,\s*)*(?:chore|ci|build|style|test|docs|refactor)(?:\s*\([^)]*\))?(?:\s*,\s*(?:chore|ci|build|style|test|docs|refactor|ui)(?:\s*\([^)]*\))?)*\s*!?:|(?:fix|perf)(?:\s*\([^)]*\))?(?:\s*,\s*(?:chore|ci|build|style|test|docs|refactor)(?:\s*\([^)]*\))?)*\s*,\s*(?:chore|ci|build|style|test|docs|refactor)(?:\s*\([^)]*\))?(?:\s*,\s*(?:chore|ci|build|style|test|docs|refactor|ui)(?:\s*\([^)]*\))?)*\s*!?:|(?:fix|perf)\s*\(\s*(?:audit|ci|infra|scripts?|dogfood|sidecar|workflows?|release|门禁|ipc|docs?|tests?|build|lint|gates?|invariants?)(?:\s*,\s*(?:audit|ci|infra|scripts?|dogfood|sidecar|workflows?|release|门禁|ipc|docs?|tests?|build|lint|gates?|invariants?))*\s*\)\s*!?:)/i;
const CONVENTIONAL_PREFIX_RE =
  /^[a-z]+(?:\s*\([^)]*\))?(?:\s*,\s*[a-z]+(?:\s*\([^)]*\))?)*!?:\s*/i;
const TRAILING_ISSUE_OR_PR_SUFFIX_RE =
  /(?:\s*[（(]\s*(?:(?:关联|修复|解决|关闭|closes?|fix(?:e[sd])?|resolve[sd]?|refs?)\s*:?\s*)?#[1-9]\d*(?:\s*(?:[,，、&]|\band\b|\b和\b|\b与\b|\s)\s*#[1-9]\d*)*\s*[)）]\s*)+$/i;
const CHINESE_CHAR_RE = /[\u4e00-\u9fff]/;
const MAX_DISPLAY_COMMITS = 30;
const MAX_UPDATER_COMMITS = 20;

export function hasChineseText(text) {
  return CHINESE_CHAR_RE.test(String(text || ''));
}

function isUserFacingCommit(commit) {
  const subject = String(commit?.subject || '').trim();
  if (!subject) return false;
  return !INTERNAL_COMMIT_SUBJECT_RE.test(subject);
}

export function findNonChineseUserCommits(commits) {
  return (Array.isArray(commits) ? commits : []).filter((commit) => {
    if (!isUserFacingCommit(commit)) return false;
    const stripped = String(commit?.subject || '')
      .trim()
      .replace(CONVENTIONAL_PREFIX_RE, '')
      .replace(TRAILING_ISSUE_OR_PR_SUFFIX_RE, '');
    return !hasChineseText(stripped);
  });
}

function assertChineseUserCommits(commits, strictZh) {
  const offenders = findNonChineseUserCommits(commits);
  if (offenders.length === 0) return;
  const preview = offenders
    .map((c) => `${String(c?.sha || '').slice(0, 7) || 'unknown'}: ${String(c?.subject || '').trim()}`)
    .join('; ');
  if (strictZh) {
    throw new Error(
      `Non-Chinese user-facing commit(s) violate AGENTS.md §5.5: ${preview}`,
    );
  }
  console.warn(
    `[release-notes] WARNING: detected ${offenders.length} non-Chinese user-facing commit(s) (${preview})`,
  );
}

function collectVisibleUserCommits(commits, maxDisplay = MAX_DISPLAY_COMMITS) {
  const userCommits = (Array.isArray(commits) ? commits : []).filter(isUserFacingCommit);
  const visibleCommits = userCommits.slice(0, maxDisplay);
  const omittedCount = Math.max(0, userCommits.length - visibleCommits.length);
  return { visibleCommits, omittedCount };
}

export function formatUserFacingSubject(rawSubject) {
  return redactHomePaths(
    String(rawSubject || '')
      .trim()
      .replace(CONVENTIONAL_PREFIX_RE, '')
      .replace(TRAILING_ISSUE_OR_PR_SUFFIX_RE, '')
      .trim(),
  );
}

function formatCommitBullet({ sha, subject }, { backtickSha = true } = {}) {
  const cleanSubject = formatUserFacingSubject(subject);
  const shortSha = String(sha || '').trim().slice(0, 7);
  if (!shortSha) return `- ${cleanSubject}`;
  return backtickSha ? `- ${cleanSubject} (\`${shortSha}\`)` : `- ${cleanSubject} (${shortSha})`;
}

export function buildReleaseTitle({
  tag: rawTag,
  commits = [],
  strictZh = false,
}) {
  assertChineseUserCommits(commits, strictZh);
  const { tag } = normalizeTagAndVersion(rawTag);
  const { visibleCommits } = collectVisibleUserCommits(commits, 2);
  const highlights = visibleCommits
    .map((c) => formatUserFacingSubject(c.subject).replace(/[。；;，,\s]+$/g, ''))
    .filter(Boolean);
  if (highlights.length === 0) {
    return `BCM Terminal ${tag}：稳定性、性能与跨端体验更新`;
  }
  let summary = highlights.join('、');
  if (summary.length > 64) {
    summary = `${summary.slice(0, 61)}...`;
  }
  return `BCM Terminal ${tag}：${summary}`;
}

export function buildUpdaterSummary({
  tag: rawTag,
  commits = [],
  maxDisplay = MAX_UPDATER_COMMITS,
  strictZh = false,
}) {
  assertChineseUserCommits(commits, strictZh);
  const { tag } = normalizeTagAndVersion(rawTag);
  const { visibleCommits, omittedCount } = collectVisibleUserCommits(commits, maxDisplay);
  const lines = [`BCM Terminal ${tag} 核心更新（升级后本地配置与数据库完整保留）：`];
  if (visibleCommits.length > 0) {
    for (const commit of visibleCommits) {
      lines.push(formatCommitBullet(commit, { backtickSha: false }));
    }
    if (omittedCount > 0) {
      lines.push(`- ……另有 ${omittedCount} 条提交未展开，完整列表请见 GitHub Releases。`);
    }
  } else {
    lines.push('- 常规稳定性、性能与跨端体验优化。');
  }
  return `${lines.join('\n')}\n`;
}

export function isInternalSidecarAsset(name) {
  const s = String(name || '');
  return s.endsWith('.app.tar.gz') || s.endsWith('.apk.idsig');
}

function groupAssetsByPlatform(assets) {
  const groups = {
    Windows: [],
    macOS: [],
    Linux: [],
    Android: [],
    其他: [],
  };
  for (const name of assets) {
    if (name.includes('-windows-')) groups.Windows.push(name);
    else if (name.includes('-darwin-')) groups.macOS.push(name);
    else if (name.includes('-linux-')) groups.Linux.push(name);
    else if (name.includes('-android-')) groups.Android.push(name);
    else groups.其他.push(name);
  }
  return Object.entries(groups).filter(([, list]) => list.length > 0);
}

export function buildReleaseNotes({
  tag: rawTag,
  prevTag = '',
  commits = [],
  dir = '',
  repo = DEFAULT_REPO,
  androidSigningMode = 'unknown',
  strictZh = false,
}) {
  assertChineseUserCommits(commits, strictZh);
  const { tag } = normalizeTagAndVersion(rawTag);
  const assets = collectReleaseAssets(dir);
  const { visibleCommits, omittedCount } = collectVisibleUserCommits(commits, MAX_DISPLAY_COMMITS);

  const lines = ['## 本版核心更新', ''];
  if (visibleCommits.length > 0) {
    for (const commit of visibleCommits) {
      lines.push(formatCommitBullet(commit));
    }
    if (omittedCount > 0) {
      lines.push(`- ……另有 ${omittedCount} 条提交未展开，详见下方完整代码对比链接。`);
    }
  } else {
    lines.push('- 常规稳定性、性能与跨端体验优化。');
  }

  if (androidSigningMode === 'persistent') {
    lines.push(
      '',
      '## Android 签名与升级说明',
      '',
      '- Android APK 已使用持久化签名证书签名，支持保留本地 SQLite 数据直接覆盖升级。',
    );
  } else if (androidSigningMode === 'ephemeral') {
    lines.push(
      '',
      '## Android 签名与升级说明',
      '',
      '> [!WARNING]',
      '> 本次构建未配置持久化 Android 签名密钥（`ANDROID_KEYSTORE_BASE64`），APK 暂由临时密钥签名。若手机端覆盖安装出现签名冲突（`INSTALL_FAILED_UPDATE_INCOMPATIBLE`），请先备份本地配置后再卸载重装。',
    );
  }

  lines.push('', '## 下载与校验说明', '');
  lines.push(
    '- Windows 安装包（推荐）：`BinanceCopyMonitor-v2-windows-amd64-setup.exe`（便携单文件：`BinanceCopyMonitor-v2-windows-amd64.exe`）',
  );
  lines.push(
    '- Android 客户端（arm64）：`BinanceCopyMonitor-v2-android-arm64.apk`（附带的 `.apk.idsig` 为 Android APK v4 增量安装签名侧车文件，日常手机直装仅需下载 `.apk`）',
  );

  if (assets.length > 0) {
    const userAssets = assets.filter((a) => !isInternalSidecarAsset(a));
    const internalAssets = assets.filter((a) => isInternalSidecarAsset(a));
    if (userAssets.length > 0) {
      lines.push(`- 本次随附构建产物（共 ${userAssets.length} 项）：`);
      for (const [platform, list] of groupAssetsByPlatform(userAssets)) {
        lines.push(`  - **${platform}**：${list.map((a) => `\`${a}\``).join('、')}`);
      }
    }
    if (internalAssets.length > 0) {
      lines.push(
        '',
        '<details>',
        `<summary>在线更新包与签名校验侧车文件（共 ${internalAssets.length} 项，日常安装无需手动下载）</summary>`,
        '',
      );
      for (const [platform, list] of groupAssetsByPlatform(internalAssets)) {
        lines.push(`- **${platform}**：${list.map((a) => `\`${a}\``).join('、')}`);
      }
      lines.push('', '</details>');
    }
  } else {
    lines.push(
      '- 同步提供 Windows arm64、macOS（arm64 / amd64 `.dmg` / `.zip`）、Linux（amd64 / arm64 二进制与 `.deb`）。',
    );
  }

  lines.push('- 完整文件哈希校验与桌面端在线更新清单：`SHA256SUMS`、`latest.json`');
  lines.push(`- 发布地址：https://github.com/${repo}/releases/tag/${tag}`);
  if (prevTag) {
    lines.push(`- 完整代码对比：https://github.com/${repo}/compare/${prevTag}...${tag}`);
  }

  return `${lines.join('\n')}\n`;
}

export function collectCommitsInRange(rangeSpec, limit = 300, options = {}) {
  const throwOnError = Boolean(options?.throwOnError);
  try {
    const out = execFileSync(
      'git',
      ['log', '--no-merges', '-n', String(limit), '--pretty=format:%H%x09%s', rangeSpec],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] },
    );
    return out
      .split(/\r?\n/)
      .filter(Boolean)
      .map((line) => {
        const tabIdx = line.indexOf('\t');
        if (tabIdx === -1) return { sha: '', subject: line.trim() };
        return {
          sha: line.slice(0, tabIdx).trim(),
          subject: line.slice(tabIdx + 1).trim(),
        };
      })
      .filter((c) => c.subject.length > 0);
  } catch (err) {
    const msg = `[generate-release-notes] git log failed for range ${rangeSpec}: ${redactHomePaths(err instanceof Error ? err.message : String(err))}`;
    if (throwOnError) {
      throw new Error(msg);
    }
    console.warn(msg);
    return [];
  }
}

if (process.argv[1] && isCliEntrypoint(import.meta.url, path.resolve(process.argv[1]))) {
  const { values: args } = parseCliArgs(process.argv.slice(2), { flags: ['strict-zh', 'check-zh'] });
  const strictZh = Boolean(args['strict-zh']);
  if (args['check-zh']) {
    const commits = [];
    if (Object.hasOwn(args, 'subject')) {
      const subject = typeof args.subject === 'string' ? args.subject.trim() : '';
      if (!subject) {
        throw new Error('--check-zh --subject requires a non-empty commit/PR subject');
      }
      commits.push({ sha: 'PR', subject });
    } else if (Object.hasOwn(args, 'commit-range')) {
      const rangeSpec = typeof args['commit-range'] === 'string' ? args['commit-range'].trim() : '';
      if (!rangeSpec) {
        throw new Error('--check-zh --commit-range requires a non-empty git range');
      }
      commits.push(...collectCommitsInRange(rangeSpec, 300, { throwOnError: true }));
    } else {
      commits.push(...collectCommitsInRange('HEAD', 1, { throwOnError: true }));
    }
    assertChineseUserCommits(commits, true);
    console.log(`check-zh passed (${commits.length} commit(s) verified)`);
    process.exit(0);
  }
  const rawTag = args.tag || process.env.GITHUB_REF_NAME || process.env.RELEASE_TAG;
  const { tag } = normalizeTagAndVersion(rawTag);
  const dir = args.dir || 'release-assets';
  const prevTag = args['prev-tag'] !== undefined ? args['prev-tag'] : findPreviousTag(tag);
  const androidSigningMode = args['android-signing'] || readAndroidSigningMode(dir);
  const commits = collectCommitsSince(prevTag, tag);
  const markdown = buildReleaseNotes({
    tag,
    prevTag,
    commits,
    dir,
    repo: args.repo || process.env.GITHUB_REPOSITORY || DEFAULT_REPO,
    androidSigningMode,
    strictZh,
  });

  const outPath = args.out || 'release-notes.md';
  writeFileAtomic(outPath, markdown, 'utf8');
  if (args['summary-out']) {
    const summary = buildUpdaterSummary({ tag, commits, strictZh });
    writeFileAtomic(args['summary-out'], summary, 'utf8');
  }
  if (args['title-out']) {
    const title = buildReleaseTitle({ tag, commits, strictZh });
    writeFileAtomic(args['title-out'], `${title}\n`, 'utf8');
  }
  console.log(`Generated ${outPath} for ${tag} (prev=${prevTag || 'none'}, androidSigning=${androidSigningMode})`);
}
