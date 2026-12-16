import { describe, expect, it } from 'vitest';
import baseTokensCss from './base-tokens.css?raw';
import './tokens.css';
import '../features/copy-trading/copyTrading.css';
import '../features/anomaly-radar/anomalyRadar.css';
import '../features/square/square.css';
import '../features/academy/academy.css';
import '../features/strategy/strategy.css';

describe('Binance design-system layout tokens', () => {
  it('aligns desktop futures right sizing panel to 300px, bottom padding to 32px, and footer height to 28px (#45)', () => {
    const workspace = document.createElement('main');
    workspace.className = 'futures-workspace';
    const footer = document.createElement('footer');
    footer.className = 'bn-footer';
    document.body.append(workspace, footer);

    try {
      const wsStyle = getComputedStyle(workspace);
      const footerStyle = getComputedStyle(footer);
      expect(wsStyle.gridTemplateColumns).toBe('minmax(0, 1fr) 260px 300px');
      expect(wsStyle.paddingBottom).toBe('32px');
      expect(footerStyle.minHeight).toBe('28px');
    } finally {
      workspace.remove();
      footer.remove();
    }
  });

  it('aligns copy-trading desktop container maxWidth to 1248px (#43)', () => {
    const container = document.createElement('div');
    container.className = 'ct-container';
    document.body.append(container);

    try {
      expect(getComputedStyle(container).maxWidth).toBe('1248px');
    } finally {
      container.remove();
    }
  });

  it('compacts mobile Square & Copy-Trading chrome without desktop cascade overrides (#44)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    // Mobile Square collapses redundant mid-header and keeps filters collapsed until .open
    expect(css).toMatch(/\.sq-mid-header\s*\{\s*display:\s*none;/);
    expect(css).toMatch(/\.sq-mobile-filters\s*\{\s*display:\s*none;\s*\}/);
    expect(css).toMatch(/\.sq-mobile-filters\.open\s*\{\s*display:\s*flex;/);

    // Desktop .ct-container base rule must precede mobile override so mobile padding is not clobbered
    const desktopCtIdx = css.indexOf('.ct-container {\n  max-width: 1248px;');
    const desktopCtIdxCrlf = css.indexOf('.ct-container {\r\n  max-width: 1248px;');
    const baseCtPos = Math.max(desktopCtIdx, desktopCtIdxCrlf);
    expect(baseCtPos).toBeGreaterThan(-1);

    const mobileOverrideIdx = css.indexOf('.ct-hero-sub {\n    display: none;');
    const mobileOverrideIdxCrlf = css.indexOf('.ct-hero-sub {\r\n    display: none;');
    expect(Math.max(mobileOverrideIdx, mobileOverrideIdxCrlf)).toBeGreaterThan(baseCtPos);
    expect(css.slice(baseCtPos + 1)).toMatch(/\.ct-container\s*\{[^}]*padding:\s*10px\s+12px/s);
  });

  it('prevents micro-badge wrapping and configures mobile 390px sym-header wrap + hidden scrollbars (#63)', () => {
    const badge = document.createElement('span');
    badge.className = 'micro-badge';
    badge.textContent = '永续';
    document.body.append(badge);

    try {
      const badgeStyle = getComputedStyle(badge);
      expect(badgeStyle.whiteSpace).toBe('nowrap');
      expect(badgeStyle.flexShrink).toBe('0');
    } finally {
      badge.remove();
    }

    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    const mobileIdx = css.indexOf('@media (max-width: 767px)');
    expect(mobileIdx).toBeGreaterThan(-1);
    const mobileCss = css.slice(mobileIdx);

    // Mobile sym-header stacks pair row above price+wrapping stats without clipping 持仓量(USDT) (#63, #165)
    expect(mobileCss).toMatch(/\.sym-header\s*\{[^}]*height:\s*auto;[^}]*flex-wrap:\s*wrap;/s);
    expect(mobileCss).toMatch(/\.sym-header-pair\s*\{[^}]*flex:\s*1\s+1\s+100%/s);
    expect(mobileCss).toMatch(/\.sym-header-price\s*\{[^}]*flex-shrink:\s*0/s);
    expect(mobileCss).toMatch(/\.sym-header-stats\s*\{[^}]*flex-wrap:\s*wrap;[^}]*overflow-x:\s*visible/s);

    // Mobile horizontal strips hide native scrollbars while preserving touch scroll
    expect(mobileCss).toMatch(/\.ticker-tape[\s\S]*scrollbar-width:\s*none;/);
    expect(mobileCss).toMatch(/\.ticker-tape::-webkit-scrollbar[\s\S]*display:\s*none;/);
    expect(mobileCss).toMatch(/\.sym-header-stats::-webkit-scrollbar[\s\S]*display:\s*none;/);
  });

  it('prevents desktop 1440px sym-header scrollbar overflow, sets dark color-scheme, keeps .bn-header sticky on futures, and reserves desktop bottom-panel scroll-margin-top (#82, #250)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    expect(css).toMatch(/\[data-theme='dark'\][\s\S]*?color-scheme:\s*dark;/);
    expect(css).toMatch(/\.sym-header\s*\{[^}]*overflow:\s*hidden;/s);
    expect(css).toMatch(/\.sym-header-stats\s*\{[^}]*min-width:\s*0;[^}]*scrollbar-width:\s*none;/s);
    expect(css).toMatch(/\.sym-header-stats::-webkit-scrollbar[\s\S]*display:\s*none;/);
    expect(css).toMatch(/\.bn-header\s*\{[^}]*position:\s*sticky;[^}]*top:\s*0;/s);
    expect(css).not.toMatch(/body\[data-section='futures'\]\s+\.bn-header\s*\{[^}]*position:\s*static;/s);
    expect(css).toMatch(/\.f-bottom-panel\s*\{[^}]*scroll-margin-top:\s*68px;/s);

    document.body.setAttribute('data-section', 'futures');
    const headerEl = document.createElement('header');
    headerEl.className = 'bn-header';
    const bottomPanelEl = document.createElement('div');
    bottomPanelEl.className = 'f-bottom-panel';
    document.body.append(headerEl, bottomPanelEl);
    try {
      expect(getComputedStyle(headerEl).position).toBe('sticky');
      expect(getComputedStyle(headerEl).top).toBe('0px');
      expect(getComputedStyle(bottomPanelEl).scrollMarginTop).toBe('68px');
    } finally {
      headerEl.remove();
      bottomPanelEl.remove();
      document.body.removeAttribute('data-section');
    }
  });

  it('prevents sym-stat help-tip overlap and widens desktop search inputs so placeholders are never clipped (#100)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    const mobileIdx = css.indexOf('@media (max-width: 767px)');
    const desktopCss = mobileIdx > -1 ? css.slice(0, mobileIdx) : css;

    // Prevent flex shrinkage inside .sym-header-stats and around inline HelpTip icons
    const statEl = document.createElement('div');
    statEl.className = 'sym-stat';
    const tipWrap = document.createElement('span');
    tipWrap.className = 'bn-help-tip-wrap';
    const fieldEl = document.createElement('div');
    fieldEl.className = 'bn-field';
    const fieldInput = document.createElement('input');
    fieldEl.append(fieldInput);
    document.body.append(statEl, tipWrap, fieldEl);
    try {
      expect(getComputedStyle(statEl).flexShrink).toBe('0');
      expect(getComputedStyle(tipWrap).flexShrink).toBe('0');
      expect(getComputedStyle(fieldEl).minWidth).toBe('0');
      expect(getComputedStyle(fieldInput).minWidth).toBe('0');
    } finally {
      statEl.remove();
      tipWrap.remove();
      fieldEl.remove();
    }

    // Futures header search input must be wide enough for "搜合约 SUIUSDT" + datalist picker (>= 120px)
    const searchMatch = desktopCss.match(/\.sym-header-search-input\s*\{[^}]*width:\s*(\d+)px;/s);
    expect(searchMatch).not.toBeNull();
    expect(Number(searchMatch?.[1] ?? 0)).toBeGreaterThanOrEqual(120);

    // Academy toolbar search field uses dedicated responsive width class (.ac-search-field >= 260px on desktop)
    const acField = document.createElement('div');
    acField.className = 'bn-field ac-search-field';
    document.body.append(acField);
    try {
      expect(parseFloat(getComputedStyle(acField).width)).toBeGreaterThanOrEqual(260);
    } finally {
      acField.remove();
    }
    expect(css).toMatch(/@media\s*\(max-width:\s*767px\)[\s\S]*\.ac-search-field\s*\{[^}]*width:\s*100%/);
  });

  it('prevents .bn-line-tabs and .bn-line-tab from shrinking to 0px inside tall flex drawers (#160)', () => {
    const drawer = document.createElement('aside');
    drawer.className = 'bn-drawer';
    const tabs = document.createElement('div');
    tabs.className = 'bn-line-tabs';
    const tab = document.createElement('button');
    tab.className = 'bn-line-tab';
    tab.textContent = '免梯网络';
    const body = document.createElement('div');
    body.className = 'bn-drawer-body';
    tabs.append(tab);
    drawer.append(tabs, body);
    document.body.append(drawer);

    try {
      expect(getComputedStyle(drawer).overflow).toBe('hidden');
      expect(getComputedStyle(tabs).flexShrink).toBe('0');
      expect(getComputedStyle(tab).flexShrink).toBe('0');
      expect(getComputedStyle(tab).whiteSpace).toBe('nowrap');
      expect(getComputedStyle(body).minHeight).toMatch(/^0(px)?$/);
      expect(getComputedStyle(body).overflowY).toBe('auto');
    } finally {
      drawer.remove();
    }
  });

  it('wraps .bn-drawer-tabs on 390px mobile without horizontal clipping, locks background scroll when open, and uses slim themed drawer scrollbar (#164)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    const mobileIdx = css.indexOf('@media (max-width: 767px)');
    expect(mobileIdx).toBeGreaterThan(-1);
    const mobileCss = css.slice(mobileIdx);

    expect(mobileCss).toMatch(/\.bn-drawer-tabs\s*\{[^}]*flex-wrap:\s*wrap;[^}]*height:\s*auto;[^}]*overflow-x:\s*visible;/s);
    expect(mobileCss).toMatch(/\.bn-drawer-tabs\s+\.bn-line-tab\s*\{[^}]*height:\s*36px;/s);

    const body = document.createElement('div');
    body.className = 'bn-drawer-body';
    document.body.append(body);
    document.documentElement.classList.add('bn-drawer-open');
    try {
      expect(getComputedStyle(document.documentElement).overflow).toBe('hidden');
      expect(getComputedStyle(document.body).overflow).toBe('hidden');
    } finally {
      document.documentElement.classList.remove('bn-drawer-open');
      body.remove();
    }
    expect(css).toMatch(/\.bn-drawer-tabs\s*\{[^}]*scrollbar-width:\s*none;/s);
    expect(css).toMatch(/\.bn-drawer-tabs::-webkit-scrollbar\s*\{[^}]*display:\s*none;/s);
    expect(css).toMatch(/\.bn-drawer-body::-webkit-scrollbar\s*\{[^}]*width:\s*6px;/s);
    expect(css).toMatch(/\.bn-drawer-body::-webkit-scrollbar-thumb\s*\{[^}]*border-radius:\s*3px;/s);
    expect(css).toMatch(/@supports\s+not\s+selector\(::-webkit-scrollbar\)\s*\{[^}]*\.bn-drawer-body[\s\S]*?scrollbar-width:\s*thin;/s);
  });

  it('keeps AnomalyRadar right-hand Elf panel sticky with viewport-bounded internal scroll on desktop and resets on narrow screens (#179)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    // body must use overflow-x: clip (not hidden) so position: sticky works relative to viewport
    expect(css).toMatch(/body\s*\{[^}]*overflow-x:\s*clip;/s);

    const aside = document.createElement('aside');
    aside.className = 'ar-card ar-elf-aside';
    const list = document.createElement('div');
    list.className = 'ar-elf-list num';
    aside.append(list);
    document.body.append(aside);
    try {
      const asideStyle = getComputedStyle(aside);
      const listStyle = getComputedStyle(list);
      expect(asideStyle.position).toBe('sticky');
      expect(parseFloat(asideStyle.top)).toBeGreaterThanOrEqual(78);
      expect(asideStyle.maxHeight).toBe('calc(100dvh - 144px)');
      expect(listStyle.overflowY).toBe('auto');
      expect(listStyle.minHeight).toMatch(/^0(px)?$/);
    } finally {
      aside.remove();
    }

    const narrowIdx = css.indexOf('@media (max-width: 1080px)');
    expect(narrowIdx).toBeGreaterThan(-1);
    const narrowCss = css.slice(narrowIdx);
    expect(narrowCss).toMatch(/\.ar-elf-aside\s*\{[^}]*position:\s*static;/s);
  });

  it('keeps copy-trading lobby cards equal-height with reserved tag slot and bottom-pinned metrics/actions (#189)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    const card = document.createElement('div');
    card.className = 'ct-card';
    const tags = document.createElement('div');
    tags.className = 'ct-card-tags';
    const bottom = document.createElement('div');
    bottom.className = 'ct-card-bottom';
    card.append(tags, bottom);
    document.body.append(card);

    try {
      const cardStyle = getComputedStyle(card);
      const tagsStyle = getComputedStyle(tags);
      const bottomStyle = getComputedStyle(bottom);
      expect(cardStyle.display).toBe('flex');
      expect(cardStyle.flexDirection).toBe('column');
      expect(cardStyle.height).toBe('100%');
      expect(tagsStyle.display).toBe('flex');
      expect(tagsStyle.flexWrap).toBe('wrap');
      expect(parseFloat(tagsStyle.minHeight)).toBeGreaterThanOrEqual(18);
      expect(bottomStyle.marginTop).toBe('auto');
      expect(bottomStyle.display).toBe('flex');
      expect(bottomStyle.flexDirection).toBe('column');
    } finally {
      card.remove();
    }

    const mobile600Idx = css.indexOf('@media (max-width: 600px)');
    expect(mobile600Idx).toBeGreaterThan(-1);
    const mobile600Css = css.slice(mobile600Idx);
    expect(mobile600Css).toMatch(/\.ct-card-tags:empty\s*\{[^}]*display:\s*none;/s);
  });

  it('prevents desktop sym-header-stats horizontal micro-scroll clipping of 标记价格 and separates price from stats (#194)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    const mobileIdx = css.indexOf('@media (max-width: 767px)');
    expect(mobileIdx).toBeGreaterThan(-1);
    const desktopCss = css.slice(0, mobileIdx);
    const mobileCss = css.slice(mobileIdx);

    // Desktop sym-header keeps >= 58px height and expands cleanly if stats ever wrap
    expect(desktopCss).toMatch(/\.sym-header\s*\{[^}]*min-height:\s*58px;[^}]*height:\s*auto;/s);

    // Desktop sym-header-pair reserves enough width for long perpetual symbols like 1000PEPEUSDT while staying bounded (#194, #335)
    const selectMatch = desktopCss.match(/\.sym-header-pair\s+select\s*\{[^}]*max-width:\s*(\d+)px;/s);
    expect(selectMatch).not.toBeNull();
    expect(Number(selectMatch?.[1] ?? 0)).toBeGreaterThanOrEqual(156);
    expect(Number(selectMatch?.[1] ?? 0)).toBeLessThanOrEqual(188);

    // Desktop sym-header-price has clear right separation before 标记价格
    expect(desktopCss).toMatch(/\.sym-header-price\s*\{[^}]*padding-right:\s*(?:1\d|[89])px;[^}]*border-right:\s*1px\s+solid/s);

    // Desktop sym-header-stats wraps instead of creating a horizontal scroll strip that clips 标记价格 on click
    const statsEl = document.createElement('div');
    statsEl.className = 'sym-header-stats';
    document.body.append(statsEl);
    try {
      const st = getComputedStyle(statsEl);
      expect(st.flexWrap).toBe('wrap');
      expect(st.overflowX).toBe('visible');
    } finally {
      statsEl.remove();
    }

    // Narrow desktop/tablet (768px-960px) stacks pair row cleanly instead of squeezing stats to <112px
    const tabletIdx = desktopCss.indexOf('@media (max-width: 960px)');
    expect(tabletIdx).toBeGreaterThan(-1);
    const tabletCss = desktopCss.slice(tabletIdx);
    expect(tabletCss).toMatch(/\.sym-header\s*\{[^}]*flex-wrap:\s*wrap;/s);
    expect(tabletCss).toMatch(/\.sym-header-pair\s*\{[^}]*flex:\s*1\s+1\s+100%/s);

    // Mobile wraps stats cleanly so 持仓量(USDT) is never clipped at 390px and resets desktop divider (#165)
    expect(mobileCss).toMatch(/\.sym-header-price\s*\{[^}]*padding-right:\s*0;[^}]*border-right:\s*none;/s);
    expect(mobileCss).toMatch(/\.sym-header-stats\s*\{[^}]*flex-wrap:\s*wrap;[^}]*overflow-x:\s*visible;/s);
  });

  it('constrains .ar-two-col narrow grid track and .ar-card min-width so .bn-table-scroll scrolls horizontally on mobile (#141)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    const ar820Idx = css.indexOf('@media (max-width: 820px)');
    expect(ar820Idx).toBeGreaterThan(-1);
    const ar820Css = css.slice(ar820Idx);
    expect(ar820Css).toMatch(/\.ar-two-col\s*\{[^}]*grid-template-columns:\s*minmax\(0,\s*1fr\);/s);

    const card = document.createElement('div');
    card.className = 'ar-card';
    document.body.append(card);
    try {
      expect(getComputedStyle(card).minWidth).toMatch(/^0(px)?$/);
    } finally {
      card.remove();
    }
  });

  it('keeps .ac-syllabus sticky with viewport-bounded max-height, themed slim scrollbar, and non-shrinking items (#154)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    const syllabus = document.createElement('aside');
    syllabus.className = 'ac-syllabus';
    const item = document.createElement('button');
    item.className = 'ac-lesson-item';
    syllabus.append(item);
    document.body.append(syllabus);

    try {
      const syllabusStyle = getComputedStyle(syllabus);
      const itemStyle = getComputedStyle(item);
      expect(syllabusStyle.position).toBe('sticky');
      expect(syllabusStyle.top).toBe('calc(var(--bn-top-chrome-h, 64px) + 64px)');
      expect(syllabusStyle.overflowY).toBe('auto');
      expect(syllabusStyle.overscrollBehavior).toBe('contain');
      expect(itemStyle.flexShrink).toBe('0');
    } finally {
      syllabus.remove();
    }

    expect(css).toMatch(/\.ac-syllabus\s*\{[^}]*max-height:\s*clamp\(320px,\s*calc\(100dvh - var\(--bn-top-chrome-h,\s*64px\) - 88px\),\s*760px\);/s);
    expect(css).toMatch(/\.ac-syllabus\s*\{[^}]*border-radius:\s*16px;/s);
    expect(css).toMatch(/\.ac-syllabus::-webkit-scrollbar\s*\{[^}]*width:\s*6px;/s);
    expect(css).toMatch(/\.ac-syllabus::-webkit-scrollbar-thumb\s*\{[^}]*background:\s*var\(--color-ScrollThumb\);/s);
    expect(css).toMatch(/@supports\s+not\s+selector\(::-webkit-scrollbar\)\s*\{[^}]*\.ac-syllabus[\s\S]*?scrollbar-width:\s*thin;/s);

    const tabletIdx = css.indexOf('@media (max-width: 960px)');
    expect(tabletIdx).toBeGreaterThan(-1);
    const tabletCss = css.slice(tabletIdx);
    expect(tabletCss).toMatch(/\.ac-syllabus\s*\{[^}]*position:\s*static;[^}]*max-height:\s*280px;/s);
  });

  it('preserves official Binance dual-theme brand palette fidelity while keeping neutral text WCAG AA on #ffffff', () => {
    const parseCssVars = (blockBody: string): Record<string, string> => {
      const vars: Record<string, string> = {};
      for (const m of blockBody.matchAll(/(--color-[A-Za-z0-9_-]+)\s*:\s*([^;]+);/g)) {
        vars[m[1]] = m[2].trim();
      }
      return vars;
    };
    const linearChannel = (v255: number) => {
      const s = v255 / 255;
      return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
    };
    const hexToRgb = (hex: string): [number, number, number] => {
      const clean = hex.trim().replace(/^#/, '');
      expect(clean).toMatch(/^[0-9a-fA-F]{6}$/);
      const n = parseInt(clean, 16);
      return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
    };
    const luminance = (rgb: [number, number, number]) =>
      0.2126 * linearChannel(rgb[0]) +
      0.7152 * linearChannel(rgb[1]) +
      0.0722 * linearChannel(rgb[2]);
    const contrastRatio = (fgHex: string, bgRgb: [number, number, number]) => {
      const l1 = luminance(hexToRgb(fgHex));
      const l2 = luminance(bgRgb);
      return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
    };

    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    const darkMatch = css.match(/:root,\s*\[data-theme='dark'\]\s*\{([^}]*)\}/s);
    const lightMatch = css.match(/\[data-theme='light'\]\s*\{([^}]*)\}/s);
    expect(darkMatch).not.toBeNull();
    expect(lightMatch).not.toBeNull();

    const darkVars = parseCssVars(darkMatch![1]);
    const lightVars = parseCssVars(lightMatch![1]);

    // Dark mode official Binance brand tokens
    expect(darkVars['--color-BasicBg'].toLowerCase()).toBe('#181a20');
    expect(darkVars['--color-PrimaryYellow'].toLowerCase()).toBe('#f0b90b');
    expect(darkVars['--color-Buy'].toLowerCase()).toBe('#0ecb81');
    expect(darkVars['--color-Sell'].toLowerCase()).toBe('#f6465d');
    expect(darkVars['--color-BtnBg'].toLowerCase()).toBe('#fcd535');

    // Light mode official Binance brand tokens (never over-darken to chase generic WCAG 4.5:1)
    expect(lightVars['--color-BasicBg'].toLowerCase()).toBe('#ffffff');
    expect(lightVars['--color-PrimaryYellow'].toLowerCase()).toBe('#f0b90b');
    expect(lightVars['--color-Buy'].toLowerCase()).toBe('#0ecb81');
    expect(lightVars['--color-Sell'].toLowerCase()).toBe('#f6465d');
    expect(lightVars['--color-BtnBg'].toLowerCase()).toBe('#fcd535');

    // Neutral body text tokens still enforce >= 4.5:1 WCAG AA contrast on #ffffff
    const basicBgRgb = hexToRgb(lightVars['--color-BasicBg']);
    expect(contrastRatio(lightVars['--color-PrimaryText'], basicBgRgb)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(lightVars['--color-SecondaryText'], basicBgRgb)).toBeGreaterThanOrEqual(4.5);
  });

  it('configures theme-aware slim page-level and container scrollbars across dark and light themes (#188)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    expect(css).toMatch(/\[data-theme='dark'\][\s\S]*?--color-ScrollThumb:\s*[^;]+;/);
    expect(css).toMatch(/\[data-theme='light'\][\s\S]*?--color-ScrollThumb:\s*[^;]+;/);
    expect(css).toMatch(/\[data-theme='light'\][\s\S]*?--color-ScrollThumbHover:\s*[^;]+;/);

    expect(css).toMatch(/@supports\s+not\s+selector\(::-webkit-scrollbar\)\s*\{[\s\S]*html,\s*body\s*\{[^}]*scrollbar-width:\s*thin;[^}]*scrollbar-color:\s*var\(--color-ScrollThumb\)\s+transparent;/s);
    expect(css).toMatch(/html::-webkit-scrollbar-thumb,\s*body::-webkit-scrollbar-thumb\s*\{[^}]*background:\s*var\(--color-ScrollThumb\);/s);
    expect(css).toMatch(/html::-webkit-scrollbar-thumb:hover,\s*body::-webkit-scrollbar-thumb:hover\s*\{[^}]*background:\s*var\(--color-ScrollThumbHover\);/s);
    expect(css).toMatch(/\*::-webkit-scrollbar[\s\S]*?width:\s*6px;/s);
    expect(css).toMatch(/\*::-webkit-scrollbar-track[\s\S]*?background:\s*transparent;/s);
    expect(css).toMatch(/\*::-webkit-scrollbar-thumb[\s\S]*?background:\s*var\(--color-ScrollThumb\);/s);

    // Right-aligned numeric table columns (#295)
    const numTh = document.createElement('th');
    numTh.className = 'num-col';
    const numTbl = document.createElement('table');
    numTbl.className = 'bn-tbl';
    const thead = document.createElement('thead');
    const tr = document.createElement('tr');
    tr.append(numTh);
    thead.append(tr);
    numTbl.append(thead);
    document.body.append(numTbl);
    try {
      expect(getComputedStyle(numTh).textAlign).toBe('right');
      expect(getComputedStyle(numTh).fontVariantNumeric).toBe('tabular-nums');
    } finally {
      numTbl.remove();
    }

    // Ensure horizontal strip scrollbars remain hidden
    const tape = document.createElement('div');
    tape.className = 'ticker-tape';
    document.body.append(tape);
    try {
      expect(getComputedStyle(tape).scrollbarWidth).toBe('none');
    } finally {
      tape.remove();
    }

    // Ensure mobile sticky header does not cover scrolled bottom panel (#212)
    const mobileIdx = css.indexOf('@media (max-width: 767px)');
    expect(mobileIdx).toBeGreaterThan(-1);
    const mobileCss = css.slice(mobileIdx);
    expect(mobileCss).toMatch(/\.f-bottom-panel\s*\{[^}]*scroll-margin-top:\s*calc\(58px \+ env\(safe-area-inset-top\)\);/s);
  });

  it('prevents 390px mobile header button wrapping and AnomalyRadar horizontal page overflow (#165)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    // .bn-tiny-btn never wraps mid-label ("AI策 / 略")
    const tinyBtn = document.createElement('button');
    tinyBtn.className = 'bn-tiny-btn';
    tinyBtn.textContent = 'AI策略';
    document.body.append(tinyBtn);
    try {
      const st = getComputedStyle(tinyBtn);
      expect(st.whiteSpace).toBe('nowrap');
      expect(st.flexShrink).toBe('0');
    } finally {
      tinyBtn.remove();
    }

    // Mobile header compacts logo, gaps, and utility icons to keep breathing space at 390px
    const mobileIdx = css.indexOf('@media (max-width: 767px)');
    expect(mobileIdx).toBeGreaterThan(-1);
    const mobileCss = css.slice(mobileIdx);
    expect(mobileCss).toMatch(/\.bn-h-right\s+\.bn-tiny-btn[^{]*\{[^}]*padding:\s*0\s+[5-8]px;/s);
    expect(mobileCss).toMatch(/\.bn-h-right\s+\.bn-update-btn[^{]*\{[^}]*padding:\s*0\s+[5-8]px;/s);
    expect(mobileCss).toMatch(/\.bn-h-right\s+\.util-icon\s*\{[^}]*width:\s*(?:2[89]|30)px;/s);
    expect(mobileCss).toMatch(/\.sym-header\s*\{[^}]*overflow:\s*visible;/s);

    // Narrow AnomalyRadar grid constrains tracks with minmax(0, 1fr) and clips container overflow without breaking sticky
    const narrowIdx = css.indexOf('@media (max-width: 1080px)');
    expect(narrowIdx).toBeGreaterThan(-1);
    const narrowCss = css.slice(narrowIdx);
    expect(narrowCss).toMatch(/\.ar-split-grid\s*\{[^}]*grid-template-columns:\s*minmax\(0,\s*1fr\);/s);
    expect(css).toMatch(/\.ar-container\s*\{[^}]*overflow-x:\s*clip;/s);
  });

  it('spans .as-risk-symbols-field across all columns inside .as-risk-grid (#215)', () => {
    const grid = document.createElement('div');
    grid.className = 'as-risk-grid';
    const field = document.createElement('label');
    field.className = 'as-risk-symbols-field';
    grid.append(field);
    document.body.append(grid);
    try {
      expect(getComputedStyle(field).gridColumn).toBe('1 / -1');
    } finally {
      grid.remove();
    }
  });

  it('defines high-contrast gold :focus-visible rings across primary controls and removes outline:none on HelpTip (#242)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    // Global baseline interactive :focus-visible ring uses zero-specificity :where() so overrides win cleanly
    expect(css).toMatch(/:where\([\s\S]*?button[\s\S]*?\):focus-visible\s*\{[^}]*outline:\s*2px\s+solid\s+var\(--color-PrimaryYellow\)/s);
    expect(css).not.toMatch(/:is\([\s\S]*?\[tabindex\]:not\(\[tabindex='-1'\]\)[\s\S]*?\):focus-visible/);

    // Explicit focus-visible coverage for nav items, line tabs, interactive buttons, and table rows
    for (const selector of [
      '.bn-nav-item:focus-visible',
      '.bn-line-tab:focus-visible',
      '.bn-btn-yellow:focus-visible',
      '.bn-tiny-btn:focus-visible',
      '.ar-sym-btn:focus-visible',
      '.ct-trader-link-btn:focus-visible',
      '.sq-expand-btn:focus-visible',
      '.bn-tbl-row-interactive:focus-visible',
      '.sq-lightbox-backdrop button:focus-visible',
    ]) {
      expect(css, `Expected ${selector} focus-visible rule in tokens.css`).toContain(selector);
    }

    // Dead non-focusable card :focus-visible rules stay removed (#611)
    for (const deadSelector of [
      '.ct-card:focus-visible',
      '.ar-elf-card-clickable:focus-visible',
      '.sq-post-card:focus-visible',
    ]) {
      expect(css, `Dead selector ${deadSelector} must not exist`).not.toContain(deadSelector);
    }

    // Nav items/line-tabs keep inset outline-offset: -2px so full-height headers do not clip focus rings
    expect(css).toMatch(/\.bn-nav-item:focus-visible,\s*\.bn-line-tab:focus-visible\s*\{[^}]*outline-offset:\s*-2px;/s);

    // .bn-help-tip-btn:focus-visible must show a visible focus ring instead of outline: none
    const helpTipMatches = Array.from(
      css.matchAll(/\.bn-help-tip-btn:focus-visible\s*\{([^}]*)\}/gs),
    );
    expect(helpTipMatches.length).toBeGreaterThan(0);
    for (const m of helpTipMatches) {
      expect(m[1]).not.toMatch(/outline:\s*none/i);
    }
    expect(helpTipMatches.some((m) => /outline:\s*2px\s+solid\s+var\(--color-PrimaryYellow\)/.test(m[1]))).toBe(true);

    // .bn-field highlights via :focus-within while inner input suppresses duplicate ring
    expect(css).toMatch(/\.bn-field:focus-within\s*\{[^}]*border-color:\s*var\(--color-PrimaryYellow\)/s);
    expect(css).toMatch(/\.bn-field input:focus-visible\s*\{\s*outline:\s*none;\s*\}/s);
  });

  it('pins .ac-toolbar cleanly below .bn-header and offsets .ac-syllabus so scrolling never half-clips the academy filter bar (#249)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    const toolbarMatch = css.match(/\.ac-toolbar\s*\{([^}]*)\}/s);
    expect(toolbarMatch).not.toBeNull();
    const toolbarBody = toolbarMatch?.[1] ?? '';
    expect(toolbarBody).toMatch(/position:\s*sticky;/);
    expect(toolbarBody).toMatch(/top:\s*var\(--bn-top-chrome-h,\s*64px\);/);
    expect(toolbarBody).toMatch(/background:\s*var\(--color-BasicBg\);/);
    const zMatch = toolbarBody.match(/z-index:\s*(\d+);/);
    expect(Number(zMatch?.[1] ?? 0)).toBeGreaterThan(0);
    expect(Number(zMatch?.[1] ?? 999)).toBeLessThan(60);

    const syllabusMatch = css.match(/\.ac-syllabus\s*\{([^}]*)\}/s);
    expect(syllabusMatch).not.toBeNull();
    expect(syllabusMatch?.[1] ?? '').toMatch(/top:\s*calc\(var\(--bn-top-chrome-h,\s*64px\)\s*\+\s*64px\);/);

    const toolbar = document.createElement('section');
    toolbar.className = 'ac-toolbar';
    document.body.append(toolbar);
    try {
      const st = getComputedStyle(toolbar);
      expect(st.position).toBe('sticky');
      expect(st.top).toBe('var(--bn-top-chrome-h, 64px)');
    } finally {
      toolbar.remove();
    }

    const mobileIdx = css.indexOf('@media (max-width: 767px)');
    expect(mobileIdx).toBeGreaterThan(-1);
    const mobileCss = css.slice(mobileIdx);
    expect(mobileCss).toMatch(/\.ac-toolbar\s*\{[^}]*position:\s*static;/s);

    const shortVhIdx = css.indexOf('@media (max-height: 780px)');
    expect(shortVhIdx).toBeGreaterThan(-1);
    const shortVhCss = css.slice(shortVhIdx);
    expect(shortVhCss).toMatch(/\.ac-toolbar\s*\{[^}]*position:\s*static;/s);
    expect(shortVhCss).toMatch(/\.ac-syllabus\s*\{[^}]*top:\s*calc\(var\(--bn-top-chrome-h,\s*64px\)\s*\+\s*12px\);/s);
  });

  it('keeps desktop Square left and right sidebars sticky below 64px header with independent scroll and resets sq-right below 1140px (#244)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    const grid = document.createElement('div');
    grid.className = 'sq-grid';
    const left = document.createElement('aside');
    left.className = 'sq-left';
    const mid = document.createElement('main');
    mid.className = 'sq-mid';
    const right = document.createElement('aside');
    right.className = 'sq-right';
    grid.append(left, mid, right);
    document.body.append(grid);

    try {
      const leftStyle = getComputedStyle(left);
      const rightStyle = getComputedStyle(right);

      expect(leftStyle.position).toBe('sticky');
      expect(leftStyle.top).toBe('var(--bn-top-chrome-h, 64px)');
      expect(leftStyle.alignSelf).toBe('start');
      expect(leftStyle.maxHeight).toBe('calc(100dvh - var(--bn-top-chrome-h, 64px))');
      expect(leftStyle.overflowY).toBe('auto');
      expect(leftStyle.overscrollBehavior).toBe('contain');

      expect(rightStyle.position).toBe('sticky');
      expect(rightStyle.top).toBe('var(--bn-top-chrome-h, 64px)');
      expect(rightStyle.alignSelf).toBe('start');
      expect(rightStyle.maxHeight).toBe('calc(100dvh - var(--bn-top-chrome-h, 64px))');
      expect(rightStyle.overflowY).toBe('auto');
      expect(rightStyle.overscrollBehavior).toBe('contain');
    } finally {
      grid.remove();
    }

    // Full-height left/right column divider belongs to .sq-mid so sticky .sq-left never ends mid-feed
    const desktopIdx = css.indexOf('@media (max-width: 1140px)');
    expect(desktopIdx).toBeGreaterThan(-1);
    const sqDesktopCss = css.slice(0, desktopIdx);
    expect(sqDesktopCss).toMatch(/\.sq-mid\s*\{[^}]*border-left:\s*1px\s+solid\s+var\(--color-LineSubtle\);/s);
    expect(sqDesktopCss).not.toMatch(/\.sq-left\s*\{[^}]*border-right:/s);

    const sq1140Idx = css.indexOf('@media (max-width: 1140px)');
    expect(sq1140Idx).toBeGreaterThan(-1);
    const sq1140Css = css.slice(sq1140Idx);
    expect(sq1140Css).toMatch(/\.sq-right\s*\{[^}]*position:\s*static;[^}]*max-height:\s*none;[^}]*overflow-y:\s*visible;/s);
    expect(sq1140Css).toMatch(/\.sq-mid\s*\{[^}]*border-right:\s*none;/s);

    const mobileIdx = css.indexOf('@media (max-width: 767px)', sq1140Idx);
    expect(mobileIdx).toBeGreaterThan(sq1140Idx);
    const mobileCss = css.slice(mobileIdx);
    expect(mobileCss).toMatch(/\.sq-mid\s*\{[^}]*border-left:\s*none;[^}]*border-right:\s*none;/s);
  });

  it('wraps .liq-strip-row without clipping, prevents sizer label orphan wrapping, and adds .ohlc-overlay backdrop (#253)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    const liqMatch = css.match(/\.liq-strip-row\s*\{([^}]*)\}/s);
    expect(liqMatch).not.toBeNull();
    expect(liqMatch![1]).toMatch(/flex-wrap:\s*wrap;/);
    expect(liqMatch![1]).not.toMatch(/flex-wrap:\s*nowrap;/);
    expect(liqMatch![1]).not.toMatch(/overflow-x:\s*auto;/);

    const sizerRowMatch = css.match(/\.f-sizer-row\s*\{([^}]*)\}/s);
    expect(sizerRowMatch).not.toBeNull();
    expect(sizerRowMatch![1]).toMatch(/flex-wrap:\s*wrap;/);

    const sizerLabelMatch = css.match(/\.f-sizer-label\s*\{([^}]*)\}/s);
    expect(sizerLabelMatch).not.toBeNull();
    expect(sizerLabelMatch![1]).toMatch(/white-space:\s*nowrap;/);
    expect(sizerLabelMatch![1]).toMatch(/flex-shrink:\s*0;/);

    const ohlcMatch = css.match(/\.ohlc-overlay\s*\{([^}]*)\}/s);
    expect(ohlcMatch).not.toBeNull();
    expect(ohlcMatch![1]).toMatch(/background:\s*rgba\(/);
    expect(ohlcMatch![1]).toMatch(/max-width:\s*calc\(100%\s*-\s*88px\);/);
    const zMatch = ohlcMatch![1].match(/z-index:\s*(\d+)\s*;/);
    expect(zMatch).not.toBeNull();
    expect(Number(zMatch![1])).toBeGreaterThanOrEqual(3);

    const ohlcLightMatch = css.match(/\[data-theme='light'\]\s+\.ohlc-overlay\s*\{([^}]*)\}/s);
    expect(ohlcLightMatch).not.toBeNull();
    expect(ohlcLightMatch![1]).toMatch(/background:\s*rgba\(255,\s*255,\s*255,/);

    const klineIdx = css.indexOf('M4: Futures K-Line');
    expect(klineIdx).toBeGreaterThan(-1);
    const klineCss = css.slice(klineIdx);

    const media640Match = klineCss.match(/@media\s*\(max-width:\s*640px\)\s*\{[\s\S]*?\.ohlc-overlay\s*\{([^}]*)\}/);
    expect(media640Match).not.toBeNull();
    expect(media640Match![1]).not.toMatch(/\bright\s*:/);
    expect(media640Match![1]).toMatch(/max-width:\s*calc\(100%\s*-\s*148px\);/);

    const media480Match = klineCss.match(/@media\s*\(max-width:\s*480px\)\s*\{[\s\S]*?\.ohlc-overlay\s*\{([^}]*)\}/);
    expect(media480Match).not.toBeNull();
    expect(media480Match![1]).not.toMatch(/\bright\s*:/);
    expect(media480Match![1]).toMatch(/max-width:\s*calc\(100%\s*-\s*148px\);/);
  });

  it('prevents order book and recent-trades header wrapping for long base assets like 1000PEPE and avoids clipping 1000PEPEUSDT selector (#335)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    const mobileIdx = css.indexOf('@media (max-width: 767px)');
    expect(mobileIdx).toBeGreaterThan(-1);
    const desktopCss = css.slice(0, mobileIdx);

    const obRowMatch = desktopCss.match(/\.ob-row\s*\{([^}]*)\}/s);
    expect(obRowMatch).not.toBeNull();
    expect(obRowMatch![1]).toMatch(/grid-template-columns:\s*minmax\(0,\s*1fr\)\s+minmax\(0,\s*1\.1[5-9]fr\)\s+minmax\(0,\s*0\.8[0-9]fr\);/);
    expect(obRowMatch![1]).toMatch(/gap:\s*4px;/);

    const obSpanMatch = desktopCss.match(/\.ob-row\s+span\s*\{([^}]*)\}/s);
    expect(obSpanMatch).not.toBeNull();
    expect(obSpanMatch![1]).toMatch(/white-space:\s*nowrap;/);
    expect(obSpanMatch![1]).toMatch(/overflow:\s*hidden;/);
    expect(obSpanMatch![1]).toMatch(/text-overflow:\s*ellipsis;/);

    const obTradeRowMatch = desktopCss.match(/\.ob-trade-row\s*\{([^}]*)\}/s);
    expect(obTradeRowMatch).not.toBeNull();
    expect(obTradeRowMatch![1]).toMatch(/grid-template-columns:\s*minmax\(0,\s*0\.9fr\)\s+minmax\(0,\s*1\.1[5-9]fr\)\s+minmax\(0,\s*0\.8[0-9]fr\);/);

    const obTradeSpanMatch = desktopCss.match(/\.ob-trade-row\s+span\s*\{([^}]*)\}/s);
    expect(obTradeSpanMatch).not.toBeNull();
    expect(obTradeSpanMatch![1]).toMatch(/white-space:\s*nowrap;/);
    expect(obTradeSpanMatch![1]).toMatch(/overflow:\s*hidden;/);
    expect(obTradeSpanMatch![1]).toMatch(/text-overflow:\s*ellipsis;/);
  });

  it('uses dual independent scroll containers on desktop Academy so sticky toolbar never clips syllabus or reader header (#352)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    const desktopSplitMatch = css.match(
      /@media\s*\(min-width:\s*961px\)\s*and\s*\(min-height:\s*781px\)\s*\{([\s\S]*?)\n\}/,
    );
    expect(desktopSplitMatch).not.toBeNull();
    const splitCss = desktopSplitMatch?.[1] ?? '';

    expect(splitCss).toMatch(/\.ac-container\s*\{[^}]*height:\s*calc\(100dvh\s*-\s*var\(--bn-top-chrome-h,\s*64px\)\);[^}]*overflow:\s*hidden;/s);
    expect(splitCss).toMatch(
      /\.ac-grid\s*\{[^}]*flex:\s*1;[^}]*min-height:\s*0;[^}]*grid-template-rows:\s*minmax\(0,\s*1fr\);[^}]*align-items:\s*stretch;/s,
    );
    expect(splitCss).toMatch(
      /\.ac-syllabus,\s*\.ac-reader\s*\{[^}]*height:\s*100%;[^}]*max-height:\s*100%;[^}]*min-height:\s*0;[^}]*overflow-y:\s*auto;[^}]*overscroll-behavior:\s*contain;/s,
    );

    // Stacked <=960px view unpins .ac-toolbar so single-column scrolling never clips reader content
    const tabletBlocks = Array.from(
      css.matchAll(/@media\s*\(max-width:\s*960px\)\s*\{([\s\S]*?)\n\}/g),
      (m) => m[1],
    );
    expect(tabletBlocks.some((block) => /\.ac-toolbar\s*\{[^}]*position:\s*static;/s.test(block))).toBe(
      true,
    );

    // Right reader matches .ac-syllabus themed scrollbar without WebView2 scrollbar-width conflict
    expect(css).toMatch(/\.ac-reader::-webkit-scrollbar\s*\{[^}]*width:\s*6px;/s);
    expect(css).toMatch(
      /@supports\s+not\s+selector\(::-webkit-scrollbar\)\s*\{[\s\S]*\.ac-reader\s*\{[^}]*scrollbar-width:\s*thin;/s,
    );
  });

  it('uses min-height for high-DPI/large-font safety, wraps .sym-header at <=1280px, uses 100dvh on .bn-drawer, and offsets .sym-header-search-input (#367, #368)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    const mobileIdx = css.indexOf('@media (max-width: 767px)');
    const desktopCss = mobileIdx > -1 ? css.slice(0, mobileIdx) : css;

    expect(desktopCss).toMatch(/\.bn-header\s*\{[^}]*min-height:\s*64px;/s);
    expect(desktopCss).toMatch(/\.bn-footer\s*\{[^}]*min-height:\s*28px;/s);
    expect(desktopCss).toMatch(/\.ob-row\s*\{[^}]*min-height:\s*20px;/s);
    expect(desktopCss).toMatch(/\.ob-trade-row\s*\{[^}]*min-height:\s*18px;/s);
    expect(desktopCss).toMatch(/\.bn-drawer\s*\{[^}]*height:\s*100dvh;/s);
    expect(desktopCss).toMatch(/\.sym-header-search-input\s*\{[^}]*scroll-margin-top:\s*68px;/s);
    expect(desktopCss).toMatch(
      /@media\s*\(max-width:\s*1280px\)\s*\{[\s\S]*\.sym-header\s*\{[^}]*flex-wrap:\s*wrap;[^}]*overflow:\s*visible;/s,
    );
  });

  it('fixes Square thumb TradeBg, scrollbar-corner, .bn-table-scroll bg var, tiny-btn/micro-badge borders, and taste/binance light-theme parity (#437)', () => {
    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    expect(css).not.toContain('--color-TerminalBg');
    expect(css).toMatch(/\.sq-img-thumb\s*\{[^}]*background:\s*var\(--color-TradeBg,\s*#0B0E11\);/s);
    expect(css).toMatch(/\*::-webkit-scrollbar-corner\s*\{[^}]*background:\s*transparent;/s);
    expect(css).toMatch(/\.bn-table-scroll\s*\{[^}]*--bn-table-scroll-bg:\s*var\(--color-BasicBg\);/s);
    expect(css).toMatch(/\.bn-table-scroll\.on-card\s*\{[^}]*--bn-table-scroll-bg:\s*var\(--color-CardBg\);/s);
    expect(css).toMatch(/\.bn-tiny-btn\s*\{[^}]*border:\s*1px\s+solid\s+transparent;/s);
    expect(css).toMatch(/\.micro-badge\s*\{[^}]*border:\s*1px\s+solid\s+transparent;/s);
    expect(css).toMatch(/\.diamond-slider::before\s*\{[^}]*background:\s*var\(--color-Line\);/s);
    expect(css).toMatch(/\.d-stop\.active\s*\{[^}]*background:\s*var\(--color-BtnBg\);[^}]*border-color:\s*var\(--color-BtnBg\);/s);
    expect(css).toMatch(/\.bn-header\s*\{[^}]*height:\s*64px;/s);
    expect(css).toMatch(/\.bn-btn-gray\s*\{[^}]*border:\s*1px\s+solid\s+var\(--color-Line\);[^}]*border-radius:\s*8px;/s);

    const lightBlock = css.match(/\[data-theme='light'\]\s*\{([\s\S]*?)\}/)?.[1] ?? '';
    const lineHex = lightBlock.match(/--color-Line:\s*(#[0-9a-fA-F]{6})/)?.[1]?.toLowerCase();
    expect(lineHex).toBeTruthy();
    expect(lineHex).not.toBe('#e6e8ea');
  });

  it('keeps inset -2px focus-visible rings on clipped containers, includes base-tokens focus-visible, and bounds mobile signal toast height (#490, #492)', () => {
    expect(baseTokensCss).toMatch(/:where\([\s\S]*?button[\s\S]*?\):focus-visible\s*\{[^}]*outline:\s*2px\s+solid\s+var\(--color-PrimaryYellow\)/s);

    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    expect(css).toMatch(/\.sq-mobile-tab:focus-visible\s*\{[^}]*outline-offset:\s*-2px;/s);
    expect(css).toMatch(/\.m-tab:focus-visible\s*\{[^}]*outline-offset:\s*-2px;/s);
    expect(css).toMatch(/\.bn-footer-btn:focus-visible\s*\{[^}]*outline-offset:\s*-2px;/s);
    expect(css).toMatch(/\.bn-tbl-row-interactive:focus-visible[\s\S]*?outline-offset:\s*-2px;/s);

    const mobileIdx = css.indexOf('@media (max-width: 767px)');
    expect(mobileIdx).toBeGreaterThan(-1);
    const mobileCss = css.slice(mobileIdx);
    expect(mobileCss).toMatch(/\.bn-signal-toast\s*\{[^}]*max-height:\s*calc\(100dvh\s*-\s*84px\s*-\s*env\(safe-area-inset-bottom\)\)/s);
  });

  it('places .copy-sizer-col in row 1 col 2 on 768px-1180px grids, resets it on mobile, and keeps .bn-nav-item nowrap (#534)', () => {
    const navBtn = document.createElement('button');
    navBtn.className = 'bn-nav-item';
    navBtn.textContent = '数据与异动';
    document.body.append(navBtn);

    try {
      const navStyle = getComputedStyle(navBtn);
      expect(navStyle.whiteSpace).toBe('nowrap');
      expect(navStyle.flexShrink).toBe('0');
    } finally {
      navBtn.remove();
    }

    const css = Array.from(document.querySelectorAll('style'))
      .map((s) => s.textContent ?? '')
      .join('\n');

    const mobileIdx = css.indexOf('@media (max-width: 767px)');
    expect(mobileIdx).toBeGreaterThan(-1);
    const desktopCss = css.slice(0, mobileIdx);
    const mobileCss = css.slice(mobileIdx);

    expect(desktopCss).toMatch(
      /@media\s*\(max-width:\s*1180px\)\s*\{[\s\S]*?\.copy-sizer-col\s*\{[^}]*grid-column:\s*2;[^}]*grid-row:\s*1;[^}]*align-self:\s*start;/s,
    );
    expect(desktopCss).toMatch(
      /@media\s*\(max-width:\s*960px\)\s*\{[\s\S]*?\.bn-h-left\s*\{[^}]*gap:\s*12px;/s,
    );
    expect(desktopCss).toMatch(
      /@media\s*\(max-width:\s*960px\)\s*\{[\s\S]*?\.bn-nav\s*\{[^}]*gap:\s*10px;/s,
    );
    expect(mobileCss).toMatch(
      /\.copy-sizer-col\s*\{[^}]*grid-column:\s*auto;[^}]*grid-row:\s*auto;/s,
    );

    // Ticker tape supports right/left overflow fade masks and extra right mobile breathing room (#558)
    expect(desktopCss).toMatch(/\.ticker-tape\[data-overflow-right='true'\]\s*\{[^}]*mask-image:\s*linear-gradient/s);
    expect(desktopCss).toMatch(/\.ticker-tape\[data-overflow-left='true'\]\s*\{[^}]*mask-image:\s*linear-gradient/s);
    expect(mobileCss).toMatch(/\.ticker-tape\s*\{[^}]*padding:\s*0\s+24px\s+0\s+12px;/s);
  });
});
