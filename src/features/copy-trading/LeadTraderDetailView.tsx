import { useEffect, useMemo, useRef, useState } from 'react';
import './copyTrading.css';
import { formatUserErrorZh } from '../../bridge/formatZh';
import type {
  SparklinePoint,
  TimelineActionKind,
  TraderFullSnapshot,
  WatchedTraderRecord,
  WatchTier,
} from '../../bridge/types';
import { Avatar } from '../../design-system/Avatar';
import { HelpTip } from '../../design-system/HelpTip';
import { handleTablistKeyDown, isImeComposing } from '../../design-system/a11y';
import { copyTextToClipboard } from '../../utils/clipboard';
import {
  formatDateTimeZh,
  formatFixed,
  formatLocaleNumber,
  formatPct,
  formatSignedPct,
  formatSmartPrice,
  formatSmartQty,
  getSignedDisplayTone,
  isDisplayNonNegative,
  isDisplayZero,
  isFiniteNumber,
} from '../../utils/priceFormat';
import {
  formatLeverageSummaryDisplay,
  formatOrderDirection,
  formatPositionSide,
  formatPositionStatus,
  formatTimeRangeZh,
  formatTraderTagEntries,
  snapshotPositionsFetchedAt,
  traderTagColor,
} from './traderDisplay';

interface LeadDetailProps {
  snapshot: TraderFullSnapshot;
  timeRange: string;
  loadingTimeRange?: boolean;
  onChangeTimeRange: (r: string) => void;
  watchedRecord: WatchedTraderRecord | undefined;
  onUpsertWatch: (tier: WatchTier, phoneEnabled: boolean) => Promise<void>;
  onRemoveWatch: () => Promise<void>;
  onBack: () => void;
  onJumpToFuturesChart: (symbol?: string) => void;
  proxyMode?: import('../../bridge/types').ProxyMode;
  focusBackSeq?: number;
  voicePhoneEnabled?: boolean;
  onOpenNotifySettings?: () => void;
}

const DONUT_COLORS = ['#1E80FF', 'var(--color-PrimaryYellow)', 'var(--color-Buy)', 'var(--color-Sell)', '#8C62FF', 'var(--color-EmphasizeText)'];

function formatUsd(n: unknown): string {
  return formatLocaleNumber(n, { minimumFractionDigits: 2, maximumFractionDigits: 2 });
}

function actionLabelAndColor(
  action: TimelineActionKind,
  side: 'Long' | 'Short',
): { text: string; color: string; background: string } {
  const isLong = side === 'Long';
  const s = isLong ? '多' : '空';
  const sideColor = isLong ? 'var(--color-Buy)' : 'var(--color-Sell)';
  const sideBg = isLong ? 'var(--color-DepthBuyBg)' : 'var(--color-DepthSellBg)';
  switch (action) {
    case 'OpenEntry':
      return { text: `首次建${s}`, color: sideColor, background: sideBg };
    case 'AddPosition':
      return { text: `回调加${s}`, color: sideColor, background: sideBg };
    case 'ReduceTakeProfit':
      return { text: `减${s}止盈`, color: 'var(--color-Buy)', background: 'var(--color-DepthBuyBg)' };
    case 'ReduceStopLoss':
      return { text: `减${s}防守`, color: 'var(--color-Sell)', background: 'var(--color-DepthSellBg)' };
    case 'FullClose':
      return { text: `清仓平${s}`, color: 'var(--color-SecondaryText)', background: 'var(--color-Input)' };
  }
}

function formatTimelinePositionQty(
  qty: number,
  symbol: string,
  side: 'Long' | 'Short',
): string {
  const formatted = formatSmartQty(qty, symbol);
  if (!isFiniteNumber(qty) || qty <= 0 || /^0(?:\.0+)?$/.test(formatted)) {
    return formatted;
  }
  return `${side === 'Long' ? '多' : '空'} ${formatted}`;
}

function DualZoneRoiChart({ points }: { points: SparklinePoint[] }) {
  const wrapRef = useRef<HTMLDivElement | null>(null);
  const [chartWidth, setChartWidth] = useState(720);

  useEffect(() => {
    const el = wrapRef.current;
    if (!el) return;
    let rafId: number | null = null;
    const measure = () => {
      const w = Math.round(el.getBoundingClientRect().width);
      if (w >= 200) {
        setChartWidth((prev) => (Math.abs(prev - w) >= 2 ? w : prev));
      }
    };
    const scheduleMeasure = () => {
      if (rafId !== null) return;
      rafId = window.requestAnimationFrame(() => {
        rafId = null;
        measure();
      });
    };
    measure();
    let ro: ResizeObserver | null = null;
    if (typeof ResizeObserver !== 'undefined') {
      ro = new ResizeObserver(scheduleMeasure);
      ro.observe(el);
    }
    window.addEventListener('resize', scheduleMeasure);
    return () => {
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      ro?.disconnect();
      window.removeEventListener('resize', scheduleMeasure);
    };
  }, []);

  const finitePoints = points.filter((p) => Number.isFinite(p.value));
  const chartHeight = 216;
  if (finitePoints.length < 2) {
    return (
      <div ref={wrapRef} style={{ width: '100%', minWidth: 0, marginTop: 10 }}>
        <div
          style={{
            height: chartHeight,
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'center',
            color: 'var(--color-TertiaryText)',
          }}
        >
          暂无历史曲线数据
        </div>
      </div>
    );
  }

  let minVal = 0;
  let maxVal = 0;
  for (const pt of finitePoints) {
    if (pt.value < minVal) minVal = pt.value;
    if (pt.value > maxVal) maxVal = pt.value;
  }
  const span = Math.max(1e-4, maxVal - minVal);
  const yTop = 24;
  const yBot = 192;
  const maxLabel = formatPct(maxVal, 1);
  const minLabel = formatPct(minVal, 1);

  const toY = (v: number) => yBot - ((v - minVal) / span) * (yBot - yTop);
  const zeroY = toY(0);
  const showZeroLabel =
    minVal < 0 && maxVal > 0 && Math.abs(zeroY - yTop) >= 14 && Math.abs(zeroY - yBot) >= 14;
  const maxChars = Math.max(maxLabel.length, minLabel.length, showZeroLabel ? 2 : 0);
  const x0 = Math.max(58, Math.ceil(maxChars * 7.2) + 14);
  const x1 = Math.max(x0 + 60, chartWidth - 16);

  const toX = (i: number) => x0 + (i / (finitePoints.length - 1)) * (x1 - x0);

  return (
    <div ref={wrapRef} style={{ width: '100%', minWidth: 0, marginTop: 10 }}>
      <svg
        viewBox={`0 0 ${chartWidth} ${chartHeight}`}
        style={{ width: '100%', height: chartHeight, display: 'block' }}
      >
        <line
          x1={x0}
          y1={yTop}
          x2={x1}
          y2={yTop}
          stroke="var(--color-LineSubtle)"
          strokeWidth="1"
          vectorEffect="non-scaling-stroke"
        />
        <line
          x1={x0}
          y1={zeroY}
          x2={x1}
          y2={zeroY}
          stroke="var(--color-InputLine)"
          strokeDasharray="3,3"
          strokeWidth="1"
          vectorEffect="non-scaling-stroke"
        />
        <line
          x1={x0}
          y1={yBot}
          x2={x1}
          y2={yBot}
          stroke="var(--color-LineSubtle)"
          strokeWidth="1"
          vectorEffect="non-scaling-stroke"
        />
        <text x={x0 - 6} y={yTop + 4} textAnchor="end" fill="var(--color-TertiaryText)" fontSize="11">
          {maxLabel}
        </text>
        {showZeroLabel && (
          <text x={x0 - 6} y={zeroY + 4} textAnchor="end" fill="var(--color-TertiaryText)" fontSize="11">
            0%
          </text>
        )}
        <text x={x0 - 6} y={yBot + 4} textAnchor="end" fill="var(--color-TertiaryText)" fontSize="11">
          {minLabel}
        </text>
        {finitePoints.slice(0, -1).map((pt, idx) => {
          const next = finitePoints[idx + 1];
          const color = (pt.value + next.value) / 2 >= 0 ? 'var(--color-Buy)' : 'var(--color-Sell)';
          return (
            <line
              key={pt.timestamp_ms + '-' + idx}
              x1={toX(idx)}
              y1={toY(pt.value)}
              x2={toX(idx + 1)}
              y2={toY(next.value)}
              stroke={color}
              strokeWidth="2.2"
              strokeLinecap="round"
              vectorEffect="non-scaling-stroke"
            />
          );
        })}
      </svg>
    </div>
  );
}

function DashedTipLabel({
  label,
  tipLabel,
  tipText,
  asBlock = false,
  alignRight = false,
}: {
  label: string;
  tipLabel?: string;
  tipText: string;
  asBlock?: boolean;
  alignRight?: boolean;
}) {
  return (
    <span
      style={{
        display: 'inline-flex',
        alignItems: 'center',
        gap: 4,
        ...(asBlock ? {} : { minWidth: 0 }),
        ...(alignRight ? { marginLeft: 'auto' } : {}),
      }}
    >
      <span className="dashed-lbl">{label}</span>
      <HelpTip label={tipLabel ?? label} text={tipText} />
    </span>
  );
}

export function LeadTraderDetailView({
  snapshot,
  timeRange,
  loadingTimeRange = false,
  onChangeTimeRange,
  watchedRecord,
  onUpsertWatch,
  onRemoveWatch,
  onBack,
  onJumpToFuturesChart,
  proxyMode,
  focusBackSeq = 0,
  voicePhoneEnabled,
  onOpenNotifySettings,
}: LeadDetailProps) {
  // Only enter loading-placeholder mode while an actual time-range fetch is in flight;
  // once settled, display snapshot.time_range so cards never deadlock in loading state.
  const isPendingRangeSwitch = loadingTimeRange;
  const effectiveDisplayRange = formatTimeRangeZh(
    isPendingRangeSwitch ? timeRange : (snapshot.time_range || timeRange),
    true,
  );
  const pendingTimeRangeZh = formatTimeRangeZh(timeRange, true);
  const [bottomTab, setBottomTab] = useState<'positions' | 'timeline' | 'pos_hist' | 'orders'>(
    'positions',
  );
  const [watchPending, setWatchPending] = useState(false);
  const [watchError, setWatchError] = useState<string | null>(null);
  const [confirmRemoveWatch, setConfirmRemoveWatch] = useState(false);
  const [copyPidState, setCopyPidState] = useState<'idle' | 'copied' | 'failed'>('idle');
  const watchPendingRef = useRef(false);
  const copiedTimerRef = useRef<number | null>(null);
  const copyPidSeqRef = useRef(0);
  const mountedRef = useRef(true);
  const backBtnRef = useRef<HTMLButtonElement | null>(null);
  const joinVipBtnRef = useRef<HTMLButtonElement | null>(null);
  const tierToggleBtnRef = useRef<HTMLButtonElement | null>(null);
  const removeWatchBtnRef = useRef<HTMLButtonElement | null>(null);
  const confirmRemoveCancelBtnRef = useRef<HTMLButtonElement | null>(null);
  const prevConfirmRemoveRef = useRef(false);
  const restoreRemoveFocusRef = useRef(false);
  const pendingWatchFocusTargetRef = useRef<'joined' | 'removed' | null>(null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      copyPidSeqRef.current += 1;
      if (copiedTimerRef.current !== null) {
        window.clearTimeout(copiedTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    if (focusBackSeq > 0) {
      backBtnRef.current?.focus({ preventScroll: true });
    }
  }, [focusBackSeq]);

  useEffect(() => {
    const target = pendingWatchFocusTargetRef.current;
    if (!target || watchPending) return;
    if (target === 'joined' && watchedRecord) {
      pendingWatchFocusTargetRef.current = null;
      tierToggleBtnRef.current?.focus({ preventScroll: true });
    } else if (target === 'removed' && !watchedRecord) {
      pendingWatchFocusTargetRef.current = null;
      joinVipBtnRef.current?.focus({ preventScroll: true });
    }
  }, [watchedRecord, watchPending]);

  useEffect(() => {
    if (!watchedRecord) {
      restoreRemoveFocusRef.current = false;
      setConfirmRemoveWatch(false);
    }
  }, [watchedRecord]);

  useEffect(() => {
    if (confirmRemoveWatch && !prevConfirmRemoveRef.current) {
      confirmRemoveCancelBtnRef.current?.focus({ preventScroll: true });
    } else if (!confirmRemoveWatch && prevConfirmRemoveRef.current && restoreRemoveFocusRef.current) {
      restoreRemoveFocusRef.current = false;
      removeWatchBtnRef.current?.focus({ preventScroll: true });
    }
    prevConfirmRemoveRef.current = confirmRemoveWatch;
  }, [confirmRemoveWatch]);

  const handleCopyPid = async () => {
    if (copiedTimerRef.current !== null) {
      window.clearTimeout(copiedTimerRef.current);
      copiedTimerRef.current = null;
    }
    const seq = ++copyPidSeqRef.current;
    const ok = await copyTextToClipboard(snapshot.portfolio_id);
    if (!mountedRef.current || seq !== copyPidSeqRef.current) return;
    setCopyPidState(ok ? 'copied' : 'failed');
    if (copiedTimerRef.current !== null) window.clearTimeout(copiedTimerRef.current);
    copiedTimerRef.current = window.setTimeout(() => {
      if (mountedRef.current && seq === copyPidSeqRef.current) {
        setCopyPidState('idle');
      }
    }, ok ? 1800 : 2600);
  };

  const runWatchAction = async (
    op: () => Promise<void>,
    focusTransition?: 'joined' | 'removed',
  ) => {
    if (watchPendingRef.current) return;
    watchPendingRef.current = true;
    setWatchPending(true);
    setWatchError(null);
    if (focusTransition) {
      pendingWatchFocusTargetRef.current = focusTransition;
    }
    let succeeded = false;
    try {
      await op();
      succeeded = true;
    } catch (err) {
      if (!mountedRef.current) return;
      pendingWatchFocusTargetRef.current = null;
      setWatchError(formatUserErrorZh(err, { proxyMode }));
    } finally {
      watchPendingRef.current = false;
      if (mountedRef.current) {
        setWatchPending(false);
        if (focusTransition === 'removed') {
          restoreRemoveFocusRef.current = !succeeded;
          setConfirmRemoveWatch(false);
        }
      }
    }
  };

  const levDisplay = formatLeverageSummaryDisplay(snapshot);

  const DEFAULT_DETAIL_LIST_LIMIT = 40;
  const [timelineLimit, setTimelineLimit] = useState<number>(DEFAULT_DETAIL_LIST_LIMIT);
  const [posHistLimit, setPosHistLimit] = useState<number>(DEFAULT_DETAIL_LIST_LIMIT);
  const [ordersLimit, setOrdersLimit] = useState<number>(DEFAULT_DETAIL_LIST_LIMIT);

  useEffect(() => {
    setTimelineLimit(DEFAULT_DETAIL_LIST_LIMIT);
    setPosHistLimit(DEFAULT_DETAIL_LIST_LIMIT);
    setOrdersLimit(DEFAULT_DETAIL_LIST_LIMIT);
    restoreRemoveFocusRef.current = false;
    setConfirmRemoveWatch(false);
  }, [snapshot.portfolio_id]);

  const totalCoinWeight = useMemo(
    () =>
      snapshot.coin_preferences.reduce(
        (acc, c) => acc + (isFiniteNumber(c.ratio_pct) && c.ratio_pct > 0 ? c.ratio_pct : 0),
        0,
      ) || 100,
    [snapshot.coin_preferences],
  );
  let cumulativeDash = 0;

  const primaryStatusLabel = snapshot.position_show ? '公开实盘' : '隐藏穿透';
  const localizedTags = useMemo(() => {
    const redundantDetailTags = new Set(['公开实盘', '隐藏穿透', '隐藏仓位已穿透']);
    return formatTraderTagEntries(snapshot.tags).filter(
      (tag) => !redundantDetailTags.has(tag.label),
    );
  }, [snapshot.tags]);

  return (
    <main className="ct-container">
      <button
        ref={backBtnRef}
        type="button"
        data-testid="ct-back-to-list"
        aria-keyshortcuts="Escape Alt+ArrowLeft"
        title="返回带单列表 (Esc / Alt+←)"
        onClick={onBack}
        style={{
          background: 'none',
          border: 'none',
          color: 'var(--color-SecondaryText)',
          cursor: 'pointer',
          fontSize: 14,
          minHeight: 36,
          padding: '6px 10px 6px 0',
          display: 'inline-flex',
          alignItems: 'center',
          marginBottom: 10,
        }}
      >
        ← 返回带单列表
      </button>

      <div style={{ display: 'flex', alignItems: 'center', gap: 10, marginBottom: 16 }}>
        <span style={{ fontSize: 16, fontWeight: 700 }}>合约跟单</span>
        <span style={{ color: 'var(--color-Line)' }}>|</span>
        <span className="bn-pill-tab active">公域</span>
        {snapshot.status === 'Closed' && (
          <span className="micro-badge" style={{ color: 'var(--color-Sell)' }}>
            项目已关闭
          </span>
        )}
      </div>

      <div
        style={{
          display: 'flex',
          justifyContent: 'space-between',
          alignItems: 'flex-start',
          flexWrap: 'wrap',
          gap: 16,
        }}
      >
        <div style={{ display: 'flex', gap: 16, alignItems: 'center', minWidth: 260, flex: '1 1 260px' }}>
          <Avatar name={snapshot.nickname} url={snapshot.avatar_url} size={64} borderWidth={2} />
          <div style={{ minWidth: 0, flex: 1 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
              <h1 style={{ fontSize: 22, fontWeight: 700, overflowWrap: 'anywhere', margin: 0 }}>{snapshot.nickname}</h1>
              <span className="micro-badge" style={{ color: 'var(--color-PrimaryYellow)' }}>
                {primaryStatusLabel}
              </span>
              {localizedTags.map((tag) => (
                <span
                  key={tag.label}
                  className="micro-badge"
                  title={tag.title}
                  style={
                    traderTagColor(tag.tone)
                      ? { color: traderTagColor(tag.tone) }
                      : undefined
                  }
                >
                  {tag.label}
                </span>
              ))}
            </div>
            <div
              className="num"
              style={{
                display: 'flex',
                gap: 18,
                marginTop: 10,
                color: 'var(--color-TertiaryText)',
                flexWrap: 'wrap',
              }}
            >
              <span>
                跟单人数{' '}
                <b
                  style={{
                    color:
                      snapshot.current_copy_count >= snapshot.max_copy_count &&
                      snapshot.max_copy_count > 0
                        ? 'var(--color-Sell)'
                        : 'var(--color-PrimaryText)',
                  }}
                >
                  {snapshot.current_copy_count}/{snapshot.max_copy_count}
                </b>
              </span>
              <span>
                总跟单人数 <b style={{ color: 'var(--color-PrimaryText)' }}>{snapshot.total_copy_count}</b>
              </span>
              <span>
                历史关闭项目 <b style={{ color: 'var(--color-PrimaryText)' }}>{snapshot.close_lead_count}</b>
              </span>
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                <span>ID {snapshot.portfolio_id}</span>
                <button
                  type="button"
                  className="bn-tiny-btn"
                  aria-label="复制 Portfolio ID"
                  title={copyPidState === 'failed' ? '无法访问剪贴板，请手动选中 ID 复制' : '复制 Portfolio ID'}
                  style={copyPidState === 'failed' ? { color: 'var(--color-Sell)', borderColor: 'var(--color-Sell)' } : undefined}
                  onClick={() => void handleCopyPid()}
                >
                  {copyPidState === 'copied' ? '已复制' : copyPidState === 'failed' ? '复制失败' : '复制ID'}
                </button>
              </span>
            </div>
          </div>
        </div>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 8, minWidth: 210, flex: '0 1 auto' }}>
          {!watchedRecord ? (
            <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
              <button
                ref={joinVipBtnRef}
                type="button"
                className="bn-btn-yellow"
                disabled={watchPending}
                style={{ flex: 1 }}
                onClick={() =>
                  void runWatchAction(() => onUpsertWatch('VipSubSecond', true), 'joined')
                }
              >
                加入重点监控 (1s)
              </button>
              <button
                type="button"
                className="bn-btn-gray"
                disabled={watchPending}
                onClick={() =>
                  void runWatchAction(() => onUpsertWatch('StandardSilent', false), 'joined')
                }
              >
                观察池
              </button>
              <HelpTip
                label="监控档位区别"
                placement="left"
                text="重点监控 (1s)：每秒轮询开平仓变化并默认开启该带单员语音电话直呼；观察池 (15s)：每 15 秒静默轮询并弹窗记录，不自动拨打电话。"
              />
            </div>
          ) : (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
              <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                <button
                  ref={tierToggleBtnRef}
                  type="button"
                  disabled={watchPending}
                  className={
                    watchedRecord.tier === 'VipSubSecond' ? 'bn-btn-yellow' : 'bn-btn-gray'
                  }
                  style={{ flex: 1 }}
                  onClick={() => {
                    restoreRemoveFocusRef.current = false;
                    setConfirmRemoveWatch(false);
                    void runWatchAction(() =>
                      onUpsertWatch(
                        watchedRecord.tier === 'VipSubSecond' ? 'StandardSilent' : 'VipSubSecond',
                        watchedRecord.phone_call_enabled,
                      ),
                    );
                  }}
                >
                  {watchedRecord.tier === 'VipSubSecond' ? '重点监控中 (1s)' : '观察池 (15s)'}
                </button>
                {confirmRemoveWatch ? (
                  <div
                    data-inline-confirm="unwatch"
                    style={{ display: 'inline-flex', gap: 6, alignItems: 'center' }}
                    onKeyDown={(e) => {
                      if (watchPending || isImeComposing(e)) return;
                      if (e.key === 'Escape') {
                        e.preventDefault();
                        e.stopPropagation();
                        e.nativeEvent?.stopImmediatePropagation?.();
                        restoreRemoveFocusRef.current = true;
                        setConfirmRemoveWatch(false);
                      }
                    }}
                  >
                    <button
                      type="button"
                      className="bn-btn-gray"
                      disabled={watchPending}
                      style={
                        watchPending
                          ? undefined
                          : { color: 'var(--color-Sell)', borderColor: 'var(--color-Sell)', fontWeight: 700 }
                      }
                      onClick={() => {
                        restoreRemoveFocusRef.current = false;
                        void runWatchAction(onRemoveWatch, 'removed');
                      }}
                    >
                      {watchPending ? '移除中...' : '确认移除'}
                    </button>
                    <button
                      ref={confirmRemoveCancelBtnRef}
                      type="button"
                      className="bn-btn-gray"
                      disabled={watchPending}
                      onClick={() => {
                        restoreRemoveFocusRef.current = true;
                        setConfirmRemoveWatch(false);
                      }}
                    >
                      取消
                    </button>
                  </div>
                ) : (
                  <button
                    ref={removeWatchBtnRef}
                    type="button"
                    className="bn-btn-gray"
                    disabled={watchPending}
                    onClick={() => setConfirmRemoveWatch(true)}
                  >
                    取消监控
                  </button>
                )}
              </div>
              <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
                <input
                  type="checkbox"
                  disabled={watchPending}
                  checked={watchedRecord.phone_call_enabled}
                  onChange={(e) => {
                    const checked = e.target.checked;
                    restoreRemoveFocusRef.current = false;
                    setConfirmRemoveWatch(false);
                    void runWatchAction(() => onUpsertWatch(watchedRecord.tier, checked));
                  }}
                  style={{ accentColor: '#FCD535' }}
                />
                <span style={{ color: 'var(--color-SecondaryText)' }}>开平仓触发国内语音电话直呼</span>
              </label>
              {watchedRecord.phone_call_enabled && voicePhoneEnabled === false && (
                <div style={{ fontSize: 11, color: 'var(--color-PrimaryYellow)', display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                  <span>全局语音电话总开关当前未开启，需在设置启用后才拨号</span>
                  {onOpenNotifySettings && (
                    <button type="button" className="bn-tiny-btn" onClick={onOpenNotifySettings}>
                      去开启
                    </button>
                  )}
                </div>
              )}
            </div>
          )}
          {watchError && (
            <div
              role="alert"
              style={{
                padding: '6px 8px',
                borderRadius: 6,
                background: 'var(--color-DepthSellBg)',
                border: '1px solid var(--color-Sell)',
                color: 'var(--color-Sell)',
                fontSize: 11,
              }}
            >
              {watchError}
            </div>
          )}
          <button
            type="button"
            className="bn-btn-gray"
            style={{ width: '100%' }}
            onClick={() => onJumpToFuturesChart()}
          >
            在合约K线叠图与算仓查看
          </button>
        </div>
      </div>

      {/* Exact 384px + 792px Two-Row Grid */}
      <div className="ld-grid num">
        <div className="ld-card">
          <div
            style={{
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              marginBottom: 18,
            }}
          >
            <span style={{ fontSize: 18, fontWeight: 700 }}>项目表现</span>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
              {isPendingRangeSwitch && (
                <span style={{ fontSize: 11, color: 'var(--color-PrimaryYellow)' }}>
                  正在加载 {pendingTimeRangeZh}...
                </span>
              )}
              <select
                aria-label="统计周期"
                className="ct-select"
                style={{ height: 30, fontSize: 12 }}
                value={timeRange}
                onChange={(e) => onChangeTimeRange(e.target.value)}
              >
                <option value="7D">7 天</option>
                <option value="30D">30 天</option>
                <option value="90D">90 天</option>
              </select>
            </div>
          </div>
          <div style={{ display: 'flex', justifyContent: 'space-between', marginBottom: 18 }}>
            <div>
              <DashedTipLabel
                asBlock
                label="收益率"
                tipText="统计周期内带单账户净值的累计回报百分比；仅代表历史表现，不代表未来收益。"
              />
              <div
                style={{
                  fontSize: 20,
                  fontWeight: 700,
                  color:
                    !isPendingRangeSwitch && isFiniteNumber(snapshot.roi_30d)
                      ? isDisplayNonNegative(snapshot.roi_30d, 2)
                        ? 'var(--color-Buy)'
                        : 'var(--color-Sell)'
                      : 'var(--color-SecondaryText)',
                  marginTop: 4,
                }}
              >
                {isPendingRangeSwitch ? '--' : formatSignedPct(snapshot.roi_30d, 2)}
              </div>
            </div>
            <div style={{ textAlign: 'right' }}>
              <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                <DashedTipLabel
                  asBlock
                  alignRight
                  label="盈亏"
                  tipLabel="带单员盈亏"
                  tipText="带单员自己账户在统计周期内的已实现与未实现净盈亏金额（USDT），区别于跟单者盈亏。"
                />
              </div>
              <div
                style={{
                  fontSize: 20,
                  fontWeight: 700,
                  color: !isPendingRangeSwitch
                    ? getSignedDisplayTone(snapshot.pnl_30d, 2, snapshot.roi_30d, 2).color
                    : 'var(--color-SecondaryText)',
                  marginTop: 4,
                }}
              >
                {!isPendingRangeSwitch && isFiniteNumber(snapshot.pnl_30d)
                  ? `${getSignedDisplayTone(snapshot.pnl_30d, 2, snapshot.roi_30d, 2).prefix}${formatUsd(snapshot.pnl_30d)} USDT`
                  : '--'}
              </div>
            </div>
          </div>
          <div style={{ display: 'flex', flexDirection: 'column', gap: 13, fontSize: 13 }}>
            <div style={{ display: 'flex', justifyContent: 'space-between', flexWrap: 'wrap', gap: 12 }}>
              <DashedTipLabel
                label="跟单者盈亏"
                tipText="所有跟随该带单员的跟单用户合计赚取或亏损的金额；带单员自己赚钱时，跟单者仍可能因滑点、分批进出或本金比例差异而亏损。"
              />
              <b
                style={{
                  color: !isPendingRangeSwitch
                    ? getSignedDisplayTone(snapshot.copier_pnl_usdt, 2).color
                    : 'var(--color-SecondaryText)',
                }}
              >
                {!isPendingRangeSwitch && isFiniteNumber(snapshot.copier_pnl_usdt)
                  ? `${getSignedDisplayTone(snapshot.copier_pnl_usdt, 2).prefix}${formatUsd(snapshot.copier_pnl_usdt)} USDT`
                  : '--'}
              </b>
            </div>
            <div style={{ display: 'flex', justifyContent: 'space-between', flexWrap: 'wrap', gap: 12 }}>
              <DashedTipLabel
                label="夏普比率"
                tipText="衡量承担每单位波动风险换取的超额收益；数值越高通常代表收益越稳健，大于 1.5 较优，负值说明跑输无风险基准。"
              />
              <b>{isPendingRangeSwitch ? '--' : formatFixed(snapshot.sharp_ratio, 2)}</b>
            </div>
            <div style={{ display: 'flex', justifyContent: 'space-between', flexWrap: 'wrap', gap: 12 }}>
              <DashedTipLabel
                label="最大回撤"
                tipText="统计周期内账户净值从最高点跌到后续最低点的最大跌幅百分比；数值越小代表抗风险与回撤控制能力越强。"
              />
              <b>{isPendingRangeSwitch ? '--' : formatPct(snapshot.mdd_30d, 2)}</b>
            </div>
            <div style={{ display: 'flex', justifyContent: 'space-between', flexWrap: 'wrap', gap: 12 }}>
              <DashedTipLabel
                label="胜率"
                tipText="盈利平仓单数占总已平仓单数的比例；高胜率若伴随单笔大亏仍可能总体亏损，需结合最大回撤与盈亏比一起看。"
              />
              <b>{isPendingRangeSwitch ? '--' : formatPct(snapshot.win_rate_30d, 2)}</b>
            </div>
            <div style={{ display: 'flex', justifyContent: 'space-between', flexWrap: 'wrap', gap: 12 }}>
              <DashedTipLabel
                label="获胜仓位"
                tipText="统计周期内最终以正收益平仓结算的仓位笔数。"
              />
              <b>{isPendingRangeSwitch ? '--' : snapshot.win_orders}</b>
            </div>
            <div style={{ display: 'flex', justifyContent: 'space-between', flexWrap: 'wrap', gap: 12 }}>
              <DashedTipLabel
                label="总仓位数量"
                tipText="统计周期内带单员已完成开平仓结算的全部仓位笔数。"
              />
              <b>{isPendingRangeSwitch ? '--' : snapshot.total_orders}</b>
            </div>
          </div>
        </div>

        <div className="ld-card" style={{ display: 'flex', flexDirection: 'column', justifyContent: 'space-between' }}>
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
            <span className="bn-pill-tab active" style={{ height: 30, padding: '0 14px', fontSize: 13 }}>
              收益率走势
            </span>
            <span style={{ color: isPendingRangeSwitch ? 'var(--color-PrimaryYellow)' : 'var(--color-TertiaryText)', fontSize: isPendingRangeSwitch ? 12 : undefined }}>
              {isPendingRangeSwitch ? `切换至 ${pendingTimeRangeZh} 加载中...` : effectiveDisplayRange}
            </span>
          </div>
          {isPendingRangeSwitch ? (
            <div
              style={{
                height: 220,
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'center',
                color: 'var(--color-SecondaryText)',
                fontSize: 13,
              }}
            >
              正在加载 {pendingTimeRangeZh} 收益率走势...
            </div>
          ) : (
            <DualZoneRoiChart points={snapshot.roi_curve} />
          )}
        </div>

        <div className="ld-card">
          <div style={{ fontSize: 18, fontWeight: 700, marginBottom: 18 }}>带单员总览</div>
          <div style={{ display: 'flex', flexDirection: 'column', gap: 13, fontSize: 13 }}>
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'baseline', flexWrap: 'wrap', gap: 12 }}>
              <DashedTipLabel
                label="资产管理规模"
                tipText="带单员自有保证金与名义带单资产合计规模，反映策略体量，不等于带单员个人可用于抗爆仓的自有保证金。"
              />
              <b style={{ marginLeft: 'auto', textAlign: 'right' }}>{formatUsd(snapshot.aum_usdt)} USDT</b>
            </div>
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'baseline', flexWrap: 'wrap', gap: 12 }}>
              <DashedTipLabel
                label="跟单者总资产"
                tipText="当前所有正在跟随该带单员的跟单账户资金总额；规模过大时开平仓更容易产生滑点。"
              />
              <b style={{ marginLeft: 'auto', textAlign: 'right' }}>{formatUsd(snapshot.copy_aum_usdt)} USDT</b>
            </div>
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'baseline', flexWrap: 'wrap', gap: 12 }}>
              <DashedTipLabel
                label="带单保证金余额 (实时净值)"
                tipText="带单员当前带单账户中真正可用于抗波动、防爆仓的实时保证金净值（含未实现盈亏），算仓对标以此为准。"
              />
              <b style={{ marginLeft: 'auto', textAlign: 'right' }}>{formatUsd(snapshot.margin_balance_usdt)} USDT</b>
            </div>
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'baseline', flexWrap: 'wrap', gap: 12 }}>
              <DashedTipLabel
                label="名义杠杆 (总仓位÷静态本金)"
                tipText="全部持仓名义价值除以初始静态本金；若本金已被大幅提取只留浮盈持仓，可能显示为纯浮盈 (∞)。"
              />
              <b style={{ color: levDisplay.nominalColor, marginLeft: 'auto', textAlign: 'right' }}>
                {levDisplay.nominalText}
              </b>
            </div>
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'baseline', flexWrap: 'wrap', gap: 12 }}>
              <DashedTipLabel
                label="实际动态杠杆 (总仓位÷实时净值)"
                tipText="全部持仓名义价值除以当前实时保证金净值，直接决定真实爆仓风险（一般 ≥ 10x 属于高危杠杆）。"
              />
              <b
                style={{
                  color: levDisplay.effectiveColor,
                  marginLeft: 'auto',
                  textAlign: 'right',
                }}
              >
                {levDisplay.effectiveText}
              </b>
            </div>
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'baseline', flexWrap: 'wrap', gap: 12 }}>
              <DashedTipLabel
                label="分润比例"
                tipText="跟单产生净盈利时，需按该比例分成给带单员作为带单报酬。"
              />
              <b style={{ marginLeft: 'auto', textAlign: 'right' }}>{formatPct(snapshot.profit_sharing_rate, 2)}</b>
            </div>
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'baseline', flexWrap: 'wrap', gap: 12 }}>
              <DashedTipLabel
                label="最小跟单金额"
                tipText="跟随该带单员所需投入的最低保证金门槛（USDT）。"
              />
              <b style={{ marginLeft: 'auto', textAlign: 'right' }}>
                {isFiniteNumber(snapshot.min_copy_usdt) ? `${formatFixed(snapshot.min_copy_usdt, 0)} USDT` : '--'}
              </b>
            </div>
          </div>
        </div>

        <div className="ld-card">
          <div
            style={{
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              marginBottom: 18,
            }}
          >
            <span style={{ fontSize: 18, fontWeight: 700 }}>资产偏好</span>
            <span style={{ color: isPendingRangeSwitch ? 'var(--color-PrimaryYellow)' : 'var(--color-TertiaryText)', fontSize: isPendingRangeSwitch ? 12 : undefined }}>
              {isPendingRangeSwitch ? `切换至 ${pendingTimeRangeZh} 加载中...` : effectiveDisplayRange}
            </span>
          </div>
          {isPendingRangeSwitch ? (
            <div
              style={{
                height: 156,
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'center',
                color: 'var(--color-SecondaryText)',
                fontSize: 13,
              }}
            >
              正在加载 {pendingTimeRangeZh} 资产偏好...
            </div>
          ) : snapshot.coin_preferences.length === 0 ? (
            <div
              style={{
                height: 156,
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'center',
                color: 'var(--color-TertiaryText)',
                fontSize: 13,
                textAlign: 'center',
                padding: '0 12px',
              }}
            >
              暂无 {effectiveDisplayRange} 成交资产偏好分布数据
            </div>
          ) : (
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-around', flexWrap: 'wrap', gap: 16 }}>
              <svg width="156" height="156" viewBox="0 0 42 42">
                <circle cx="21" cy="21" r="15.915" fill="transparent" stroke="var(--color-Input)" strokeWidth="6" />
                {snapshot.coin_preferences.slice(0, 6).map((coin, idx) => {
                  const safeRatio = isFiniteNumber(coin.ratio_pct) && coin.ratio_pct > 0 ? coin.ratio_pct : 0;
                  const pct = (safeRatio / totalCoinWeight) * 100;
                  const offset = 25 - cumulativeDash;
                  cumulativeDash += pct;
                  return (
                    <circle
                      key={coin.asset}
                      cx="21"
                      cy="21"
                      r="15.915"
                      fill="transparent"
                      stroke={DONUT_COLORS[idx % DONUT_COLORS.length]}
                      strokeWidth="6"
                      strokeDasharray={`${pct} ${100 - pct}`}
                      strokeDashoffset={offset}
                    />
                  );
                })}
              </svg>
              <div style={{ display: 'grid', gridTemplateColumns: 'minmax(0, 1fr) minmax(0, 1fr)', gap: '12px 24px', fontSize: 12 }}>
                {snapshot.coin_preferences.slice(0, 6).map((coin, idx) => (
                  <div key={coin.asset}>
                    <div
                      style={{
                        width: 12,
                        height: 3,
                        background: DONUT_COLORS[idx % DONUT_COLORS.length],
                        marginBottom: 4,
                      }}
                    />
                    <b>
                      {coin.asset} {formatPct(coin.ratio_pct, 2)}
                    </b>
                  </div>
                ))}
              </div>
            </div>
          )}
        </div>
      </div>

      {/* Bottom 40px Tabs: Penetrated Positions + Visual Operation Timeline */}
      <div
        style={{
          marginTop: 24,
          background: 'var(--color-BasicBg)',
          border: '1px solid var(--color-Line)',
          borderRadius: 16,
          overflow: 'hidden',
        }}
      >
        <div
          className="bn-line-tabs"
          role="tablist"
          aria-label="带单员详情标签页"
          onKeyDown={handleTablistKeyDown}
        >
          <button
            type="button"
            role="tab"
            aria-selected={bottomTab === 'positions'}
            tabIndex={bottomTab === 'positions' ? 0 : -1}
            className={`bn-line-tab num ${bottomTab === 'positions' ? 'active' : ''}`}
            onClick={() => setBottomTab('positions')}
          >
            仓位 ({snapshot.positions.length} · {snapshot.position_show ? '公开' : '隐藏已穿透'})
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={bottomTab === 'timeline'}
            tabIndex={bottomTab === 'timeline' ? 0 : -1}
            className={`bn-line-tab num ${bottomTab === 'timeline' ? 'active' : ''}`}
            onClick={() => setBottomTab('timeline')}
          >
            操作时间线 ({snapshot.timeline.length})
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={bottomTab === 'pos_hist'}
            tabIndex={bottomTab === 'pos_hist' ? 0 : -1}
            className={`bn-line-tab num ${bottomTab === 'pos_hist' ? 'active' : ''}`}
            onClick={() => setBottomTab('pos_hist')}
          >
            仓位历史记录 ({snapshot.position_history.length})
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={bottomTab === 'orders'}
            tabIndex={bottomTab === 'orders' ? 0 : -1}
            className={`bn-line-tab num ${bottomTab === 'orders' ? 'active' : ''}`}
            onClick={() => setBottomTab('orders')}
          >
            最新操作记录 ({snapshot.recent_orders.length})
          </button>
        </div>

        {bottomTab === 'positions' && (() => {
          const positionsFetchedAt = snapshotPositionsFetchedAt(snapshot);
          const staleAgeMs = Date.now() - positionsFetchedAt;
          return (
          <div>
            {Number.isFinite(positionsFetchedAt) &&
              positionsFetchedAt > 0 &&
              staleAgeMs > 120_000 && (
                <div
                  role="status"
                  style={{
                    padding: '6px 14px',
                    fontSize: 11,
                    color: 'var(--color-PrimaryYellow)',
                    background: 'rgba(252, 213, 53, 0.08)',
                    borderBottom: '1px solid var(--color-Line)',
                  }}
                >
                  当前仓位数据更新于 {Math.max(2, Math.floor(staleAgeMs / 60_000))} 分钟前（非最新实时快照，请检查网络连通或稍后刷新）
                </div>
              )}
          <div className="bn-table-scroll">
            <table className="bn-tbl num">
              <thead>
                <tr>
                  <th>合约</th>
                  <th>方向</th>
                  <th className="num-col">面板杠杆</th>
                  <th className="num-col">持仓数量</th>
                  <th className="num-col">
                    <span style={{ display: 'inline-flex', alignItems: 'center', justifyContent: 'flex-end', gap: 4 }}>
                      <span>开仓均价</span>
                      <HelpTip
                        label="当前移动开仓均价"
                        text="按近期公开成交逐笔回放推算的当前持仓移动平均成本价（加仓会重算，减仓不变）；非历史仓位累计均值。"
                      />
                    </span>
                  </th>
                  <th className="num-col">标记价格</th>
                  <th className="num-col">未实现盈亏 (回报率)</th>
                </tr>
              </thead>
              <tbody>
                {snapshot.positions.map((pos) => (
                  <tr key={pos.symbol + '-' + pos.side}>
                    <td style={{ whiteSpace: 'nowrap' }}>
                      <button
                        type="button"
                        className="ar-sym-btn"
                        title={`跳转 ${pos.symbol} K线`}
                        onClick={() => onJumpToFuturesChart(pos.symbol)}
                      >
                        <b>{pos.symbol}</b>
                      </button>{' '}
                      <span className="micro-badge">永续</span>
                    </td>
                    <td style={{ whiteSpace: 'nowrap', color: pos.side === 'Long' ? 'var(--color-Buy)' : 'var(--color-Sell)' }}>
                      {pos.side === 'Long' ? '做多' : '做空'}
                    </td>
                    <td className="num-col" style={{ whiteSpace: 'nowrap' }}>
                      {isFiniteNumber(pos.leverage) ? (
                        `${pos.leverage_inferred ? '~' : ''}${pos.leverage}x`
                      ) : (
                        <span
                          style={{ color: 'var(--color-SecondaryText)' }}
                          title="全仓模式未返回面板杠杆，保证金回报率按默认 10x 估算"
                        >
                          全仓 (按10x估回报率)
                        </span>
                      )}
                    </td>
                    <td className="num-col" style={{ whiteSpace: 'nowrap', color: pos.side === 'Long' ? 'var(--color-Buy)' : 'var(--color-Sell)' }}>
                      {pos.side === 'Long' ? '+' : '-'}
                      {formatSmartQty(pos.qty, pos.symbol)}
                    </td>
                    <td className="num-col" style={{ whiteSpace: 'nowrap' }}>{formatSmartPrice(pos.entry_price, undefined, pos.symbol)}</td>
                    <td className="num-col" style={{ whiteSpace: 'nowrap' }}>{formatSmartPrice(pos.mark_price, undefined, pos.symbol)}</td>
                    <td
                      className="num-col"
                      style={{
                        whiteSpace: 'nowrap',
                        color: getSignedDisplayTone(pos.unrealized_pnl, 2, pos.roe_pct, 2).color,
                        fontWeight: 600,
                      }}
                    >
                      {isFiniteNumber(pos.unrealized_pnl)
                        ? `${getSignedDisplayTone(pos.unrealized_pnl, 2, pos.roe_pct, 2).prefix}${formatUsd(pos.unrealized_pnl)} USDT`
                        : '--'}{' '}
                      ({formatSignedPct(pos.roe_pct, 2)})
                    </td>
                  </tr>
                ))}
                {snapshot.positions.length === 0 && (
                  <tr>
                    <td colSpan={7} style={{ color: 'var(--color-TertiaryText)', padding: 24 }}>
                      当前空仓（近 60 天公开成交回放与历史仓位校准均无未平仓头寸）
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
          </div>
          </div>
          );
        })()}

        {bottomTab === 'timeline' && (
          <div className="num" style={{ padding: '18px 22px', display: 'flex', flexDirection: 'column', gap: 12 }}>
            {snapshot.timeline.slice(0, timelineLimit).map((node) => {
              const badge = actionLabelAndColor(node.action, node.side);
              const timeStr = formatDateTimeZh(node.end_time_ms);
              return (
                <div
                  key={node.id}
                  style={{
                    background: 'var(--color-CardBg)',
                    border: '1px solid var(--color-Line)',
                    borderRadius: 10,
                    padding: '14px 18px',
                    display: 'flex',
                    justifyContent: 'space-between',
                    alignItems: 'center',
                    flexWrap: 'wrap',
                    gap: 10,
                  }}
                >
                  <div>
                    <span
                      className="micro-badge"
                      style={{ color: badge.color, background: badge.background, fontWeight: 700 }}
                    >
                      {badge.text}
                      {node.fill_count > 1 ? ` (合并${node.fill_count}笔成交)` : ''}
                    </span>
                    <button
                      type="button"
                      className="ar-sym-btn"
                      style={{ marginLeft: 8, fontSize: 14, fontWeight: 700 }}
                      title={`跳转 ${node.symbol} K线`}
                      onClick={() => onJumpToFuturesChart(node.symbol)}
                    >
                      {node.symbol} 永续
                    </button>
                    <div style={{ color: 'var(--color-SecondaryText)', marginTop: 5 }}>
                      {timeStr} · 成交数量 {formatSmartQty(node.total_qty, node.symbol)} @ 均价{' '}
                      {formatSmartPrice(node.avg_price, undefined, node.symbol)}
                    </div>
                  </div>
                  <div style={{ textAlign: 'right' }}>
                    {isFiniteNumber(node.realized_pnl) && Math.abs(node.realized_pnl) > 1e-4 ? (() => {
                      const realizedTone = getSignedDisplayTone(node.realized_pnl, 2);
                      return (
                        <b
                          style={{
                            fontSize: 14,
                            color: realizedTone.color,
                          }}
                        >
                          已锁盈亏 {realizedTone.prefix}
                          {formatUsd(node.realized_pnl)} USDT
                        </b>
                      );
                    })() : (
                      <b>
                        持仓 {formatTimelinePositionQty(node.qty_before, node.symbol, node.side)} →{' '}
                        {formatTimelinePositionQty(node.qty_after, node.symbol, node.side)}
                      </b>
                    )}
                    <div style={{ color: 'var(--color-TertiaryText)', marginTop: 3 }}>
                      动作后仓位 {formatTimelinePositionQty(node.qty_after, node.symbol, node.side)}
                      {isFiniteNumber(node.avg_cost_after) && node.avg_cost_after > 0
                        ? ` · 持仓均价 ${formatSmartPrice(node.avg_cost_after, undefined, node.symbol)}`
                        : ''}
                    </div>
                  </div>
                </div>
              );
            })}
            {snapshot.timeline.length > timelineLimit && (
              <div style={{ display: 'flex', justifyContent: 'center', paddingTop: 4 }}>
                <button
                  type="button"
                  className="bn-tiny-btn"
                  onClick={() => setTimelineLimit((n) => n + DEFAULT_DETAIL_LIST_LIMIT)}
                >
                  展开更多时间线（剩余 {snapshot.timeline.length - timelineLimit} 条）
                </button>
              </div>
            )}
            {snapshot.timeline.length === 0 && (
              <div style={{ color: 'var(--color-TertiaryText)' }}>暂无近期操作记录</div>
            )}
          </div>
        )}

        {bottomTab === 'pos_hist' && (
          <div className="bn-table-scroll">
            <table className="bn-tbl num">
              <thead>
                <tr>
                  <th>合约</th>
                  <th>方向</th>
                  <th className="num-col">面板杠杆</th>
                  <th className="num-col">
                    <span style={{ display: 'inline-flex', alignItems: 'center', justifyContent: 'flex-end', gap: 4 }}>
                      <span>开仓均价</span>
                      <HelpTip
                        label="历史开仓参考均价"
                        text="币安历史仓位记录中的累计开仓参考均价，仅反映历史已平仓周期统计，绝不覆盖当前持仓移动均价。"
                      />
                    </span>
                  </th>
                  <th className="num-col">平仓均价</th>
                  <th className="num-col">已实现盈亏</th>
                  <th>状态</th>
                </tr>
              </thead>
              <tbody>
                {snapshot.position_history.slice(0, posHistLimit).map((ph, idx) => (
                  <tr key={ph.symbol + '-' + ph.opened_ms + '-' + idx}>
                    <td style={{ whiteSpace: 'nowrap' }}>
                      <button
                        type="button"
                        className="ar-sym-btn"
                        title={`跳转 ${ph.symbol} K线`}
                        onClick={() => onJumpToFuturesChart(ph.symbol)}
                      >
                        <b>{ph.symbol}</b>
                      </button>
                    </td>
                    <td style={{ whiteSpace: 'nowrap' }}>{formatPositionSide(ph.side)}</td>
                    <td className="num-col" style={{ whiteSpace: 'nowrap' }}>{isFiniteNumber(ph.leverage) ? `${ph.leverage}x` : '--'}</td>
                    <td className="num-col" style={{ whiteSpace: 'nowrap' }}>{formatSmartPrice(ph.avg_cost, undefined, ph.symbol)}</td>
                    <td className="num-col" style={{ whiteSpace: 'nowrap' }}>{formatSmartPrice(ph.avg_close_price, undefined, ph.symbol)}</td>
                    <td
                      className="num-col"
                      style={{
                        whiteSpace: 'nowrap',
                        color: getSignedDisplayTone(ph.closing_pnl, 2).color,
                      }}
                    >
                      {isFiniteNumber(ph.closing_pnl)
                        ? `${getSignedDisplayTone(ph.closing_pnl, 2).prefix}${formatUsd(ph.closing_pnl)} USDT`
                        : '--'}
                    </td>
                    <td style={{ whiteSpace: 'nowrap' }}><span className="micro-badge">{formatPositionStatus(ph.status)}</span></td>
                  </tr>
                ))}
                {snapshot.position_history.length === 0 && (
                  <tr>
                    <td colSpan={7} style={{ color: 'var(--color-TertiaryText)', padding: 24 }}>
                      暂无近期历史仓位记录（可能未公开历史仓位或近周期无平仓）
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
            {snapshot.position_history.length > posHistLimit && (
              <div style={{ display: 'flex', justifyContent: 'center', padding: '10px 0' }}>
                <button
                  type="button"
                  className="bn-tiny-btn"
                  onClick={() => setPosHistLimit((n) => n + DEFAULT_DETAIL_LIST_LIMIT)}
                >
                  展开更多历史仓位（剩余 {snapshot.position_history.length - posHistLimit} 条）
                </button>
              </div>
            )}
          </div>
        )}

        {bottomTab === 'orders' && (
          <div className="bn-table-scroll">
            <table className="bn-tbl num">
              <thead>
                <tr>
                  <th>时间</th>
                  <th>合约</th>
                  <th>方向</th>
                  <th className="num-col">成交数量</th>
                  <th className="num-col">成交均价</th>
                  <th className="num-col">已实现盈亏</th>
                </tr>
              </thead>
              <tbody>
                {snapshot.recent_orders.slice(0, ordersLimit).map((ord, idx) => (
                  <tr key={ord.symbol + '-' + ord.order_update_time_ms + '-' + idx}>
                    <td style={{ whiteSpace: 'nowrap' }}>{formatDateTimeZh(ord.order_update_time_ms)}</td>
                    <td style={{ whiteSpace: 'nowrap' }}>
                      <button
                        type="button"
                        className="ar-sym-btn"
                        title={`跳转 ${ord.symbol} K线`}
                        onClick={() => onJumpToFuturesChart(ord.symbol)}
                      >
                        <b>{ord.symbol}</b>
                      </button>
                    </td>
                    <td style={{ whiteSpace: 'nowrap' }}>{formatOrderDirection(ord.side, ord.position_side)}</td>
                    <td className="num-col" style={{ whiteSpace: 'nowrap' }}>{formatSmartQty(ord.executed_qty, ord.symbol)}</td>
                    <td className="num-col" style={{ whiteSpace: 'nowrap' }}>{formatSmartPrice(ord.avg_price, undefined, ord.symbol)}</td>
                    <td
                      className="num-col"
                      style={{
                        whiteSpace: 'nowrap',
                        color: isFiniteNumber(ord.total_pnl) && !isDisplayZero(ord.total_pnl, 2)
                          ? isDisplayNonNegative(ord.total_pnl, 2)
                            ? 'var(--color-Buy)'
                            : 'var(--color-Sell)'
                          : 'var(--color-SecondaryText)',
                      }}
                    >
                      {isFiniteNumber(ord.total_pnl) && !isDisplayZero(ord.total_pnl, 2)
                        ? `${isDisplayNonNegative(ord.total_pnl, 2) ? '+' : ''}${formatUsd(ord.total_pnl)}`
                        : '--'}
                    </td>
                  </tr>
                ))}
                {snapshot.recent_orders.length === 0 && (
                  <tr>
                    <td colSpan={6} style={{ color: 'var(--color-TertiaryText)', padding: 24 }}>
                      暂无最新公开成交记录
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
            {snapshot.recent_orders.length > ordersLimit && (
              <div style={{ display: 'flex', justifyContent: 'center', padding: '10px 0' }}>
                <button
                  type="button"
                  className="bn-tiny-btn"
                  onClick={() => setOrdersLimit((n) => n + DEFAULT_DETAIL_LIST_LIMIT)}
                >
                  展开更多成交明细（剩余 {snapshot.recent_orders.length - ordersLimit} 条）
                </button>
              </div>
            )}
          </div>
        )}
      </div>
    </main>
  );
}
