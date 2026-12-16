import { describe, expect, it } from 'vitest';
import {
  normalizeAllowedExternalUrl,
  normalizeSafeHttpUrl,
  normalizeSquareImageUrl,
  normalizeTrustedReleaseUrl,
  validateAiEndpointUrl,
  validateAllowedExternalUrl,
  validateCustomProxyUrl,
  validateSecretInput,
} from './url';

describe('URL sanitization utilities (#273)', () => {
  it('accepts valid https URLs and normalizes protocol-relative // URLs', () => {
    expect(normalizeSquareImageUrl('https://public.bnbstatic.com/image/kline.png')).toBe(
      'https://public.bnbstatic.com/image/kline.png',
    );
    expect(normalizeSquareImageUrl('  //bin.bnbstatic.com/logo.webp  ')).toBe(
      'https://bin.bnbstatic.com/logo.webp',
    );
    expect(
      normalizeSquareImageUrl('https://public-1306379396.file.myqcloud.com/image/pgc/a.png'),
    ).toBe('https://public-1306379396.file.myqcloud.com/image/pgc/a.png');
    expect(normalizeSquareImageUrl('https://public.nftstatic.com/static/nft/a.png')).toBe(
      'https://public.nftstatic.com/static/nft/a.png',
    );
  });

  it('rejects untrusted third-party domains, malformed slashes, and IP literals aligned with CSP img-src (#375)', () => {
    expect(normalizeSquareImageUrl('https://evil.tracker.example/pixel.png')).toBeNull();
    expect(normalizeSquareImageUrl('https://evil-binance.com/a.png')).toBeNull();
    expect(normalizeSquareImageUrl('https://evil-999999.file.myqcloud.com/a.png')).toBeNull();
    expect(
      normalizeSquareImageUrl('https://sub.public-1306379396.file.myqcloud.com/a.png'),
    ).toBeNull();
    expect(normalizeSquareImageUrl('///public.bnbstatic.com/a.png')).toBeNull();
    expect(normalizeSquareImageUrl('https://127.0.0.1/a.png')).toBeNull();
  });

  it('rejects javascript:, http:, data:, embedded credentials, localhost, and whitespace/control chars for Square images', () => {
    expect(normalizeSquareImageUrl('javascript:alert(1)')).toBeNull();
    expect(normalizeSquareImageUrl('http://public.bnbstatic.com/plain.png')).toBeNull();
    expect(normalizeSquareImageUrl('data:image/svg+xml;base64,PHN2Zz4=')).toBeNull();
    expect(normalizeSquareImageUrl('data:image/png;base64,AAAA')).toBeNull();
    expect(normalizeSquareImageUrl('https://user:pass@public.bnbstatic.com/a.png')).toBeNull();
    expect(normalizeSquareImageUrl('https://localhost/a.png')).toBeNull();
    expect(normalizeSquareImageUrl('https://public.bnbstatic.com/a\nb.png')).toBeNull();
    expect(
      normalizeSquareImageUrl(
        'https://bin.bnbstatic.com/static/content/static-sources/square-default-avatar.png',
      ),
    ).toBeNull();
  });

  it('allows raster data:image/* only when allowDataImage is explicitly enabled, while rejecting SVG data URIs', () => {
    expect(
      normalizeSafeHttpUrl('data:image/png;base64,iVBORw0KGgo=', { allowDataImage: true }),
    ).toBe('data:image/png;base64,iVBORw0KGgo=');
    expect(
      normalizeSafeHttpUrl('data:image/svg+xml;base64,PHN2Zz4=', { allowDataImage: true }),
    ).toBeNull();
  });

  it('rejects IPv4/IPv6 loopback hosts in normalizeSafeHttpUrl even when allowHttp is true (#544)', () => {
    for (const loopbackUrl of [
      'https://127.0.0.1/a.png',
      'http://127.0.0.1:8080/a.png',
      'http://127.1.2.3/a.png',
      'http://[::1]:8080/a.png',
      'https://[0:0:0:0:0:0:0:1]/a.png',
      'http://sub.localhost:3000/a.png',
    ]) {
      expect(normalizeSafeHttpUrl(loopbackUrl, { allowHttp: true }), loopbackUrl).toBeNull();
    }
  });
});

describe('Issue #412 URL & secret validation utilities', () => {
  it('strictly validates official release URLs against prefix spoofing and path traversal', () => {
    expect(normalizeTrustedReleaseUrl('https://github.com/Aw999Lab/bcm-terminal/releases')).toBe(
      'https://github.com/Aw999Lab/bcm-terminal/releases',
    );
    expect(
      normalizeTrustedReleaseUrl('https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.27'),
    ).toBe('https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.27');

    for (const bad of [
      'https://github.com/Aw999Lab/bcm-terminal/releases-fake/tag/v1',
      'https://github.com/Aw999Lab/bcm-terminal/releases/../../other/repo',
      'https://github.com/Aw999Lab/bcm-terminal/releases/%2e%2e/other',
      'https://user:pass@github.com/Aw999Lab/bcm-terminal/releases/latest',
      'http://github.com/Aw999Lab/bcm-terminal/releases/latest',
    ]) {
      expect(normalizeTrustedReleaseUrl(bad), bad).toBeNull();
    }
  });

  it('validates AI endpoint URLs with https remotely and http on loopback only', () => {
    expect(validateAiEndpointUrl('https://api.openai.com/v1/chat/completions').ok).toBe(true);
    expect(validateAiEndpointUrl('http://127.0.0.1:11434/v1/chat/completions').ok).toBe(true);
    expect(validateAiEndpointUrl('http://localhost:11434/v1/chat/completions').ok).toBe(true);
    expect(validateAiEndpointUrl('http://[::1]:11434/v1/chat/completions').ok).toBe(true);

    for (const bad of [
      '',
      '   ',
      'http://remote.example.com/v1/chat/completions',
      'http://localhost.evil.com/v1/chat/completions',
      'https://user:pw@api.openai.com/v1/chat/completions',
      'ftp://127.0.0.1:8080/v1',
      'not-a-url',
    ]) {
      expect(validateAiEndpointUrl(bad).ok, bad).toBe(false);
    }
  });

  it('validates custom proxy URLs requiring explicit port and rejecting path/query/hash', () => {
    expect(validateCustomProxyUrl('http://127.0.0.1:7890').ok).toBe(true);
    expect(validateCustomProxyUrl('http://[::1]:7890').ok).toBe(true);
    expect(validateCustomProxyUrl('https://proxy.example.com:443').ok).toBe(true);
    expect(validateCustomProxyUrl('socks5h://alice:pw@127.0.0.1:1080').ok).toBe(true);
    expect(validateCustomProxyUrl('socks5h://alice:p@ss:123@[::1]:1080').ok).toBe(true);
    const localSocks = validateCustomProxyUrl('socks5h://alice:pw@127.0.0.1:1080');
    expect(localSocks.ok && localSocks.warning).toBeFalsy();
    const remoteSocks = validateCustomProxyUrl('socks5h://alice:pw@proxy.example.com:1080');
    expect(remoteSocks.ok).toBe(true);
    if (remoteSocks.ok) {
      expect(remoteSocks.warning).toMatch(/明文|SOCKS5/);
    }

    for (const bad of [
      'http://127.0.0.1',
      'http://[::1]',
      'https://proxy.example.com',
      'http://127.0.0.1:0',
      'http://127.0.0.1:70000',
      'http://127.0.0.1:7890/extra',
      'http://127.0.0.1:7890?a=1',
      'http://127.0.0.1:7890#frag',
      'http://alice:pw@proxy.example.com:8080',
      'http://:@proxy.example.com:8080',
    ]) {
      expect(validateCustomProxyUrl(bad).ok, bad).toBe(false);
    }
  });

  it('rejects control chars, whitespace in tokens, and oversized secret values', () => {
    expect(validateSecretInput('tok_valid_1234', { label: 'PushPlus Token' })).toBeNull();
    expect(validateSecretInput('tok\r\nbad', { label: 'PushPlus Token' })).not.toBeNull();
    expect(validateSecretInput('tok with space', { label: 'PushPlus Token' })).not.toBeNull();
    expect(validateSecretInput('a'.repeat(513), { label: 'PushPlus Token' })).not.toBeNull();
    expect(
      validateSecretInput('https://open.feishu.cn/hook/abc', {
        label: '飞书 Webhook',
        isUrlSecret: true,
      }),
    ).toBeNull();
  });

  it('enforces shared ALLOWED_EXTERNAL_DOMAINS and strict https:// for external & DEX URLs (#495)', () => {
    for (const ok of [
      'https://dexscreener.com/solana/pair1',
      'https://sub.binance.com/zh-CN',
      'https://rugcheck.xyz/tokens/So111',
      'https://gopluslabs.io/token-security/56/0x1',
      'https://gmgn.ai/sol/token/1',
      'https://birdeye.so/token/1',
      'https://binance.info/en',
      'https://www.binance.org/en',
      'https://academy.binance.vision/zh-CN',
      'https://github.com/Aw999Lab/bcm-terminal/releases',
    ]) {
      expect(validateAllowedExternalUrl(ok).ok, ok).toBe(true);
      expect(normalizeAllowedExternalUrl(ok), ok).toBe(ok);
    }

    for (const bad of [
      '',
      '   ',
      null,
      undefined,
      'http://dexscreener.com/solana/pair1',
      '//dexscreener.com/solana/pair1',
      'javascript:alert(1)',
      'https://evil.example.com/phish',
      'https://evil-dexscreener.com/phish',
      'https://user:pass@dexscreener.com/a',
      'https://dexscreener.com/\nsolana/pair1',
      'https://dexscreener.com/solana/pair 1',
      'https://localhost/a',
      'https://127.0.0.1/a',
    ]) {
      expect(validateAllowedExternalUrl(bad).ok, String(bad)).toBe(false);
      expect(normalizeAllowedExternalUrl(bad), String(bad)).toBeNull();
    }
  });
});
