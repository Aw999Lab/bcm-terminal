import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { isCliEntrypoint, parseCliArgs } from './lib/cli-args.mjs';

const RUST_OR_INFRA_PATTERNS = [
  /^src-tauri\//,
  /^\.github\/workflows\//,
  /^package(-lock)?\.json$/,
];

const ANDROID_INFRA_PATTERNS = [
  /^scripts\/sign-android-apk\.sh$/,
  /^scripts\/configure-gradle-network\.sh$/,
  /^scripts\/configure-android-env\.sh$/,
  /^scripts\/install-tauri-cli\.mjs$/,
];

const WINDOWS_SCRIPT_PATTERNS = [
  /^scripts\/(?:check|release|smoke-launch)\.ps1$/,
  /^scripts\/lib\/.*\.ps1$/,
  /^scripts\/check\.test\.mjs$/,
  /^scripts\/dogfood\/.*\.ps1$/,
  /^scripts\/dogfood\/.*\.test\.mjs$/,
  /^scripts\/release\.test\.mjs$/,
  /^scripts\/check-invariants(?:\.test)?\.mjs$/,
];

const FRONTEND_OR_SCRIPT_PATTERNS = [
  /^src\//,
  /^scripts\//,
  /^public\//,
  /^taste\//,
  /^docs\/screenshots\//,
  /^docs\/subsystems\/README\.md$/,
  /^docs\/(?:code-standards|contributors|dogfood)\.md$/,
  /^docs\/ui-spec\/binance-extracted-tokens\.md$/,
  /^docs\/superpowers\//,
  /^docs\/prototypes\/visual-terminal-prototype\.html$/,
  /^\.github\/ISSUE_TEMPLATE\/bug_report\.yml$/,
  /^\.github\/pull_request_template\.md$/,
  /^README\.md$/i,
  /^CHANGELOG\.md$/i,
  /^LESSONS\.md$/i,
  /^index\.html$/,
  /^tsconfig.*\.json$/,
  /^vite\.config\..*$/,
];

const DOCS_OR_META_PATTERNS = [
  /^docs\//,
  /\.md$/i,
  /^\.github\/ISSUE_TEMPLATE\//,
  /^\.github\/pull_request_template\.md$/,
  /^(LICENSE|\.gitignore|\.gitattributes|\.editorconfig)$/,
];

function normalizeRepoPath(filePath) {
  return String(filePath || '')
    .trim()
    .replace(/\\/g, '/')
    .replace(/^\.\//, '');
}

function matchesAny(filePath, patterns) {
  return patterns.some((re) => re.test(filePath));
}

export function classifyChangedFiles(files, options = {}) {
  const { eventName = '', forceAll = false } = options;

  if (forceAll || eventName === 'workflow_dispatch' || !Array.isArray(files) || files.length === 0) {
    return {
      docsOnly: false,
      runFrontend: true,
      runRust: true,
      runAndroid: true,
      runWindowsScripts: true,
      reason: forceAll || eventName === 'workflow_dispatch' ? 'forced-or-dispatch' : 'empty-or-unknown-diff',
    };
  }

  let hasRustOrInfra = false;
  let hasAndroidInfra = false;
  let hasWindowsScripts = false;
  let hasFrontendOrScript = false;
  let hasUnknown = false;

  for (const rawFile of files) {
    const filePath = normalizeRepoPath(rawFile);
    if (!filePath) continue;

    if (matchesAny(filePath, RUST_OR_INFRA_PATTERNS)) {
      hasRustOrInfra = true;
    } else if (matchesAny(filePath, ANDROID_INFRA_PATTERNS)) {
      hasAndroidInfra = true;
      hasFrontendOrScript = true;
    } else if (matchesAny(filePath, WINDOWS_SCRIPT_PATTERNS)) {
      hasWindowsScripts = true;
      hasFrontendOrScript = true;
    } else if (matchesAny(filePath, FRONTEND_OR_SCRIPT_PATTERNS)) {
      hasFrontendOrScript = true;
    } else if (!matchesAny(filePath, DOCS_OR_META_PATTERNS)) {
      hasUnknown = true;
    }
  }

  const runRust = hasRustOrInfra || hasUnknown;
  const runAndroid = runRust || hasAndroidInfra;
  const runFrontend = runRust || hasAndroidInfra || hasFrontendOrScript;
  const runWindowsScripts = runRust || hasWindowsScripts;
  const docsOnly = !runRust && !runAndroid && !runFrontend;

  const reason = docsOnly
    ? 'docs-only'
    : runRust
      ? hasUnknown
        ? 'unknown-files-fallback'
        : 'rust-or-infra'
      : hasAndroidInfra
        ? 'android-infra'
        : 'frontend-only';

  return {
    docsOnly,
    runFrontend,
    runRust,
    runAndroid,
    runWindowsScripts,
    reason,
  };
}

export function readChangedFilesFromGit({ base, head, eventName = '' }) {
  if (!base || !head || /^0+$/.test(base)) {
    return null;
  }
  try {
    execFileSync('git', ['cat-file', '-e', `${base}^{commit}`], { stdio: 'ignore' });
    execFileSync('git', ['cat-file', '-e', `${head}^{commit}`], { stdio: 'ignore' });
    const diffRange = eventName === 'pull_request' ? [`${base}...${head}`] : [base, head];
    const out = execFileSync('git', ['diff', '--name-only', '-z', ...diffRange], {
      encoding: 'utf8',
    });
    return out.split('\0').filter(Boolean);
  } catch (err) {
    console.warn(`[ci-path-filter] git diff fallback to full CI: ${err instanceof Error ? err.message : String(err)}`);
    return null;
  }
}

if (process.argv[1] && isCliEntrypoint(import.meta.url, path.resolve(process.argv[1]))) {
  const { values: args } = parseCliArgs(process.argv.slice(2));
  const eventName = args.event || process.env.GITHUB_EVENT_NAME || '';
  const files = args['files-file']
    ? fs.readFileSync(args['files-file'], 'utf8').split(/\r?\n/).filter(Boolean)
    : readChangedFilesFromGit({
        base: args.base || '',
        head: args.head || 'HEAD',
        eventName,
      });

  const result = classifyChangedFiles(files, {
    eventName,
    forceAll: args['force-all'] === 'true',
  });

  const ghOut = args['github-output'] || process.env.GITHUB_OUTPUT;
  if (ghOut) {
    const lines = [
      `docs_only=${result.docsOnly}`,
      `run_frontend=${result.runFrontend}`,
      `run_rust=${result.runRust}`,
      `run_android=${result.runAndroid}`,
      `run_windows_scripts=${result.runWindowsScripts}`,
      `reason=${result.reason}`,
    ];
    fs.appendFileSync(ghOut, `${lines.join('\n')}\n`, 'utf8');
  }

  console.log(JSON.stringify(result));
}
