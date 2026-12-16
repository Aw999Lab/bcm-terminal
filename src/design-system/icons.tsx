export function BinanceLogoSvg({ size = 24 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="#F0B90B" aria-hidden="true">
      <path d="M12 3L7.8 7.2l1.6 1.6L12 6.2l2.6 2.6 1.6-1.6L12 3zm-6.4 6.4L3 12l2.6 2.6 1.6-1.6L6.2 12l1-1-1.6-1.6zm6.4 2.2L9.6 12 12 14.4 14.4 12 12 9.6zm6.4-0.2l-1.6 1.6 1 1-1 1 1.6 1.6L21 12l-2.6-2.6zM12 17.8l-2.6-2.6-1.6 1.6L12 21l4.2-4.2-1.6-1.6L12 17.8z" />
    </svg>
  );
}

export { CloseIcon } from './CloseIcon';

export function SettingsHexIcon() {
  return (
    <svg width="20" height="20" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
      <path d="M11.646 8.854a.5.5 0 01.707 0l2.793 2.793a.5.5 0 010 .707l-2.793 2.793a.5.5 0 01-.707 0l-2.792-2.793a.5.5 0 010-.707l2.793-2.793z" />
      <path d="M19.327 8.404a1.1 1.1 0 00-.55-.952L12.55 3.857a1.1 1.1 0 00-1.1 0L5.223 7.452a1.1 1.1 0 00-.55.952v7.192c0 .393.21.756.55.952l6.227 3.596a1.1 1.1 0 001.1 0l6.227-3.596a1.1 1.1 0 00.55-.952V8.404zm1.8 7.192a2.9 2.9 0 01-1.45 2.51l-6.227 3.596a2.9 2.9 0 01-2.9 0l-6.227-3.596a2.9 2.9 0 01-1.45-2.51V8.404a2.9 2.9 0 011.45-2.51l6.227-3.596a2.9 2.9 0 012.9 0l6.227 3.596a2.9 2.9 0 011.45 2.51v7.192z" />
    </svg>
  );
}

export function KeyboardShortcutsIcon() {
  return (
    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
      <rect x="2.5" y="5.5" width="19" height="13" rx="2.5" />
      <path d="M6.5 10h.01M10 10h.01M13.5 10h.01M17 10h.01M8 14.5h8" strokeLinecap="round" />
    </svg>
  );
}

export function ThemeMoonIcon() {
  return (
    <svg
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="currentColor"
      aria-hidden="true"
      data-testid="theme-icon-moon"
    >
      <path d="M2 12c0-3.781 2.1-7.07 5.195-8.77.711-.39 1.461.32 1.37 1.126l-.028.282A10.11 10.11 0 008.5 5.5l.013.514a10 10 0 009.472 9.472l.515.013c.388 0 .77-.022 1.146-.065.805-.092 1.516.658 1.126 1.37l-.164.286A9.993 9.993 0 0112 22v-1.8a8.178 8.178 0 006.258-2.905C11.933 17.168 6.83 12.066 6.703 5.742a8.176 8.176 0 00-2.898 5.968L3.8 12a8.2 8.2 0 008.2 8.2V22l-.515-.014a10 10 0 01-9.472-9.472L2 12z" />
    </svg>
  );
}

export function ThemeSunIcon() {
  return (
    <svg
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="currentColor"
      aria-hidden="true"
      data-testid="theme-icon-sun"
    >
      <circle cx="12" cy="12" r="4.5" />
      <path d="M11 2h2v3h-2V2zm0 17h2v3h-2v-3zM2 11h3v2H2v-2zm17 0h3v2h-3v-2zM4.22 5.64l1.42-1.42 2.12 2.12-1.42 1.42-2.12-2.12zm12.02 12.02l1.42-1.42 2.12 2.12-1.42 1.42-2.12-2.12zm2.12-13.44l1.42 1.42-2.12 2.12-1.42-1.42 2.12-2.12zM6.34 16.24l1.42 1.42-2.12 2.12-1.42-1.42 2.12-2.12z" />
    </svg>
  );
}

export { PhoneWaveIcon } from './PhoneWaveIcon';

export function DepthBothIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d="M2.667 2.667H7.333V7.334H2.667V2.667Z" fill="var(--color-Sell)" />
      <path d="M2.667 8.667H7.333V13.334H2.667V8.667Z" fill="var(--color-Buy)" />
      <path
        fillRule="evenodd"
        clipRule="evenodd"
        d="M8.667 2.667H13.333V5.334H8.667V2.667ZM8.667 6.667H13.333V9.334H8.667V6.667ZM13.333 10.667H8.667V13.334H13.333V10.667Z"
        fill="var(--color-IconNormal)"
      />
    </svg>
  );
}

export function DepthBidOnlyIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d="M2.667 2.667H7.333V13.334H2.667V2.667Z" fill="var(--color-Buy)" />
      <path
        fillRule="evenodd"
        clipRule="evenodd"
        d="M8.667 2.667H13.333V5.334H8.667V2.667ZM8.667 6.667H13.333V9.334H8.667V6.667ZM13.333 10.667H8.667V13.334H13.333V10.667Z"
        fill="var(--color-IconNormal)"
      />
    </svg>
  );
}

export function DepthAskOnlyIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d="M2.667 2.667H7.333V13.334H2.667V2.667Z" fill="var(--color-Sell)" />
      <path
        fillRule="evenodd"
        clipRule="evenodd"
        d="M8.667 2.667H13.333V5.334H8.667V2.667ZM8.667 6.667H13.333V9.334H8.667V6.667ZM13.333 10.667H8.667V13.334H13.333V10.667Z"
        fill="var(--color-IconNormal)"
      />
    </svg>
  );
}

export interface DrawBarIconsProps {
  crosshairEnabled?: boolean;
  onToggleCrosshair?: () => void;
  showMaLines?: boolean;
  onToggleMaLines?: () => void;
  onZoomIn?: () => void;
  onZoomOut?: () => void;
  onResetView?: () => void;
  canResetView?: boolean;
}

export function DrawBarIcons({
  crosshairEnabled = true,
  onToggleCrosshair,
  showMaLines = true,
  onToggleMaLines,
  onZoomIn,
  onZoomOut,
  onResetView,
  canResetView = false,
}: DrawBarIconsProps = {}) {
  return (
    <>
      <button
        type="button"
        className={`draw-icon ${crosshairEnabled ? 'active' : ''}`}
        title={crosshairEnabled ? '关闭十字准星 (C)' : '开启十字准星 (C)'}
        aria-label="切换十字准星"
        aria-pressed={crosshairEnabled}
        aria-keyshortcuts="c"
        onClick={onToggleCrosshair}
      >
        <svg width="18" height="18" viewBox="0 0 25 25" fill="currentColor" aria-hidden="true">
          <path
            fillRule="evenodd"
            d="M10.622 1.561a.533.533 0 00-.534.534v6.932c0 .295.24.534.534.534h3.733a.533.533 0 00.533-.534V2.095a.533.533 0 00-.533-.534h-3.733zm0 13.844a.533.533 0 00-.534.533v6.933c0 .294.24.533.534.533h3.733a.533.533 0 00.533-.533v-6.933a.533.533 0 00-.533-.533h-3.733zm12.265-5.181c.295 0 .533.238.533.533v3.733a.533.533 0 01-.533.533h-6.933a.533.533 0 01-.533-.533v-3.733c0-.295.239-.534.533-.534h6.933zm-13.332.533a.533.533 0 00-.533-.534H2.089a.533.533 0 00-.534.534v3.733c0 .294.24.533.534.533h6.933a.533.533 0 00.533-.533v-3.733z"
          />
        </svg>
      </button>
      <button
        type="button"
        className={`draw-icon ${showMaLines ? 'active' : ''}`}
        title={showMaLines ? '隐藏 MA(7/25/99) 均线 (M)' : '显示 MA(7/25/99) 均线 (M)'}
        aria-label="切换均线显示"
        aria-pressed={showMaLines}
        aria-keyshortcuts="m"
        onClick={onToggleMaLines}
      >
        <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
          <path d="M3 17l5-6 5 3 8-9" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M3 12l6-4 5 5 7-4" strokeLinecap="round" strokeLinejoin="round" opacity="0.6" />
        </svg>
      </button>
      <button
        type="button"
        className="draw-icon"
        title="放大 K 线 (+)"
        aria-label="放大 K 线"
        aria-keyshortcuts="= Plus"
        onClick={onZoomIn}
      >
        <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
          <circle cx="11" cy="11" r="7" />
          <path d="M21 21l-4.35-4.35M11 8v6M8 11h6" strokeLinecap="round" />
        </svg>
      </button>
      <button
        type="button"
        className="draw-icon"
        title="缩小 K 线 (-)"
        aria-label="缩小 K 线"
        aria-keyshortcuts="-"
        onClick={onZoomOut}
      >
        <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
          <circle cx="11" cy="11" r="7" />
          <path d="M21 21l-4.35-4.35M8 11h6" strokeLinecap="round" />
        </svg>
      </button>
      <button
        type="button"
        className={`draw-icon ${canResetView ? 'active' : ''}`}
        title="回到最新 K 线并重置缩放 (0)"
        aria-label="回到最新"
        aria-keyshortcuts="0"
        onClick={onResetView}
      >
        <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
          <path d="M3 12a9 9 0 1 0 3-6.7L3 8" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M3 3v5h5" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </button>
    </>
  );
}

export function MobileTabIcon({
  kind,
}: {
  kind: 'futures' | 'copy' | 'data' | 'strategy' | 'square' | 'academy';
}) {
  switch (kind) {
    case 'futures':
      return (
        <svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <path d="M5 3h2v18H5V3zm6 5h2v13h-2V8zm6-3h2v16h-2V5z" />
        </svg>
      );
    case 'copy':
      return (
        <svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <path d="M16 11c1.66 0 2.99-1.34 2.99-3S17.66 5 16 5s-3 1.34-3 3 1.34 3 3 3zm-8 0c1.66 0 2.99-1.34 2.99-3S9.66 5 8 5 5 6.34 5 8s1.34 3 3 3zm0 2c-2.33 0-7 1.17-7 3.5V19h14v-2.5c0-2.33-4.67-3.5-7-3.5zm8 0c-.29 0-.62.02-.97.05 1.16.84 1.97 1.97 1.97 3.45V19h6v-2.5c0-2.33-4.67-3.5-7-3.5z" />
        </svg>
      );
    case 'data':
      return (
        <svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <path d="M13 2L4 14h7l-1 8 9-12h-7l1-8z" />
        </svg>
      );
    case 'strategy':
      return (
        <svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <path d="M9 2h6v2h3a2 2 0 012 2v3h2v2h-2v2h2v2h-2v3a2 2 0 01-2 2h-3v2H9v-2H6a2 2 0 01-2-2v-3H2v-2h2v-2H2V9h2V6a2 2 0 012-2h3V2zm-3 4v12h12V6H6zm3 3h6v6H9V9z" />
        </svg>
      );
    case 'square':
      return (
        <svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <path d="M4 4h16v12H5.17L4 17.17V4zm0-2a2 2 0 00-2 2v18l4-4h14a2 2 0 002-2V4a2 2 0 00-2-2H4z" />
        </svg>
      );
    case 'academy':
      return (
        <svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <path d="M12 3L1 9l11 6 9-4.91V17h2V9L12 3zm-7 9.18v4L12 20l7-3.82v-4L12 16l-7-3.82z" />
        </svg>
      );
  }
}

export function SquareVerifiedBadgeSvg({ size = 14 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <circle cx="10" cy="10" r="8.5" fill="#F0B90B" />
      <path
        d="M6.4 10.3l2.3 2.3 5-5"
        stroke="#181A20"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

export function SquareActionSvg({
  kind,
  active = false,
}: {
  kind: 'comment' | 'repost' | 'like' | 'view' | 'bookmark';
  active?: boolean;
}) {
  const stroke = active ? 'var(--color-PrimaryYellow)' : 'currentColor';
  switch (kind) {
    case 'comment':
      return (
        <svg width="15" height="15" viewBox="0 0 20 20" fill="none" aria-hidden="true">
          <path
            d="M3.5 4.5h13a1.5 1.5 0 011.5 1.5v7.5a1.5 1.5 0 01-1.5 1.5H8l-4 3v-3H3.5A1.5 1.5 0 012 13.5V6a1.5 1.5 0 011.5-1.5z"
            stroke={stroke}
            strokeWidth="1.5"
            strokeLinejoin="round"
          />
        </svg>
      );
    case 'repost':
      return (
        <svg width="15" height="15" viewBox="0 0 20 20" fill="none" aria-hidden="true">
          <path
            d="M4 7.5l2.5-2.5L9 7.5M6.5 5v8a2 2 0 002 2H12M16 12.5L13.5 15 11 12.5M13.5 15V7a2 2 0 00-2-2H8"
            stroke={stroke}
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      );
    case 'like':
      return (
        <svg width="15" height="15" viewBox="0 0 20 20" fill="none" aria-hidden="true">
          <path
            d="M6.5 9.2V16.5H4a1 1 0 01-1-1v-5.3a1 1 0 011-1h2.5zm2 7.3h5.4a1.8 1.8 0 001.75-1.38l1.1-4.5A1.5 1.5 0 0015.3 8.8H12V5.3a1.8 1.8 0 00-1.8-1.8l-.6 2.8-2.3 2.9v7.3h1.2z"
            stroke={stroke}
            strokeWidth="1.5"
            strokeLinejoin="round"
          />
        </svg>
      );
    case 'view':
      return (
        <svg width="15" height="15" viewBox="0 0 20 20" fill="none" aria-hidden="true">
          <path
            d="M4 15V9.5M8.5 15V5M13 15v-3.5M17 15V7.5"
            stroke={stroke}
            strokeWidth="1.6"
            strokeLinecap="round"
          />
        </svg>
      );
    case 'bookmark':
      return (
        <svg
          width="15"
          height="15"
          viewBox="0 0 20 20"
          fill={active ? 'var(--color-PrimaryYellow)' : 'none'}
          aria-hidden="true"
        >
          <path
            d="M5.5 3.5h9a1 1 0 011 1v12.2l-5.5-3.4-5.5 3.4V4.5a1 1 0 011-1z"
            stroke={stroke}
            strokeWidth="1.5"
            strokeLinejoin="round"
          />
        </svg>
      );
  }
}
