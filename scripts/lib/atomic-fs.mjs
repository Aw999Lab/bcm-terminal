import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

/**
 * Atomically writes UTF-8 text or binary Buffer via a temporary file in the same directory and `renameSync`.
 */
export function writeFileAtomic(filePath, content, encoding = 'utf8') {
  const dir = path.dirname(filePath);
  fs.mkdirSync(dir, { recursive: true });
  const tmpPath = `${filePath}.tmp.${process.pid}.${Date.now()}.${crypto.randomUUID().slice(0, 8)}`;
  try {
    if (Buffer.isBuffer(content) || ArrayBuffer.isView(content)) {
      fs.writeFileSync(tmpPath, content);
    } else {
      fs.writeFileSync(tmpPath, content, encoding);
    }
    fs.renameSync(tmpPath, filePath);
  } catch (err) {
    try {
      fs.rmSync(tmpPath, { force: true });
    } catch {
      // ignore cleanup failure
    }
    throw err;
  }
}

/**
 * Captures a Playwright screenshot to memory and writes it atomically to `outPath`.
 */
export async function screenshotAtomic(page, outPath, options = {}) {
  const { path: _ignoredPath, ...rest } = options;
  const buf = await page.screenshot({ ...rest, type: rest.type || 'png' });
  writeFileAtomic(outPath, buf);
  return outPath;
}

/**
 * Safely parses a JSON file, returning `fallback` when missing or corrupted.
 */
export function readJsonSafe(filePath, fallback = null) {
  if (!fs.existsSync(filePath)) return fallback;
  try {
    return JSON.parse(fs.readFileSync(filePath, 'utf8'));
  } catch (err) {
    console.warn(`[atomic-fs] Failed to parse JSON from ${filePath}: ${err instanceof Error ? err.message : String(err)}`);
    return fallback;
  }
}
