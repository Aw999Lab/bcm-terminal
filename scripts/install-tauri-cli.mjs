import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { isCliEntrypoint } from './lib/cli-args.mjs';

export function resolveLockedPackageVersion(repoRoot, pkgName) {
  const lockPath = path.join(repoRoot, 'package-lock.json');
  const lock = JSON.parse(fs.readFileSync(lockPath, 'utf8'));
  const entry = lock?.packages?.[`node_modules/${pkgName}`];
  const version = String(entry?.version || '').trim();
  if (!version) {
    throw new Error(`Missing pinned version for ${pkgName} in package-lock.json`);
  }
  return version;
}

if (process.argv[1] && isCliEntrypoint(import.meta.url, path.resolve(process.argv[1]))) {
  const repoRoot = process.cwd();
  const cliVer = resolveLockedPackageVersion(repoRoot, '@tauri-apps/cli');
  const installArgs = [
    'install',
    '--no-save',
    '--no-package-lock',
    '--no-audit',
    '--no-fund',
    '--prefer-offline',
    `@tauri-apps/cli@${cliVer}`,
  ];
  console.log(`[install-tauri-cli] Installing @tauri-apps/cli@${cliVer} from lockfile pin...`);
  if (process.platform === 'win32') {
    execFileSync('cmd.exe', ['/c', 'npm', ...installArgs], {
      cwd: repoRoot,
      stdio: 'inherit',
    });
  } else {
    execFileSync('npm', installArgs, {
      cwd: repoRoot,
      stdio: 'inherit',
    });
  }
}
