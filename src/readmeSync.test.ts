/// <reference types="vite/client" />
import { describe, expect, it } from 'vitest';
import readmeMd from '../README.md?raw';
import changelogMd from '../CHANGELOG.md?raw';
import subsystemsReadmeMd from '../docs/subsystems/README.md?raw';
import contributorsMd from '../docs/contributors.md?raw';
import codeStandardsMd from '../docs/code-standards.md?raw';
import dogfoodMd from '../docs/dogfood.md?raw';
import lessonsMd from '../LESSONS.md?raw';
import uiTokensMd from '../docs/ui-spec/binance-extracted-tokens.md?raw';
import superpowerSpecMd from '../docs/superpowers/specs/2026-12-03-binance-fusion-terminal-design.md?raw';
import superpowerM1Md from '../docs/superpowers/plans/2026-12-04-m1-foundation-network-notify.md?raw';
import superpowerM2Md from '../docs/superpowers/plans/2026-12-04-m2-copy-trading-penetration-timeline.md?raw';
import superpowerM3Md from '../docs/superpowers/plans/2026-12-04-m3-short-term-elf-coinglass-phone-alerts.md?raw';
import visualPrototypeHtml from '../docs/prototypes/visual-terminal-prototype.html?raw';
import bugReportYml from '../.github/ISSUE_TEMPLATE/bug_report.yml?raw';
import prTemplateMd from '../.github/pull_request_template.md?raw';
import tasteIndexHtml from '../taste/binance/index.html?raw';
import bcmAppLibRs from '../src-tauri/crates/bcm-app/src/lib.rs?raw';
import bcmStorageLibRs from '../src-tauri/crates/bcm-storage/src/lib.rs?raw';
import packageJson from '../package.json';
import { defaultBridge } from './bridge/client';

const EXPECTED_SCREENSHOTS = [
  'hero-futures-dark.png',
  'copy-penetration.png',
  'copy-lobby.png',
  'anomaly-radar.png',
  'ai-strategy.png',
  'square-readonly.png',
  'trading-academy.png',
  'mobile-futures.png',
  'mobile-anomaly.png',
];

const diskScreenshots = Object.keys(import.meta.glob('../docs/screenshots/*.png'))
  .map((p) => p.split('/').pop()!)
  .sort();

describe('README screenshots, download matrix, templates & subsystem docs sync (#236, #348)', () => {
  it('syncs all 9 unified dark docs/screenshots/*.png files with README.md without missing, orphan, or partial light-theme split images', () => {
    expect(diskScreenshots).toEqual([...EXPECTED_SCREENSHOTS].sort());

    const referenced = Array.from(
      readmeMd.matchAll(/\.\/docs\/screenshots\/([a-z0-9-]+\.png)/gi),
    ).map((m) => m[1]);
    const uniqueReferenced = Array.from(new Set(referenced)).sort();

    expect(uniqueReferenced).toEqual([...EXPECTED_SCREENSHOTS].sort());
    expect(readmeMd).not.toContain('prefers-color-scheme: light');
  });

  it('includes complete multi-platform download matrix, data dirs, and core feature highlights in README.md', () => {
    expect(readmeMd).toContain('./docs/screenshots/ai-strategy.png');
    expect(readmeMd).toMatch(/AI\s*策略/);

    // Strategy count & core new features (#348)
    expect(readmeMd).not.toMatch(/(?:4|四)\s*套(?:确定性)?策略/);
    expect(readmeMd).toContain('6 套');
    expect(readmeMd).toMatch(/链上\s*P\s*小将\s*·\s*枯坐抓金狗|链上金狗雷达/);
    expect(readmeMd).toMatch(/个人只读\s*API\s*仓位对照|个人仓位对照/);
    expect(readmeMd).toMatch(/端内签名(?:自动|在线)更新/);

    // Windows / macOS / Linux / Android artifacts
    expect(readmeMd).toContain('*-windows-amd64-setup.exe');
    expect(readmeMd).toContain('*-windows-amd64.exe');
    expect(readmeMd).toContain('*-windows-arm64-setup.exe');
    expect(readmeMd).toContain('*-windows-arm64.exe');
    expect(readmeMd).toContain('*-darwin-arm64.dmg');
    expect(readmeMd).toContain('.zip');
    expect(readmeMd).not.toContain('.app.tar.gz');
    const downloadSectionMatch = readmeMd.match(/## 全平台下载[\s\S]*?(?=\n## 架构设计)/);
    expect(downloadSectionMatch).not.toBeNull();
    const downloadSection = downloadSectionMatch![0];
    expect(downloadSection).not.toContain('ci.yml');
    expect(downloadSection).not.toContain('cargo check');
    expect(readmeMd).toContain('./CHANGELOG.md');
    expect(changelogMd).toContain('v0.5.34');
    expect(changelogMd).toContain('v0.5.33');
    expect(changelogMd).toContain('v0.5.35');
    expect(changelogMd).toContain('v0.5.36');
    expect(changelogMd).toMatch(
      new RegExp(`^###\\s+\\[?v${packageJson.version.replace(/\./g, '\\.')}\\]?`, 'm'),
    );
    expect(readmeMd).toContain('*-linux-amd64.deb');
    expect(readmeMd).toContain('`*-linux-amd64`');
    expect(readmeMd).toContain('`*-linux-arm64`');
    expect(readmeMd).toContain('*-android-arm64.apk');

    // Multi-OS data directories
    expect(readmeMd).toContain('~/Library/Application Support/com.bcm.terminal');
    expect(readmeMd).toContain('~/.local/share/com.bcm.terminal');

    // CI coverage wording & updater/SmartScreen/build command accuracy (#467, #586)
    expect(readmeMd).not.toContain('每次发版均通过 Windows / macOS / Linux / Android 四端 CI 质量门禁');
    expect(readmeMd).not.toMatch(/Windows（[^）]*MSI[^）]*）/i);
    expect(readmeMd).toMatch(/Linux.*Android.*Windows\s*便携版.*只读版本提醒/);
    expect(readmeMd).toContain('SmartScreen');
    expect(readmeMd).toContain('更多信息');
    expect(readmeMd).toContain('仍要运行');
    expect(readmeMd).toContain('Node.js >= 22.12');
    expect(readmeMd).not.toContain('Node.js >= 20');
    expect(readmeMd).toContain('libwebkit2gtk-4.1-dev');
    expect(readmeMd).not.toMatch(/(?<!lib)webkit2gtk-4\.1(?!-dev)/);
    expect(readmeMd).toContain('pkg-config / file');
    expect(readmeMd).not.toMatch(/npm run tauri:build -- -c '\{"version"/);
    expect(readmeMd).toContain('ConvertTo-Json -Compress');
    expect(readmeMd).toContain('CFG_JSON=$(node -e');
    expect(readmeMd).toContain('tauri-plugin-bcm-android');
    expect(readmeMd).toMatch(/STRAT\["bcm-strategy<br\/>6套量化回测[^"]*「链上 P 小将 · 枯坐抓金狗」"\]/);
  });

  it('keeps contributors, code-standards, LESSONS, and dogfood docs aligned with AGENTS.md (#467, #537, #586, #624)', () => {
    expect(contributorsMd).toContain('简体中文');
    expect(dogfoodMd).toMatch(/外发通道硬阻断[\s\S]*ntfy/);
    expect(dogfoodMd).toMatch(/macOS[\s\S]*Linux/);
    expect(dogfoodMd).toContain('cdp-unsupported');
    expect(dogfoodMd).toMatch(/WKWebView|WebKitGTK/);
    expect(dogfoodMd).toContain('BinanceCopyMonitor-v2-darwin-');
    expect(dogfoodMd).toContain('BinanceCopyMonitor-v2-linux-');
    expect(dogfoodMd).not.toContain('sha1(scenario + assertion + version)');
    expect(dogfoodMd).toContain('${scenario}:${assertion}');
    expect(codeStandardsMd).toMatch(
      /PR 描述或快车道提交\/Issue 验收评论中附上 `layoutScore`/,
    );
    expect(codeStandardsMd).toContain('npm run build:vite');
    expect(codeStandardsMd).not.toMatch(/\bnpm run build\b(?!:)/);
    expect(lessonsMd).not.toMatch(/branched from `origin\/main`, open a PR, and merge via `gh pr merge/);
  });

  it('keeps docs/subsystems/README.md, UI tokens spec, archived docs, GitHub templates, and taste canvas synchronized (#624)', () => {
    expect(subsystemsReadmeMd).toContain('10 种异动类型');
    expect(subsystemsReadmeMd).toContain('6 套量化策略预设');
    expect(subsystemsReadmeMd).toContain('6-tab');
    expect(subsystemsReadmeMd).toContain('MemeRadarTab');

    // Every registered Tauri IPC command in bcm-app/src/lib.rs must be indexed in docs/subsystems/README.md
    const handlerMatch = bcmAppLibRs.match(/generate_handler!\[([\s\S]*?)\]/);
    expect(handlerMatch).not.toBeNull();
    const registeredCommands = Array.from(
      handlerMatch![1].matchAll(/commands::([a-z0-9_]+)/gi),
    ).map((m) => m[1]);
    expect(registeredCommands.length).toBeGreaterThanOrEqual(70);
    for (const cmd of registeredCommands) {
      expect(subsystemsReadmeMd, `Missing IPC command ${cmd} in docs/subsystems/README.md`).toContain(
        `\`${cmd}\``,
      );
    }

    // Every SQLite table in bcm-storage/src/lib.rs must be indexed in docs/subsystems/README.md
    const sqliteTables = Array.from(
      bcmStorageLibRs.matchAll(/CREATE TABLE IF NOT EXISTS\s+([a-z0-9_]+)/gi),
    ).map((m) => m[1]);
    expect(sqliteTables.length).toBeGreaterThanOrEqual(15);
    for (const tbl of sqliteTables) {
      expect(subsystemsReadmeMd, `Missing SQLite table ${tbl} in docs/subsystems/README.md`).toContain(
        `\`${tbl}\``,
      );
    }

    expect(uiTokensMd).toContain('6-Tab');
    expect(uiTokensMd).not.toContain('5-Tab');
    expect(uiTokensMd).toMatch(/--color-SecondaryText[^#\n]*#b7bdc6/i);

    for (const archivedDoc of [
      superpowerSpecMd,
      superpowerM1Md,
      superpowerM2Md,
      superpowerM3Md,
      visualPrototypeHtml,
    ]) {
      expect(archivedDoc.slice(0, 600)).toContain('历史归档');
    }

    expect(bugReportYml).toContain('链上金狗雷达');
    expect(bugReportYml).not.toContain('v0.5.15');
    expect(prTemplateMd).toContain('Closes #');

    expect(tasteIndexHtml).toContain('<html lang="zh-CN">');
    expect(tasteIndexHtml).not.toContain('<title>Taste · Dark Crypto Terminal</title>');
    expect(tasteIndexHtml).toContain('暗黑加密终端');
  });

  it('provides consistent, rich browser-preview fixtures for AI 策略 backtest and paper portfolio', async () => {
    const reports = await defaultBridge.compareStrategyPresets('BTCUSDT', '15m', 240);
    expect(reports).toHaveLength(6);

    const profitFactors = new Set(reports.map((r) => r.profit_factor));
    expect(profitFactors.size).toBe(6);

    for (const rep of reports) {
      expect(rep.equity_curve.length).toBeGreaterThanOrEqual(10);
      if (rep.total_trades > 0) {
        expect(rep.trades.length).toBeGreaterThan(0);
      }
    }

    const state = await defaultBridge.getStrategyState();
    expect(state.portfolio.open_positions.length).toBeGreaterThan(0);
    expect(state.logs.length).toBeGreaterThan(0);
    for (const badSym of ['MUUSDT', 'SNDKUSDT', 'CLUSDT']) {
      expect(state.config.symbols).not.toContain(badSym);
    }
  });
});
