import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

/**
 * Determine whether the current ES module is being executed as the CLI entrypoint,
 * resolving relative paths and symlinks cleanly across platforms.
 * @param {string} metaUrl
 * @param {string} [argv1]
 * @returns {boolean}
 */
export function isCliEntrypoint(metaUrl, argv1 = process.argv[1]) {
  if (!argv1) return false;
  const normalizeHref = (p) => {
    const href = pathToFileURL(p).href;
    return process.platform === 'win32'
      ? href.replace(/^file:\/\/\/([a-z]):\//i, (_, d) => `file:///${d.toUpperCase()}:/`)
      : href;
  };
  const normMeta =
    process.platform === 'win32'
      ? metaUrl.replace(/^file:\/\/\/([a-z]):\//i, (_, d) => `file:///${d.toUpperCase()}:/`)
      : metaUrl;
  const resolved = path.resolve(argv1);
  if (normMeta === normalizeHref(resolved)) return true;
  try {
    const real = typeof fs.realpathSync.native === 'function'
      ? fs.realpathSync.native(resolved)
      : fs.realpathSync(resolved);
    return normMeta === normalizeHref(real);
  } catch {
    return false;
  }
}

/**
 * Parse CLI arguments supporting `--key value`, `--key=value`, boolean `--flag`, and `--` positional separator.
 * @param {string[]} argv
 * @param {{ flags?: string[] }} [options]
 * @returns {{ values: Record<string, string | boolean>, positional: string[] }}
 */
export function parseCliArgs(argv, options = {}) {
  const booleanFlags = new Set(options.flags || []);
  const values = {};
  const positional = [];

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (!arg || !arg.startsWith('--') || arg === '--') {
      if (arg === '--') {
        positional.push(...argv.slice(i + 1));
        break;
      }
      if (arg !== undefined) positional.push(arg);
      continue;
    }

    const eqIdx = arg.indexOf('=');
    if (eqIdx !== -1) {
      const key = arg.slice(2, eqIdx);
      const val = arg.slice(eqIdx + 1);
      values[key] = booleanFlags.has(key) ? val !== 'false' && val !== '0' : val;
      continue;
    }

    const key = arg.slice(2);
    if (booleanFlags.has(key)) {
      values[key] = true;
      continue;
    }

    if (i + 1 < argv.length) {
      values[key] = argv[i + 1];
      i += 1;
    }
  }

  return { values, positional };
}
