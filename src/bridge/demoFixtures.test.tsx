import { render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { defaultBridge } from './client';
import {
  DEMO_ALERT_RECORDS,
  DEMO_ELF_ANOMALIES,
  DEMO_LIQUIDATIONS,
  DEMO_SQUARE_POSTS,
  DEMO_TICKS,
  buildDemoBacktestReport,
  buildDemoDerivativesOverview,
  buildDemoFuturesSnapshot,
  buildDemoMemeRadarState,
  buildDemoSquareComments,
  buildDemoSquareFeed,
  buildDemoStrategyState,
} from './demoFixtures';
import { LeadTraderDetailView } from '../features/copy-trading/LeadTraderDetailView';
import { snapshotPositionsFetchedAt } from '../features/copy-trading/traderDisplay';

describe('demoFixtures relative timestamps (#537)', () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('keeps trader snapshots fresh relative to Date.now() even as browser session time advances', async () => {
    const initialNow = Date.now();
    const initialSnap = await defaultBridge.getTraderSnapshot('5108371059752839168', '30D');
    expect(Math.abs(initialNow - snapshotPositionsFetchedAt(initialSnap))).toBeLessThan(10_000);

    // Simulate leaving browser preview open for 40 hours (2400+ minutes) after module load
    const laterNow = initialNow + 2_401 * 60_000;
    vi.spyOn(Date, 'now').mockReturnValue(laterNow);

    const freshSnap = await defaultBridge.getTraderSnapshot('5108371059752839168', '30D');
    expect(laterNow - snapshotPositionsFetchedAt(freshSnap)).toBeLessThanOrEqual(120_000);
    expect(laterNow - freshSnap.fetched_at_ms).toBeLessThan(10_000);

    const cached = await defaultBridge.getCachedTraderSnapshots();
    expect(cached.length).toBeGreaterThan(0);
    for (const snap of cached) {
      expect(laterNow - snapshotPositionsFetchedAt(snap)).toBeLessThanOrEqual(120_000);
      expect(laterNow - snap.fetched_at_ms).toBeLessThan(10_000);
    }
  });

  it('renders LeadTraderDetailView in preview mode without stale-positions warning banner', async () => {
    const snap = await defaultBridge.getTraderSnapshot('5108371059752839168', '30D');
    render(
      <LeadTraderDetailView
        snapshot={snap}
        timeRange="30D"
        onChangeTimeRange={() => {}}
        watchedRecord={undefined}
        onUpsertWatch={async () => {}}
        onRemoveWatch={async () => {}}
        onBack={() => {}}
        onJumpToFuturesChart={() => {}}
      />,
    );

    expect(screen.getByText('BTCUSDT')).toBeInTheDocument();
    expect(screen.queryByText(/当前仓位数据更新于.*分钟前/)).not.toBeInTheDocument();
    expect(screen.queryByText(/非最新实时快照/)).not.toBeInTheDocument();
  });

  it('produces fresh timestamps across all preview fixture collections and builders', async () => {
    const baseNow = Date.now();
    for (const tick of DEMO_TICKS) {
      expect(Math.abs(baseNow - tick.event_time_ms)).toBeLessThan(60_000);
    }
    for (const liq of DEMO_LIQUIDATIONS) {
      expect(baseNow - liq.timestamp_ms).toBeGreaterThanOrEqual(0);
      expect(baseNow - liq.timestamp_ms).toBeLessThan(600_000);
    }
    for (const item of DEMO_ELF_ANOMALIES) {
      expect(baseNow - item.timestamp_ms).toBeGreaterThanOrEqual(0);
      expect(baseNow - item.timestamp_ms).toBeLessThan(600_000);
    }
    for (const rec of DEMO_ALERT_RECORDS) {
      expect(baseNow - rec.event.timestamp_ms).toBeGreaterThanOrEqual(0);
      expect(baseNow - rec.event.timestamp_ms).toBeLessThan(3_600_000);
    }
    for (const post of DEMO_SQUARE_POSTS) {
      const ageMs = baseNow - post.published_at_sec * 1000;
      expect(ageMs).toBeGreaterThanOrEqual(0);
      expect(ageMs).toBeLessThan(7_200_000);
    }

    const futureNow = baseNow + 3_600_000;
    vi.spyOn(Date, 'now').mockReturnValue(futureNow);

    const futures = buildDemoFuturesSnapshot('BTCUSDT', '15m');
    expect(Math.abs(futureNow - futures.fetched_at_ms)).toBeLessThan(5_000);
    expect(Math.abs(futureNow - futures.depth.updated_at_ms)).toBeLessThan(5_000);

    const deriv = buildDemoDerivativesOverview('BTCUSDT', '5m');
    expect(Math.abs(futureNow - deriv.fetched_at_ms)).toBeLessThan(5_000);
    expect(deriv.next_funding_time_ms).toBeGreaterThan(futureNow);

    const feed = buildDemoSquareFeed();
    expect(Math.abs(futureNow - feed.fetched_at_ms)).toBeLessThan(5_000);

    const comments = buildDemoSquareComments('sq-1001');
    expect(futureNow - comments.comments[0].comment_timestamp_ms).toBeLessThan(900_000);

    const strat = buildDemoStrategyState();
    expect(strat.logs[0].timestamp_ms).toBeGreaterThan(baseNow);

    const report = buildDemoBacktestReport('BTCUSDT', '15m', 'TrendBreakout', 240);
    expect(Math.abs(futureNow - report.equity_curve[report.equity_curve.length - 1].timestamp_ms)).toBeLessThan(5_000);

    const meme = buildDemoMemeRadarState();
    expect(Math.abs(futureNow - meme.last_scan_ms)).toBeLessThan(5_000);

    const [lobby, watchedTraders, priceRules, watchedCreators] = await Promise.all([
      defaultBridge.queryCopyLobby({
        page_number: 1,
        page_size: 20,
        data_type: 'ROI',
        time_range: '30D',
        hide_full: false,
        nickname: '',
      }),
      defaultBridge.listWatchedTraders(),
      defaultBridge.listPriceAlertRules(),
      defaultBridge.listWatchedSquareCreators(),
    ]);
    const lastSpark = lobby.items[0].sparkline[lobby.items[0].sparkline.length - 1];
    expect(futureNow - lastSpark.timestamp_ms).toBe(86_400_000);
    expect(futureNow - watchedTraders[0].added_at_ms).toBe(86_400_000 * 12);
    expect(futureNow - priceRules[0].created_at_ms).toBe(3_600_000);
    expect(watchedCreators[0].last_seen_post_ts).not.toBeNull();
    expect(futureNow - (watchedCreators[0].last_seen_post_ts ?? 0) * 1000).toBeLessThan(1_200_000);
    expect(watchedCreators[0].last_seen_post_ts).toBe(feed.posts[0].published_at_sec);
  });

  it('consumes risk and event_catalyst drafts in browser preview backtest mocks (#486)', async () => {
    const customRisk = {
      risk_per_trade_pct: 2.5,
      max_leverage: 10,
      daily_max_drawdown_pct: 5,
      max_open_positions: 2,
      initial_capital_usdt: 5000,
      max_portfolio_exposure_pct: 500,
      max_same_side_positions: 2,
    };
    const bullReports = await defaultBridge.compareStrategyPresets(
      'BTCUSDT',
      '15m',
      500,
      customRisk,
      { bias: 'Bullish', catalyst_note: '降息预期', pause_before_macro_event: false },
    );
    const bearReports = await defaultBridge.compareStrategyPresets(
      'BTCUSDT',
      '15m',
      500,
      customRisk,
      { bias: 'Bearish', catalyst_note: '利好出尽', pause_before_macro_event: false },
    );
    const bullEvent = bullReports.find((r) => r.preset === 'EventDrivenAoying')!;
    const bearEvent = bearReports.find((r) => r.preset === 'EventDrivenAoying')!;
    expect(bullEvent.initial_capital_usdt).toBe(5000);
    expect(bullEvent.trades[0].leverage).toBe(10);
    expect(bullEvent.total_return_pct).not.toBe(bearEvent.total_return_pct);
    expect(bullEvent.trades[0].side).toBe('Long');
    expect(bearEvent.trades[0].side).toBe('Short');
  });
});
