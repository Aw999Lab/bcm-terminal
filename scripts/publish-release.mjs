import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { redact } from './dogfood/lib/redact.mjs';
import { isCliEntrypoint, parseCliArgs } from './lib/cli-args.mjs';

const SAFE_DIAGNOSTIC_HEADERS = new Set([
  'x-github-request-id',
  'x-accepted-github-permissions',
  'x-oauth-scopes',
  'x-ratelimit-remaining',
  'x-ratelimit-reset',
  'retry-after',
]);

export function collectPublishAssetPaths(assetsDir) {
  if (!assetsDir || !fs.existsSync(assetsDir)) {
    throw new Error(`Release assets directory does not exist: ${assetsDir}`);
  }
  const entries = fs.readdirSync(assetsDir, { withFileTypes: true });
  const files = entries
    .filter(
      (ent) =>
        ent.isFile() &&
        (ent.name.startsWith('BinanceCopyMonitor-v2-') ||
          ent.name === 'SHA256SUMS' ||
          ent.name === 'latest.json'),
    )
    .map((ent) => ent.name)
    .sort();

  const hasBinary = files.some((name) => name.startsWith('BinanceCopyMonitor-v2-'));
  if (!hasBinary) {
    throw new Error(`No BinanceCopyMonitor-v2-* assets found in ${assetsDir}`);
  }
  if (!files.includes('SHA256SUMS')) {
    throw new Error(`Missing SHA256SUMS in ${assetsDir}`);
  }
  if (!files.includes('latest.json')) {
    throw new Error(`Missing latest.json in ${assetsDir}`);
  }
  return files.map((name) => path.join(assetsDir, name));
}

export function resolveTokenCandidates(env = process.env) {
  const candidates = [];
  const seen = new Set();
  const primary = String(env.GH_TOKEN || env.GITHUB_TOKEN || '').trim();
  if (primary) {
    const source = env.GH_TOKEN ? 'GH_TOKEN' : 'GITHUB_TOKEN';
    candidates.push({ source, token: primary });
    seen.add(primary);
  }
  const fallback = String(env.GH_RELEASE_TOKEN || '').trim();
  if (fallback && !seen.has(fallback)) {
    candidates.push({ source: 'GH_RELEASE_TOKEN', token: fallback });
    seen.add(fallback);
  }
  if (candidates.length === 0) {
    throw new Error('No GitHub token found (GH_TOKEN, GITHUB_TOKEN, or GH_RELEASE_TOKEN).');
  }
  return candidates;
}

export function classifyPublishError(errorText) {
  const text = String(errorText || '');
  if (/Resource not accessible by integration|\b403\b|HTTP 403/i.test(text)) {
    return 'permission_403';
  }
  if (/already_exists|Release already exists|release with tag .* already exists/i.test(text)) {
    return 'already_exists';
  }
  if (
    /\b(?:429|500|502|503|504)\b|ETIMEDOUT|ECONNRESET|ECONNREFUSED|EAI_AGAIN|TLS|socket hang up|timed out/i.test(
      text,
    )
  ) {
    return 'transient';
  }
  return 'fatal';
}

export function isReleaseNotFoundError(errorText) {
  return /release not found|\bHTTP 404\b|\b404\b/i.test(String(errorText || ''));
}

export function extractSafeDiagnosticHeaders(rawHttpResponse) {
  const text = String(rawHttpResponse || '');
  const headerBlock = text.split(/\r?\n\r?\n/, 1)[0] || '';
  const lines = headerBlock.split(/\r?\n/).filter(Boolean);
  const statusLine = lines[0]?.startsWith('HTTP/') ? lines[0].trim() : '';
  const headers = {};
  for (const line of lines.slice(1)) {
    const idx = line.indexOf(':');
    if (idx <= 0) continue;
    const key = line.slice(0, idx).trim().toLowerCase();
    if (!SAFE_DIAGNOSTIC_HEADERS.has(key)) continue;
    headers[key] = line.slice(idx + 1).trim();
  }
  return { statusLine, headers };
}

function scrubTokens(text, tokens = []) {
  let out = String(text || '');
  for (const tok of tokens) {
    if (tok && tok.length >= 4) {
      out = out.split(tok).join('<REDACTED_TOKEN>');
    }
  }
  return out;
}

function formatGhError(err, tokensToScrub = []) {
  const msg = typeof err?.message === 'string' ? err.message.trim() : '';
  const stderr = typeof err?.stderr === 'string' ? err.stderr.trim() : '';
  const stdout = typeof err?.stdout === 'string' ? err.stdout.trim() : '';
  const parts = [];
  if (msg) parts.push(msg);
  if (stderr && !msg.includes(stderr)) parts.push(stderr);
  if (stdout && !msg.includes(stdout)) parts.push(stdout);
  return scrubTokens(redact(parts.join('\n')), tokensToScrub);
}

function defaultExecGh(args, env) {
  try {
    return execFileSync('gh', args, {
      encoding: 'utf8',
      env,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
  } catch (err) {
    const tokens = [env?.GH_TOKEN, env?.GITHUB_TOKEN, env?.GH_RELEASE_TOKEN].filter(Boolean);
    const wrapped = new Error(formatGhError(err, tokens));
    wrapped.stdout = typeof err?.stdout === 'string' ? scrubTokens(redact(err.stdout), tokens) : '';
    wrapped.stderr = typeof err?.stderr === 'string' ? scrubTokens(redact(err.stderr), tokens) : '';
    wrapped.status = err?.status;
    throw wrapped;
  }
}

export function collectGitHubDiagnostics({ repo, execGh, env }) {
  const diag = {
    immutableReleases: 'unknown',
    repoPermissions: null,
    releasesProbe: null,
  };
  try {
    const immRaw = execGh(['api', '-i', `repos/${repo}/immutable-releases`], env);
    const bodyStart = immRaw.search(/\r?\n\r?\n/);
    const body = bodyStart >= 0 ? immRaw.slice(bodyStart).trim() : '';
    try {
      const parsed = JSON.parse(body);
      diag.immutableReleases = `enabled=${Boolean(parsed?.enabled)}`;
    } catch {
      diag.immutableReleases = extractSafeDiagnosticHeaders(immRaw).statusLine || 'ok';
    }
  } catch (err) {
    diag.immutableReleases = `probe_error(${extractSafeDiagnosticHeaders(err?.stdout || err?.stderr || err?.message).statusLine || 'unknown'})`;
  }

  try {
    const repoRaw = execGh(['api', '-i', `repos/${repo}`], env);
    const bodyStart = repoRaw.search(/\r?\n\r?\n/);
    const body = bodyStart >= 0 ? repoRaw.slice(bodyStart).trim() : '';
    const parsedRepo = JSON.parse(body || '{}');
    diag.repoPermissions = parsedRepo?.permissions || null;
  } catch (err) {
    diag.repoPermissions = extractSafeDiagnosticHeaders(err?.stdout || err?.stderr || err?.message);
  }

  try {
    const relRaw = execGh(['api', '-i', `repos/${repo}/releases?per_page=1`], env);
    diag.releasesProbe = extractSafeDiagnosticHeaders(relRaw);
  } catch (err) {
    diag.releasesProbe = extractSafeDiagnosticHeaders(err?.stdout || err?.stderr || err?.message);
  }
  return diag;
}

export async function publishGitHubRelease(options, deps = {}) {
  const {
    tag,
    title = '',
    repo,
    targetCommitish = '',
    notesFile,
    assetsDir,
    prerelease = false,
    verifyTag = false,
    eventName = '',
    maxAttempts = 3,
    backoffMs = [3000, 8000],
    env = process.env,
  } = options;

  if (!tag) throw new Error('Release --tag is required');
  const resolvedTitle = String(title || '').replace(/[\r\n]+/g, ' ').trim() || tag;
  if (!repo) throw new Error('Repository --repo is required');
  if (!notesFile || !fs.existsSync(notesFile)) {
    throw new Error(`Release notes file does not exist: ${notesFile}`);
  }

  const assets = collectPublishAssetPaths(assetsDir);
  const tokenCandidates = resolveTokenCandidates(env);
  const tokensToScrub = tokenCandidates.map((c) => c.token);
  const execGh = deps.execGh ?? defaultExecGh;
  const sleep = deps.sleep ?? ((ms) => new Promise((resolve) => setTimeout(resolve, ms)));
  const logger = deps.logger ?? console;

  logger.log(
    `[publish-release] tag=${tag} repo=${repo} event=${eventName || 'unknown'} prerelease=${prerelease} verifyTag=${verifyTag} assets=${assets.length} tokenCandidates=${tokenCandidates.map((c) => c.source).join(',')}`,
  );

  let lastError = null;
  let sawNotFoundBeforeCreate = false;
  for (let cIdx = 0; cIdx < tokenCandidates.length; cIdx += 1) {
    const candidate = tokenCandidates[cIdx];
    const callEnv = { ...env, GH_TOKEN: candidate.token };

    for (let attempt = 1; attempt <= maxAttempts; attempt += 1) {
      try {
        let existing = null;
        try {
          const viewOut = execGh(
            ['release', 'view', tag, '--repo', repo, '--json', 'url,isDraft,isPrerelease'],
            callEnv,
          );
          existing = JSON.parse(viewOut);
        } catch (viewErr) {
          const viewMsg = formatGhError(viewErr, tokensToScrub);
          if (!isReleaseNotFoundError(viewMsg)) {
            throw viewErr;
          }
          sawNotFoundBeforeCreate = true;
        }

        if (existing) {
          if (existing.isDraft) {
            const draftErr = new Error(
              `检测到同名草稿 Release（${tag}，draft: true），拒绝覆盖预先创建的草稿 Release。`,
            );
            draftErr.nonRetryable = true;
            throw draftErr;
          }
          if (prerelease && !existing.isDraft && (!sawNotFoundBeforeCreate || !existing.isPrerelease)) {
            const conflictErr = new Error(
              `拒绝以 prerelease 模式覆盖已存在的非草稿 Release（${tag}）。`,
            );
            conflictErr.nonRetryable = true;
            throw conflictErr;
          }
          logger.log(
            `[publish-release] Release ${tag} already exists (${existing.url || 'no-url'}); syncing notes and uploading ${assets.length} assets with --clobber (token=${candidate.source}, attempt=${attempt})...`,
          );
          const editArgs = ['release', 'edit', tag, '--repo', repo, '--title', resolvedTitle, '--notes-file', notesFile];
          if (!prerelease && existing.isPrerelease) {
            editArgs.push('--prerelease=false');
          }
          execGh(editArgs, callEnv);
          execGh(
            ['release', 'upload', tag, ...assets, '--repo', repo, '--clobber'],
            callEnv,
          );
          return {
            ok: true,
            mode: 'updated',
            tag,
            url: existing.url || '',
            tokenSource: candidate.source,
            attempt,
          };
        }

        const createArgs = [
          'release',
          'create',
          tag,
          ...assets,
          '--repo',
          repo,
          '--title',
          resolvedTitle,
          '--notes-file',
          notesFile,
        ];
        if (prerelease) {
          createArgs.push('--prerelease');
        }
        if (verifyTag && !prerelease) {
          createArgs.push('--verify-tag');
        } else if (targetCommitish) {
          createArgs.push('--target', targetCommitish);
        }

        logger.log(
          `[publish-release] Creating release ${tag} with ${assets.length} assets (token=${candidate.source}, attempt=${attempt}/${maxAttempts})...`,
        );
        const createOut = execGh(createArgs, callEnv);
        return {
          ok: true,
          mode: 'created',
          tag,
          url: String(createOut || '').trim(),
          tokenSource: candidate.source,
          attempt,
        };
      } catch (err) {
        lastError = err;
        const msg = formatGhError(err, tokensToScrub);
        if (err?.nonRetryable) {
          throw err;
        }
        const errClass = classifyPublishError(msg);
        logger.warn(
          `[publish-release] Attempt ${attempt}/${maxAttempts} failed (token=${candidate.source}, class=${errClass}): ${msg}`,
        );
        if (errClass === 'permission_403') {
          const diag = collectGitHubDiagnostics({ repo, execGh, env: callEnv });
          logger.warn(
            `[publish-release] 403 Diagnostics: immutableReleases=${diag.immutableReleases}, repoPermissions=${JSON.stringify(diag.repoPermissions)}, releasesProbe=${JSON.stringify(diag.releasesProbe)}`,
          );
        }
        if (errClass === 'fatal') {
          break;
        }
        if (attempt < maxAttempts) {
          const waitMs = backoffMs[Math.min(attempt - 1, backoffMs.length - 1)] ?? 3000;
          await sleep(waitMs);
        }
      }
    }

    if (cIdx + 1 < tokenCandidates.length) {
      logger.warn(
        `[publish-release] Exhausted retries for ${candidate.source}; falling back to ${tokenCandidates[cIdx + 1].source}...`,
      );
    }
  }

  logger.error(
    `::error::GitHub Release 发布失败（tag=${tag}）。请查看上方 403/API 诊断日志（x-github-request-id / x-accepted-github-permissions）；本次构建全平台产物与 SHA256SUMS 已完整保存在 BinanceCopyMonitor-v2-all-platforms artifact 中，可随时用于核验补发。`,
  );
  throw lastError || new Error(`Failed to publish GitHub release ${tag}`);
}

if (process.argv[1] && isCliEntrypoint(import.meta.url, path.resolve(process.argv[1]))) {
  const { values: args } = parseCliArgs(process.argv.slice(2), { flags: ['prerelease', 'verify-tag'] });
  const titleFile = String(args['title-file'] || '').trim();
  const titleFromFile = titleFile && fs.existsSync(titleFile) ? fs.readFileSync(titleFile, 'utf8').trim() : '';
  const resolvedCliTitle = String(args.title || titleFromFile || '').trim();
  publishGitHubRelease({
    tag: String(args.tag || process.env.RESOLVED_TAG || '').trim(),
    title: resolvedCliTitle,
    repo: String(args.repo || process.env.GITHUB_REPOSITORY || '').trim(),
    targetCommitish: String(args.target || process.env.GITHUB_SHA || '').trim(),
    notesFile: String(args['notes-file'] || 'release-notes.md').trim(),
    assetsDir: String(args['assets-dir'] || 'release-assets').trim(),
    prerelease: Boolean(args.prerelease),
    verifyTag: Boolean(args['verify-tag']),
    eventName: String(process.env.GITHUB_EVENT_NAME || '').trim(),
  })
    .then((res) => {
      console.log(JSON.stringify(res));
    })
    .catch((err) => {
      console.error(formatGhError(err));
      process.exit(1);
    });
}
