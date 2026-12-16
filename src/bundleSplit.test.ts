/// <reference types="vite/client" />
import { describe, expect, it } from 'vitest';
import mainSrc from './main.tsx?raw';
import appSrc from './App.tsx?raw';
import alertOverlaySrc from './windows/alert-overlay/AlertOverlayApp.tsx?raw';
import clientSrc from './bridge/client.ts?raw';
import viteCfg from '../vite.config.ts?raw';

describe('Bundle splitting and entry isolation (#124, #280)', () => {
  it('isolates #alert-overlay from main App business views in main.tsx and lazy-loads non-initial routes in App.tsx', () => {
    // main.tsx must branch on #alert-overlay before loading ./App so overlay window skips main app bundle
    expect(mainSrc).toContain('#alert-overlay');
    expect(mainSrc).toMatch(/import\(['"]\.\/windows\/alert-overlay\/AlertOverlayApp['"]\)/);
    expect(mainSrc).toMatch(/import\(['"]\.\/App['"]\)/);
    // main.tsx must not statically pull full workbench tokens.css into #alert-overlay
    expect(mainSrc).not.toMatch(/^import\s+['"]\.\/design-system\/tokens\.css['"]/m);
    expect(mainSrc).toContain('./design-system/tokens.css');
    expect(alertOverlaySrc).toContain('base-tokens.css');
    // App.tsx must not duplicate AlertOverlayApp branching handled by main.tsx
    expect(appSrc).not.toContain('AlertOverlayApp');

    // App.tsx must not have runtime (non-type) static imports of secondary feature views or settings drawer
    const runtimeStaticImports = appSrc
      .split(/\r?\n/)
      .filter(
        (line: string) =>
          /^\s*import\b/.test(line) &&
          !/^\s*import\s+type\b/.test(line) &&
          /\bfrom\s+['"]/.test(line),
      )
      .join('\n');

    for (const featurePath of [
      './features/futures/FuturesWorkspaceView',
      './features/copy-trading/CopyTradingView',
      './features/anomaly-radar/AnomalyRadarView',
      './features/square/SquareView',
      './features/academy/AcademyView',
      './features/strategy/AutoStrategyView',
      './features/settings/NotificationAndNetDrawer',
    ]) {
      expect(runtimeStaticImports).not.toContain(featurePath);
    }
    expect(appSrc).toMatch(/\blazy(?:WithRetry)?\(/);
    expect(appSrc).toContain('Suspense');
  });

  it('dynamically imports demoFixtures and squareCoinFilter only for non-Tauri preview fallback in bridge/client.ts', () => {
    expect(clientSrc).not.toMatch(/^import\s+[\s\S]*?from\s+['"]\.\/demoFixtures['"]/m);
    expect(clientSrc).toMatch(/import\(['"]\.\/demoFixtures['"]\)/);
    expect(clientSrc).not.toMatch(/^import\s+[\s\S]*?from\s+['"]\.\.\/features\/square\/squareCoinFilter['"]/m);
    expect(clientSrc).toMatch(/import\(['"]\.\.\/features\/square\/squareCoinFilter['"]\)/);
  });

  it('configures manualChunks in vite.config.ts to separate react-vendor', () => {
    expect(viteCfg).toContain('manualChunks');
    expect(viteCfg).toContain('react-vendor');
  });
});
