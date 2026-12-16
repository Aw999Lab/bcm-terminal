import fs from 'node:fs';
import path from 'node:path';
import { redactHomePaths } from './dogfood/lib/redact.mjs';
import { writeFileAtomic } from './lib/atomic-fs.mjs';
import { isCliEntrypoint, parseCliArgs } from './lib/cli-args.mjs';

export const DEFAULT_REPO = 'Aw999Lab/bcm-terminal';

export const PLATFORM_TARGETS = [
  { platform: 'windows-x86_64', asset: 'BinanceCopyMonitor-v2-windows-amd64-setup.exe' },
  { platform: 'windows-aarch64', asset: 'BinanceCopyMonitor-v2-windows-arm64-setup.exe' },
  { platform: 'darwin-aarch64', asset: 'BinanceCopyMonitor-v2-darwin-arm64.app.tar.gz' },
  { platform: 'darwin-x86_64', asset: 'BinanceCopyMonitor-v2-darwin-amd64.app.tar.gz' },
];

export function normalizeTagAndVersion(rawTag) {
  const trimmed = String(rawTag || '').trim();
  if (!trimmed) {
    throw new Error('Release tag must not be empty');
  }
  const version = trimmed.replace(/^v/, '');
  const tag = trimmed.startsWith('v') ? trimmed : `v${version}`;
  if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version)) {
    throw new Error(`Invalid semantic release tag/version: ${trimmed}`);
  }
  return { tag, version };
}

export function buildUpdaterManifest({
  dir,
  rawTag,
  repo = DEFAULT_REPO,
  pubDate = new Date().toISOString(),
  notes,
}) {
  const { tag, version } = normalizeTagAndVersion(rawTag);
  const platforms = {};

  for (const target of PLATFORM_TARGETS) {
    const assetPath = path.join(dir, target.asset);
    const sigPath = `${assetPath}.sig`;
    if (!fs.existsSync(sigPath)) {
      continue;
    }
    if (!fs.existsSync(assetPath)) {
      throw new Error(`Missing release binary for signature: ${target.asset}`);
    }
    const signature = fs.readFileSync(sigPath, 'utf8').trim();
    if (!signature) {
      throw new Error(`Empty signature file: ${target.asset}.sig`);
    }
    platforms[target.platform] = {
      signature,
      url: `https://github.com/${repo}/releases/download/${tag}/${target.asset}`,
    };
  }

  if (Object.keys(platforms).length === 0) {
    throw new Error(`No .sig updater artifacts found in ${dir}`);
  }

  const sanitizedNotes = typeof notes === 'string' ? redactHomePaths(notes).trim() : '';

  return {
    version,
    notes: sanitizedNotes || `BCM Terminal ${tag} 线上更新发布（升级后本地配置与数据库完整保留）`,
    pub_date: pubDate,
    platforms,
  };
}

if (process.argv[1] && isCliEntrypoint(import.meta.url, path.resolve(process.argv[1]))) {
  const { values: args } = parseCliArgs(process.argv.slice(2));
  const dir = args.dir || 'release-assets';
  const rawTag = args.tag || process.env.GITHUB_REF_NAME || process.env.RELEASE_TAG;
  const outPath = args.out || path.join(dir, 'latest.json');
  let notes = args.notes;
  if (!notes && args['notes-file']) {
    notes = fs.readFileSync(args['notes-file'], 'utf8');
  }
  const manifest = buildUpdaterManifest({
    dir,
    rawTag,
    repo: args.repo || process.env.GITHUB_REPOSITORY || DEFAULT_REPO,
    notes,
  });
  writeFileAtomic(outPath, `${JSON.stringify(manifest, null, 2)}\n`, 'utf8');
  console.log(`Generated ${outPath} for ${manifest.version} (${Object.keys(manifest.platforms).join(', ')})`);
}
