import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { redactHomePaths } from './dogfood/lib/redact.mjs';
import { findPreviousTag } from './generate-release-notes.mjs';
import { DEFAULT_REPO, normalizeTagAndVersion } from './generate-updater-manifest.mjs';
import { writeFileAtomic } from './lib/atomic-fs.mjs';
import { parseCliArgs } from './lib/cli-args.mjs';

const ISSUE_REF_RE = /(?:^|[^\w&])#([1-9]\d*)(?![0-9a-fA-F])/g;
const TRAILING_PR_SUFFIX_RE = /\s*\(\s*#([1-9]\d*)\s*\)\s*$/;
const TRAILING_PAREN_ISSUE_LIST_RE =
  /[（(]\s*(#[1-9]\d*(?:\s*(?:[,，、&]|\band\b|\b和\b|\b与\b)\s*#[1-9]\d*|\s+#[1-9]\d*)*)\s*[)）]\s*$/;
const EXPLICIT_CLOSE_CLAUSE_RE =
  /(?:^|[^\w\u4e00-\u9fff]|[\u4e00-\u9fff])(close[sd]?|fix(?:e[sd])?|resolve[sd]?|关闭|修复|解决|关联)\s*:?\s*(#[1-9]\d*(?:\s*(?:[,，、&]|\band\b|\b和\b|\b与\b)\s*#[1-9]\d*|\s+#[1-9]\d*)*)/gi;
const NEGATED_CLOSE_PREFIX_RE = /(?:暂不|尚未|还未|并未|不要|勿|未|不|not\s+|don't\s+|do\s+not\s+)$/i;
const EXCLUDED_AUTO_CLOSE_LABELS = new Set([
  'proposal',
  'wontfix',
  'wish',
  'duplicate',
  'invalid',
]);

export function extractIssueNumbersFromText(text) {
  const input = String(text || '');
  const nums = new Set();
  let m;
  ISSUE_REF_RE.lastIndex = 0;
  while ((m = ISSUE_REF_RE.exec(input)) !== null) {
    const val = Number(m[1]);
    // Ignore obvious 6-digit hex colors or absurdly large non-issue numbers if ever matched
    if (Number.isInteger(val) && val > 0 && val < 100000) {
      nums.add(val);
    }
  }
  return [...nums].sort((a, b) => a - b);
}

export function extractCandidateIssueNumbers(commits) {
  const all = new Set();
  for (const commit of Array.isArray(commits) ? commits : []) {
    for (const num of extractIssueNumbersFromText(commit?.subject)) {
      all.add(num);
    }
    for (const num of extractIssueNumbersFromText(commit?.body)) {
      all.add(num);
    }
  }
  return [...all].sort((a, b) => a - b);
}

const EXPLICIT_PR_CONTEXT_RE =
  /(?:Merge\s+pull\s+request|Pull\s*Request|\bPR\b(?:\s*号)?)\s*(?::\s*)?(?:\(\s*)?#([1-9]\d*)(?!\d)/gi;
const TRAILING_EXPLICIT_ISSUE_RE =
  /(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?|关闭|修复|解决|关联)\s*:?\s*#[1-9]\d*(?:\s*(?:[,，、&]|\band\b|\b和\b|\b与\b|\s)\s*#[1-9]\d*)*\s*$/i;
const TRAILING_PRIOR_ISSUE_PAREN_RE =
  /[（(]\s*(?:(?:关联|修复|解决|关闭|closes?|fix(?:e[sd])?|resolve[sd]?|refs?)\s*:?\s*)?#[1-9]\d*(?:\s*(?:[,，、&]|\band\b|\b和\b|\b与\b|\s)\s*#[1-9]\d*)*\s*[)）]\s*$/i;

function detectConfirmedPrNumbersInCommits(commits, seedKnownPrNumbers = []) {
  const prNumbers = new Set();
  for (const n of Array.isArray(seedKnownPrNumbers) ? seedKnownPrNumbers : []) {
    if (Number.isInteger(n) && n > 0 && n < 100000) {
      prNumbers.add(n);
    }
  }
  for (const commit of Array.isArray(commits) ? commits : []) {
    const rawSubject = String(commit?.subject || '');
    const rawBody = String(commit?.body || '');

    for (const text of [rawSubject, rawBody]) {
      let m;
      EXPLICIT_PR_CONTEXT_RE.lastIndex = 0;
      while ((m = EXPLICIT_PR_CONTEXT_RE.exec(text)) !== null) {
        const val = Number(m[1]);
        if (Number.isInteger(val) && val > 0 && val < 100000) {
          prNumbers.add(val);
        }
      }
    }

    const prMatch = TRAILING_PR_SUFFIX_RE.exec(rawSubject);
    if (prMatch) {
      const candidateNum = Number(prMatch[1]);
      const withoutSuffix = rawSubject.slice(0, prMatch.index);
      const hasPriorIssueSuffix =
        TRAILING_PRIOR_ISSUE_PAREN_RE.test(withoutSuffix) ||
        TRAILING_EXPLICIT_ISSUE_RE.test(withoutSuffix);
      if (hasPriorIssueSuffix && Number.isInteger(candidateNum) && candidateNum > 0 && candidateNum < 100000) {
        prNumbers.add(candidateNum);
      }
    }
  }
  return prNumbers;
}

export function extractShippedCloseTargets(commits, options = {}) {
  const closeNumbers = new Set();
  const ignoredPrNumbers = new Set();
  const allCandidateNumbers = new Set();
  const confirmedPrNumbers = detectConfirmedPrNumbersInCommits(commits, options?.knownPrNumbers);

  for (const commit of Array.isArray(commits) ? commits : []) {
    const rawSubject = String(commit?.subject || '');
    const rawBody = String(commit?.body || '');

    let cleanedSubject = rawSubject;
    const prMatch = TRAILING_PR_SUFFIX_RE.exec(rawSubject);
    const trailingNum = prMatch ? Number(prMatch[1]) : 0;
    const hasTrailingPrSuffix = Boolean(prMatch && confirmedPrNumbers.has(trailingNum));
    if (hasTrailingPrSuffix) {
      if (Number.isInteger(trailingNum) && trailingNum > 0 && trailingNum < 100000) {
        ignoredPrNumbers.add(trailingNum);
      }
      cleanedSubject = rawSubject.slice(0, prMatch.index);
    }

    for (const num of extractIssueNumbersFromText(cleanedSubject)) {
      allCandidateNumbers.add(num);
    }
    for (const num of extractIssueNumbersFromText(rawBody)) {
      allCandidateNumbers.add(num);
    }

    const parenMatch = TRAILING_PAREN_ISSUE_LIST_RE.exec(cleanedSubject);
    if (parenMatch) {
      const parenNums = extractIssueNumbersFromText(parenMatch[1]);
      const prefixBeforeParen = cleanedSubject.slice(
        Math.max(0, parenMatch.index - 16),
        parenMatch.index,
      );
      if (
        !NEGATED_CLOSE_PREFIX_RE.test(prefixBeforeParen) &&
        parenNums.length >= 1
      ) {
        for (const num of parenNums) {
          closeNumbers.add(num);
        }
      }
    }

    for (const text of [cleanedSubject, rawBody]) {
      let m;
      EXPLICIT_CLOSE_CLAUSE_RE.lastIndex = 0;
      while ((m = EXPLICIT_CLOSE_CLAUSE_RE.exec(text)) !== null) {
        const keywordOffset = m.index + m[0].indexOf(m[1]);
        const prefixSlice = text.slice(Math.max(0, keywordOffset - 16), keywordOffset);
        if (NEGATED_CLOSE_PREFIX_RE.test(prefixSlice)) {
          continue;
        }
        for (const num of extractIssueNumbersFromText(m[2])) {
          closeNumbers.add(num);
        }
      }
    }
  }

  for (const prNum of ignoredPrNumbers) {
    closeNumbers.delete(prNum);
    allCandidateNumbers.delete(prNum);
  }

  const sortedClose = [...closeNumbers].sort((a, b) => a - b);
  const partialRefNumbers = [...allCandidateNumbers]
    .filter((n) => !closeNumbers.has(n))
    .sort((a, b) => a - b);

  return {
    closeNumbers: sortedClose,
    partialRefNumbers,
    ignoredPrNumbers: [...ignoredPrNumbers].sort((a, b) => a - b),
  };
}

export function isAutoCloseEligibleIssue(issue) {
  if (!issue || !Number.isInteger(issue.number) || issue.number <= 0) {
    return false;
  }
  if (issue.state && String(issue.state).toUpperCase() !== 'OPEN') {
    return false;
  }
  const labels = Array.isArray(issue.labels)
    ? issue.labels.map((l) => String(l?.name || '').trim().toLowerCase()).filter(Boolean)
    : [];
  return !labels.some((name) => EXCLUDED_AUTO_CLOSE_LABELS.has(name));
}

function defaultRunGh(args) {
  return execFileSync('gh', args, {
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  });
}

export function closeShippedIssues({
  tag: rawTag,
  repo = DEFAULT_REPO,
  closeTargets = [],
  openIssues = [],
  dryRun = false,
  runGh = defaultRunGh,
} = {}) {
  const { tag } = normalizeTagAndVersion(rawTag);
  const openMap = new Map(
    (Array.isArray(openIssues) ? openIssues : []).map((iss) => [iss.number, iss]),
  );
  const closed = [];
  const skippedNotOpen = [];
  const skippedExcludedLabel = [];
  const failed = [];

  for (const num of closeTargets) {
    const issue = openMap.get(num);
    if (!issue) {
      skippedNotOpen.push(num);
      continue;
    }
    if (!isAutoCloseEligibleIssue(issue)) {
      skippedExcludedLabel.push(num);
      continue;
    }

    const labelNames = Array.isArray(issue.labels)
      ? issue.labels.map((l) => String(l?.name || '').trim()).filter(Boolean)
      : [];
    const hasInProgress = labelNames.some((name) => name.toLowerCase() === 'in-progress');
    const releaseUrl = `https://github.com/${repo}/releases/tag/${tag}`;
    const comment = `已在 \`${tag}\` 正式发布（[下载该版本](${releaseUrl})），本次修复已合入并随该版本交付，现自动关闭此 Issue；如在最新版本中仍有复现，欢迎补充版本信息后重新打开。`;

    try {
      if (!dryRun) {
        if (hasInProgress) {
          try {
            runGh([
              'issue',
              'edit',
              String(num),
              '--repo',
              repo,
              '--remove-label',
              'in-progress',
            ]);
          } catch (labelErr) {
            console.warn(
              `[collect-release-issues] 移除 #${num} 的 in-progress 标签失败：${redactHomePaths(labelErr instanceof Error ? labelErr.message : String(labelErr))}`,
            );
          }
        }
        runGh([
          'issue',
          'close',
          String(num),
          '--repo',
          repo,
          '--comment',
          comment,
        ]);
      }
      closed.push({ number: num, title: String(issue.title || ''), comment });
    } catch (err) {
      failed.push({
        number: num,
        error: redactHomePaths(err instanceof Error ? err.message : String(err)),
      });
    }
  }

  return { closed, skippedNotOpen, skippedExcludedLabel, failed };
}

export function formatCloseShippedSummaryMarkdown({
  tag: rawTag,
  closeResult,
  partialRefNumbers = [],
  ignoredPrNumbers = [],
  dryRun = false,
}) {
  const { tag } = normalizeTagAndVersion(rawTag);
  const lines = [
    `## 发版自动关单结果（\`${tag}\`${dryRun ? ' · 演练模式' : ''}）`,
    '',
  ];
  if (closeResult.closed.length > 0) {
    lines.push(`- ✅ 已自动关闭（${closeResult.closed.length} 个）：${closeResult.closed.map((i) => `#${i.number}`).join('、')}`);
  } else {
    lines.push('- 本次无可自动关闭的明确 `Closes/Fixes/关联 #N` 开放 Issue。');
  }
  if (closeResult.skippedExcludedLabel.length > 0) {
    lines.push(
      `- ⏭️ 跳过保留（含 \`proposal/wontfix/wish\` 等标签）：${closeResult.skippedExcludedLabel.map((n) => `#${n}`).join('、')}`,
    );
  }
  if (partialRefNumbers.length > 0) {
    lines.push(
      `- 📝 仅引用未关单（\`refs/See #N\` 或 \`暂不/未修复 #N\`，需人工确认）：${partialRefNumbers.map((n) => `#${n}`).join('、')}`,
    );
  }
  if (ignoredPrNumbers.length > 0) {
    lines.push(`- 🔀 已过滤 Squash PR 编号：${ignoredPrNumbers.map((n) => `#${n}`).join('、')}`);
  }
  if (closeResult.skippedNotOpen.length > 0) {
    lines.push(`- ℹ️ 已关闭或非 Issue 编号：${closeResult.skippedNotOpen.map((n) => `#${n}`).join('、')}`);
  }
  if (closeResult.failed.length > 0) {
    lines.push(
      `- ❌ 关闭失败（${closeResult.failed.length} 个）：${closeResult.failed.map((f) => `#${f.number} (${f.error})`).join('；')}`,
    );
  }
  return `${lines.join('\n')}\n`;
}

export function collectCommitsWithBodiesSince(prevTag, currentTag = '', limit = 300, options = {}) {
  const allowHeadFallback = Boolean(options?.allowHeadFallback);
  let endRef = 'HEAD';
  if (currentTag) {
    try {
      execFileSync('git', ['rev-parse', '--verify', '--quiet', `refs/tags/${currentTag}`], {
        stdio: 'ignore',
      });
      endRef = currentTag;
    } catch (tagErr) {
      if (!allowHeadFallback) {
        throw new Error(
          `[collect-release-issues] Tag refs/tags/${currentTag} not found locally; pass --allow-head-fallback to inspect HEAD (${redactHomePaths(tagErr instanceof Error ? tagErr.message : String(tagErr))})`,
        );
      }
      console.warn(
        `[collect-release-issues] Tag refs/tags/${currentTag} not found locally; falling back to HEAD due to --allow-head-fallback`,
      );
      endRef = 'HEAD';
    }
  }
  try {
    const range = prevTag ? `${prevTag}..${endRef}` : endRef;
    const out = execFileSync(
      'git',
      ['log', '--no-merges', '-n', String(limit), '--pretty=format:%H%x1f%s%x1f%b%x1e', range],
      { encoding: 'utf8' },
    );
    return out
      .split('\x1e')
      .map((rec) => rec.trim())
      .filter(Boolean)
      .map((rec) => {
        const [sha = '', subject = '', body = ''] = rec.split('\x1f');
        return {
          sha: sha.trim(),
          subject: subject.trim(),
          body: body.trim(),
        };
      })
      .filter((c) => c.subject.length > 0 || c.body.length > 0);
  } catch (err) {
    console.warn(
      `[collect-release-issues] git log failed for range (${prevTag || 'ROOT'}..${endRef}): ${redactHomePaths(err instanceof Error ? err.message : String(err))}`,
    );
    return [];
  }
}

export function queryOpenIssuesViaGh({ repo = DEFAULT_REPO, runGh = defaultRunGh } = {}) {
  try {
    const raw = runGh([
      'api',
      '--paginate',
      '--slurp',
      `repos/${repo}/issues?state=open&per_page=100`,
    ]);
    const pages = JSON.parse(raw);
    const items = Array.isArray(pages) ? pages.flat() : [];
    const openIssues = items
      .filter((item) => item && !item.pull_request && Number.isInteger(item.number))
      .map((item) => ({
        number: item.number,
        title: String(item.title || ''),
        url: String(item.html_url || item.url || ''),
        labels: Array.isArray(item.labels)
          ? item.labels.map((l) => ({ name: String(l?.name || '') })).filter((l) => l.name)
          : [],
      }));
    return {
      ok: true,
      openIssues,
      error: '',
    };
  } catch (err) {
    return {
      ok: false,
      openIssues: [],
      error: redactHomePaths(err instanceof Error ? err.message : String(err)),
    };
  }
}

export function queryRecentMergedPrNumbersViaGh({
  repo = DEFAULT_REPO,
  perPage = 100,
  maxPages = 10,
  runGh = defaultRunGh,
} = {}) {
  try {
    const seen = new Set();
    const prNumbers = [];
    const safePerPage = Math.min(100, Math.max(1, Number(perPage) || 100));
    const safeMaxPages = Math.max(1, Number(maxPages) || 10);
    for (let page = 1; page <= safeMaxPages; page += 1) {
      const raw = runGh([
        'api',
        `repos/${repo}/pulls?state=closed&sort=updated&direction=desc&per_page=${safePerPage}&page=${page}`,
      ]);
      const parsed = JSON.parse(raw);
      const items = Array.isArray(parsed) ? parsed : [];
      for (const item of items) {
        const num = Number(item?.number);
        const isMerged = item?.merged_at !== undefined ? Boolean(item.merged_at) : true;
        if (isMerged && Number.isInteger(num) && num > 0 && num < 100000 && !seen.has(num)) {
          seen.add(num);
          prNumbers.push(num);
        }
      }
      if (items.length < safePerPage) {
        break;
      }
    }
    return { ok: true, prNumbers, error: '' };
  } catch (err) {
    return {
      ok: false,
      prNumbers: [],
      error: redactHomePaths(err instanceof Error ? err.message : String(err)),
    };
  }
}

export function formatPendingIssuesMarkdown({
  tag: rawTag,
  prevTag = '',
  candidateNumbers = [],
  openIssues = [],
  queriedGitHub = false,
  queryError = '',
  repo = DEFAULT_REPO,
}) {
  const { tag } = normalizeTagAndVersion(rawTag);
  const rangeLabel = prevTag ? `${prevTag}...${tag}` : tag;
  const openMap = new Map((Array.isArray(openIssues) ? openIssues : []).map((iss) => [iss.number, iss]));
  const pendingOpen = candidateNumbers.filter((n) => openMap.has(n)).map((n) => openMap.get(n));
  const resolvedOrPr = candidateNumbers.filter((n) => !openMap.has(n));

  const lines = [
    `## 发版关联 Issue 待关单汇总（\`${rangeLabel}\`）`,
    '',
  ];

  if (candidateNumbers.length === 0) {
    lines.push('- 本次发版 commit 范围内未检测到 `#NNN` 关联单号。');
    return `${lines.join('\n')}\n`;
  }

  lines.push(`- 范围内提取到的候选单号（共 ${candidateNumbers.length} 个）：${candidateNumbers.map((n) => `\`#${n}\``).join('、')}`);

  if (!queriedGitHub) {
    lines.push(
      `- ⚠️ 未能在线查询 Issue 状态${queryError ? `（${redactHomePaths(queryError)}）` : ''}，请发版列车人工核验上述单号并完成关单：`,
    );
    for (const num of candidateNumbers) {
      lines.push(`  - [ ] #${num} — https://github.com/${repo}/issues/${num}`);
    }
    return `${lines.join('\n')}\n`;
  }

  if (pendingOpen.length > 0) {
    lines.push('', `### 仍处于 OPEN 状态（需发版后确认关闭：${pendingOpen.length} 个）`, '');
    for (const iss of pendingOpen) {
      const labelNames = Array.isArray(iss.labels)
        ? iss.labels.map((l) => l?.name).filter(Boolean)
        : [];
      const labelSuffix = labelNames.length > 0 ? ` [${labelNames.join(', ')}]` : '';
      const safeTitle = redactHomePaths(String(iss.title || ''));
      lines.push(`- [ ] #${iss.number} ${safeTitle}${labelSuffix}`);
      lines.push(`  - 快捷推进：\`gh issue close ${iss.number} --repo ${repo} --comment "已在 ${tag} 发布（https://github.com/${repo}/releases/tag/${tag}），请核验。"\``);
    }
  } else {
    lines.push('- ✅ 范围内关联的 Issue 已全部关闭，无遗留僵尸单。');
  }

  if (resolvedOrPr.length > 0) {
    lines.push('', `### 已关闭或为 PR 编号（${resolvedOrPr.length} 个）`, '');
    lines.push(`- ${resolvedOrPr.map((n) => `#${n}`).join('、')}`);
  }

  return `${lines.join('\n')}\n`;
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const { values: args } = parseCliArgs(process.argv.slice(2), {
    flags: ['query-gh', 'allow-head-fallback', 'close-shipped', 'dry-run'],
  });
  const rawTag = args.tag || process.env.RESOLVED_TAG || process.env.GITHUB_REF_NAME || process.env.RELEASE_TAG;
  const { tag } = normalizeTagAndVersion(rawTag);
  const repo = args.repo || process.env.GITHUB_REPOSITORY || DEFAULT_REPO;
  const prevTag = args['prev-tag'] !== undefined ? args['prev-tag'] : findPreviousTag(tag);
  const commits = collectCommitsWithBodiesSince(prevTag, tag, 300, {
    allowHeadFallback: args['allow-head-fallback'] === true || args['allow-head-fallback'] === 'true',
  });
  const candidateNumbers = extractCandidateIssueNumbers(commits);
  const wantCloseShipped = args['close-shipped'] === true || args['close-shipped'] === 'true';
  const dryRun = args['dry-run'] === true || args['dry-run'] === 'true';

  let queriedGitHub = false;
  let openIssues = [];
  let knownPrNumbers = [];
  let queryError = '';
  const shouldQueryGh =
    args['query-gh'] === true || args['query-gh'] === 'true' || wantCloseShipped;
  if (shouldQueryGh && candidateNumbers.length > 0) {
    const prRes = queryRecentMergedPrNumbersViaGh({ repo });
    if (prRes.ok) {
      knownPrNumbers = prRes.prNumbers;
    } else if (prRes.error) {
      console.warn(`[collect-release-issues] 查询近期已合并 PR 失败，回退至本地规则识别：${prRes.error}`);
    }
  }
  const closeTargets = extractShippedCloseTargets(commits, { knownPrNumbers });
  if (shouldQueryGh && (candidateNumbers.length > 0 || closeTargets.closeNumbers.length > 0)) {
    const res = queryOpenIssuesViaGh({ repo });
    queriedGitHub = res.ok;
    openIssues = res.openIssues;
    queryError = res.error;
  } else if (candidateNumbers.length === 0 && closeTargets.closeNumbers.length === 0) {
    queriedGitHub = true;
  }

  let markdown = formatPendingIssuesMarkdown({
    tag,
    prevTag,
    candidateNumbers,
    openIssues,
    queriedGitHub,
    queryError,
    repo,
  });

  let closeSummaryMarkdown = '';
  let closeExitCode = 0;
  if (wantCloseShipped) {
    if (!queriedGitHub && !dryRun) {
      console.error(`[collect-release-issues] --close-shipped 无法查询 GitHub 开放 Issue：${queryError}`);
      process.exit(1);
    }
    const closeResult = closeShippedIssues({
      tag,
      repo,
      closeTargets: closeTargets.closeNumbers,
      openIssues,
      dryRun,
    });
    closeSummaryMarkdown = formatCloseShippedSummaryMarkdown({
      tag,
      closeResult,
      partialRefNumbers: closeTargets.partialRefNumbers,
      ignoredPrNumbers: closeTargets.ignoredPrNumbers,
      dryRun,
    });
    markdown += `\n${closeSummaryMarkdown}`;
    if (closeResult.failed.length > 0) {
      closeExitCode = 1;
    }
  }

  if (args.out) {
    writeFileAtomic(args.out, markdown, 'utf8');
  }
  if (args.summary) {
    const summaryContent = wantCloseShipped ? closeSummaryMarkdown : markdown;
    fs.appendFileSync(args.summary, `\n${summaryContent}\n`, 'utf8');
  }
  console.log(markdown);
  if (closeExitCode !== 0) {
    process.exit(closeExitCode);
  }
}
