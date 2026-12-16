import { invoke } from '@tauri-apps/api/core';
import { createContext, useContext, useEffect, useState, type ReactNode } from 'react';
import { getLruMapEntry, setLruMapEntry } from './lruCache';

export type MediaImageFetcher = (url: string) => Promise<string>;

export interface MediaProxyContextValue {
  fetchMediaImage?: MediaImageFetcher;
  proxyModeKey: string;
}

const MAX_MEDIA_CACHE_ENTRIES = 64;
const mediaDataUrlCache = new Map<string, string>();
const inflightMediaFetches = new Map<string, Promise<string>>();

const MediaProxyContext = createContext<MediaProxyContextValue | null>(null);

function isTauriRuntimeEnv(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

function buildCacheKey(proxyModeKey: string, normalizedUrl: string): string {
  return `${proxyModeKey}\0${normalizedUrl}`;
}

export function isSafeRasterDataUrl(raw: string): boolean {
  const trimmed = raw.trim();
  return (
    /^data:image\/(?:png|jpeg|jpg|gif|webp|avif);base64,[A-Za-z0-9+/=]+$/i.test(trimmed)
  );
}

/**
 * Provides the active Rust media proxy fetcher and proxy cache key to descendant Avatar / Square images.
 */
export function MediaProxyProvider({
  fetchMediaImage,
  proxyModeKey,
  children,
}: {
  fetchMediaImage?: MediaImageFetcher;
  proxyModeKey: string;
  children: ReactNode;
}) {
  return (
    <MediaProxyContext.Provider value={{ fetchMediaImage, proxyModeKey }}>
      {children}
    </MediaProxyContext.Provider>
  );
}

export function clearFrontendMediaProxyCache(): void {
  mediaDataUrlCache.clear();
  inflightMediaFetches.clear();
}

export async function fetchProxiedMediaDataUrl(
  normalizedUrl: string,
  fetcher: MediaImageFetcher,
  proxyModeKey = 'default',
): Promise<string> {
  if (normalizedUrl.startsWith('data:')) {
    return normalizedUrl;
  }
  const key = buildCacheKey(proxyModeKey, normalizedUrl);
  const cached = getLruMapEntry(mediaDataUrlCache, key);
  if (cached) {
    return cached;
  }
  const existing = inflightMediaFetches.get(key);
  if (existing) {
    return existing;
  }
  const pending = Promise.resolve(fetcher(normalizedUrl))
    .then((dataUrl) => {
      if (!isSafeRasterDataUrl(dataUrl)) {
        throw new Error('代理返回了非安全栅格图片数据');
      }
      setLruMapEntry(mediaDataUrlCache, key, dataUrl, MAX_MEDIA_CACHE_ENTRIES);
      return dataUrl;
    })
    .finally(() => {
      if (inflightMediaFetches.get(key) === pending) {
        inflightMediaFetches.delete(key);
      }
    });
  inflightMediaFetches.set(key, pending);
  return pending;
}

export type ProxiedMediaStatus = 'idle' | 'ready' | 'failed';

/**
 * Resolves a trusted Binance media URL through the Rust proxy IPC channel when running in Tauri
 * or when an explicit `MediaImageFetcher` is provided, preventing WebView direct egress bypasses.
 */
export function useProxiedMediaSrc(
  normalizedUrl: string | null,
  overrides?: {
    fetcher?: MediaImageFetcher;
    proxyModeKey?: string;
  },
): { src: string | null; status: ProxiedMediaStatus } {
  const ctx = useContext(MediaProxyContext);
  const tauriRuntime = isTauriRuntimeEnv();
  const activeFetcher: MediaImageFetcher | undefined =
    overrides?.fetcher ??
    ctx?.fetchMediaImage ??
    (tauriRuntime
      ? (url: string) => invoke<string>('fetch_trusted_media_image', { url })
      : undefined);
  const activeProxyKey = overrides?.proxyModeKey ?? ctx?.proxyModeKey ?? 'default';
  const requiresProxy = Boolean(
    normalizedUrl && !normalizedUrl.startsWith('data:') && (activeFetcher || tauriRuntime),
  );

  const cacheKey = normalizedUrl ? buildCacheKey(activeProxyKey, normalizedUrl) : null;
  const cachedImmediate =
    normalizedUrl && requiresProxy && cacheKey
      ? getLruMapEntry(mediaDataUrlCache, cacheKey) ?? null
      : null;

  const [asyncState, setAsyncState] = useState<{
    key: string | null;
    src: string | null;
    status: ProxiedMediaStatus;
  }>({
    key: cacheKey,
    src: cachedImmediate,
    status: cachedImmediate ? 'ready' : 'idle',
  });

  useEffect(() => {
    if (!normalizedUrl || !requiresProxy || !cacheKey) return;
    const hit = getLruMapEntry(mediaDataUrlCache, cacheKey);
    if (hit) {
      setAsyncState({ key: cacheKey, src: hit, status: 'ready' });
      return;
    }
    if (!activeFetcher) {
      setAsyncState({ key: cacheKey, src: null, status: 'failed' });
      return;
    }
    let cancelled = false;
    setAsyncState({ key: cacheKey, src: null, status: 'idle' });
    void fetchProxiedMediaDataUrl(normalizedUrl, activeFetcher, activeProxyKey)
      .then((dataUrl) => {
        if (!cancelled) {
          setAsyncState({ key: cacheKey, src: dataUrl, status: 'ready' });
        }
      })
      .catch(() => {
        if (!cancelled) {
          setAsyncState({ key: cacheKey, src: null, status: 'failed' });
        }
      });
    return () => {
      cancelled = true;
    };
  }, [normalizedUrl, requiresProxy, cacheKey, activeFetcher, activeProxyKey]);

  if (!normalizedUrl) {
    return { src: null, status: 'idle' };
  }
  if (normalizedUrl.startsWith('data:') || !requiresProxy) {
    return { src: normalizedUrl, status: 'ready' };
  }
  if (cachedImmediate) {
    return { src: cachedImmediate, status: 'ready' };
  }
  if (asyncState.key === cacheKey) {
    return { src: asyncState.src, status: asyncState.status };
  }
  return { src: null, status: 'idle' };
}
