import { Component, type ErrorInfo, type ReactNode } from 'react';
import { formatUserErrorZh, sanitizeUiErrorText } from '../bridge/formatZh';
import {
  getActiveRuntimeStorageProfile,
  getProfileScopedStorageKey,
} from '../utils/storageNamespace';
import { bumpLazyRetryGeneration } from './lazyWithRetry';

export interface ErrorBoundaryProps {
  children: ReactNode;
  scope?: 'global' | 'page';
  pageLabel?: string;
  compact?: boolean;
  resetKey?: string | number;
  storageProfile?: string | null;
  cacheKeys?: readonly string[];
  backLabel?: string;
  onReset?: () => void;
  onClearCache?: () => void;
  onBackHome?: () => void;
}

interface ErrorBoundaryState {
  hasError: boolean;
  errorMessage: string;
  prevResetKey: string | number | undefined;
}

const KNOWN_UI_CACHE_KEYS = [
  'bcm_futures_copy_sizer_v1',
  'bcm.ignored_update_version',
  'bcm.onboarding_dismissed_v1',
  'bcm.android_notif_perm_prompted',
] as const;

function sanitizeErrorMessage(err: unknown): string {
  const raw =
    err instanceof Error
      ? err.message.trim()
      : typeof err === 'string'
        ? err.trim()
        : '';
  if (!raw) {
    return '未知渲染异常';
  }
  return formatUserErrorZh(raw).slice(0, 180);
}

/**
 * Global and page-level React ErrorBoundary preventing single-component runtime
 * errors or corrupted cached state from turning the client into an unrecoverable blank screen.
 */
export class ErrorBoundary extends Component<ErrorBoundaryProps, ErrorBoundaryState> {
  static getDerivedStateFromError(error: unknown): Partial<ErrorBoundaryState> {
    return {
      hasError: true,
      errorMessage: sanitizeErrorMessage(error),
    };
  }

  static getDerivedStateFromProps(
    props: ErrorBoundaryProps,
    state: ErrorBoundaryState,
  ): Partial<ErrorBoundaryState> | null {
    if (props.resetKey !== state.prevResetKey) {
      return {
        hasError: false,
        errorMessage: '',
        prevResetKey: props.resetKey,
      };
    }
    return null;
  }

  constructor(props: ErrorBoundaryProps) {
    super(props);
    this.state = {
      hasError: false,
      errorMessage: '',
      prevResetKey: props.resetKey,
    };
  }

  componentDidCatch(error: unknown, info: ErrorInfo): void {
    const rawErr =
      error instanceof Error ? error.stack || error.message : String(error ?? '');
    const safeErr = sanitizeUiErrorText(rawErr);
    const safeStack = info.componentStack ? sanitizeUiErrorText(info.componentStack) : '';
    console.error('[BCM ErrorBoundary]', safeErr, safeStack);
  }

  private handleRetry = (): void => {
    bumpLazyRetryGeneration();
    this.setState({ hasError: false, errorMessage: '' });
    this.props.onReset?.();
  };

  private handleReloadPage = (): void => {
    if (typeof window !== 'undefined' && typeof window.location?.reload === 'function') {
      window.location.reload();
    }
  };

  private handleClearCacheAndReload = (): void => {
    bumpLazyRetryGeneration();
    try {
      if (typeof window !== 'undefined' && window.localStorage) {
        const effectiveProfile =
          this.props.storageProfile !== undefined
            ? this.props.storageProfile
            : getActiveRuntimeStorageProfile();
        const targetKeys = this.props.cacheKeys ?? KNOWN_UI_CACHE_KEYS;
        for (const baseKey of targetKeys) {
          window.localStorage.removeItem(
            getProfileScopedStorageKey(baseKey, effectiveProfile),
          );
        }
      }
    } catch {
      // Ignore storage access errors
    }
    this.props.onClearCache?.();
    this.setState({ hasError: false, errorMessage: '' });
    if (this.props.onReset) {
      this.props.onReset();
    } else if (typeof window !== 'undefined' && typeof window.location?.reload === 'function') {
      window.location.reload();
    }
  };

  private handleBackHome = (): void => {
    bumpLazyRetryGeneration();
    this.setState({ hasError: false, errorMessage: '' });
    this.props.onBackHome?.();
  };

  render(): ReactNode {
    if (!this.state.hasError) {
      return this.props.children;
    }

    const isGlobal = this.props.scope === 'global';
    if (this.props.compact) {
      return (
        <div
          role="alert"
          data-testid="compact-error-boundary"
          style={{
            padding: '10px 12px',
            borderRadius: 8,
            background: 'var(--color-CardBg, #202630)',
            border: '1px solid var(--color-Sell, #f6465d)',
            color: 'var(--color-PrimaryText, #eaecef)',
            fontSize: 12,
            display: 'flex',
            alignItems: 'center',
            gap: 10,
            maxWidth: 360,
          }}
        >
          <span style={{ flex: 1 }}>
            {this.props.pageLabel ?? '组件'}渲染异常：{this.state.errorMessage}
          </span>
          <button type="button" className="bn-tiny-btn" onClick={this.handleRetry}>
            重试
          </button>
          {this.props.onBackHome && (
            <button type="button" className="bn-tiny-btn" onClick={this.handleBackHome}>
              关闭
            </button>
          )}
        </div>
      );
    }
    const title = isGlobal
      ? '客户端界面运行异常'
      : `${this.props.pageLabel ?? '当前模块'}加载异常`;
    const desc = isGlobal
      ? '已拦截未捕获的界面异常，防止客户端白屏。您可以尝试重新恢复，或清理本地视图缓存后刷新。'
      : '检测到异常行情数据或渲染故障，已自动隔离此模块以保证其他功能正常使用。';

    return (
      <div
        role="alert"
        data-testid={isGlobal ? 'global-error-boundary' : 'page-error-boundary'}
        style={{
          minHeight: isGlobal ? '100dvh' : 320,
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'center',
          padding: 24,
          background: 'var(--color-BasicBg, #181a20)',
          color: 'var(--color-PrimaryText, #eaecef)',
        }}
      >
        <div
          style={{
            maxWidth: 460,
            width: '100%',
            background: 'var(--color-CardBg, #202630)',
            border: '1px solid var(--color-Line, #333b47)',
            borderRadius: 12,
            padding: 24,
            display: 'flex',
            flexDirection: 'column',
            gap: 12,
          }}
        >
          <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
            <svg
              width="22"
              height="22"
              viewBox="0 0 24 24"
              fill="none"
              aria-hidden="true"
              style={{ flexShrink: 0, color: 'var(--color-Sell, #f6465d)' }}
            >
              <path
                d="M12 3L2 20h20L12 3zm0 5.5l6.4 10.5H5.6L12 8.5zM11 11v4h2v-4h-2zm0 5.5v2h2v-2h-2z"
                fill="currentColor"
              />
            </svg>
            <h2 style={{ fontSize: 16, fontWeight: 700, margin: 0 }}>{title}</h2>
          </div>

          <p
            style={{
              fontSize: 13,
              lineHeight: '20px',
              color: 'var(--color-SecondaryText, #b7bdc6)',
              margin: 0,
            }}
          >
            {desc}
          </p>

          {this.state.errorMessage && (
            <div
              style={{
                fontSize: 12,
                padding: '8px 10px',
                borderRadius: 6,
                background: 'var(--color-SecondaryBg, #0b0e11)',
                border: '1px solid var(--color-Line, #333b47)',
                color: 'var(--color-TertiaryText, #96a0ad)',
                wordBreak: 'break-word',
              }}
            >
              异常详情：{this.state.errorMessage}
            </div>
          )}

          <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', marginTop: 4 }}>
            <button
              type="button"
              onClick={this.handleRetry}
              style={{
                height: 34,
                padding: '0 16px',
                borderRadius: 6,
                border: 'none',
                background: 'var(--color-BtnBg, #fcd535)',
                color: 'var(--color-TextOnYellow, #202630)',
                fontWeight: 600,
                fontSize: 13,
                cursor: 'pointer',
              }}
            >
              重试恢复
            </button>
            {!isGlobal && (
              <button
                type="button"
                onClick={this.handleReloadPage}
                style={{
                  height: 34,
                  padding: '0 14px',
                  borderRadius: 6,
                  border: '1px solid var(--color-Line, #333b47)',
                  background: 'var(--color-Input, #29313d)',
                  color: 'var(--color-PrimaryText, #eaecef)',
                  fontWeight: 500,
                  fontSize: 13,
                  cursor: 'pointer',
                }}
              >
                刷新界面
              </button>
            )}
            {!isGlobal && this.props.onBackHome && (
              <button
                type="button"
                onClick={this.handleBackHome}
                style={{
                  height: 34,
                  padding: '0 14px',
                  borderRadius: 6,
                  border: '1px solid var(--color-Line, #333b47)',
                  background: 'var(--color-Input, #29313d)',
                  color: 'var(--color-PrimaryText, #eaecef)',
                  fontWeight: 500,
                  fontSize: 13,
                  cursor: 'pointer',
                }}
              >
                {this.props.backLabel ?? '返回合约工作台'}
              </button>
            )}
            {(this.props.cacheKeys ?? KNOWN_UI_CACHE_KEYS).length > 0 && (
              <button
                type="button"
                onClick={this.handleClearCacheAndReload}
                style={{
                  height: 34,
                  padding: '0 14px',
                  borderRadius: 6,
                  border: '1px solid var(--color-Line, #333b47)',
                  background: 'var(--color-Input, #29313d)',
                  color: 'var(--color-PrimaryText, #eaecef)',
                  fontWeight: 500,
                  fontSize: 13,
                  cursor: 'pointer',
                }}
              >
                {isGlobal
                  ? '清理视图缓存并刷新'
                  : this.props.onReset
                    ? '清理视图缓存并重试'
                    : '清理视图缓存并刷新'}
              </button>
            )}
          </div>
        </div>
      </div>
    );
  }
}
