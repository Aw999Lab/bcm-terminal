import { Fragment, memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import './square.css';
import { formatUserErrorZh } from '../../bridge/formatZh';
import type {
  BcmBridge,
  ProxyMode,
  SquareCoinTag,
  SquareComment,
  SquareFeedTab,
  SquarePost,
  WatchedSquareCreatorRecord,
} from '../../bridge/types';
import { Avatar } from '../../design-system/Avatar';
import { SquareActionSvg, SquareVerifiedBadgeSvg } from '../../design-system/icons';
import {
  handleSearchInputKeyDown,
  handleTablistKeyDown,
  hasBlockingOverlayOpen,
  hasModifierKey,
  hasOpenHelpTip,
  isEditableKeyboardTarget,
  isImeComposing,
  isKeyboardEventInsideSelector,
  trapFocusKeyDown,
  tryFocusSearchInput,
} from '../../design-system/a11y';
import { type TickerStore, useFirstTicker } from '../../stores/tickerStore';
import { getLruMapEntry, setLruMapEntry } from '../../utils/lruCache';
import {
  MediaProxyProvider,
  type MediaImageFetcher,
  useProxiedMediaSrc,
} from '../../utils/mediaProxy';
import {
  formatLocaleNumber,
  formatSignedPct,
  isDisplayNonNegative,
  isFiniteNumber,
} from '../../utils/priceFormat';
import { getWindowScrollTop, resetWindowScrollTop, setWindowScrollTop } from '../../utils/scroll';
import { normalizeSquareImageUrl } from '../../utils/url';
import {
  formatSquareShareNumber,
  formatSquareText,
  parseSquareTextSegments,
  truncateSquareSegments,
  type SquareTextSegment,
} from './formatSquareText';
import { formatSquareCommentTime, formatSquareTime } from './formatSquareTime';
import {
  aggregateHotCoinTags,
  dedupePostCoinTags,
  postMatchesSquareCoin,
} from './squareCoinFilter';

export type SquareLeftTab = 'discover' | 'watched' | 'news' | 'bookmarks';

export interface SquareViewContext {
  leftTab: SquareLeftTab;
  selectedCoin: string;
  keywordFilter: string;
  selectedCreatorFilter: string | null;
  feedPosts: SquarePost[];
  pageIndex: number;
  hasMoreFeed: boolean;
  feedFetchedAtMs?: number;
  detailPost: SquarePost | null;
  comments: SquareComment[];
  commentPage: number;
  hasMoreComments: boolean;
  feedScrollY?: number;
}

const SQUARE_FEED_CACHE_TTL_MS = 30_000;
const MAX_SQUARE_FEED_POSTS = 160;
const MAX_SQUARE_TAB_SNAPSHOTS = 8;
const MAX_SQUARE_COMMENTS = 200;
const MAX_FAILED_IMG_URLS = 200;

function recordFailedImgUrl(prev: Record<string, boolean>, url: string): Record<string, boolean> {
  if (prev[url]) return prev;
  const keys = Object.keys(prev);
  if (keys.length < MAX_FAILED_IMG_URLS) {
    return { ...prev, [url]: true };
  }
  const next: Record<string, boolean> = {};
  const keepStart = keys.length - (MAX_FAILED_IMG_URLS - 1);
  for (let i = keepStart; i < keys.length; i += 1) {
    next[keys[i]] = true;
  }
  next[url] = true;
  return next;
}
const COIN_FILTER_CHIPS = ['全部', 'BTC', 'ETH', 'SOL', 'BNB', 'DOGE', 'XRP'] as const;
const SQUARE_AUTHOR_INPUT_MAX_LEN = 64;
const SQUARE_AUTHOR_URL_INPUT_MAX_LEN = 256;
const SQUARE_KEYWORD_INPUT_MAX_LEN = 120;
const SQUARE_SEARCH_DEBOUNCE_MS = 120;

const squarePostSearchIndexCache = new WeakMap<SquarePost, string>();
const squarePostPreviewCache = new WeakMap<
  SquarePost,
  { segments: SquareTextSegment[]; truncated: boolean; formattedTitle: string }
>();

function stripControlChars(value: string): string {
  let out = '';
  for (const ch of value) {
    const code = ch.codePointAt(0) ?? 0;
    if (code >= 0x20 && code !== 0x7f) {
      out += ch;
    }
  }
  return out;
}

function getSquarePostSearchText(post: SquarePost): string {
  const cached = squarePostSearchIndexCache.get(post);
  if (cached !== undefined) return cached;
  const indexed = [
    post.author_name,
    post.username,
    post.title ? formatSquareText(post.title) : '',
    formatSquareText(post.body),
    ...post.coin_tags.map((t) => t.code),
  ]
    .join('\n')
    .toLowerCase();
  squarePostSearchIndexCache.set(post, indexed);
  return indexed;
}

function getSquarePostPreview(post: SquarePost): {
  segments: SquareTextSegment[];
  truncated: boolean;
  formattedTitle: string;
} {
  const cached = squarePostPreviewCache.get(post);
  if (cached !== undefined) return cached;
  const { segments, truncated } = truncateSquareSegments(parseSquareTextSegments(post.body), 260);
  const preview = {
    segments,
    truncated,
    formattedTitle: post.title ? formatSquareText(post.title) : '',
  };
  squarePostPreviewCache.set(post, preview);
  return preview;
}

interface SquareViewProps {
  bridge: BcmBridge;
  watchedCreators: WatchedSquareCreatorRecord[];
  bookmarks: SquarePost[];
  cachedPosts: SquarePost[];
  liveNewPosts: SquarePost[];
  tickerStore?: TickerStore;
  initialContext?: Partial<SquareViewContext>;
  onContextChange?: (ctx: SquareViewContext) => void;
  onRefreshWatchedCreators: (list: WatchedSquareCreatorRecord[]) => void;
  onRefreshBookmarks: (list: SquarePost[]) => void;
  onCachePosts?: (posts: SquarePost[]) => void;
  onJumpToFuturesChart: (symbol: string) => void;
  proxyMode?: ProxyMode;
  resetToFeedSeq?: number;
  closeLightboxSeq?: number;
  onLightboxOpenChange?: (open: boolean) => void;
  cacheEpoch?: number;
  popupEnabled?: boolean;
  onEnablePopup?: () => void | Promise<void>;
  onOpenNetworkSettings?: () => void;
}

const MemoSquareRichText = memo(function MemoSquareRichText({
  text,
  maxLen,
}: {
  text: string;
  maxLen?: number;
}) {
  const segments = useMemo(() => {
    const parsed = parseSquareTextSegments(text);
    return maxLen ? truncateSquareSegments(parsed, maxLen).segments : parsed;
  }, [text, maxLen]);
  return <SquareRichText segments={segments} />;
});

function SquareRichText({ segments }: { segments: SquareTextSegment[] }) {
  return (
    <>
      {segments.map((seg, idx) => {
        if (seg.kind === 'mention') {
          return (
            <span key={idx} className="sq-inline-mention">
              {seg.text}
            </span>
          );
        }
        if (seg.kind === 'link') {
          return (
            <span key={idx} className="sq-inline-link" title={seg.url}>
              {seg.text}
            </span>
          );
        }
        return <Fragment key={idx}>{seg.text}</Fragment>;
      })}
    </>
  );
}

function formatCompactCount(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return '0';
  if (n >= 100_000) return `${(n / 10_000).toFixed(1)}万`;
  if (n >= 10_000) return `${(n / 1_000).toFixed(1)}K`;
  return formatLocaleNumber(n, { maximumFractionDigits: 0 });
}

function matchesCreatorRecord(post: SquarePost, creator: WatchedSquareCreatorRecord): boolean {
  const cid = creator.author_id.trim().toLowerCase();
  if (
    cid &&
    (post.author_id.toLowerCase() === cid ||
      post.username.toLowerCase() === cid ||
      post.author_name.toLowerCase() === cid)
  ) {
    return true;
  }
  const uname = creator.username.trim().toLowerCase();
  if (uname && post.username.toLowerCase() === uname) {
    return true;
  }
  const aname = creator.author_name.trim().toLowerCase();
  if (aname && post.author_name.toLowerCase() === aname) {
    return true;
  }
  return false;
}

function AuthorAvatar({ name, url, size = 40 }: { name: string; url: string | null; size?: number }) {
  return (
    <Avatar
      name={name}
      url={url}
      size={size}
      borderWidth={1}
      borderColor="var(--color-PrimaryYellow)"
      loadedBorderColor="var(--color-Line)"
    />
  );
}

function SquareProxiedImg({
  url,
  alt,
  className,
  style,
  fetcher,
  proxyModeKey,
  onFail,
  loadingFallback,
}: {
  url: string;
  alt: string;
  className?: string;
  style?: CSSProperties;
  fetcher?: MediaImageFetcher;
  proxyModeKey: string;
  onFail: (failedUrl: string) => void;
  loadingFallback?: ReactNode;
}) {
  const { src, status } = useProxiedMediaSrc(url, { fetcher, proxyModeKey });
  const onFailRef = useRef(onFail);
  onFailRef.current = onFail;

  useEffect(() => {
    if (status === 'failed') {
      onFailRef.current(url);
    }
  }, [status, url]);

  if (status !== 'ready' || !src) {
    return (
      <>
        {loadingFallback ?? (
          <div className={className} style={style} aria-label={`${alt}（加载中）`} />
        )}
      </>
    );
  }

  return (
    <img
      src={src}
      alt={alt}
      className={className}
      style={style}
      referrerPolicy="no-referrer"
      onError={() => onFailRef.current(url)}
    />
  );
}

const SquareCoinTagButton = memo(function SquareCoinTagButton({
  tag,
  tickerStore,
  onJumpToFuturesChart,
}: {
  tag: SquareCoinTag;
  tickerStore?: TickerStore;
  onJumpToFuturesChart: (symbol: string) => void;
}) {
  const liveTick = useFirstTicker(tickerStore, [
    tag.futures_symbol,
    `${tag.code}USDT`,
    `1000${tag.code}USDT`,
  ]);

  let livePct: number | null = null;
  if (
    liveTick &&
    isFiniteNumber(liveTick.last_price) &&
    liveTick.last_price > 0 &&
    isFiniteNumber(liveTick.open_price) &&
    liveTick.open_price > 0
  ) {
    const computed = ((liveTick.last_price - liveTick.open_price) / liveTick.open_price) * 100;
    if (isFiniteNumber(computed)) {
      livePct = computed;
    }
  }

  const snapshotPct = isFiniteNumber(tag.price_change_pct) ? tag.price_change_pct : null;
  const pct = livePct ?? snapshotPct;
  const isSnapshotOnly = livePct === null && snapshotPct !== null;
  const up = pct === null || isDisplayNonNegative(pct, 2);
  const tooltip =
    livePct !== null
      ? `实时合约 24h 涨跌 ${formatSignedPct(livePct, 2)} · 点击跳转 ${tag.futures_symbol} 合约 K 线`
      : isSnapshotOnly
        ? `发帖时快照 ${formatSignedPct(snapshotPct, 2)}（未命中本地实时合约行情）· 点击跳转 ${tag.futures_symbol} 合约 K 线`
        : `点击跳转 ${tag.futures_symbol} 合约 K 线`;

  return (
    <button
      type="button"
      className="micro-badge num"
      title={tooltip}
      onClick={(ev) => {
        ev.stopPropagation();
        onJumpToFuturesChart(tag.futures_symbol);
      }}
      style={{
        height: 24,
        padding: '0 9px',
        border: '1px solid var(--color-Line)',
        cursor: 'pointer',
        color: pct === null ? 'var(--color-PrimaryYellow)' : up ? 'var(--color-Buy)' : 'var(--color-Sell)',
        fontWeight: 600,
      }}
    >
      <span>${tag.code}</span>
      {pct !== null && (
        <span>
          {formatSignedPct(pct, 2)}
          {isSnapshotOnly ? ' (快照)' : ''}
        </span>
      )}
      <span style={{ color: 'var(--color-TertiaryText)', fontSize: 10 }}>K线→</span>
    </button>
  );
});

export const SquareView = memo(function SquareView({
  bridge,
  watchedCreators,
  bookmarks,
  cachedPosts,
  liveNewPosts,
  tickerStore,
  initialContext,
  onContextChange,
  onRefreshWatchedCreators,
  onRefreshBookmarks,
  onCachePosts,
  onJumpToFuturesChart,
  proxyMode,
  resetToFeedSeq,
  closeLightboxSeq,
  onLightboxOpenChange,
  cacheEpoch = 0,
  popupEnabled = true,
  onEnablePopup,
  onOpenNetworkSettings,
}: SquareViewProps) {
  const proxyModeRef = useRef(proxyMode);
  proxyModeRef.current = proxyMode;
  const [leftTab, setLeftTab] = useState<SquareLeftTab>(
    () => initialContext?.leftTab ?? 'discover',
  );
  const [selectedCoin, setSelectedCoin] = useState<string>(
    () => initialContext?.selectedCoin ?? '全部',
  );
  const [mobileFiltersOpen, setMobileFiltersOpen] = useState<boolean>(false);
  const rightSidebarRef = useRef<HTMLElement | null>(null);
  const mobileFilterBtnRef = useRef<HTMLButtonElement | null>(null);
  const [pollerSyncError, setPollerSyncError] = useState<string | null>(null);
  const [keywordFilter, setKeywordFilter] = useState<string>(
    () => stripControlChars(initialContext?.keywordFilter ?? '').slice(0, SQUARE_KEYWORD_INPUT_MAX_LEN),
  );
  const [debouncedKeyword, setDebouncedKeyword] = useState<string>(() =>
    stripControlChars(initialContext?.keywordFilter ?? '').slice(0, SQUARE_KEYWORD_INPUT_MAX_LEN),
  );

  useEffect(() => {
    if (!keywordFilter.trim()) {
      setDebouncedKeyword('');
      return;
    }
    const timer = window.setTimeout(() => {
      setDebouncedKeyword(keywordFilter);
    }, SQUARE_SEARCH_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [keywordFilter]);
  const [selectedCreatorFilter, setSelectedCreatorFilter] = useState<string | null>(
    () => initialContext?.selectedCreatorFilter ?? null,
  );
  useEffect(() => {
    if (
      selectedCreatorFilter &&
      !watchedCreators.some((c) => c.author_id === selectedCreatorFilter)
    ) {
      setSelectedCreatorFilter(null);
    }
  }, [watchedCreators, selectedCreatorFilter]);

  const [feedPosts, setFeedPosts] = useState<SquarePost[]>(
    () => initialContext?.feedPosts ?? [],
  );
  const feedPostsRef = useRef<SquarePost[]>(feedPosts);
  feedPostsRef.current = feedPosts;
  const [watchedRefreshedPosts, setWatchedRefreshedPosts] = useState<SquarePost[]>([]);
  const [pageIndex, setPageIndex] = useState<number>(
    () => initialContext?.pageIndex ?? 1,
  );
  const pageIndexRef = useRef<number>(pageIndex);
  pageIndexRef.current = pageIndex;
  const [hasMoreFeed, setHasMoreFeed] = useState<boolean>(
    () => initialContext?.hasMoreFeed ?? false,
  );
  const hasMoreFeedRef = useRef<boolean>(hasMoreFeed);
  hasMoreFeedRef.current = hasMoreFeed;
  const tabFeedSnapshotRef = useRef<
    Map<string, { posts: SquarePost[]; pageIndex: number; hasMoreFeed: boolean; feedFetchedAtMs: number }>
  >(new Map());
  const [loadingFeed, setLoadingFeed] = useState<boolean>(false);
  const [feedError, setFeedError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    void bridge
      .onPollerSyncStatus?.((st) => {
        if (!active || st.source !== 'square') return;
        if (st.ok) {
          setPollerSyncError(null);
        } else if (st.error) {
          setPollerSyncError(formatUserErrorZh(st.error, { proxyMode: proxyModeRef.current }));
        }
      })
      ?.then((fn) => {
        if (!active) {
          fn();
          return;
        }
        unlisten = fn;
      })
      ?.catch((err) => {
        console.warn('[bcm] SquareView onPollerSyncStatus subscribe failed:', err);
        if (active) {
          setPollerSyncError((prev) =>
            prev ??
            `状态推送订阅失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`,
          );
        }
      });
    return () => {
      active = false;
      unlisten?.();
    };
  }, [bridge]);

  const [detailPost, setDetailPost] = useState<SquarePost | null>(
    () => initialContext?.detailPost ?? null,
  );
  const [comments, setComments] = useState<SquareComment[]>(
    () => initialContext?.comments ?? [],
  );
  const commentsRef = useRef<SquareComment[]>(comments);
  commentsRef.current = comments;
  const [commentPage, setCommentPage] = useState<number>(
    () => initialContext?.commentPage ?? 1,
  );
  const [hasMoreComments, setHasMoreComments] = useState<boolean>(
    () => initialContext?.hasMoreComments ?? false,
  );
  const [loadingComments, setLoadingComments] = useState<boolean>(false);
  const [commentsError, setCommentsError] = useState<string | null>(null);

  const [lightboxImages, setLightboxImages] = useState<string[] | null>(null);
  const [lightboxIdx, setLightboxIdx] = useState<number>(0);
  const [failedImgUrls, setFailedImgUrls] = useState<Record<string, boolean>>({});
  const proxyModeKey = useMemo(
    () => `${JSON.stringify(proxyMode ?? { kind: 'direct_first_auto' })}#${cacheEpoch}`,
    [proxyMode, cacheEpoch],
  );
  const prevProxyModeKeyRef = useRef(proxyModeKey);
  useEffect(() => {
    if (prevProxyModeKeyRef.current !== proxyModeKey) {
      prevProxyModeKeyRef.current = proxyModeKey;
      setFailedImgUrls({});
    }
  }, [proxyModeKey]);
  const lightboxDialogRef = useRef<HTMLDivElement | null>(null);
  const lightboxTriggerRef = useRef<HTMLElement | null>(null);
  const wasLightboxOpenRef = useRef<boolean>(false);
  const validLightboxImages = useMemo(
    () =>
      (lightboxImages ?? [])
        .map((u) => normalizeSquareImageUrl(u))
        .filter((u): u is string => Boolean(u)),
    [lightboxImages],
  );
  const lightboxCount = validLightboxImages.length;
  const safeLightboxIdx = lightboxCount > 0 ? Math.min(lightboxIdx, lightboxCount - 1) : 0;
  const activeLightboxSrc = lightboxCount > 0 ? validLightboxImages[safeLightboxIdx] : null;
  const lightboxOpen = Boolean(activeLightboxSrc);
  const onLightboxOpenChangeRef = useRef(onLightboxOpenChange);
  onLightboxOpenChangeRef.current = onLightboxOpenChange;

  useEffect(() => {
    onLightboxOpenChangeRef.current?.(lightboxOpen);
    return () => {
      onLightboxOpenChangeRef.current?.(false);
    };
  }, [lightboxOpen]);

  const prevCloseLightboxSeqRef = useRef(closeLightboxSeq ?? 0);
  useEffect(() => {
    const nextSeq = closeLightboxSeq ?? 0;
    if (nextSeq === prevCloseLightboxSeqRef.current) return;
    prevCloseLightboxSeqRef.current = nextSeq;
    lightboxTriggerRef.current = null;
    setLightboxImages(null);
  }, [closeLightboxSeq]);

  const [manualAuthorInput, setManualAuthorInput] = useState<string>('');
  const [manualNameInput, setManualNameInput] = useState<string>('');
  const [manualPhoneCall, setManualPhoneCall] = useState<boolean>(false);
  const [creatorStatusMsg, setCreatorStatusMsg] = useState<string | null>(null);
  const [creatorErrorMsg, setCreatorErrorMsg] = useState<string | null>(null);
  const [actionErrorMsg, setActionErrorMsg] = useState<string | null>(null);
  const [pendingBookmarkIds, setPendingBookmarkIds] = useState<Record<string, boolean>>({});
  const [pendingWatchKeys, setPendingWatchKeys] = useState<Record<string, boolean>>({});
  const [confirmUnwatchKey, setConfirmUnwatchKey] = useState<string | null>(null);
  const confirmUnwatchKeyRef = useRef<string | null>(confirmUnwatchKey);
  confirmUnwatchKeyRef.current = confirmUnwatchKey;
  const [addingManualCreator, setAddingManualCreator] = useState<boolean>(false);
  const pendingBookmarkRef = useRef<Set<string>>(new Set());
  const pendingWatchRef = useRef<Set<string>>(new Set());
  const watchedCreatorsSeqRef = useRef<number>(0);
  const bookmarkSeqRef = useRef<number>(0);
  const squareMountedRef = useRef<boolean>(true);

  useEffect(() => {
    squareMountedRef.current = true;
    return () => {
      squareMountedRef.current = false;
      watchedCreatorsSeqRef.current += 1;
      bookmarkSeqRef.current += 1;
    };
  }, []);

  const feedSeqRef = useRef<number>(0);
  const commentSeqRef = useRef<number>(0);
  const feedFetchedAtMsRef = useRef<number>(initialContext?.feedFetchedAtMs ?? 0);
  const initialFeedScrollY = initialContext?.feedScrollY ?? 0;
  const feedScrollYRef = useRef<number>(initialFeedScrollY);
  const pendingRestoreScrollYRef = useRef<number | null>(
    initialContext?.detailPost == null && initialFeedScrollY > 0 ? initialFeedScrollY : null,
  );
  const pendingDetailScrollResetRef = useRef<boolean>(initialContext?.detailPost != null);
  const detailPostRef = useRef<SquarePost | null>(detailPost);
  detailPostRef.current = detailPost;
  const commentsSectionRef = useRef<HTMLElement | null>(null);
  const detailBackBtnRef = useRef<HTMLButtonElement | null>(null);
  const postCardRefs = useRef<Record<string, HTMLElement | null>>({});
  const midColumnRef = useRef<HTMLElement | null>(null);
  const sidebarRemoveBtnRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const confirmUnwatchTriggerRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const confirmUnwatchCancelBtnRef = useRef<HTMLButtonElement | null>(null);
  const detailWatchBtnRef = useRef<HTMLButtonElement | null>(null);
  const pendingDetailWatchFocusRef = useRef(false);
  const prevConfirmUnwatchKeyRef = useRef<string | null>(null);
  const restoreUnwatchFocusKeyRef = useRef<string | null>(null);
  const manualAuthorInputRef = useRef<HTMLInputElement | null>(null);
  const pendingSidebarRemoveIdxRef = useRef<number | null>(null);
  const pendingDetailFocusRef = useRef<boolean>(false);
  const pendingRestorePostIdRef = useRef<string | null>(null);
  const onCachePostsRef = useRef(onCachePosts);
  onCachePostsRef.current = onCachePosts;
  const onContextChangeRef = useRef(onContextChange);
  onContextChangeRef.current = onContextChange;
  const contextSnapshotRef = useRef<SquareViewContext>({
    leftTab,
    selectedCoin,
    keywordFilter,
    selectedCreatorFilter,
    feedPosts,
    pageIndex,
    hasMoreFeed,
    feedFetchedAtMs: feedFetchedAtMsRef.current,
    detailPost,
    comments,
    commentPage,
    hasMoreComments,
    feedScrollY: feedScrollYRef.current,
  });
  contextSnapshotRef.current = {
    leftTab,
    selectedCoin,
    keywordFilter,
    selectedCreatorFilter,
    feedPosts,
    pageIndex,
    hasMoreFeed,
    feedFetchedAtMs: feedFetchedAtMsRef.current,
    detailPost,
    comments,
    commentPage,
    hasMoreComments,
    feedScrollY: feedScrollYRef.current,
  };
  const prevFeedKeyRef = useRef<string>(
    `${leftTab}:${leftTab === 'discover' || leftTab === 'news' ? selectedCoin : ''}`,
  );
  const initialContextFeedKey = `${initialContext?.leftTab ?? 'discover'}:${(initialContext?.leftTab ?? 'discover') === 'discover' || initialContext?.leftTab === 'news' ? (initialContext?.selectedCoin ?? '全部') : ''}`;
  const hasFreshPage1Context = Boolean(
    initialContext?.feedPosts &&
      initialContext.feedPosts.length > 0 &&
      initialContext.feedFetchedAtMs &&
      Date.now() - initialContext.feedFetchedAtMs < SQUARE_FEED_CACHE_TTL_MS,
  );
  const hasPaginatedContext = Boolean(
    initialContext?.pageIndex &&
      initialContext.pageIndex > 1 &&
      initialContext.feedPosts &&
      initialContext.feedPosts.length > 0 &&
      initialContext.feedFetchedAtMs,
  );
  const restoredSkipKeyRef = useRef<string | null>(
    hasPaginatedContext || hasFreshPage1Context ? initialContextFeedKey : null,
  );
  const prevCacheEpochRef = useRef<number>(cacheEpoch);

  useEffect(() => {
    onContextChangeRef.current?.(contextSnapshotRef.current);
  }, [
    leftTab,
    selectedCoin,
    keywordFilter,
    selectedCreatorFilter,
    feedPosts,
    pageIndex,
    hasMoreFeed,
    detailPost,
    comments,
    commentPage,
    hasMoreComments,
  ]);

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const handleScroll = () => {
      if (detailPostRef.current !== null || pendingRestoreScrollYRef.current !== null) return;
      feedScrollYRef.current = getWindowScrollTop();
    };
    window.addEventListener('scroll', handleScroll, { passive: true });
    return () => window.removeEventListener('scroll', handleScroll);
  }, []);

  // Capture feed scroll in layout cleanup before parent App's section effect resets window scroll.
  useLayoutEffect(() => {
    return () => {
      feedSeqRef.current += 1;
      commentSeqRef.current += 1;
      if (detailPostRef.current === null && pendingRestoreScrollYRef.current === null) {
        feedScrollYRef.current = getWindowScrollTop();
      }
      contextSnapshotRef.current = {
        ...contextSnapshotRef.current,
        feedScrollY: feedScrollYRef.current,
      };
      onContextChangeRef.current?.(contextSnapshotRef.current);
    };
  }, []);

  useEffect(() => {
    if (!lightboxOpen) {
      if (wasLightboxOpenRef.current) {
        wasLightboxOpenRef.current = false;
        const trigger = lightboxTriggerRef.current;
        lightboxTriggerRef.current = null;
        const restoreTarget = trigger?.isConnected ? trigger : midColumnRef.current;
        if (restoreTarget) {
          if (restoreTarget.closest('[inert]')) {
            requestAnimationFrame(() => {
              if (restoreTarget.isConnected && !restoreTarget.closest('[inert]')) {
                restoreTarget.focus({ preventScroll: true });
              }
            });
          } else {
            restoreTarget.focus({ preventScroll: true });
          }
        }
      }
      return;
    }

    wasLightboxOpenRef.current = true;
    if (!lightboxTriggerRef.current && document.activeElement instanceof HTMLElement) {
      lightboxTriggerRef.current = document.activeElement;
    }
    lightboxDialogRef.current?.focus();

    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === 'Tab' && lightboxDialogRef.current) {
        const toastEls = Array.from(document.querySelectorAll<HTMLElement>('.bn-signal-toast'));
        trapFocusKeyDown(ev, lightboxDialogRef.current, toastEls);
        return;
      }
      if (isImeComposing(ev)) return;
      if (ev.key === 'Escape') {
        if (isKeyboardEventInsideSelector(ev, '.bn-signal-toast')) {
          return;
        }
        ev.preventDefault();
        ev.stopPropagation();
        ev.stopImmediatePropagation?.();
        setLightboxImages(null);
      } else if (!hasModifierKey(ev) && ev.key === 'ArrowLeft' && lightboxCount > 1) {
        ev.preventDefault();
        setLightboxIdx((i) => (i - 1 + lightboxCount) % lightboxCount);
      } else if (!hasModifierKey(ev) && ev.key === 'ArrowRight' && lightboxCount > 1) {
        ev.preventDefault();
        setLightboxIdx((i) => (i + 1) % lightboxCount);
      }
    };

    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [lightboxOpen, lightboxCount]);

  const keywordFilterInputRef = useRef<HTMLInputElement | null>(null);
  const mobileKeywordFilterInputRef = useRef<HTMLInputElement | null>(null);
  const lightboxOpenRef = useRef(lightboxOpen);
  lightboxOpenRef.current = lightboxOpen;
  const mobileFiltersOpenRef = useRef(mobileFiltersOpen);
  mobileFiltersOpenRef.current = mobileFiltersOpen;

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onCaptureEscape = (ev: KeyboardEvent) => {
      if (
        ev.defaultPrevented ||
        isImeComposing(ev) ||
        lightboxOpenRef.current ||
        hasBlockingOverlayOpen() ||
        hasOpenHelpTip() ||
        isKeyboardEventInsideSelector(ev, '.bn-signal-toast')
      ) {
        return;
      }
      const isEscape = ev.key === 'Escape' && !hasModifierKey(ev);
      const isAltBack =
        ev.key === 'ArrowLeft' && ev.altKey && !ev.ctrlKey && !ev.metaKey && !ev.shiftKey;
      if (isEscape && mobileFiltersOpenRef.current) {
        ev.preventDefault();
        ev.stopPropagation();
        ev.stopImmediatePropagation?.();
        setMobileFiltersOpen(false);
        mobileFilterBtnRef.current?.focus();
        return;
      }
      if (isEscape && confirmUnwatchKeyRef.current !== null) {
        ev.preventDefault();
        ev.stopPropagation();
        ev.stopImmediatePropagation?.();
        if (pendingWatchRef.current.size === 0) {
          restoreUnwatchFocusKeyRef.current = confirmUnwatchKeyRef.current;
          setConfirmUnwatchKey(null);
        }
        return;
      }
      if (
        (isEscape || isAltBack) &&
        detailPostRef.current !== null &&
        !isEditableKeyboardTarget(ev.target as Element | null)
      ) {
        ev.preventDefault();
        ev.stopPropagation();
        ev.stopImmediatePropagation?.();
        closePostDetail();
      }
    };
    const onKeyDown = (ev: KeyboardEvent) => {
      if (
        ev.defaultPrevented ||
        isImeComposing(ev) ||
        lightboxOpenRef.current ||
        hasBlockingOverlayOpen()
      ) {
        return;
      }
      tryFocusSearchInput(ev, [
        keywordFilterInputRef.current,
        mobileKeywordFilterInputRef.current,
      ]);
    };
    window.addEventListener('keydown', onCaptureEscape, true);
    window.addEventListener('keydown', onKeyDown);
    return () => {
      window.removeEventListener('keydown', onCaptureEscape, true);
      window.removeEventListener('keydown', onKeyDown);
    };
  }, []);

  const loadFeed = useCallback(
    async (
      tab: SquareFeedTab,
      page: number,
      coin: string,
      append: boolean,
      force = false,
    ) => {
      const reqId = ++feedSeqRef.current;
      setLoadingFeed(true);
      setFeedError(null);
      try {
        const query = {
          tab,
          page_index: page,
          page_size: tab === 'News' && coin !== '全部' ? 40 : 12,
          coin: tab === 'Discover' && coin !== '全部' ? coin : null,
        };
        const res = force
          ? await bridge.querySquareFeed(query, true)
          : await bridge.querySquareFeed(query);
        if (reqId !== feedSeqRef.current) return;
        feedFetchedAtMsRef.current = Date.now();
        setPageIndex(res.resolved_page_index ?? page);
        if (!append && tab === 'Discover' && coin === '全部' && res.posts.length > 0) {
          onCachePostsRef.current?.(res.posts);
        }
        const prevSeenIds = append ? new Set(feedPostsRef.current.map((p) => p.id)) : null;
        const addedNewCount = prevSeenIds
          ? res.posts.filter((p) => !prevSeenIds.has(p.id)).length
          : res.posts.length;
        setFeedPosts((prev) => {
          if (!append) return res.posts.slice(0, MAX_SQUARE_FEED_POSTS);
          const seen = new Set(prev.map((p) => p.id));
          return [...prev, ...res.posts.filter((p) => !seen.has(p.id))].slice(
            0,
            MAX_SQUARE_FEED_POSTS,
          );
        });
        setHasMoreFeed(res.has_more && (!append || (res.posts.length > 0 && addedNewCount > 0)));
      } catch (err) {
        if (reqId !== feedSeqRef.current) return;
        setFeedError(formatUserErrorZh(err, { proxyMode: proxyModeRef.current }));
      } finally {
        if (reqId === feedSeqRef.current) {
          setLoadingFeed(false);
        }
      }
    },
    [bridge],
  );

  const refreshWatchedFeed = useCallback(async () => {
    const reqId = ++feedSeqRef.current;
    setLoadingFeed(true);
    setFeedError(null);
    try {
      const [cachedRes, freshRes] = await Promise.allSettled([
        bridge.listCachedSquarePosts ? bridge.listCachedSquarePosts(100) : Promise.resolve([]),
        bridge.querySquareFeed(
          { tab: 'Discover', page_index: 1, page_size: 20, coin: null },
          true,
        ),
      ]);
      if (reqId !== feedSeqRef.current) return;
      const merged = new Map<string, SquarePost>();
      if (freshRes.status === 'fulfilled') {
        for (const p of freshRes.value.posts) {
          if (!merged.has(p.id)) merged.set(p.id, p);
        }
      }
      if (cachedRes.status === 'fulfilled') {
        for (const p of cachedRes.value) {
          if (!merged.has(p.id)) merged.set(p.id, p);
        }
      }
      if (freshRes.status === 'rejected' && cachedRes.status === 'rejected') {
        throw freshRes.reason;
      }
      if (freshRes.status === 'rejected' && merged.size === 0) {
        throw freshRes.reason;
      }
      const nextPosts = Array.from(merged.values()).slice(0, MAX_SQUARE_FEED_POSTS);
      if (nextPosts.length > 0) {
        onCachePostsRef.current?.(nextPosts);
        setWatchedRefreshedPosts(nextPosts);
      }
      if (freshRes.status === 'rejected') {
        setFeedError(formatUserErrorZh(freshRes.reason, { proxyMode: proxyModeRef.current }));
      }
    } catch (err) {
      if (reqId !== feedSeqRef.current) return;
      setFeedError(formatUserErrorZh(err, { proxyMode: proxyModeRef.current }));
    } finally {
      if (reqId === feedSeqRef.current) {
        setLoadingFeed(false);
      }
    }
  }, [bridge]);

  const refreshActiveFeed = useCallback(() => {
    restoredSkipKeyRef.current = null;
    if (leftTab === 'watched') {
      void refreshWatchedFeed();
      return;
    }
    void loadFeed(
      leftTab === 'news' ? 'News' : 'Discover',
      1,
      selectedCoin,
      false,
      true,
    );
  }, [leftTab, selectedCoin, loadFeed, refreshWatchedFeed]);

  useEffect(() => {
    const prevKey = prevFeedKeyRef.current;
    const nextKey = `${leftTab}:${leftTab === 'discover' || leftTab === 'news' ? selectedCoin : ''}`;
    const tabOrCoinChanged = prevKey !== nextKey;
    prevFeedKeyRef.current = nextKey;
    if (tabOrCoinChanged) {
      if (
        (prevKey.startsWith('discover:') || prevKey.startsWith('news:')) &&
        feedPostsRef.current.length > 0
      ) {
        setLruMapEntry(
          tabFeedSnapshotRef.current,
          prevKey,
          {
            posts: feedPostsRef.current,
            pageIndex: pageIndexRef.current,
            hasMoreFeed: hasMoreFeedRef.current,
            feedFetchedAtMs: feedFetchedAtMsRef.current,
          },
          MAX_SQUARE_TAB_SNAPSHOTS,
        );
      }
      restoredSkipKeyRef.current = null;
      feedFetchedAtMsRef.current = 0;
    } else if (restoredSkipKeyRef.current === nextKey) {
      return;
    }

    if (leftTab === 'discover' || leftTab === 'news') {
      if (tabOrCoinChanged) {
        const saved = getLruMapEntry(tabFeedSnapshotRef.current, nextKey);
        if (saved && saved.pageIndex > 1 && saved.posts.length > 0) {
          feedSeqRef.current += 1;
          feedFetchedAtMsRef.current = saved.feedFetchedAtMs;
          contextSnapshotRef.current = {
            ...contextSnapshotRef.current,
            feedFetchedAtMs: saved.feedFetchedAtMs,
            feedPosts: saved.posts,
            pageIndex: saved.pageIndex,
            hasMoreFeed: saved.hasMoreFeed,
          };
          onContextChangeRef.current?.(contextSnapshotRef.current);
          setFeedPosts(saved.posts);
          setPageIndex(saved.pageIndex);
          setHasMoreFeed(saved.hasMoreFeed);
          setFeedError(null);
          setLoadingFeed(false);
          return;
        }
        setFeedPosts([]);
        setPageIndex(1);
        setHasMoreFeed(false);
      }
      void loadFeed(leftTab === 'news' ? 'News' : 'Discover', 1, selectedCoin, false);
    } else {
      feedSeqRef.current += 1;
      setFeedError(null);
      setLoadingFeed(false);
    }
  }, [leftTab, selectedCoin, loadFeed]);

  const loadComments = useCallback(
    async (postId: string, page: number, append: boolean) => {
      const reqId = ++commentSeqRef.current;
      setLoadingComments(true);
      setCommentsError(null);
      try {
        const res = await bridge.getSquareComments(postId, page, 20);
        if (reqId !== commentSeqRef.current) return;
        setCommentPage(res.page_index);
        const prevCommentIds = append ? new Set(commentsRef.current.map((c) => c.comment_id)) : null;
        const addedCommentCount = prevCommentIds
          ? res.comments.filter((c) => !prevCommentIds.has(c.comment_id)).length
          : res.comments.length;
        setComments((prev) => {
          if (!append) return res.comments.slice(0, MAX_SQUARE_COMMENTS);
          const seen = new Set(prev.map((c) => c.comment_id));
          return [...prev, ...res.comments.filter((c) => !seen.has(c.comment_id))].slice(
            0,
            MAX_SQUARE_COMMENTS,
          );
        });
        setHasMoreComments(
          res.has_more && (!append || (res.comments.length > 0 && addedCommentCount > 0)),
        );
      } catch (err) {
        if (reqId !== commentSeqRef.current) return;
        setCommentsError(formatUserErrorZh(err, { proxyMode: proxyModeRef.current }));
      } finally {
        if (reqId === commentSeqRef.current) {
          setLoadingComments(false);
        }
      }
    },
    [bridge],
  );

  useEffect(() => {
    if (prevCacheEpochRef.current === cacheEpoch) return;
    prevCacheEpochRef.current = cacheEpoch;
    tabFeedSnapshotRef.current.clear();
    setWatchedRefreshedPosts([]);
    feedFetchedAtMsRef.current = 0;
    restoredSkipKeyRef.current = null;
    contextSnapshotRef.current = {
      ...contextSnapshotRef.current,
      feedFetchedAtMs: 0,
      pageIndex: 1,
      hasMoreFeed: false,
    };
    setPageIndex(1);
    setHasMoreFeed(false);
    setFeedError(null);
    setCommentsError(null);
    if (leftTab === 'discover' || leftTab === 'news') {
      void loadFeed(leftTab === 'news' ? 'News' : 'Discover', 1, selectedCoin, false, true);
    }
    if (detailPostRef.current) {
      void loadComments(detailPostRef.current.id, 1, false);
    }
  }, [cacheEpoch, leftTab, selectedCoin, loadFeed, loadComments]);

  const openPostDetail = (post: SquarePost) => {
    if (detailPost?.id === post.id) {
      commentsSectionRef.current?.scrollIntoView?.({ block: 'start' });
      return;
    }
    if (detailPost === null) {
      feedScrollYRef.current = getWindowScrollTop();
    }
    pendingRestoreScrollYRef.current = null;
    pendingDetailScrollResetRef.current = true;
    pendingRestorePostIdRef.current = null;
    pendingDetailFocusRef.current = true;
    setDetailPost(post);
    setComments([]);
    setCommentPage(1);
    setHasMoreComments(false);
    void loadComments(post.id, 1, false);
  };

  const closePostDetail = useCallback((restoreFocus = false) => {
    commentSeqRef.current += 1;
    setLoadingComments(false);
    setCommentsError(null);
    setComments([]);
    setCommentPage(1);
    setHasMoreComments(false);
    pendingDetailScrollResetRef.current = false;
    pendingRestoreScrollYRef.current = feedScrollYRef.current;
    feedScrollYRef.current = 0;
    pendingDetailFocusRef.current = false;
    pendingRestorePostIdRef.current =
      restoreFocus && detailPostRef.current ? detailPostRef.current.id : null;
    setDetailPost(null);
  }, []);

  const prevResetSeqRef = useRef(resetToFeedSeq ?? 0);
  useEffect(() => {
    const nextSeq = resetToFeedSeq ?? 0;
    if (nextSeq === prevResetSeqRef.current) return;
    prevResetSeqRef.current = nextSeq;
    lightboxTriggerRef.current = null;
    setLightboxImages(null);
    if (detailPostRef.current !== null) {
      closePostDetail(false);
    } else {
      resetWindowScrollTop();
    }
  }, [resetToFeedSeq, closePostDetail]);

  useEffect(() => {
    if (detailPost && pendingDetailFocusRef.current) {
      pendingDetailFocusRef.current = false;
      detailBackBtnRef.current?.focus({ preventScroll: true });
      return;
    }
    if (!detailPost && pendingRestorePostIdRef.current) {
      const targetPostId = pendingRestorePostIdRef.current;
      pendingRestorePostIdRef.current = null;
      const targetCard = postCardRefs.current[targetPostId];
      if (targetCard?.isConnected) {
        targetCard.focus({ preventScroll: true });
      } else {
        midColumnRef.current?.focus({ preventScroll: true });
      }
    }
  }, [detailPost]);

  const navigateFeedList = (nextTab: SquareLeftTab, nextCoin?: string) => {
    const wasInDetail = detailPost !== null;
    if (wasInDetail) {
      commentSeqRef.current += 1;
      setLoadingComments(false);
      setCommentsError(null);
      setComments([]);
      setCommentPage(1);
      setHasMoreComments(false);
    }
    pendingDetailScrollResetRef.current = false;
    pendingRestoreScrollYRef.current = null;
    pendingDetailFocusRef.current = false;
    pendingRestorePostIdRef.current = null;
    feedScrollYRef.current = 0;
    setDetailPost(null);
    setMobileFiltersOpen(false);
    if (nextCoin !== undefined) {
      setSelectedCoin(nextCoin);
    }
    setLeftTab(nextTab);
    if (wasInDetail) {
      resetWindowScrollTop();
    }
  };

  useLayoutEffect(() => {
    if (detailPost !== null) {
      if (!pendingDetailScrollResetRef.current) return;
      pendingDetailScrollResetRef.current = false;
      resetWindowScrollTop();
      return;
    }
    const savedY = pendingRestoreScrollYRef.current;
    if (savedY === null) return;
    pendingRestoreScrollYRef.current = null;
    feedScrollYRef.current = savedY;
    contextSnapshotRef.current = {
      ...contextSnapshotRef.current,
      feedScrollY: savedY,
    };
    setWindowScrollTop(savedY);
  }, [detailPost]);

  const bookmarkedIds = useMemo(() => new Set(bookmarks.map((b) => b.id)), [bookmarks]);

  const handleToggleBookmark = async (post: SquarePost) => {
    if (pendingBookmarkRef.current.has(post.id)) return;
    pendingBookmarkRef.current.add(post.id);
    setPendingBookmarkIds((prev) => ({ ...prev, [post.id]: true }));
    setActionErrorMsg(null);
    const seq = ++bookmarkSeqRef.current;
    try {
      const next = await bridge.toggleSquareBookmark(post);
      if (!squareMountedRef.current || seq !== bookmarkSeqRef.current) return;
      onRefreshBookmarks(next);
    } catch (err) {
      if (!squareMountedRef.current) return;
      setActionErrorMsg(`书签操作失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`);
    } finally {
      pendingBookmarkRef.current.delete(post.id);
      if (squareMountedRef.current) {
        setPendingBookmarkIds((prev) => {
          const next = { ...prev };
          delete next[post.id];
          return next;
        });
      }
    }
  };

  const DEFAULT_VISIBLE_POST_WINDOW = 36;
  const DEFAULT_COMMENT_WINDOW = 40;
  const [postRenderLimit, setPostRenderLimit] = useState<number>(DEFAULT_VISIBLE_POST_WINDOW);
  const [commentRenderLimit, setCommentRenderLimit] = useState<number>(DEFAULT_COMMENT_WINDOW);

  const watchedCreatorIndex = useMemo(() => {
    const byCid = new Map<string, WatchedSquareCreatorRecord>();
    const byUsername = new Map<string, WatchedSquareCreatorRecord>();
    const byAuthorName = new Map<string, WatchedSquareCreatorRecord>();
    const byAuthorId = new Map<string, WatchedSquareCreatorRecord>();
    for (const c of watchedCreators) {
      const aid = c.author_id.trim();
      if (aid) {
        byAuthorId.set(aid, c);
        const lower = aid.toLowerCase();
        if (!byCid.has(lower)) byCid.set(lower, c);
      }
      const uname = c.username.trim().toLowerCase();
      if (uname && !byUsername.has(uname)) byUsername.set(uname, c);
      const aname = c.author_name.trim().toLowerCase();
      if (aname && !byAuthorName.has(aname)) byAuthorName.set(aname, c);
    }
    return { byCid, byUsername, byAuthorName, byAuthorId };
  }, [watchedCreators]);

  const findWatchedCreatorForPost = useCallback(
    (post: SquarePost): WatchedSquareCreatorRecord | undefined => {
      const postAid = post.author_id.toLowerCase();
      const postUname = post.username.toLowerCase();
      const postAname = post.author_name.toLowerCase();
      return (
        (postAid ? watchedCreatorIndex.byCid.get(postAid) : undefined) ??
        (postUname ? watchedCreatorIndex.byCid.get(postUname) : undefined) ??
        (postAname ? watchedCreatorIndex.byCid.get(postAname) : undefined) ??
        (postUname ? watchedCreatorIndex.byUsername.get(postUname) : undefined) ??
        (postAname ? watchedCreatorIndex.byAuthorName.get(postAname) : undefined)
      );
    },
    [watchedCreatorIndex],
  );

  const isPostAuthorWatched = useCallback(
    (post: SquarePost) => Boolean(findWatchedCreatorForPost(post)),
    [findWatchedCreatorForPost],
  );

  const getPostWatchLockKey = (post: SquarePost) => post.author_id || post.username;

  const handleToggleWatchFromPost = async (post: SquarePost, fromDetailHeader = false) => {
    const existing = findWatchedCreatorForPost(post);
    const lockKey = existing?.author_id ?? getPostWatchLockKey(post);
    if (pendingWatchRef.current.has(lockKey)) return;
    pendingWatchRef.current.add(lockKey);
    setPendingWatchKeys((prev) => ({ ...prev, [lockKey]: true }));
    setActionErrorMsg(null);
    const seq = ++watchedCreatorsSeqRef.current;
    let succeeded = false;
    try {
      if (existing) {
        const next = await bridge.removeWatchedSquareCreator(existing.author_id);
        if (!squareMountedRef.current || seq !== watchedCreatorsSeqRef.current) return;
        succeeded = true;
        if (fromDetailHeader) {
          pendingDetailWatchFocusRef.current = true;
        }
        onRefreshWatchedCreators(next);
        return;
      }
      const next = await bridge.upsertWatchedSquareCreator({
        author_id: post.author_id,
        username: post.username,
        author_name: post.author_name,
        avatar_url: post.author_avatar,
        alerts_enabled: true,
        phone_call_enabled: false,
        last_seen_post_id: post.id,
        last_seen_post_ts: post.published_at_sec,
        added_at_ms: Date.now(),
      });
      if (!squareMountedRef.current || seq !== watchedCreatorsSeqRef.current) return;
      succeeded = true;
      onRefreshWatchedCreators(next);
    } catch (err) {
      if (!squareMountedRef.current) return;
      pendingDetailWatchFocusRef.current = false;
      setActionErrorMsg(`监控博主操作失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`);
    } finally {
      pendingWatchRef.current.delete(lockKey);
      if (squareMountedRef.current) {
        setPendingWatchKeys((prev) => {
          const next = { ...prev };
          delete next[lockKey];
          return next;
        });
        if (existing) {
          if (!succeeded && confirmUnwatchKeyRef.current) {
            restoreUnwatchFocusKeyRef.current = confirmUnwatchKeyRef.current;
          }
          setConfirmUnwatchKey(null);
        }
      }
    }
  };

  const handleAddManualCreator = async (e: React.FormEvent) => {
    e.preventDefault();
    let cleanedInput = stripControlChars(manualAuthorInput).trim();
    const squareProfileMatch = cleanedInput.match(
      /binance\.(?:com|info)(?:\/[^/?#\s]+)*\/square\/profile\/([^/?#\s]+)/i,
    );
    const isBinanceUrl =
      /^https?:\/\//i.test(cleanedInput) || /binance\.(?:com|info)/i.test(cleanedInput);
    if (squareProfileMatch?.[1]) {
      cleanedInput = squareProfileMatch[1];
    } else if (isBinanceUrl) {
      setCreatorStatusMsg(null);
      setCreatorErrorMsg(
        '未能从链接中识别到博主主页路径（需包含 /square/profile/博主ID），请核对链接或直接输入作者 ID / @用户名',
      );
      return;
    }
    const rawId = cleanedInput.replace(/^@+/, '').trim();
    const rawName =
      stripControlChars(manualNameInput).trim().slice(0, SQUARE_AUTHOR_INPUT_MAX_LEN) || rawId;
    if (!rawId) {
      if (isBinanceUrl) {
        setCreatorStatusMsg(null);
        setCreatorErrorMsg('未能从链接中提取到有效的博主 ID，请核对链接后重试');
      } else {
        setCreatorErrorMsg(null);
        setCreatorStatusMsg('请输入广场作者 ID 或 @用户名');
      }
      return;
    }
    if (/\s/.test(rawId)) {
      setCreatorStatusMsg(null);
      setCreatorErrorMsg('作者 ID 或 @用户名不可包含空格，请核对后重试');
      return;
    }
    if (new TextEncoder().encode(rawId).length > SQUARE_AUTHOR_INPUT_MAX_LEN) {
      setCreatorStatusMsg(null);
      setCreatorErrorMsg(`作者 ID 长度不得超过 ${SQUARE_AUTHOR_INPUT_MAX_LEN} 个字符，请检查输入后重试`);
      return;
    }
    if (pendingWatchRef.current.has(rawId) || pendingWatchRef.current.has('__manual_add__')) return;
    pendingWatchRef.current.add(rawId);
    pendingWatchRef.current.add('__manual_add__');
    setPendingWatchKeys((prev) => ({ ...prev, [rawId]: true }));
    setAddingManualCreator(true);
    setCreatorErrorMsg(null);
    setCreatorStatusMsg(null);
    const seq = ++watchedCreatorsSeqRef.current;
    try {
      const next = await bridge.upsertWatchedSquareCreator({
        author_id: rawId,
        username: rawId,
        author_name: rawName,
        avatar_url: null,
        alerts_enabled: true,
        phone_call_enabled: manualPhoneCall,
        last_seen_post_id: null,
        last_seen_post_ts: null,
        added_at_ms: Date.now(),
      });
      if (!squareMountedRef.current || seq !== watchedCreatorsSeqRef.current) return;
      onRefreshWatchedCreators(next);
      setManualAuthorInput('');
      setManualNameInput('');
      setCreatorStatusMsg(
        popupEnabled
          ? `已加入监控：${rawName}（新帖将自动弹窗提醒）`
          : `已加入监控：${rawName}（桌面弹窗当前未开启，新帖暂仅写入列表，开启后可自动弹窗）`,
      );
    } catch (err) {
      if (!squareMountedRef.current) return;
      setCreatorErrorMsg(`添加监控博主失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`);
    } finally {
      pendingWatchRef.current.delete(rawId);
      pendingWatchRef.current.delete('__manual_add__');
      if (squareMountedRef.current) {
        setAddingManualCreator(false);
        setPendingWatchKeys((prev) => {
          const next = { ...prev };
          delete next[rawId];
          return next;
        });
      }
    }
  };

  const handleSidebarCreatorMutation = async (
    authorId: string,
    op: () => Promise<WatchedSquareCreatorRecord[]>,
    removeIdx?: number,
  ) => {
    if (pendingWatchRef.current.has(authorId)) return;
    pendingWatchRef.current.add(authorId);
    setPendingWatchKeys((prev) => ({ ...prev, [authorId]: true }));
    setCreatorErrorMsg(null);
    const seq = ++watchedCreatorsSeqRef.current;
    if (removeIdx !== undefined) {
      pendingSidebarRemoveIdxRef.current = removeIdx;
    }
    let succeeded = false;
    try {
      const next = await op();
      if (!squareMountedRef.current || seq !== watchedCreatorsSeqRef.current) {
        if (removeIdx !== undefined) pendingSidebarRemoveIdxRef.current = null;
        return;
      }
      succeeded = true;
      onRefreshWatchedCreators(next);
    } catch (err) {
      if (!squareMountedRef.current) return;
      pendingSidebarRemoveIdxRef.current = null;
      setCreatorErrorMsg(`更新监控设置失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`);
    } finally {
      pendingWatchRef.current.delete(authorId);
      if (squareMountedRef.current) {
        setPendingWatchKeys((prev) => {
          const next = { ...prev };
          delete next[authorId];
          return next;
        });
        if (removeIdx !== undefined) {
          if (!succeeded && confirmUnwatchKeyRef.current) {
            restoreUnwatchFocusKeyRef.current = confirmUnwatchKeyRef.current;
          }
          setConfirmUnwatchKey(null);
        }
      }
    }
  };

  useEffect(() => {
    const prevKey = prevConfirmUnwatchKeyRef.current;
    if (confirmUnwatchKey && confirmUnwatchKey !== prevKey) {
      confirmUnwatchCancelBtnRef.current?.focus({ preventScroll: true });
    } else if (!confirmUnwatchKey && restoreUnwatchFocusKeyRef.current) {
      const targetKey = restoreUnwatchFocusKeyRef.current;
      restoreUnwatchFocusKeyRef.current = null;
      const trigger = confirmUnwatchTriggerRefs.current[targetKey];
      if (trigger?.isConnected) {
        trigger.focus({ preventScroll: true });
      }
    }
    prevConfirmUnwatchKeyRef.current = confirmUnwatchKey;
  }, [confirmUnwatchKey]);

  useEffect(() => {
    if (pendingDetailWatchFocusRef.current && detailPost && !isPostAuthorWatched(detailPost)) {
      pendingDetailWatchFocusRef.current = false;
      detailWatchBtnRef.current?.focus({ preventScroll: true });
    }
  }, [watchedCreators, detailPost, isPostAuthorWatched]);

  useEffect(() => {
    restoreUnwatchFocusKeyRef.current = null;
    setConfirmUnwatchKey(null);
  }, [detailPost?.id, leftTab, selectedCoin, selectedCreatorFilter]);

  const renderConfirmUnwatchButtons = (options: {
    confirmKey: string;
    confirmLabel: string;
    confirmAriaLabel: string;
    cancelAriaLabel: string;
    pending: boolean;
    compact?: boolean;
    stopPropagation?: boolean;
    onConfirm: () => void;
  }) => {
    const {
      confirmKey,
      confirmLabel,
      confirmAriaLabel,
      cancelAriaLabel,
      pending,
      compact = true,
      stopPropagation = false,
      onConfirm,
    } = options;
    const btnClass = compact ? 'bn-tiny-btn' : 'bn-btn-gray';
    const btnHeight = compact ? 24 : 30;
    return (
      <span
        style={{ display: 'inline-flex', gap: 4, alignItems: 'center', flexShrink: 0 }}
        onClick={stopPropagation ? (ev) => ev.stopPropagation() : undefined}
        onKeyDown={(ev) => {
          if (pending || isImeComposing(ev)) return;
          if (ev.key === 'Escape') {
            ev.preventDefault();
            ev.stopPropagation();
            ev.nativeEvent?.stopImmediatePropagation?.();
            restoreUnwatchFocusKeyRef.current = confirmKey;
            setConfirmUnwatchKey(null);
          }
        }}
      >
        <button
          type="button"
          className={btnClass}
          aria-label={confirmAriaLabel}
          disabled={pending}
          style={{
            height: btnHeight,
            fontSize: 11,
            fontWeight: 700,
            ...(pending ? {} : { color: 'var(--color-Sell)', borderColor: 'var(--color-Sell)' }),
          }}
          onClick={(ev) => {
            if (stopPropagation) ev.stopPropagation();
            restoreUnwatchFocusKeyRef.current = null;
            onConfirm();
          }}
        >
          {pending ? '移除中...' : confirmLabel}
        </button>
        <button
          ref={confirmUnwatchCancelBtnRef}
          type="button"
          className={btnClass}
          aria-label={cancelAriaLabel}
          disabled={pending}
          style={{ height: btnHeight, fontSize: 11 }}
          onClick={(ev) => {
            if (stopPropagation) ev.stopPropagation();
            restoreUnwatchFocusKeyRef.current = confirmKey;
            setConfirmUnwatchKey(null);
          }}
        >
          取消
        </button>
      </span>
    );
  };

  useEffect(() => {
    const idx = pendingSidebarRemoveIdxRef.current;
    if (idx === null) return;
    pendingSidebarRemoveIdxRef.current = null;
    if (watchedCreators.length > 0) {
      const targetId = watchedCreators[Math.min(idx, watchedCreators.length - 1)].author_id;
      const btn = sidebarRemoveBtnRefs.current[targetId];
      if (btn?.isConnected) {
        btn.focus({ preventScroll: true });
        return;
      }
    }
    manualAuthorInputRef.current?.focus({ preventScroll: true });
  }, [watchedCreators]);

  const visiblePosts = useMemo(() => {
    const activeCoin = selectedCoin !== '全部' ? selectedCoin : null;
    let base: SquarePost[] = [];
    if (leftTab === 'bookmarks') {
      base = activeCoin ? bookmarks.filter((p) => postMatchesSquareCoin(p, activeCoin)) : bookmarks;
    } else if (leftTab === 'watched') {
      const merged = new Map<string, SquarePost>();
      for (const p of [...liveNewPosts, ...watchedRefreshedPosts, ...feedPosts, ...cachedPosts]) {
        if (!merged.has(p.id)) merged.set(p.id, p);
      }
      base = Array.from(merged.values())
        .filter((p) => {
          if (activeCoin && !postMatchesSquareCoin(p, activeCoin)) return false;
          if (selectedCreatorFilter) {
            const target = watchedCreatorIndex.byAuthorId.get(selectedCreatorFilter);
            if (target) return matchesCreatorRecord(p, target);
          }
          return Boolean(findWatchedCreatorForPost(p));
        })
        .sort((a, b) => b.published_at_sec - a.published_at_sec);
    } else {
      const merged = new Map<string, SquarePost>();
      const includeCached =
        leftTab === 'discover' && (activeCoin !== null || feedPosts.length === 0);
      const sourcePosts = includeCached ? [...feedPosts, ...cachedPosts] : feedPosts;
      for (const p of [...(leftTab === 'discover' ? liveNewPosts : []), ...sourcePosts]) {
        if (activeCoin && !postMatchesSquareCoin(p, activeCoin)) continue;
        if (!merged.has(p.id)) merged.set(p.id, p);
      }
      base = Array.from(merged.values());
    }

    const q = debouncedKeyword.trim().toLowerCase();
    if (!q) return base;
    return base.filter((p) => getSquarePostSearchText(p).includes(q));
  }, [
    leftTab,
    bookmarks,
    liveNewPosts,
    watchedRefreshedPosts,
    feedPosts,
    cachedPosts,
    selectedCoin,
    watchedCreatorIndex,
    findWatchedCreatorForPost,
    selectedCreatorFilter,
    debouncedKeyword,
  ]);

  useEffect(() => {
    setPostRenderLimit(DEFAULT_VISIBLE_POST_WINDOW);
  }, [leftTab, selectedCoin, selectedCreatorFilter, debouncedKeyword]);

  useEffect(() => {
    setCommentRenderLimit(DEFAULT_COMMENT_WINDOW);
  }, [detailPost?.id]);

  const renderedPosts = useMemo(
    () => visiblePosts.slice(0, postRenderLimit),
    [visiblePosts, postRenderLimit],
  );
  const renderedComments = useMemo(
    () => comments.slice(0, commentRenderLimit),
    [comments, commentRenderLimit],
  );

  const postPreviewById = useMemo(() => {
    const map = new Map<
      string,
      { segments: SquareTextSegment[]; truncated: boolean; formattedTitle: string }
    >();
    for (const post of renderedPosts) {
      map.set(post.id, getSquarePostPreview(post));
    }
    return map;
  }, [renderedPosts]);

  const discoveredAuthors = useMemo(() => {
    const map = new Map<string, SquarePost>();
    for (const p of [...liveNewPosts, ...feedPosts, ...cachedPosts]) {
      if (!map.has(p.author_id)) {
        map.set(p.author_id, p);
      }
      if (map.size >= 6) break;
    }
    return Array.from(map.values());
  }, [liveNewPosts, feedPosts, cachedPosts]);

  const hotCoinTags = useMemo(
    () => aggregateHotCoinTags([...feedPosts, ...cachedPosts], 8),
    [feedPosts, cachedPosts],
  );

  const renderCoinTagsRow = (post: SquarePost) => {
    const uniqueTags = dedupePostCoinTags(post.coin_tags);
    if (uniqueTags.length === 0) return null;
    return (
      <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', marginTop: 10 }} className="num">
        {uniqueTags.map((tag) => (
          <SquareCoinTagButton
            key={tag.code}
            tag={tag}
            tickerStore={tickerStore}
            onJumpToFuturesChart={onJumpToFuturesChart}
          />
        ))}
      </div>
    );
  };

  const renderFuturesShareCard = (post: SquarePost) => {
    const fs = post.futures_share;
    if (!fs) return null;
    const isLong = fs.position_side === 'LONG';
    const roe = isFiniteNumber(fs.return_rate_pct) ? fs.return_rate_pct : null;
    const roePositive = roe === null || isDisplayNonNegative(roe, 2);
    const entryPriceText = fs.entry_price ? formatSquareShareNumber(fs.entry_price) : '';
    const markPriceText = fs.mark_price ? formatSquareShareNumber(fs.mark_price) : '';
    const pnlText = fs.pnl ? formatSquareShareNumber(fs.pnl) : '';
    return (
      <div
        style={{
          marginTop: 10,
          background: 'var(--color-CardBg)',
          border: '1px solid var(--color-Line)',
          borderRadius: 10,
          padding: '10px 12px',
        }}
        className="num"
      >
        <div
          style={{
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'center',
            flexWrap: 'wrap',
            gap: '6px 10px',
            minWidth: 0,
          }}
        >
          <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap', minWidth: 0 }}>
            <button
              type="button"
              className="bn-tiny-btn"
              style={{
                color: 'var(--color-PrimaryYellow)',
                fontWeight: 700,
                maxWidth: '100%',
                overflow: 'hidden',
                textOverflow: 'ellipsis',
              }}
              onClick={(ev) => {
                ev.stopPropagation();
                onJumpToFuturesChart(fs.symbol);
              }}
            >
              {fs.symbol} 永续
            </button>
            <span
              className="micro-badge num"
              style={{ color: isLong ? 'var(--color-Buy)' : 'var(--color-Sell)' }}
            >
              {isLong ? '做多' : '做空'} {fs.leverage ? `${fs.leverage}x` : ''}
            </span>
          </div>
          {roe !== null && (
            <b style={{ color: roePositive ? 'var(--color-Buy)' : 'var(--color-Sell)', whiteSpace: 'nowrap' }}>
              {formatSignedPct(roe, 2)}
            </b>
          )}
        </div>
        <div
          style={{
            display: 'flex',
            gap: 14,
            marginTop: 6,
            fontSize: 11,
            color: 'var(--color-SecondaryText)',
            flexWrap: 'wrap',
            overflowWrap: 'anywhere',
          }}
        >
          {entryPriceText && <span>开仓均价 {entryPriceText}</span>}
          {markPriceText && <span>标记价 {markPriceText}</span>}
          {pnlText && <span>盈亏 {pnlText} USDT</span>}
        </div>
      </div>
    );
  };

  const renderQuoteCard = (post: SquarePost) => {
    const q = post.quote_post;
    if (!q) return null;
    return (
      <div
        style={{
          marginTop: 10,
          padding: '10px 12px',
          background: 'var(--color-CardBg)',
          border: '1px solid var(--color-Line)',
          borderRadius: 10,
          fontSize: 12,
        }}
      >
        <div style={{ color: 'var(--color-SecondaryText)', fontWeight: 600, marginBottom: 4 }}>
          引用 @{q.author_name}
        </div>
        {q.title ? <div style={{ fontWeight: 600, marginBottom: 4 }}>{formatSquareText(q.title)}</div> : null}
        <div style={{ color: 'var(--color-SecondaryText)', lineHeight: '18px' }}>
          <MemoSquareRichText text={q.body} maxLen={180} />
        </div>
      </div>
    );
  };

  const renderImageThumbnails = (images: string[], maxCount?: number, isDetail = false) => {
    const safeImages = images
      .map((u) => normalizeSquareImageUrl(u))
      .filter((u): u is string => u !== null && !failedImgUrls[u]);
    if (safeImages.length === 0) return null;
    const visibleImages = maxCount ? safeImages.slice(0, maxCount) : safeImages;
    const gridClass = isDetail
      ? `sq-img-grid sq-detail-img-grid${visibleImages.length === 1 ? ' sq-detail-single-img' : ''}`
      : 'sq-img-grid';
    return (
      <div className={gridClass}>
        {visibleImages.map((imgUrl, idx) => (
          <button
            key={`${imgUrl}-${idx}`}
            type="button"
            className="sq-img-thumb-btn"
            aria-label={`查看大图 ${idx + 1}`}
            onClick={(ev) => {
              ev.stopPropagation();
              lightboxTriggerRef.current = ev.currentTarget;
              setLightboxImages(safeImages);
              setLightboxIdx(idx);
            }}
          >
            <SquareProxiedImg
              url={imgUrl}
              alt={`配图 ${idx + 1}`}
              className="sq-img-thumb"
              fetcher={bridge.fetchTrustedMediaImage}
              proxyModeKey={proxyModeKey}
              onFail={(failed) => setFailedImgUrls((prev) => recordFailedImgUrl(prev, failed))}
            />
          </button>
        ))}
      </div>
    );
  };

  const renderEngagementBar = (post: SquarePost, attachRestoreRef = false, showDetailButton = false) => {
    const isSaved = bookmarkedIds.has(post.id);
    return (
      <div
        style={{
          display: 'flex',
          justifyContent: 'space-between',
          alignItems: 'center',
          flexWrap: 'wrap',
          gap: '8px 10px',
          minWidth: 0,
          marginTop: 12,
          color: 'var(--color-TertiaryText)',
          fontSize: 12,
        }}
        className="num"
      >
        <button
          ref={
            attachRestoreRef
              ? (el) => {
                  if (el) {
                    postCardRefs.current[post.id] = el;
                  } else {
                    delete postCardRefs.current[post.id];
                  }
                }
              : undefined
          }
          type="button"
          className="bn-pill-tab num"
          aria-label={`查看评论 (${post.comment_count})`}
          onClick={(ev) => {
            ev.stopPropagation();
            openPostDetail(post);
          }}
          style={{ gap: 5, padding: '2px 6px' }}
        >
          <SquareActionSvg kind="comment" />
          <span>{formatCompactCount(post.comment_count)}</span>
        </button>
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
          <SquareActionSvg kind="repost" />
          <span>{formatCompactCount(post.quote_count)}</span>
        </span>
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
          <SquareActionSvg kind="like" />
          <span>{formatCompactCount(post.like_count)}</span>
        </span>
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
          <SquareActionSvg kind="view" />
          <span>{formatCompactCount(post.view_count)}</span>
        </span>
        <button
          type="button"
          className="bn-pill-tab"
          aria-label={isSaved ? '取消书签收藏' : '加入书签收藏'}
          disabled={Boolean(pendingBookmarkIds[post.id])}
          onClick={(ev) => {
            ev.stopPropagation();
            void handleToggleBookmark(post);
          }}
          style={{
            gap: 4,
            padding: '2px 6px',
            color: isSaved ? 'var(--color-PrimaryYellow)' : 'var(--color-TertiaryText)',
          }}
        >
          <SquareActionSvg kind="bookmark" active={isSaved} />
          <span>{isSaved ? '已收藏' : '收藏'}</span>
        </button>
        {showDetailButton && (
          <button
            type="button"
            className="bn-pill-tab"
            aria-label={`查看帖子详情：${post.author_name}`}
            onClick={(ev) => {
              ev.stopPropagation();
              openPostDetail(post);
            }}
            style={{
              gap: 3,
              padding: '2px 6px',
              color: 'var(--color-SecondaryText)',
            }}
          >
            <span>详情 →</span>
          </button>
        )}
      </div>
    );
  };

  return (
    <MediaProxyProvider fetchMediaImage={bridge.fetchTrustedMediaImage} proxyModeKey={proxyModeKey}>
    <div className="sq-shell">
      <div className="sq-mobile-topbar" inert={lightboxOpen || undefined}>
        <div
          className="sq-mobile-tabs"
          role="tablist"
          aria-label="币安广场手机端分区"
          onKeyDown={handleTablistKeyDown}
        >
          <button
            type="button"
            role="tab"
            aria-selected={leftTab === 'discover'}
            tabIndex={leftTab === 'discover' ? 0 : -1}
            className={`sq-mobile-tab ${leftTab === 'discover' ? 'active' : ''}`}
            onClick={() => navigateFeedList('discover')}
          >
            发现
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={leftTab === 'watched'}
            tabIndex={leftTab === 'watched' ? 0 : -1}
            className={`sq-mobile-tab num ${leftTab === 'watched' ? 'active' : ''}`}
            aria-label={`监控博主 (${watchedCreators.length})`}
            onClick={() => navigateFeedList('watched')}
          >
            监控 ({watchedCreators.length})
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={leftTab === 'news'}
            tabIndex={leftTab === 'news' ? 0 : -1}
            className={`sq-mobile-tab ${leftTab === 'news' ? 'active' : ''}`}
            onClick={() => navigateFeedList('news')}
          >
            新闻
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={leftTab === 'bookmarks'}
            tabIndex={leftTab === 'bookmarks' ? 0 : -1}
            className={`sq-mobile-tab num ${leftTab === 'bookmarks' ? 'active' : ''}`}
            onClick={() => navigateFeedList('bookmarks')}
          >
            书签 ({bookmarks.length})
          </button>
        </div>
        <div style={{ marginLeft: 'auto', display: 'flex', alignItems: 'center', gap: 6, flexShrink: 0 }}>
          <button
            ref={mobileFilterBtnRef}
            type="button"
            className={`bn-pill-tab ${mobileFiltersOpen || selectedCoin !== '全部' ? 'active' : ''}`}
            aria-label="展开币种筛选"
            aria-expanded={mobileFiltersOpen}
            aria-controls="sq-mobile-filters"
            onClick={() => setMobileFiltersOpen((v) => !v)}
            onKeyDown={(ev) => {
              if (isImeComposing(ev)) return;
              if (ev.key === 'Escape' && mobileFiltersOpen) {
                ev.preventDefault();
                ev.stopPropagation();
                setMobileFiltersOpen(false);
              }
            }}
            style={{
              color:
                selectedCoin !== '全部' ? 'var(--color-PrimaryYellow)' : undefined,
            }}
          >
            {selectedCoin === '全部' ? '币种' : `$${selectedCoin}`}
          </button>
          {(leftTab === 'discover' || leftTab === 'news' || leftTab === 'watched') && (
            <button
              type="button"
              className="bn-tiny-btn"
              disabled={loadingFeed}
              aria-busy={loadingFeed}
              aria-label="刷新广场动态"
              style={{ whiteSpace: 'nowrap' }}
              onClick={refreshActiveFeed}
            >
              {loadingFeed ? '刷新中' : '刷新'}
            </button>
          )}
        </div>
      </div>

      <div
        id="sq-mobile-filters"
        className={`sq-mobile-filters ${mobileFiltersOpen ? 'open' : ''}`}
        inert={lightboxOpen || undefined}
        onKeyDown={(ev) => {
          if (isImeComposing(ev)) return;
          if (ev.key === 'Escape' && mobileFiltersOpen) {
            ev.preventDefault();
            ev.stopPropagation();
            setMobileFiltersOpen(false);
            mobileFilterBtnRef.current?.focus();
          }
        }}
      >
        {COIN_FILTER_CHIPS.map((coin) => (
          <button
            key={`mob-${coin}`}
            type="button"
            aria-pressed={selectedCoin === coin}
            className={`bn-pill-tab ${selectedCoin === coin ? 'active' : ''}`}
            onClick={() => navigateFeedList(leftTab, coin)}
          >
            {coin}
          </button>
        ))}
      </div>

      {!detailPost && (
        <div className="sq-mobile-tools" inert={lightboxOpen || undefined}>
          <div className="bn-field" style={{ height: 32, padding: '0 10px', flex: 1, minWidth: 0 }}>
            <input
              ref={mobileKeywordFilterInputRef}
              type="text"
              maxLength={SQUARE_KEYWORD_INPUT_MAX_LEN}
              value={keywordFilter}
              onChange={(e) =>
                setKeywordFilter(
                  stripControlChars(e.target.value).slice(0, SQUARE_KEYWORD_INPUT_MAX_LEN),
                )
              }
              onKeyDown={(e) =>
                handleSearchInputKeyDown(e, {
                  hasValue: Boolean(keywordFilter),
                  onClear: () => setKeywordFilter(''),
                })
              }
              placeholder="筛选博主/关键词/币种"
              aria-label="移动端筛选广场动态"
              aria-keyshortcuts="/ Control+k Meta+k"
              title="快捷键：Ctrl+K 或 / 聚焦筛选，Esc 清空并失焦"
              style={{ fontSize: 12 }}
            />
          </div>
          <button
            type="button"
            className="bn-tiny-btn"
            style={{ whiteSpace: 'nowrap', flexShrink: 0 }}
            onClick={() => {
              rightSidebarRef.current?.scrollIntoView?.({ behavior: 'smooth', block: 'start' });
              manualAuthorInputRef.current?.focus({ preventScroll: true });
            }}
          >
            管理监控博主
          </button>
        </div>
      )}

      <div className="sq-grid" inert={lightboxOpen || undefined}>
        {/* Left Navigation Column (Strictly Read-Only: NO Compose Post Input/Button) */}
        <aside className="sq-left" aria-label="广场导航栏">
          <div style={{ padding: '4px 10px 8px', fontSize: 16, fontWeight: 700 }}>
            币安广场
            <div style={{ fontSize: 11, fontWeight: 400, color: 'var(--color-TertiaryText)', marginTop: 2 }}>
              纯净只读终端 · 免登录看全文与评论
            </div>
          </div>

          <div
            role="tablist"
            aria-label="币安广场导航分区"
            aria-orientation="vertical"
            onKeyDown={(ev) => handleTablistKeyDown(ev, { orientation: 'vertical' })}
            style={{ display: 'flex', flexDirection: 'column', gap: 6 }}
          >
            <button
              type="button"
              role="tab"
              aria-selected={leftTab === 'discover'}
              tabIndex={leftTab === 'discover' ? 0 : -1}
              className={`sq-nav-btn ${leftTab === 'discover' ? 'active' : ''}`}
              onClick={() => navigateFeedList('discover')}
            >
              <span>发现</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={leftTab === 'watched'}
              tabIndex={leftTab === 'watched' ? 0 : -1}
              className={`sq-nav-btn ${leftTab === 'watched' ? 'active' : ''}`}
              onClick={() => navigateFeedList('watched')}
            >
              <span className="num">监控博主 ({watchedCreators.length})</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={leftTab === 'news'}
              tabIndex={leftTab === 'news' ? 0 : -1}
              className={`sq-nav-btn ${leftTab === 'news' ? 'active' : ''}`}
              onClick={() => navigateFeedList('news')}
            >
              <span>新闻</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={leftTab === 'bookmarks'}
              tabIndex={leftTab === 'bookmarks' ? 0 : -1}
              className={`sq-nav-btn ${leftTab === 'bookmarks' ? 'active' : ''}`}
              onClick={() => navigateFeedList('bookmarks')}
            >
              <span className="num">书签 ({bookmarks.length})</span>
            </button>
          </div>

          <div style={{ borderTop: '1px solid var(--color-LineSubtle)', marginTop: 10, paddingTop: 12 }}>
            <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', marginBottom: 6, paddingLeft: 4 }}>
              币种筛选
            </div>
            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 5 }}>
              {COIN_FILTER_CHIPS.map((coin) => (
                <button
                  key={coin}
                  type="button"
                  aria-pressed={selectedCoin === coin}
                  className={`bn-pill-tab ${selectedCoin === coin ? 'active' : ''}`}
                  onClick={() => navigateFeedList(leftTab, coin)}
                >
                  {coin}
                </button>
              ))}
            </div>
          </div>

          <div style={{ marginTop: 10 }}>
            <div className="bn-field" style={{ height: 34, padding: '0 10px' }}>
              <input
                ref={keywordFilterInputRef}
                type="text"
                maxLength={SQUARE_KEYWORD_INPUT_MAX_LEN}
                value={keywordFilter}
                onChange={(e) =>
                  setKeywordFilter(
                    stripControlChars(e.target.value).slice(0, SQUARE_KEYWORD_INPUT_MAX_LEN),
                  )
                }
                onKeyDown={(e) =>
                  handleSearchInputKeyDown(e, {
                    hasValue: Boolean(keywordFilter),
                    onClear: () => setKeywordFilter(''),
                  })
                }
                placeholder="筛选博主/关键词/币种"
                aria-label="筛选广场动态"
                aria-keyshortcuts="/ Control+k Meta+k"
                title="快捷键：Ctrl+K 或 / 聚焦筛选，Esc 清空并失焦"
                style={{ fontSize: 12 }}
              />
            </div>
          </div>
        </aside>

        {/* Middle Feed / In-App Detail + Comments Column */}
        <main ref={midColumnRef} tabIndex={-1} className="sq-mid" style={{ outline: 'none' }}>
          <h1 className="sr-only">广场动态信息流</h1>
          {detailPost ? (
            <div>
              <div
                className="sq-detail-topbar"
                style={{
                  minHeight: 50,
                  padding: '8px 18px',
                  borderBottom: '1px solid var(--color-LineSubtle)',
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  flexWrap: 'wrap',
                  gap: 8,
                  position: 'sticky',
                  background: 'var(--color-BasicBg)',
                  zIndex: 10,
                }}
              >
                <div style={{ display: 'flex', alignItems: 'center', gap: 12 }}>
                  <button
                    ref={detailBackBtnRef}
                    type="button"
                    className="bn-tiny-btn"
                    onClick={() => closePostDetail(true)}
                  >
                    ← 返回广场
                  </button>
                  <span style={{ fontSize: 15, fontWeight: 700 }}>
                    {detailPost.is_long_article ? '长文详情' : '短帖'}
                  </span>
                </div>
                <span className="micro-badge" style={{ color: 'var(--color-TertiaryText)' }}>
                  只读浏览模式
                </span>
              </div>

              <article style={{ padding: '18px 20px', borderBottom: '1px solid var(--color-LineSubtle)' }}>
                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 10, minWidth: 0, flex: '1 1 180px' }}>
                    <AuthorAvatar
                      name={detailPost.author_name}
                      url={detailPost.author_avatar}
                      size={44}
                    />
                    <div style={{ minWidth: 0 }}>
                      <div style={{ display: 'flex', alignItems: 'center', gap: 5, fontSize: 15, fontWeight: 700, flexWrap: 'wrap' }}>
                        <span style={{ overflowWrap: 'anywhere' }}>{detailPost.author_name}</span>
                        {detailPost.author_verified && <SquareVerifiedBadgeSvg size={14} />}
                      </div>
                      <div style={{ fontSize: 12, color: 'var(--color-TertiaryText)' }} className="num">
                        {detailPost.username ? `@${detailPost.username} · ` : ''}
                        {formatSquareTime(detailPost.published_at_sec)}
                      </div>
                    </div>
                  </div>
                  {(() => {
                    const detailCreator = findWatchedCreatorForPost(detailPost);
                    const detailLockKey = detailCreator?.author_id ?? getPostWatchLockKey(detailPost);
                    const detailConfirmKey = detailCreator ? `detail:${detailCreator.author_id}` : null;
                    const detailPending = Boolean(pendingWatchKeys[detailLockKey]);
                    if (detailCreator && detailConfirmKey && confirmUnwatchKey === detailConfirmKey) {
                      return renderConfirmUnwatchButtons({
                        confirmKey: detailConfirmKey,
                        confirmLabel: '确认取消监控',
                        confirmAriaLabel: `确认取消监控 ${detailPost.author_name}`,
                        cancelAriaLabel: `取消取消监控 ${detailPost.author_name}`,
                        pending: detailPending,
                        compact: false,
                        onConfirm: () => void handleToggleWatchFromPost(detailPost, true),
                      });
                    }
                    return (
                      <button
                        ref={(el) => {
                          detailWatchBtnRef.current = el;
                          if (detailConfirmKey) {
                            if (el) confirmUnwatchTriggerRefs.current[detailConfirmKey] = el;
                            else delete confirmUnwatchTriggerRefs.current[detailConfirmKey];
                          }
                        }}
                        type="button"
                        className={detailCreator ? 'bn-btn-yellow' : 'bn-btn-gray'}
                        style={{ height: 30, fontSize: 12 }}
                        disabled={detailPending}
                        onClick={() => {
                          if (detailConfirmKey) {
                            setConfirmUnwatchKey(detailConfirmKey);
                          } else {
                            void handleToggleWatchFromPost(detailPost);
                          }
                        }}
                      >
                        {detailCreator
                          ? popupEnabled
                            ? '已监控新帖弹窗'
                            : '已监控博主（未开弹窗）'
                          : '+ 监控博主'}
                      </button>
                    );
                  })()}
                </div>

                {actionErrorMsg && (
                  <div
                    role="alert"
                    style={{
                      marginTop: 10,
                      padding: '8px 10px',
                      borderRadius: 6,
                      background: 'var(--color-DepthSellBg)',
                      border: '1px solid var(--color-Sell)',
                      color: 'var(--color-Sell)',
                      fontSize: 12,
                      overflowWrap: 'anywhere',
                    }}
                  >
                    {actionErrorMsg}
                  </div>
                )}

                {(() => {
                  const title = detailPost.title ? formatSquareText(detailPost.title) : '';
                  return title ? (
                    <h2 style={{ fontSize: 18, fontWeight: 700, lineHeight: '26px', marginTop: 14, overflowWrap: 'anywhere' }}>
                      {title}
                    </h2>
                  ) : null;
                })()}

                <div
                  style={{
                    fontSize: 14,
                    lineHeight: '23px',
                    marginTop: 12,
                    whiteSpace: 'pre-wrap',
                    wordBreak: 'break-word',
                    color: 'var(--color-PrimaryText)',
                  }}
                >
                  <MemoSquareRichText text={detailPost.body} />
                </div>

                {renderImageThumbnails(detailPost.images, undefined, true)}

                {renderFuturesShareCard(detailPost)}
                {renderQuoteCard(detailPost)}
                {renderCoinTagsRow(detailPost)}
                {renderEngagementBar(detailPost)}
              </article>

              {/* Public Comments & Replies Section (Strictly Read-Only: ZERO Comment Input Box) */}
              <section
                ref={commentsSectionRef}
                aria-label="公开评论与回复区"
                style={{ scrollMarginTop: 120 }}
              >
                <div
                  style={{
                    padding: '12px 20px',
                    borderBottom: '1px solid var(--color-LineSubtle)',
                    display: 'flex',
                    justifyContent: 'space-between',
                    alignItems: 'center',
                    flexWrap: 'wrap',
                    gap: 8,
                  }}
                  className="num"
                >
                  <b style={{ fontSize: 14 }}>回复 {detailPost.comment_count}</b>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    onClick={() => void loadComments(detailPost.id, 1, false)}
                    disabled={loadingComments}
                  >
                    {loadingComments ? '加载中...' : '刷新评论'}
                  </button>
                </div>

                {commentsError && (
                  <div
                    role="alert"
                    style={{
                      padding: '10px 20px',
                      color: 'var(--color-Sell)',
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'space-between',
                      gap: 8,
                      flexWrap: 'wrap',
                    }}
                  >
                    <span>拉取公开评论失败：{commentsError}</span>
                    <span style={{ display: 'inline-flex', gap: 6, alignItems: 'center' }}>
                      <button
                        type="button"
                        className="bn-tiny-btn"
                        disabled={loadingComments}
                        onClick={() => void loadComments(detailPost.id, 1, false)}
                      >
                        重试
                      </button>
                      {onOpenNetworkSettings && (
                        <button
                          type="button"
                          className="bn-tiny-btn"
                          onClick={onOpenNetworkSettings}
                        >
                          打开免梯网络
                        </button>
                      )}
                    </span>
                  </div>
                )}

                {!loadingComments && !commentsError && comments.length === 0 && (
                  <div style={{ padding: '24px 20px', color: 'var(--color-TertiaryText)', textAlign: 'center' }}>
                    暂无公开评论
                  </div>
                )}

                {renderedComments.map((cmt) => (
                  <div
                    key={cmt.comment_id}
                    style={{
                      padding: '14px 20px',
                      borderBottom: '1px solid var(--color-LineSubtle)',
                      display: 'flex',
                      gap: 10,
                      alignItems: 'flex-start',
                    }}
                  >
                    <AuthorAvatar name={cmt.nickname} url={cmt.avatar_url} size={32} />
                    <div style={{ flex: 1, minWidth: 0 }}>
                      <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                        <b style={{ fontSize: 13, overflowWrap: 'anywhere' }}>{cmt.nickname}</b>
                        {cmt.verified_type > 0 && <SquareVerifiedBadgeSvg size={12} />}
                        {cmt.is_author && (
                          <span className="micro-badge" style={{ color: 'var(--color-PrimaryYellow)' }}>
                            作者
                          </span>
                        )}
                        {cmt.is_pinned && (
                          <span className="micro-badge" style={{ color: 'var(--color-Buy)' }}>
                            置顶
                          </span>
                        )}
                        <span style={{ color: 'var(--color-TertiaryText)', fontSize: 11 }} className="num">
                          · {formatSquareCommentTime(cmt.comment_timestamp_ms, cmt.comment_time_label)}
                        </span>
                      </div>
                      {cmt.parent_display_name && (
                        <div style={{ fontSize: 11, color: 'var(--color-SecondaryText)', marginTop: 2 }}>
                          回复 @{cmt.parent_display_name}
                        </div>
                      )}
                      <p
                        style={{
                          fontSize: 13,
                          lineHeight: '20px',
                          marginTop: 5,
                          whiteSpace: 'pre-wrap',
                          overflowWrap: 'anywhere',
                          wordBreak: 'break-word',
                        }}
                      >
                        <MemoSquareRichText text={cmt.comment} />
                      </p>
                      <div
                        style={{
                          display: 'flex',
                          gap: 16,
                          marginTop: 6,
                          color: 'var(--color-TertiaryText)',
                          fontSize: 11,
                        }}
                        className="num"
                      >
                        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                          <SquareActionSvg kind="like" />
                          {cmt.like_count}
                        </span>
                        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                          <SquareActionSvg kind="comment" />
                          {cmt.reply_count}
                        </span>
                      </div>
                    </div>
                  </div>
                ))}

                {comments.length > commentRenderLimit && (
                  <div style={{ padding: '12px 20px', textAlign: 'center' }}>
                    <button
                      type="button"
                      className="bn-tiny-btn"
                      onClick={() => setCommentRenderLimit((n) => n + DEFAULT_COMMENT_WINDOW)}
                    >
                      展开更多评论（剩余 {comments.length - commentRenderLimit} 条）
                    </button>
                  </div>
                )}

                {hasMoreComments && comments.length < MAX_SQUARE_COMMENTS && (
                  <div style={{ padding: 16, textAlign: 'center' }}>
                    <button
                      type="button"
                      className="bn-btn-gray"
                      disabled={loadingComments}
                      onClick={() => void loadComments(detailPost.id, commentPage + 1, true)}
                    >
                      {loadingComments ? '加载中...' : '加载更多评论'}
                    </button>
                  </div>
                )}
              </section>
            </div>
          ) : (
            <div>
              <div className="sq-mid-header">
                <div>
                  <div className="num" style={{ fontSize: 16, fontWeight: 700 }}>
                    {leftTab === 'discover' && `发现广场${selectedCoin !== '全部' ? ` · $${selectedCoin}` : ''}`}
                    {leftTab === 'watched' && `已监控创作者动态 (${watchedCreators.length})${selectedCoin !== '全部' ? ` · $${selectedCoin}` : ''}`}
                    {leftTab === 'news' && `币安快讯与长文${selectedCoin !== '全部' ? ` · $${selectedCoin}` : ''}`}
                    {leftTab === 'bookmarks' && `本地书签收藏 (${bookmarks.length})${selectedCoin !== '全部' ? ` · $${selectedCoin}` : ''}`}
                  </div>
                  <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', marginTop: 2 }}>
                    点击任意动态在应用内展开全文与评论区 · 点击币种标签直达合约 K 线
                  </div>
                </div>
                {(leftTab === 'discover' || leftTab === 'news' || leftTab === 'watched') && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    disabled={loadingFeed}
                    onClick={refreshActiveFeed}
                  >
                    {loadingFeed ? '刷新中...' : '刷新动态'}
                  </button>
                )}
              </div>

              {leftTab === 'watched' && watchedCreators.length > 0 && (
                <div
                  style={{
                    padding: '10px 20px',
                    borderBottom: '1px solid var(--color-LineSubtle)',
                    display: 'flex',
                    gap: 6,
                    flexWrap: 'wrap',
                  }}
                >
                  <button
                    type="button"
                    aria-pressed={selectedCreatorFilter === null}
                    className={`bn-pill-tab ${selectedCreatorFilter === null ? 'active' : ''}`}
                    onClick={() => setSelectedCreatorFilter(null)}
                  >
                    全部监控作者
                  </button>
                  {watchedCreators.map((c) => (
                    <button
                      key={c.author_id}
                      type="button"
                      aria-pressed={selectedCreatorFilter === c.author_id}
                      className={`bn-pill-tab ${selectedCreatorFilter === c.author_id ? 'active' : ''}`}
                      title={c.author_name}
                      style={{
                        minWidth: 24,
                        maxWidth: 'min(180px, 100%)',
                        overflow: 'hidden',
                        textOverflow: 'ellipsis',
                        whiteSpace: 'nowrap',
                      }}
                      onClick={() => setSelectedCreatorFilter(c.author_id)}
                    >
                      {c.author_name}
                    </button>
                  ))}
                </div>
              )}

              {actionErrorMsg && (
                <div
                  role="alert"
                  style={{
                    margin: '10px 20px 0',
                    padding: '8px 12px',
                    borderRadius: 6,
                    background: 'var(--color-DepthSellBg)',
                    border: '1px solid var(--color-Sell)',
                    color: 'var(--color-Sell)',
                    fontSize: 12,
                    overflowWrap: 'anywhere',
                  }}
                >
                  {actionErrorMsg}
                </div>
              )}

              {pollerSyncError && !feedError && (
                <div
                  role="alert"
                  style={{
                    padding: '10px 20px',
                    color: 'var(--color-Sell)',
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    gap: 12,
                    flexWrap: 'wrap',
                    fontSize: 12,
                  }}
                >
                  <span>后台博主监控轮询异常：{pollerSyncError}</span>
                  {onOpenNetworkSettings && (
                    <button
                      type="button"
                      className="bn-tiny-btn"
                      onClick={onOpenNetworkSettings}
                    >
                      打开免梯网络
                    </button>
                  )}
                </div>
              )}

              {feedError && (leftTab === 'discover' || leftTab === 'news' || leftTab === 'watched') && (
                <div
                  role="alert"
                  style={{
                    padding: '14px 20px',
                    color: 'var(--color-Sell)',
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    gap: 12,
                    flexWrap: 'wrap',
                  }}
                >
                  <span>拉取广场动态失败：{feedError}</span>
                  <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
                    {onOpenNetworkSettings && (
                      <button
                        type="button"
                        className="bn-tiny-btn"
                        onClick={onOpenNetworkSettings}
                      >
                        打开免梯网络
                      </button>
                    )}
                    <button
                      type="button"
                      className="bn-tiny-btn"
                      disabled={loadingFeed}
                      onClick={refreshActiveFeed}
                    >
                      重试加载
                    </button>
                  </div>
                </div>
              )}

              {loadingFeed && visiblePosts.length === 0 && (
                <div style={{ padding: '28px 20px', color: 'var(--color-SecondaryText)', textAlign: 'center' }}>
                  正在直连拉取币安广场实时内容...
                </div>
              )}

              {!loadingFeed && (!feedError || leftTab === 'bookmarks') && visiblePosts.length === 0 && (() => {
                const hasActiveSquareFilter =
                  selectedCoin !== '全部' ||
                  Boolean(keywordFilter.trim()) ||
                  (leftTab === 'watched' && selectedCreatorFilter !== null);
                return (
                  <div
                    style={{
                      padding: '32px 20px',
                      color: 'var(--color-TertiaryText)',
                      textAlign: 'center',
                      display: 'flex',
                      flexDirection: 'column',
                      alignItems: 'center',
                      gap: 12,
                    }}
                  >
                    <div>
                      {leftTab === 'watched'
                        ? hasActiveSquareFilter
                          ? '当前筛选条件下暂无已监控创作者的匹配动态。'
                          : '暂无已监控创作者的匹配动态，可在「发现」流点击 + 监控博主，或等待后台 30 秒轮询更新。'
                        : leftTab === 'bookmarks'
                          ? selectedCoin !== '全部' || keywordFilter.trim()
                            ? '当前筛选条件下暂无本地收藏的帖子。'
                            : '暂无本地收藏的帖子，点击任意动态右下角「收藏」即可离线保存。'
                          : '当前筛选条件下暂无动态。'}
                    </div>
                    <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', justifyContent: 'center' }}>
                      {hasActiveSquareFilter && (
                        <button
                          type="button"
                          className="bn-btn-gray"
                          style={{ height: 32, fontSize: 12 }}
                          onClick={() => {
                            setSelectedCoin('全部');
                            setKeywordFilter('');
                            setSelectedCreatorFilter(null);
                          }}
                        >
                          清空筛选
                        </button>
                      )}
                      {(leftTab === 'watched' || leftTab === 'bookmarks') && (
                        <button
                          type="button"
                          className="bn-btn-yellow"
                          style={{ height: 32, fontSize: 12 }}
                          onClick={() => navigateFeedList('discover', '全部')}
                        >
                          前往发现流
                        </button>
                      )}
                    </div>
                  </div>
                );
              })()}

              {renderedPosts.map((post) => {
                const matchedCreator = findWatchedCreatorForPost(post);
                const watched = Boolean(matchedCreator);
                const preview = postPreviewById.get(post.id);
                const previewSegments = preview?.segments ?? [];
                const isBodyTruncated = preview?.truncated ?? false;
                const formattedTitle = preview?.formattedTitle ?? '';
                return (
                  <article
                    key={post.id}
                    className="sq-post-card"
                    style={{ cursor: 'pointer' }}
                    onClick={() => {
                      if (window.getSelection()?.toString().trim()) return;
                      openPostDetail(post);
                    }}
                  >
                    <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'flex-start', gap: 10 }}>
                      <div style={{ display: 'flex', alignItems: 'center', gap: 10, minWidth: 0, flex: 1 }}>
                        <AuthorAvatar name={post.author_name} url={post.author_avatar} size={40} />
                        <div style={{ minWidth: 0, flex: 1 }}>
                          <div style={{ display: 'flex', alignItems: 'center', gap: 5, flexWrap: 'wrap' }}>
                            <b style={{ fontSize: 14, overflowWrap: 'anywhere' }}>{post.author_name}</b>
                            {post.author_verified && <SquareVerifiedBadgeSvg size={13} />}
                            <span className="micro-badge" style={{ color: 'var(--color-TertiaryText)' }}>
                              {post.is_long_article ? '长文' : '短帖'}
                            </span>
                          </div>
                          <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', overflowWrap: 'anywhere' }} className="num">
                            {post.username ? `@${post.username} · ` : ''}
                            {formatSquareTime(post.published_at_sec)}
                          </div>
                        </div>
                      </div>

                      {(() => {
                        const feedLockKey = matchedCreator?.author_id ?? getPostWatchLockKey(post);
                        const feedPending = Boolean(pendingWatchKeys[feedLockKey]);
                        const feedConfirmKey = matchedCreator
                          ? `feed:${post.id}:${matchedCreator.author_id}`
                          : null;
                        if (matchedCreator && feedConfirmKey && confirmUnwatchKey === feedConfirmKey) {
                          return renderConfirmUnwatchButtons({
                            confirmKey: feedConfirmKey,
                            confirmLabel: '确认移除',
                            confirmAriaLabel: `确认取消监控博主 ${post.author_name}`,
                            cancelAriaLabel: `取消操作 ${post.author_name}`,
                            pending: feedPending,
                            stopPropagation: true,
                            onConfirm: () => void handleToggleWatchFromPost(post),
                          });
                        }
                        return (
                          <button
                            ref={(el) => {
                              if (feedConfirmKey) {
                                if (el) confirmUnwatchTriggerRefs.current[feedConfirmKey] = el;
                                else delete confirmUnwatchTriggerRefs.current[feedConfirmKey];
                              }
                            }}
                            type="button"
                            aria-label={watched ? `取消监控博主 ${post.author_name}` : `+ 监控博主 ${post.author_name}`}
                            className={watched ? 'bn-btn-yellow' : 'bn-tiny-btn'}
                            style={{ height: 26, fontSize: 11, padding: '0 10px', flexShrink: 0 }}
                            disabled={feedPending}
                            onClick={(ev) => {
                              ev.stopPropagation();
                              if (feedConfirmKey) {
                                setConfirmUnwatchKey(feedConfirmKey);
                              } else {
                                void handleToggleWatchFromPost(post);
                              }
                            }}
                          >
                            {watched ? '已监控' : '+ 监控博主'}
                          </button>
                        );
                      })()}
                    </div>

                    {formattedTitle ? (
                      <h3 style={{ fontSize: 15, fontWeight: 700, lineHeight: '22px', marginTop: 10, overflowWrap: 'anywhere' }}>
                        {formattedTitle}
                      </h3>
                    ) : null}

                    <p
                      style={{
                        fontSize: 13,
                        lineHeight: '21px',
                        marginTop: 8,
                        whiteSpace: 'pre-wrap',
                        wordBreak: 'break-word',
                      }}
                    >
                      <SquareRichText segments={previewSegments} />
                    </p>
                    {isBodyTruncated && (
                      <div>
                        <button
                          type="button"
                          className="sq-expand-btn num"
                          onClick={(ev) => {
                            ev.stopPropagation();
                            openPostDetail(post);
                          }}
                        >
                          展开全文与公开评论 ({post.comment_count}) →
                        </button>
                      </div>
                    )}

                    {renderImageThumbnails(post.images, 4)}

                    {renderFuturesShareCard(post)}
                    {renderQuoteCard(post)}
                    {renderCoinTagsRow(post)}
                    {renderEngagementBar(post, true, !isBodyTruncated)}
                  </article>
                );
              })}

              {visiblePosts.length > postRenderLimit && (
                <div style={{ display: 'flex', justifyContent: 'center', marginTop: 12 }}>
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    onClick={() => setPostRenderLimit((n) => n + DEFAULT_VISIBLE_POST_WINDOW)}
                  >
                    展开更多本地动态（剩余 {visiblePosts.length - postRenderLimit} 条）
                  </button>
                </div>
              )}

              {hasMoreFeed &&
                feedPosts.length < MAX_SQUARE_FEED_POSTS &&
                (leftTab === 'discover' || leftTab === 'news') && (
                <div style={{ padding: 18, textAlign: 'center' }}>
                  <button
                    type="button"
                    className="bn-btn-gray"
                    disabled={loadingFeed}
                    onClick={() =>
                      void loadFeed(
                        leftTab === 'news' ? 'News' : 'Discover',
                        pageIndex + 1,
                        selectedCoin,
                        true,
                      )
                    }
                  >
                    {loadingFeed ? '加载中...' : '加载更多动态'}
                  </button>
                </div>
              )}
            </div>
          )}
        </main>

        {/* Right Sidebar: Watched Creators Monitor Radar + Discovered Creators (ZERO Login Ads) */}
        <aside ref={rightSidebarRef} className="sq-right" aria-label="创作者监控与热门币种">
          <div className="ar-card" style={{ padding: 14 }}>
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
              <b style={{ fontSize: 14 }}>重点广场作者监控</b>
              <span className="micro-badge" style={{ color: 'var(--color-Buy)' }}>
                30s 自动轮询
              </span>
            </div>
            <div style={{ fontSize: 11, color: 'var(--color-SecondaryText)', marginTop: 4 }}>
              {popupEnabled
                ? '添加带单员关联广场号或重点博主，发新帖时触发桌面置顶信号卡与弹窗、语音电话通知。'
                : '添加带单员关联广场号或重点博主（桌面弹窗当前未开启，新帖暂仅写入提醒记录）。'}
            </div>

            <form
              onSubmit={(e) => void handleAddManualCreator(e)}
              style={{ display: 'flex', flexDirection: 'column', gap: 8, marginTop: 10 }}
            >
              <div className="bn-field" style={{ height: 34, padding: '0 10px' }}>
                <input
                  ref={manualAuthorInputRef}
                  type="text"
                  maxLength={SQUARE_AUTHOR_URL_INPUT_MAX_LEN}
                  value={manualAuthorInput}
                  onChange={(e) => {
                    setManualAuthorInput(
                      stripControlChars(e.target.value).slice(0, SQUARE_AUTHOR_URL_INPUT_MAX_LEN),
                    );
                    setCreatorErrorMsg(null);
                    setCreatorStatusMsg(null);
                  }}
                  placeholder="粘贴博主主页链接、作者 ID 或 @用户名"
                  aria-label="广场作者 ID 或用户名"
                  style={{ fontSize: 12 }}
                />
              </div>
              <div style={{ fontSize: 10, color: 'var(--color-TertiaryText)', lineHeight: '14px' }}>
                支持直接粘贴创作者主页链接，或在动态卡片点击「+ 监控博主」一键添加
              </div>
              <div className="bn-field" style={{ height: 34, padding: '0 10px' }}>
                <input
                  type="text"
                  maxLength={SQUARE_AUTHOR_INPUT_MAX_LEN}
                  value={manualNameInput}
                  onChange={(e) =>
                    setManualNameInput(
                      stripControlChars(e.target.value).slice(0, SQUARE_AUTHOR_INPUT_MAX_LEN),
                    )
                  }
                  placeholder="显示昵称（如 首席操盘手）"
                  aria-label="广场作者显示昵称"
                  style={{ fontSize: 12 }}
                />
              </div>
              <label style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--color-SecondaryText)' }}>
                <input
                  type="checkbox"
                  checked={manualPhoneCall}
                  onChange={(e) => setManualPhoneCall(e.target.checked)}
                />
                <span>新帖同时联动语音电话直呼</span>
              </label>
              <button
                type="submit"
                className="bn-btn-yellow"
                disabled={addingManualCreator}
                style={{ height: 32, fontSize: 12 }}
              >
                {addingManualCreator ? '添加中...' : '添加监控博主'}
              </button>
            </form>

            {!popupEnabled && watchedCreators.length > 0 && (
              <div
                role="status"
                style={{
                  marginTop: 8,
                  padding: '8px 10px',
                  borderRadius: 6,
                  background: 'rgba(240, 185, 11, 0.12)',
                  border: '1px solid var(--color-PrimaryYellow)',
                  fontSize: 11,
                  color: 'var(--color-PrimaryText)',
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  gap: 8,
                  flexWrap: 'wrap',
                }}
              >
                <span>桌面弹窗当前未开启，博主新帖仅写入提醒记录，不会自动弹窗。</span>
                {onEnablePopup && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    onClick={() => void onEnablePopup()}
                  >
                    开启桌面弹窗
                  </button>
                )}
              </div>
            )}
            {creatorStatusMsg && (
              <div role="status" aria-live="polite" style={{ marginTop: 8, fontSize: 11, color: 'var(--color-Buy)', overflowWrap: 'anywhere' }}>
                {creatorStatusMsg}
              </div>
            )}
            {creatorErrorMsg && (
              <div role="alert" style={{ marginTop: 8, fontSize: 11, color: 'var(--color-Sell)' }}>
                {creatorErrorMsg}
              </div>
            )}

            <div style={{ display: 'flex', flexDirection: 'column', gap: 8, marginTop: 12 }}>
              {watchedCreators.length === 0 ? (
                <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)' }}>
                  尚未添加监控博主，可在左侧动态流直接点「+ 监控博主」。
                </div>
              ) : (
                watchedCreators.map((creator, creatorIdx) => (
                  <div
                    key={creator.author_id}
                    style={{
                      background: 'var(--color-CardBg)',
                      border: '1px solid var(--color-LineSubtle)',
                      borderRadius: 8,
                      padding: '8px 10px',
                    }}
                  >
                    <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 6 }}>
                      <div style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 0, flex: 1 }}>
                        <AuthorAvatar name={creator.author_name} url={creator.avatar_url} size={28} />
                        <div style={{ minWidth: 0, flex: 1 }}>
                          <div
                            title={creator.author_name}
                            style={{ fontWeight: 600, fontSize: 12, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}
                          >
                            {creator.author_name}
                          </div>
                          <div
                            className="num"
                            title={
                              creator.last_seen_post_ts
                                ? `最近捕获 ${formatSquareTime(creator.last_seen_post_ts)}`
                                : '等待首次同步最新动态'
                            }
                            style={{ fontSize: 10, color: 'var(--color-TertiaryText)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}
                          >
                            {creator.last_seen_post_ts
                              ? `最近捕获 ${formatSquareTime(creator.last_seen_post_ts)}`
                              : '等待首次同步最新动态'}
                          </div>
                        </div>
                      </div>
                      {(() => {
                        const sidebarConfirmKey = `sidebar:${creator.author_id}`;
                        const sidebarPending = Boolean(pendingWatchKeys[creator.author_id]);
                        if (confirmUnwatchKey === sidebarConfirmKey) {
                          return renderConfirmUnwatchButtons({
                            confirmKey: sidebarConfirmKey,
                            confirmLabel: '确认移除',
                            confirmAriaLabel: `确认移除监控博主 ${creator.author_name}`,
                            cancelAriaLabel: `取消移除监控博主 ${creator.author_name}`,
                            pending: sidebarPending,
                            onConfirm: () =>
                              void handleSidebarCreatorMutation(
                                creator.author_id,
                                () => bridge.removeWatchedSquareCreator(creator.author_id),
                                creatorIdx,
                              ),
                          });
                        }
                        return (
                          <button
                            ref={(el) => {
                              if (el) {
                                sidebarRemoveBtnRefs.current[creator.author_id] = el;
                                confirmUnwatchTriggerRefs.current[sidebarConfirmKey] = el;
                              } else {
                                delete sidebarRemoveBtnRefs.current[creator.author_id];
                                delete confirmUnwatchTriggerRefs.current[sidebarConfirmKey];
                              }
                            }}
                            type="button"
                            aria-label={`移除监控博主 ${creator.author_name}`}
                            className="bn-tiny-btn"
                            title={`移除监控博主 ${creator.author_name}`}
                            disabled={sidebarPending}
                            style={{
                              flexShrink: 0,
                              ...(sidebarPending ? {} : { color: 'var(--color-Sell)' }),
                            }}
                            onClick={() => setConfirmUnwatchKey(sidebarConfirmKey)}
                          >
                            移除
                          </button>
                        );
                      })()}
                    </div>
                    <div style={{ display: 'flex', gap: 12, marginTop: 6, fontSize: 11, color: 'var(--color-SecondaryText)' }}>
                      <label style={{ display: 'flex', alignItems: 'center', gap: 4, cursor: 'pointer' }}>
                        <input
                          type="checkbox"
                          checked={creator.alerts_enabled}
                          disabled={Boolean(pendingWatchKeys[creator.author_id])}
                          onChange={(e) => {
                            const checked = e.target.checked;
                            void handleSidebarCreatorMutation(creator.author_id, () =>
                              bridge.upsertWatchedSquareCreator({
                                ...creator,
                                alerts_enabled: checked,
                              }),
                            );
                          }}
                        />
                        <span title={!popupEnabled ? '全局桌面弹窗当前未开启，新帖仅写入提醒列表' : undefined}>
                          {popupEnabled ? '弹窗提醒' : '站内提醒'}
                        </span>
                      </label>
                      <label style={{ display: 'flex', alignItems: 'center', gap: 4, cursor: 'pointer' }}>
                        <input
                          type="checkbox"
                          checked={creator.phone_call_enabled}
                          disabled={Boolean(pendingWatchKeys[creator.author_id])}
                          onChange={(e) => {
                            const checked = e.target.checked;
                            void handleSidebarCreatorMutation(creator.author_id, () =>
                              bridge.upsertWatchedSquareCreator({
                                ...creator,
                                phone_call_enabled: checked,
                              }),
                            );
                          }}
                        />
                        <span>语音电话</span>
                      </label>
                    </div>
                  </div>
                ))
              )}
            </div>
          </div>

          {hotCoinTags.length > 0 && (
            <div className="ar-card" style={{ padding: 14 }}>
              <b style={{ fontSize: 13 }}>广场热议合约标的</b>
              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, marginTop: 10 }} className="num">
                {hotCoinTags.map((item) => (
                  <button
                    key={item.code}
                    type="button"
                    className="micro-badge num"
                    style={{ height: 24, padding: '0 8px', cursor: 'pointer', border: '1px solid var(--color-Line)' }}
                    onClick={() => onJumpToFuturesChart(item.futures_symbol)}
                  >
                    <span style={{ color: 'var(--color-PrimaryYellow)', fontWeight: 600 }}>
                      ${item.code}
                    </span>
                    <span style={{ color: 'var(--color-TertiaryText)' }}>({item.count})</span>
                  </button>
                ))}
              </div>
            </div>
          )}

          {discoveredAuthors.length > 0 && (
            <div className="ar-card" style={{ padding: 14 }}>
              <b style={{ fontSize: 13 }}>本屏活跃创作者</b>
              <div style={{ display: 'flex', flexDirection: 'column', gap: 8, marginTop: 10 }}>
                {discoveredAuthors.map((p) => {
                  const watched = isPostAuthorWatched(p);
                  return (
                    <div
                      key={p.author_id}
                      style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}
                    >
                      <div style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 0, flex: 1 }}>
                        <AuthorAvatar name={p.author_name} url={p.author_avatar} size={28} />
                        <div style={{ minWidth: 0, flex: 1 }}>
                          <div style={{ fontSize: 12, fontWeight: 600, display: 'flex', alignItems: 'center', gap: 4 }}>
                            <span
                              title={p.author_name}
                              style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}
                            >
                              {p.author_name}
                            </span>
                            {p.author_verified && <SquareVerifiedBadgeSvg size={11} />}
                          </div>
                          <div
                            className="num"
                            title={p.username ? `@${p.username}` : p.author_id}
                            style={{ fontSize: 10, color: 'var(--color-TertiaryText)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}
                          >
                            {p.username ? `@${p.username}` : p.author_id}
                          </div>
                        </div>
                      </div>
                      {(() => {
                        const recCreator = findWatchedCreatorForPost(p);
                        const recLockKey = recCreator?.author_id ?? getPostWatchLockKey(p);
                        const recPending = Boolean(pendingWatchKeys[recLockKey]);
                        const recConfirmKey = recCreator ? `rec:${recCreator.author_id}` : null;
                        if (recCreator && recConfirmKey && confirmUnwatchKey === recConfirmKey) {
                          return renderConfirmUnwatchButtons({
                            confirmKey: recConfirmKey,
                            confirmLabel: '确认移除',
                            confirmAriaLabel: `确认取消监控 ${p.author_name}`,
                            cancelAriaLabel: `取消操作 ${p.author_name}`,
                            pending: recPending,
                            onConfirm: () => void handleToggleWatchFromPost(p),
                          });
                        }
                        return (
                          <button
                            ref={(el) => {
                              if (recConfirmKey) {
                                if (el) confirmUnwatchTriggerRefs.current[recConfirmKey] = el;
                                else delete confirmUnwatchTriggerRefs.current[recConfirmKey];
                              }
                            }}
                            type="button"
                            aria-label={watched ? `取消监控 ${p.author_name}` : `+ 监控 ${p.author_name}`}
                            className={watched ? 'bn-btn-yellow' : 'bn-tiny-btn'}
                            style={{ height: 24, fontSize: 11, flexShrink: 0 }}
                            disabled={recPending}
                            onClick={() => {
                              if (recConfirmKey) {
                                setConfirmUnwatchKey(recConfirmKey);
                              } else {
                                void handleToggleWatchFromPost(p);
                              }
                            }}
                          >
                            {watched ? '已监控' : '+ 监控'}
                          </button>
                        );
                      })()}
                    </div>
                  );
                })}
              </div>
            </div>
          )}
        </aside>
      </div>

      {/* In-App Multi-Image Lightbox */}
      {lightboxOpen && activeLightboxSrc && (() => {
        const lightboxNode = (
          <div
            ref={lightboxDialogRef}
            className="sq-lightbox-backdrop"
            role="dialog"
            aria-modal="true"
            aria-label="广场图片预览"
            tabIndex={-1}
            onClick={() => setLightboxImages(null)}
          >
            <div
              onClick={(ev) => ev.stopPropagation()}
              style={{
                maxWidth: 'min(90vw, 100%)',
                maxHeight: 'calc(100dvh - 40px - env(safe-area-inset-top) - env(safe-area-inset-bottom))',
                minHeight: 0,
                display: 'flex',
                flexDirection: 'column',
                alignItems: 'center',
                gap: 12,
              }}
            >
              {failedImgUrls[activeLightboxSrc] ? (
                <div
                  style={{
                    minWidth: 'min(260px, 100%)',
                    maxWidth: 'min(88vw, 100%)',
                    padding: '32px 24px',
                    borderRadius: 10,
                    background: 'var(--color-CardBg)',
                    border: '1px solid var(--color-Line)',
                    color: 'var(--color-SecondaryText)',
                    fontSize: 13,
                    textAlign: 'center',
                    overflowWrap: 'anywhere',
                  }}
                >
                  图片加载失败（可能受网络或防盗链限制）
                </div>
              ) : (
                <SquareProxiedImg
                  url={activeLightboxSrc}
                  alt={`大图 ${safeLightboxIdx + 1}`}
                  fetcher={bridge.fetchTrustedMediaImage}
                  proxyModeKey={proxyModeKey}
                  onFail={(failed) => setFailedImgUrls((prev) => recordFailedImgUrl(prev, failed))}
                  style={{
                    maxWidth: 'min(88vw, 100%)',
                    maxHeight:
                      'min(78dvh, calc(100dvh - 120px - env(safe-area-inset-top) - env(safe-area-inset-bottom)))',
                    borderRadius: 10,
                    objectFit: 'contain',
                  }}
                  loadingFallback={
                    <div
                      style={{
                        minWidth: 'min(260px, 100%)',
                        maxWidth: 'min(88vw, 100%)',
                        padding: '32px 24px',
                        borderRadius: 10,
                        background: 'var(--color-CardBg)',
                        border: '1px solid var(--color-Line)',
                        color: 'var(--color-SecondaryText)',
                        fontSize: 13,
                        textAlign: 'center',
                      }}
                    >
                      正在经安全代理加载高清大图...
                    </div>
                  }
                />
              )}
              <div
                style={{
                  display: 'flex',
                  gap: 10,
                  alignItems: 'center',
                  flexWrap: 'wrap',
                  justifyContent: 'center',
                }}
                className="num"
              >
                {lightboxCount > 1 && (
                  <button
                    type="button"
                    className="bn-btn-gray"
                    onClick={() =>
                      setLightboxIdx((i) => (i - 1 + lightboxCount) % lightboxCount)
                    }
                  >
                    上一张
                  </button>
                )}
                <span style={{ color: '#EAECEF' }}>
                  {safeLightboxIdx + 1} / {lightboxCount}
                </span>
                {lightboxCount > 1 && (
                  <button
                    type="button"
                    className="bn-btn-gray"
                    onClick={() => setLightboxIdx((i) => (i + 1) % lightboxCount)}
                  >
                    下一张
                  </button>
                )}
                <button
                  type="button"
                  className="bn-btn-yellow"
                  onClick={() => setLightboxImages(null)}
                >
                  关闭
                </button>
              </div>
            </div>
          </div>
        );
        return typeof document !== 'undefined'
          ? createPortal(lightboxNode, document.body)
          : lightboxNode;
      })()}
    </div>
    </MediaProxyProvider>
  );
});
