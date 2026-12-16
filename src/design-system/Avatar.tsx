import { useState } from 'react';
import { useProxiedMediaSrc } from '../utils/mediaProxy';
import { prefersReducedMotion } from '../utils/scroll';
import { normalizeTrustedMediaUrl } from '../utils/url';

const AVATAR_PALETTES = [
  { bg: 'linear-gradient(135deg, #2B3544 0%, #1E242E 100%)', fg: '#FCD535' },
  { bg: 'linear-gradient(135deg, #16382E 0%, #182026 100%)', fg: '#0ECB81' },
  { bg: 'linear-gradient(135deg, #23304A 0%, #181D26 100%)', fg: '#78B6FF' },
  { bg: 'linear-gradient(135deg, #3A2A1A 0%, #1E1A18 100%)', fg: '#F0B90B' },
  { bg: 'linear-gradient(135deg, #36222E 0%, #1D1820 100%)', fg: '#F6788A' },
  { bg: 'linear-gradient(135deg, #2B2842 0%, #191A24 100%)', fg: '#B9A6FF' },
] as const;

function pickAvatarPalette(name: string) {
  let hash = 0;
  for (const ch of name.trim()) {
    hash = (hash * 31 + (ch.codePointAt(0) ?? 0)) >>> 0;
  }
  return AVATAR_PALETTES[hash % AVATAR_PALETTES.length];
}

/** Normalizes remote avatar URLs (`https://` + CSP-aligned Binance CDN allowlist, or safe raster `data:image/*`, no plaintext `http://`) and filters out generic placeholder icons. */
export function normalizeAvatarUrl(url: string | null | undefined): string | null {
  return normalizeTrustedMediaUrl(url, { allowDataImage: true });
}

interface AvatarProps {
  name: string;
  url: string | null | undefined;
  size?: number;
  borderWidth?: number;
  borderColor?: string;
  loadedBorderColor?: string;
}

type AvatarLoadStatus = 'idle' | 'loaded' | 'failed';

/** Renders a circular avatar with an immediate initial-character fallback until remote image load succeeds. */
export function Avatar({
  name,
  url,
  size = 44,
  borderWidth = 1.5,
  borderColor = 'var(--color-PrimaryYellow)',
  loadedBorderColor,
}: AvatarProps) {
  const normalizedUrl = normalizeAvatarUrl(url);
  const { src: resolvedUrl, status: proxyStatus } = useProxiedMediaSrc(normalizedUrl);
  const [loadState, setLoadState] = useState<{ url: string | null; status: AvatarLoadStatus }>({
    url: resolvedUrl,
    status: 'idle',
  });

  const effectiveStatus: AvatarLoadStatus =
    proxyStatus === 'failed'
      ? 'failed'
      : resolvedUrl && loadState.url === resolvedUrl
        ? loadState.status
        : 'idle';

  const chars = Array.from(name.trim());
  const initial = chars.length > 0 ? chars[0].toUpperCase() : 'B';
  const palette = pickAvatarPalette(name);
  const reduceMotion = prefersReducedMotion();
  const showImage = Boolean(resolvedUrl && effectiveStatus !== 'failed');
  const showFallback = !resolvedUrl || effectiveStatus !== 'loaded';
  const activeBorderColor =
    effectiveStatus === 'loaded' && loadedBorderColor ? loadedBorderColor : borderColor;

  return (
    <div
      style={{
        position: 'relative',
        width: size,
        height: size,
        borderRadius: '50%',
        background: palette.bg,
        border: `${borderWidth}px solid ${activeBorderColor}`,
        display: 'flex',
        alignItems: 'center',
        justifyContent: 'center',
        fontWeight: 700,
        fontSize: Math.max(12, Math.round(size * 0.4)),
        color: palette.fg,
        overflow: 'hidden',
        flexShrink: 0,
        userSelect: 'none',
      }}
    >
      {showFallback && <span style={{ lineHeight: 1 }}>{initial}</span>}
      {showImage && resolvedUrl && (
        <img
          key={resolvedUrl}
          src={resolvedUrl}
          alt={name}
          width={size}
          height={size}
          referrerPolicy="no-referrer"
          onLoad={() => setLoadState({ url: resolvedUrl, status: 'loaded' })}
          onError={() => setLoadState({ url: resolvedUrl, status: 'failed' })}
          style={{
            position: 'absolute',
            inset: 0,
            width: '100%',
            height: '100%',
            objectFit: 'cover',
            opacity: effectiveStatus === 'loaded' ? 1 : 0,
            transition: reduceMotion ? 'none' : 'opacity 150ms linear',
          }}
        />
      )}
    </div>
  );
}
