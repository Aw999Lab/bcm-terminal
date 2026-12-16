import { describe, expect, it, vi } from 'vitest';
import {
  closeShippedIssues,
  collectCommitsWithBodiesSince,
  extractCandidateIssueNumbers,
  extractShippedCloseTargets,
  formatCloseShippedSummaryMarkdown,
  formatPendingIssuesMarkdown,
  isAutoCloseEligibleIssue,
} from './collect-release-issues.mjs';

describe('collect-release-issues', () => {
  it('extracts deduplicated sorted issue numbers while ignoring hex color literals', () => {
    const commits = [
      {
        sha: 'abc1234',
        subject: 'fix(copy): 修复卡片颜色 #181A20/#222222 与 HTML &#39;foo#999&#39; 精度口径（关联 #429, #367） (#433)',
        body: 'Closes #367, refs #374 and #0',
      },
      {
        sha: 'def5678',
        subject: 'feat(notify): 升级提示音（关联 #367）',
        body: 'See #356',
      },
    ];

    expect(extractCandidateIssueNumbers(commits)).toEqual([356, 367, 374, 429, 433]);
  });

  it('formats pending open issues separately from already-closed or PR numbers', () => {
    const md = formatPendingIssuesMarkdown({
      tag: 'v0.5.27',
      prevTag: 'v0.5.26',
      candidateNumbers: [261, 374, 433],
      openIssues: [
        {
          number: 261,
          title: '待关闭旧缺陷',
          url: 'https://github.com/Aw999Lab/bcm-terminal/issues/261',
          labels: [{ name: 'bug' }, { name: 'in-progress' }],
        },
      ],
      queriedGitHub: true,
    });

    expect(md).toContain('v0.5.26...v0.5.27');
    expect(md).toContain('#261');
    expect(md).toContain('待关闭旧缺陷');
    expect(md).toContain('gh issue close 261');
    expect(md).toContain('已关闭或为 PR 编号');
    expect(md).toContain('#374');
    expect(md).toContain('#433');
  });

  it('falls back cleanly when GitHub API query is unavailable', () => {
    const md = formatPendingIssuesMarkdown({
      tag: 'v0.5.27',
      prevTag: '',
      candidateNumbers: [374],
      openIssues: [],
      queriedGitHub: false,
      queryError: 'gh unavailable',
    });

    expect(md).toContain('未能在线查询 Issue 状态');
    expect(md).toContain('#374');
  });

  it('rejects unknown currentTag unless allowHeadFallback is explicitly enabled (#500)', () => {
    const nonexistentTag = 'v99.99.99-nonexistent-tag';
    expect(() => collectCommitsWithBodiesSince('', nonexistentTag, 5)).toThrow(/nonexistent-tag|not found|allow-head-fallback/i);
    const fallbackCommits = collectCommitsWithBodiesSince('', nonexistentTag, 2, { allowHeadFallback: true });
    expect(Array.isArray(fallbackCommits)).toBe(true);
  });

  it('distinguishes explicit Closes/Fixes/关联 #N and parenthesized issue lists from refs/See/negated clauses and filters squash PR suffixes (#471, #538)', () => {
    const commits = [
      {
        sha: 'aaa1111',
        subject: 'fix(copy): 修复持仓均价显示（关联 #429, #367） (#473)',
        body: 'Closes #367\nFixes #481, #482\nrefs #374',
      },
      {
        sha: 'bbb2222',
        subject: 'feat(ui): 增强弹窗交互（关联 #356） (#474)',
        body: '修复 #490',
      },
      {
        sha: 'ccc3333',
        subject: 'fix(ci): 误引用 PR 号 (#473)',
        body: 'See #473\n暂不关闭 #495\n未修复 #496\ndo not close #497\n暂不关联 #498',
      },
    ];

    const targets = extractShippedCloseTargets(commits);
    expect(targets.closeNumbers).toEqual([356, 367, 429, 481, 482, 490]);
    expect(targets.partialRefNumbers).toEqual([374, 495, 496, 497, 498]);
    expect(targets.ignoredPrNumbers).toEqual([473, 474]);
  });

  it('matches 关联 #N, space-separated multi-issue clauses, and multi-issue parenthesized suffixes before (#PR) (#538)', () => {
    const commits = [
      {
        sha: '111aaaa',
        subject: 'fix(ci,release,ipc): 加固发版自动关单（关联 #471, #481） (#526)',
        body: '',
      },
      {
        sha: '222bbbb',
        subject: 'fix(输入校验): 修复千分位超限钳位（关联 #535）',
        body: '',
      },
      {
        sha: '333cccc',
        subject: 'fix(网络与设置): 修复跨代理限流回退（关联 #454 #456 #459 #462） (#521)',
        body: '',
      },
      {
        sha: '444dddd',
        subject: 'fix: 打包解决算仓精度与分页同步问题 (#427 #439 #448 #516) (#525)',
        body: '',
      },
      {
        sha: '555eeee',
        subject: 'fix: 打包修复弹窗队列同步 (#469, #490, #492) (#512)',
        body: '暂不关闭 #515\n未修复 #517',
      },
    ];

    const targets = extractShippedCloseTargets(commits);
    expect(targets.closeNumbers).toEqual([
      427, 439, 448, 454, 456, 459, 462, 469, 471, 481, 490, 492, 516, 535,
    ]);
    expect(targets.partialRefNumbers).toEqual([515, 517]);
    expect(targets.ignoredPrNumbers).toEqual([512, 521, 525, 526]);
  });

  it('closes only open non-proposal/non-wontfix/non-wish issues, removes in-progress, and posts Chinese release URL (#471)', () => {
    const openIssues = [
      {
        number: 367,
        title: '均价口径异常',
        state: 'OPEN',
        labels: [{ name: 'bug' }, { name: 'in-progress' }],
      },
      {
        number: 481,
        title: '大型架构提案',
        state: 'OPEN',
        labels: [{ name: 'proposal' }, { name: 'in-progress' }],
      },
      {
        number: 482,
        title: '不做处理单',
        state: 'OPEN',
        labels: [{ name: 'wontfix' }],
      },
      {
        number: 483,
        title: '远期许愿单',
        state: 'OPEN',
        labels: [{ name: 'wish' }],
      },
    ];

    expect(isAutoCloseEligibleIssue(openIssues[0])).toBe(true);
    expect(isAutoCloseEligibleIssue(openIssues[1])).toBe(false);
    expect(isAutoCloseEligibleIssue(openIssues[2])).toBe(false);
    expect(isAutoCloseEligibleIssue(openIssues[3])).toBe(false);

    const ghCalls = [];
    const runGh = vi.fn((args) => {
      ghCalls.push(args);
      return '';
    });

    const result = closeShippedIssues({
      tag: 'v0.5.30',
      repo: 'Aw999Lab/bcm-terminal',
      closeTargets: [367, 473, 481, 482, 483],
      openIssues,
      runGh,
    });

    expect(result.closed.map((c) => c.number)).toEqual([367]);
    expect(result.skippedNotOpen).toEqual([473]);
    expect(result.skippedExcludedLabel).toEqual([481, 482, 483]);
    expect(result.failed).toEqual([]);

    expect(ghCalls).toHaveLength(2);
    expect(ghCalls[0]).toEqual([
      'issue',
      'edit',
      '367',
      '--repo',
      'Aw999Lab/bcm-terminal',
      '--remove-label',
      'in-progress',
    ]);
    expect(ghCalls[1][0]).toBe('issue');
    expect(ghCalls[1][1]).toBe('close');
    expect(ghCalls[1][2]).toBe('367');
    const commentIdx = ghCalls[1].indexOf('--comment');
    expect(commentIdx).toBeGreaterThan(-1);
    const comment = ghCalls[1][commentIdx + 1];
    expect(comment).toContain('v0.5.30');
    expect(comment).toContain('https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.30');

    const md = formatCloseShippedSummaryMarkdown({
      tag: 'v0.5.30',
      closeResult: result,
      partialRefNumbers: [429],
      ignoredPrNumbers: [473],
    });
    expect(md).toContain('#367');
    expect(md).toContain('#481');
    expect(md).toContain('#429');
    expect(md).toContain('#473');
  });

  it('preserves single (#NNN) fast-lane issue suffixes while still filtering double suffixes, explicit PR context, and known PRs (#591)', () => {
    const commits = [
      {
        sha: 'a35ff01',
        subject: 'fix: 修复带单详情跳K线自动叠图、广场链接截断及空状态引导交互 (#568)',
        body: '',
      },
      {
        sha: '5f5a66e',
        subject: 'feat: 新增多带单员轮询并发保护 (#572)',
        body: '',
      },
      {
        sha: 'ccc3333',
        subject: 'fix(ci): 误引用 PR 号 (#473)',
        body: 'See #473',
      },
      {
        sha: 'ddd4444',
        subject: 'fix(ui): 修复样式问题 (#580) (#585)',
        body: '',
      },
      {
        sha: 'eee5555',
        subject: 'chore(release): 同步发版清单版本号至 0.5.35 (#584)',
        body: '',
      },
    ];

    const targets = extractShippedCloseTargets(commits, { knownPrNumbers: [584] });
    expect(targets.closeNumbers).toEqual([568, 572, 580]);
    expect(targets.ignoredPrNumbers).toEqual([473, 584, 585]);
  });

  it('paginates open issues via gh api and filters out pull_request entries (#559)', async () => {
    const { queryOpenIssuesViaGh } = await import('./collect-release-issues.mjs');
    const ghCalls = [];
    const runGh = vi.fn((args) => {
      ghCalls.push(args);
      return JSON.stringify([
        [
          {
            number: 559,
            title: 'Issue 559',
            html_url: 'https://github.com/Aw999Lab/bcm-terminal/issues/559',
            labels: [{ name: 'bug' }],
          },
          {
            number: 590,
            title: 'PR 590',
            html_url: 'https://github.com/Aw999Lab/bcm-terminal/pull/590',
            pull_request: { url: 'https://api.github.com/repos/Aw999Lab/bcm-terminal/pulls/590' },
            labels: [],
          },
        ],
        [
          {
            number: 601,
            title: 'Issue 601',
            html_url: 'https://github.com/Aw999Lab/bcm-terminal/issues/601',
            labels: [{ name: 'in-progress' }],
          },
        ],
      ]);
    });

    const res = queryOpenIssuesViaGh({ repo: 'Aw999Lab/bcm-terminal', runGh });
    expect(res.ok).toBe(true);
    expect(res.openIssues.map((i) => i.number)).toEqual([559, 601]);
    expect(ghCalls[0]).toContain('--paginate');
    expect(ghCalls[0]).toContain('--slurp');
    expect(ghCalls[0].join(' ')).not.toContain('--limit 500');
  });

  it('paginates merged PR numbers across >100 items and filters unmerged closed PRs (#613)', async () => {
    const { queryRecentMergedPrNumbersViaGh } = await import('./collect-release-issues.mjs');
    const page1 = Array.from({ length: 100 }, (_, idx) => ({
      number: 700 - idx,
      merged_at: idx === 0 ? null : '2026-12-15T10:00:00Z',
    }));
    const page2 = [
      { number: 599, merged_at: '2026-12-14T10:00:00Z' },
      { number: 598, merged_at: null },
      { number: 597, merged_at: '2026-12-14T09:00:00Z' },
    ];
    const ghCalls = [];
    const runGh = vi.fn((args) => {
      ghCalls.push(args);
      if (/[?&]page=1(?:&|$)/.test(args[1])) return JSON.stringify(page1);
      if (/[?&]page=2(?:&|$)/.test(args[1])) return JSON.stringify(page2);
      return JSON.stringify([]);
    });

    const res = queryRecentMergedPrNumbersViaGh({
      repo: 'Aw999Lab/bcm-terminal',
      perPage: 100,
      runGh,
    });
    expect(res.ok).toBe(true);
    expect(ghCalls).toHaveLength(2);
    expect(res.prNumbers).toHaveLength(101);
    expect(res.prNumbers).not.toContain(700);
    expect(res.prNumbers).toContain(599);
    expect(res.prNumbers).not.toContain(598);
    expect(res.prNumbers).toContain(597);
  });
});
