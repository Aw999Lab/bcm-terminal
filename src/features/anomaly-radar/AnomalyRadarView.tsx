import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import './anomalyRadar.css';
import { formatUserErrorZh } from '../../bridge/formatZh';
import { HelpTip, dismissHelpTips } from '../../design-system/HelpTip';
import {
  handleSearchInputKeyDown,
  handleTablistKeyDown,
  hasModifierKey,
  isImeComposing,
  tryFocusSearchInput,
} from '../../design-system/a11y';
import type {
  AnomalyKind,
  AnomalyRuleConfig,
  AnomalyWsStatus,
  BcmBridge,
  DerivativesOverview,
  ElfAnomalyItem,
  LiquidationOrderTick,
  PriceAlertRule,
  PriceCondition,
} from '../../bridge/types';
import { type AnomalyStore, useAnomalyStream } from '../../stores/anomalyStore';
import { type TickerStore, useTicker } from '../../stores/tickerStore';
import {
  buildOiChartModel,
  formatLiqTapeNotionalUsd,
  formatOiCompactDollar,
  formatOiTimestamp,
  formatSignedCompactUsd,
  formatSignedPct,
  formatThresholdUsdCompact,
  pickNearestOiPointIndex,
  type OiChartModel,
} from './oiChartMath';
import {
  dedupeExtremeFundingBySymbol,
  isElfItemBullish,
  sortElfAnomaliesDesc,
} from './elfFeed';
import {
  computeAnnualizedFundingPct,
  getFundingRateVisualMeta,
  sanitizeFundingIntervalHours,
} from './fundingMath';
import {
  formatFixed,
  formatPct,
  formatSignedPct as formatBaseSignedPct,
  formatSmartPrice,
  formatTimeZh,
  isDisplayNegative,
  isDisplayNonNegative,
  isFiniteNumber,
  parseStrictDecimal,
  smartPriceDecimals,
} from '../../utils/priceFormat';
import {
  FUTURES_SYMBOL_FORMAT_ERROR,
  FUTURES_SYMBOL_INPUT_MAX_LEN,
  mapSymbolToUsdmChart,
  resolveFuturesSymbolInput,
} from '../../utils/symbolInput';

import type { ProxyMode } from '../../bridge/types';
import { FundingCountdown } from '../../design-system/FundingCountdown';

interface AnomalyRadarProps {
  bridge: BcmBridge;
  activeSymbol?: string;
  initialSubTabRequest?: { tab: 'dashboard' | 'rules'; seq: number };
  onChangeSymbol?: (symbol: string) => void;
  onJumpToFuturesChart?: (symbol: string) => void;
  elfItems: ElfAnomalyItem[];
  liveLiqs?: LiquidationOrderTick[];
  anomalyWsStatus?: AnomalyWsStatus | null;
  anomalyStore?: AnomalyStore;
  tickerStore?: TickerStore;
  rules: PriceAlertRule[];
  ruleConfig: AnomalyRuleConfig;
  voicePhoneEnabled: boolean;
  popupEnabled?: boolean;
  onEnablePopup?: () => void | Promise<void>;
  onOpenSettingsDrawer: () => void;
  onRefreshRules: (next: PriceAlertRule[]) => void;
  onRefreshConfig: (next: AnomalyRuleConfig) => void;
  onOverviewLoaded?: (ov: DerivativesOverview) => void;
  initialBtcOverview?: DerivativesOverview | null;
  initialBtcOverviewUpdatedAtMs?: number;
  getCachedDerivatives?: (sym: string) => { overview: DerivativesOverview; updatedAtMs: number } | undefined;
  onCacheDerivatives?: (sym: string, entry: { overview: DerivativesOverview; updatedAtMs: number }) => void;
  proxyMode?: ProxyMode;
  cacheEpoch?: number;
  onOpenNetworkSettings?: () => void;
}

const ANOMALY_DERIV_CACHE_TTL_MS = 15_000;

function anomalyDerivCacheKey(sym: string, per: string): string {
  return per === '5m' ? sym : `${sym}:${per}`;
}

type ElfFilter = 'ALL' | 'MOVE' | 'WHALE_VOL' | 'DERIV' | 'TARGET';

const QUICK_SYMBOLS = ['BTCUSDT', 'ETHUSDT', 'SOLUSDT', 'BNBUSDT', 'DOGEUSDT'] as const;
const PERIODS = ['5m', '15m', '1h', '4h'] as const;

type AnomalyNumericFieldKey =
  | 'rapid_move_1m_pct'
  | 'rapid_move_5m_pct'
  | 'whale_trade_usdt'
  | 'cascade_liq_60s_usdt'
  | 'extreme_funding_pct'
  | 'oi_surge_5m_pct'
  | 'volume_surge_mult'
  | 'symbol_cooldown_secs';

const ANOMALY_NUMERIC_FIELDS: ReadonlyArray<{
  key: AnomalyNumericFieldKey;
  label: string;
  min: number;
  max: number;
  fallback: number;
  help: string;
  isInteger?: boolean;
}> = [
  {
    key: 'rapid_move_1m_pct',
    label: '1m 急涨急跌幅度 (%)',
    min: 0.1,
    max: 100,
    fallback: 2.2,
    help: '1 分钟内涨跌幅达到该百分比即触发异动提醒，值越小越灵敏（默认 2.2%）。',
  },
  {
    key: 'rapid_move_5m_pct',
    label: '5m 急涨急跌幅度 (%)',
    min: 0.2,
    max: 200,
    fallback: 4.0,
    help: '5 分钟内累计涨跌幅达到该百分比即触发异动提醒，用于捕捉趋势突破（默认 4.0%）。',
  },
  {
    key: 'whale_trade_usdt',
    label: '主力大单成交额门槛 (USDT)',
    min: 1000,
    max: 100_000_000,
    fallback: 500000,
    help: '单笔逐笔成交金额达到该 USDT 门槛时记录为主力大单（默认 500,000 USDT）。',
    isInteger: true,
  },
  {
    key: 'cascade_liq_60s_usdt',
    label: '60s 连环爆仓门槛 (USDT)',
    min: 1000,
    max: 500_000_000,
    fallback: 500000,
    help: '60 秒滚动窗口内单币种强平总额达到该门槛即触发连环爆仓提醒（默认 500,000 USDT）。',
    isInteger: true,
  },
  {
    key: 'extreme_funding_pct',
    label: '极端资金费率阈值 (%)',
    min: 0.01,
    max: 10,
    fallback: 0.1,
    help: '单期资金费率绝对值达到或超过该百分比时触发极端费率提醒（默认 0.1%）。',
  },
  {
    key: 'oi_surge_5m_pct',
    label: '5m OI 持仓突增阈值 (%)',
    min: 0.2,
    max: 500,
    fallback: 3.0,
    help: '5 分钟内未平仓合约总价值增速达到该百分比时触发持仓突增提醒（默认 3.0%）。',
  },
  {
    key: 'volume_surge_mult',
    label: '1m 放量激增倍数 (x)',
    min: 1.2,
    max: 100,
    fallback: 3.5,
    help: '当前 1 分钟成交额达到近期均量该倍数时触发放量提醒（默认 3.5x）。',
  },
  {
    key: 'symbol_cooldown_secs',
    label: '同币种防骚扰冷却时间 (秒)',
    min: 30,
    max: 86400,
    fallback: 300,
    help: '同一币种触发异动提醒后的静默间隔，避免插针行情连续刷屏（默认 300 秒）。',
    isInteger: true,
  },
];

const DEFAULT_ANOMALY_THRESHOLDS: AnomalyRuleConfig = {
  rapid_move_1m_pct: 2.2,
  rapid_move_5m_pct: 4.0,
  volume_surge_mult: 3.5,
  whale_trade_usdt: 500_000,
  single_liq_usdt: 100_000,
  cascade_liq_60s_usdt: 500_000,
  extreme_funding_pct: 0.1,
  oi_surge_5m_pct: 3.0,
  symbol_cooldown_secs: 300,
  phone_on_rapid_move: true,
  phone_on_liquidation_cascade: true,
  phone_on_oi_funding: false,
};

function configToTextDraft(cfg: AnomalyRuleConfig): Record<AnomalyNumericFieldKey, string> {
  return {
    rapid_move_1m_pct: String(cfg.rapid_move_1m_pct),
    rapid_move_5m_pct: String(cfg.rapid_move_5m_pct),
    whale_trade_usdt: String(cfg.whale_trade_usdt),
    cascade_liq_60s_usdt: String(cfg.cascade_liq_60s_usdt),
    extreme_funding_pct: String(cfg.extreme_funding_pct),
    oi_surge_5m_pct: String(cfg.oi_surge_5m_pct),
    volume_surge_mult: String(cfg.volume_surge_mult),
    symbol_cooldown_secs: String(cfg.symbol_cooldown_secs),
  };
}

function validateAnomalyNumericField(
  raw: string,
  field: { label: string; min: number; max: number; fallback: number; isInteger?: boolean },
): { ok: true; value: number } | { ok: false; value: number; reason: 'invalid' | 'range'; notice: string } {
  const trimmed = raw.trim();
  const num = parseStrictDecimal(trimmed);
  if (trimmed === '' || !Number.isFinite(num)) {
    return {
      ok: false,
      value: field.fallback,
      reason: 'invalid',
      notice: `${field.label}输入无效，已调整为默认值 ${field.fallback}`,
    };
  }
  const normalized = field.isInteger ? Math.round(num) : num;
  if (normalized < field.min || normalized > field.max) {
    const clamped = Math.min(field.max, Math.max(field.min, normalized));
    return {
      ok: false,
      value: clamped,
      reason: 'range',
      notice: `${field.label}超出区间 (${field.min}–${field.max})，已调整为 ${clamped}`,
    };
  }
  return { ok: true, value: normalized };
}

const OI_HELP_TEXT =
  '统计全市场未平仓合约总名义价值（USDT）及近 5m / 1h 变化。量价组合口诀：价涨增仓（新多进场趋势延续）、价涨减仓（空头平仓反抽易衰竭）、价跌增仓（新空压盘抛压加重）、价跌减仓（多头出清接近尾声）。';
const FUNDING_HELP_TEXT =
  '永续合约锚定现货的周期性资金费用，按合约真实结算周期（1h / 4h / 8h）折算年化。正费率由多头向空头付费，高正年化提示多头拥挤与回落风险；负费率由空头向多头付费，高负年化提示空头拥挤与轧空风险。';
const TOP_TRADER_LS_HELP_TEXT =
  '统计口径：币安 topLongShortPositionRatio 接口（按保证金前 20% 大户的「持仓量」多空占比计算，而非账户人数口径），多空比 = 多头持仓占比 ÷ 空头持仓占比，用于观察头部资金真实仓位偏向。';
const TAKER_BS_HELP_TEXT =
  '统计口径：Taker 主动买入成交量 ÷ 主动卖出成交量（反映市价吃单即时攻防力度，非挂单盘口深度）。比值 > 1 表示主动买盘占优；< 1 表示主动砸盘卖压占优。';
const LIQ_MAGNET_HELP_TEXT =
  '基于当前合约持仓量（OI）、大户持仓多空比与标记价，估算 10x~100x 高倍多空仓位最集中的强平价格区间。价格靠近密集区时易触发连环强平扫流动性（插针/磁吸效应），仅供避开扎堆止损位参考，非实盘挂单簿。';
const LIQ_1H_HELP_TEXT =
  '统计当前选中合约的近 1 小时强平爆仓金额：默认仅累计客户端本次启动后经 !forceOrder@arr WebSocket 实时捕获的该合约最近 1 小时爆仓，刚打开时显示 $0 不代表启动前零强平；在设置中配置 CoinGlass API Key 后可补全当前币种跨交易所 1h 历史爆仓统计。';

function FundingLeaderboardCard({
  title,
  items,
  onSelectSymbol,
  onJumpToFuturesChart,
}: {
  title: string;
  items: DerivativesOverview['funding_top_positive'];
  onSelectSymbol: (symbol: string) => void;
  onJumpToFuturesChart?: (symbol: string) => void;
}) {
  return (
    <div className="ar-card">
      <div style={{ fontWeight: 700, marginBottom: 8 }}>{title}</div>
      <div className="bn-table-scroll">
        <table className="bn-tbl ar-compact-tbl num">
          <thead>
            <tr>
              <th>永续合约</th>
              <th>周期</th>
              <th className="num-col">标记价</th>
              <th className="num-col">当期费率</th>
              <th className="num-col">年化</th>
              {onJumpToFuturesChart && <th>操作</th>}
            </tr>
          </thead>
          <tbody>
            {items.length === 0 && (
              <tr>
                <td
                  colSpan={onJumpToFuturesChart ? 6 : 5}
                  style={{ color: 'var(--color-TertiaryText)', textAlign: 'center', padding: '12px 8px' }}
                >
                  暂无资金费率极值排行数据
                </td>
              </tr>
            )}
            {items.map((item) => {
              const hasRate = isFiniteNumber(item.funding_rate_pct);
              const annualizedVal = hasRate
                ? computeAnnualizedFundingPct(item.funding_rate_pct, item.funding_interval_hours)
                : Number.NaN;
              return (
                <tr
                  key={item.symbol}
                  className="bn-tbl-row-clickable"
                  onClick={() => onSelectSymbol(item.symbol)}
                >
                  <td>
                    <button
                      type="button"
                      className="ar-sym-btn"
                      aria-label={`切换雷达至 ${item.symbol}`}
                      onClick={(e) => {
                        e.stopPropagation();
                        onSelectSymbol(item.symbol);
                      }}
                    >
                      <b>{item.symbol}</b>
                    </button>
                  </td>
                  <td>
                    <span className="bn-badge-tag">
                      {sanitizeFundingIntervalHours(item.funding_interval_hours)}h
                    </span>
                  </td>
                  <td className="num-col">{formatSmartPrice(item.mark_price, undefined, item.symbol)}</td>
                  <td
                    className="num-col"
                    style={{
                      color: getFundingRateVisualMeta(item.funding_rate_pct, item.funding_interval_hours).color,
                      fontWeight: 600,
                    }}
                  >
                    {hasRate
                      ? `${isDisplayNonNegative(item.funding_rate_pct, 4) ? '+' : ''}${formatFixed(item.funding_rate_pct, 4)}%`
                      : '--'}
                  </td>
                  <td className="num-col">
                    {isFiniteNumber(annualizedVal)
                      ? formatBaseSignedPct(annualizedVal, 1)
                      : '--'}
                  </td>
                  {onJumpToFuturesChart && (
                    <td>
                      <button
                        type="button"
                        className="bn-tiny-btn"
                        style={{ height: 22, padding: '0 6px', fontSize: 11 }}
                        aria-label={`查看 ${item.symbol} 合约K线`}
                        onClick={(e) => {
                          e.stopPropagation();
                          onJumpToFuturesChart(
                            mapSymbolToUsdmChart(item.symbol) ?? item.symbol,
                          );
                        }}
                      >
                        K线→
                      </button>
                    </td>
                  )}
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
    </div>
  );
}

function renderLiquidationBandRow(
  b: DerivativesOverview['liquidation_bands'][number],
  decimals: number,
  isShort: boolean,
) {
  const fillPct = Math.max(
    0,
    Math.min(100, Number.isFinite(b.intensity_pct) ? b.intensity_pct : 0),
  );
  return (
    <div
      key={`${isShort ? 'short' : 'long'}-${b.leverage_tier}`}
      className="ar-liq-band-row"
    >
      <div
        className="ar-liq-band-fill"
        style={{
          width: `${fillPct}%`,
          background: isShort ? 'rgba(252, 213, 53, 0.14)' : 'rgba(246, 70, 93, 0.16)',
        }}
      />
      <span
        style={{
          zIndex: 1,
          color: isShort ? 'var(--color-PrimaryYellow)' : 'var(--color-Sell)',
          fontWeight: 600,
          whiteSpace: 'nowrap',
        }}
      >
        {b.label}
      </span>
      <span className="ar-liq-band-range">
        {formatSmartPrice(b.band_low, decimals)} ~ {formatSmartPrice(b.band_high, decimals)}
      </span>
      <span
        style={{
          zIndex: 1,
          color: isShort ? 'var(--color-Buy)' : 'var(--color-Sell)',
          fontWeight: 600,
          whiteSpace: 'nowrap',
          marginLeft: 'auto',
        }}
      >
        估算强度 {formatOiCompactDollar(b.intensity_usdt)}
      </span>
    </div>
  );
}

/** Derive status text, semantic color, and toggle button label for a price alert rule. */
function getPriceRuleStatusMeta(rule: PriceAlertRule): {
  label: '监控中' | '已触发关闭' | '已暂停';
  color: string;
  toggleLabel: '暂停' | '重开' | '启用';
} {
  if (rule.enabled) {
    return {
      label: '监控中',
      color: 'var(--color-Buy)',
      toggleLabel: '暂停',
    };
  }
  if (rule.one_shot && rule.triggered_at_ms !== null) {
    return {
      label: '已触发关闭',
      color: 'var(--color-TertiaryText)',
      toggleLabel: '重开',
    };
  }
  return {
    label: '已暂停',
    color: 'var(--color-TertiaryText)',
    toggleLabel: '启用',
  };
}

function kindBadgeLabel(kind: AnomalyKind, bullish?: boolean): string {
  switch (kind) {
    case 'RapidPump':
      return '急速拉升';
    case 'RapidDump':
      return '高台跳水';
    case 'IntegerBreakout':
      return '整数关口';
    case 'StageExtreme':
      return '阶段极值';
    case 'WhaleTrade':
      if (bullish === true) return '大单买入';
      if (bullish === false) return '大单卖出';
      return '主力大单';
    case 'VolumeSurge':
      return '短时放量';
    case 'LargeLiquidation':
      return '强平爆仓';
    case 'ExtremeFunding':
      return '极端费率';
    case 'OiSurge':
      return 'OI异动';
    case 'PriceTargetHit':
      return '点位触达';
  }
}

function liqDedupKey(l: LiquidationOrderTick): string {
  return `${l.symbol}-${l.side}-${l.timestamp_ms}-${l.price}-${l.qty}`;
}

function getLiqStreamBadgeMeta(
  status: AnomalyWsStatus | null,
  nowMs?: number,
): { text: string; color: string } {
  if (!status) {
    return { text: '连接检测中', color: 'var(--color-TertiaryText)' };
  }
  const route = status.using_proxy ? '代理' : '直连';
  if (!status.connected) {
    return { text: '断连重连中', color: 'var(--color-Sell)' };
  }
  if (status.total_frames === 0) {
    return { text: `已握手 (${route}) · 等待首包`, color: 'var(--color-PrimaryYellow)' };
  }
  if (
    nowMs != null &&
    status.last_frame_at_ms != null &&
    status.last_frame_at_ms > 0 &&
    nowMs - status.last_frame_at_ms > 15_000
  ) {
    return { text: `已连通 (${route}) · 行情流停滞`, color: 'var(--color-PrimaryYellow)' };
  }
  if (status.dropped_events > 0) {
    return {
      text: `已连通 (${route}) · 高峰限流丢包 ${status.dropped_events}`,
      color: 'var(--color-PrimaryYellow)',
    };
  }
  return { text: `已连通 (${route}) · 实时收包中`, color: 'var(--color-Buy)' };
}

function isLiqStreamStalled(status: AnomalyWsStatus | null, nowMs = Date.now()): boolean {
  return Boolean(
    status?.connected &&
      status.total_frames > 0 &&
      status.last_frame_at_ms != null &&
      status.last_frame_at_ms > 0 &&
      nowMs - status.last_frame_at_ms > 15_000,
  );
}

const LiqStreamBadge = memo(function LiqStreamBadge({ status }: { status: AnomalyWsStatus | null }) {
  const [stalled, setStalled] = useState(() => isLiqStreamStalled(status));

  useEffect(() => {
    const sync = () => {
      if (typeof document !== 'undefined' && document.hidden) return;
      const next = isLiqStreamStalled(status);
      setStalled((prev) => (prev === next ? prev : next));
    };
    sync();
    if (!status?.connected) return undefined;
    const id = window.setInterval(sync, 5_000);
    const onVisibilityChange = () => {
      if (typeof document !== 'undefined' && !document.hidden) {
        sync();
      }
    };
    if (typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', onVisibilityChange);
    }
    return () => {
      window.clearInterval(id);
      if (typeof document !== 'undefined') {
        document.removeEventListener('visibilitychange', onVisibilityChange);
      }
    };
  }, [status]);

  const meta = getLiqStreamBadgeMeta(
    status,
    stalled && status?.last_frame_at_ms ? status.last_frame_at_ms + 16_000 : Date.now(),
  );
  return (
    <span className="bn-badge-tag" style={{ color: meta.color }}>
      {meta.text}
    </span>
  );
});

function getLiqTapeEmptyMessage(status: AnomalyWsStatus | null, proxyMode?: ProxyMode): string {
  if (!status) {
    return '正在检测全市场强平实时流连接状态...';
  }
  const route = status.using_proxy ? '代理' : '直连';
  if (!status.connected) {
    const errText = status.last_error
      ? formatUserErrorZh(status.last_error, { proxyMode })
      : '';
    return `强平实时流未连接${errText ? `（${errText}）` : ''}，正在自动切换节点重试。`;
  }
  if (status.total_frames === 0) {
    return `已接入 ${status.active_endpoint || '行情通道'}（${route}），暂未收到任何行情帧，正在等待数据或自动切换备用节点...`;
  }
  if (status.total_liq_events === 0) {
    return `已连接全市场强平实时流（${route} · 已收包 ${status.total_frames} 帧），当前时段全市场暂未触发强平单，出现强平后将实时滚动展示。`;
  }
  return '已连接全市场强平实时流，等待下一笔强平单到达。';
}

function getEmptyElfFilterState(
  filter: ElfFilter,
  totalItems: number,
  cfg: AnomalyRuleConfig,
  enabledRuleCount: number,
): { message: string; showAllBtn: boolean; showRulesBtn: boolean } {
  if (totalItems === 0 || filter === 'ALL') {
    return {
      message: '短线精灵引擎正在实时扫描急涨急跌、整数关口、主力大单、连环爆仓与极端费率...',
      showAllBtn: false,
      showRulesBtn: false,
    };
  }
  const singleLiq = formatThresholdUsdCompact(cfg.single_liq_usdt);
  const cascadeLiq = formatThresholdUsdCompact(cfg.cascade_liq_60s_usdt);
  const whaleUsd = formatThresholdUsdCompact(cfg.whale_trade_usdt);
  switch (filter) {
    case 'MOVE':
      return {
        message: `当前「急涨急跌」筛选暂无命中记录（引擎运行中 · 触发条件：1m 波动 >= ${cfg.rapid_move_1m_pct}%、5m 波动 >= ${cfg.rapid_move_5m_pct}%、整数关口或 24H 阶段极值）`,
        showAllBtn: true,
        showRulesBtn: false,
      };
    case 'WHALE_VOL':
      return {
        message: `当前「大单/放量」筛选暂无命中记录（引擎运行中 · 触发条件：单笔主力大单 >= ${whaleUsd} 或 1m 放量 >= ${cfg.volume_surge_mult}x）`,
        showAllBtn: true,
        showRulesBtn: false,
      };
    case 'DERIV':
      return {
        message: `当前「爆仓/费率/OI」筛选暂无命中记录（引擎运行中 · 触发条件：单笔爆仓 >= ${singleLiq}、60s 连环 >= ${cascadeLiq}、资金费率 >= ±${cfg.extreme_funding_pct}% 或 5m OI 突增 >= ${cfg.oi_surge_5m_pct}%）`,
        showAllBtn: true,
        showRulesBtn: false,
      };
    case 'TARGET':
      return {
        message:
          enabledRuleCount > 0
            ? `当前「点位预警」筛选暂无触发记录（已启用 ${enabledRuleCount} 条自定义点位闹钟，价格触及目标价后将在此显示）`
            : '当前「点位预警」暂无触发记录，且暂未启用任何自定义点位闹钟',
        showAllBtn: true,
        showRulesBtn: enabledRuleCount === 0,
      };
  }
}

function matchesFilter(kind: AnomalyKind, filter: ElfFilter): boolean {
  if (filter === 'ALL') return true;
  if (filter === 'MOVE') {
    return kind === 'RapidPump' || kind === 'RapidDump' || kind === 'IntegerBreakout' || kind === 'StageExtreme';
  }
  if (filter === 'WHALE_VOL') {
    return kind === 'WhaleTrade' || kind === 'VolumeSurge';
  }
  if (filter === 'DERIV') {
    return kind === 'LargeLiquidation' || kind === 'ExtremeFunding' || kind === 'OiSurge';
  }
  return kind === 'PriceTargetHit';
}

function OiMiniAreaChart({ model }: { model: OiChartModel | null }) {
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);
  const activePointerIdRef = useRef<number | null>(null);
  const lastTouchEndAtRef = useRef<number>(0);
  const chartElRef = useRef<HTMLDivElement | null>(null);
  const cleanupWindowPointerRef = useRef<(() => void) | null>(null);
  const lastHandledPointerMoveRef = useRef<Event | null>(null);

  useEffect(() => () => cleanupWindowPointerRef.current?.(), []);

  useEffect(() => {
    if (!model) {
      cleanupWindowPointerRef.current?.();
      activePointerIdRef.current = null;
    }
    setHoverIdx((prev) => {
      if (!model || model.points.length === 0 || prev === null) return null;
      return Math.min(prev, model.points.length - 1);
    });
  }, [model]);

  const w = 360;
  const h = 112;
  const plotPad = 6;
  const plotSpan = h - plotPad * 2;
  const chartGeom = useMemo(() => {
    if (!model) return null;
    const coords = model.points
      .filter((pt) => Number.isFinite(pt.xPct) && Number.isFinite(pt.yPct))
      .map((pt) => {
        const x = (pt.xPct / 100) * w;
        const y = plotPad + (pt.yPct / 100) * plotSpan;
        return `${x.toFixed(1)},${y.toFixed(1)}`;
      });
    const stroke = model.rising ? 'var(--color-Buy)' : 'var(--color-Sell)';
    const fill = model.rising ? 'rgba(14, 203, 129,0.14)' : 'rgba(246,70,93,0.14)';
    const poly = `0,${h - 2} ${coords.join(' ')} ${w},${h - 2}`;
    return { coords, stroke, fill, poly };
  }, [model, plotSpan]);

  if (!model || !chartGeom) {
    return (
      <div style={{ height: 132, display: 'flex', alignItems: 'center', justifyContent: 'center', color: 'var(--color-TertiaryText)' }}>
        等待持仓量序列数据...
      </div>
    );
  }

  const { coords, stroke, fill, poly } = chartGeom;
  const hoveredPt = hoverIdx !== null ? (model.points[hoverIdx] ?? null) : null;
  const showMidTick = model.points.length >= 3;
  const updateHoverByClientX = (clientX: number, el: HTMLDivElement) => {
    const rect = el.getBoundingClientRect();
    const idx = pickNearestOiPointIndex(clientX, rect.left, rect.width, model.points.length);
    setHoverIdx(idx);
  };
  const clearOiHoverIfOutside = (
    el: HTMLDivElement,
    clientX: number,
    clientY: number,
  ) => {
    const rect = el.getBoundingClientRect();
    if (
      rect.width > 0 &&
      rect.height > 0 &&
      (clientX < rect.left || clientX > rect.right || clientY < rect.top || clientY > rect.bottom)
    ) {
      setHoverIdx(null);
    }
  };
  const releaseOiPointer = (el: HTMLDivElement | null, pointerId: number | null) => {
    if (pointerId === null) return;
    if (activePointerIdRef.current !== null && activePointerIdRef.current !== pointerId) {
      return;
    }
    cleanupWindowPointerRef.current?.();
    if (activePointerIdRef.current === pointerId) {
      activePointerIdRef.current = null;
    }
    if (!el) return;
    try {
      if (el.hasPointerCapture?.(pointerId)) {
        el.releasePointerCapture?.(pointerId);
      }
    } catch {
      // Ignore pointer capture release errors when already detached
    }
  };
  const attachOiWindowFallback = (el: HTMLDivElement, pointerId: number) => {
    cleanupWindowPointerRef.current?.();
    const onWinPointerMove = (ev: PointerEvent) => {
      if (activePointerIdRef.current !== pointerId || ev.pointerId !== pointerId) return;
      if (lastHandledPointerMoveRef.current === ev) return;
      if (ev.pointerType === 'touch') {
        lastTouchEndAtRef.current = 0;
      }
      updateHoverByClientX(ev.clientX, el);
    };
    const onWinPointerEnd = (ev: PointerEvent) => {
      if (activePointerIdRef.current !== pointerId || ev.pointerId !== pointerId) return;
      releaseOiPointer(el, pointerId);
      if (ev.pointerType === 'touch' || ev.type === 'pointercancel') {
        if (ev.pointerType === 'touch') {
          lastTouchEndAtRef.current = Date.now();
        }
        setHoverIdx(null);
        return;
      }
      clearOiHoverIfOutside(el, ev.clientX, ev.clientY);
    };
    const onWinBlur = () => {
      releaseOiPointer(el, activePointerIdRef.current);
      setHoverIdx(null);
    };
    const cleanup = () => {
      window.removeEventListener('pointermove', onWinPointerMove);
      window.removeEventListener('pointerup', onWinPointerEnd);
      window.removeEventListener('pointercancel', onWinPointerEnd);
      window.removeEventListener('blur', onWinBlur);
      if (cleanupWindowPointerRef.current === cleanup) {
        cleanupWindowPointerRef.current = null;
      }
    };
    cleanupWindowPointerRef.current = cleanup;
    window.addEventListener('pointermove', onWinPointerMove);
    window.addEventListener('pointerup', onWinPointerEnd);
    window.addEventListener('pointercancel', onWinPointerEnd);
    window.addEventListener('blur', onWinBlur);
  };

  return (
    <div style={{ display: 'flex', gap: 6, alignItems: 'stretch' }}>
      <div
        style={{
          minWidth: 58,
          height: h,
          display: 'flex',
          flexDirection: 'column',
          justifyContent: 'space-between',
          alignItems: 'flex-end',
          fontSize: 10,
          lineHeight: '12px',
          color: 'var(--color-TertiaryText)',
          userSelect: 'none',
        }}
      >
        <span>{model.maxTickLabel}</span>
        <span>{model.midTickLabel}</span>
        <span>{model.minTickLabel}</span>
      </div>

      <div style={{ flex: 1, minWidth: 0 }}>
        <div
          ref={chartElRef}
          tabIndex={0}
          className="ar-oi-chart-interactive"
          aria-label="合约持仓量 (OI) 趋势图"
          aria-roledescription="交互式趋势图"
          style={{ position: 'relative', height: h, cursor: 'crosshair', touchAction: 'none' }}
          onPointerDown={(e) => {
            const pid = typeof e.pointerId === 'number' ? e.pointerId : null;
            if (e.pointerType === 'touch') {
              lastTouchEndAtRef.current = 0;
            }
            if ((e.button === 0 || e.pointerType !== 'mouse') && pid !== null) {
              activePointerIdRef.current = pid;
              try {
                e.currentTarget.setPointerCapture?.(pid);
              } catch {
                // Ignore environments without pointer capture support
              }
              attachOiWindowFallback(e.currentTarget, pid);
            }
            updateHoverByClientX(e.clientX, e.currentTarget);
          }}
          onPointerMove={(e) => {
            lastHandledPointerMoveRef.current = e.nativeEvent;
            const pid = typeof e.pointerId === 'number' ? e.pointerId : null;
            if (e.pointerType === 'touch') {
              if (
                (pid === null || activePointerIdRef.current !== pid) &&
                e.buttons === 0
              ) {
                return;
              }
              lastTouchEndAtRef.current = 0;
            }
            updateHoverByClientX(e.clientX, e.currentTarget);
          }}
          onPointerUp={(e) => {
            const pid = typeof e.pointerId === 'number' ? e.pointerId : null;
            releaseOiPointer(e.currentTarget, pid);
            if (e.pointerType === 'touch') {
              lastTouchEndAtRef.current = Date.now();
              setHoverIdx(null);
            } else {
              clearOiHoverIfOutside(e.currentTarget, e.clientX, e.clientY);
            }
          }}
          onPointerCancel={(e) => {
            const pid = typeof e.pointerId === 'number' ? e.pointerId : null;
            const isActiveOrNone =
              pid === null ||
              activePointerIdRef.current === null ||
              activePointerIdRef.current === pid;
            releaseOiPointer(e.currentTarget, pid);
            if (e.pointerType === 'touch') {
              lastTouchEndAtRef.current = Date.now();
            }
            if (isActiveOrNone) {
              setHoverIdx(null);
            }
          }}
          onLostPointerCapture={(e) => {
            const rawPid = (e as unknown as { pointerId?: number }).pointerId;
            const pid = typeof rawPid === 'number' ? rawPid : undefined;
            if (
              activePointerIdRef.current !== null &&
              (pid === undefined || activePointerIdRef.current === pid)
            ) {
              cleanupWindowPointerRef.current?.();
              activePointerIdRef.current = null;
              setHoverIdx(null);
            }
          }}
          onPointerLeave={(e) => {
            if (e.pointerType === 'touch') return;
            if (activePointerIdRef.current === null) {
              setHoverIdx(null);
            }
          }}
          onMouseMove={(e) => {
            if (Date.now() - lastTouchEndAtRef.current < 800) return;
            updateHoverByClientX(e.clientX, e.currentTarget);
          }}
          onMouseLeave={() => {
            if (activePointerIdRef.current === null) {
              setHoverIdx(null);
            }
          }}
          onBlur={() => {
            releaseOiPointer(chartElRef.current, activePointerIdRef.current);
            activePointerIdRef.current = null;
            setHoverIdx(null);
          }}
          onKeyDown={(e) => {
            if (isImeComposing(e) || hasModifierKey(e)) return;
            if (model.points.length === 0) return;
            if (e.key === 'ArrowRight') {
              e.preventDefault();
              setHoverIdx((prev) => (prev === null ? 0 : Math.min(model.points.length - 1, prev + 1)));
            } else if (e.key === 'ArrowLeft') {
              e.preventDefault();
              setHoverIdx((prev) =>
                prev === null ? model.points.length - 1 : Math.max(0, prev - 1),
              );
            } else if (e.key === 'Home') {
              e.preventDefault();
              setHoverIdx(0);
            } else if (e.key === 'End') {
              e.preventDefault();
              setHoverIdx(model.points.length - 1);
            } else if (e.key === 'Escape' && hoverIdx !== null) {
              e.preventDefault();
              e.stopPropagation();
              setHoverIdx(null);
            }
          }}
          onTouchStart={(e) => {
            lastTouchEndAtRef.current = 0;
            if (activePointerIdRef.current !== null) return;
            if (e.touches[0]) updateHoverByClientX(e.touches[0].clientX, e.currentTarget);
          }}
          onTouchMove={(e) => {
            lastTouchEndAtRef.current = 0;
            if (activePointerIdRef.current !== null) return;
            if (e.touches[0]) updateHoverByClientX(e.touches[0].clientX, e.currentTarget);
          }}
          onTouchEnd={(e) => {
            lastTouchEndAtRef.current = Date.now();
            if (activePointerIdRef.current !== null) return;
            if (e.touches.length === 0) setHoverIdx(null);
          }}
          onTouchCancel={() => {
            lastTouchEndAtRef.current = Date.now();
            if (activePointerIdRef.current !== null) return;
            setHoverIdx(null);
          }}
        >
          <svg
            viewBox={`0 0 ${w} ${h}`}
            preserveAspectRatio="none"
            style={{ width: '100%', height: '100%', display: 'block' }}
          >
            {[plotPad, h / 2, h - plotPad].map((gy) => (
              <line
                key={gy}
                x1={0}
                y1={gy}
                x2={w}
                y2={gy}
                stroke="var(--color-LineSubtle)"
                strokeWidth="1"
                strokeDasharray="3 3"
                vectorEffect="non-scaling-stroke"
              />
            ))}
            <polygon points={poly} fill={fill} />
            <polyline
              points={coords.join(' ')}
              fill="none"
              stroke={stroke}
              strokeWidth="2"
              vectorEffect="non-scaling-stroke"
            />
          </svg>

          {hoveredPt && (
            <>
              <div
                style={{
                  position: 'absolute',
                  left: `${hoveredPt.xPct}%`,
                  top: plotPad,
                  bottom: plotPad,
                  width: 1,
                  borderLeft: '1px dashed var(--color-TertiaryText)',
                  pointerEvents: 'none',
                }}
              />
              <div
                style={{
                  position: 'absolute',
                  left: `${hoveredPt.xPct}%`,
                  top: plotPad + (hoveredPt.yPct / 100) * plotSpan,
                  width: 8,
                  height: 8,
                  borderRadius: '50%',
                  background: stroke,
                  border: '2px solid var(--color-BasicBg)',
                  transform: 'translate(-50%, -50%)',
                  pointerEvents: 'none',
                }}
              />
              <div
                role="status"
                style={{
                  position: 'absolute',
                  ...(hoveredPt.yPct < 42 ? { bottom: 4 } : { top: 4 }),
                  left: `${hoveredPt.xPct}%`,
                  transform: `translateX(-${hoveredPt.xPct.toFixed(1)}%)`,
                  minWidth: 168,
                  maxWidth: '100%',
                  background: 'var(--color-CardBg)',
                  border: '1px solid var(--color-Line)',
                  borderRadius: 6,
                  padding: '5px 8px',
                  fontSize: 11,
                  lineHeight: '16px',
                  color: 'var(--color-PrimaryText)',
                  whiteSpace: 'normal',
                  overflowWrap: 'anywhere',
                  pointerEvents: 'none',
                  zIndex: 10,
                }}
              >
                <div style={{ color: 'var(--color-TertiaryText)', fontSize: 10 }}>
                  {formatOiTimestamp(hoveredPt.timestampMs, true)}
                </div>
                <div style={{ fontWeight: 600 }}>
                  持仓 {formatOiCompactDollar(hoveredPt.openInterestUsdt)}
                </div>
                <div
                  style={{
                    color: isDisplayNonNegative(hoveredPt.changePct, 2)
                      ? 'var(--color-Buy)'
                      : 'var(--color-Sell)',
                  }}
                >
                  单期 {formatSignedPct(hoveredPt.changePct)}
                </div>
                <div
                  style={{
                    color: !isDisplayNegative(hoveredPt.cumulativeDeltaUsd, 0)
                      ? 'var(--color-Buy)'
                      : 'var(--color-Sell)',
                  }}
                >
                  较起点 {formatSignedPct(hoveredPt.cumulativeDeltaPct)} ({formatSignedCompactUsd(hoveredPt.cumulativeDeltaUsd)})
                </div>
              </div>
            </>
          )}
        </div>

        <div
          style={{
            display: 'flex',
            justifyContent: 'space-between',
            marginTop: 4,
            fontSize: 10,
            lineHeight: '14px',
            color: 'var(--color-TertiaryText)',
          }}
        >
          <span>{model.startTimeLabel}</span>
          {showMidTick && <span>{model.midTimeLabel}</span>}
          <span>{model.endTimeLabel}</span>
        </div>
      </div>
    </div>
  );
}

interface FundingLeaderboardCache {
  positive: DerivativesOverview['funding_top_positive'];
  negative: DerivativesOverview['funding_top_negative'];
  fetchedAtMs: number;
}

function mergeFundingLeaderboards(
  prev: FundingLeaderboardCache,
  ov: DerivativesOverview,
): FundingLeaderboardCache {
  const incomingHasData =
    ov.funding_top_positive.length > 0 || ov.funding_top_negative.length > 0;
  if (!incomingHasData) return prev;
  const prevHasData = prev.positive.length > 0 || prev.negative.length > 0;
  const incomingTs = Number.isFinite(ov.fetched_at_ms) ? ov.fetched_at_ms : 0;
  if (prevHasData && incomingTs > 0 && prev.fetchedAtMs > 0 && incomingTs < prev.fetchedAtMs) {
    return prev;
  }
  const nextPositive =
    ov.funding_top_positive.length > 0 ? ov.funding_top_positive : prev.positive;
  const nextNegative =
    ov.funding_top_negative.length > 0 ? ov.funding_top_negative : prev.negative;
  const nextTs = Math.max(prev.fetchedAtMs, incomingTs);
  if (
    nextPositive === prev.positive &&
    nextNegative === prev.negative &&
    nextTs === prev.fetchedAtMs
  ) {
    return prev;
  }
  return {
    positive: nextPositive,
    negative: nextNegative,
    fetchedAtMs: nextTs,
  };
}

const EMPTY_LIQS: LiquidationOrderTick[] = [];

interface Liq1hSummaryCardsProps {
  symbol: string;
  overview: DerivativesOverview | null;
  overviewBaselineSeq: number | null;
  propLiveLiqs?: LiquidationOrderTick[];
  propWsStatus?: AnomalyWsStatus | null;
  localWsStatus: AnomalyWsStatus | null;
  anomalyStore?: AnomalyStore;
}

const Liq1hSummaryCards = function Liq1hSummaryCards({
  symbol,
  overview,
  overviewBaselineSeq,
  propLiveLiqs,
  propWsStatus,
  localWsStatus,
  anomalyStore,
}: Liq1hSummaryCardsProps) {
  const anomalyStream = useAnomalyStream(anomalyStore);
  const effectiveLiveLiqs = propLiveLiqs ?? anomalyStream?.liveLiqs ?? EMPTY_LIQS;
  const effectiveWsStatus =
    propWsStatus !== undefined
      ? propWsStatus
      : anomalyStore
        ? (anomalyStream?.wsStatus ?? localWsStatus)
        : localWsStatus;
  const liqDisconnected = Boolean(effectiveWsStatus && !effectiveWsStatus.connected);

  const { liqLong1hUsdt, liqShort1hUsdt } = useMemo(() => {
    let longSum = overview?.liq_long_1h_usdt ?? 0;
    let shortSum = overview?.liq_short_1h_usdt ?? 0;
    if (overview && !overview.coinglass_api_enhanced) {
      let refServerNowMs =
        Number.isFinite(overview.fetched_at_ms) && overview.fetched_at_ms > 0
          ? overview.fetched_at_ms
          : 0;
      for (const l of effectiveLiveLiqs) {
        if (Number.isFinite(l.timestamp_ms) && l.timestamp_ms > refServerNowMs) {
          refServerNowMs = l.timestamp_ms;
        }
      }
      const cutoffMs =
        refServerNowMs > 0
          ? Math.max(0, refServerNowMs - 3_600_000)
          : Math.max(0, Date.now() - 3_600_000);
      const baseKeys = new Set(
        (overview.recent_liquidations ?? []).map(liqDedupKey),
      );
      for (const l of effectiveLiveLiqs) {
        if (l.symbol.toUpperCase() !== symbol || l.timestamp_ms < cutoffMs) {
          continue;
        }
        const k = liqDedupKey(l);
        if (baseKeys.has(k)) continue;
        const seenSeq = anomalyStore ? anomalyStore.getLiqSeq(l) : 0;
        const isIncremental =
          overviewBaselineSeq !== null && seenSeq > 0
            ? seenSeq > overviewBaselineSeq
            : l.timestamp_ms > overview.fetched_at_ms;
        if (!isIncremental) continue;
        baseKeys.add(k);
        if (l.side.toUpperCase() === 'SELL') {
          longSum += l.notional_usdt;
        } else if (l.side.toUpperCase() === 'BUY') {
          shortSum += l.notional_usdt;
        }
      }
    }
    return { liqLong1hUsdt: longSum, liqShort1hUsdt: shortSum };
  }, [overview, overviewBaselineSeq, effectiveLiveLiqs, symbol, anomalyStore]);

  return (
    <>
      {[
        {
          key: 'long',
          title: `${symbol} 1h 多单强平爆仓`,
          helpLabel: '1h 多单强平爆仓',
          value: liqLong1hUsdt,
          color: 'var(--color-Sell)',
          liveCaption: liqDisconnected ? '强平流断连重试中 · 多头止损' : '启动后实时累计 · 多头止损',
          cgCaption: '当前币种跨所 1h 汇总 · 多头止损',
        },
        {
          key: 'short',
          title: `${symbol} 1h 空单强平爆仓`,
          helpLabel: '1h 空单强平爆仓',
          value: liqShort1hUsdt,
          color: 'var(--color-Buy)',
          liveCaption: liqDisconnected ? '强平流断连重试中 · 空头轧空' : '启动后实时累计 · 空头轧空',
          cgCaption: '当前币种跨所 1h 汇总 · 空头轧空',
        },
      ].map((card) => (
        <div key={card.key} className="ar-kpi-card">
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', flexWrap: 'wrap', gap: 4 }}>
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4, minWidth: 0, maxWidth: '100%', color: 'var(--color-TertiaryText)', fontSize: 11 }}>
              <span style={{ whiteSpace: 'normal', overflowWrap: 'anywhere', wordBreak: 'keep-all', minWidth: 0 }}>
                {card.title}
              </span>
              <span style={{ flexShrink: 0, display: 'inline-flex' }}>
                <HelpTip label={card.helpLabel} text={LIQ_1H_HELP_TEXT} />
              </span>
            </span>
            {overview?.coinglass_api_enhanced && (
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                <span className="bn-badge-tag">CoinGlass 汇总</span>
                <HelpTip
                  label="CoinGlass 跨所汇总"
                  text="已使用 CoinGlass API Key 补充全网多交易所近 1 小时爆仓汇总数据；未配置时仅统计本地客户端开启后的币安实时爆仓流。"
                />
              </span>
            )}
          </div>
          <b style={{ fontSize: 16, color: card.color }}>
            {overview ? formatOiCompactDollar(card.value) : '--'}
          </b>
          <span style={{ color: 'var(--color-TertiaryText)', fontSize: 11 }}>
            {overview?.coinglass_api_enhanced ? card.cgCaption : card.liveCaption}
          </span>
        </div>
      ))}
    </>
  );
};

interface LiveLiquidationsCardProps {
  recentLiquidations: LiquidationOrderTick[];
  propLiveLiqs?: LiquidationOrderTick[];
  propWsStatus?: AnomalyWsStatus | null;
  localWsStatus: AnomalyWsStatus | null;
  anomalyStore?: AnomalyStore;
  ruleConfig: AnomalyRuleConfig;
  proxyMode?: ProxyMode;
  onSelectSymbol: (symbol: string) => void;
  onJumpToFuturesChart?: (symbol: string) => void;
}

const LiveLiquidationsCard = function LiveLiquidationsCard({
  recentLiquidations,
  propLiveLiqs,
  propWsStatus,
  localWsStatus,
  anomalyStore,
  ruleConfig,
  proxyMode,
  onSelectSymbol,
  onJumpToFuturesChart,
}: LiveLiquidationsCardProps) {
  const anomalyStream = useAnomalyStream(anomalyStore);
  const effectiveLiveLiqs = propLiveLiqs ?? anomalyStream?.liveLiqs ?? EMPTY_LIQS;
  const effectiveWsStatus =
    propWsStatus !== undefined
      ? propWsStatus
      : anomalyStore
        ? (anomalyStream?.wsStatus ?? localWsStatus)
        : localWsStatus;

  const mergedLiqs = useMemo(() => {
    const combined = [...effectiveLiveLiqs, ...recentLiquidations];
    const seen = new Set<string>();
    const deduped: LiquidationOrderTick[] = [];
    for (const l of combined) {
      const k = liqDedupKey(l);
      if (!seen.has(k)) {
        seen.add(k);
        deduped.push(l);
      }
      if (deduped.length >= 20) break;
    }
    return deduped;
  }, [effectiveLiveLiqs, recentLiquidations]);

  return (
    <div className="ar-card num">
      <div
        style={{
          display: 'flex',
          justifyContent: 'space-between',
          alignItems: 'center',
          flexWrap: 'wrap',
          gap: 8,
          marginBottom: 4,
        }}
      >
        <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
          <span style={{ fontWeight: 700 }}>全市场实时强平爆仓流水</span>
          <HelpTip
            label="全市场实时强平爆仓流水"
            text={`全市场强平单到达即实时记录并滚动展示（强平流水本身无最低金额过滤）；右侧短线精灵仅推送单笔 >= ${formatThresholdUsdCompact(ruleConfig.single_liq_usdt)} 或 60s 连环 >= ${formatThresholdUsdCompact(ruleConfig.cascade_liq_60s_usdt)} 的大额爆仓异动。`}
          />
        </div>
        <LiqStreamBadge status={effectiveWsStatus} />
      </div>
      <div style={{ fontSize: 11, color: 'var(--color-TertiaryText)', marginBottom: 8 }}>
        全量强平实时入流（无金额过滤门槛）· 精灵大额提醒阈值：单笔 &gt;= {formatThresholdUsdCompact(ruleConfig.single_liq_usdt)} / 60s 连环 &gt;= {formatThresholdUsdCompact(ruleConfig.cascade_liq_60s_usdt)}
      </div>
      <div className="bn-table-scroll">
        <table className="bn-tbl ar-compact-tbl num">
          <thead>
            <tr>
              <th>时间</th>
              <th>合约</th>
              <th>强平类型</th>
              <th className="num-col">执行价格</th>
              <th className="num-col">强平名义金额</th>
              {onJumpToFuturesChart && <th>操作</th>}
            </tr>
          </thead>
          <tbody>
            {mergedLiqs.map((liq, idx) => {
              const isLongLiq = liq.side.toUpperCase() === 'SELL';
              return (
                <tr
                  key={`${liq.symbol}-${liq.timestamp_ms}-${idx}`}
                  className="bn-tbl-row-clickable"
                  onClick={() => onSelectSymbol(liq.symbol)}
                >
                  <td style={{ whiteSpace: 'nowrap' }}>{formatTimeZh(liq.timestamp_ms)}</td>
                  <td style={{ whiteSpace: 'nowrap' }}>
                    <button
                      type="button"
                      className="ar-sym-btn"
                      aria-label={`切换雷达至 ${liq.symbol}`}
                      onClick={(e) => {
                        e.stopPropagation();
                        onSelectSymbol(liq.symbol);
                      }}
                    >
                      <b>{liq.symbol}</b>
                    </button>
                  </td>
                  <td
                    style={{
                      color: isLongLiq ? 'var(--color-Sell)' : 'var(--color-Buy)',
                      fontWeight: 600,
                    }}
                  >
                    {isLongLiq ? '多单爆仓' : '空单爆仓'}
                  </td>
                  <td className="num-col">{formatSmartPrice(liq.price, undefined, liq.symbol)}</td>
                  <td className="num-col" style={{ fontWeight: 600 }}>{formatLiqTapeNotionalUsd(liq.notional_usdt)}</td>
                  {onJumpToFuturesChart && (
                    <td>
                      <button
                        type="button"
                        className="bn-tiny-btn"
                        style={{ height: 22, padding: '0 6px', fontSize: 11 }}
                        aria-label={`查看 ${liq.symbol} 合约K线`}
                        title={(() => {
                          const target = mapSymbolToUsdmChart(liq.symbol);
                          return target && target !== liq.symbol
                            ? `查看对应 U 本位 ${target} 合约K线`
                            : undefined;
                        })()}
                        onClick={(e) => {
                          e.stopPropagation();
                          onJumpToFuturesChart(
                            mapSymbolToUsdmChart(liq.symbol) ?? liq.symbol,
                          );
                        }}
                      >
                        K线→
                      </button>
                    </td>
                  )}
                </tr>
              );
            })}
            {mergedLiqs.length === 0 && (
              <tr>
                <td colSpan={onJumpToFuturesChart ? 6 : 5} style={{ color: 'var(--color-TertiaryText)' }}>
                  {getLiqTapeEmptyMessage(effectiveWsStatus, proxyMode)}
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
};

interface ElfFeedAsideProps {
  symbol: string;
  elfFilter: ElfFilter;
  filteredElf: ElfAnomalyItem[];
  totalElfCount: number;
  emptyElfState: { message: string; showAllBtn: boolean; showRulesBtn: boolean };
  onChangeElfFilter: (filter: ElfFilter) => void;
  onOpenRulesTab: () => void;
  onSelectSymbol: (symbol: string) => void;
  onJumpToFuturesChart?: (symbol: string) => void;
}

const MemoElfFeedAside = memo(function MemoElfFeedAside({
  symbol,
  elfFilter,
  filteredElf,
  totalElfCount,
  emptyElfState,
  onChangeElfFilter,
  onOpenRulesTab,
  onSelectSymbol,
  onJumpToFuturesChart,
}: ElfFeedAsideProps) {
  return (
    <aside className="ar-card ar-elf-aside">
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', flexWrap: 'wrap', gap: 8 }}>
        <span style={{ fontSize: 15, fontWeight: 700 }}>短线精灵实时异动流</span>
        <button
          type="button"
          className="bn-tiny-btn"
          onClick={onOpenRulesTab}
        >
          点位闹钟设置
        </button>
      </div>

      <div
        role="tablist"
        aria-label="短线精灵异动筛选"
        className="ar-elf-filter-tabs"
        onKeyDown={handleTablistKeyDown}
      >
        {(
          [
            ['ALL', '全部'],
            ['MOVE', '急涨急跌'],
            ['WHALE_VOL', '大单/放量'],
            ['DERIV', '爆仓/费率/OI'],
            ['TARGET', '点位预警'],
          ] as const
        ).map(([k, label]) => (
          <button
            key={k}
            type="button"
            role="tab"
            aria-selected={elfFilter === k}
            tabIndex={elfFilter === k ? 0 : -1}
            className={`bn-pill-tab ${elfFilter === k ? 'active' : ''}`}
            onClick={() => onChangeElfFilter(k)}
          >
            {label}
          </button>
        ))}
      </div>

      <div className="ar-elf-list num">
        {filteredElf.map((item) => {
          const bullish = isElfItemBullish(item);
          const isActiveSym =
            symbol === (mapSymbolToUsdmChart(item.symbol) ?? item.symbol);
          return (
          <div
            key={item.id}
            className={`ar-elf-card ar-elf-card-clickable ${isActiveSym ? 'ar-elf-card-active' : ''}`}
            style={{ cursor: 'pointer' }}
            onClick={() => onSelectSymbol(item.symbol)}
          >
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', flexWrap: 'wrap', gap: 6 }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                <span
                  style={{
                    padding: '1px 6px',
                    borderRadius: 4,
                    fontSize: 11,
                    fontWeight: 700,
                    background: bullish
                      ? 'var(--color-DepthBuyBg)'
                      : 'var(--color-DepthSellBg)',
                    color: bullish ? 'var(--color-Buy)' : 'var(--color-Sell)',
                  }}
                >
                  {kindBadgeLabel(item.kind, bullish)}
                </span>
                <button
                  type="button"
                  className="ar-sym-btn"
                  aria-label={`切换雷达至 ${item.symbol}`}
                  onClick={(e) => {
                    e.stopPropagation();
                    onSelectSymbol(item.symbol);
                  }}
                >
                  <b>{item.symbol}</b>
                </button>
                {item.phone_triggered && (
                  <span className="bn-badge-tag" style={{ color: 'var(--color-PrimaryYellow)' }}>
                    语音电话联动
                  </span>
                )}
              </div>
              <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                {onJumpToFuturesChart && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    style={{ height: 22, padding: '0 7px', fontSize: 11 }}
                    aria-label={`查看 ${item.symbol} 合约K线`}
                    title={(() => {
                      const target = mapSymbolToUsdmChart(item.symbol);
                      return target && target !== item.symbol
                        ? `查看对应 U 本位 ${target} 合约K线`
                        : undefined;
                    })()}
                    onClick={(e) => {
                      e.stopPropagation();
                      onJumpToFuturesChart(
                        mapSymbolToUsdmChart(item.symbol) ?? item.symbol,
                      );
                    }}
                  >
                    K线→
                  </button>
                )}
                <span style={{ color: 'var(--color-TertiaryText)', fontSize: 11 }}>
                  {formatTimeZh(item.timestamp_ms)}
                </span>
              </div>
            </div>
            <div
              style={{
                fontWeight: 600,
                color: bullish ? 'var(--color-Buy)' : 'var(--color-Sell)',
              }}
            >
              {item.headline}
            </div>
            <div style={{ color: 'var(--color-SecondaryText)', fontSize: 12 }}>
              {item.detail}
            </div>
          </div>
          );
        })}

        {filteredElf.length === 0 && (
          <div style={{ padding: '24px 8px', textAlign: 'center', color: 'var(--color-TertiaryText)', display: 'flex', flexDirection: 'column', alignItems: 'center', gap: 10 }}>
            <span>{emptyElfState.message}</span>
            {(emptyElfState.showAllBtn || emptyElfState.showRulesBtn) && (
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', justifyContent: 'center' }}>
                {emptyElfState.showAllBtn && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    onClick={() => onChangeElfFilter('ALL')}
                  >
                    查看全部异动 ({totalElfCount})
                  </button>
                )}
                {emptyElfState.showRulesBtn && (
                  <button
                    type="button"
                    className="bn-tiny-btn"
                    onClick={onOpenRulesTab}
                  >
                    去设置点位预警
                  </button>
                )}
              </div>
            )}
          </div>
        )}
      </div>
    </aside>
  );
});

export const AnomalyRadarView = memo(function AnomalyRadarView({
  bridge,
  activeSymbol,
  initialSubTabRequest,
  onChangeSymbol,
  onJumpToFuturesChart,
  elfItems,
  liveLiqs: propLiveLiqs,
  anomalyWsStatus: propWsStatus,
  anomalyStore,
  tickerStore,
  rules,
  ruleConfig,
  voicePhoneEnabled,
  popupEnabled = true,
  onEnablePopup,
  onOpenSettingsDrawer,
  onRefreshRules,
  onRefreshConfig,
  onOverviewLoaded,
  initialBtcOverview = null,
  initialBtcOverviewUpdatedAtMs = 0,
  getCachedDerivatives,
  onCacheDerivatives,
  proxyMode,
  cacheEpoch = 0,
  onOpenNetworkSettings,
}: AnomalyRadarProps) {
  const proxyModeRef = useRef(proxyMode);
  proxyModeRef.current = proxyMode;
  const propSymbolNorm = useMemo(
    () => (activeSymbol ? (mapSymbolToUsdmChart(activeSymbol) ?? 'BTCUSDT') : undefined),
    [activeSymbol],
  );
  const [symbol, setSymbol] = useState<string>(() => propSymbolNorm ?? 'BTCUSDT');
  const [customSymbol, setCustomSymbol] = useState('');
  const [period, setPeriod] = useState<string>('5m');
  const [subTab, setSubTab] = useState<'dashboard' | 'rules'>(
    () => initialSubTabRequest?.tab ?? 'dashboard',
  );
  const [elfFilter, setElfFilter] = useState<ElfFilter>('ALL');

  useEffect(() => {
    if (initialSubTabRequest && initialSubTabRequest.seq > 0) {
      setSubTab(initialSubTabRequest.tab);
    }
  }, [initialSubTabRequest]);

  const [overviewState, setOverviewState] = useState<{
    symbol: string;
    period: string;
    data: DerivativesOverview;
    liqBaselineSeq: number | null;
  } | null>(() =>
    (propSymbolNorm ?? 'BTCUSDT') === 'BTCUSDT' &&
    initialBtcOverview &&
    initialBtcOverview.period === '5m'
      ? {
          symbol: 'BTCUSDT',
          period: '5m',
          data: initialBtcOverview,
          liqBaselineSeq: null,
        }
      : null,
  );
  const [fundingLeaderboards, setFundingLeaderboards] = useState<FundingLeaderboardCache>(() => ({
    positive: initialBtcOverview?.funding_top_positive ?? [],
    negative: initialBtcOverview?.funding_top_negative ?? [],
    fetchedAtMs:
      initialBtcOverview &&
      (initialBtcOverview.funding_top_positive.length > 0 ||
        initialBtcOverview.funding_top_negative.length > 0) &&
      Number.isFinite(initialBtcOverview.fetched_at_ms)
        ? initialBtcOverview.fetched_at_ms
        : 0,
  }));
  const [symbolInputError, setSymbolInputError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [localWsStatus, setLocalWsStatus] = useState<AnomalyWsStatus | null>(null);
  const reqSeqRef = useRef(0);
  const customSymbolInputRef = useRef<HTMLInputElement | null>(null);
  const pendingAnomalyActionRef = useRef<'save' | null>(null);
  const markPendingAnomalyAction = (action: 'save') => {
    pendingAnomalyActionRef.current = action;
    window.setTimeout(() => {
      if (pendingAnomalyActionRef.current === action) {
        pendingAnomalyActionRef.current = null;
      }
    }, 0);
  };
  const inFlightOverviewSeqRef = useRef<number | null>(null);
  const failedOverviewSeqRef = useRef<number | null>(null);

  useEffect(() => {
    if (propWsStatus !== undefined) return;
    if (anomalyStore && anomalyStore.getSnapshot().wsStatus != null) return;
    let active = true;
    let unlisten: (() => void) | undefined;
    void bridge
      .getAnomalyWsStatus?.()
      .then((status) => {
        if (!active || !status) return;
        if (anomalyStore) {
          anomalyStore.setWsStatus(status);
        } else {
          setLocalWsStatus(status);
        }
      })
      .catch((err) => {
        console.warn('[bcm] getAnomalyWsStatus failed:', err);
      });
    if (!anomalyStore) {
      void bridge
        .onAnomalyWsStatus?.((status) => {
          if (active) setLocalWsStatus(status);
        })
        ?.then(
          (fn) => {
            if (!active) fn();
            else unlisten = fn;
          },
          (err) => {
            console.warn('[bcm] onAnomalyWsStatus subscribe failed:', err);
          },
        );
    }
    return () => {
      active = false;
      unlisten?.();
    };
  }, [bridge, propWsStatus, anomalyStore]);

  const overview =
    overviewState && overviewState.symbol === symbol && overviewState.period === period
      ? overviewState.data
      : !loadError &&
          symbol === 'BTCUSDT' &&
          period === '5m' &&
          initialBtcOverview &&
          initialBtcOverview.period === '5m'
        ? initialBtcOverview
        : null;
  const overviewBaselineSeq =
    overviewState && overviewState.symbol === symbol && overviewState.period === period
      ? overviewState.liqBaselineSeq
      : null;

  // Price rule creator form
  const [ruleSym, setRuleSym] = useState<string>(() => propSymbolNorm ?? 'BTCUSDT');
  const [ruleCond, setRuleCond] = useState<PriceCondition>('CrossAbove');
  const [rulePrice, setRulePrice] = useState('');
  const [ruleNote, setRuleNote] = useState('');
  const [rulePhone, setRulePhone] = useState(true);
  const [ruleOneShot, setRuleOneShot] = useState(true);
  const [ruleStatusMsg, setRuleStatusMsg] = useState<string | null>(null);
  const [busyRuleId, setBusyRuleId] = useState<string | null>(null);
  const [confirmDeleteRuleId, setConfirmDeleteRuleId] = useState<string | null>(null);
  const [confirmResetConfig, setConfirmResetConfig] = useState(false);
  const addingRuleRef = useRef(false);
  const priceRulesSeqRef = useRef(0);
  const viewMountedRef = useRef(true);

  useEffect(() => {
    viewMountedRef.current = true;
    return () => {
      viewMountedRef.current = false;
      priceRulesSeqRef.current += 1;
    };
  }, []);

  // Editable AnomalyRuleConfig draft
  const [cfgDraft, setCfgDraft] = useState<AnomalyRuleConfig>(ruleConfig);
  const [cfgText, setCfgText] = useState<Record<AnomalyNumericFieldKey, string>>(() =>
    configToTextDraft(ruleConfig),
  );

  useEffect(() => {
    if (!propSymbolNorm) return;
    setSymbolInputError(null);
    setSymbol(propSymbolNorm);
    setRuleSym(propSymbolNorm);
  }, [propSymbolNorm]);

  useEffect(() => {
    setCfgDraft(ruleConfig);
    setCfgText(configToTextDraft(ruleConfig));
  }, [ruleConfig]);

  const fetchOverview = async (sym: string, per: string) => {
    const symNorm = sym.trim().toUpperCase();
    const mySeq = ++reqSeqRef.current;
    const baselineSeq = anomalyStore ? anomalyStore.getSnapshot().seq : null;
    inFlightOverviewSeqRef.current = mySeq;
    failedOverviewSeqRef.current = null;
    setLoading(true);
    setLoadError(null);
    setOverviewState((prev) =>
      prev && prev.symbol === symNorm && prev.period === per ? prev : null,
    );
    try {
      const ov = await bridge.getDerivativesOverview(symNorm, per);
      if (mySeq !== reqSeqRef.current) return;
      inFlightOverviewSeqRef.current = null;
      failedOverviewSeqRef.current = null;
      const now = Date.now();
      setOverviewState({
        symbol: symNorm,
        period: per,
        data: ov,
        liqBaselineSeq: baselineSeq,
      });
      setFundingLeaderboards((prev) => mergeFundingLeaderboards(prev, ov));
      onCacheDerivatives?.(anomalyDerivCacheKey(symNorm, per), {
        overview: ov,
        updatedAtMs: now,
      });
      if (symNorm === 'BTCUSDT' && per === '5m') {
        onOverviewLoaded?.(ov);
      }
    } catch (err) {
      if (mySeq !== reqSeqRef.current) return;
      inFlightOverviewSeqRef.current = null;
      failedOverviewSeqRef.current = mySeq;
      setOverviewState(null);
      setLoadError(formatUserErrorZh(err, { proxyMode: proxyModeRef.current, symbol: symNorm }));
    } finally {
      if (mySeq === reqSeqRef.current) {
        setLoading(false);
      }
    }
  };

  useEffect(() => {
    if (initialBtcOverview) {
      setFundingLeaderboards((prev) => mergeFundingLeaderboards(prev, initialBtcOverview));
    }
  }, [initialBtcOverview]);

  useEffect(() => {
    if (inFlightOverviewSeqRef.current !== null) return;
    if (
      !overviewState &&
      !loadError &&
      initialBtcOverview &&
      initialBtcOverview.period === '5m' &&
      symbol === 'BTCUSDT' &&
      period === '5m'
    ) {
      setOverviewState({
        symbol: 'BTCUSDT',
        period: '5m',
        data: initialBtcOverview,
        liqBaselineSeq: null,
      });
    }
  }, [overviewState, loadError, initialBtcOverview, symbol, period]);

  const prevCacheEpochRef = useRef(cacheEpoch);
  useEffect(() => {
    if (prevCacheEpochRef.current === cacheEpoch) return;
    prevCacheEpochRef.current = cacheEpoch;
    setLoadError(null);
    void fetchOverview(symbol, period);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cacheEpoch]);

  useEffect(() => {
    if (!symbol || !period) return;
    const cached = getCachedDerivatives?.(anomalyDerivCacheKey(symbol, period));
    const fallbackBtc =
      !cached &&
      period === '5m' &&
      symbol === 'BTCUSDT' &&
      initialBtcOverview &&
      initialBtcOverview.period === '5m'
        ? { overview: initialBtcOverview, updatedAtMs: initialBtcOverviewUpdatedAtMs }
        : undefined;
    const entry = cached ?? fallbackBtc;
    if (
      entry &&
      entry.updatedAtMs > 0 &&
      Date.now() - entry.updatedAtMs < ANOMALY_DERIV_CACHE_TTL_MS
    ) {
      inFlightOverviewSeqRef.current = null;
      failedOverviewSeqRef.current = null;
      setLoading(false);
      setLoadError(null);
      setOverviewState({
        symbol,
        period,
        data: entry.overview,
        liqBaselineSeq: null,
      });
      setFundingLeaderboards((prev) => mergeFundingLeaderboards(prev, entry.overview));
      return () => {
        reqSeqRef.current += 1;
        inFlightOverviewSeqRef.current = null;
      };
    }
    void fetchOverview(symbol, period);
    return () => {
      reqSeqRef.current += 1;
      inFlightOverviewSeqRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [symbol, period]);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    void bridge
      .onDerivativesOverviewUpdated((ov) => {
        if (!active) return;
        setFundingLeaderboards((prev) => mergeFundingLeaderboards(prev, ov));
        if (ov.symbol.toUpperCase() !== symbol || ov.period !== period) return;
        if (inFlightOverviewSeqRef.current !== null) return;
        if (failedOverviewSeqRef.current === reqSeqRef.current) return;
        setLoadError(null);
        setOverviewState({
          symbol,
          period,
          data: ov,
          liqBaselineSeq: anomalyStore ? anomalyStore.getSnapshot().seq : null,
        });
      })
      .then((fn) => {
        if (!active) {
          fn();
        } else {
          unlisten = fn;
        }
      })
      .catch((err) => {
        console.warn('[bcm] AnomalyRadarView onDerivativesOverviewUpdated subscribe failed:', err);
        if (active) {
          setLoadError((prev) =>
            prev ??
            `实时衍生品推送订阅失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`,
          );
        }
      });
    return () => {
      active = false;
      unlisten?.();
    };
  }, [bridge, symbol, period]);

  const filteredElf = useMemo(
    () =>
      dedupeExtremeFundingBySymbol(
        sortElfAnomaliesDesc(elfItems.filter((item) => matchesFilter(item.kind, elfFilter))),
      ),
    [elfItems, elfFilter],
  );

  const enabledRuleCount = useMemo(() => rules.filter((r) => r.enabled).length, [rules]);
  const ruleTabCountLabel =
    rules.length === 0
      ? '0'
      : enabledRuleCount === rules.length
        ? `${rules.length}`
        : `${enabledRuleCount}/${rules.length}`;
  const normRuleSym = useMemo(
    () =>
      mapSymbolToUsdmChart(ruleSym) ??
      resolveFuturesSymbolInput(ruleSym.trim() || symbol)?.symbol ??
      symbol,
    [ruleSym, symbol],
  );
  const ruleTicker = useTicker(tickerStore, normRuleSym);
  const ruleRefPrice =
    ruleTicker && isFiniteNumber(ruleTicker.last_price) && ruleTicker.last_price > 0
      ? ruleTicker.last_price
      : overview && overview.symbol === normRuleSym && isFiniteNumber(overview.mark_price) && overview.mark_price > 0
        ? overview.mark_price
        : null;
  const fillRulePrice = (multiplier: number, cond?: PriceCondition) => {
    if (!ruleRefPrice || ruleRefPrice <= 0) return;
    const raw = ruleRefPrice * multiplier;
    const decimals = smartPriceDecimals(raw, normRuleSym);
    setRulePrice(raw.toFixed(decimals).replace(/(\.\d*?[1-9])0+$/, '$1').replace(/\.0+$/, ''));
    if (cond) setRuleCond(cond);
  };
  const emptyElfState = useMemo(
    () => getEmptyElfFilterState(elfFilter, elfItems.length, ruleConfig, enabledRuleCount),
    [elfFilter, elfItems.length, ruleConfig, enabledRuleCount],
  );

  const shortBands = useMemo(
    () => (overview?.liquidation_bands ?? []).filter((b) => b.is_short_liquidation),
    [overview],
  );
  const longBands = useMemo(
    () => (overview?.liquidation_bands ?? []).filter((b) => !b.is_short_liquidation),
    [overview],
  );
  const oiChartModel = useMemo(
    () => buildOiChartModel(overview?.oi_series ?? []),
    [overview],
  );
  const fundingMeta = useMemo(
    () => getFundingRateVisualMeta(overview?.funding_rate_pct, overview?.funding_interval_hours),
    [overview?.funding_rate_pct, overview?.funding_interval_hours],
  );
  const liqBandDecimals = useMemo(() => {
    const anchorRef =
      (overview?.mark_price && overview.mark_price > 0 ? overview.mark_price : null) ??
      (shortBands[0]?.center_price && shortBands[0].center_price > 0
        ? shortBands[0].center_price
        : null) ??
      (longBands[0]?.center_price && longBands[0].center_price > 0
        ? longBands[0].center_price
        : null) ??
      1000;
    return smartPriceDecimals(anchorRef, symbol);
  }, [overview?.mark_price, shortBands, longBands, symbol]);

  const selectSymbol = useCallback(
    (nextSym: string) => {
      dismissHelpTips();
      const symNorm = mapSymbolToUsdmChart(nextSym) ?? resolveFuturesSymbolInput(nextSym)?.symbol;
      if (!symNorm) {
        setSymbolInputError(FUTURES_SYMBOL_FORMAT_ERROR);
        return;
      }
      setSymbolInputError(null);
      setSymbol(symNorm);
      setRuleSym(symNorm);
      onChangeSymbol?.(symNorm);
    },
    [onChangeSymbol],
  );
  const handleOpenRulesTab = useCallback(() => setSubTab('rules'), []);

  const handleApplyCustomSymbol = () => {
    const trimmed = customSymbol.trim();
    if (!trimmed) return;
    const resolved = resolveFuturesSymbolInput(trimmed);
    if (!resolved) {
      setSymbolInputError(FUTURES_SYMBOL_FORMAT_ERROR);
      return;
    }
    selectSymbol(resolved.symbol);
    setCustomSymbol('');
  };

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onKeyDown = (ev: KeyboardEvent) => {
      tryFocusSearchInput(ev, customSymbolInputRef.current);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  const handleAddPriceRule = async () => {
    if (busyRuleId || addingRuleRef.current) return;
    const target = parseStrictDecimal(rulePrice);
    if (!Number.isFinite(target) || target <= 0 || target > 10_000_000) {
      setRuleStatusMsg('请输入 0 至 10,000,000 之间的有效预警目标价格');
      return;
    }
    const cleanSym = resolveFuturesSymbolInput(ruleSym.trim() || symbol)?.symbol;
    if (!cleanSym) {
      setRuleStatusMsg(FUTURES_SYMBOL_FORMAT_ERROR);
      return;
    }
    addingRuleRef.current = true;
    setBusyRuleId('__adding__');
    const seq = ++priceRulesSeqRef.current;
    try {
      const next = await bridge.upsertPriceAlertRule({
        id: `prule-${cleanSym}-${Date.now()}`,
        symbol: cleanSym,
        condition: ruleCond,
        target_price: target,
        note: ruleNote.trim(),
        phone_call_enabled: rulePhone,
        one_shot: ruleOneShot,
        enabled: true,
        triggered_at_ms: null,
        created_at_ms: Date.now(),
      });
      if (!viewMountedRef.current || seq !== priceRulesSeqRef.current) return;
      onRefreshRules(next);
      setRulePrice('');
      setRuleNote('');
      setRuleStatusMsg(
        rulePhone && !voicePhoneEnabled
          ? `已添加 ${cleanSym} 点位预警（注意：请开启全局语音电话直呼以激活手机响铃）`
          : !popupEnabled
            ? `已添加 ${cleanSym} 点位预警（桌面弹窗未开启，触发时仅写入警报记录${rulePhone ? '并拨打语音电话' : '与声音播报'}）`
            : `已添加 ${cleanSym} 点位预警（满足条件即刻弹窗${rulePhone ? '并拨打语音电话' : ''}）`,
      );
    } catch (err) {
      if (!viewMountedRef.current || seq !== priceRulesSeqRef.current) return;
      setRuleStatusMsg(`保存失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`);
    } finally {
      addingRuleRef.current = false;
      if (viewMountedRef.current) {
        setBusyRuleId((curr) => (curr === '__adding__' ? null : curr));
      }
    }
  };

  const handleTogglePriceRule = async (rule: PriceAlertRule) => {
    if (busyRuleId || addingRuleRef.current) return;
    setBusyRuleId(rule.id);
    const seq = ++priceRulesSeqRef.current;
    try {
      const nextEnabled = !rule.enabled;
      const next = await bridge.upsertPriceAlertRule({
        ...rule,
        enabled: nextEnabled,
        triggered_at_ms: nextEnabled ? null : rule.triggered_at_ms,
        created_at_ms: nextEnabled ? Date.now() : rule.created_at_ms,
      });
      if (!viewMountedRef.current || seq !== priceRulesSeqRef.current) return;
      onRefreshRules(next);
      setRuleStatusMsg(
        nextEnabled
          ? `已启用 ${rule.symbol} 点位预警`
          : `已暂停 ${rule.symbol} 点位预警（规则已保留，可随时恢复）`,
      );
    } catch (err) {
      if (!viewMountedRef.current || seq !== priceRulesSeqRef.current) return;
      setRuleStatusMsg(`更新失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`);
    } finally {
      if (viewMountedRef.current) {
        setBusyRuleId((curr) => (curr === rule.id ? null : curr));
      }
    }
  };

  const handleDeletePriceRule = async (rule: PriceAlertRule) => {
    if (busyRuleId || addingRuleRef.current) return;
    setConfirmDeleteRuleId(null);
    setBusyRuleId(rule.id);
    const seq = ++priceRulesSeqRef.current;
    try {
      const next = await bridge.deletePriceAlertRule(rule.id);
      if (!viewMountedRef.current || seq !== priceRulesSeqRef.current) return;
      onRefreshRules(next);
      setRuleStatusMsg(`已删除 ${rule.symbol} 点位预警`);
    } catch (err) {
      if (!viewMountedRef.current || seq !== priceRulesSeqRef.current) return;
      setRuleStatusMsg(`删除失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`);
    } finally {
      if (viewMountedRef.current) {
        setBusyRuleId((curr) => (curr === rule.id ? null : curr));
      }
    }
  };

  const handleCommitConfigField = (
    key: AnomalyNumericFieldKey,
    relatedTarget: EventTarget | null = null,
  ) => {
    if (
      pendingAnomalyActionRef.current === 'save' ||
      (relatedTarget instanceof HTMLElement && relatedTarget.dataset.anomalyAction === 'save')
    ) {
      return;
    }
    const field = ANOMALY_NUMERIC_FIELDS.find((f) => f.key === key);
    if (!field) return;
    const res = validateAnomalyNumericField(cfgText[key], field);
    setCfgDraft((prev) => ({ ...prev, [key]: res.value }));
    setCfgText((prev) => ({ ...prev, [key]: String(res.value) }));
    if (!res.ok) {
      setRuleStatusMsg(res.notice);
    }
  };

  const handleSaveConfig = async () => {
    pendingAnomalyActionRef.current = null;
    const normalizedCfg: AnomalyRuleConfig = { ...cfgDraft };
    const adjustedNotices: string[] = [];
    for (const field of ANOMALY_NUMERIC_FIELDS) {
      const res = validateAnomalyNumericField(cfgText[field.key], field);
      normalizedCfg[field.key] = res.value;
      if (!res.ok) {
        adjustedNotices.push(res.notice);
      }
    }
    setCfgDraft(normalizedCfg);
    setCfgText(configToTextDraft(normalizedCfg));
    try {
      const saved = await bridge.saveAnomalyRuleConfig(normalizedCfg);
      if (!viewMountedRef.current) return;
      onRefreshConfig(saved);
      if (adjustedNotices.length > 0) {
        setRuleStatusMsg(
          `部分越界或非法参数已自动调整（${adjustedNotices.join('；')}），其余阈值已生效并持久化`,
        );
      } else {
        setRuleStatusMsg('短线精灵异动阈值与防骚扰冷却参数已生效并持久化');
      }
    } catch (err) {
      if (!viewMountedRef.current) return;
      setRuleStatusMsg(`阈值保存失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`);
    }
  };

  const handleResetDefaultConfig = async () => {
    setConfirmResetConfig(false);
    const defaults = { ...DEFAULT_ANOMALY_THRESHOLDS };
    try {
      const saved = await bridge.saveAnomalyRuleConfig(defaults);
      if (!viewMountedRef.current) return;
      setCfgDraft(saved);
      setCfgText(configToTextDraft(saved));
      onRefreshConfig(saved);
      setRuleStatusMsg('已恢复短线精灵默认异动阈值并持久化保存');
    } catch (err) {
      if (!viewMountedRef.current) return;
      setRuleStatusMsg(`恢复默认失败：${formatUserErrorZh(err, { proxyMode: proxyModeRef.current })}`);
    }
  };

  return (
    <main className="ar-container">
      {/* Top Symbol / Period / Sub-View Bar */}
      <div
        className="ar-card"
        style={{
          padding: '12px 16px',
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          flexWrap: 'wrap',
          gap: 12,
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 6, marginRight: 6 }}>
            <svg width="18" height="18" viewBox="0 0 24 24" fill="var(--color-PrimaryYellow)" aria-hidden="true">
              <path d="M13 2L4 14h6l-1 8 9-12h-6l1-8z" />
            </svg>
            <h1 style={{ fontSize: 16, fontWeight: 700, margin: 0 }}>数据与异动 · 衍生品筹码与短线精灵</h1>
          </div>

          {QUICK_SYMBOLS.map((sym) => (
            <button
              key={sym}
              type="button"
              aria-pressed={symbol === sym}
              className={`bn-pill-tab num ${symbol === sym ? 'active' : ''}`}
              onClick={() => selectSymbol(sym)}
            >
              {sym}
            </button>
          ))}

          {!QUICK_SYMBOLS.includes(symbol as (typeof QUICK_SYMBOLS)[number]) && (
            <button
              type="button"
              aria-pressed="true"
              aria-label={`当前自定义合约 ${symbol}`}
              className="bn-pill-tab num active ar-custom-symbol-pill"
              onClick={() => selectSymbol(symbol)}
            >
              {symbol}
            </button>
          )}

          <div style={{ display: 'flex', gap: 4 }}>
            <div className="bn-field num" style={{ width: 148, height: 28, padding: '0 10px' }}>
              <input
                ref={customSymbolInputRef}
                aria-label="自定义合约代码"
                aria-keyshortcuts="/ Control+k Meta+k"
                title="快捷键：Ctrl+K 或 / 聚焦搜索，Esc 清空并失焦"
                placeholder="合约如 XRPUSDT"
                maxLength={FUTURES_SYMBOL_INPUT_MAX_LEN}
                value={customSymbol}
                onMouseDown={() => dismissHelpTips()}
                onFocus={() => dismissHelpTips()}
                onChange={(e) => {
                  setCustomSymbol(e.target.value.slice(0, FUTURES_SYMBOL_INPUT_MAX_LEN));
                  if (symbolInputError) setSymbolInputError(null);
                }}
                onKeyDown={(e) =>
                  handleSearchInputKeyDown(e, {
                    hasValue: Boolean(customSymbol || symbolInputError),
                    onClear: () => {
                      setCustomSymbol('');
                      setSymbolInputError(null);
                    },
                    onEnter: handleApplyCustomSymbol,
                  })
                }
              />
            </div>
            {customSymbol.trim() && (
              <button
                type="button"
                className="bn-tiny-btn"
                onClick={handleApplyCustomSymbol}
              >
                切换
              </button>
            )}
          </div>
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
          <div
            role="tablist"
            aria-label="持仓指标周期"
            onKeyDown={handleTablistKeyDown}
            style={{ display: 'flex', gap: 4, flexWrap: 'wrap' }}
          >
            {PERIODS.map((p) => (
              <button
                key={p}
                type="button"
                role="tab"
                aria-selected={period === p}
                tabIndex={period === p ? 0 : -1}
                className={`bn-pill-tab num ${period === p ? 'active' : ''}`}
                onClick={() => {
                  dismissHelpTips();
                  setPeriod(p);
                }}
              >
                {p}
              </button>
            ))}
          </div>

          <div
            role="tablist"
            aria-label="数据与异动视图切换"
            onKeyDown={handleTablistKeyDown}
            style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}
          >
            <button
              type="button"
              role="tab"
              aria-selected={subTab === 'dashboard'}
              tabIndex={subTab === 'dashboard' ? 0 : -1}
              className={subTab === 'dashboard' ? 'bn-btn-yellow' : 'bn-btn-gray'}
              style={{ height: 30, padding: '0 12px', fontSize: 12 }}
              onClick={() => setSubTab('dashboard')}
            >
              衍生品与短线精灵同屏
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={subTab === 'rules'}
              tabIndex={subTab === 'rules' ? 0 : -1}
              className={`${subTab === 'rules' ? 'bn-btn-yellow' : 'bn-btn-gray'} num`}
              style={{ height: 30, padding: '0 12px', fontSize: 12 }}
              onClick={() => setSubTab('rules')}
            >
              电话预警与异动阈值 ({ruleTabCountLabel})
            </button>
          </div>
          <button
            type="button"
            className="bn-tiny-btn"
            onClick={() => void fetchOverview(symbol, period)}
          >
            {loading ? '同步中...' : '刷新'}
          </button>
          {onJumpToFuturesChart && (
            <button
              type="button"
              className="bn-tiny-btn"
              onClick={() => onJumpToFuturesChart(symbol)}
            >
              {symbol} K线→
            </button>
          )}
        </div>
      </div>

      {symbolInputError && (
        <div
          role="alert"
          style={{
            marginTop: 12,
            padding: '10px 14px',
            borderRadius: 8,
            border: '1px solid var(--color-Sell)',
            background: 'var(--color-DepthSellBg)',
            color: 'var(--color-PrimaryText)',
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'center',
          }}
        >
          <span>{symbolInputError}</span>
          <button
            type="button"
            className="bn-tiny-btn"
            onClick={() => setSymbolInputError(null)}
          >
            关闭
          </button>
        </div>
      )}

      {loadError && (
        <div
          role="alert"
          style={{
            marginTop: 12,
            padding: '10px 14px',
            borderRadius: 8,
            border: '1px solid var(--color-Sell)',
            background: 'var(--color-DepthSellBg)',
            color: 'var(--color-PrimaryText)',
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'center',
            gap: 10,
            flexWrap: 'wrap',
          }}
        >
          <span>拉取 {symbol} 衍生品指标失败：{loadError}</span>
          <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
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
              onClick={() => void fetchOverview(symbol, period)}
            >
              重试
            </button>
          </div>
        </div>
      )}

      {subTab === 'dashboard' ? (
        <>
          <div className="ar-kpi-grid num">
              <div className="ar-kpi-card">
                <span
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    gap: 4,
                    minWidth: 0,
                    maxWidth: '100%',
                    color: 'var(--color-TertiaryText)',
                    fontSize: 11,
                  }}
                >
                  <span
                    style={{
                      whiteSpace: 'normal',
                      overflowWrap: 'anywhere',
                      wordBreak: 'keep-all',
                      minWidth: 0,
                    }}
                  >
                    {symbol} 合约持仓量 (OI)
                  </span>
                  <span style={{ flexShrink: 0, display: 'inline-flex', whiteSpace: 'nowrap' }}>
                    <HelpTip label="合约持仓量 (OI)" text={OI_HELP_TEXT} />
                  </span>
                </span>
                <b style={{ fontSize: 16 }}>
                  {overview ? formatOiCompactDollar(overview.current_oi_usdt) : '--'}
                </b>
                <div style={{ display: 'flex', gap: 8, fontSize: 11 }}>
                  <span
                    style={{
                      color: isFiniteNumber(overview?.oi_change_5m_pct)
                        ? isDisplayNonNegative(overview.oi_change_5m_pct, 2)
                          ? 'var(--color-Buy)'
                          : 'var(--color-Sell)'
                        : 'var(--color-SecondaryText)',
                    }}
                  >
                    5m{' '}
                    {isFiniteNumber(overview?.oi_change_5m_pct)
                      ? `${isDisplayNonNegative(overview.oi_change_5m_pct, 2) ? '+' : ''}${formatFixed(overview.oi_change_5m_pct, 2)}%`
                      : '--'}
                  </span>
                  <span
                    style={{
                      color: isFiniteNumber(overview?.oi_change_1h_pct)
                        ? isDisplayNonNegative(overview.oi_change_1h_pct, 2)
                          ? 'var(--color-Buy)'
                          : 'var(--color-Sell)'
                        : 'var(--color-SecondaryText)',
                    }}
                  >
                    1h{' '}
                    {isFiniteNumber(overview?.oi_change_1h_pct)
                      ? `${isDisplayNonNegative(overview.oi_change_1h_pct, 2) ? '+' : ''}${formatFixed(overview.oi_change_1h_pct, 2)}%`
                      : '--'}
                  </span>
                </div>
              </div>

              <div className="ar-kpi-card">
                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', flexWrap: 'wrap', gap: 4 }}>
                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4, minWidth: 0, maxWidth: '100%', color: 'var(--color-TertiaryText)', fontSize: 11 }}>
                    <span style={{ whiteSpace: 'normal', wordBreak: 'keep-all', minWidth: 0 }}>实时资金费率 / 年化</span>
                    <span style={{ flexShrink: 0, display: 'inline-flex' }}>
                      <HelpTip label="实时资金费率 / 年化" text={FUNDING_HELP_TEXT} />
                    </span>
                  </span>
                  {overview && (
                    <span
                      className="bn-badge-tag"
                      title={overview.funding_info_warning || undefined}
                      style={
                        overview.funding_info_warning
                          ? { color: 'var(--color-PrimaryYellow)', borderColor: 'rgba(252, 213, 53, 0.35)' }
                          : undefined
                      }
                    >
                      {sanitizeFundingIntervalHours(overview.funding_interval_hours)}h结算
                      {overview.funding_info_warning ? ' (降级)' : ''}
                    </span>
                  )}
                </div>
                <b
                  style={{
                    fontSize: 16,
                    color: fundingMeta.color,
                  }}
                >
                  {overview && isFiniteNumber(overview.funding_rate_pct)
                    ? `${isDisplayNonNegative(overview.funding_rate_pct, 4) ? '+' : ''}${formatFixed(overview.funding_rate_pct, 4)}%`
                    : '--'}
                </b>
                <span style={{ color: 'var(--color-SecondaryText)', fontSize: 11 }}>
                  折合年化{' '}
                  {overview && isFiniteNumber(overview.funding_rate_pct)
                    ? formatBaseSignedPct(
                        computeAnnualizedFundingPct(
                          overview.funding_rate_pct,
                          overview.funding_interval_hours,
                        ),
                        1,
                      )
                    : '--'}
                  {overview && fundingMeta.label ? ` · ${fundingMeta.label}` : ''}
                  {overview && isFiniteNumber(overview.next_funding_time_ms) && overview.next_funding_time_ms > 0 && (
                    <>
                      {' · 结算 '}
                      <FundingCountdown nextFundingTimeMs={overview.next_funding_time_ms} />
                    </>
                  )}
                </span>
              </div>

              <div className="ar-kpi-card">
                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', flexWrap: 'wrap', gap: 4 }}>
                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4, minWidth: 0, maxWidth: '100%', color: 'var(--color-TertiaryText)', fontSize: 11 }}>
                    <span style={{ whiteSpace: 'normal', wordBreak: 'keep-all', minWidth: 0 }}>大户持仓多空比</span>
                    <span style={{ flexShrink: 0, display: 'inline-flex' }}>
                      <HelpTip label="大户持仓多空比" text={TOP_TRADER_LS_HELP_TEXT} />
                    </span>
                  </span>
                  <span className="bn-badge-tag">持仓量口径</span>
                </div>
                <b style={{ fontSize: 16 }}>{formatFixed(overview?.top_trader_ls_ratio, 2)}</b>
                <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11 }}>
                  <span style={{ color: 'var(--color-Buy)' }}>
                    多 {formatPct(overview?.top_trader_long_pct, 2)}
                  </span>
                  <span style={{ color: 'var(--color-Sell)' }}>
                    空 {formatPct(overview?.top_trader_short_pct, 2)}
                  </span>
                </div>
              </div>

              <div className="ar-kpi-card">
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4, minWidth: 0, maxWidth: '100%', color: 'var(--color-TertiaryText)', fontSize: 11 }}>
                  <span style={{ whiteSpace: 'normal', wordBreak: 'keep-all', minWidth: 0 }}>主动吃单买卖比</span>
                  <span style={{ flexShrink: 0, display: 'inline-flex' }}>
                    <HelpTip label="主动吃单买卖比" text={TAKER_BS_HELP_TEXT} />
                  </span>
                </span>
                <b style={{ fontSize: 16 }}>{formatFixed(overview?.taker_bs_ratio, 2)}</b>
                <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11 }}>
                  <span style={{ color: 'var(--color-Buy)' }}>
                    买 {formatPct(overview?.taker_buy_pct, 1)}
                  </span>
                  <span style={{ color: 'var(--color-Sell)' }}>
                    卖 {formatPct(overview?.taker_sell_pct, 1)}
                  </span>
                </div>
              </div>
            <Liq1hSummaryCards
              symbol={symbol}
              overview={overview}
              overviewBaselineSeq={overviewBaselineSeq}
              propLiveLiqs={propLiveLiqs}
              propWsStatus={propWsStatus}
              localWsStatus={localWsStatus}
              anomalyStore={anomalyStore}
            />
          </div>

          {overview?.coinglass_error && !overview.coinglass_api_enhanced && (
            <div
              role="status"
              style={{
                marginTop: 10,
                padding: '8px 12px',
                borderRadius: 6,
                background: 'var(--color-CardBg)',
                border: '1px solid var(--color-PrimaryYellow)',
                color: 'var(--color-PrimaryYellow)',
                fontSize: 12,
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 10,
                flexWrap: 'wrap',
              }}
            >
              <span>
                CoinGlass 增强数据暂不可用（已回退为币安实时强平流统计）：
                {formatUserErrorZh(overview.coinglass_error, { proxyMode })}
              </span>
              <button
                type="button"
                className="bn-tiny-btn"
                onClick={onOpenSettingsDrawer}
              >
                核对 CoinGlass 密钥
              </button>
            </div>
          )}

          <div className="ar-split-grid">
            <div style={{ display: 'flex', flexDirection: 'column', gap: 14, minWidth: 0 }}>
              {/* CoinGlass Liquidation Magnet Wall */}
              <div className="ar-card num">
                <div
                  style={{
                    display: 'flex',
                    justifyContent: 'space-between',
                    alignItems: 'center',
                    flexWrap: 'wrap',
                    gap: 6,
                    marginBottom: 12,
                  }}
                >
                  <span style={{ fontSize: 15, fontWeight: 700, lineHeight: '22px' }}>
                    <span>{symbol} 清算密集磁吸墙 (本地 OI × 多空比高倍筹码分布</span>
                    <span style={{ whiteSpace: 'nowrap', display: 'inline-flex', alignItems: 'center', gap: 6, verticalAlign: 'middle' }}>
                      <span>估算)</span>
                      <HelpTip label="清算密集磁吸墙" text={LIQ_MAGNET_HELP_TEXT} />
                    </span>
                  </span>
                  <span style={{ color: 'var(--color-TertiaryText)', fontSize: 12 }}>
                    已同步至合约 K 线叠图图层
                  </span>
                </div>

                {overview ? (
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                    {shortBands.map((b) => renderLiquidationBandRow(b, liqBandDecimals, true))}

                    <div
                      style={{
                        padding: '6px 12px',
                        borderRadius: 6,
                        border: '1px dashed var(--color-PrimaryYellow)',
                        display: 'flex',
                        justifyContent: 'space-between',
                        alignItems: 'center',
                        flexWrap: 'wrap',
                        gap: 6,
                        fontWeight: 700,
                        color: 'var(--color-PrimaryYellow)',
                      }}
                    >
                      <span>当前合约标记价锚点</span>
                      <span>{formatSmartPrice(overview.mark_price, liqBandDecimals)} USDT</span>
                    </div>

                    {longBands.map((b) => renderLiquidationBandRow(b, liqBandDecimals, false))}

                    {shortBands.length === 0 && longBands.length === 0 && (
                      <div
                        style={{
                          padding: '10px 12px',
                          textAlign: 'center',
                          color: 'var(--color-TertiaryText)',
                          fontSize: 12,
                        }}
                      >
                        当前标的暂无可估算的 10x–100x 清算密集区（OI 或标记价不足）
                      </div>
                    )}
                  </div>
                ) : (
                  <div
                    aria-busy={loading || undefined}
                    style={{
                      minHeight: 330,
                      display: 'flex',
                      flexDirection: 'column',
                      justifyContent: loading ? 'space-between' : 'center',
                      gap: 6,
                    }}
                  >
                    {loading ? (
                      <>
                        {[0, 1, 2, 3].map((i) => (
                          <div
                            key={`skel-short-${i}`}
                            className="ct-skeleton-line"
                            style={{ height: 30, borderRadius: 6 }}
                          />
                        ))}
                        <div
                          style={{
                            padding: '6px 12px',
                            borderRadius: 6,
                            border: '1px dashed var(--color-PrimaryYellow)',
                            color: 'var(--color-PrimaryYellow)',
                            fontSize: 12,
                            textAlign: 'center',
                          }}
                        >
                          正在拉取 {symbol} 持仓量与多空筹码估算清算磁吸区...
                        </div>
                        {[0, 1, 2, 3].map((i) => (
                          <div
                            key={`skel-long-${i}`}
                            className="ct-skeleton-line"
                            style={{ height: 30, borderRadius: 6 }}
                          />
                        ))}
                      </>
                    ) : (
                      <div
                        style={{
                          padding: '18px 12px',
                          borderRadius: 6,
                          border: '1px dashed var(--color-Line)',
                          textAlign: 'center',
                          color: 'var(--color-TertiaryText)',
                          fontSize: 12,
                        }}
                      >
                        暂无 {symbol} 清算磁吸估算数据，可点击上方「立即刷新」重试
                      </div>
                    )}
                  </div>
                )}
              </div>

              {/* OI Curve + Long/Short Ratio Dual Cards */}
              <div className="ar-two-col num">
                <div className="ar-card">
                  <div
                    style={{
                      display: 'flex',
                      justifyContent: 'space-between',
                      alignItems: 'center',
                      flexWrap: 'wrap',
                      gap: 8,
                      marginBottom: 8,
                    }}
                  >
                    <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                      <span style={{ fontWeight: 700 }}>合约持仓量 (OI) 趋势 ({period})</span>
                      {oiChartModel && (
                        <span className="micro-badge">{oiChartModel.spanLabel}</span>
                      )}
                    </div>
                    <div style={{ display: 'inline-flex', alignItems: 'center', gap: 8, fontSize: 12 }}>
                      <span style={{ color: 'var(--color-TertiaryText)' }}>
                        {overview ? formatOiCompactDollar(overview.current_oi_usdt) : '--'}
                      </span>
                      {oiChartModel && (
                        <span
                          style={{
                            fontWeight: 600,
                            color: oiChartModel.rising ? 'var(--color-Buy)' : 'var(--color-Sell)',
                          }}
                        >
                          区间 {formatSignedPct(oiChartModel.deltaPct)} ({formatSignedCompactUsd(oiChartModel.deltaUsd)})
                        </span>
                      )}
                    </div>
                  </div>
                  <OiMiniAreaChart model={oiChartModel} />
                </div>

                <div className="ar-card" style={{ display: 'flex', flexDirection: 'column', justifyContent: 'space-between', gap: 10 }}>
                  <div style={{ fontWeight: 700 }}>大户持仓结构与主动成交情绪 ({period})</div>
                  {(() => {
                    const hasTopLs =
                      overview !== null &&
                      isFiniteNumber(overview.top_trader_long_pct) &&
                      isFiniteNumber(overview.top_trader_short_pct);
                    const hasTaker =
                      overview !== null &&
                      isFiniteNumber(overview.taker_buy_pct) &&
                      isFiniteNumber(overview.taker_sell_pct);
                    return (
                      <>
                        <div>
                          <div style={{ display: 'flex', justifyContent: 'space-between', marginBottom: 4, fontSize: 12 }}>
                            <span style={{ color: hasTopLs ? 'var(--color-Buy)' : 'var(--color-TertiaryText)' }}>
                              顶级大户多头 {hasTopLs ? formatPct(overview.top_trader_long_pct, 2) : '--'}
                            </span>
                            <span style={{ color: hasTopLs ? 'var(--color-Sell)' : 'var(--color-TertiaryText)' }}>
                              顶级大户空头 {hasTopLs ? formatPct(overview.top_trader_short_pct, 2) : '--'}
                            </span>
                          </div>
                          <div
                            style={{
                              height: 10,
                              borderRadius: 5,
                              background: hasTopLs ? 'var(--color-Sell)' : 'var(--color-Line)',
                              overflow: 'hidden',
                            }}
                          >
                            <div
                              style={{
                                width: hasTopLs
                                  ? `${Math.min(100, Math.max(0, overview.top_trader_long_pct))}%`
                                  : '0%',
                                height: '100%',
                                background: 'var(--color-Buy)',
                              }}
                            />
                          </div>
                        </div>

                        <div>
                          <div style={{ display: 'flex', justifyContent: 'space-between', marginBottom: 4, fontSize: 12 }}>
                            <span style={{ color: hasTaker ? 'var(--color-Buy)' : 'var(--color-TertiaryText)' }}>
                              主动吃单买量 {hasTaker ? formatPct(overview.taker_buy_pct, 1) : '--'}
                            </span>
                            <span style={{ color: hasTaker ? 'var(--color-Sell)' : 'var(--color-TertiaryText)' }}>
                              主动砸盘卖量 {hasTaker ? formatPct(overview.taker_sell_pct, 1) : '--'}
                            </span>
                          </div>
                          <div
                            style={{
                              height: 10,
                              borderRadius: 5,
                              background: hasTaker ? 'var(--color-Sell)' : 'var(--color-Line)',
                              overflow: 'hidden',
                            }}
                          >
                            <div
                              style={{
                                width: hasTaker
                                  ? `${Math.min(100, Math.max(0, overview.taker_buy_pct))}%`
                                  : '0%',
                                height: '100%',
                                background: 'var(--color-Buy)',
                              }}
                            />
                          </div>
                        </div>
                      </>
                    );
                  })()}
                </div>
              </div>

              {/* Extreme Positive & Negative Funding Leaderboards */}
              <div className="ar-two-col num">
                <FundingLeaderboardCard
                  title="正向资金费率极值排行 (多头拥挤)"
                  items={fundingLeaderboards.positive}
                  onSelectSymbol={selectSymbol}
                  onJumpToFuturesChart={onJumpToFuturesChart}
                />
                <FundingLeaderboardCard
                  title="负向资金费率极值排行 (空头付费 / 防轧空)"
                  items={fundingLeaderboards.negative}
                  onSelectSymbol={selectSymbol}
                  onJumpToFuturesChart={onJumpToFuturesChart}
                />
              </div>
              <LiveLiquidationsCard
                recentLiquidations={overview?.recent_liquidations ?? EMPTY_LIQS}
                propLiveLiqs={propLiveLiqs}
                propWsStatus={propWsStatus}
                localWsStatus={localWsStatus}
                anomalyStore={anomalyStore}
                ruleConfig={ruleConfig}
                proxyMode={proxyMode}
                onSelectSymbol={selectSymbol}
                onJumpToFuturesChart={onJumpToFuturesChart}
              />
            </div>
            <MemoElfFeedAside
              symbol={symbol}
              elfFilter={elfFilter}
              filteredElf={filteredElf}
              totalElfCount={elfItems.length}
              emptyElfState={emptyElfState}
              onChangeElfFilter={setElfFilter}
              onOpenRulesTab={handleOpenRulesTab}
              onSelectSymbol={selectSymbol}
              onJumpToFuturesChart={onJumpToFuturesChart}
            />
          </div>
        </>
      ) : (
        /* Sub-View 2: Custom Price Phone Alert Rules + ShortTermElf Threshold & Cooldown Manager */
        <div className="ar-two-col" style={{ marginTop: 14 }}>
          <div className="ar-card" style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div style={{ fontSize: 16, fontWeight: 700 }}>
              自定义价格突破 / 跌破语音电话闹钟
            </div>

            {(!voicePhoneEnabled || !popupEnabled) && (
              <div
                role="status"
                aria-live="polite"
                style={{
                  padding: '10px 12px',
                  borderRadius: 8,
                  background: !voicePhoneEnabled ? 'var(--color-DepthSellBg)' : 'rgba(240, 185, 11, 0.12)',
                  border: !voicePhoneEnabled ? '1px solid var(--color-Sell)' : '1px solid var(--color-PrimaryYellow)',
                  display: 'flex',
                  justifyContent: 'space-between',
                  alignItems: 'center',
                  gap: 10,
                  flexWrap: 'wrap',
                }}
              >
                <span style={{ color: 'var(--color-PrimaryText)' }}>
                  {!voicePhoneEnabled && !popupEnabled
                    ? '全局语音电话直呼与桌面弹窗当前均未开启，规则触发时仅写入警报记录与声音播报（若已开启声音），不会呼入手机或弹出桌面窗。'
                    : !voicePhoneEnabled
                      ? '全局语音电话直呼当前未开启，规则触发时仅本机弹窗与语音播报，不会呼入手机。'
                      : '桌面信号弹窗当前未开启，规则触发时不会弹出桌面提醒窗（仅写入警报记录并按规则拨打电话）。'}
                </span>
                <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                  {!popupEnabled && onEnablePopup && (
                    <button
                      type="button"
                      className="bn-btn-yellow"
                      style={{ height: 28, padding: '0 10px', fontSize: 12 }}
                      onClick={() => void onEnablePopup()}
                    >
                      一键开启桌面弹窗
                    </button>
                  )}
                  {!voicePhoneEnabled && (
                    <button
                      type="button"
                      className={!popupEnabled && onEnablePopup ? 'bn-btn-gray' : 'bn-btn-yellow'}
                      style={{ height: 28, padding: '0 10px', fontSize: 12 }}
                      onClick={onOpenSettingsDrawer}
                    >
                      去「系统设置」开启语音电话直呼
                    </button>
                  )}
                </div>
              </div>
            )}

            {ruleStatusMsg && (
              <div
                role="status"
                aria-live="polite"
                style={{
                  padding: '8px 12px',
                  borderRadius: 6,
                  background: 'var(--color-CardBg)',
                  border: '1px solid var(--color-PrimaryYellow)',
                  color: 'var(--color-PrimaryYellow)',
                }}
              >
                {ruleStatusMsg}
              </div>
            )}

            <div className="ar-form-two-col">
              <div style={{ minWidth: 0 }}>
                <div style={{ color: 'var(--color-TertiaryText)', marginBottom: 4 }}>监控合约</div>
                <div className="bn-field num" style={{ height: 36 }}>
                  <input
                    aria-label="预警合约代码"
                    maxLength={FUTURES_SYMBOL_INPUT_MAX_LEN}
                    value={ruleSym}
                    onChange={(e) => setRuleSym(e.target.value.slice(0, FUTURES_SYMBOL_INPUT_MAX_LEN).toUpperCase())}
                    placeholder="BTCUSDT"
                  />
                </div>
              </div>

              <div style={{ minWidth: 0 }}>
                <div style={{ color: 'var(--color-TertiaryText)', marginBottom: 4 }}>触发方向</div>
                <select
                  aria-label="预警触发方向"
                  className="ct-select"
                  style={{ width: '100%', height: 36 }}
                  value={ruleCond}
                  onChange={(e) => setRuleCond(e.target.value as PriceCondition)}
                >
                  <option value="CrossAbove">向上突破 (&gt;=)</option>
                  <option value="CrossBelow">向下跌破 (&lt;=)</option>
                </select>
              </div>
            </div>

            <div className="ar-form-two-col">
              <div style={{ minWidth: 0 }}>
                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 6, flexWrap: 'wrap', marginBottom: 4 }}>
                  <span style={{ color: 'var(--color-TertiaryText)' }}>预警目标价格 (USDT)</span>
                  <span className="num" style={{ fontSize: 11, color: 'var(--color-SecondaryText)' }}>
                    当前参考价：{ruleRefPrice !== null ? `$${formatSmartPrice(ruleRefPrice, undefined, normRuleSym)}` : '--'}
                  </span>
                </div>
                <div className="bn-field num" style={{ height: 36 }}>
                  <input
                    aria-label="预警目标价格"
                    placeholder="输入预警目标价"
                    maxLength={16}
                    value={rulePrice}
                    onChange={(e) => setRulePrice(e.target.value)}
                  />
                </div>
                {ruleRefPrice !== null && (
                  <div style={{ display: 'flex', gap: 6, marginTop: 6, flexWrap: 'wrap' }}>
                    <button
                      type="button"
                      className="bn-tiny-btn"
                      onClick={() => fillRulePrice(1)}
                    >
                      填入现价
                    </button>
                    <button
                      type="button"
                      className="bn-tiny-btn"
                      onClick={() => fillRulePrice(1.03, 'CrossAbove')}
                    >
                      +3% 突破
                    </button>
                    <button
                      type="button"
                      className="bn-tiny-btn"
                      onClick={() => fillRulePrice(0.97, 'CrossBelow')}
                    >
                      -3% 跌破
                    </button>
                  </div>
                )}
              </div>
              <div style={{ minWidth: 0 }}>
                <div style={{ color: 'var(--color-TertiaryText)', marginBottom: 4 }}>战术备注 (选填)</div>
                <div className="bn-field" style={{ height: 36 }}>
                  <input
                    aria-label="战术备注"
                    placeholder="如：突破周线追多"
                    maxLength={200}
                    value={ruleNote}
                    onChange={(e) => setRuleNote(e.target.value)}
                  />
                </div>
              </div>
            </div>

            <div style={{ display: 'flex', gap: 18, flexWrap: 'wrap' }}>
              <label style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                <input
                  type="checkbox"
                  checked={rulePhone}
                  onChange={(e) => setRulePhone(e.target.checked)}
                  style={{ accentColor: '#FCD535' }}
                />
                <span>触发时立即拨打国内语音电话</span>
              </label>
              <label style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                <input
                  type="checkbox"
                  checked={ruleOneShot}
                  onChange={(e) => setRuleOneShot(e.target.checked)}
                  style={{ accentColor: '#FCD535' }}
                />
                <span>单次触发后自动关闭 (防重复响铃)</span>
              </label>
            </div>

            <button
              type="button"
              className="bn-btn-yellow"
              disabled={busyRuleId !== null}
              style={{ height: 38 }}
              onClick={() => void handleAddPriceRule()}
            >
              {busyRuleId === '__adding__' ? '添加中...' : '添加点位电话预警'}
            </button>

            <div className="bn-table-scroll" style={{ marginTop: 6 }}>
              <table className="bn-tbl num">
                <thead>
                  <tr>
                    <th>合约</th>
                    <th className="num-col">条件与目标价</th>
                    <th>战术备注</th>
                    <th>电话</th>
                    <th>状态</th>
                    <th>操作</th>
                  </tr>
                </thead>
                <tbody>
                  {rules.map((r) => {
                    const noteText = r.note.trim();
                    const status = getPriceRuleStatusMeta(r);
                    const isBusy = busyRuleId !== null;
                    return (
                      <tr key={r.id}>
                        <td style={{ whiteSpace: 'nowrap' }}><b>{r.symbol}</b></td>
                        <td
                          className="num-col"
                          style={{
                            whiteSpace: 'nowrap',
                            color: r.condition === 'CrossAbove' ? 'var(--color-Buy)' : 'var(--color-Sell)',
                            fontWeight: 600,
                          }}
                        >
                          {r.condition === 'CrossAbove' ? '>=' : '<='} {formatSmartPrice(r.target_price, undefined, r.symbol)}
                        </td>
                        <td
                          style={{
                            minWidth: 96,
                            maxWidth: 180,
                            overflowWrap: 'anywhere',
                            wordBreak: 'break-word',
                            color: noteText ? 'var(--color-SecondaryText)' : 'var(--color-TertiaryText)',
                          }}
                          title={noteText || undefined}
                        >
                          {noteText || '--'}
                        </td>
                        <td style={{ whiteSpace: 'nowrap' }}>
                          {r.phone_call_enabled ? (
                            voicePhoneEnabled ? (
                              '直呼开启'
                            ) : (
                              <span
                                style={{ color: 'var(--color-PrimaryYellow)' }}
                                title={
                                  popupEnabled
                                    ? '全局语音电话直呼当前未开启，规则触发时仅本机弹窗'
                                    : '全局语音电话直呼与桌面弹窗均未开启，规则触发时仅写入记录与声音播报'
                                }
                              >
                                已勾直呼（全局未开）
                              </span>
                            )
                          ) : popupEnabled ? (
                            '仅弹窗'
                          ) : (
                            '仅站内记录'
                          )}
                        </td>
                        <td style={{ whiteSpace: 'nowrap', color: status.color }}>
                          {status.label}
                        </td>
                        <td>
                          <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'nowrap' }}>
                            <button
                              type="button"
                              className="bn-tiny-btn"
                              aria-label={`${status.toggleLabel} ${r.symbol} 点位预警`}
                              style={{ whiteSpace: 'nowrap' }}
                              disabled={isBusy}
                              onClick={() => void handleTogglePriceRule(r)}
                            >
                              {status.toggleLabel}
                            </button>
                            {confirmDeleteRuleId === r.id ? (
                              <>
                                <button
                                  type="button"
                                  className="bn-tiny-btn"
                                  aria-label={`确认删除 ${r.symbol} 点位预警`}
                                  style={{ whiteSpace: 'nowrap', color: 'var(--color-Sell)', borderColor: 'var(--color-Sell)', fontWeight: 700 }}
                                  disabled={isBusy}
                                  onClick={() => void handleDeletePriceRule(r)}
                                >
                                  确认删除
                                </button>
                                <button
                                  type="button"
                                  className="bn-tiny-btn"
                                  aria-label={`取消删除 ${r.symbol} 点位预警`}
                                  style={{ whiteSpace: 'nowrap' }}
                                  disabled={isBusy}
                                  onClick={() => setConfirmDeleteRuleId(null)}
                                >
                                  取消
                                </button>
                              </>
                            ) : (
                              <button
                                type="button"
                                className="bn-tiny-btn"
                                aria-label={`删除 ${r.symbol} 点位预警`}
                                style={{ whiteSpace: 'nowrap' }}
                                disabled={isBusy}
                                onClick={() => setConfirmDeleteRuleId(r.id)}
                              >
                                删除
                              </button>
                            )}
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                  {rules.length === 0 && (
                    <tr>
                      <td colSpan={6} style={{ color: 'var(--color-TertiaryText)' }}>
                        暂无自定义点位闹钟，上方输入目标价即可设置半夜破位语音电话直呼。
                      </td>
                    </tr>
                  )}
                </tbody>
              </table>
            </div>
          </div>

          <div className="ar-card num" style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div style={{ fontSize: 16, fontWeight: 700 }}>
              短线精灵异动阈值与防骚扰冷却锁配置
            </div>

            <div className="ar-form-two-col">
              {ANOMALY_NUMERIC_FIELDS.map((field) => {
                const inputId = `anomaly-cfg-${field.key}`;
                return (
                  <div key={field.key} style={{ minWidth: 0 }}>
                    <div
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        justifyContent: 'space-between',
                        gap: 6,
                        marginBottom: 4,
                        color: 'var(--color-TertiaryText)',
                      }}
                    >
                      <div style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                        <label htmlFor={inputId}>{field.label}</label>
                        <HelpTip label={field.label} text={field.help} />
                      </div>
                      <span style={{ fontSize: 10, color: 'var(--color-TertiaryText)' }}>
                        默认 {field.fallback}
                      </span>
                    </div>
                    <div className="bn-field" style={{ height: 34 }}>
                      <input
                        id={inputId}
                        type="text"
                        inputMode={field.isInteger ? 'numeric' : 'decimal'}
                        maxLength={16}
                        aria-label={field.label}
                        value={cfgText[field.key]}
                        onChange={(e) =>
                          setCfgText((prev) => ({ ...prev, [field.key]: e.target.value }))
                        }
                        onBlur={(e) => handleCommitConfigField(field.key, e.relatedTarget)}
                      />
                    </div>
                  </div>
                );
              })}
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
              <label style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10 }}>
                <span>1m / 5m 急速拉升与跳水联动拨打语音电话</span>
                <input
                  type="checkbox"
                  checked={cfgDraft.phone_on_rapid_move}
                  onChange={(e) => setCfgDraft({ ...cfgDraft, phone_on_rapid_move: e.target.checked })}
                  style={{ accentColor: '#FCD535', flexShrink: 0 }}
                />
              </label>
              <label style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10 }}>
                <span>60s 大额连环爆仓联动拨打语音电话</span>
                <input
                  type="checkbox"
                  checked={cfgDraft.phone_on_liquidation_cascade}
                  onChange={(e) =>
                    setCfgDraft({ ...cfgDraft, phone_on_liquidation_cascade: e.target.checked })
                  }
                  style={{ accentColor: '#FCD535', flexShrink: 0 }}
                />
              </label>
              <label style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 10 }}>
                <span>极端资金费率 / OI 突增联动拨打语音电话</span>
                <input
                  type="checkbox"
                  checked={cfgDraft.phone_on_oi_funding}
                  onChange={(e) => setCfgDraft({ ...cfgDraft, phone_on_oi_funding: e.target.checked })}
                  style={{ accentColor: '#FCD535', flexShrink: 0 }}
                />
              </label>
            </div>

            <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
              <button
                type="button"
                data-anomaly-action="save"
                className="bn-btn-yellow"
                style={{ height: 38, flex: '1 1 180px' }}
                onPointerDown={() => markPendingAnomalyAction('save')}
                onMouseDown={() => markPendingAnomalyAction('save')}
                onClick={() => void handleSaveConfig()}
              >
                保存短线精灵阈值配置
              </button>
              {confirmResetConfig ? (
                <>
                  <button
                    type="button"
                    className="bn-btn-gray"
                    style={{ height: 38, color: 'var(--color-Sell)', borderColor: 'var(--color-Sell)', fontWeight: 700 }}
                    onClick={() => void handleResetDefaultConfig()}
                  >
                    确认恢复默认
                  </button>
                  <button
                    type="button"
                    className="bn-btn-gray"
                    style={{ height: 38 }}
                    onClick={() => setConfirmResetConfig(false)}
                  >
                    取消
                  </button>
                </>
              ) : (
                <button
                  type="button"
                  className="bn-btn-gray"
                  style={{ height: 38 }}
                  onClick={() => setConfirmResetConfig(true)}
                >
                  恢复默认阈值
                </button>
              )}
            </div>
          </div>
        </div>
      )}
    </main>
  );
});
