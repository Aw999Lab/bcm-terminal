import crypto from 'node:crypto';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { redact } from './lib/redact.mjs';
import { isCliEntrypoint, parseCliArgs } from '../lib/cli-args.mjs';

const REPO = 'Aw999Lab/bcm-terminal';

const SCENARIO_ZH_LABELS = {
  'launch-smoke': '启动冒烟',
  'futures-kline': '合约K线',
  'copy-trading': '跟单交易',
  'anomaly-radar': '数据与异动',
  square: '币安广场',
  academy: '交易学院',
  'ai-strategy': 'AI 策略',
  'theme-and-network': '主题与网络',
  'cdp-connect': 'CDP 页面连接',
  'app-alive-after-scenarios': '运行存活检查',
  'console-errors-gate': '启动与运行控制台门禁',
};

function scenarioLabel(name) {
  return SCENARIO_ZH_LABELS[name] ? `${SCENARIO_ZH_LABELS[name]}（${name}）` : name;
}

export function summarizeErrorZh(norm) {
  const s = String(norm || '');
  if (/content security policy/i.test(s)) return '页面触发 CSP 安全策略拦截';
  if (/unexpected console\.error/i.test(s)) return '巡检期间产生未豁免控制台报错';
  if (/timeout|timed out|exceeded/i.test(s)) return '等待页面元素或接口响应超时';
  if (/target page, context or browser has been closed|browser disconnected/i.test(s)) return '页面或浏览器窗口意外关闭';
  if (/exited during\/after scenarios|process exited/i.test(s)) return '沙箱进程在运行期间意外退出';
  if (/unreachable|#root empty|cdp/i.test(s)) return '调试端口不可达或界面未渲染';
  if (/panicked at/i.test(s)) return '后端进程发生异常崩溃';
  const withoutTokens = s.replace(/<(?:n|num|ts|str|snapshot)>/gi, '');
  if (/[\u4e00-\u9fa5]/.test(withoutTokens) && !/[a-z]{2,}/i.test(withoutTokens)) return s.slice(0, 48);
  return '自动化巡检场景执行失败（详见正文）';
}

function parseArgs(argv) {
  const { values } = parseCliArgs(argv, { flags: ['dry-run', 'skip-release-check'] });
  const reportPath = typeof values.report === 'string' ? values.report : '';
  const dryRun = Boolean(values['dry-run']);
  const latestTagOverride = typeof values['latest-tag'] === 'string' ? values['latest-tag'] : '';
  const skipReleaseCheck = Boolean(values['skip-release-check']);
  if (!reportPath) {
    throw new Error('--report <path/to/report.json> is required');
  }
  return { reportPath, dryRun, latestTagOverride, skipReleaseCheck };
}

export function compareSemverTags(a, b) {
  const ma = /^v?(\d+)\.(\d+)\.(\d+)/.exec(String(a || '').trim());
  const mb = /^v?(\d+)\.(\d+)\.(\d+)/.exec(String(b || '').trim());
  if (!ma || !mb) return 0;
  for (let i = 1; i <= 3; i += 1) {
    const da = Number(ma[i]);
    const db = Number(mb[i]);
    if (da !== db) return da < db ? -1 : 1;
  }
  return 0;
}

function defaultGitTag() {
  try {
    const described = execFileSync('git', ['describe', '--tags', '--abbrev=0', 'origin/main'], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
    }).trim();
    if (described) return described;
  } catch {
    // fallback to local sorted tags
  }
  const sorted = execFileSync('git', ['tag', '-l', 'v*', '--sort=-v:refname'], {
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  }).trim();
  return sorted.split(/\r?\n/)[0]?.trim() || '';
}

function getLatestReleaseTag(ghRunner = defaultGh, gitTagRunner = defaultGitTag) {
  let ghErr = null;
  try {
    const raw = ghRunner(['release', 'list', '--repo', REPO, '--limit', '1', '--json', 'tagName']);
    const list = JSON.parse(raw || '[]');
    const tag = String(list[0]?.tagName || '').trim();
    if (tag) return tag;
  } catch (err) {
    ghErr = err;
  }
  try {
    const gitTag = String(gitTagRunner() || '').trim();
    if (gitTag) return gitTag;
  } catch (gitErr) {
    throw new Error(
      `Failed to resolve latest release tag (gh: ${ghErr ? String(ghErr) : 'empty'}; git: ${String(gitErr)})`,
    );
  }
  if (ghErr) {
    throw new Error(`Failed to resolve latest release tag from gh or git: ${String(ghErr)}`);
  }
  return '';
}

function defaultGh(args) {
  return execFileSync('gh', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim();
}

export function ghWithBodyFile(baseArgs, bodyContent, ghRunner = defaultGh) {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bcm-gh-body-'));
  if (process.platform !== 'win32') {
    fs.chmodSync(tmpDir, 0o700);
  }
  const tmpFile = path.join(tmpDir, 'body.md');
  try {
    fs.writeFileSync(tmpFile, bodyContent, { encoding: 'utf8', mode: 0o600 });
    if (process.platform !== 'win32') {
      fs.chmodSync(tmpFile, 0o600);
    }
    return ghRunner([...baseArgs, '--body-file', tmpFile]);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

function stripAnsi(text) {
  return String(text || '').replace(/\u001b\[[0-9;]*m/g, '');
}

export function isHarnessEnvError(err) {
  const text = stripAnsi(err || '');
  return /ERR_MODULE_NOT_FOUND|Cannot find package ['"]playwright-core['"]|Cannot find module ['"]playwright-core['"]/i.test(
    text,
  );
}

export function normalizeError(err) {
  const lines = stripAnsi(err || 'unknown error')
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean);
  const panicLine = lines.find((l) => /panicked at/i.test(l));
  const smokeLine = lines.find((l) => /LAUNCH SMOKE FAILED:/i.test(l));
  const picked = panicLine || smokeLine || lines[0] || 'unknown error';
  return redact(picked)
    .replace(/^.*LAUNCH SMOKE FAILED:\s*/i, '')
    .replace(/\b\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z?\b/g, '<ts>')
    .replace(/\bPID=\d+\b/gi, 'PID=<n>')
    .replace(/\b\d+ms\b/g, '<n>ms')
    .replace(/\(single snapshot:[^)]*\)/gi, '(single snapshot: <snapshot>)')
    .replace(/\b(https?:\/\/[^/\s'"]+)\/[^\s'"]*/gi, '$1/<path>')
    .replace(/\b\d{1,3}(?:,\d{3})+(?:\.\d+)?\b/g, '<num>')
    .replace(/\b\d+\.\d+\b/g, '<num>')
    .replace(/'[^'\r\n]{1,64}'/g, "'<str>'")
    .replace(/"[^"\r\n]{1,64}"/g, '"<str>"')
    .replace(/\b\d+\b/g, '<n>')
    .trim()
    .slice(0, 160);
}

export function computeSignature(scenario, assertion, _version) {
  return crypto
    .createHash('sha1')
    .update(`${scenario}:${assertion}`)
    .digest('hex')
    .slice(0, 12);
}

const GLOBAL_RUNTIME_SCOPE = 'global-runtime';

export function classifyGlobalRuntimeFailure(fail, norm) {
  const combined = `${stripAnsi(fail?.error || '')}\n${norm || ''}`;
  if (
    fail?.name === 'app-alive-after-scenarios' ||
    /target page, context or browser has been closed|browser has been closed|browser disconnected/i.test(combined) ||
    /exited during\/after scenarios|sandbox process exited/i.test(combined)
  ) {
    return {
      scope: GLOBAL_RUNTIME_SCOPE,
      kind: 'process-or-window-closed',
      canonicalNorm: 'global-runtime:process-or-window-closed',
    };
  }
  if (/panicked at/i.test(combined)) {
    return {
      scope: GLOBAL_RUNTIME_SCOPE,
      kind: 'backend-panic',
      canonicalNorm: `global-runtime:backend-panic:${norm}`,
    };
  }
  if (
    /cdp endpoint .* unreachable|#root empty|failed to attach to webview2 main page over cdp/i.test(
      combined,
    )
  ) {
    return {
      scope: GLOBAL_RUNTIME_SCOPE,
      kind: 'cdp-unreachable',
      canonicalNorm: `global-runtime:cdp-unreachable:${norm}`,
    };
  }
  return null;
}

export function coalesceFailures(realFailures, version) {
  const grouped = new Map();
  for (const fail of realFailures) {
    const norm = normalizeError(fail.error);
    const globalInfo = classifyGlobalRuntimeFailure(fail, norm);
    const scope = globalInfo ? globalInfo.scope : fail.name;
    const sigInput = globalInfo ? globalInfo.canonicalNorm : norm;
    const sig = computeSignature(scope, sigInput, version);
    const key = globalInfo ? `global:${sig}` : `scenario:${fail.name}:${sig}`;

    const existing = grouped.get(key);
    if (existing) {
      if (!existing.affectedScenarios.includes(fail.name)) {
        existing.affectedScenarios.push(fail.name);
      }
      if (!existing.primary.screenshot && fail.screenshot) {
        existing.primary = { ...existing.primary, screenshot: fail.screenshot };
      }
      for (const cErr of fail.consoleErrors || []) {
        if (existing.consoleErrors.length >= 8) break;
        if (!existing.consoleErrors.some((x) => x.text === cErr.text && x.at === cErr.at)) {
          existing.consoleErrors.push(cErr);
        }
      }
      existing.secondaryFailures.push(fail);
      if (fail.name === 'launch-smoke') {
        existing.isP0 = true;
      }
    } else {
      grouped.set(key, {
        primary: fail,
        norm,
        sig,
        scope,
        globalKind: globalInfo?.kind || null,
        affectedScenarios: [fail.name],
        secondaryFailures: [],
        consoleErrors: [...(fail.consoleErrors || []).slice(0, 8)],
        isP0: fail.name === 'launch-smoke',
      });
    }
  }
  return [...grouped.values()];
}

function extractErrorDetailBlock(body) {
  const m = /####\s*(?:失败详情|错误摘要)\s*\r?\n```text\r?\n([\s\S]*?)\r?\n```/.exec(String(body || ''));
  if (!m) return '';
  return m[1].replace(/\r?\n\r?\n\[同轮关联崩溃\][\s\S]*$/, '');
}

function findMatchingIssue(sig, scenario, version, ghRunner = defaultGh, norm = '', globalKind = null) {
  // 1. Check cross-version signature in open dogfood issues
  const bySigRaw = ghRunner([
    'issue', 'list',
    '--repo', REPO,
    '--state', 'open',
    '--label', 'dogfood',
    '--search', `dogfood-sig:${sig}`,
    '--json', 'number,title,comments',
  ]);
  const bySig = JSON.parse(bySigRaw || '[]');
  if (bySig.length > 0) {
    return bySig[0];
  }

  // 2. Fallback: converge open dogfood issues filed under older signatures with matching scope/scenario + normalized error
  if (norm || globalKind) {
    const openDogfoodRaw = ghRunner([
      'issue', 'list',
      '--repo', REPO,
      '--state', 'open',
      '--label', 'dogfood',
      '--limit', '50',
      '--json', 'number,title,body,comments',
    ]);
    const openDogfood = JSON.parse(openDogfoodRaw || '[]');
    const matchedOpen = openDogfood.find((it) => {
      const body = String(it.body || '');
      const detail = extractErrorDetailBlock(body);
      if (globalKind) {
        if (!detail) return false;
        const detailNorm = normalizeError(detail);
        const detailGlobal = classifyGlobalRuntimeFailure({ name: '', error: detail }, detailNorm);
        if (!detailGlobal || detailGlobal.kind !== globalKind) return false;
        if (globalKind === 'process-or-window-closed') return true;
        return Boolean(norm && detailNorm === norm);
      }
      const hasScenario = body.includes(`(${scenario})`) || body.includes(`（${scenario}）`);
      if (!hasScenario) return false;
      return Boolean(detail && normalizeError(detail) === norm);
    });
    if (matchedOpen) {
      return matchedOpen;
    }
  }

  // 2. For launch-smoke failures, check existing bug (open or closed) matching the exact release version (e.g. #15 for v0.4.0)
  if (scenario === 'launch-smoke' && version && version !== 'unknown') {
    const bugsRaw = ghRunner([
      'issue', 'list',
      '--repo', REPO,
      '--state', 'all',
      '--label', 'bug',
      '--limit', '30',
      '--json', 'number,state,title,body,comments',
    ]);
    const bugs = JSON.parse(bugsRaw || '[]');
    const matched = bugs.find(
      (it) =>
        (it.title?.includes(version) || it.body?.includes(version)) &&
        /打不开|启动|panic|crash|launch/i.test(`${it.title} ${it.body}`),
    );
    if (matched) {
      return matched;
    }
  }

  return null;
}

export function runCli(argv = process.argv.slice(2), options = {}) {
const ghRunner = options.ghRunner || defaultGh;
const gitTagRunner = options.gitTagRunner || defaultGitTag;
const { reportPath, dryRun, latestTagOverride, skipReleaseCheck } = parseArgs(argv);
const report = JSON.parse(fs.readFileSync(reportPath, 'utf8'));
const version = report.version || 'unknown';

const failures = [];
if (report.launchFailure) {
  failures.push({
    name: 'launch-smoke',
    error: report.launchFailure,
    screenshot: null,
    consoleErrors: [],
  });
}
for (const sc of report.scenarios || []) {
  if (sc.status === 'failed') {
    failures.push({
      name: sc.name,
      error: sc.error || 'Scenario failed',
      screenshot: sc.screenshot || null,
      consoleErrors: sc.consoleErrors || [],
    });
  }
}

if (failures.length === 0) {
  console.log(JSON.stringify({ ok: true, filed: 0, commented: 0 }));
  return;
}

const actions = [];
const realFailures = [];

for (const fail of failures) {
  if (isHarnessEnvError(fail.error)) {
    actions.push({
      action: 'skipped-harness-env-error',
      scenario: fail.name,
      reason: 'Local dogfood harness Node dependency error (not an application bug)',
    });
    continue;
  }
  realFailures.push(fail);
}

if (realFailures.length === 0) {
  console.log(JSON.stringify({ ok: true, actions }, null, 2));
  return;
}

const isSemverVersion = /^v?\d+\.\d+\.\d+/.test(version);
const latestReleaseTag = !isSemverVersion || skipReleaseCheck
  ? ''
  : (latestTagOverride || (dryRun ? '' : getLatestReleaseTag(ghRunner, gitTagRunner)));
if (latestReleaseTag && compareSemverTags(version, latestReleaseTag) < 0) {
  for (const fail of realFailures) {
    actions.push({
      action: 'skipped-stale-release-version',
      scenario: fail.name,
      version,
      latestReleaseTag,
    });
  }
  console.log(JSON.stringify({ ok: true, actions }, null, 2));
  return;
}

const coalescedFailures = coalesceFailures(realFailures, version);

for (const item of coalescedFailures) {
  const fail = item.primary;
  const norm = item.norm;
  const sig = item.sig;
  const existing = findMatchingIssue(sig, fail.name, version, ghRunner, norm, item.globalKind);

  const consoleSnippet = (item.consoleErrors || [])
    .slice(0, 8)
    .map((c) => `- [${c.at}] ${redact(c.text)}`)
    .join('\n');

  const secondaryDetails = item.secondaryFailures
    .map((sec) => `- [${sec.name}] ${redact(stripAnsi(sec.error)).slice(0, 300)}`)
    .join('\n');
  const combinedDetailText = secondaryDetails
    ? `${redact(stripAnsi(fail.error)).slice(0, 1800)}\n\n[同轮关联崩溃]\n${secondaryDetails}`
    : redact(stripAnsi(fail.error)).slice(0, 2500);
  const affectedLine =
    item.scope === GLOBAL_RUNTIME_SCOPE || item.affectedScenarios.length > 1
      ? `- **受影响场景**：${redact(item.affectedScenarios.map(scenarioLabel).join('、'))}`
      : null;
  const scopeLine =
    item.scope === GLOBAL_RUNTIME_SCOPE
      ? `- **根因作用域**：\`${GLOBAL_RUNTIME_SCOPE}\``
      : null;

  if (existing) {
    if (existing.state === 'CLOSED') {
      actions.push({
        action: 'skipped-already-fixed',
        issueNumber: existing.number,
        sig,
        reason: `Issue #${existing.number} already closed for ${version}`,
      });
      continue;
    }
    const prevRecurrence = (existing.comments || []).filter((c) =>
      String(c.body || '').includes('再次出现'),
    ).length;
    const count = prevRecurrence + 2;
    const commentBody = redact([
      `### 持续试用复现：再次出现 ${count}×`,
      ``,
      `- **去重签名**：\`dogfood-sig:${sig}\``,
      scopeLine,
      `- **运行编号**：\`${redact(report.runId)}\``,
      `- **版本号**：\`${redact(version)}\``,
      `- **测试场景**：${redact(scenarioLabel(fail.name))}`,
      affectedLine,
      fail.screenshot ? `- **截图路径**：\`${redact(fail.screenshot)}\`` : null,
      ``,
      `#### 错误摘要`,
      '```text',
      combinedDetailText.slice(0, 2000),
      '```',
      consoleSnippet ? `\n#### 控制台报错\n${consoleSnippet}` : null,
    ]
      .filter(Boolean)
      .join('\n'));

    if (dryRun) {
      actions.push({ action: 'would-comment', issueNumber: existing.number, sig, count });
    } else {
      const commentUrl = ghWithBodyFile(
        ['issue', 'comment', String(existing.number), '--repo', REPO],
        commentBody,
        ghRunner,
      );
      actions.push({ action: 'commented', issueNumber: existing.number, sig, count, url: commentUrl });
    }
  } else {
    const zhSummary = summarizeErrorZh(norm);
    const zhScene = item.scope === GLOBAL_RUNTIME_SCOPE ? '全局运行环境' : (SCENARIO_ZH_LABELS[fail.name] || fail.name);
    const title = redact(`[自动巡检] ${zhScene}异常 (${version})：${zhSummary}`);
    const labels = item.isP0
      ? 'agent-found,dogfood,bug,P0'
      : 'agent-found,dogfood,bug';
    const body = redact([
      `<!-- dogfood-sig:${sig} -->`,
      `### 持续试用自动发现异常`,
      ``,
      `- **去重签名**：\`dogfood-sig:${sig}\``,
      scopeLine,
      `- **运行编号**：\`${redact(report.runId)}\``,
      `- **版本号**：\`${redact(version)}\``,
      `- **测试场景**：${redact(scenarioLabel(fail.name))}`,
      affectedLine,
      fail.screenshot ? `- **截图路径**：\`${redact(fail.screenshot)}\`` : null,
      ``,
      `#### 失败详情`,
      '```text',
      combinedDetailText,
      '```',
      consoleSnippet ? `\n#### 控制台报错\n${consoleSnippet}` : null,
      ``,
      `#### 复现命令`,
      '```powershell',
      `pwsh -NoProfile -File scripts/dogfood/run.ps1 -Tag ${redact(version)} -SkipInstall -SkipFileIssues`,
      '```',
    ]
      .filter(Boolean)
      .join('\n'));

    if (dryRun) {
      actions.push({ action: 'would-create', title, sig, labels });
    } else {
      const issueUrl = ghWithBodyFile(
        ['issue', 'create', '--repo', REPO, '--title', title, '--label', labels],
        body,
        ghRunner,
      );
      actions.push({ action: 'created', sig, url: issueUrl });
    }
  }
}

console.log(JSON.stringify({ ok: true, actions }, null, 2));
}

const isMain =
  Boolean(process.argv[1]) &&
  isCliEntrypoint(import.meta.url, path.resolve(process.argv[1]));

if (isMain) {
  runCli();
}
