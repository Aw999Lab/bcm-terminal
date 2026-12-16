export interface SafeUrlOptions {
  /** Allow `http://` in addition to `https://` (default: `false`). */
  allowHttp?: boolean;
  /** Allow safe raster `data:image/*;base64,...` URIs (default: `false`). */
  allowDataImage?: boolean;
}

export type UrlValidationResult =
  | { ok: true; url: string; warning?: string }
  | { ok: false; error: string };

const SAFE_DATA_IMAGE_RE =
  /^data:image\/(?:png|jpe?g|webp|gif|avif);base64,[a-z0-9+/=]+$/i;
const CONTROL_OR_WHITESPACE_RE = /[\s\u0000-\u001f\u007f]/;
const CONTROL_ONLY_RE = /[\u0000-\u001f\u007f]/;
const IPV4_LOOPBACK_RE =
  /^127\.(?:25[0-5]|2[0-4]\d|1?\d?\d)\.(?:25[0-5]|2[0-4]\d|1?\d?\d)\.(?:25[0-5]|2[0-4]\d|1?\d?\d)$/;

/** Returns true only for `localhost`, `127.0.0.0/8`, or `::1` loopback hosts. */
export function isLoopbackHost(host: string): boolean {
  const normalized = host.trim().replace(/^\[/, '').replace(/\]$/, '').toLowerCase();
  if (!normalized) return false;
  if (normalized === 'localhost') return true;
  if (IPV4_LOOPBACK_RE.test(normalized)) return true;
  return normalized === '::1' || normalized === '0:0:0:0:0:0:0:1';
}

function hasAuthorityUserinfo(rawUrl: string, parsed: URL): boolean {
  if (parsed.username || parsed.password) return true;
  const schemeIdx = rawUrl.indexOf('://');
  if (schemeIdx < 0) return false;
  const afterScheme = rawUrl.slice(schemeIdx + 3);
  const authorityEnd = afterScheme.search(/[/?#]/);
  const authority = authorityEnd < 0 ? afterScheme : afterScheme.slice(0, authorityEnd);
  return authority.includes('@');
}

function hasExplicitValidPort(rawUrl: string): boolean {
  const schemeIdx = rawUrl.indexOf('://');
  if (schemeIdx < 0) return false;
  const afterScheme = rawUrl.slice(schemeIdx + 3);
  const authorityEndMatch = afterScheme.search(/[/?#]/);
  const authority = authorityEndMatch < 0 ? afterScheme : afterScheme.slice(0, authorityEndMatch);
  const atIdx = authority.lastIndexOf('@');
  const hostPort = atIdx >= 0 ? authority.slice(atIdx + 1) : authority;
  let portStr = '';
  if (hostPort.startsWith('[')) {
    const closeIdx = hostPort.indexOf(']');
    if (closeIdx < 0 || !hostPort.slice(closeIdx + 1).startsWith(':')) return false;
    portStr = hostPort.slice(closeIdx + 2);
  } else {
    const colonIdx = hostPort.lastIndexOf(':');
    if (colonIdx < 0) return false;
    portStr = hostPort.slice(colonIdx + 1);
  }
  if (!/^\d{1,5}$/.test(portStr)) return false;
  const port = Number(portStr);
  return port >= 1 && port <= 65535;
}

/**
 * Validates and normalizes a remote media/navigation URL against an explicit scheme allowlist.
 * Rejects `javascript:`, `vbscript:`, `file:`, `data:image/svg+xml`, embedded credentials,
 * whitespace/control characters, and loopback hosts.
 */
export function normalizeSafeHttpUrl(
  rawUrl: string | null | undefined,
  options: SafeUrlOptions = {},
): string | null {
  if (!rawUrl) return null;
  const trimmed = rawUrl.trim();
  if (!trimmed || CONTROL_OR_WHITESPACE_RE.test(trimmed)) {
    return null;
  }

  if (options.allowDataImage && SAFE_DATA_IMAGE_RE.test(trimmed)) {
    return trimmed;
  }

  const normalized =
    trimmed.startsWith('//') && !trimmed.startsWith('///')
      ? `https:${trimmed}`
      : trimmed;

  let parsed: URL;
  try {
    parsed = new URL(normalized);
  } catch {
    return null;
  }

  const protocolAllowed =
    parsed.protocol === 'https:' || (Boolean(options.allowHttp) && parsed.protocol === 'http:');
  if (!protocolAllowed) {
    return null;
  }

  if (parsed.username || parsed.password) {
    return null;
  }

  const host = parsed.hostname.toLowerCase();
  if (!host || host === 'localhost' || host.endsWith('.localhost') || isLoopbackHost(host)) {
    return null;
  }

  return parsed.toString();
}

/** Official Binance CDN domains aligned with `tauri.conf.json` `img-src` CSP. */
export const TRUSTED_BINANCE_MEDIA_DOMAINS = [
  'bnbstatic.com',
  'binance.com',
  'binance.info',
  'binance.vision',
  'binance.org',
  'binancecnt.com',
  'bsimg.net',
  'nftstatic.com',
] as const;

/** Exact CDN hostnames allowed in `tauri.conf.json` `img-src` CSP without subdomain wildcards. */
export const TRUSTED_BINANCE_MEDIA_EXACT_HOSTS = [
  'public-1306379396.file.myqcloud.com',
] as const;

function isDomainOrSubdomain(host: string, domain: string): boolean {
  return host === domain || host.endsWith(`.${domain}`);
}

/**
 * Returns true when `rawHostname` matches the official Binance media CDN allowlist.
 */
export function isTrustedBinanceMediaHost(rawHostname: string): boolean {
  const host = rawHostname.trim().replace(/\.+$/, '').toLowerCase();
  if (!host || host === 'localhost' || host.endsWith('.localhost')) {
    return false;
  }
  return (
    TRUSTED_BINANCE_MEDIA_DOMAINS.some((domain) => isDomainOrSubdomain(host, domain)) ||
    TRUSTED_BINANCE_MEDIA_EXACT_HOSTS.some((exact) => host === exact)
  );
}

/**
 * Validates and normalizes remote Binance media/avatar URLs (`https://` + CSP-aligned CDN allowlist,
 * plus safe raster `data:image/*` when `allowDataImage` is enabled) and strips generic placeholder icons.
 */
export function normalizeTrustedMediaUrl(
  rawUrl: string | null | undefined,
  options: { allowDataImage?: boolean } = {},
): string | null {
  const safe = normalizeSafeHttpUrl(rawUrl, {
    allowHttp: false,
    allowDataImage: Boolean(options.allowDataImage),
  });
  if (!safe) return null;
  if (/\/square-default-avatar\./i.test(safe)) {
    return null;
  }
  if (safe.startsWith('data:')) {
    return safe;
  }
  try {
    const host = new URL(safe).hostname;
    if (!isTrustedBinanceMediaHost(host)) {
      return null;
    }
  } catch {
    return null;
  }
  return safe;
}

/**
 * Validates Binance Square remote image URLs (`https://` + trusted Binance CDN allowlist only).
 */
export function normalizeSquareImageUrl(url: string | null | undefined): string | null {
  return normalizeTrustedMediaUrl(url, { allowDataImage: false });
}

/** Domains permitted for external browser launch (`open_external_url`) and on-chain DEX links. */
export const ALLOWED_EXTERNAL_DOMAINS = [
  'dexscreener.com',
  'rugcheck.xyz',
  'gopluslabs.io',
  'gmgn.ai',
  'birdeye.so',
  'binance.com',
  'binance.info',
  'binance.org',
  'binance.vision',
  'github.com',
] as const;

/**
 * Returns true when `rawHostname` matches `ALLOWED_EXTERNAL_DOMAINS` (exact or subdomain).
 */
export function isAllowedExternalHost(rawHostname: string): boolean {
  const host = rawHostname.trim().replace(/\.+$/, '').toLowerCase();
  if (!host || host === 'localhost' || host.endsWith('.localhost')) {
    return false;
  }
  return ALLOWED_EXTERNAL_DOMAINS.some((domain) => isDomainOrSubdomain(host, domain));
}

/**
 * Validates an external navigation / DEX URL (`https://`, no credentials/control/whitespace, and `ALLOWED_EXTERNAL_DOMAINS`).
 */
export function validateAllowedExternalUrl(
  rawUrl: string | null | undefined,
): UrlValidationResult {
  if (!rawUrl) {
    return { ok: false, error: '仅允许打开受信任的 HTTPS 外部链接' };
  }
  const trimmed = rawUrl.trim();
  if (!trimmed || CONTROL_OR_WHITESPACE_RE.test(trimmed) || !/^https:\/\//i.test(trimmed)) {
    return { ok: false, error: '仅允许打开受信任的 HTTPS 外部链接' };
  }
  const safe = normalizeSafeHttpUrl(trimmed, { allowHttp: false, allowDataImage: false });
  if (!safe) {
    return { ok: false, error: '仅允许打开受信任的 HTTPS 外部链接' };
  }
  try {
    const host = new URL(safe).hostname.replace(/\.+$/, '').toLowerCase();
    if (!isAllowedExternalHost(host)) {
      return { ok: false, error: `不允许打开未授权外链域名: ${host}` };
    }
    return { ok: true, url: safe };
  } catch {
    return { ok: false, error: '仅允许打开受信任的 HTTPS 外部链接' };
  }
}

/**
 * Normalizes a trusted external/DEX URL aligned with `open_external_url` whitelist, returning null when rejected.
 */
export function normalizeAllowedExternalUrl(
  rawUrl: string | null | undefined,
): string | null {
  const res = validateAllowedExternalUrl(rawUrl);
  return res.ok ? res.url : null;
}

/**
 * Strictly validates official GitHub Releases URLs for this repository, preventing prefix spoofing and dot-segment traversal.
 */
export function normalizeTrustedReleaseUrl(rawUrl: string | null | undefined): string | null {
  if (!rawUrl) return null;
  const trimmed = rawUrl.trim();
  if (!trimmed || trimmed.length > 512 || CONTROL_OR_WHITESPACE_RE.test(trimmed) || trimmed.includes('\\')) {
    return null;
  }
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return null;
  }
  if (parsed.origin !== 'https://github.com' || parsed.username || parsed.password) {
    return null;
  }
  const pathStart = trimmed.indexOf('/', 'https://'.length);
  const afterOrigin = pathStart >= 0 ? trimmed.slice(pathStart) : '';
  const rawPath = afterOrigin.split(/[?#]/, 1)[0] ?? '';
  for (const seg of rawPath.split('/')) {
    if (!seg) continue;
    let decoded: string;
    try {
      decoded = decodeURIComponent(seg).toLowerCase();
    } catch {
      return null;
    }
    if (decoded === '.' || decoded === '..') {
      return null;
    }
  }
  if (
    parsed.pathname !== '/Aw999Lab/bcm-terminal/releases' &&
    !parsed.pathname.startsWith('/Aw999Lab/bcm-terminal/releases/')
  ) {
    return null;
  }
  return parsed.toString();
}

/**
 * Validates AI filter OpenAI-compatible endpoint URLs (`https://` remotely, `http://` only on loopback).
 */
export function validateAiEndpointUrl(raw: string): UrlValidationResult {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: false, error: 'AI 接口地址不能为空' };
  }
  if (trimmed.length > 512) {
    return { ok: false, error: 'AI 接口地址长度不得超过 512 个字符' };
  }
  if (CONTROL_OR_WHITESPACE_RE.test(trimmed)) {
    return { ok: false, error: 'AI 接口地址不得包含空格或控制字符' };
  }
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { ok: false, error: 'AI 接口地址格式无效，请检查协议与域名' };
  }
  if (parsed.username || parsed.password) {
    return { ok: false, error: 'AI 接口地址不允许在 URL 中包含用户名或密码' };
  }
  if (!parsed.hostname) {
    return { ok: false, error: 'AI 接口地址缺少有效主机名' };
  }
  if (parsed.protocol === 'https:') {
    return { ok: true, url: trimmed };
  }
  if (parsed.protocol === 'http:') {
    if (isLoopbackHost(parsed.hostname)) {
      return { ok: true, url: trimmed };
    }
    return { ok: false, error: 'AI 接口地址非本地回环地址仅允许使用 https:// 协议' };
  }
  return { ok: false, error: 'AI 接口地址仅支持 https://（或本地回环 http://）协议' };
}

/**
 * Validates custom proxy URLs (`http://`, `https://`, `socks5://`, `socks5h://`) with explicit port and no extra path/query/hash.
 */
export function validateCustomProxyUrl(raw: string): UrlValidationResult {
  const trimmed = raw.trim();
  if (!trimmed) {
    return {
      ok: false,
      error: '自定义代理地址不能为空，请填写 http://、https://、socks5:// 或 socks5h:// 开头的代理地址',
    };
  }
  if (trimmed.length > 512) {
    return { ok: false, error: '自定义代理地址长度不得超过 512 个字符' };
  }
  if (CONTROL_OR_WHITESPACE_RE.test(trimmed)) {
    return { ok: false, error: '自定义代理地址不得包含空格或控制字符' };
  }
  if (!/^(https?|socks5h?):\/\/\S+$/i.test(trimmed)) {
    return {
      ok: false,
      error:
        '自定义代理地址必须以 http://、https://、socks5:// 或 socks5h:// 开头（例如 http://127.0.0.1:7890）',
    };
  }
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { ok: false, error: '自定义代理地址格式无效，请核对端口与协议格式' };
  }
  if (!parsed.hostname) {
    return { ok: false, error: '自定义代理地址缺少有效主机名' };
  }
  if (parsed.pathname !== '' && parsed.pathname !== '/') {
    return {
      ok: false,
      error: '自定义代理地址不得包含多余路径、查询参数或片段（例如 http://127.0.0.1:7890）',
    };
  }
  if (parsed.search || parsed.hash) {
    return {
      ok: false,
      error: '自定义代理地址不得包含多余路径、查询参数或片段（例如 http://127.0.0.1:7890）',
    };
  }
  if (!hasExplicitValidPort(trimmed)) {
    return {
      ok: false,
      error: '自定义代理地址必须明确指定端口号（1–65535，例如 http://127.0.0.1:7890）',
    };
  }
  const hasUserinfo = hasAuthorityUserinfo(trimmed, parsed);
  if (
    parsed.protocol === 'http:' &&
    hasUserinfo &&
    !isLoopbackHost(parsed.hostname)
  ) {
    return {
      ok: false,
      error: '远程明文 http:// 代理不允许携带用户名或密码凭据，请改用 https:// 代理或移除凭据',
    };
  }
  if (
    (parsed.protocol === 'socks5:' || parsed.protocol === 'socks5h:') &&
    hasUserinfo &&
    !isLoopbackHost(parsed.hostname)
  ) {
    return {
      ok: true,
      url: trimmed,
      warning:
        '提示：远程 SOCKS5 账号密码在代理握手阶段以明文传输（RFC 1929），仅建议在可信内网或加密隧道中使用；本地配置会加密保存。',
    };
  }
  return { ok: true, url: trimmed };
}

/**
 * Validates secret/token/webhook inputs before saving to Rust secure storage.
 */
export function validateSecretInput(
  raw: string,
  options: { label: string; isUrlSecret?: boolean; maxLength?: number },
): string | null {
  const maxLen = options.maxLength ?? (options.isUrlSecret ? 2048 : 512);
  if (CONTROL_ONLY_RE.test(raw)) {
    return `${options.label} 不得包含换行或控制字符`;
  }
  const trimmed = raw.trim();
  if (!options.isUrlSecret && /\s/.test(trimmed)) {
    return `${options.label} 内部不得包含空白字符`;
  }
  if (trimmed.length > maxLen) {
    return `${options.label} 长度不得超过 ${maxLen} 个字符`;
  }
  return null;
}
