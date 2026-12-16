import { describe, expect, it } from 'vitest';
import baseTokensCss from './base-tokens.css?raw';
import tokensCss from './tokens.css?raw';
const featureCssMap = import.meta.glob('../features/**/*.css', {
  query: '?raw',
  eager: true,
  import: 'default',
}) as Record<string, string>;
const combinedTokensCss = [baseTokensCss, tokensCss, ...Object.values(featureCssMap)].join('\n');
const allTsxRaw = import.meta.glob('../**/*.tsx', {
  query: '?raw',
  eager: true,
  import: 'default',
}) as Record<string, string>;

function hexToRgb(hex: string): [number, number, number] {
  const clean = hex.trim().replace(/^#/, '');
  const num = parseInt(clean, 16);
  return [(num >> 16) & 255, (num >> 8) & 255, num & 255];
}

function relativeLuminance(hex: string): number {
  const [r, g, b] = hexToRgb(hex).map((v) => {
    const c = v / 255;
    return c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrastRatio(fgHex: string, bgHex: string): number {
  const l1 = relativeLuminance(fgHex);
  const l2 = relativeLuminance(bgHex);
  const [bright, dark] = l1 >= l2 ? [l1, l2] : [l2, l1];
  return (bright + 0.05) / (dark + 0.05);
}

function extractCssVar(block: string, varName: string): string {
  const match = block.match(new RegExp(`${varName}\\s*:\\s*(#[0-9a-fA-F]{6})`));
  if (!match) {
    throw new Error(`Missing CSS token ${varName}`);
  }
  return match[1];
}

describe('Correct-by-Construction UI Invariants', () => {
  it('enforces WCAG AA (>= 4.5:1) contrast for light-theme neutral body text tokens on #ffffff', () => {
    const lightBlockMatch = combinedTokensCss.match(/\[data-theme='light'\]\s*\{([\s\S]*?)\}/);
    expect(lightBlockMatch).not.toBeNull();
    const lightBlock = lightBlockMatch![1];
    const bg = extractCssVar(lightBlock, '--color-BasicBg');

    const neutralTextVars = ['--color-PrimaryText', '--color-SecondaryText'];

    for (const v of neutralTextVars) {
      const color = extractCssVar(lightBlock, v);
      const ratio = contrastRatio(color, bg);
      expect(
        ratio,
        `Light-theme token ${v} (${color}) on ${bg} has contrast ${ratio.toFixed(2)}:1 (< 4.5:1)`,
      ).toBeGreaterThanOrEqual(4.5);
    }
  });

  it('locks official Binance dark & light brand colors against WCAG over-darkening (Anti-Overcorrection Gate)', () => {
    // Never darken Binance official Buy (#0ECB81), Sell (#F6465D), or Gold (#F0B90B / #F0B90B)
    // to chase generic 4.5:1 contrast on #ffffff; L1 Binance brand fidelity outranks generic WCAG heuristics.
    const darkBlockMatch = combinedTokensCss.match(/\[data-theme='dark'\]\s*\{([\s\S]*?)\}/);
    const lightBlockMatch = combinedTokensCss.match(/\[data-theme='light'\]\s*\{([\s\S]*?)\}/);
    expect(darkBlockMatch).not.toBeNull();
    expect(lightBlockMatch).not.toBeNull();

    const darkBlock = darkBlockMatch![1];
    const lightBlock = lightBlockMatch![1];

    expect(extractCssVar(darkBlock, '--color-BasicBg').toLowerCase()).toBe('#181a20');
    expect(extractCssVar(darkBlock, '--color-Buy').toLowerCase()).toBe('#0ecb81');
    expect(extractCssVar(darkBlock, '--color-Sell').toLowerCase()).toBe('#f6465d');
    expect(extractCssVar(darkBlock, '--color-PrimaryYellow').toLowerCase()).toBe('#f0b90b');
    expect(extractCssVar(darkBlock, '--color-BtnBg').toLowerCase()).toBe('#fcd535');

    expect(extractCssVar(lightBlock, '--color-BasicBg').toLowerCase()).toBe('#ffffff');
    expect(extractCssVar(lightBlock, '--color-Buy').toLowerCase()).toBe('#0ecb81');
    expect(extractCssVar(lightBlock, '--color-Sell').toLowerCase()).toBe('#f6465d');
    expect(extractCssVar(lightBlock, '--color-PrimaryYellow').toLowerCase()).toBe('#f0b90b');
    expect(extractCssVar(lightBlock, '--color-BtnBg').toLowerCase()).toBe('#fcd535');
  });

  it('enforces global slim themed scrollbars without WebView2 scrollbar-width conflict (#188, #295)', () => {
    // Strip @supports not selector(::-webkit-scrollbar) fallback blocks before checking
    // that no unguarded scrollbar-width: thin / scrollbar-color coexists with ::-webkit-scrollbar
    // (Chromium 121+ / Windows WebView2 suppresses ::-webkit-scrollbar whenever scrollbar-width != auto).
    const withoutFirefoxFallback = combinedTokensCss.replace(
      /@supports\s+not\s+selector\(::-webkit-scrollbar\)\s*\{[\s\S]*?\n\}/g,
      '',
    );
    expect(withoutFirefoxFallback).not.toMatch(/scrollbar-width:\s*thin\s*;/);
    expect(withoutFirefoxFallback).not.toMatch(/scrollbar-color\s*:/);

    expect(combinedTokensCss).toMatch(
      /@supports\s+not\s+selector\(::-webkit-scrollbar\)\s*\{[\s\S]*html,\s*body\s*\{[^}]*scrollbar-width:\s*thin;[^}]*scrollbar-color:\s*var\(--color-ScrollThumb\)\s+transparent;/s,
    );
    expect(combinedTokensCss).toMatch(/html::-webkit-scrollbar,\s*body::-webkit-scrollbar\s*\{[^}]*width:\s*6px;/s);
    expect(combinedTokensCss).toMatch(/html::-webkit-scrollbar-thumb,\s*body::-webkit-scrollbar-thumb\s*\{[^}]*background:\s*var\(--color-ScrollThumb\);/s);
    expect(combinedTokensCss).toMatch(/html::-webkit-scrollbar-thumb:hover,\s*body::-webkit-scrollbar-thumb:hover\s*\{[^}]*background:\s*var\(--color-ScrollThumbHover\);/s);
    expect(combinedTokensCss).toMatch(/\.bn-drawer-tabs\s*\{[^}]*scrollbar-width:\s*none;/s);
    expect(combinedTokensCss).toMatch(/\.bn-drawer-tabs::-webkit-scrollbar\s*\{[^}]*display:\s*none;/s);
  });

  it('enforces offline Inter/BinanceNova fonts & Segoe UI fallback, right-aligned .num-col, and taste/binance radius & motion parity (#295, #628)', () => {
    expect(baseTokensCss).toMatch(
      /@font-face\s*\{[^}]*font-family:\s*['"]Inter['"][^}]*url\(['"]\.\/fonts\/Inter-Variable\.woff2['"]\)/s,
    );
    for (const [weight, file] of [
      ['400', 'BinanceNova-Regular.woff2'],
      ['500', 'BinanceNova-Medium.woff2'],
      ['600', 'BinanceNova-SemiBold.woff2'],
      ['700', 'BinanceNova-Bold.woff2'],
    ] as const) {
      expect(baseTokensCss).toMatch(
        new RegExp(
          `@font-face\\s*\\{[^}]*font-family:\\s*['"]BinanceNova['"][^}]*url\\(['"]\\./fonts/${file}['"]\\)[^}]*font-weight:\\s*${weight}`,
          's',
        ),
      );
    }
    expect(baseTokensCss).not.toMatch(/https?:\/\//i);
    expect(combinedTokensCss).toMatch(
      /font-family:\s*BinanceNova,\s*['"]?Inter['"]?,[\s\S]*?['"]Segoe UI['"],\s*['"]Microsoft YaHei UI['"]/,
    );
    expect(combinedTokensCss).toMatch(/table\.bn-tbl\s+th\.num-col[\s\S]*?text-align:\s*right;/s);
    expect(combinedTokensCss).toMatch(/\.micro-badge\s*\{[^}]*border-radius:\s*4px;/s);
    for (const cls of ['.ct-hero-card', '.ar-kpi-card', '.ar-card', '.ac-syllabus', '.ac-reader']) {
      expect(combinedTokensCss).toMatch(new RegExp(`\\${cls}\\s*\\{[^}]*border-radius:\\s*16px;`, 's'));
    }
    expect(combinedTokensCss).toMatch(/\.ct-card\s*\{[^}]*transition:\s*border-color\s+150ms\s+linear;/s);
    expect(combinedTokensCss).toMatch(/\.sq-post-card\s*\{[^}]*transition:\s*background-color\s+150ms\s+linear;/s);
    expect(combinedTokensCss).toMatch(
      /@media\s*\(prefers-reduced-motion:\s*reduce\)\s*\{[\s\S]*?\.bn-progress-indeterminate[\s\S]*?\.ct-card[\s\S]*?\.sq-post-card[\s\S]*?transition:\s*none;/s,
    );
  });

  it('forbids leaking raw untranslated placeholder/system tokens across all UI components (#373)', () => {
    const uiFiles = Object.entries(allTsxRaw).filter(
      ([filePath]) => !/\.(test|spec)\.tsx$/.test(filePath),
    );
    expect(uiFiles.length).toBeGreaterThan(10);
    for (const [name, content] of uiFiles) {
      expect(content, `${name} must not expose raw "<empty>" placeholder`).not.toContain('<empty>');
      expect(content, `${name} must not expose English "Claimed by"`).not.toContain('Claimed by');
    }
  });

  it('forbids undefined CSS --color-* tokens, keeps dark SecondaryText brighter than TertiaryText, and uses solid high-contrast disabled button tokens (#561)', () => {
    // 1. Every var(--color-*) referenced in UI source files must exist in base-tokens.css / tokens.css
    const definedColorTokens = new Set(
      [...combinedTokensCss.matchAll(/(--color-[A-Za-z0-9_-]+)\s*:/g)].map((m) => m[1]),
    );
    const uiFiles = Object.entries(allTsxRaw).filter(
      ([filePath]) => !/\.(test|spec)\.tsx$/.test(filePath),
    );
    for (const [name, content] of uiFiles) {
      for (const match of content.matchAll(/var\((--color-[A-Za-z0-9_-]+)/g)) {
        expect(
          definedColorTokens.has(match[1]),
          `${name} references undefined CSS color token ${match[1]}`,
        ).toBe(true);
      }
    }

    // 2. Dark mode text hierarchy: PrimaryText > SecondaryText > TertiaryText, and all >= 4.5:1 on #181a20 / #202630 / #29313d
    const darkBlockMatch = combinedTokensCss.match(/\[data-theme='dark'\]\s*\{([\s\S]*?)\}/);
    expect(darkBlockMatch).not.toBeNull();
    const darkBlock = darkBlockMatch![1];
    const primary = extractCssVar(darkBlock, '--color-PrimaryText');
    const secondary = extractCssVar(darkBlock, '--color-SecondaryText');
    const tertiary = extractCssVar(darkBlock, '--color-TertiaryText');

    expect(relativeLuminance(primary)).toBeGreaterThan(relativeLuminance(secondary));
    expect(relativeLuminance(secondary)).toBeGreaterThan(relativeLuminance(tertiary));

    for (const bg of [
      extractCssVar(darkBlock, '--color-BasicBg'),
      extractCssVar(darkBlock, '--color-CardBg'),
      extractCssVar(darkBlock, '--color-Input'),
    ]) {
      expect(contrastRatio(secondary, bg)).toBeGreaterThanOrEqual(4.5);
      expect(contrastRatio(tertiary, bg)).toBeGreaterThanOrEqual(4.5);
    }

    // 3. Disabled buttons must use solid neutral tokens instead of low-contrast opacity reduction,
    // and .bn-btn-yellow reserves 1px transparent border to avoid 2px layout shift on :disabled
    expect(tokensCss).toMatch(
      /\.bn-btn-yellow\s*\{[^}]*border:\s*1px\s+solid\s+transparent;/s,
    );
    expect(tokensCss).toMatch(
      /\.bn-btn-yellow:disabled,\s*\.bn-btn-gray:disabled,\s*\.bn-tiny-btn:disabled\s*\{[^}]*background:\s*var\(--color-Input\);[^}]*color:\s*var\(--color-TertiaryText\);[^}]*border:\s*1px\s+solid\s+var\(--color-Line\);/s,
    );
    expect(tokensCss).not.toMatch(
      /\.bn-btn-yellow:disabled,\s*\.bn-btn-gray:disabled,\s*\.bn-tiny-btn:disabled\s*\{[^}]*opacity:\s*0\./s,
    );
  });
});
