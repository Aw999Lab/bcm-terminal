import type { AnomalyKind } from '../../src-tauri/crates/bcm-anomaly/bindings/AnomalyKind';
import type { AnomalyRuleConfig } from '../../src-tauri/crates/bcm-anomaly/bindings/AnomalyRuleConfig';
import type { DerivativesOverview } from '../../src-tauri/crates/bcm-anomaly/bindings/DerivativesOverview';
import type { ElfAnomalyItem } from '../../src-tauri/crates/bcm-anomaly/bindings/ElfAnomalyItem';
import type { FundingRateRankItem } from '../../src-tauri/crates/bcm-anomaly/bindings/FundingRateRankItem';
import type { LiquidationClusterBand } from '../../src-tauri/crates/bcm-anomaly/bindings/LiquidationClusterBand';
import type { LiquidationOrderTick } from '../../src-tauri/crates/bcm-anomaly/bindings/LiquidationOrderTick';
import type { LongShortRatioPoint } from '../../src-tauri/crates/bcm-anomaly/bindings/LongShortRatioPoint';
import type { OiSeriesPoint } from '../../src-tauri/crates/bcm-anomaly/bindings/OiSeriesPoint';
import type { PriceAlertRule } from '../../src-tauri/crates/bcm-anomaly/bindings/PriceAlertRule';
import type { PriceCondition } from '../../src-tauri/crates/bcm-anomaly/bindings/PriceCondition';
import type { TakerVolumePoint } from '../../src-tauri/crates/bcm-anomaly/bindings/TakerVolumePoint';
import type { AndroidNotificationStatusEvent } from '../../src-tauri/crates/bcm-app/bindings/AndroidNotificationStatusEvent';
import type { AppUpdateInfo } from '../../src-tauri/crates/bcm-app/bindings/AppUpdateInfo';
import type { AppUpdateProgress } from '../../src-tauri/crates/bcm-app/bindings/AppUpdateProgress';
import type { DiagnosticReport } from '../../src-tauri/crates/bcm-app/bindings/DiagnosticReport';
import type { FeishuAlarmStatus } from '../../src-tauri/crates/bcm-app/bindings/FeishuAlarmStatus';
import type { FuturesKlineUpdate } from '../../src-tauri/crates/bcm-app/bindings/FuturesKlineUpdate';
import type { FuturesMarkPriceUpdate } from '../../src-tauri/crates/bcm-core/bindings/FuturesMarkPriceUpdate';
import type { MemeRadarDashboardState } from '../../src-tauri/crates/bcm-app/bindings/MemeRadarDashboardState';
import type { PollerSyncSource } from '../../src-tauri/crates/bcm-app/bindings/PollerSyncSource';
import type { PollerSyncStatus } from '../../src-tauri/crates/bcm-app/bindings/PollerSyncStatus';
import type { RuntimeProfileInfo } from '../../src-tauri/crates/bcm-app/bindings/RuntimeProfileInfo';
import type { SecretStatus } from '../../src-tauri/crates/bcm-app/bindings/SecretStatus';
import type { StrategyDashboardState } from '../../src-tauri/crates/bcm-app/bindings/StrategyDashboardState';
import type { StrategyLogEntry } from '../../src-tauri/crates/bcm-app/bindings/StrategyLogEntry';
import type { TestChannelResult } from '../../src-tauri/crates/bcm-app/bindings/TestChannelResult';
import type { TraderPositionsDelta } from '../../src-tauri/crates/bcm-app/bindings/TraderPositionsDelta';
import type { AiFilterConfig } from '../../src-tauri/crates/bcm-strategy/bindings/AiFilterConfig';
import type { AutoPosition } from '../../src-tauri/crates/bcm-strategy/bindings/AutoPosition';
import type { BacktestReport } from '../../src-tauri/crates/bcm-strategy/bindings/BacktestReport';
import type { BacktestSegmentMetrics } from '../../src-tauri/crates/bcm-strategy/bindings/BacktestSegmentMetrics';
import type { ClosedMemeTrade } from '../../src-tauri/crates/bcm-strategy/bindings/ClosedMemeTrade';
import type { EquityPoint } from '../../src-tauri/crates/bcm-strategy/bindings/EquityPoint';
import type { EventCatalystBias } from '../../src-tauri/crates/bcm-strategy/bindings/EventCatalystBias';
import type { EventCatalystConfig } from '../../src-tauri/crates/bcm-strategy/bindings/EventCatalystConfig';
import type { ExecutionMode } from '../../src-tauri/crates/bcm-strategy/bindings/ExecutionMode';
import type { GoldenDogCandidate } from '../../src-tauri/crates/bcm-strategy/bindings/GoldenDogCandidate';
import type { MarketRegime } from '../../src-tauri/crates/bcm-strategy/bindings/MarketRegime';
import type { MemeSecurityAudit } from '../../src-tauri/crates/bcm-strategy/bindings/MemeSecurityAudit';
import type { MemeSniperConfig } from '../../src-tauri/crates/bcm-strategy/bindings/MemeSniperConfig';
import type { MemeSniperPortfolio } from '../../src-tauri/crates/bcm-strategy/bindings/MemeSniperPortfolio';
import type { OnchainChain } from '../../src-tauri/crates/bcm-strategy/bindings/OnchainChain';
import type { PaperMemePosition } from '../../src-tauri/crates/bcm-strategy/bindings/PaperMemePosition';
import type { PaperPortfolio } from '../../src-tauri/crates/bcm-strategy/bindings/PaperPortfolio';
import type { SimulatedTrade } from '../../src-tauri/crates/bcm-strategy/bindings/SimulatedTrade';
import type { StrategyConfig } from '../../src-tauri/crates/bcm-strategy/bindings/StrategyConfig';
import type { StrategyPreset } from '../../src-tauri/crates/bcm-strategy/bindings/StrategyPreset';
import type { StrategyRiskConfig } from '../../src-tauri/crates/bcm-strategy/bindings/StrategyRiskConfig';
import type { TradeAttributionBucket } from '../../src-tauri/crates/bcm-strategy/bindings/TradeAttributionBucket';
import type { TradeAttributionSummary } from '../../src-tauri/crates/bcm-strategy/bindings/TradeAttributionSummary';
import type { TradeReviewExportFormat } from '../../src-tauri/crates/bcm-strategy/bindings/TradeReviewExportFormat';
import type { TradeReviewExportKind } from '../../src-tauri/crates/bcm-strategy/bindings/TradeReviewExportKind';
import type { TradeReviewExportResult } from '../../src-tauri/crates/bcm-strategy/bindings/TradeReviewExportResult';
import type { WalkForwardSummary } from '../../src-tauri/crates/bcm-strategy/bindings/WalkForwardSummary';
import type { AnomalyWsStatus } from '../../src-tauri/crates/bcm-binance/bindings/AnomalyWsStatus';
import type { CoinPreferenceItem } from '../../src-tauri/crates/bcm-binance/bindings/CoinPreferenceItem';
import type { FuturesMarketSnapshot } from '../../src-tauri/crates/bcm-binance/bindings/FuturesMarketSnapshot';
import type { FuturesWsStatus } from '../../src-tauri/crates/bcm-binance/bindings/FuturesWsStatus';
import type { LobbyPage } from '../../src-tauri/crates/bcm-binance/bindings/LobbyPage';
import type { LobbyQuery } from '../../src-tauri/crates/bcm-binance/bindings/LobbyQuery';
import type { LobbyTraderCard } from '../../src-tauri/crates/bcm-binance/bindings/LobbyTraderCard';
import type { SparklinePoint } from '../../src-tauri/crates/bcm-binance/bindings/SparklinePoint';
import type { SquareCoinTag } from '../../src-tauri/crates/bcm-binance/bindings/SquareCoinTag';
import type { SquareComment } from '../../src-tauri/crates/bcm-binance/bindings/SquareComment';
import type { SquareCommentsPage } from '../../src-tauri/crates/bcm-binance/bindings/SquareCommentsPage';
import type { SquareFeedPage } from '../../src-tauri/crates/bcm-binance/bindings/SquareFeedPage';
import type { SquareFeedQuery } from '../../src-tauri/crates/bcm-binance/bindings/SquareFeedQuery';
import type { SquareFeedTab } from '../../src-tauri/crates/bcm-binance/bindings/SquareFeedTab';
import type { SquareFuturesShare } from '../../src-tauri/crates/bcm-binance/bindings/SquareFuturesShare';
import type { SquarePost } from '../../src-tauri/crates/bcm-binance/bindings/SquarePost';
import type { SquareQuotedPost } from '../../src-tauri/crates/bcm-binance/bindings/SquareQuotedPost';
import type { TraderFullSnapshot } from '../../src-tauri/crates/bcm-binance/bindings/TraderFullSnapshot';
import type { AlertCategory } from '../../src-tauri/crates/bcm-core/bindings/AlertCategory';
import type { AlertEvent } from '../../src-tauri/crates/bcm-core/bindings/AlertEvent';
import type { AlertSeverity } from '../../src-tauri/crates/bcm-core/bindings/AlertSeverity';
import type { AppSettings } from '../../src-tauri/crates/bcm-core/bindings/AppSettings';
import type { CopySizingInput } from '../../src-tauri/crates/bcm-core/bindings/CopySizingInput';
import type { CopySizingResult } from '../../src-tauri/crates/bcm-core/bindings/CopySizingResult';
import type { DeviationStatus } from '../../src-tauri/crates/bcm-core/bindings/DeviationStatus';
import type { EndpointHealth } from '../../src-tauri/crates/bcm-core/bindings/EndpointHealth';
import type { KlineBar } from '../../src-tauri/crates/bcm-core/bindings/KlineBar';
import type { OrderBookLevel } from '../../src-tauri/crates/bcm-core/bindings/OrderBookLevel';
import type { OrderBookSnapshot } from '../../src-tauri/crates/bcm-core/bindings/OrderBookSnapshot';
import type { PersonalAccountSnapshot } from '../../src-tauri/crates/bcm-core/bindings/PersonalAccountSnapshot';
import type { PersonalPosition } from '../../src-tauri/crates/bcm-core/bindings/PersonalPosition';
import type { PortfolioStatus } from '../../src-tauri/crates/bcm-core/bindings/PortfolioStatus';
import type { PositionComparisonReport } from '../../src-tauri/crates/bcm-core/bindings/PositionComparisonReport';
import type { PositionDeviationRow } from '../../src-tauri/crates/bcm-core/bindings/PositionDeviationRow';
import type { PositionSideLabel } from '../../src-tauri/crates/bcm-core/bindings/PositionSideLabel';
import type { ProxyMode } from '../../src-tauri/crates/bcm-core/bindings/ProxyMode';
import type { PublicTradeTick } from '../../src-tauri/crates/bcm-core/bindings/PublicTradeTick';
import type { RawOrderFill } from '../../src-tauri/crates/bcm-core/bindings/RawOrderFill';
import type { RawPositionHistory } from '../../src-tauri/crates/bcm-core/bindings/RawPositionHistory';
import type { SymbolTradeSpec } from '../../src-tauri/crates/bcm-core/bindings/SymbolTradeSpec';
import type { ThemeMode } from '../../src-tauri/crates/bcm-core/bindings/ThemeMode';
import type { ThreeTierLeverage } from '../../src-tauri/crates/bcm-core/bindings/ThreeTierLeverage';
import type { TickerTick } from '../../src-tauri/crates/bcm-core/bindings/TickerTick';
import type { TimelineActionKind } from '../../src-tauri/crates/bcm-core/bindings/TimelineActionKind';
import type { TimelineNode } from '../../src-tauri/crates/bcm-core/bindings/TimelineNode';
import type { TraderPosition } from '../../src-tauri/crates/bcm-core/bindings/TraderPosition';
import type { VoicePhoneProvider } from '../../src-tauri/crates/bcm-core/bindings/VoicePhoneProvider';
import type { WatchTier } from '../../src-tauri/crates/bcm-core/bindings/WatchTier';
import type { ChannelKind } from '../../src-tauri/crates/bcm-notify/bindings/ChannelKind';
import type { DispatchOutcome } from '../../src-tauri/crates/bcm-notify/bindings/DispatchOutcome';
import type { BackupExportOptions } from '../../src-tauri/crates/bcm-storage/bindings/BackupExportOptions';
import type { BackupExportResult } from '../../src-tauri/crates/bcm-storage/bindings/BackupExportResult';
import type { BackupImportMode } from '../../src-tauri/crates/bcm-storage/bindings/BackupImportMode';
import type { BackupImportResult } from '../../src-tauri/crates/bcm-storage/bindings/BackupImportResult';
import type { BackupLocalPrefs } from '../../src-tauri/crates/bcm-storage/bindings/BackupLocalPrefs';
import type { BackupPreviewResult } from '../../src-tauri/crates/bcm-storage/bindings/BackupPreviewResult';
import type { BackupSummary } from '../../src-tauri/crates/bcm-storage/bindings/BackupSummary';
import type { StoredAlertRecord } from '../../src-tauri/crates/bcm-storage/bindings/StoredAlertRecord';
import type { WatchedSquareCreatorRecord } from '../../src-tauri/crates/bcm-storage/bindings/WatchedSquareCreatorRecord';
import type { WatchedTraderRecord } from '../../src-tauri/crates/bcm-storage/bindings/WatchedTraderRecord';
import type { MobileMonitoringStatus } from '../../src-tauri/crates/tauri-plugin-bcm-android/bindings/MobileMonitoringStatus';

export type {
  AiFilterConfig,
  AlertCategory,
  AlertEvent,
  AlertSeverity,
  AndroidNotificationStatusEvent,
  AnomalyKind,
  AnomalyRuleConfig,
  AnomalyWsStatus,
  AppSettings,
  AppUpdateInfo,
  AppUpdateProgress,
  AutoPosition,
  BacktestReport,
  BacktestSegmentMetrics,
  BackupExportOptions,
  BackupExportResult,
  BackupImportMode,
  BackupImportResult,
  BackupLocalPrefs,
  BackupPreviewResult,
  BackupSummary,
  ChannelKind,
  CoinPreferenceItem,
  CopySizingInput,
  CopySizingResult,
  DerivativesOverview,
  DeviationStatus,
  DiagnosticReport,
  ClosedMemeTrade,
  DispatchOutcome,
  ElfAnomalyItem,
  EndpointHealth,
  EquityPoint,
  EventCatalystBias,
  EventCatalystConfig,
  ExecutionMode,
  FeishuAlarmStatus,
  FundingRateRankItem,
  FuturesKlineUpdate,
  FuturesMarketSnapshot,
  FuturesMarkPriceUpdate,
  FuturesWsStatus,
  GoldenDogCandidate,
  KlineBar,
  LiquidationClusterBand,
  LiquidationOrderTick,
  LobbyPage,
  LobbyQuery,
  LobbyTraderCard,
  LongShortRatioPoint,
  MarketRegime,
  MemeRadarDashboardState,
  MemeSecurityAudit,
  MemeSniperConfig,
  MemeSniperPortfolio,
  MobileMonitoringStatus,
  OiSeriesPoint,
  OnchainChain,
  OrderBookLevel,
  OrderBookSnapshot,
  PaperMemePosition,
  PaperPortfolio,
  PersonalAccountSnapshot,
  PersonalPosition,
  PollerSyncSource,
  PollerSyncStatus,
  PortfolioStatus,
  PositionComparisonReport,
  PositionDeviationRow,
  PositionSideLabel,
  PriceAlertRule,
  PriceCondition,
  ProxyMode,
  PublicTradeTick,
  RawOrderFill,
  RawPositionHistory,
  RuntimeProfileInfo,
  SecretStatus,
  SimulatedTrade,
  SparklinePoint,
  SquareCoinTag,
  SquareComment,
  SquareCommentsPage,
  SquareFeedPage,
  SquareFeedQuery,
  SquareFeedTab,
  SquareFuturesShare,
  SquarePost,
  SquareQuotedPost,
  StoredAlertRecord,
  StrategyConfig,
  StrategyDashboardState,
  StrategyLogEntry,
  StrategyPreset,
  StrategyRiskConfig,
  SymbolTradeSpec,
  TakerVolumePoint,
  TestChannelResult,
  ThemeMode,
  ThreeTierLeverage,
  TickerTick,
  TimelineActionKind,
  TimelineNode,
  TradeAttributionBucket,
  TradeAttributionSummary,
  TradeReviewExportFormat,
  TradeReviewExportKind,
  TradeReviewExportResult,
  TraderFullSnapshot,
  TraderPosition,
  TraderPositionsDelta,
  VoicePhoneProvider,
  WalkForwardSummary,
  WatchedSquareCreatorRecord,
  WatchedTraderRecord,
  WatchTier,
};

export type SecretKey =
  | 'feishu_webhook'
  | 'pushplus_token'
  | 'wxpusher_app_token'
  | 'wxpusher_uid'
  | 'miaotixing_id'
  | 'ntfy_topic_url'
  | 'coinglass_api_key'
  | 'binance_readonly_api_key'
  | 'binance_readonly_api_secret'
  | 'binance_testnet_api_key'
  | 'binance_testnet_api_secret'
  | 'ai_filter_api_key';

export interface SecretBatchEntry {
  key: SecretKey;
  value: string;
}

export interface FuturesMarketBackfillError {
  symbol: string;
  interval: string;
  message: string;
}

export interface BcmBridge {
  getSettings(): Promise<AppSettings>;
  getOverlayTheme?(): Promise<ThemeMode>;
  getOverlayPendingAlerts?(): Promise<AlertEvent[]>;
  onAlertOverlaySync?(cb: (alerts: AlertEvent[]) => void): Promise<() => void>;
  saveSettings(settings: AppSettings): Promise<void>;
  resetCorruptSettingsAndUnlock?(): Promise<AppSettings>;
  onSettingsUpdated?(cb: (settings: AppSettings) => void): Promise<() => void>;
  saveSecret(key: SecretKey, value: string): Promise<void>;
  saveSecretsBatch?(entries: SecretBatchEntry[]): Promise<void>;
  getSecretStatus(): Promise<SecretStatus>;
  testChannel(kind: ChannelKind): Promise<TestChannelResult>;
  testCoinGlassApiKey?(): Promise<TestChannelResult>;
  probeEndpoints(): Promise<EndpointHealth[]>;
  getEndpointHealth(): Promise<EndpointHealth[]>;
  listAlerts(limit: number): Promise<StoredAlertRecord[]>;
  triggerDemoAlert(): Promise<DispatchOutcome>;
  dismissOverlay(alertId?: string, jumpSymbol?: string): Promise<void>;
  onOverlayJumpSymbol?(cb: (symbol: string) => void): Promise<() => void>;
  getFeishuAlarmStatus?(): Promise<FeishuAlarmStatus>;
  stopFeishuAlarm?(): Promise<FeishuAlarmStatus>;
  testFeishuAlarm?(): Promise<FeishuAlarmStatus>;
  onFeishuAlarmState?(cb: (status: FeishuAlarmStatus) => void): Promise<() => void>;
  getInitialTicks(): Promise<TickerTick[]>;
  onTickerBatch(cb: (ticks: TickerTick[]) => void): Promise<() => void>;
  onAlertEvent(cb: (ev: AlertEvent) => void): Promise<() => void>;
  onAlertToastSilentUpdate(cb: (ev: AlertEvent) => void): Promise<() => void>;
  onAlertOverlayFallback?(cb: (ev: AlertEvent) => void): Promise<() => void>;

  queryCopyLobby(query: LobbyQuery, force?: boolean): Promise<LobbyPage>;
  getCachedCopyLobby(): Promise<LobbyPage | null>;
  getTraderSnapshot(portfolioId: string, timeRange?: string): Promise<TraderFullSnapshot>;
  getCachedTraderSnapshots(): Promise<TraderFullSnapshot[]>;
  listWatchedTraders(): Promise<WatchedTraderRecord[]>;
  upsertWatchedTrader(record: WatchedTraderRecord): Promise<WatchedTraderRecord[]>;
  removeWatchedTrader(portfolioId: string): Promise<WatchedTraderRecord[]>;
  onTraderSnapshotUpdated(cb: (snap: TraderFullSnapshot) => void): Promise<() => void>;
  onTraderPositionsDelta?(cb: (delta: TraderPositionsDelta) => void): Promise<() => void>;

  getDerivativesOverview(symbol: string, period?: string, force?: boolean): Promise<DerivativesOverview>;
  listElfAnomalies(limit: number): Promise<ElfAnomalyItem[]>;
  getAnomalyRuleConfig(): Promise<AnomalyRuleConfig>;
  getAnomalyWsStatus?(): Promise<AnomalyWsStatus>;
  saveAnomalyRuleConfig(config: AnomalyRuleConfig): Promise<AnomalyRuleConfig>;
  resetCorruptAnomalyConfigAndUnlock?(): Promise<AnomalyRuleConfig>;
  listPriceAlertRules(): Promise<PriceAlertRule[]>;
  upsertPriceAlertRule(rule: PriceAlertRule): Promise<PriceAlertRule[]>;
  deletePriceAlertRule(id: string): Promise<PriceAlertRule[]>;
  onElfAnomalyEvent(cb: (item: ElfAnomalyItem) => void): Promise<() => void>;
  onLiquidationTick(cb: (tick: LiquidationOrderTick) => void): Promise<() => void>;
  onAnomalyWsStatus?(cb: (status: AnomalyWsStatus) => void): Promise<() => void>;
  onDerivativesOverviewUpdated(cb: (ov: DerivativesOverview) => void): Promise<() => void>;
  onPollerSyncStatus?(cb: (status: PollerSyncStatus) => void): Promise<() => void>;

  getFuturesMarketSnapshot(symbol: string, interval: string): Promise<FuturesMarketSnapshot>;
  getFuturesWsStatus?(): Promise<FuturesWsStatus>;
  subscribeFuturesMarket(symbol: string, interval: string): Promise<void>;
  onFuturesKlineUpdate(cb: (upd: FuturesKlineUpdate) => void): Promise<() => void>;
  onFuturesDepthUpdate(cb: (ob: OrderBookSnapshot) => void): Promise<() => void>;
  onFuturesTradeTick(cb: (tr: PublicTradeTick) => void): Promise<() => void>;
  onFuturesMarkPriceUpdate(cb: (upd: FuturesMarkPriceUpdate) => void): Promise<() => void>;
  onFuturesWsStatus?(cb: (status: FuturesWsStatus) => void): Promise<() => void>;
  onFuturesMarketBackfill?(cb: (snap: FuturesMarketSnapshot) => void): Promise<() => void>;
  onFuturesMarketBackfillError?(cb: (err: FuturesMarketBackfillError) => void): Promise<() => void>;

  querySquareFeed(query: SquareFeedQuery, force?: boolean): Promise<SquareFeedPage>;
  getSquareComments(postId: string, pageIndex: number, pageSize: number): Promise<SquareCommentsPage>;
  fetchTrustedMediaImage?(url: string): Promise<string>;
  listWatchedSquareCreators(): Promise<WatchedSquareCreatorRecord[]>;
  upsertWatchedSquareCreator(record: WatchedSquareCreatorRecord): Promise<WatchedSquareCreatorRecord[]>;
  removeWatchedSquareCreator(authorId: string): Promise<WatchedSquareCreatorRecord[]>;
  listSquareBookmarks(): Promise<SquarePost[]>;
  toggleSquareBookmark(post: SquarePost): Promise<SquarePost[]>;
  listCachedSquarePosts(limit: number): Promise<SquarePost[]>;
  onSquareNewPost(cb: (post: SquarePost) => void): Promise<() => void>;

  getPersonalAccountSnapshot(): Promise<PersonalAccountSnapshot>;
  comparePersonalWithTrader(
    portfolioId: string,
    copyRatio: number,
    timeRange?: string,
  ): Promise<PositionComparisonReport>;

  checkAppUpdate(): Promise<AppUpdateInfo>;
  installAppUpdate(): Promise<boolean>;
  onAppUpdateProgress(cb: (progress: AppUpdateProgress) => void): Promise<() => void>;
  getRuntimeProfile(): Promise<RuntimeProfileInfo>;
  retryOpenPersistentDb?(): Promise<RuntimeProfileInfo>;

  getStrategyState(): Promise<StrategyDashboardState>;
  saveStrategyConfig(config: StrategyConfig): Promise<StrategyDashboardState>;
  runStrategyBacktest(
    symbol: string,
    interval: string,
    preset: StrategyPreset,
    limit?: number,
    risk?: StrategyRiskConfig,
    eventCatalyst?: EventCatalystConfig,
    costMultiplier?: number,
    walkForward?: boolean,
  ): Promise<BacktestReport>;
  compareStrategyPresets(
    symbol: string,
    interval: string,
    limit?: number,
    risk?: StrategyRiskConfig,
    eventCatalyst?: EventCatalystConfig,
    costMultiplier?: number,
    walkForward?: boolean,
  ): Promise<BacktestReport[]>;
  exportTradeReview?(
    kind: TradeReviewExportKind,
    format: TradeReviewExportFormat,
    backtestTrades?: SimulatedTrade[],
  ): Promise<TradeReviewExportResult>;
  resetPaperPortfolio(initialCapitalUsdt: number): Promise<StrategyDashboardState>;
  triggerStrategyKillSwitch(): Promise<StrategyDashboardState>;
  testTestnetConnection(): Promise<TestChannelResult>;
  onStrategyStateUpdated(cb: (state: StrategyDashboardState) => void): Promise<() => void>;

  getMemeRadarState(): Promise<MemeRadarDashboardState>;
  saveMemeSniperConfig(config: MemeSniperConfig): Promise<MemeRadarDashboardState>;
  scanGoldenDogsNow(): Promise<MemeRadarDashboardState>;
  paperSnipeGoldenDog(tokenAddress: string, chain?: string): Promise<MemeRadarDashboardState>;
  closePaperMemePosition(positionId: string): Promise<MemeRadarDashboardState>;
  resetPaperMemePortfolio(initialCapitalUsdt: number): Promise<MemeRadarDashboardState>;
  onMemeRadarUpdated(cb: (state: MemeRadarDashboardState) => void): Promise<() => void>;
  openExternalUrl(url: string): Promise<void>;

  getMobileMonitoringStatus?(): Promise<MobileMonitoringStatus>;
  requestMobileNotificationPermission?(): Promise<MobileMonitoringStatus>;
  setMobileBackgroundService?(enabled: boolean): Promise<MobileMonitoringStatus>;
  openMobileBatteryOptimizationSettings?(): Promise<MobileMonitoringStatus>;
  openMobileNotificationSettings?(): Promise<MobileMonitoringStatus>;
  onMobileMonitoringStatus?(cb: (status: MobileMonitoringStatus) => void): Promise<() => void>;
  onAndroidNotificationStatus?(cb: (status: AndroidNotificationStatusEvent) => void): Promise<() => void>;

  exportConfigBackup?(options: BackupExportOptions): Promise<BackupExportResult>;
  previewConfigBackup?(
    backupContent: string,
    passphrase?: string | null,
  ): Promise<BackupPreviewResult>;
  importConfigBackup?(
    backupContent: string,
    passphrase: string | null | undefined,
    mode: BackupImportMode,
  ): Promise<BackupImportResult>;
  exportDiagnosticReport?(): Promise<DiagnosticReport>;
}
