use bcm_anomaly::{
    AnomalyRuleConfig, DerivativesOverview, ElfAnomalyItem, FundingRateRankItem,
    LiquidationOrderTick, PriceAlertRule,
};
use bcm_binance::{
    build_futures_market_ws_urls, build_futures_public_ws_urls, normalize_coin_filter,
    normalize_kline_interval, sanitize_square_post_media,
    sanitize_trusted_media_url_opt, spawn_anomaly_ws_stream_with_status,
    spawn_futures_market_ws_stream_with_status, spawn_mini_ticker_stream_with_proxy,
    validate_futures_symbol, AnomalyWsEvent, AnomalyWsStatus, BinanceNetError, CopyTradeClient,
    DerivativesClient, DerivativesHttpPool, EgressCooldownRegistry, EndpointPool,
    FuturesMarketClient, FuturesMarketSnapshot, FuturesServerClock, FuturesWsEvent, FuturesWsStatus, LobbyPage,
    LobbyQuery, PersonalAccountClient, ProxyHttpClients, SquareClient, SquareCommentsPage,
    SquareFeedPage, SquareFeedQuery, SquareFeedTab, SquarePost, TraderFullSnapshot,
    DEFAULT_ANOMALY_WS_URLS, DEFAULT_BAPI_ENDPOINTS, DEFAULT_FAPI_ENDPOINTS,
    DEFAULT_FSTREAM_WS_URLS,
};
use bcm_core::{
    compare_personal_vs_trader, redact_secret, sanitize_error_for_ui,
    validate_optional_square_web_link, validate_optional_trusted_https_url, AlertCategory,
    AlertEvent, AlertSeverity, AppSettings, EndpointHealth, KlineBar, OrderBookSnapshot,
    PersonalAccountSnapshot, PortfolioStatus, PositionComparisonReport, PositionSideLabel,
    ProxyMode, PublicTradeTick, SymbolTradeSpec, ThemeMode, TickerTick, TraderComparisonInput,
    TraderPosition, TRUSTED_BINANCE_MEDIA_DOMAINS, TRUSTED_BINANCE_MEDIA_EXACT_HOSTS,
};
use bcm_notify::{ChannelKind, ChannelSecrets, DispatchOutcome, NotificationBus};
use bcm_storage::{
    log_event, platform_cipher_for_db_with_status, platform_cipher_in_memory,
    read_recent_app_logs, redact_log_message, secret_storage_backend_name, BackupExportOptions,
    BackupExportResult, BackupImportMode, BackupImportResult, BackupPreviewResult, LogLevel,
    MasterKeyStatus, Storage, StoredAlertRecord, WatchedSquareCreatorRecord, WatchedTraderRecord,
};
#[cfg(test)]
use bcm_storage::platform_cipher_for_db;
use bcm_strategy::{
    chain_address_key, compute_meme_trade_attribution, compute_trade_attribution,
    export_alert_logs_review, export_meme_trades_review, export_simulated_trades_review,
    fetch_token_prices_usd_with_report_and_proxy, fetch_token_prices_usd_with_report_proxy,
    normalize_chain_address, run_backtest_with_options, sample_sandbox_candidates,
    scan_golden_dogs_with_report_and_proxy, scan_golden_dogs_with_report_proxy,
    AlertReviewRecord, BacktestOptions, BacktestReport, EventCatalystConfig, ExecutionMode,
    GoldenDogCandidate, MemeSniperConfig, MemeSniperPortfolio, MtmPriceFetchResult,
    PaperLedgerSnapshot, PaperPortfolio, RiskGuard, SimulatedTrade, StrategyConfig,
    StrategyPreset, StrategyRiskConfig, TestnetExecutor, TradeAttributionSummary,
    TradeReviewExportFormat, TradeReviewExportKind, TradeReviewExportResult,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock as StdRwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, State};
#[cfg(desktop)]
use tauri::{Manager, PhysicalPosition};
#[cfg(all(desktop, target_os = "macos"))]
use tauri::LogicalSize;
#[cfg(all(desktop, not(target_os = "macos")))]
use tauri::PhysicalSize;
use tokio::sync::{broadcast, mpsc, watch, Notify, RwLock};
use tokio_util::sync::CancellationToken;
#[cfg(feature = "ts-export")]
use ts_rs::TS;

pub const FAPI_HEALTH_PATH: &str = "/fapi/v1/time";
pub const BAPI_HEALTH_PATH: &str = "/bapi/futures/v1/public/future/common/get-funding-info";
pub const TRUSTED_MEDIA_MAX_BYTES: usize = 8 * 1024 * 1024;
const TRUSTED_MEDIA_CACHE_MAX_ENTRIES: usize = 64;
const TRUSTED_MEDIA_CACHE_MAX_BYTES: usize = 24 * 1024 * 1024;

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = if chunk.len() > 1 { chunk[1] as usize } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as usize } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(triple >> 18) & 0x3F] as char);
        out.push(TABLE[(triple >> 12) & 0x3F] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(triple >> 6) & 0x3F] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[triple & 0x3F] as char
        } else {
            '='
        });
    }
    out
}

#[derive(Debug, Default)]
pub struct TrustedMediaCache {
    entries: HashMap<String, String>,
    order: VecDeque<String>,
    total_bytes: usize,
}

impl TrustedMediaCache {
    pub fn get(&mut self, key: &str) -> Option<String> {
        let val = self.entries.get(key)?.clone();
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
        }
        self.order.push_back(key.to_string());
        Some(val)
    }

    pub fn insert(&mut self, key: String, val: String) {
        if val.len() > TRUSTED_MEDIA_CACHE_MAX_BYTES {
            return;
        }
        if let Some(prev) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.len());
            if let Some(pos) = self.order.iter().position(|k| k == &key) {
                self.order.remove(pos);
            }
        }
        while self.entries.len() >= TRUSTED_MEDIA_CACHE_MAX_ENTRIES
            || self.total_bytes.saturating_add(val.len()) > TRUSTED_MEDIA_CACHE_MAX_BYTES
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.len());
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(val.len());
        self.order.push_back(key.clone());
        self.entries.insert(key, val);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.total_bytes = 0;
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

const ALLOWED_SECRET_KEYS: &[&str] = &[
    "feishu_webhook",
    "pushplus_token",
    "wxpusher_app_token",
    "wxpusher_uid",
    "miaotixing_id",
    "ntfy_topic_url",
    "coinglass_api_key",
    "binance_readonly_api_key",
    "binance_readonly_api_secret",
    "binance_testnet_api_key",
    "binance_testnet_api_secret",
    "ai_filter_api_key",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
#[serde(rename_all = "camelCase")]
pub struct AndroidNotificationStatusEvent {
    pub posted: bool,
    pub permission_granted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretBatchEntryInput {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Default)]
pub(crate) struct AndroidNotificationDedup {
    seen_ids: HashMap<String, i64>,
    seen_cooldown_keys: HashMap<String, i64>,
}

impl AndroidNotificationDedup {
    const MAX_ENTRIES: usize = 256;
    const ID_RETENTION_MS: i64 = 60_000;
    const COOLDOWN_MS: i64 = 5_000;

    fn prune(map: &mut HashMap<String, i64>, cutoff_ms: i64) {
        map.retain(|_, ts| *ts >= cutoff_ms);
        while map.len() > Self::MAX_ENTRIES {
            if let Some(oldest_key) = map
                .iter()
                .min_by_key(|(_, ts)| *ts)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest_key);
            } else {
                break;
            }
        }
    }

    pub(crate) fn should_post(&mut self, ev: &AlertEvent, now_ms: i64) -> bool {
        let cutoff = now_ms.saturating_sub(Self::ID_RETENTION_MS);
        Self::prune(&mut self.seen_ids, cutoff);
        Self::prune(&mut self.seen_cooldown_keys, cutoff);

        if !ev.id.is_empty() && self.seen_ids.contains_key(&ev.id) {
            return false;
        }
        let bypass_key_cooldown = matches!(ev.category, AlertCategory::SystemTest)
            || matches!(ev.severity, AlertSeverity::CriticalPhone);
        if !bypass_key_cooldown && !ev.cooldown_key.is_empty() {
            if let Some(&prev_ms) = self.seen_cooldown_keys.get(&ev.cooldown_key) {
                if now_ms.saturating_sub(prev_ms) < Self::COOLDOWN_MS {
                    return false;
                }
            }
        }
        if !ev.id.is_empty() {
            self.seen_ids.insert(ev.id.clone(), now_ms);
        }
        if !ev.cooldown_key.is_empty() {
            self.seen_cooldown_keys
                .insert(ev.cooldown_key.clone(), now_ms);
        }
        true
    }
}

#[derive(Debug)]
pub(crate) struct FuturesEmitThrottle {
    trade_interval: Duration,
    depth_interval: Duration,
    kline_interval: Duration,
    last_trade_emit: Option<Instant>,
    last_depth_emit: Option<Instant>,
    last_kline_emit: Option<Instant>,
    pending_trade: Option<PublicTradeTick>,
    pending_depth: Option<OrderBookSnapshot>,
    pending_kline: Option<FuturesKlineUpdate>,
}

impl FuturesEmitThrottle {
    pub(crate) fn new(trade_interval: Duration, depth_interval: Duration) -> Self {
        Self {
            trade_interval,
            depth_interval,
            kline_interval: trade_interval,
            last_trade_emit: None,
            last_depth_emit: None,
            last_kline_emit: None,
            pending_trade: None,
            pending_depth: None,
            pending_kline: None,
        }
    }

    pub(crate) fn on_kline(
        &mut self,
        now: Instant,
        upd: FuturesKlineUpdate,
    ) -> Option<FuturesKlineUpdate> {
        let force_immediate = upd.bar.is_closed
            || self.pending_kline.as_ref().is_some_and(|p| {
                p.bar.open_time_ms != upd.bar.open_time_ms
                    || p.symbol != upd.symbol
                    || p.interval != upd.interval
            });
        let can_emit = force_immediate
            || self
                .last_kline_emit
                .is_none_or(|prev| now.saturating_duration_since(prev) >= self.kline_interval);
        if can_emit {
            self.last_kline_emit = Some(now);
            self.pending_kline = None;
            Some(upd)
        } else {
            self.pending_kline = Some(upd);
            None
        }
    }

    pub(crate) fn on_trade(&mut self, now: Instant, tr: PublicTradeTick) -> Option<PublicTradeTick> {
        let can_emit = self
            .last_trade_emit
            .is_none_or(|prev| now.saturating_duration_since(prev) >= self.trade_interval);
        if can_emit {
            self.last_trade_emit = Some(now);
            self.pending_trade = None;
            Some(tr)
        } else {
            self.pending_trade = Some(tr);
            None
        }
    }

    pub(crate) fn on_depth(&mut self, now: Instant, ob: OrderBookSnapshot) -> Option<OrderBookSnapshot> {
        let can_emit = self
            .last_depth_emit
            .is_none_or(|prev| now.saturating_duration_since(prev) >= self.depth_interval);
        if can_emit {
            self.last_depth_emit = Some(now);
            self.pending_depth = None;
            Some(ob)
        } else {
            self.pending_depth = Some(ob);
            None
        }
    }

    pub(crate) fn next_flush_at(&self) -> Option<Instant> {
        let trade_due = self
            .pending_trade
            .as_ref()
            .and(self.last_trade_emit)
            .and_then(|t| t.checked_add(self.trade_interval));
        let depth_due = self
            .pending_depth
            .as_ref()
            .and(self.last_depth_emit)
            .and_then(|t| t.checked_add(self.depth_interval));
        let kline_due = self
            .pending_kline
            .as_ref()
            .and(self.last_kline_emit)
            .and_then(|t| t.checked_add(self.kline_interval));
        [trade_due, depth_due, kline_due].into_iter().flatten().min()
    }

    pub(crate) fn flush_due_kline(&mut self, now: Instant) -> Option<FuturesKlineUpdate> {
        let kline_due = self.pending_kline.is_some()
            && self
                .last_kline_emit
                .is_none_or(|prev| now.saturating_duration_since(prev) >= self.kline_interval);
        if kline_due {
            self.last_kline_emit = Some(now);
            self.pending_kline.take()
        } else {
            None
        }
    }

    pub(crate) fn flush_due(
        &mut self,
        now: Instant,
    ) -> (Option<PublicTradeTick>, Option<OrderBookSnapshot>) {
        let trade_due = self.pending_trade.is_some()
            && self
                .last_trade_emit
                .is_none_or(|prev| now.saturating_duration_since(prev) >= self.trade_interval);
        let flushed_trade = if trade_due {
            self.last_trade_emit = Some(now);
            self.pending_trade.take()
        } else {
            None
        };

        let depth_due = self.pending_depth.is_some()
            && self
                .last_depth_emit
                .is_none_or(|prev| now.saturating_duration_since(prev) >= self.depth_interval);
        let flushed_depth = if depth_due {
            self.last_depth_emit = Some(now);
            self.pending_depth.take()
        } else {
            None
        };

        (flushed_trade, flushed_depth)
    }
}

#[derive(Debug, Default)]
pub struct OverlayGeneration {
    seq: AtomicU64,
}

impl OverlayGeneration {
    pub fn bump(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn is_current(&self, gen_id: u64) -> bool {
        self.seq.load(Ordering::SeqCst) == gen_id
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct SecretStatus {
    pub has_feishu_webhook: bool,
    pub has_pushplus_token: bool,
    pub has_wxpusher_app_token: bool,
    pub has_wxpusher_uid: bool,
    pub has_miaotixing_id: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub has_ntfy_topic_url: Option<bool>,
    #[serde(default)]
    pub has_coinglass_api_key: bool,
    #[serde(default)]
    pub has_binance_readonly_api_key: bool,
    #[serde(default)]
    pub has_binance_readonly_api_secret: bool,
    #[serde(default)]
    pub has_binance_testnet_api_key: bool,
    #[serde(default)]
    pub has_binance_testnet_api_secret: bool,
    #[serde(default)]
    pub has_ai_filter_api_key: bool,
    pub feishu_webhook_masked: String,
    pub pushplus_token_masked: String,
    pub wxpusher_app_token_masked: String,
    pub wxpusher_uid_masked: String,
    pub miaotixing_id_masked: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub ntfy_topic_url_masked: Option<String>,
    #[serde(default)]
    pub coinglass_api_key_masked: String,
    #[serde(default)]
    pub binance_readonly_api_key_masked: String,
    #[serde(default)]
    pub binance_readonly_api_secret_masked: String,
    #[serde(default)]
    pub binance_testnet_api_key_masked: String,
    #[serde(default)]
    pub binance_testnet_api_secret_masked: String,
    #[serde(default)]
    pub ai_filter_api_key_masked: String,
    #[serde(default)]
    pub secret_storage_backend: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub undecryptable_keys: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct StrategyLogEntry {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub timestamp_ms: i64,
    pub level: String,
    pub symbol: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct StrategyDashboardState {
    pub config: StrategyConfig,
    pub portfolio: PaperPortfolio,
    pub logs: Vec<StrategyLogEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub attribution: Option<TradeAttributionSummary>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct MemeRadarDashboardState {
    pub config: MemeSniperConfig,
    pub portfolio: MemeSniperPortfolio,
    pub candidates: Vec<GoldenDogCandidate>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub last_scan_ms: i64,
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub attribution: Option<TradeAttributionSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct TestChannelResult {
    pub ok: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FuturesKlineUpdate {
    pub symbol: String,
    pub interval: String,
    pub bar: KlineBar,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct RuntimeProfileInfo {
    pub profile: Option<String>,
    pub sandbox: bool,
    pub has_alert_overlay: bool,
    pub app_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub startup_warnings: Option<Vec<String>>,
    #[serde(default)]
    pub db_degraded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub db_error_summary: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
#[serde(default)]
pub struct DiagnosticReport {
    pub filename: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub generated_at_ms: i64,
    pub app_version: String,
    pub platform: String,
    pub runtime_profile: String,
    pub db_degraded: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub worker_panic_count: u64,
    pub recent_logs_count: u32,
    pub markdown_text: String,
}

impl Default for DiagnosticReport {
    fn default() -> Self {
        Self {
            filename: String::new(),
            generated_at_ms: 0,
            app_version: String::new(),
            platform: String::new(),
            runtime_profile: "primary".to_string(),
            db_degraded: false,
            worker_panic_count: 0,
            recent_logs_count: 0,
            markdown_text: String::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
#[serde(rename_all = "lowercase")]
pub enum PollerSyncSource {
    Copy,
    Square,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct PollerSyncStatus {
    pub source: PollerSyncSource,
    pub ok: bool,
    pub error: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub timestamp_ms: i64,
}

impl PollerSyncStatus {
    pub fn ok(source: PollerSyncSource, timestamp_ms: i64) -> Self {
        Self {
            source,
            ok: true,
            error: None,
            timestamp_ms,
        }
    }

    pub fn failure(source: PollerSyncSource, raw_error: &str, timestamp_ms: i64) -> Self {
        Self {
            source,
            ok: false,
            error: Some(sanitize_error_for_ui(raw_error)),
            timestamp_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct AppUpdateInfo {
    pub supported: bool,
    pub update_available: bool,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub release_notes: Option<String>,
    pub published_at: Option<String>,
    pub release_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct AppUpdateProgress {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub downloaded_bytes: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub total_bytes: Option<u64>,
    pub percent: Option<u8>,
}

const GITHUB_RELEASES_LATEST_URL: &str =
    "https://github.com/Aw999Lab/bcm-terminal/releases/latest";
const GITHUB_UPDATER_MANIFEST_URL: &str =
    "https://github.com/Aw999Lab/bcm-terminal/releases/latest/download/latest.json";

type InflightLockMap = HashMap<(String, String), Arc<tokio::sync::Mutex<()>>>;
type SquareFeedCacheKey = (u8, u32, u32, Option<String>);
type SquareInflightLockMap = HashMap<SquareFeedCacheKey, Arc<tokio::sync::Mutex<()>>>;
type CopyLobbyCacheKey = (u32, u32, String, String, String, bool);
type CopyLobbyInflightLockMap = HashMap<CopyLobbyCacheKey, Arc<tokio::sync::Mutex<()>>>;
type TraderInflightLockMap = HashMap<String, Arc<tokio::sync::Mutex<()>>>;

pub const BAPI_POOL_TIMEOUT_SECS: u64 = 10;
const DEFAULT_COPY_LOBBY_CACHE_KEY: &str = "default";
const MAX_DERIVATIVES_CACHE_ENTRIES: usize = 32;
const MAX_LATEST_TRADER_SNAPSHOTS: usize = 64;
const MAX_WATCHED_TRADERS: usize = 50;
const MAX_PRICE_ALERT_RULES: usize = 200;
const MAX_WATCHED_SQUARE_CREATORS: usize = 50;
const MAX_SQUARE_BOOKMARK_JSON_BYTES: usize = 262_144;
const DECRYPT_FAILED_MASK: &str = "<decrypt_failed>";

#[inline]
fn sanitize_ui_result<T>(res: Result<T, String>) -> Result<T, String> {
    res.map_err(|e| sanitize_error_for_ui(&e))
}

fn validate_optional_trusted_media_url(
    raw: Option<&str>,
    field_label: &str,
    max_len: usize,
) -> Result<Option<String>, String> {
    let Some(url) = validate_optional_trusted_https_url(
        raw,
        field_label,
        max_len,
        TRUSTED_BINANCE_MEDIA_DOMAINS,
        TRUSTED_BINANCE_MEDIA_EXACT_HOSTS,
    )?
    else {
        return Ok(None);
    };
    if url.to_ascii_lowercase().contains("/square-default-avatar.") {
        return Ok(None);
    }
    Ok(Some(url))
}

fn secret_key_label_zh(key: &str) -> &'static str {
    match key {
        "feishu_webhook" | "feishu_webhook_url" => "飞书 Webhook",
        "pushplus_token" => "PushPlus Token",
        "wxpusher_app_token" => "WxPusher AppToken",
        "wxpusher_uid" => "WxPusher UID",
        "miaotixing_id" => "喵提醒 ID",
        "ntfy_topic_url" => "ntfy 推送频道",
        "coinglass_api_key" => "CoinGlass API Key",
        "binance_readonly_api_key" | "binance_readonly_api_secret" => "Binance 只读 API 密钥",
        "binance_testnet_api_key" | "binance_testnet_api_secret" => "Testnet API 密钥",
        "ai_filter_api_key" => "AI 过滤密钥",
        _ => "配置密钥",
    }
}

fn parse_sanitized_square_post(raw: &str) -> Option<SquarePost> {
    let mut post = serde_json::from_str::<SquarePost>(raw).ok()?;
    if post.id.trim().is_empty() {
        return None;
    }
    sanitize_square_post_media(&mut post);
    Some(post)
}

fn sanitize_watched_traders(mut list: Vec<WatchedTraderRecord>) -> Vec<WatchedTraderRecord> {
    for trader in &mut list {
        trader.avatar_url = sanitize_trusted_media_url_opt(trader.avatar_url.as_deref());
    }
    list
}

fn sanitize_watched_creators(
    mut list: Vec<WatchedSquareCreatorRecord>,
) -> Vec<WatchedSquareCreatorRecord> {
    for creator in &mut list {
        creator.avatar_url = sanitize_trusted_media_url_opt(creator.avatar_url.as_deref());
    }
    list
}

pub fn validate_lobby_query(query: &LobbyQuery) -> Result<LobbyQuery, String> {
    if query.page_number == 0 || query.page_number > 1_000 {
        return Err("分页页码须在 1 至 1000 之间".into());
    }
    if query.page_size == 0 || query.page_size > 50 {
        return Err("每页条数须在 1 至 50 之间".into());
    }
    let tr = if query.time_range.trim().is_empty() {
        "30D".to_string()
    } else {
        query.time_range.trim().to_ascii_uppercase()
    };
    if !matches!(tr.as_str(), "7D" | "30D" | "90D" | "180D") {
        return Err("时间范围仅支持 7D、30D、90D 或 180D".into());
    }
    let dt = if query.data_type.trim().is_empty() {
        "PNL".to_string()
    } else {
        query.data_type.trim().to_ascii_uppercase()
    };
    if !matches!(dt.as_str(), "PNL" | "ROI" | "MDD" | "AUM") {
        return Err("排序维度仅支持 PNL、ROI、MDD 或 AUM".into());
    }
    let nick = query.nickname.trim();
    if nick.chars().count() > 64 || nick.chars().any(char::is_control) {
        return Err("搜索昵称长度不得超过 64 个字符且不可包含控制字符".into());
    }
    Ok(LobbyQuery {
        page_number: query.page_number,
        page_size: query.page_size,
        time_range: tr,
        data_type: dt,
        nickname: nick.to_string(),
        hide_full: query.hide_full,
    })
}

pub(crate) async fn acquire_inflight_lock<K>(
    inflight: &tokio::sync::Mutex<HashMap<K, Arc<tokio::sync::Mutex<()>>>>,
    key: K,
) -> Arc<tokio::sync::Mutex<()>>
where
    K: Eq + std::hash::Hash,
{
    let mut guard = inflight.lock().await;
    guard.retain(|k, lock| k == &key || Arc::strong_count(lock) > 1);
    guard
        .entry(key)
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

fn insert_latest_trader_snapshot_bounded(
    map: &mut HashMap<String, Option<TraderFullSnapshot>>,
    watched_traders: &[WatchedTraderRecord],
    pid: String,
    snap: Option<TraderFullSnapshot>,
) {
    if map.len() >= MAX_LATEST_TRADER_SNAPSHOTS && !map.contains_key(&pid) {
        let watched_ids: HashSet<&str> = watched_traders
            .iter()
            .map(|w| w.portfolio_id.as_str())
            .collect();
        map.retain(|k, v| v.is_some() || watched_ids.contains(k.as_str()));
        while map.len() >= MAX_LATEST_TRADER_SNAPSHOTS {
            let victim = map
                .iter()
                .filter(|(k, _)| !watched_ids.contains(k.as_str()))
                .min_by_key(|(_, v)| v.as_ref().map(|s| s.fetched_at_ms).unwrap_or(i64::MIN))
                .or_else(|| {
                    map.iter().min_by_key(|(_, v)| {
                        v.as_ref().map(|s| s.fetched_at_ms).unwrap_or(i64::MIN)
                    })
                })
                .map(|(k, _)| k.clone());
            if let Some(k) = victim {
                map.remove(&k);
            } else {
                break;
            }
        }
    }
    map.insert(pid, snap);
}

const MAX_STARTUP_WARNINGS: usize = 32;
pub(crate) const MARKET_CACHE_STALE_EVICT_SECS: u64 = 24 * 60 * 60;
const MARKET_PRICE_PRUNE_INTERVAL_MS: i64 = 300_000;
const MAX_MARKET_PRICE_CACHE_ENTRIES: usize = 2048;

pub(crate) fn push_bounded_startup_warning(warnings: &mut Vec<String>, msg: impl Into<String>) {
    let raw = msg.into();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    if !warnings.iter().any(|existing| existing == trimmed) {
        warnings.push(trimmed.to_string());
    }
    if warnings.len() > MAX_STARTUP_WARNINGS {
        let excess = warnings.len() - MAX_STARTUP_WARNINGS;
        warnings.drain(..excess);
    }
}

fn should_run_periodic_prune(last_prune_ms: &AtomicI64, now_ms: i64, interval_ms: i64) -> bool {
    let prev = last_prune_ms.load(Ordering::Relaxed);
    now_ms.saturating_sub(prev) >= interval_ms
        && last_prune_ms
            .compare_exchange(prev, now_ms, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
}

#[derive(Debug, Default)]
pub(crate) struct AlertOverflowState {
    pub(crate) is_priority: bool,
    pub(crate) count: usize,
    pub(crate) symbols: Vec<String>,
    pub(crate) latest_title: Option<String>,
    pub(crate) latest_ts_ms: i64,
    pub(crate) has_critical: bool,
    pub(crate) flush_scheduled: bool,
}

impl AlertOverflowState {
    pub(crate) fn new_priority() -> Self {
        Self {
            is_priority: true,
            ..Self::default()
        }
    }

    pub(crate) fn record(&mut self, ev: &AlertEvent) -> bool {
        self.count += 1;
        if ev.severity == AlertSeverity::CriticalPhone {
            self.has_critical = true;
        }
        if let Some(sym) = ev
            .symbol
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if self.symbols.len() < 8 && !self.symbols.iter().any(|x| x == sym) {
                self.symbols.push(sym.to_string());
            }
        }
        self.latest_title = Some(ev.title.clone());
        if ev.timestamp_ms > self.latest_ts_ms {
            self.latest_ts_ms = ev.timestamp_ms;
        }
        if self.flush_scheduled {
            false
        } else {
            self.flush_scheduled = true;
            true
        }
    }

    pub(crate) fn take_summary_event(&mut self, fallback_now_ms: i64) -> Option<AlertEvent> {
        self.flush_scheduled = false;
        if self.count == 0 {
            return None;
        }
        let count = self.count;
        self.count = 0;
        let has_critical = self.has_critical;
        self.has_critical = false;
        let syms = std::mem::take(&mut self.symbols);
        let latest = self.latest_title.take();
        let ts = if self.latest_ts_ms > 0 {
            self.latest_ts_ms
        } else {
            fallback_now_ms
        };
        self.latest_ts_ms = 0;
        let sym_part = if syms.is_empty() {
            "多币种".to_string()
        } else {
            syms.join(", ")
        };
        let latest_part = latest
            .map(|t| format!(" · 最新：{t}"))
            .unwrap_or_default();
        if self.is_priority {
            Some(AlertEvent {
                id: format!("agg-priority-overflow-{ts}-{count}"),
                category: AlertCategory::TraderAction,
                severity: if has_critical {
                    AlertSeverity::CriticalPhone
                } else {
                    AlertSeverity::Important
                },
                cooldown_key: format!("agg:priority:{ts}"),
                title: format!("[高优告警队列聚合] 并发高峰已合并 {count} 条跟单/到价提醒"),
                summary: format!("涉及标的：{sym_part}{latest_part}"),
                symbol: syms.into_iter().next(),
                timestamp_ms: ts,
            })
        } else {
            Some(AlertEvent {
                id: format!("agg-overflow-{ts}-{count}"),
                category: AlertCategory::MarketAnomaly,
                severity: AlertSeverity::Important,
                cooldown_key: format!("agg:overflow:{ts}"),
                title: format!("[告警队列拥堵聚合] 极端行情已合并 {count} 条异动通知"),
                summary: format!("涉及标的：{sym_part}{latest_part}"),
                symbol: syms.into_iter().next(),
                timestamp_ms: ts,
            })
        }
    }
}

fn snapshot_meme_positions(
    positions: &[bcm_strategy::PaperMemePosition],
) -> Vec<(String, f64, f64, f64, bool, bool)> {
    positions
        .iter()
        .map(|p| {
            (
                p.id.clone(),
                p.current_price_usd,
                p.peak_price_usd,
                p.stop_loss_price_usd,
                p.doubled_principal_out,
                p.quad_take_profit_done,
            )
        })
        .collect()
}

fn meme_positions_mutated(
    prev: &[(String, f64, f64, f64, bool, bool)],
    next: &[bcm_strategy::PaperMemePosition],
) -> bool {
    if prev.len() != next.len() {
        return true;
    }
    next.iter().any(|p| {
        prev.iter()
            .find(|(id, ..)| id == &p.id)
            .is_none_or(|(_, old_px, old_peak, old_sl, old_dbl, old_quad)| {
                (p.current_price_usd - old_px).abs() > old_px * 1e-4
                    || (p.peak_price_usd - old_peak).abs() > old_peak * 1e-9
                    || (p.stop_loss_price_usd - old_sl).abs() > old_sl * 1e-9
                    || p.doubled_principal_out != *old_dbl
                    || p.quad_take_profit_done != *old_quad
            })
    })
}

fn validate_non_empty_id(raw: &str, label: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        return Err(format!("{label} 不能为空且长度不得超过 128 个字符"));
    }
    Ok(trimmed.to_string())
}

fn validate_settings_bounds(settings: &AppSettings) -> Result<(), String> {
    if let Some(ref mode) = settings.alert_sound_mode {
        if !matches!(
            mode.as_str(),
            "chime_and_voice" | "chime_only" | "urgent_alarm" | "voice_only"
        ) {
            return Err("告警提示音模式无效，仅支持 chime_and_voice / chime_only / urgent_alarm / voice_only".into());
        }
    }
    if !(60..=86_400).contains(&settings.phone_cooldown_secs) {
        return Err("同标的防轰炸冷却秒数须在 60 至 86400 秒之间".into());
    }
    if let Some(secs) = settings.global_phone_cooldown_secs {
        if secs > 3_600 {
            return Err("全市场电话防风暴冷却秒数须在 0 至 3600 秒之间".into());
        }
    }
    if let Some(secs) = settings.text_cooldown_secs {
        if secs > 3_600 {
            return Err("文本通道高频聚合冷却秒数须在 0 至 3600 秒之间".into());
        }
    }
    if let Some(secs) = settings.feishu_alarm_interval_secs {
        if !(5..=300).contains(&secs) {
            return Err("飞书持续闹钟连响间隔须在 5 至 300 秒之间".into());
        }
    }
    if let Some(min) = settings.dnd_start_minute {
        if min >= 1_440 {
            return Err("勿扰开始时间须在 00:00 至 23:59 之间".into());
        }
    }
    if let Some(min) = settings.dnd_end_minute {
        if min >= 1_440 {
            return Err("勿扰结束时间须在 00:00 至 23:59 之间".into());
        }
    }
    Ok(())
}

fn prune_ticks_maps(
    ticks: &mut HashMap<String, TickerTick>,
    recv: &mut HashMap<String, Instant>,
    now_ms: i64,
    max_age: Duration,
    max_entries: usize,
) {
    let max_age_ms = i64::try_from(max_age.as_millis()).unwrap_or(i64::MAX);
    ticks.retain(|sym, tick| {
        if let Some(inst) = recv.get(sym) {
            inst.elapsed() <= max_age
        } else {
            tick.event_time_ms > 0 && now_ms.saturating_sub(tick.event_time_ms) <= max_age_ms
        }
    });
    recv.retain(|sym, _| ticks.contains_key(sym));
    if ticks.len() > max_entries {
        let mut by_age: Vec<(String, i64)> = ticks
            .iter()
            .map(|(sym, tick)| (sym.clone(), tick.event_time_ms))
            .collect();
        by_age.sort_by_key(|(_, ts)| *ts);
        let excess = ticks.len() - max_entries;
        for (sym, _) in by_age.into_iter().take(excess) {
            ticks.remove(&sym);
            recv.remove(&sym);
        }
    }
}

fn prune_mark_prices_maps(
    marks: &mut HashMap<String, (f64, i64)>,
    recv: &mut HashMap<String, Instant>,
    now_ms: i64,
    max_age: Duration,
    max_entries: usize,
) {
    let max_age_ms = i64::try_from(max_age.as_millis()).unwrap_or(i64::MAX);
    marks.retain(|sym, &mut (_, updated_ms)| {
        if let Some(inst) = recv.get(sym) {
            inst.elapsed() <= max_age
        } else {
            updated_ms > 0 && now_ms.saturating_sub(updated_ms) <= max_age_ms
        }
    });
    recv.retain(|sym, _| marks.contains_key(sym));
    if marks.len() > max_entries {
        let mut by_age: Vec<(String, i64)> = marks
            .iter()
            .map(|(sym, &(_, ts))| (sym.clone(), ts))
            .collect();
        by_age.sort_by_key(|(_, ts)| *ts);
        let excess = marks.len() - max_entries;
        for (sym, _) in by_age.into_iter().take(excess) {
            marks.remove(&sym);
            recv.remove(&sym);
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum CachedCoinglassSecret {
    Unset,
    Present(zeroize::Zeroizing<String>),
    DecryptError(String),
}

type WatchedTraderPositionsCache = HashMap<String, (String, PortfolioStatus, Vec<TraderPosition>)>;

#[derive(Debug, Clone, PartialEq)]
pub struct TraderPositionContext {
    pub portfolio_id: String,
    pub nickname: String,
    pub side: PositionSideLabel,
    pub qty: f64,
    pub entry_price: f64,
    pub unrealized_pnl: f64,
    pub roe_pct: f64,
    pub leverage: Option<u32>,
}

pub struct AppCoreState {
    pub(crate) storage_slot: StdRwLock<Arc<Storage>>,
    pub egress_cooldowns: Arc<EgressCooldownRegistry>,
    pub endpoint_pool: Arc<RwLock<Arc<EndpointPool>>>,
    pub bapi_pool: RwLock<Arc<EndpointPool>>,
    pub notify_bus: Arc<NotificationBus>,
    pub latest_ticks: Arc<RwLock<HashMap<String, TickerTick>>>,
    pub latest_tick_received_at: Arc<RwLock<HashMap<String, Instant>>>,
    pub latest_mark_prices: Arc<RwLock<HashMap<String, (f64, i64)>>>,
    pub latest_mark_price_received_at: Arc<RwLock<HashMap<String, Instant>>>,
    pub(crate) last_tick_prune_ms: AtomicI64,
    pub(crate) last_mark_price_prune_ms: Arc<AtomicI64>,
    pub ticker_tx: broadcast::Sender<Vec<TickerTick>>,
    pub anomaly_ws_tx: mpsc::Sender<AnomalyWsEvent>,
    pub anomaly_ws_rx: Mutex<Option<mpsc::Receiver<AnomalyWsEvent>>>,
    pub anomaly_ws_status_tx: watch::Sender<AnomalyWsStatus>,
    pub funding_cache: RwLock<Vec<FundingRateRankItem>>,
    pub funding_cache_updated_at_ms: AtomicI64,
    pub derivatives_cache: RwLock<HashMap<(String, String), DerivativesOverview>>,
    pub derivatives_inflight: tokio::sync::Mutex<InflightLockMap>,
    pub square_feed_cache: RwLock<HashMap<SquareFeedCacheKey, SquareFeedPage>>,
    pub square_feed_inflight: tokio::sync::Mutex<SquareInflightLockMap>,
    pub media_image_cache: tokio::sync::Mutex<TrustedMediaCache>,
    pub media_image_inflight: tokio::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    pub copy_lobby_cache: RwLock<HashMap<CopyLobbyCacheKey, (i64, LobbyPage)>>,
    pub copy_lobby_inflight: tokio::sync::Mutex<CopyLobbyInflightLockMap>,
    pub trader_snapshot_cache: RwLock<HashMap<(String, String), (i64, TraderFullSnapshot)>>,
    pub trader_snapshot_inflight: tokio::sync::Mutex<TraderInflightLockMap>,
    pub recent_liquidations: RwLock<VecDeque<LiquidationOrderTick>>,
    pub futures_specs_cache: Arc<RwLock<HashMap<String, SymbolTradeSpec>>>,
    pub futures_specs_inflight: Arc<tokio::sync::Mutex<()>>,
    pub futures_server_clock: Arc<FuturesServerClock>,
    pub futures_ws_cancel: Mutex<Option<CancellationToken>>,
    pub futures_app_handle: Mutex<Option<AppHandle>>,
    pub active_futures_sub: Mutex<(String, String)>,
    pub futures_sub_seq: AtomicU64,
    pub futures_stream_gen: Arc<AtomicU64>,
    pub futures_ws_status_tx: watch::Sender<FuturesWsStatus>,
    pub futures_status_emit_lock: Arc<Mutex<()>>,
    pub futures_stream_lock: Mutex<()>,
    pub last_ws_mini_ticker_ms: Arc<AtomicI64>,
    pub ws_worker_cancel: Mutex<Option<CancellationToken>>,
    pub anomaly_ws_cancel: Mutex<Option<CancellationToken>>,
    pub anomaly_stream_gen: Arc<AtomicU64>,
    pub anomaly_status_emit_lock: Arc<Mutex<()>>,
    pub ws_stream_lock: Mutex<()>,
    pub network_epoch: AtomicU64,
    pub network_epoch_notify: Arc<Notify>,
    pub proxy_probe_cancel: Mutex<Option<CancellationToken>>,
    pub overlay_gen: Arc<OverlayGeneration>,
    pub overlay_pending_alerts: Arc<Mutex<VecDeque<AlertEvent>>>,
    pub last_popup_at_ms: Mutex<i64>,
    pub(crate) android_notif_dedup: Mutex<AndroidNotificationDedup>,
    pub shutdown: CancellationToken,
    pub exit_checkpoint_completed: AtomicBool,
    pub update_install_in_flight: AtomicBool,
    pub prefer_system_updater: AtomicBool,
    pub sandbox: AtomicBool,
    pub runtime_profile: Mutex<Option<String>>,
    pub strategy_config: RwLock<StrategyConfig>,
    pub paper_portfolio: RwLock<PaperPortfolio>,
    pub strategy_logs: RwLock<VecDeque<StrategyLogEntry>>,
    pub last_ai_fallback_warn: Mutex<Option<(u64, String, Instant)>>,
    pub testnet_failed_bar_guard: RwLock<HashMap<String, i64>>,
    pub strategy_testnet_rate_limited: AtomicBool,
    pub strategy_epoch: AtomicU64,
    pub strategy_epoch_notify: Arc<Notify>,
    pub strategy_cycle_lock: tokio::sync::Mutex<()>,
    pub strategy_op_lock: tokio::sync::Mutex<()>,
    pub meme_sniper_config: RwLock<MemeSniperConfig>,
    pub meme_sniper_portfolio: RwLock<MemeSniperPortfolio>,
    pub meme_candidates: RwLock<Vec<GoldenDogCandidate>>,
    pub meme_last_scan_ms: RwLock<i64>,
    pub meme_last_error: RwLock<Option<String>>,
    pub meme_epoch: AtomicU64,
    pub meme_scan_seq: AtomicU64,
    pub meme_cycle_lock: tokio::sync::Mutex<()>,
    pub meme_op_lock: tokio::sync::Mutex<()>,
    pub save_settings_lock: tokio::sync::Mutex<()>,
    pub db_reconnect_lock: tokio::sync::Mutex<()>,
    pub square_bookmark_lock: Mutex<()>,
    pub settings_cache: StdRwLock<AppSettings>,
    pub settings_op_lock: Arc<Mutex<()>>,
    pub anomaly_config_cache: StdRwLock<AnomalyRuleConfig>,
    pub anomaly_config_op_lock: Arc<Mutex<()>>,
    pub price_alert_rules_cache: StdRwLock<Arc<Vec<PriceAlertRule>>>,
    pub price_alert_rules_op_lock: Mutex<()>,
    pub pending_price_rule_updates: Mutex<HashMap<String, (bool, i64)>>,
    pub alert_dispatch_queue_sem: Arc<tokio::sync::Semaphore>,
    pub alert_dispatch_sem: Arc<tokio::sync::Semaphore>,
    pub alert_dispatch_priority_queue_sem: Arc<tokio::sync::Semaphore>,
    pub alert_dispatch_priority_sem: Arc<tokio::sync::Semaphore>,
    pub(crate) alert_overflow_state: Arc<Mutex<AlertOverflowState>>,
    pub(crate) alert_priority_overflow_state: Arc<Mutex<AlertOverflowState>>,
    pub(crate) text_burst_flush_scheduled: Arc<AtomicBool>,
    pub(crate) alert_persist_tx: tokio::sync::mpsc::Sender<AlertEvent>,
    pub(crate) alert_persist_rx: Mutex<Option<tokio::sync::mpsc::Receiver<AlertEvent>>>,
    pub(crate) anomaly_persist_spill_sem: Arc<tokio::sync::Semaphore>,
    pub alert_dispatch_dropped_count: AtomicU64,
    pub alert_persist_dropped_count: AtomicU64,
    pub anomaly_persist_dropped_count: AtomicU64,
    pub(crate) alert_drop_warned_at_ms: AtomicI64,
    pub watched_traders_cache: StdRwLock<Vec<WatchedTraderRecord>>,
    pub watched_traders_op_lock: Mutex<()>,
    pub watched_traders_notify: Arc<Notify>,
    pub watched_traders_epoch: AtomicU64,
    pub watched_trader_positions_cache: StdRwLock<WatchedTraderPositionsCache>,
    pub watched_trader_symbol_contexts: StdRwLock<Arc<HashMap<String, Vec<TraderPositionContext>>>>,
    pub watched_square_creators_lock: Mutex<()>,
    pub latest_trader_snapshots: RwLock<HashMap<String, Option<TraderFullSnapshot>>>,
    pub latest_trader_snapshot_epochs: RwLock<HashMap<String, u64>>,
    pub derivatives_http_pool: RwLock<DerivativesHttpPool>,
    pub last_system_proxy_sig: StdRwLock<Option<String>>,
    pub startup_warnings: StdRwLock<Vec<String>>,
    pub(crate) coinglass_api_key_cache: StdRwLock<Option<CachedCoinglassSecret>>,
    pub(crate) coinglass_api_key_cache_gen: AtomicU64,
    pub secret_storage_backend: StdRwLock<String>,
    pub settings_persistence_locked: AtomicBool,
    pub custom_proxy_secret_locked: AtomicBool,
    pub anomaly_cfg_persistence_locked: AtomicBool,
    pub strategy_persistence_locked: AtomicBool,
    pub meme_persistence_locked: AtomicBool,
    pub newer_schema_locked: AtomicBool,
    pub tray_available: AtomicBool,
    pub db_degraded: AtomicBool,
    pub db_error_summary: StdRwLock<Option<String>>,
    pub(crate) db_path: StdRwLock<Option<PathBuf>>,
    pub(crate) profile_lock_file: Mutex<Option<std::fs::File>>,
    pub(crate) instance_lock_path: StdRwLock<Option<PathBuf>>,
    pub(crate) relaunch_dispatched: AtomicBool,
    pub(crate) last_ws_restart_ms: AtomicI64,
    pub worker_panic_count: AtomicU64,
    pub sandbox_bridge: Arc<crate::sandbox_bridge::SandboxBridgeState>,
    pub feishu_alarm: Arc<crate::feishu_alarm::FeishuAlarmController>,
    pub feishu_webhook_configured_cache: AtomicBool,
    pub main_app_handle: Mutex<Option<AppHandle>>,
}

pub(crate) fn sanitize_db_error_summary(raw_err: &str) -> String {
    let lower = raw_err.to_ascii_lowercase();
    if lower.contains("locked")
        || lower.contains("busy")
        || lower.contains("another process")
        || lower.contains("access is denied")
    {
        "数据库文件被其他进程占用或锁定（可能尚有后台实例未退出）".to_string()
    } else if lower.contains("quarantine") {
        "损坏数据库备份隔离失败，文件可能正被占用".to_string()
    } else if lower.contains("permission denied") || lower.contains("create db parent dir") {
        "无法创建或写入本地数据目录，请检查目录权限".to_string()
    } else {
        "本地 SQLite 数据库初始化失败，已进入只读保护模式".to_string()
    }
}

fn read_secret_checked_from_storage(
    storage: &Storage,
    key: &str,
    decrypt_errors: &mut Vec<(String, String)>,
) -> Option<zeroize::Zeroizing<String>> {
    match storage.get_secret(key) {
        Ok(val) => val,
        Err(err) => {
            eprintln!("[bcm-app] failed to decrypt secret '{key}': {err}");
            log_event(
                LogLevel::Error,
                "secrets",
                &format!("failed to decrypt secret '{key}': {err}"),
            );
            decrypt_errors.push((key.to_string(), err.to_string()));
            None
        }
    }
}

pub(crate) fn load_channel_secrets_with_errors_from_storage(
    storage: &Storage,
) -> Result<(ChannelSecrets, Vec<(String, String)>), String> {
    let mut errors = Vec::new();
    let secrets = ChannelSecrets {
        feishu_webhook_url: read_secret_checked_from_storage(
            storage,
            "feishu_webhook",
            &mut errors,
        ),
        pushplus_token: read_secret_checked_from_storage(storage, "pushplus_token", &mut errors),
        wxpusher_app_token: read_secret_checked_from_storage(
            storage,
            "wxpusher_app_token",
            &mut errors,
        ),
        wxpusher_uid: read_secret_checked_from_storage(storage, "wxpusher_uid", &mut errors),
        miaotixing_id: read_secret_checked_from_storage(storage, "miaotixing_id", &mut errors),
        ntfy_topic_url: read_secret_checked_from_storage(storage, "ntfy_topic_url", &mut errors),
    };
    Ok((secrets, errors))
}

fn should_trigger_futures_backfill(
    connected: bool,
    reconnect_count: u64,
    last_reconnect_count: u64,
    pending_initial_backfill: bool,
) -> bool {
    connected && (pending_initial_backfill || reconnect_count > last_reconnect_count)
}

async fn fetch_futures_backfill_with_retry<T, E, F, Fut>(
    cancel: &CancellationToken,
    mut fetch_fn: F,
) -> Option<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, E>>,
{
    const RETRY_DELAYS_MS: &[u64] = &[1_000, 2_500];
    let mut attempt = 0usize;
    loop {
        if cancel.is_cancelled() {
            return None;
        }
        let res = tokio::select! {
            biased;
            _ = cancel.cancelled() => return None,
            r = fetch_fn() => r,
        };
        if let Ok(val) = res {
            return Some(val);
        }
        if attempt >= RETRY_DELAYS_MS.len() {
            return None;
        }
        let delay = Duration::from_millis(RETRY_DELAYS_MS[attempt]);
        attempt += 1;
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return None,
            _ = tokio::time::sleep(delay) => {}
        }
    }
}

#[cfg(test)]
fn spawn_anomaly_status_forwarder(
    local_status_rx: watch::Receiver<AnomalyWsStatus>,
    global_status_tx: watch::Sender<AnomalyWsStatus>,
    gen_arc: Arc<AtomicU64>,
    stream_gen: u64,
    cancel: CancellationToken,
) {
    let emit_lock = Arc::new(Mutex::new(()));
    spawn_anomaly_status_forwarder_with_lock(
        local_status_rx,
        global_status_tx,
        gen_arc,
        stream_gen,
        emit_lock,
        cancel,
    );
}

fn try_publish_futures_ws_status_with_lock<F: FnOnce(&FuturesWsStatus)>(
    emit_lock: &Mutex<()>,
    gen_arc: &AtomicU64,
    stream_gen: u64,
    global_status_tx: &watch::Sender<FuturesWsStatus>,
    status: FuturesWsStatus,
    on_publish: F,
) -> bool {
    let _emit_guard = emit_lock.lock().unwrap_or_else(|p| p.into_inner());
    if gen_arc.load(Ordering::SeqCst) != stream_gen {
        return false;
    }
    global_status_tx.send_replace(status.clone());
    on_publish(&status);
    true
}

fn spawn_anomaly_status_forwarder_with_lock(
    mut local_status_rx: watch::Receiver<AnomalyWsStatus>,
    global_status_tx: watch::Sender<AnomalyWsStatus>,
    gen_arc: Arc<AtomicU64>,
    stream_gen: u64,
    emit_lock: Arc<Mutex<()>>,
    cancel: CancellationToken,
) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                res = local_status_rx.changed() => {
                    if res.is_err() {
                        break;
                    }
                    let st = local_status_rx.borrow_and_update().clone();
                    let _emit_guard = emit_lock.lock().unwrap_or_else(|p| p.into_inner());
                    if gen_arc.load(Ordering::SeqCst) != stream_gen {
                        break;
                    }
                    global_status_tx.send_replace(st);
                }
            }
        }
    });
}

struct HydratedCoreTables {
    settings: AppSettings,
    settings_persistence_locked: bool,
    custom_proxy_secret_locked: bool,
    anomaly_cfg: AnomalyRuleConfig,
    anomaly_cfg_persistence_locked: bool,
    price_rules: Vec<PriceAlertRule>,
    watched_traders: Vec<WatchedTraderRecord>,
    warnings: Vec<String>,
}

impl AppCoreState {
    pub fn active_storage(&self) -> Arc<Storage> {
        self.storage_slot
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn set_tray_available(&self, available: bool) {
        self.tray_available.store(available, Ordering::SeqCst);
    }

    pub fn is_tray_available(&self) -> bool {
        self.tray_available.load(Ordering::SeqCst)
    }

    pub fn set_profile_lock_file(&self, file: std::fs::File) {
        if let Ok(mut guard) = self.profile_lock_file.lock() {
            *guard = Some(file);
        }
    }

    pub fn set_instance_lock_path(&self, path: PathBuf) {
        if let Ok(mut guard) = self.instance_lock_path.write() {
            *guard = Some(path);
        }
    }

    pub fn instance_lock_path(&self) -> Option<PathBuf> {
        self.instance_lock_path
            .read()
            .ok()
            .and_then(|guard| guard.clone())
    }

    pub fn try_claim_relaunch_on_shutdown(&self) -> bool {
        if !self.shutdown.is_cancelled() {
            return false;
        }
        self.relaunch_dispatched
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    pub fn is_ws_heartbeat_stale(&self, now_ms: i64, max_age_ms: i64) -> bool {
        let last_ws = self.last_ws_mini_ticker_ms.load(Ordering::Relaxed);
        last_ws == 0 || now_ms.saturating_sub(last_ws) >= max_age_ms
    }

    pub fn should_reconnect_ws_on_resume(&self, now_ms: i64) -> bool {
        let last_restart = self.last_ws_restart_ms.load(Ordering::Relaxed);
        now_ms.saturating_sub(last_restart) >= 5_000 && self.is_ws_heartbeat_stale(now_ms, 15_000)
    }

    pub fn record_startup_warning(&self, warning: impl Into<String>) {
        if let Ok(mut guard) = self.startup_warnings.write() {
            push_bounded_startup_warning(&mut guard, warning);
        }
    }

    pub fn worker_panic_count(&self) -> u64 {
        self.worker_panic_count.load(Ordering::Relaxed)
    }

    pub fn record_worker_panic(
        &self,
        worker_name: &str,
        attempt: u32,
        reason: &str,
        app: Option<&AppHandle>,
    ) {
        let total = self.worker_panic_count.fetch_add(1, Ordering::Relaxed) + 1;
        let safe_reason = bcm_core::sanitize_error_for_ui(reason);
        let prefix = format!("后台监控模块「{worker_name}」");
        let warning = format!(
            "{prefix}发生异常并已自动重启（本模块第 {attempt} 次 / 累计 {total} 次：{safe_reason}）；若持续出现请重启客户端"
        );
        log_event(LogLevel::Error, worker_name, &warning);
        if let Ok(mut guard) = self.startup_warnings.write() {
            guard.retain(|existing| !existing.starts_with(&prefix));
            push_bounded_startup_warning(&mut guard, warning.clone());
        }
        if let Some(handle) = app {
            let _ = handle.emit("worker-panic-recovered", warning);
        }
    }

    pub fn mark_ephemeral_memory_only(&self, warning: impl Into<String>) {
        self.db_degraded.store(true, Ordering::SeqCst);
        self.settings_persistence_locked.store(true, Ordering::SeqCst);
        self.anomaly_cfg_persistence_locked.store(true, Ordering::SeqCst);
        self.strategy_persistence_locked.store(true, Ordering::SeqCst);
        self.meme_persistence_locked.store(true, Ordering::SeqCst);
        if let Ok(mut p) = self.db_path.write() {
            *p = None;
        }
        if let Ok(mut s) = self.db_error_summary.write() {
            *s = Some(
                "应用数据目录及备用持久化目录均不可用（已禁止落盘临时目录），当前处于仅内存保护模式"
                    .to_string(),
            );
        }
        self.record_startup_warning(warning);
    }

    pub fn mark_db_degraded(&self, db_path: &Path, raw_err: &str) {
        let summary = sanitize_db_error_summary(raw_err);
        self.db_degraded.store(true, Ordering::SeqCst);
        self.settings_persistence_locked.store(true, Ordering::SeqCst);
        self.anomaly_cfg_persistence_locked.store(true, Ordering::SeqCst);
        self.strategy_persistence_locked.store(true, Ordering::SeqCst);
        self.meme_persistence_locked.store(true, Ordering::SeqCst);
        if let Ok(mut p) = self.db_path.write() {
            *p = Some(db_path.to_path_buf());
        }
        if let Ok(mut s) = self.db_error_summary.write() {
            *s = Some(summary.clone());
        }
        if let Ok(mut w) = self.startup_warnings.write() {
            let warn_msg = format!(
                "本地数据库启动失败（{summary}），已切换至只读保护态；为防配置与密钥退出后丢失，当前写入操作已被拦截"
            );
            log_event(LogLevel::Error, "storage", &warn_msg);
            push_bounded_startup_warning(&mut w, warn_msg);
        }
    }

    pub fn ensure_db_writable(&self) -> Result<(), String> {
        if self.db_degraded.load(Ordering::SeqCst) {
            let has_disk_path = self
                .db_path
                .read()
                .map(|g| g.is_some())
                .unwrap_or(false);
            if has_disk_path {
                return Err(
                    "本地数据库处于降级只读保护模式（启动打开磁盘库失败），为防配置或密钥退出后丢失，已拦截本次写入；请关闭占用进程后点击「重试打开磁盘库」"
                        .into(),
                );
            }
            return Err(
                "当前处于仅内存保护模式（应用数据目录不可用，已禁止落盘临时目录），为防配置或密钥退出后丢失，已拦截本次写入；请修复目录权限后重启"
                    .into(),
            );
        }
        if self.newer_schema_locked.load(Ordering::SeqCst) {
            return Err(
                "检测到本地数据库架构版本高于当前客户端版本，已进入安全只读保护态以防降级覆写新版数据结构；请升级客户端至最新版本"
                    .into(),
            );
        }
        Ok(())
    }

    pub fn open_at(db_path: &Path) -> Result<Self, String> {
        let (cipher, key_status) =
            platform_cipher_for_db_with_status(db_path).map_err(|e| e.to_string())?;
        let storage = Arc::new(Storage::open(db_path, cipher).map_err(|e| e.to_string())?);
        let state = Self::from_storage_with_recovery(storage, key_status)?;
        if let Ok(mut p) = state.db_path.write() {
            *p = Some(db_path.to_path_buf());
        }
        Ok(state)
    }

    pub fn new_in_memory() -> Result<Self, String> {
        let cipher = platform_cipher_in_memory().map_err(|e| e.to_string())?;
        let storage = Arc::new(Storage::open_in_memory(cipher).map_err(|e| e.to_string())?);
        Self::from_storage_with_recovery(storage, MasterKeyStatus::default())
    }

    fn build_fapi_pool(
        proxy_mode: ProxyMode,
        cooldowns: Arc<EgressCooldownRegistry>,
    ) -> Result<EndpointPool, String> {
        let endpoints: Vec<String> = DEFAULT_FAPI_ENDPOINTS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        EndpointPool::new_with_cooldowns(endpoints, proxy_mode, Duration::from_secs(4), cooldowns)
            .map_err(|e| e.to_string())
    }

    fn build_bapi_pool(
        proxy_mode: ProxyMode,
        cooldowns: Arc<EgressCooldownRegistry>,
    ) -> Result<EndpointPool, String> {
        let endpoints: Vec<String> = DEFAULT_BAPI_ENDPOINTS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        EndpointPool::new_with_cooldowns(
            endpoints,
            proxy_mode,
            Duration::from_secs(BAPI_POOL_TIMEOUT_SECS),
            cooldowns,
        )
        .map_err(|e| e.to_string())
    }

    fn build_fail_closed_pool(
        default_endpoints: &[&str],
        proxy_mode: ProxyMode,
        system_proxy_sig: Option<String>,
        timeout: Duration,
        cooldowns: Arc<EgressCooldownRegistry>,
    ) -> Result<EndpointPool, String> {
        let endpoints: Vec<String> = default_endpoints.iter().map(|s| (*s).to_string()).collect();
        EndpointPool::new_fail_closed_with_mode_and_cooldowns(
            endpoints,
            proxy_mode,
            system_proxy_sig,
            timeout,
            cooldowns,
        )
        .map_err(|e| e.to_string())
    }

    fn format_custom_proxy_secret_warning(issue: &bcm_storage::CustomProxySecretIssue) -> String {
        match issue {
            bcm_storage::CustomProxySecretIssue::DecryptFailed(detail) => format!(
                "自定义代理凭据密钥解密失败（{}），已锁定保护原加密配置并阻断直连出网；请在「设置 → 免梯网络」重新填写完整代理地址或切换网络模式",
                bcm_core::sanitize_error_for_ui(detail)
            ),
            bcm_storage::CustomProxySecretIssue::MissingSecret => {
                "自定义代理凭据记录缺失，已锁定保护占位状态并阻断直连出网；请在「设置 → 免梯网络」重新填写完整代理地址或切换网络模式"
                    .to_string()
            }
        }
    }

    fn is_custom_proxy_startup_warning(msg: &str) -> bool {
        msg.starts_with("自定义代理凭据")
            || msg.starts_with("自定义代理配置加载失败")
            || msg.starts_with("系统代理配置加载失败")
    }

    fn build_startup_pools_with_builders<FFapi, FBapi>(
        proxy_mode: &ProxyMode,
        cooldowns: Arc<EgressCooldownRegistry>,
        fapi_builder: FFapi,
        bapi_builder: FBapi,
    ) -> Result<(EndpointPool, EndpointPool, Option<String>), String>
    where
        FFapi: FnOnce(ProxyMode, Arc<EgressCooldownRegistry>) -> Result<EndpointPool, String>,
        FBapi: FnOnce(ProxyMode, Arc<EgressCooldownRegistry>) -> Result<EndpointPool, String>,
    {
        let is_custom = matches!(proxy_mode, ProxyMode::CustomProxy { .. });
        let is_system = matches!(proxy_mode, ProxyMode::SystemProxy);
        let sys_sig = is_system.then(bcm_binance::current_system_proxy_signature).flatten();
        let fail_closed_mode = if is_custom {
            ProxyMode::CustomProxy { url: String::new() }
        } else {
            proxy_mode.clone()
        };

        let (fapi, fapi_err) = match fapi_builder(proxy_mode.clone(), cooldowns.clone()) {
            Ok(p) => (p, None),
            Err(err) => {
                let pool = if is_custom || is_system {
                    Self::build_fail_closed_pool(
                        DEFAULT_FAPI_ENDPOINTS,
                        fail_closed_mode.clone(),
                        sys_sig.clone(),
                        Duration::from_secs(4),
                        cooldowns.clone(),
                    )?
                } else {
                    Self::build_fapi_pool(ProxyMode::DirectFirstAuto, cooldowns.clone())?
                };
                (pool, Some(err))
            }
        };
        let (bapi, bapi_err) = match bapi_builder(proxy_mode.clone(), cooldowns.clone()) {
            Ok(p) => (p, None),
            Err(err) => {
                let pool = if is_custom || is_system {
                    Self::build_fail_closed_pool(
                        DEFAULT_BAPI_ENDPOINTS,
                        fail_closed_mode,
                        sys_sig,
                        Duration::from_secs(BAPI_POOL_TIMEOUT_SECS),
                        cooldowns,
                    )?
                } else {
                    Self::build_bapi_pool(ProxyMode::DirectFirstAuto, cooldowns)?
                };
                (pool, Some(err))
            }
        };
        let pool_warn = if is_custom {
            fapi_err.or(bapi_err).map(|err| {
                format!(
                    "自定义代理配置加载失败（{}），已阻断直连出网以防止真实网络暴露；请在「设置 → 免梯网络」重新配置",
                    bcm_core::sanitize_error_for_ui(&err)
                )
            })
        } else if is_system {
            fapi_err.or(bapi_err).map(|err| {
                format!(
                    "系统代理配置加载失败（{}），已阻断直连出网以防止真实网络暴露；请在「设置 → 免梯网络」检查系统代理或切换网络模式",
                    bcm_core::sanitize_error_for_ui(&err)
                )
            })
        } else {
            None
        };
        Ok((fapi, bapi, pool_warn))
    }

    fn build_startup_pools_with_fail_closed(
        proxy_mode: &ProxyMode,
        cooldowns: Arc<EgressCooldownRegistry>,
    ) -> Result<(EndpointPool, EndpointPool, Option<String>), String> {
        Self::build_startup_pools_with_builders(
            proxy_mode,
            cooldowns,
            Self::build_fapi_pool,
            Self::build_bapi_pool,
        )
    }

    fn hydrate_strategy_state(
        storage: &Storage,
        now_ms: i64,
    ) -> (StrategyConfig, PaperPortfolio, bool, Option<String>) {
        match storage.load_strategy_state() {
            Ok(Some((cfg_raw, port_raw))) => {
                let cfg_res = serde_json::from_str::<StrategyConfig>(&cfg_raw)
                    .map(RiskGuard::sanitize_config);
                let port_res = serde_json::from_str::<PaperPortfolio>(&port_raw);
                match (cfg_res, port_res) {
                    (Ok(c), Ok(mut p)) if PaperPortfolio::is_sane(&p) => {
                        p.refresh_all_cross_liq_prices();
                        (c, p, false, None)
                    }
                    (cfg_r, port_r) => {
                        let reason = match (&cfg_r, &port_r) {
                            (Err(e), _) => format!("策略配置 JSON 损坏: {e}"),
                            (_, Err(e)) => format!("模拟盘持仓 JSON 损坏: {e}"),
                            (_, Ok(_)) => "模拟盘资金/持仓数据存在非有限数值".to_string(),
                        };
                        let msg = format!(
                            "启动读取策略持久化状态异常（{reason}）；已暂停自动托管并锁定磁盘写回以保护原存档，请先重置模拟盘再启用"
                        );
                        eprintln!("[bcm-app] {msg}");
                        if let Ok(backup_json) = serde_json::to_string(&serde_json::json!({
                            "config_raw": cfg_raw,
                            "portfolio_raw": port_raw,
                        })) {
                            let _ = storage.save_corrupt_backup("strategy_state", &backup_json);
                        }
                        let mut c = cfg_r.unwrap_or_default();
                        c.auto_enabled = false;
                        let p = PaperPortfolio::new(c.risk.initial_capital_usdt, now_ms);
                        (c, p, true, Some(msg))
                    }
                }
            }
            Ok(None) => {
                let c = StrategyConfig::default();
                let p = PaperPortfolio::new(c.risk.initial_capital_usdt, now_ms);
                (c, p, false, None)
            }
            Err(err) => {
                let msg = format!(
                    "启动读取策略数据库失败（{err}）；已暂停自动托管并锁定磁盘写回以保护原存档"
                );
                eprintln!("[bcm-app] {msg}");
                let c = StrategyConfig::default();
                let p = PaperPortfolio::new(c.risk.initial_capital_usdt, now_ms);
                (c, p, true, Some(msg))
            }
        }
    }

    fn hydrate_meme_state(
        storage: &Storage,
    ) -> (MemeSniperConfig, MemeSniperPortfolio, bool, Option<String>) {
        let (cfg, mut port, locked, warn) = match storage.load_meme_sniper_state() {
            Ok(Some((cfg_json, port_json))) => {
                let cfg_res =
                    serde_json::from_str::<MemeSniperConfig>(&cfg_json).map(MemeSniperConfig::sanitize);
                let port_res = serde_json::from_str::<MemeSniperPortfolio>(&port_json);
                match (cfg_res, port_res) {
                    (Ok(c), Ok(mut p)) if MemeSniperPortfolio::is_sane(&p) => {
                        p.sanitize_persisted_urls();
                        (c, p, false, None)
                    }
                    (cfg_r, port_r) => {
                        let reason = match (&cfg_r, &port_r) {
                            (Err(e), _) => format!("金狗配置 JSON 损坏: {e}"),
                            (_, Err(e)) => format!("金狗持仓 JSON 损坏: {e}"),
                            (_, Ok(_)) => "金狗持仓/资金数据存在非有限或越界数值".to_string(),
                        };
                        let msg = format!(
                            "启动读取金狗狙击状态异常（{reason}）；已暂停自动扫链并锁定磁盘写回以保护原存档"
                        );
                        eprintln!("[bcm-app] {msg}");
                        if let Ok(backup_json) = serde_json::to_string(&serde_json::json!({
                            "config_raw": cfg_json,
                            "portfolio_raw": port_json,
                        })) {
                            let _ = storage.save_corrupt_backup("meme_sniper_state", &backup_json);
                        }
                        let mut c = cfg_r.unwrap_or_default();
                        c.auto_scan_enabled = false;
                        c.auto_paper_snipe = false;
                        let p = MemeSniperPortfolio::new(c.initial_capital_usdt);
                        (c, p, true, Some(msg))
                    }
                }
            }
            Ok(None) => {
                let c = MemeSniperConfig::default();
                let p = MemeSniperPortfolio::new(c.initial_capital_usdt);
                (c, p, false, None)
            }
            Err(err) => {
                let msg = format!(
                    "启动读取金狗狙击数据库失败（{err}）；已暂停自动扫链并锁定磁盘写回以保护原存档"
                );
                eprintln!("[bcm-app] {msg}");
                let c = MemeSniperConfig::default();
                let p = MemeSniperPortfolio::new(c.initial_capital_usdt);
                (c, p, true, Some(msg))
            }
        };
        port.recompute_equity();
        (cfg, port, locked, warn)
    }

    async fn apply_proxy_pools<F>(
        &self,
        next_proxy: ProxyMode,
        new_pool: Arc<EndpointPool>,
        new_bapi: Arc<EndpointPool>,
        apply_cg: F,
    ) where
        F: FnOnce(&mut DerivativesHttpPool, &ProxyMode),
    {
        {
            let mut guard = self.endpoint_pool.write().await;
            *guard = new_pool;
        }
        {
            let mut bguard = self.bapi_pool.write().await;
            *bguard = new_bapi;
        }
        {
            let mut cg_guard = self.derivatives_http_pool.write().await;
            apply_cg(&mut cg_guard, &next_proxy);
        }
        let notify_bus = self.notify_bus.clone();
        let proxy_for_sync = next_proxy.clone();
        let latest_sig = tokio::task::spawn_blocking(move || {
            let sig = if matches!(proxy_for_sync, ProxyMode::CustomProxy { .. }) {
                None
            } else {
                bcm_binance::current_system_proxy_signature()
            };
            notify_bus.sync_proxy(&proxy_for_sync, sig.clone());
            sig
        })
        .await
        .ok()
        .flatten();
        {
            let mut sig_guard = self
                .last_system_proxy_sig
                .write()
                .unwrap_or_else(|p| p.into_inner());
            *sig_guard = latest_sig;
        }
        self.prefer_system_updater.store(false, Ordering::SeqCst);
        bcm_binance::reset_ws_prefer_fallback_proxy();
        self.bump_network_epoch_and_clear_caches().await;
        self.restart_ws_stream_async(next_proxy).await;
    }

    fn hydrate_core_tables(storage: &Storage) -> HydratedCoreTables {
        let mut warnings: Vec<String> = Vec::new();
        let mut settings_persistence_locked = false;
        let mut custom_proxy_secret_locked = false;
        let mut anomaly_cfg_persistence_locked = false;

        let settings = match storage.load_settings_with_status() {
            Ok(loaded) => {
                if let Some(issue) = loaded.custom_proxy_secret_issue {
                    custom_proxy_secret_locked = true;
                    let msg = Self::format_custom_proxy_secret_warning(&issue);
                    eprintln!("[bcm-app] {msg}");
                    warnings.push(msg);
                }
                loaded.settings
            }
            Err(err) => {
                settings_persistence_locked = true;
                let mut backed_up_note = false;
                let mut raw_opt: Option<String> = None;
                if matches!(err, bcm_storage::StorageError::Json(_)) {
                    match storage.load_raw_settings_json() {
                        Ok(Some(raw)) => {
                            if storage.save_corrupt_backup("kv_settings", &raw).is_ok() {
                                backed_up_note = true;
                            } else {
                                eprintln!("[bcm-app] failed to backup corrupt kv_settings");
                            }
                            raw_opt = Some(raw);
                        }
                        Ok(None) => {}
                        Err(re) => {
                            eprintln!("[bcm-app] failed to read raw kv_settings for backup: {re}");
                        }
                    }
                }
                let has_custom_proxy_secret =
                    storage.has_secret("custom_proxy_url").unwrap_or(false);
                let inferred_proxy_mode = if has_custom_proxy_secret
                    || raw_opt.as_deref().is_some_and(|r| {
                        r.contains("\"custom_proxy\"") || r.contains("CustomProxy")
                    }) {
                    custom_proxy_secret_locked = true;
                    ProxyMode::CustomProxy {
                        url: String::new(),
                    }
                } else if raw_opt.as_deref().is_some_and(|r| {
                    r.contains("\"system_proxy\"") || r.contains("SystemProxy")
                }) {
                    ProxyMode::SystemProxy
                } else {
                    ProxyMode::DirectFirstAuto
                };
                let proxy_note = match &inferred_proxy_mode {
                    ProxyMode::CustomProxy { .. } => "；已保留强制自定义代理 Fail-Closed 隔离保护，请确认重置基础配置后恢复",
                    ProxyMode::SystemProxy => "；已保留跟随系统代理隔离保护，请核对后确认重置解锁",
                    ProxyMode::DirectFirstAuto => "；若您此前启用过强制代理隔离，当前已暂退回默认模式，请核对「免梯网络」后确认重置解锁",
                };
                let msg = if backed_up_note {
                    format!(
                        "启动读取基础配置失败（已备份原配置并锁定磁盘写回，回退内存默认值{proxy_note}）: {err}"
                    )
                } else {
                    format!(
                        "启动读取基础配置失败（已回退内存默认值并锁定磁盘写回以保护原数据{proxy_note}）: {err}"
                    )
                };
                eprintln!("[bcm-app] {msg}");
                warnings.push(msg);
                AppSettings {
                    proxy_mode: inferred_proxy_mode,
                    ..AppSettings::default()
                }
            }
        };

        let anomaly_cfg = match storage.get_anomaly_config() {
            Ok(cfg) => cfg,
            Err(err) => {
                anomaly_cfg_persistence_locked = true;
                let mut backed_up_note = false;
                if matches!(err, bcm_storage::StorageError::Json(_)) {
                    match storage.load_raw_anomaly_config_json() {
                        Ok(Some(raw)) => {
                            match storage.save_corrupt_backup("kv_anomaly_config", &raw) {
                                Ok(()) => backed_up_note = true,
                                Err(be) => {
                                    eprintln!(
                                        "[bcm-app] failed to backup corrupt kv_anomaly_config: {be}"
                                    );
                                }
                            }
                        }
                        Ok(None) => {}
                        Err(re) => {
                            eprintln!(
                                "[bcm-app] failed to read raw kv_anomaly_config for backup: {re}"
                            );
                        }
                    }
                }
                let msg = if backed_up_note {
                    format!("启动读取异动规则配置失败（已备份原配置并锁定磁盘写回，回退内存默认值）: {err}")
                } else {
                    format!("启动读取异动规则配置失败（已回退内存默认值并锁定磁盘写回以保护原数据）: {err}")
                };
                eprintln!("[bcm-app] {msg}");
                warnings.push(msg);
                AnomalyRuleConfig::default()
            }
        };

        let price_rules = match storage.list_price_alert_rules() {
            Ok(rules) => rules,
            Err(err) => {
                let msg = format!("启动读取价格预警规则失败: {err}");
                eprintln!("[bcm-app] {msg}");
                warnings.push(msg);
                Vec::new()
            }
        };
        let watched_traders = match storage.list_watched_traders() {
            Ok(traders) => sanitize_watched_traders(traders),
            Err(err) => {
                let msg = format!("启动读取监控带单员列表失败: {err}");
                eprintln!("[bcm-app] {msg}");
                warnings.push(msg);
                Vec::new()
            }
        };

        HydratedCoreTables {
            settings,
            settings_persistence_locked,
            custom_proxy_secret_locked,
            anomaly_cfg,
            anomaly_cfg_persistence_locked,
            price_rules,
            watched_traders,
            warnings,
        }
    }

    fn collect_storage_recovery_warnings(
        storage: &Storage,
        key_status: &MasterKeyStatus,
    ) -> (bool, Vec<String>) {
        let mut warnings = Vec::new();
        let newer_ver = storage.newer_schema_version();
        if let Some(v) = newer_ver {
            push_bounded_startup_warning(
                &mut warnings,
                format!(
                    "检测到本地数据库架构版本 (v{v}) 高于当前客户端版本，已进入安全只读保护态以防降级覆写新版数据结构；请升级客户端至最新版本"
                ),
            );
        }
        if storage.recovered_from_corrupt_db() {
            push_bounded_startup_warning(
                &mut warnings,
                "检测到原本地数据库文件损坏，系统已自动将原库隔离备份为 bcm_v2.sqlite3.corrupt.* 并重建空白数据库；如需恢复原监控列表、策略或密钥记录，可前往应用数据目录查看 .corrupt.* 备份文件",
            );
        }
        let has_secrets = storage.has_any_secrets().unwrap_or(false);
        if key_status.degraded_to_keyfile {
            push_bounded_startup_warning(
                &mut warnings,
                "当前系统凭据库（Keychain / Secret Service / Keystore）不可用或已锁定，主密钥已降级为同目录 0600 密钥文件 (bcm_v2.master.key) 保管；建议启用系统凭据库以获得更高安全保护"
                    .to_string(),
            );
        }
        if has_secrets && key_status.quarantined_corrupt_key {
            push_bounded_startup_warning(
                &mut warnings,
                "检测到主密钥文件 (bcm_v2.master.key) 已损坏并被隔离重建，导致旧加密凭据无法解密；原密文已保留，请在设置中重新保存或从备份恢复 bcm_v2.master.key 后重启",
            );
        } else if has_secrets && key_status.created_new_key {
            push_bounded_startup_warning(
                &mut warnings,
                "检测到本地数据库已有加密密钥记录，但缺少对应的主密钥文件（已新建主密钥 / bcm_v2.master.key），常见于跨设备仅迁移数据库文件；原密文已保留，请从旧设备迁移主密钥后重启，或在设置中重新保存密钥",
            );
        }
        (newer_ver.is_some(), warnings)
    }

    #[cfg(test)]
    pub(crate) fn from_storage(storage: Arc<Storage>) -> Result<Self, String> {
        Self::from_storage_with_recovery(storage, MasterKeyStatus::default())
    }

    pub(crate) fn from_storage_with_recovery(
        storage: Arc<Storage>,
        key_status: MasterKeyStatus,
    ) -> Result<Self, String> {
        let (newer_schema_locked, mut startup_warnings) =
            Self::collect_storage_recovery_warnings(&storage, &key_status);
        let mut initial_strategy_logs: VecDeque<StrategyLogEntry> = VecDeque::new();
        let mut initial_meme_error: Option<String> = None;

        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);

        let core = Self::hydrate_core_tables(&storage);
        for w in core.warnings {
            push_bounded_startup_warning(&mut startup_warnings, sanitize_error_for_ui(&w));
        }
        let settings = core.settings;
        let settings_persistence_locked = core.settings_persistence_locked || newer_schema_locked;
        let custom_proxy_secret_locked = core.custom_proxy_secret_locked;
        let initial_anomaly_cfg = core.anomaly_cfg;
        let anomaly_cfg_persistence_locked =
            core.anomaly_cfg_persistence_locked || newer_schema_locked;
        let initial_price_rules = core.price_rules;
        let initial_watched_traders = core.watched_traders;
        let initial_sys_sig = bcm_binance::current_system_proxy_signature();
        let futures_server_clock = Arc::new(FuturesServerClock::new());
        let initial_deriv_pool =
            DerivativesHttpPool::new(&settings.proxy_mode).with_shared_clock(futures_server_clock.clone());
        let egress_cooldowns = EgressCooldownRegistry::new();
        let (pool, bapi, pool_warn) =
            Self::build_startup_pools_with_fail_closed(&settings.proxy_mode, egress_cooldowns.clone())?;
        if let Some(msg) = pool_warn {
            if !custom_proxy_secret_locked {
                eprintln!("[bcm-app] {msg}");
                push_bounded_startup_warning(&mut startup_warnings, msg);
            }
        }
        let (ticker_tx, _) = broadcast::channel(256);
        let (anomaly_ws_tx, anomaly_ws_rx) = mpsc::channel(256);
        let (anomaly_ws_status_tx, _) = watch::channel(AnomalyWsStatus::default());
        let (futures_ws_status_tx, _) = watch::channel(FuturesWsStatus::default());

        let (hydrated_cfg, hydrated_portfolio, strat_locked, strat_warn) =
            Self::hydrate_strategy_state(&storage, now_ms);
        if let Some(msg) = strat_warn {
            let safe_msg = sanitize_error_for_ui(&msg);
            push_bounded_startup_warning(&mut startup_warnings, safe_msg.clone());
            initial_strategy_logs.push_front(StrategyLogEntry {
                timestamp_ms: now_ms,
                level: "ERROR".to_string(),
                symbol: "SYSTEM".to_string(),
                message: safe_msg,
            });
        }
        let strategy_persistence_locked = strat_locked || newer_schema_locked;

        let (hydrated_meme_cfg, hydrated_meme_portfolio, meme_locked, meme_warn) =
            Self::hydrate_meme_state(&storage);
        if let Some(msg) = meme_warn {
            let safe_msg = sanitize_error_for_ui(&msg);
            push_bounded_startup_warning(&mut startup_warnings, safe_msg.clone());
            initial_meme_error = Some(safe_msg);
        }
        let meme_persistence_locked = meme_locked || newer_schema_locked;

        let feishu_configured = crate::feishu_alarm::feishu_webhook_configured(&storage);
        let backend_name = key_status.backend_name;
        let (alert_persist_tx, alert_persist_rx) = tokio::sync::mpsc::channel(512);
        Ok(Self {
            storage_slot: StdRwLock::new(storage),
            egress_cooldowns,
            endpoint_pool: Arc::new(RwLock::new(Arc::new(pool))),
            bapi_pool: RwLock::new(Arc::new(bapi)),
            notify_bus: Arc::new(NotificationBus::new_with_proxy(
                settings.proxy_mode.clone(),
                initial_sys_sig.clone(),
            )),
            latest_ticks: Arc::new(RwLock::new(HashMap::new())),
            latest_tick_received_at: Arc::new(RwLock::new(HashMap::new())),
            latest_mark_prices: Arc::new(RwLock::new(HashMap::new())),
            latest_mark_price_received_at: Arc::new(RwLock::new(HashMap::new())),
            last_tick_prune_ms: AtomicI64::new(0),
            last_mark_price_prune_ms: Arc::new(AtomicI64::new(0)),
            ticker_tx,
            anomaly_ws_tx,
            anomaly_ws_rx: Mutex::new(Some(anomaly_ws_rx)),
            anomaly_ws_status_tx,
            funding_cache: RwLock::new(Vec::new()),
            funding_cache_updated_at_ms: AtomicI64::new(0),
            derivatives_cache: RwLock::new(HashMap::new()),
            derivatives_inflight: tokio::sync::Mutex::new(HashMap::new()),
            square_feed_cache: RwLock::new(HashMap::new()),
            square_feed_inflight: tokio::sync::Mutex::new(HashMap::new()),
            media_image_cache: tokio::sync::Mutex::new(TrustedMediaCache::default()),
            media_image_inflight: tokio::sync::Mutex::new(HashMap::new()),
            copy_lobby_cache: RwLock::new(HashMap::new()),
            copy_lobby_inflight: tokio::sync::Mutex::new(HashMap::new()),
            trader_snapshot_cache: RwLock::new(HashMap::new()),
            trader_snapshot_inflight: tokio::sync::Mutex::new(HashMap::new()),
            recent_liquidations: RwLock::new(VecDeque::new()),
            futures_specs_cache: Arc::new(RwLock::new(HashMap::new())),
            futures_specs_inflight: Arc::new(tokio::sync::Mutex::new(())),
            futures_server_clock,
            futures_ws_cancel: Mutex::new(None),
            futures_app_handle: Mutex::new(None),
            active_futures_sub: Mutex::new(("BTCUSDT".to_string(), "15m".to_string())),
            futures_sub_seq: AtomicU64::new(0),
            futures_stream_gen: Arc::new(AtomicU64::new(0)),
            futures_ws_status_tx,
            futures_status_emit_lock: Arc::new(Mutex::new(())),
            futures_stream_lock: Mutex::new(()),
            last_ws_mini_ticker_ms: Arc::new(AtomicI64::new(0)),
            ws_worker_cancel: Mutex::new(None),
            anomaly_ws_cancel: Mutex::new(None),
            anomaly_stream_gen: Arc::new(AtomicU64::new(0)),
            anomaly_status_emit_lock: Arc::new(Mutex::new(())),
            ws_stream_lock: Mutex::new(()),
            network_epoch: AtomicU64::new(0),
            network_epoch_notify: Arc::new(Notify::new()),
            proxy_probe_cancel: Mutex::new(None),
            overlay_gen: Arc::new(OverlayGeneration::default()),
            overlay_pending_alerts: Arc::new(Mutex::new(VecDeque::new())),
            last_popup_at_ms: Mutex::new(0),
            android_notif_dedup: Mutex::new(AndroidNotificationDedup::default()),
            shutdown: CancellationToken::new(),
            exit_checkpoint_completed: AtomicBool::new(false),
            update_install_in_flight: AtomicBool::new(false),
            prefer_system_updater: AtomicBool::new(false),
            sandbox: AtomicBool::new(false),
            runtime_profile: Mutex::new(None),
            strategy_config: RwLock::new(hydrated_cfg),
            paper_portfolio: RwLock::new(hydrated_portfolio),
            strategy_logs: RwLock::new(initial_strategy_logs),
            last_ai_fallback_warn: Mutex::new(None),
            testnet_failed_bar_guard: RwLock::new(HashMap::new()),
            strategy_testnet_rate_limited: AtomicBool::new(false),
            strategy_epoch: AtomicU64::new(0),
            strategy_epoch_notify: Arc::new(Notify::new()),
            strategy_cycle_lock: tokio::sync::Mutex::new(()),
            strategy_op_lock: tokio::sync::Mutex::new(()),
            meme_sniper_config: RwLock::new(hydrated_meme_cfg),
            meme_sniper_portfolio: RwLock::new(hydrated_meme_portfolio),
            meme_candidates: RwLock::new(Vec::new()),
            meme_last_scan_ms: RwLock::new(0),
            meme_last_error: RwLock::new(initial_meme_error),
            meme_epoch: AtomicU64::new(0),
            meme_scan_seq: AtomicU64::new(0),
            meme_cycle_lock: tokio::sync::Mutex::new(()),
            meme_op_lock: tokio::sync::Mutex::new(()),
            save_settings_lock: tokio::sync::Mutex::new(()),
            db_reconnect_lock: tokio::sync::Mutex::new(()),
            square_bookmark_lock: Mutex::new(()),
            settings_cache: StdRwLock::new(settings),
            settings_op_lock: Arc::new(Mutex::new(())),
            anomaly_config_cache: StdRwLock::new(initial_anomaly_cfg),
            anomaly_config_op_lock: Arc::new(Mutex::new(())),
            price_alert_rules_cache: StdRwLock::new(Arc::new(initial_price_rules)),
            price_alert_rules_op_lock: Mutex::new(()),
            pending_price_rule_updates: Mutex::new(HashMap::new()),
            alert_dispatch_queue_sem: Arc::new(tokio::sync::Semaphore::new(64)),
            alert_dispatch_sem: Arc::new(tokio::sync::Semaphore::new(8)),
            alert_dispatch_priority_queue_sem: Arc::new(tokio::sync::Semaphore::new(64)),
            alert_dispatch_priority_sem: Arc::new(tokio::sync::Semaphore::new(4)),
            alert_overflow_state: Arc::new(Mutex::new(AlertOverflowState::default())),
            alert_priority_overflow_state: Arc::new(Mutex::new(AlertOverflowState::new_priority())),
            text_burst_flush_scheduled: Arc::new(AtomicBool::new(false)),
            alert_persist_tx,
            alert_persist_rx: Mutex::new(Some(alert_persist_rx)),
            anomaly_persist_spill_sem: Arc::new(tokio::sync::Semaphore::new(4)),
            alert_dispatch_dropped_count: AtomicU64::new(0),
            alert_persist_dropped_count: AtomicU64::new(0),
            anomaly_persist_dropped_count: AtomicU64::new(0),
            alert_drop_warned_at_ms: AtomicI64::new(0),
            watched_traders_cache: StdRwLock::new(initial_watched_traders),
            watched_traders_op_lock: Mutex::new(()),
            watched_traders_notify: Arc::new(Notify::new()),
            watched_traders_epoch: AtomicU64::new(0),
            watched_trader_positions_cache: StdRwLock::new(HashMap::new()),
            watched_trader_symbol_contexts: StdRwLock::new(Arc::new(HashMap::new())),
            watched_square_creators_lock: Mutex::new(()),
            latest_trader_snapshots: RwLock::new(HashMap::new()),
            latest_trader_snapshot_epochs: RwLock::new(HashMap::new()),
            derivatives_http_pool: RwLock::new(initial_deriv_pool),
            last_system_proxy_sig: StdRwLock::new(initial_sys_sig),
            startup_warnings: StdRwLock::new(startup_warnings),
            coinglass_api_key_cache: StdRwLock::new(None),
            coinglass_api_key_cache_gen: AtomicU64::new(0),
            secret_storage_backend: StdRwLock::new(backend_name),
            settings_persistence_locked: AtomicBool::new(settings_persistence_locked),
            custom_proxy_secret_locked: AtomicBool::new(custom_proxy_secret_locked),
            anomaly_cfg_persistence_locked: AtomicBool::new(anomaly_cfg_persistence_locked),
            strategy_persistence_locked: AtomicBool::new(strategy_persistence_locked),
            meme_persistence_locked: AtomicBool::new(meme_persistence_locked),
            newer_schema_locked: AtomicBool::new(newer_schema_locked),
            tray_available: AtomicBool::new(false),
            db_degraded: AtomicBool::new(false),
            db_error_summary: StdRwLock::new(None),
            db_path: StdRwLock::new(None),
            profile_lock_file: Mutex::new(None),
            instance_lock_path: StdRwLock::new(None),
            relaunch_dispatched: AtomicBool::new(false),
            last_ws_restart_ms: AtomicI64::new(now_ms),
            worker_panic_count: AtomicU64::new(0),
            sandbox_bridge: Arc::new(crate::sandbox_bridge::SandboxBridgeState::new()),
            feishu_alarm: Arc::new(crate::feishu_alarm::FeishuAlarmController::new()),
            feishu_webhook_configured_cache: AtomicBool::new(feishu_configured),
            main_app_handle: Mutex::new(None),
        })
    }

    pub fn set_runtime_profile(&self, profile: Option<String>) {
        self.sandbox.store(profile.is_some(), Ordering::SeqCst);
        if let Ok(mut guard) = self.runtime_profile.lock() {
            *guard = profile;
        }
    }

    pub fn is_sandbox(&self) -> bool {
        self.sandbox.load(Ordering::SeqCst)
    }

    pub fn sandbox_data_dir(&self) -> Option<PathBuf> {
        if !self.is_sandbox() {
            return None;
        }
        self.db_path
            .read()
            .ok()
            .and_then(|g| g.as_ref().and_then(|p| p.parent().map(Path::to_path_buf)))
    }

    pub fn get_runtime_profile_info(&self) -> RuntimeProfileInfo {
        self.get_runtime_profile_info_with_version(env!("CARGO_PKG_VERSION"))
    }

    pub fn get_runtime_profile_info_with_version(
        &self,
        app_version: impl Into<String>,
    ) -> RuntimeProfileInfo {
        let profile = self
            .runtime_profile
            .lock()
            .map(|g| g.clone())
            .unwrap_or(None);
        let sandbox = self.is_sandbox();
        let warnings: Vec<String> = self
            .startup_warnings
            .read()
            .map(|g| g.iter().map(|w| sanitize_error_for_ui(w)).collect())
            .unwrap_or_default();
        let db_degraded = self.db_degraded.load(Ordering::SeqCst);
        let db_error_summary = self
            .db_error_summary
            .read()
            .map(|g| g.clone())
            .unwrap_or(None);
        RuntimeProfileInfo {
            sandbox,
            profile,
            has_alert_overlay: cfg!(desktop) && !sandbox,
            app_version: app_version.into(),
            startup_warnings: (!warnings.is_empty()).then_some(warnings),
            db_degraded,
            db_error_summary,
        }
    }

    pub async fn retry_open_persistent_db_with_version(
        &self,
        app_version: &str,
    ) -> Result<RuntimeProfileInfo, String> {
        let _reconnect_guard = self.db_reconnect_lock.lock().await;
        if !self.db_degraded.load(Ordering::SeqCst) {
            return Ok(self.get_runtime_profile_info_with_version(app_version));
        }
        let Some(target_path) = self
            .db_path
            .read()
            .map(|g| g.clone())
            .unwrap_or(None)
        else {
            return Err("当前为纯内存运行模式，未关联磁盘数据库路径".into());
        };
        let prev_proxy = self.get_settings_sync().map(|s| s.proxy_mode).ok();
        let cooldowns = self.egress_cooldowns.clone();
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let target_for_io = target_path.clone();
        let loaded = tokio::task::spawn_blocking(move || {
            let (cipher, key_status) = platform_cipher_for_db_with_status(&target_for_io)
                .map_err(|e| sanitize_db_error_summary(&e.to_string()))?;
            let disk_storage = Arc::new(
                Storage::open(&target_for_io, cipher)
                    .map_err(|e| sanitize_db_error_summary(&e.to_string()))?,
            );
            let (newer_locked, recovery_warnings) =
                Self::collect_storage_recovery_warnings(&disk_storage, &key_status);
            let core = Self::hydrate_core_tables(&disk_storage);
            let strategy_hydrated = Self::hydrate_strategy_state(&disk_storage, now_ms);
            let meme_hydrated = Self::hydrate_meme_state(&disk_storage);
            let proxy_changed = prev_proxy.as_ref() != Some(&core.settings.proxy_mode);
            let mut warnings = recovery_warnings;
            warnings.extend(core.warnings);
            let rebuilt_pools = if proxy_changed {
                let (new_pool, new_bapi, pool_warn) = Self::build_startup_pools_with_fail_closed(
                    &core.settings.proxy_mode,
                    cooldowns,
                )?;
                if let Some(msg) = pool_warn {
                    if !core.custom_proxy_secret_locked {
                        warnings.push(msg);
                    }
                }
                let cg_prepared =
                    DerivativesHttpPool::build_cg_client_for(&core.settings.proxy_mode);
                Some((Arc::new(new_pool), Arc::new(new_bapi), cg_prepared))
            } else {
                None
            };
            Ok::<_, String>((
                disk_storage,
                newer_locked,
                core.settings,
                core.settings_persistence_locked,
                core.custom_proxy_secret_locked,
                core.anomaly_cfg,
                core.anomaly_cfg_persistence_locked,
                core.price_rules,
                core.watched_traders,
                warnings,
                strategy_hydrated,
                meme_hydrated,
                rebuilt_pools,
                key_status.backend_name,
            ))
        })
        .await
        .map_err(|e| format!("重连磁盘数据库任务异常: {e}"))?;

        let (
            disk_storage,
            newer_locked,
            settings,
            settings_locked,
            proxy_secret_locked,
            anomaly_cfg,
            anomaly_locked,
            price_rules,
            watched_traders,
            reopen_warnings,
            (strat_cfg, strat_port, strat_locked, strat_warn),
            (meme_cfg, meme_port, meme_locked, meme_warn),
            rebuilt_pools,
            backend_name,
        ) = match loaded {
            Ok(v) => v,
            Err(summary) => {
                if let Ok(mut s) = self.db_error_summary.write() {
                    *s = Some(summary.clone());
                }
                return Err(summary);
            }
        };

        let next_proxy = settings.proxy_mode.clone();
        {
            let mut slot = self.storage_slot.write().unwrap_or_else(|p| p.into_inner());
            *slot = disk_storage;
        }
        self.invalidate_coinglass_api_key_cache();
        {
            let mut sc = self.settings_cache.write().unwrap_or_else(|p| p.into_inner());
            *sc = settings;
        }
        {
            let mut ac = self.anomaly_config_cache.write().unwrap_or_else(|p| p.into_inner());
            *ac = anomaly_cfg;
        }
        {
            let _rules_op = self
                .price_alert_rules_op_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let mut pr = self.price_alert_rules_cache.write().unwrap_or_else(|p| p.into_inner());
            *pr = Arc::new(price_rules);
            if let Ok(mut pending) = self.pending_price_rule_updates.lock() {
                pending.clear();
            }
        }
        {
            let mut wt = self.watched_traders_cache.write().unwrap_or_else(|p| p.into_inner());
            *wt = watched_traders;
        }
        self.watched_trader_positions_cache
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        self.refresh_feishu_webhook_configured_cache();

        {
            self.bump_strategy_epoch();
            let _strat_guard = self.strategy_op_lock.lock().await;
            {
                let mut cfg_guard = self.strategy_config.write().await;
                let mut port_guard = self.paper_portfolio.write().await;
                *cfg_guard = strat_cfg;
                *port_guard = strat_port;
            }
            self.testnet_failed_bar_guard.write().await.clear();
            self.bump_strategy_epoch();
        }
        if let Some(msg) = &strat_warn {
            self.append_strategy_log("ERROR", "SYSTEM", msg.clone()).await;
        }
        {
            self.meme_epoch.fetch_add(1, Ordering::SeqCst);
            let _meme_guard = self.meme_op_lock.lock().await;
            {
                let mut cfg_guard = self.meme_sniper_config.write().await;
                let mut port_guard = self.meme_sniper_portfolio.write().await;
                *cfg_guard = meme_cfg;
                *port_guard = meme_port;
            }
            *self.meme_last_error.write().await = meme_warn.as_deref().map(sanitize_error_for_ui);
            self.meme_epoch.fetch_add(1, Ordering::SeqCst);
        }

        self.db_degraded.store(false, Ordering::SeqCst);
        self.newer_schema_locked.store(newer_locked, Ordering::SeqCst);
        self.settings_persistence_locked
            .store(settings_locked || newer_locked, Ordering::SeqCst);
        self.custom_proxy_secret_locked
            .store(proxy_secret_locked, Ordering::SeqCst);
        self.anomaly_cfg_persistence_locked
            .store(anomaly_locked || newer_locked, Ordering::SeqCst);
        self.strategy_persistence_locked
            .store(strat_locked || newer_locked, Ordering::SeqCst);
        self.meme_persistence_locked
            .store(meme_locked || newer_locked, Ordering::SeqCst);
        if let Ok(mut b) = self.secret_storage_backend.write() {
            *b = backend_name;
        }
        if let Ok(mut s) = self.db_error_summary.write() {
            *s = None;
        }
        if let Ok(mut w) = self.startup_warnings.write() {
            w.retain(|msg| {
                !msg.contains("只读保护态") && !Self::is_custom_proxy_startup_warning(msg)
            });
            for msg in reopen_warnings {
                push_bounded_startup_warning(&mut w, sanitize_error_for_ui(&msg));
            }
            if let Some(msg) = strat_warn {
                push_bounded_startup_warning(&mut w, sanitize_error_for_ui(&msg));
            }
            if let Some(msg) = meme_warn {
                push_bounded_startup_warning(&mut w, sanitize_error_for_ui(&msg));
            }
        }
        if let Some((new_pool, new_bapi, (cg_sig, cg_client))) = rebuilt_pools {
            self.apply_proxy_pools(next_proxy, new_pool, new_bapi, |pool, proxy| {
                pool.apply_prepared_proxy(proxy, cg_sig, cg_client);
            })
            .await;
        } else {
            self.refresh_runtime_system_proxy_pools(next_proxy).await;
            self.clear_copy_and_trader_caches().await;
        }
        self.signal_watched_traders_changed();
        Ok(self.get_runtime_profile_info_with_version(app_version))
    }

    pub fn bump_strategy_epoch(&self) -> u64 {
        let next = self.strategy_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.strategy_epoch_notify.notify_waiters();
        next
    }

    pub fn set_main_app_handle(&self, handle: AppHandle) {
        if let Ok(mut guard) = self.main_app_handle.lock() {
            *guard = Some(handle);
        }
    }

    pub fn main_app_handle_clone(&self) -> Option<AppHandle> {
        self.main_app_handle
            .lock()
            .ok()
            .and_then(|g| g.clone())
    }

    pub fn get_watched_trader_symbol_contexts_arc(
        &self,
    ) -> Arc<HashMap<String, Vec<TraderPositionContext>>> {
        self.watched_trader_symbol_contexts
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn rebuild_watched_trader_symbol_contexts(&self) {
        let watched = self.list_watched_traders_cached();
        let pos_map = self
            .watched_trader_positions_cache
            .read()
            .unwrap_or_else(|p| p.into_inner());
        let mut by_symbol: HashMap<String, Vec<TraderPositionContext>> = HashMap::new();
        for w in watched {
            if !w.alerts_enabled {
                continue;
            }
            let Some((nick, status, positions)) = pos_map.get(&w.portfolio_id) else {
                continue;
            };
            if *status != PortfolioStatus::Active {
                continue;
            }
            let display_nick = if nick.trim().is_empty() {
                w.nickname.clone()
            } else {
                nick.clone()
            };
            for pos in positions {
                let sym = pos.symbol.trim().to_ascii_uppercase();
                if sym.is_empty() {
                    continue;
                }
                by_symbol.entry(sym).or_default().push(TraderPositionContext {
                    portfolio_id: w.portfolio_id.clone(),
                    nickname: display_nick.clone(),
                    side: pos.side,
                    qty: pos.qty,
                    entry_price: pos.entry_price,
                    unrealized_pnl: pos.unrealized_pnl,
                    roe_pct: pos.roe_pct,
                    leverage: pos.leverage,
                });
            }
        }
        drop(pos_map);
        let mut ctx_guard = self
            .watched_trader_symbol_contexts
            .write()
            .unwrap_or_else(|p| p.into_inner());
        *ctx_guard = Arc::new(by_symbol);
    }

    pub fn refresh_feishu_webhook_configured_cache(&self) {
        let configured = crate::feishu_alarm::feishu_webhook_configured(&self.active_storage());
        self.feishu_webhook_configured_cache
            .store(configured, Ordering::Release);
    }

    pub fn will_trigger_feishu_alarm(&self, ev: &AlertEvent) -> bool {
        if !self.feishu_webhook_configured_cache.load(Ordering::Acquire) {
            return false;
        }
        if !crate::feishu_alarm::FeishuAlarmController::is_qualifying_event(ev) {
            return false;
        }
        let Ok(settings) = self.get_settings_sync() else {
            return false;
        };
        settings.feishu_enabled
            && settings.is_feishu_continuous_alarm_enabled()
            && !self.notify_bus.is_event_muted_by_dnd(ev, &settings)
    }

    pub fn stop_feishu_alarm_inner(
        &self,
        app_opt: Option<&AppHandle>,
    ) -> crate::feishu_alarm::FeishuAlarmStatus {
        let status = self.feishu_alarm.stop(app_opt);
        let _ = self.clear_overlay_alerts_and_bump();
        if let Some(app) = app_opt {
            let _ = app.emit_to("alert-overlay", "alert-overlay-sync", Vec::<AlertEvent>::new());
            #[cfg(desktop)]
            if let Some(overlay) = app.get_webview_window("alert-overlay") {
                let _ = overlay.hide();
            }
        }
        status
    }

    pub fn stop_feishu_alarm_with_error(
        &self,
        app_opt: Option<&AppHandle>,
        err: String,
    ) -> crate::feishu_alarm::FeishuAlarmStatus {
        let status = self.feishu_alarm.stop_with_error(app_opt, err);
        let _ = self.clear_overlay_alerts_and_bump();
        if let Some(app) = app_opt {
            let _ = app.emit_to("alert-overlay", "alert-overlay-sync", Vec::<AlertEvent>::new());
            #[cfg(desktop)]
            if let Some(overlay) = app.get_webview_window("alert-overlay") {
                let _ = overlay.hide();
            }
        }
        status
    }

    pub fn stop_feishu_alarm_from_external(&self) -> crate::feishu_alarm::FeishuAlarmStatus {
        let app_handle = self.main_app_handle_clone();
        self.stop_feishu_alarm_inner(app_handle.as_ref())
    }

    pub fn signal_watched_traders_changed(&self) {
        self.rebuild_watched_trader_symbol_contexts();
        self.watched_traders_epoch.fetch_add(1, Ordering::AcqRel);
        self.watched_traders_notify.notify_waiters();
    }

    pub fn should_wake_popup(&self, ev: &AlertEvent, now_ms: i64) -> bool {
        let popup_enabled = self
            .get_settings_sync()
            .map(|s| s.popup_enabled)
            .unwrap_or(false);
        let alarm_wake = self.feishu_alarm.is_active() || self.will_trigger_feishu_alarm(ev);
        if !popup_enabled && !alarm_wake {
            return false;
        }
        let mut guard = self
            .last_popup_at_ms
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if alarm_wake
            || matches!(ev.category, AlertCategory::SystemTest)
            || matches!(ev.severity, AlertSeverity::CriticalPhone)
        {
            *guard = now_ms;
            return true;
        }
        if *guard > 0 && now_ms.saturating_sub(*guard) < 15_000 {
            return false;
        }
        *guard = now_ms;
        true
    }

    pub fn should_post_android_notification(&self, ev: &AlertEvent, now_ms: i64) -> bool {
        let mut guard = self
            .android_notif_dedup
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.should_post(ev, now_ms)
    }

    pub fn set_notify_bus_for_test(&mut self, notify_bus: Arc<NotificationBus>) {
        self.notify_bus = notify_bus;
    }

    pub fn record_overlay_alert(&self, ev: AlertEvent) {
        let _ = self.record_overlay_alert_and_bump(ev);
    }

    pub fn record_overlay_alert_and_bump(&self, ev: AlertEvent) -> (u64, Vec<AlertEvent>) {
        let mut guard = self
            .overlay_pending_alerts
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let gen_id = self.overlay_gen.bump();
        if let Some(pos) = guard.iter().position(|x| x.id == ev.id) {
            guard[pos] = ev;
        } else {
            if guard.len() >= 20 {
                guard.pop_front();
            }
            guard.push_back(ev);
        }
        (gen_id, guard.iter().cloned().collect())
    }

    pub fn update_overlay_alert_silent(&self, ev: AlertEvent) -> Option<Vec<AlertEvent>> {
        let mut guard = self
            .overlay_pending_alerts
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(pos) = guard.iter().position(|x| x.id == ev.id) {
            guard[pos] = ev;
            return Some(guard.iter().cloned().collect());
        }
        None
    }

    pub fn remove_overlay_alert_and_bump(&self, id: &str) -> (u64, Vec<AlertEvent>) {
        let mut guard = self
            .overlay_pending_alerts
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let gen_id = self.overlay_gen.bump();
        guard.retain(|x| x.id != id);
        (gen_id, guard.iter().cloned().collect())
    }

    pub fn list_overlay_pending_alerts(&self) -> Vec<AlertEvent> {
        self.overlay_pending_alerts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    pub fn clear_overlay_alerts(&self) {
        let _ = self.clear_overlay_alerts_and_bump();
    }

    pub fn clear_overlay_alerts_and_bump(&self) -> u64 {
        let mut guard = self
            .overlay_pending_alerts
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let gen_id = self.overlay_gen.bump();
        guard.clear();
        gen_id
    }

    pub async fn copy_client(&self) -> CopyTradeClient {
        let pool = self.bapi_pool.read().await.clone();
        CopyTradeClient::new(pool)
    }

    pub async fn square_client(&self) -> SquareClient {
        let pool = self.bapi_pool.read().await.clone();
        SquareClient::new(pool)
    }

    pub async fn derivatives_client(&self) -> DerivativesClient {
        let pool = self.endpoint_pool.read().await.clone();
        let proxy = self
            .get_settings_sync()
            .map(|s| s.proxy_mode)
            .unwrap_or_default();
        if matches!(proxy, ProxyMode::CustomProxy { .. }) {
            let guard = self.derivatives_http_pool.read().await;
            if guard.matches_proxy_mode_and_sig(&proxy, None) {
                return guard.build_client_with_clock(pool, self.futures_server_clock.clone());
            }
        } else {
            let current_sig =
                tokio::task::spawn_blocking(bcm_binance::current_system_proxy_signature)
                    .await
                    .ok()
                    .flatten();
            let guard = self.derivatives_http_pool.read().await;
            if guard.matches_proxy_mode_and_sig(&proxy, current_sig.as_deref()) {
                return guard.build_client_with_clock(pool, self.futures_server_clock.clone());
            }
        }
        let proxy_for_build = proxy.clone();
        let (cg_sig, cg_clients) = tokio::task::spawn_blocking(move || {
            DerivativesHttpPool::build_cg_client_for(&proxy_for_build)
        })
        .await
        .unwrap_or_else(|e| (None, Err(format!("初始化衍生品网络客户端任务异常: {e}"))));
        let mut w = self.derivatives_http_pool.write().await;
        w.apply_prepared_proxy(&proxy, cg_sig, cg_clients);
        w.build_client_with_clock(pool, self.futures_server_clock.clone())
    }

    pub const DERIVATIVES_CACHE_TTL_MS: i64 = 12_000;
    pub const DERIVATIVES_POLLER_CACHE_TTL_MS: i64 = 40_000;
    pub const FUNDING_CACHE_TTL_MS: i64 = 60_000;
    pub const SQUARE_FEED_CACHE_TTL_MS: i64 = 45_000;
    pub const COPY_LOBBY_CACHE_TTL_MS: i64 = 25_000;

    pub fn network_epoch(&self) -> u64 {
        self.network_epoch.load(Ordering::SeqCst)
    }

    pub async fn sleep_until_timeout_or_network_epoch(
        &self,
        dur: Duration,
        observed_epoch: u64,
    ) -> bool {
        let notified = self.network_epoch_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.network_epoch() != observed_epoch {
            return true;
        }
        tokio::select! {
            _ = self.shutdown.cancelled() => false,
            _ = &mut notified => true,
            _ = tokio::time::sleep(dur) => false,
        }
    }

    pub async fn clear_copy_and_trader_caches(&self) {
        self.copy_lobby_cache.write().await.clear();
        self.trader_snapshot_cache.write().await.clear();
        self.latest_trader_snapshots.write().await.clear();
        self.latest_trader_snapshot_epochs.write().await.clear();
        self.watched_trader_positions_cache
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        self.rebuild_watched_trader_symbol_contexts();
    }

    pub async fn bump_network_epoch_and_clear_caches(&self) {
        self.network_epoch.fetch_add(1, Ordering::SeqCst);
        self.derivatives_cache.write().await.clear();
        self.funding_cache.write().await.clear();
        self.funding_cache_updated_at_ms.store(0, Ordering::Relaxed);
        self.square_feed_cache.write().await.clear();
        self.media_image_cache.lock().await.clear();
        self.clear_copy_and_trader_caches().await;
        self.network_epoch_notify.notify_waiters();
    }

    fn normalize_copy_lobby_key(query: &LobbyQuery) -> CopyLobbyCacheKey {
        let time_range = if query.time_range.trim().is_empty() {
            "30D".to_string()
        } else {
            query.time_range.trim().to_ascii_uppercase()
        };
        let data_type = if query.data_type.trim().is_empty() {
            "PNL".to_string()
        } else {
            query.data_type.trim().to_ascii_uppercase()
        };
        (
            query.page_number.max(1),
            query.page_size.clamp(1, 50),
            time_range,
            data_type,
            query.nickname.trim().to_string(),
            query.hide_full,
        )
    }

    fn is_default_copy_lobby_key(key: &CopyLobbyCacheKey) -> bool {
        key.0 == 1
            && key.1 == 20
            && key.2 == "30D"
            && key.3 == "PNL"
            && key.4.is_empty()
            && !key.5
    }

    pub async fn get_or_fetch_copy_lobby(
        &self,
        query: &LobbyQuery,
        max_age_ms: i64,
    ) -> Result<LobbyPage, BinanceNetError> {
        let client = self.copy_client().await;
        self.get_or_fetch_copy_lobby_with_client(&client, query, max_age_ms)
            .await
    }

    pub async fn get_or_fetch_copy_lobby_with_client(
        &self,
        client: &CopyTradeClient,
        query: &LobbyQuery,
        max_age_ms: i64,
    ) -> Result<LobbyPage, BinanceNetError> {
        let req_epoch = self.network_epoch.load(Ordering::SeqCst);
        let key = Self::normalize_copy_lobby_key(query);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        if max_age_ms > 0 {
            let guard = self.copy_lobby_cache.read().await;
            if let Some((fetched_at_ms, cached)) = guard.get(&key) {
                if now_ms.saturating_sub(*fetched_at_ms) <= max_age_ms {
                    return Ok(cached.clone());
                }
            }
        }

        let key_lock = acquire_inflight_lock(&self.copy_lobby_inflight, key.clone()).await;
        let _permit = key_lock.lock().await;

        if max_age_ms > 0 {
            let now_after = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            let guard = self.copy_lobby_cache.read().await;
            if let Some((fetched_at_ms, cached)) = guard.get(&key) {
                if now_after.saturating_sub(*fetched_at_ms) <= max_age_ms {
                    return Ok(cached.clone());
                }
            }
        }

        let page = client.query_lobby(query).await?;
        let done_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(now_ms);
        if self.network_epoch.load(Ordering::SeqCst) == req_epoch {
            if Self::is_default_copy_lobby_key(&key) && !page.items.is_empty() {
                if let Ok(raw) = serde_json::to_string(&page) {
                    let storage = self.active_storage();
                    let _ = tokio::task::spawn_blocking(move || {
                        let _ = storage.save_copy_lobby_cache_json(
                            DEFAULT_COPY_LOBBY_CACHE_KEY,
                            &raw,
                            done_ms,
                        );
                    })
                    .await;
                }
            }
            let mut w = self.copy_lobby_cache.write().await;
            if self.network_epoch.load(Ordering::SeqCst) == req_epoch {
                if w.len() >= 24 {
                    let cutoff = done_ms.saturating_sub(Self::COPY_LOBBY_CACHE_TTL_MS);
                    w.retain(|_, (ts, _)| *ts >= cutoff);
                    if w.len() >= 24 {
                        w.clear();
                    }
                }
                w.insert(key, (done_ms, page.clone()));
            }
        }
        Ok(page)
    }

    pub fn load_cached_copy_lobby_sync(&self) -> Result<Option<LobbyPage>, String> {
        let Some(raw) = self
            .active_storage()
            .load_copy_lobby_cache_json(DEFAULT_COPY_LOBBY_CACHE_KEY)
            .map_err(|e| e.to_string())?
        else {
            return Ok(None);
        };
        let Some(mut page) = serde_json::from_str::<LobbyPage>(&raw).ok() else {
            return Ok(None);
        };
        for item in &mut page.items {
            item.avatar_url = sanitize_trusted_media_url_opt(item.avatar_url.as_deref());
        }
        Ok(Some(page))
    }

    fn normalize_square_feed_key(query: &SquareFeedQuery) -> SquareFeedCacheKey {
        let tab_code = match query.tab {
            SquareFeedTab::Discover => 0,
            SquareFeedTab::News => 1,
        };
        let coin = match query.tab {
            SquareFeedTab::Discover => normalize_coin_filter(query.coin.as_deref()),
            SquareFeedTab::News => None,
        };
        (
            tab_code,
            query.page_index.max(1),
            query.page_size.clamp(5, 40),
            coin,
        )
    }

    pub async fn get_or_fetch_square_feed(
        &self,
        query: &SquareFeedQuery,
        max_age_ms: i64,
    ) -> Result<SquareFeedPage, BinanceNetError> {
        let client = self.square_client().await;
        self.get_or_fetch_square_feed_with_client(&client, query, max_age_ms)
            .await
    }

    pub async fn fetch_trusted_media_image(&self, raw_url: &str) -> Result<String, String> {
        self.fetch_trusted_media_image_with_fetcher(raw_url, move |normalized| async move {
            let pool = self.bapi_pool.read().await.clone();
            pool.fetch_trusted_media_bytes(&normalized, TRUSTED_MEDIA_MAX_BYTES)
                .await
                .map_err(|e| e.to_string())
        })
        .await
    }

    pub(crate) async fn fetch_trusted_media_image_with_fetcher<F, Fut>(
        &self,
        raw_url: &str,
        fetcher: F,
    ) -> Result<String, String>
    where
        F: FnOnce(String) -> Fut,
        Fut: std::future::Future<Output = Result<(String, Vec<u8>), String>>,
    {
        let normalized = bcm_core::sanitize_trusted_media_url(raw_url)
            .ok_or_else(|| "图片地址不在受信任的币安官方媒体域名白名单中".to_string())?;
        if let Some(cached) = self.media_image_cache.lock().await.get(&normalized) {
            return Ok(cached);
        }

        let inflight_lock = {
            let mut map = self.media_image_inflight.lock().await;
            if map.len() > 128 {
                map.retain(|_, lock| Arc::strong_count(lock) > 1);
            }
            map.entry(normalized.clone())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                .clone()
        };
        let _inflight_guard = inflight_lock.lock().await;

        if let Some(cached) = self.media_image_cache.lock().await.get(&normalized) {
            return Ok(cached);
        }

        let req_epoch = self.network_epoch.load(Ordering::SeqCst);
        let (mime, bytes) = fetcher(normalized.clone()).await?;
        let data_url = format!("data:{mime};base64,{}", encode_base64(&bytes));

        if self.network_epoch.load(Ordering::SeqCst) == req_epoch {
            self.media_image_cache
                .lock()
                .await
                .insert(normalized, data_url.clone());
        }
        Ok(data_url)
    }

    pub async fn get_or_fetch_square_feed_with_client(
        &self,
        client: &SquareClient,
        query: &SquareFeedQuery,
        max_age_ms: i64,
    ) -> Result<SquareFeedPage, BinanceNetError> {
        self.get_or_fetch_square_feed_with_client_and_source(client, query, max_age_ms)
            .await
            .map(|(page, _)| page)
    }

    /// Returns `(page, served_from_cache)` so pollers can distinguish live fetches from TTL cache hits.
    pub async fn get_or_fetch_square_feed_with_client_and_source(
        &self,
        client: &SquareClient,
        query: &SquareFeedQuery,
        max_age_ms: i64,
    ) -> Result<(SquareFeedPage, bool), BinanceNetError> {
        bcm_binance::validate_square_feed_query(query)?;
        let req_epoch = self.network_epoch.load(Ordering::SeqCst);
        let key = Self::normalize_square_feed_key(query);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        if max_age_ms > 0 {
            let guard = self.square_feed_cache.read().await;
            if let Some(cached) = guard.get(&key) {
                if now_ms.saturating_sub(cached.fetched_at_ms) <= max_age_ms {
                    return Ok((cached.clone(), true));
                }
            }
        }

        let key_lock = acquire_inflight_lock(&self.square_feed_inflight, key.clone()).await;
        let _permit = key_lock.lock().await;

        if max_age_ms > 0 {
            let now_after = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            let guard = self.square_feed_cache.read().await;
            if let Some(cached) = guard.get(&key) {
                if now_after.saturating_sub(cached.fetched_at_ms) <= max_age_ms {
                    return Ok((cached.clone(), true));
                }
            }
        }

        let page = client.fetch_feed(query).await?;
        let to_cache: Vec<(String, String, i64, String)> = page
            .posts
            .iter()
            .filter_map(|p| {
                serde_json::to_string(p)
                    .ok()
                    .map(|raw| (p.id.clone(), p.author_id.clone(), p.published_at_sec, raw))
            })
            .collect();
        if !to_cache.is_empty() && self.network_epoch.load(Ordering::SeqCst) == req_epoch {
            let storage = self.active_storage();
            let _ = tokio::task::spawn_blocking(move || {
                if let Err(err) = storage.upsert_square_cached_posts(&to_cache) {
                    eprintln!("[bcm-app] failed to cache square feed posts: {err}");
                }
            })
            .await;
        }
        if self.network_epoch.load(Ordering::SeqCst) == req_epoch {
            let mut w = self.square_feed_cache.write().await;
            if self.network_epoch.load(Ordering::SeqCst) == req_epoch {
                if w.len() >= 32 {
                    let cutoff = now_ms.saturating_sub(Self::SQUARE_FEED_CACHE_TTL_MS);
                    w.retain(|_, v| v.fetched_at_ms >= cutoff);
                    if w.len() >= 32 {
                        w.clear();
                    }
                }
                w.insert(key, page.clone());
            }
        }
        Ok((page, false))
    }

    fn normalize_derivatives_cache_key(symbol: &str, period: &str) -> (String, String) {
        let sym = symbol.trim().to_ascii_uppercase();
        let per = match period.trim() {
            "15m" => "15m",
            "1h" => "1h",
            "4h" => "4h",
            _ => "5m",
        }
        .to_string();
        (sym, per)
    }

    pub(crate) fn invalidate_coinglass_api_key_cache(&self) {
        let mut cg = self
            .coinglass_api_key_cache
            .write()
            .unwrap_or_else(|p| p.into_inner());
        self.coinglass_api_key_cache_gen
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *cg = None;
    }

    pub(crate) async fn load_coinglass_api_key_cached(
        &self,
    ) -> (Option<zeroize::Zeroizing<String>>, Option<String>) {
        {
            let guard = self
                .coinglass_api_key_cache
                .read()
                .unwrap_or_else(|p| p.into_inner());
            match guard.as_ref() {
                Some(CachedCoinglassSecret::Unset) => return (None, None),
                Some(CachedCoinglassSecret::Present(v)) => return (Some(v.clone()), None),
                Some(CachedCoinglassSecret::DecryptError(msg)) => {
                    return (None, Some(msg.clone()));
                }
                None => {}
            }
        }
        let gen_before = self
            .coinglass_api_key_cache_gen
            .load(std::sync::atomic::Ordering::SeqCst);
        let storage_cg = self.active_storage();
        match tokio::task::spawn_blocking(move || storage_cg.get_secret("coinglass_api_key"))
            .await
        {
            Ok(Ok(Some(v))) => {
                let mut w = self
                    .coinglass_api_key_cache
                    .write()
                    .unwrap_or_else(|p| p.into_inner());
                if self
                    .coinglass_api_key_cache_gen
                    .load(std::sync::atomic::Ordering::SeqCst)
                    == gen_before
                {
                    *w = Some(CachedCoinglassSecret::Present(v.clone()));
                }
                (Some(v), None)
            }
            Ok(Ok(None)) => {
                let mut w = self
                    .coinglass_api_key_cache
                    .write()
                    .unwrap_or_else(|p| p.into_inner());
                if self
                    .coinglass_api_key_cache_gen
                    .load(std::sync::atomic::Ordering::SeqCst)
                    == gen_before
                {
                    *w = Some(CachedCoinglassSecret::Unset);
                }
                (None, None)
            }
            Ok(Err(err)) => {
                eprintln!("[bcm-app] failed to decrypt secret 'coinglass_api_key': {err}");
                let msg = "已保存的 CoinGlass API Key 无法解密，请重新保存".to_string();
                let mut w = self
                    .coinglass_api_key_cache
                    .write()
                    .unwrap_or_else(|p| p.into_inner());
                if self
                    .coinglass_api_key_cache_gen
                    .load(std::sync::atomic::Ordering::SeqCst)
                    == gen_before
                {
                    *w = Some(CachedCoinglassSecret::DecryptError(msg.clone()));
                }
                (None, Some(msg))
            }
            Err(err) => {
                eprintln!("[bcm-app] spawn_blocking failed for coinglass_api_key: {err}");
                (None, None)
            }
        }
    }

    pub async fn get_or_fetch_derivatives_overview_with_client(
        &self,
        client: &DerivativesClient,
        symbol: &str,
        period: &str,
        max_age_ms: i64,
    ) -> Result<DerivativesOverview, BinanceNetError> {
        self.get_or_fetch_derivatives_overview_with_options(client, symbol, period, max_age_ms, None)
            .await
    }

    pub async fn get_or_fetch_derivatives_overview_with_funding_snapshot(
        &self,
        client: &DerivativesClient,
        symbol: &str,
        period: &str,
        max_age_ms: i64,
        funding_snapshot: &[FundingRateRankItem],
    ) -> Result<DerivativesOverview, BinanceNetError> {
        self.get_or_fetch_derivatives_overview_with_options(
            client,
            symbol,
            period,
            max_age_ms,
            Some(funding_snapshot),
        )
        .await
    }

    async fn get_or_fetch_derivatives_overview_with_options(
        &self,
        client: &DerivativesClient,
        symbol: &str,
        period: &str,
        max_age_ms: i64,
        funding_snapshot_override: Option<&[FundingRateRankItem]>,
    ) -> Result<DerivativesOverview, BinanceNetError> {
        let req_epoch = self.network_epoch.load(Ordering::SeqCst);
        let clean_sym = bcm_binance::validate_symbol(symbol)?;
        let key = Self::normalize_derivatives_cache_key(&clean_sym, period);
        let server_now_ms = client.server_now_ms();
        if max_age_ms > 0 {
            let guard = self.derivatives_cache.read().await;
            if let Some(cached) = guard.get(&key) {
                if server_now_ms.saturating_sub(cached.fetched_at_ms) <= max_age_ms {
                    return Ok(cached.clone());
                }
            }
        }

        let key_lock = acquire_inflight_lock(&self.derivatives_inflight, key.clone()).await;
        let _permit = key_lock.lock().await;

        if max_age_ms > 0 {
            let server_now_after = client.server_now_ms();
            let guard = self.derivatives_cache.read().await;
            if let Some(cached) = guard.get(&key) {
                if server_now_after.saturating_sub(cached.fetched_at_ms) <= max_age_ms {
                    return Ok(cached.clone());
                }
            }
        }

        let (rates, allow_snapshot_price) = if let Some(snapshot) = funding_snapshot_override {
            (snapshot.to_vec(), !snapshot.is_empty())
        } else {
            let cached_ts = self.funding_cache_updated_at_ms.load(Ordering::Relaxed);
            let mut rates = self.funding_cache.read().await.clone();
            let now_funding_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            if rates.is_empty()
                || now_funding_ms.saturating_sub(cached_ts) > Self::FUNDING_CACHE_TTL_MS
            {
                if let Ok(fresh) = client.fetch_perpetual_funding_rates().await {
                    let fresh_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0);
                    if self.network_epoch.load(Ordering::SeqCst) == req_epoch {
                        let mut w = self.funding_cache.write().await;
                        if self.network_epoch.load(Ordering::SeqCst) == req_epoch {
                            *w = fresh.clone();
                            self.funding_cache_updated_at_ms
                                .store(fresh_ms, Ordering::Relaxed);
                        }
                    }
                    rates = fresh;
                }
            }
            let funding_now_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            let funding_ts = self.funding_cache_updated_at_ms.load(Ordering::Relaxed);
            let allow_snapshot_price = max_age_ms > 0
                && !rates.is_empty()
                && funding_ts > 0
                && funding_now_ms.saturating_sub(funding_ts) <= Self::FUNDING_CACHE_TTL_MS;
            (rates, allow_snapshot_price)
        };
        let server_liq_now_ms = client.server_now_ms();
        let liqs: Vec<LiquidationOrderTick> = {
            let guard = self.recent_liquidations.read().await;
            let total_len = guard.len();
            guard
                .iter()
                .enumerate()
                .filter(|(idx, l)| {
                    idx + 30 >= total_len
                        || (l.symbol.eq_ignore_ascii_case(&clean_sym)
                            && server_liq_now_ms.saturating_sub(l.timestamp_ms) <= 3_600_000)
                })
                .map(|(_, l)| l.clone())
                .collect()
        };
        let (cg_key, cg_key_err) = self.load_coinglass_api_key_cached().await;
        let mut ov = client
            .fetch_derivatives_overview_with_snapshot_freshness(
                &key.0,
                &key.1,
                &rates,
                allow_snapshot_price,
                &liqs,
                cg_key.as_deref().map(String::as_str),
            )
            .await?;
        if ov.coinglass_error.is_none() {
            ov.coinglass_error = cg_key_err;
        }
        if self.network_epoch.load(Ordering::SeqCst) == req_epoch {
            let mut w = self.derivatives_cache.write().await;
            if self.network_epoch.load(Ordering::SeqCst) == req_epoch {
                if w.len() >= MAX_DERIVATIVES_CACHE_ENTRIES && !w.contains_key(&key) {
                    let cutoff = ov
                        .fetched_at_ms
                        .saturating_sub(Self::DERIVATIVES_CACHE_TTL_MS);
                    w.retain(|_, v| v.fetched_at_ms >= cutoff);
                    while w.len() >= MAX_DERIVATIVES_CACHE_ENTRIES {
                        if let Some(oldest_key) = w
                            .iter()
                            .min_by_key(|(_, v)| v.fetched_at_ms)
                            .map(|(k, _)| k.clone())
                        {
                            w.remove(&oldest_key);
                        } else {
                            break;
                        }
                    }
                }
                w.insert(key, ov.clone());
            }
        }
        Ok(ov)
    }

    pub async fn get_derivatives_overview_sync(
        &self,
        symbol: &str,
        period: &str,
        force: bool,
    ) -> Result<DerivativesOverview, String> {
        let ttl_ms = if force {
            0
        } else {
            Self::DERIVATIVES_CACHE_TTL_MS
        };
        let client = self.derivatives_client().await;
        sanitize_ui_result(
            self.get_or_fetch_derivatives_overview_with_client(&client, symbol, period, ttl_ms)
                .await
                .map_err(|e| e.to_string()),
        )
    }

    pub async fn get_or_fetch_strategy_microstructure_with_client(
        &self,
        client: &DerivativesClient,
        symbol: &str,
    ) -> Result<bcm_binance::StrategyMicrostructureRaw, BinanceNetError> {
        let clean_sym = bcm_binance::validate_symbol(symbol)?;
        let key = Self::normalize_derivatives_cache_key(&clean_sym, "1h");
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        {
            let guard = self.derivatives_cache.read().await;
            if let Some(cached) = guard.get(&key) {
                if now_ms.saturating_sub(cached.fetched_at_ms) <= Self::DERIVATIVES_CACHE_TTL_MS {
                    let basis_pct = if cached.index_price > 0.0 && cached.mark_price.is_finite() {
                        (cached.mark_price / cached.index_price - 1.0) * 100.0
                    } else {
                        f64::NAN
                    };
                    let oi_change_4h_pct = if cached.oi_series.len() >= 5 {
                        let last = cached.oi_series[cached.oi_series.len() - 1].open_interest_usdt;
                        let prev4 = cached.oi_series[cached.oi_series.len() - 5].open_interest_usdt;
                        if prev4 > 0.0 && last.is_finite() && prev4.is_finite() {
                            (last / prev4 - 1.0) * 100.0
                        } else {
                            cached.oi_change_1h_pct
                        }
                    } else {
                        cached.oi_change_1h_pct
                    };
                    return Ok(bcm_binance::StrategyMicrostructureRaw {
                        funding_rate_pct: cached.funding_rate_pct,
                        basis_pct,
                        current_oi_usdt: cached.current_oi_usdt,
                        oi_change_1h_pct: cached.oi_change_1h_pct,
                        oi_change_4h_pct,
                        top_trader_long_pct: cached.top_trader_long_pct,
                        top_trader_ls_ratio: cached.top_trader_ls_ratio,
                        taker_bs_ratio: cached.taker_bs_ratio,
                        degraded_warnings: Vec::new(),
                    });
                }
            }
        }
        let cached_ts = self.funding_cache_updated_at_ms.load(Ordering::Relaxed);
        let rates = self.funding_cache.read().await.clone();
        let allow_snapshot_price = !rates.is_empty()
            && cached_ts > 0
            && now_ms.saturating_sub(cached_ts) <= Self::FUNDING_CACHE_TTL_MS;
        client
            .fetch_strategy_microstructure(&clean_sym, &rates, allow_snapshot_price)
            .await
    }

    pub const TRADER_SNAPSHOT_CACHE_TTL_MS: i64 = 15_000;
    pub const TRADER_SNAPSHOT_POSITIONS_REUSE_TTL_MS: i64 = 30_000;

    fn normalize_trader_snapshot_key(portfolio_id: &str, time_range: &str) -> (String, String) {
        let pid = portfolio_id.trim().to_string();
        let range = match time_range.trim().to_ascii_uppercase().as_str() {
            "7D" => "7D",
            "90D" => "90D",
            "180D" => "180D",
            _ => "30D",
        }
        .to_string();
        (pid, range)
    }

    fn fresh_cached_snapshot_from_map(
        cache: &HashMap<(String, String), (i64, TraderFullSnapshot)>,
        key: &(String, String),
        now_ms: i64,
        max_age_ms: i64,
    ) -> Option<TraderFullSnapshot> {
        if max_age_ms <= 0 {
            return None;
        }
        cache
            .get(key)
            .filter(|(_, snap)| {
                now_ms.saturating_sub(snap.effective_positions_fetched_at_ms()) <= max_age_ms
            })
            .map(|(_, snap)| snap.clone())
    }

    fn fresh_positions_base_from_map(
        cache: &HashMap<(String, String), (i64, TraderFullSnapshot)>,
        pid: &str,
        now_ms: i64,
    ) -> Option<(i64, TraderFullSnapshot)> {
        cache
            .values()
            .filter(|(pos_ts, snap)| {
                snap.portfolio_id == pid
                    && snap.status == bcm_core::PortfolioStatus::Active
                    && now_ms.saturating_sub(*pos_ts)
                        <= Self::TRADER_SNAPSHOT_POSITIONS_REUSE_TTL_MS
            })
            .max_by_key(|(pos_ts, _)| *pos_ts)
            .cloned()
    }

    pub async fn fresh_trader_positions_ts_in_memory(&self, portfolio_id: &str) -> Option<i64> {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let guard = self.trader_snapshot_cache.read().await;
        Self::fresh_positions_base_from_map(&guard, portfolio_id.trim(), now_ms)
            .map(|(pts, _)| pts)
    }

    pub async fn record_fresh_trader_snapshot(&self, snap: &TraderFullSnapshot, positions_ts: i64) {
        self.record_fresh_trader_snapshot_for_epoch(snap, positions_ts, None)
            .await;
    }

    pub async fn record_fresh_trader_snapshot_for_epoch(
        &self,
        snap: &TraderFullSnapshot,
        positions_ts: i64,
        expected_epoch: Option<u64>,
    ) {
        let key = Self::normalize_trader_snapshot_key(&snap.portfolio_id, &snap.time_range);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(snap.fetched_at_ms);
        let mut w = self.trader_snapshot_cache.write().await;
        if expected_epoch.is_some_and(|ep| self.network_epoch.load(Ordering::SeqCst) != ep) {
            return;
        }
        let max_keep = Self::TRADER_SNAPSHOT_POSITIONS_REUSE_TTL_MS.max(Self::TRADER_SNAPSHOT_CACHE_TTL_MS);
        w.retain(|_, (pts, s)| {
            now_ms.saturating_sub(*pts) <= max_keep
                || now_ms.saturating_sub(s.fetched_at_ms) <= Self::TRADER_SNAPSHOT_CACHE_TTL_MS
        });
        if w.len() >= 64 {
            w.clear();
        }
        w.insert(key, (positions_ts, snap.clone()));
    }

    pub async fn latest_trader_snapshot_epoch(&self, portfolio_id: &str) -> Option<u64> {
        let Ok(pid) = bcm_binance::validate_portfolio_id(portfolio_id) else {
            return None;
        };
        self.latest_trader_snapshot_epochs.read().await.get(pid).copied()
    }

    pub async fn load_latest_trader_snapshot(&self, portfolio_id: &str) -> Option<TraderFullSnapshot> {
        let Ok(pid) = bcm_binance::validate_portfolio_id(portfolio_id) else {
            return None;
        };
        {
            let guard = self.latest_trader_snapshots.read().await;
            if let Some(entry) = guard.get(pid) {
                return entry.clone();
            }
        }
        let storage = self.active_storage();
        let pid_owned = pid.to_string();
        let from_db = tokio::task::spawn_blocking(move || {
            crate::copy_poller::load_cached_snapshot(&storage, &pid_owned)
        })
        .await
        .ok()
        .flatten();
        let watched = self.list_watched_traders_cached();
        let mut w = self.latest_trader_snapshots.write().await;
        if let Some(entry) = w.get(pid) {
            return entry.clone();
        }
        insert_latest_trader_snapshot_bounded(&mut w, &watched, pid.to_string(), from_db.clone());
        from_db
    }

    pub async fn update_latest_trader_snapshot(&self, snap: &TraderFullSnapshot) {
        self.update_latest_trader_snapshot_for_epoch(snap, None).await;
    }

    pub async fn update_latest_trader_snapshot_for_epoch(
        &self,
        snap: &TraderFullSnapshot,
        expected_epoch: Option<u64>,
    ) {
        let watched = self.list_watched_traders_cached();
        let mut w = self.latest_trader_snapshots.write().await;
        let current_epoch = self.network_epoch.load(Ordering::SeqCst);
        if expected_epoch.is_some_and(|ep| current_epoch != ep) {
            return;
        }
        insert_latest_trader_snapshot_bounded(
            &mut w,
            &watched,
            snap.portfolio_id.clone(),
            Some(snap.clone()),
        );
        let mut ep_w = self.latest_trader_snapshot_epochs.write().await;
        ep_w.retain(|k, _| w.contains_key(k));
        ep_w.insert(snap.portfolio_id.clone(), current_epoch);
        {
            let mut pos_cache = self
                .watched_trader_positions_cache
                .write()
                .unwrap_or_else(|p| p.into_inner());
            pos_cache.retain(|k, _| w.contains_key(k));
            pos_cache.insert(
                snap.portfolio_id.clone(),
                (
                    snap.nickname.clone(),
                    snap.status,
                    snap.positions.clone(),
                ),
            );
        }
        self.rebuild_watched_trader_symbol_contexts();
    }

    pub async fn save_trader_snapshot_if_not_stale(&self, snap: &TraderFullSnapshot) {
        self.save_trader_snapshot_if_not_stale_for_epoch(snap, None)
            .await;
    }

    pub async fn save_trader_snapshot_if_not_stale_for_epoch(
        &self,
        snap: &TraderFullSnapshot,
        expected_epoch: Option<u64>,
    ) {
        if expected_epoch.is_some_and(|ep| self.network_epoch.load(Ordering::SeqCst) != ep) {
            return;
        }
        let prev = self.load_latest_trader_snapshot(&snap.portfolio_id).await;
        if let Some(ref db) = prev {
            let db_pos_ts = db.effective_positions_fetched_at_ms();
            let snap_pos_ts = snap.effective_positions_fetched_at_ms();
            if db_pos_ts > snap_pos_ts {
                return;
            }
            if db_pos_ts == snap_pos_ts
                && db.time_range == snap.time_range
                && db.fetched_at_ms > snap.fetched_at_ms
            {
                return;
            }
        }
        if expected_epoch.is_some_and(|ep| self.network_epoch.load(Ordering::SeqCst) != ep) {
            return;
        }
        let storage = self.active_storage();
        let snap_owned = snap.clone();
        let persist_res = tokio::task::spawn_blocking(move || {
            let json_str = serde_json::to_string(&snap_owned).map_err(|e| e.to_string())?;
            storage
                .save_trader_snapshot_json(&snap_owned.portfolio_id, &json_str)
                .map_err(|e| e.to_string())
        })
        .await;
        match persist_res {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                eprintln!(
                    "[bcm-app] save_trader_snapshot_if_not_stale_for_epoch failed for {}: {err}",
                    snap.portfolio_id
                );
            }
            Err(err) => {
                eprintln!(
                    "[bcm-app] save_trader_snapshot_if_not_stale_for_epoch join error for {}: {err}",
                    snap.portfolio_id
                );
            }
        }
        self.update_latest_trader_snapshot_for_epoch(snap, expected_epoch)
            .await;
    }

    pub async fn get_or_fetch_trader_snapshot_with_client(
        &self,
        client: &CopyTradeClient,
        portfolio_id: &str,
        time_range: &str,
        max_age_ms: i64,
    ) -> Result<TraderFullSnapshot, BinanceNetError> {
        let req_epoch = self.network_epoch.load(Ordering::SeqCst);
        let clean_pid = bcm_binance::validate_portfolio_id(portfolio_id)?;
        let key = Self::normalize_trader_snapshot_key(clean_pid, time_range);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);

        if let Some(hit) = {
            let guard = self.trader_snapshot_cache.read().await;
            Self::fresh_cached_snapshot_from_map(&guard, &key, now_ms, max_age_ms)
        } {
            return Ok(hit);
        }

        let pid_lock = acquire_inflight_lock(&self.trader_snapshot_inflight, key.0.clone()).await;
        let _permit = pid_lock.lock().await;

        let now_after = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        if let Some(hit) = {
            let guard = self.trader_snapshot_cache.read().await;
            Self::fresh_cached_snapshot_from_map(&guard, &key, now_after, max_age_ms)
        } {
            return Ok(hit);
        }

        if max_age_ms > 0 {
            let allow_persisted_reuse = req_epoch == 0
                || self.latest_trader_snapshot_epoch(&key.0).await == Some(req_epoch);
            if allow_persisted_reuse {
                if let Some(persisted) = self.load_latest_trader_snapshot(&key.0).await {
                    let pos_ts = persisted.effective_positions_fetched_at_ms();
                    if persisted.time_range == key.1
                        && now_after.saturating_sub(pos_ts) <= max_age_ms
                    {
                        self.record_fresh_trader_snapshot_for_epoch(
                            &persisted,
                            pos_ts,
                            Some(req_epoch),
                        )
                        .await;
                        return Ok(persisted);
                    }
                }
            }
        }

        let base_for_range_switch = {
            let guard = self.trader_snapshot_cache.read().await;
            Self::fresh_positions_base_from_map(&guard, &key.0, now_after)
        };

        let (snap, positions_ts) = if let Some((base_pos_ts, mut base)) = base_for_range_switch {
            let stats = client.fetch_trader_range_stats(&key.0, &key.1).await?;
            base.time_range = stats.time_range;
            base.roi_30d = stats.roi_30d;
            base.pnl_30d = stats.pnl_30d;
            base.mdd_30d = stats.mdd_30d;
            base.win_rate_30d = stats.win_rate_30d;
            base.sharp_ratio = stats.sharp_ratio.or(base.sharp_ratio);
            base.win_orders = stats.win_orders;
            base.total_orders = stats.total_orders;
            base.roi_curve = stats.roi_curve;
            base.coin_preferences = stats.coin_preferences;
            base.positions_fetched_at_ms = Some(base_pos_ts);
            base.fetched_at_ms = stats.fetched_at_ms;
            (base, base_pos_ts)
        } else {
            let marks = self.snapshot_mark_prices().await;
            let refs = self.snapshot_reference_prices().await;
            let fetched = client
                .fetch_trader_snapshot_with_prices(&key.0, &key.1, &marks, &refs)
                .await?;
            let pos_ts = fetched.effective_positions_fetched_at_ms();
            (fetched, pos_ts)
        };

        if self.network_epoch.load(Ordering::SeqCst) == req_epoch {
            self.record_fresh_trader_snapshot_for_epoch(&snap, positions_ts, Some(req_epoch))
                .await;
            self.save_trader_snapshot_if_not_stale_for_epoch(&snap, Some(req_epoch))
                .await;
        }
        Ok(snap)
    }

    pub async fn futures_client(&self) -> FuturesMarketClient {
        let pool = self.endpoint_pool.read().await.clone();
        FuturesMarketClient::with_shared_cache_and_clock(
            pool,
            self.futures_specs_cache.clone(),
            self.futures_server_clock.clone(),
        )
        .with_specs_inflight(self.futures_specs_inflight.clone())
    }

    pub async fn personal_client(&self) -> PersonalAccountClient {
        let pool = self.endpoint_pool.read().await.clone();
        PersonalAccountClient::with_shared_clock(pool, self.futures_server_clock.clone())
    }

    pub fn load_personal_api_credentials_sync(
        &self,
    ) -> Result<(zeroize::Zeroizing<String>, zeroize::Zeroizing<String>), String> {
        let settings = self.get_settings_sync()?;
        if !settings.personal_readonly_api_enabled {
            return Err("个人只读 API 仓位对照默认关闭，请在设置抽屉中主动开启后再查询".into());
        }
        let storage = self.active_storage();
        let key = storage
            .get_secret("binance_readonly_api_key")
            .map_err(|_| "已保存的 Binance 只读 API Key 无法解密（可能更换设备或主密钥已重建），请在设置中重新保存".to_string())?
            .map(|s| zeroize::Zeroizing::new(s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "尚未配置加密存储的 Binance 只读 API Key".to_string())?;
        let secret = storage
            .get_secret("binance_readonly_api_secret")
            .map_err(|_| "已保存的 Binance 只读 API Secret 无法解密（可能更换设备或主密钥已重建），请在设置中重新保存".to_string())?
            .map(|s| zeroize::Zeroizing::new(s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "尚未配置加密存储的 Binance 只读 API Secret".to_string())?;
        Ok((key, secret))
    }

    pub fn set_futures_app_handle(&self, app: AppHandle) {
        let mut guard = self
            .futures_app_handle
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        *guard = Some(app);
    }

    /// Must only be called outside a Tokio runtime (e.g. `spawn_blocking` or sync unit tests).
    #[cfg(test)]
    pub(crate) fn subscribe_futures_stream(&self, symbol: &str, interval: &str) -> Result<(), String> {
        let seq = self.futures_sub_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.subscribe_futures_stream_with_seq(symbol, interval, seq)
    }

    #[cfg(test)]
    pub(crate) fn subscribe_futures_stream_with_seq(
        &self,
        symbol: &str,
        interval: &str,
        seq: u64,
    ) -> Result<(), String> {
        let sym = validate_futures_symbol(symbol).map_err(|e| e.to_string())?;
        let int = normalize_kline_interval(interval).map_err(|e| e.to_string())?;
        let _stream_guard = self
            .futures_stream_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.subscribe_futures_stream_locked(sym, int, seq);
        Ok(())
    }

    pub async fn subscribe_futures_stream_with_seq_async(
        &self,
        symbol: &str,
        interval: &str,
        seq: u64,
    ) -> Result<(), String> {
        let sym = validate_futures_symbol(symbol).map_err(|e| e.to_string())?;
        let int = normalize_kline_interval(interval).map_err(|e| e.to_string())?;
        let _stream_guard = self
            .futures_stream_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.subscribe_futures_stream_locked(sym, int, seq);
        Ok(())
    }

    fn subscribe_futures_stream_locked(&self, sym: String, int: &'static str, seq: u64) {
        if self.futures_sub_seq.load(Ordering::SeqCst) != seq {
            return;
        }
        let same_sub = {
            let mut sub = self
                .active_futures_sub
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let same = sub.0 == sym && sub.1 == int;
            if !same {
                *sub = (sym, int.to_string());
            }
            same
        };
        if same_sub {
            let ws_running = self
                .futures_ws_cancel
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref()
                .is_some_and(|tok| !tok.is_cancelled());
            if ws_running {
                return;
            }
        }
        let proxy = self
            .get_settings_sync()
            .map(|s| s.proxy_mode)
            .unwrap_or_default();
        self.restart_futures_ws_stream_locked(proxy, same_sub);
    }

    fn restart_futures_ws_stream_locked(
        &self,
        proxy_mode: ProxyMode,
        trigger_backfill_on_connect: bool,
    ) {
        let rt = tauri::async_runtime::handle();
        let _rt_guard = rt.inner().enter();
        let (symbol, interval) = {
            self.active_futures_sub
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
        };
        let app_opt = {
            self.futures_app_handle
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
        };
        let child_cancel = self.shutdown.child_token();
        let Some(app) = app_opt else {
            let mut guard = self
                .futures_ws_cancel
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(prev) = guard.take() {
                prev.cancel();
            }
            return;
        };
        {
            let mut guard = self
                .futures_ws_cancel
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(prev) = guard.take() {
                prev.cancel();
            }
            *guard = Some(child_cancel.clone());
        }

        let stream_gen_arc = self.futures_stream_gen.clone();
        let status_emit_lock = self.futures_status_emit_lock.clone();
        let initial_ws_status = FuturesWsStatus {
            symbol: symbol.clone(),
            interval: interval.clone(),
            connected: false,
            reconnecting: true,
            ..Default::default()
        };
        let stream_gen = {
            let _emit_guard = status_emit_lock.lock().unwrap_or_else(|p| p.into_inner());
            let next_gen = self.futures_stream_gen.fetch_add(1, Ordering::SeqCst) + 1;
            self.futures_ws_status_tx
                .send_replace(initial_ws_status.clone());
            let _ = app.emit("futures-ws-status", &initial_ws_status);
            next_gen
        };
        let (local_status_tx, mut local_status_rx) = watch::channel(initial_ws_status.clone());
        let (public_status_tx, mut public_status_rx) = watch::channel(initial_ws_status);

        let ws_urls = build_futures_market_ws_urls(&symbol, &interval);
        let public_urls = build_futures_public_ws_urls(&symbol);
        let (tx, mut rx) = mpsc::channel::<FuturesWsEvent>(256);
        std::mem::drop(spawn_futures_market_ws_stream_with_status(
            ws_urls,
            proxy_mode.clone(),
            tx.clone(),
            Some(local_status_tx),
            child_cancel.clone(),
        ));
        std::mem::drop(spawn_futures_market_ws_stream_with_status(
            public_urls,
            proxy_mode,
            tx,
            Some(public_status_tx),
            child_cancel.clone(),
        ));

        let ticker_tx = self.ticker_tx.clone();
        let mark_prices_store = self.latest_mark_prices.clone();
        let mark_price_recv_store = self.latest_mark_price_received_at.clone();
        let mark_price_prune_ms = self.last_mark_price_prune_ms.clone();
        let global_status_tx = self.futures_ws_status_tx.clone();
        let sub_symbol = symbol.clone();
        let sub_interval = interval.clone();
        let backfill_pool = Arc::clone(&self.endpoint_pool);
        let backfill_specs = self.futures_specs_cache.clone();
        let backfill_specs_inflight = self.futures_specs_inflight.clone();
        let backfill_clock = self.futures_server_clock.clone();

        let status_app = app.clone();
        let status_cancel = child_cancel.clone();
        let status_gen_arc = stream_gen_arc.clone();
        let status_sym = sub_symbol.clone();
        let status_int = sub_interval.clone();
        tauri::async_runtime::spawn(async move {
            let mut last_reconnect_count = 0u64;
            let mut last_public_reconnect_count = 0u64;
            let mut last_market_resync_seq = 0u64;
            let mut last_public_resync_seq = 0u64;
            let mut pending_initial_backfill = trigger_backfill_on_connect;
            let mut backfill_seq: u64 = 0;
            let active_backfill_seq = Arc::new(AtomicU64::new(0));
            loop {
                let changed = tokio::select! {
                    biased;
                    _ = status_cancel.cancelled() => break,
                    res = local_status_rx.changed() => res.is_ok(),
                    res = public_status_rx.changed() => res.is_ok(),
                };
                if !changed {
                    break;
                }
                let market_st = local_status_rx.borrow_and_update().clone();
                let pub_st = public_status_rx.borrow_and_update().clone();
                let mut st = market_st.clone();
                st.symbol = status_sym.clone();
                st.interval = status_int.clone();
                st.dropped_frames = market_st.dropped_frames.saturating_add(pub_st.dropped_frames);
                st.resync_seq = market_st.resync_seq.saturating_add(pub_st.resync_seq);
                if pub_st.reconnecting {
                    st.reconnecting = true;
                }
                if !pub_st.connected {
                    st.connected = false;
                }
                if st.last_error.is_none() && !pub_st.connected {
                    st.last_error = pub_st.last_error.clone();
                }
                if !try_publish_futures_ws_status_with_lock(
                    &status_emit_lock,
                    &status_gen_arc,
                    stream_gen,
                    &global_status_tx,
                    st,
                    |published| {
                        let _ = status_app.emit("futures-ws-status", published);
                    },
                ) {
                    break;
                }

                let market_gap_resync =
                    market_st.connected && market_st.resync_seq > last_market_resync_seq;
                let public_gap_resync =
                    pub_st.connected && pub_st.resync_seq > last_public_resync_seq;
                if market_st.resync_seq > last_market_resync_seq {
                    last_market_resync_seq = market_st.resync_seq;
                }
                if pub_st.resync_seq > last_public_resync_seq {
                    last_public_resync_seq = pub_st.resync_seq;
                }

                let market_needs_backfill = should_trigger_futures_backfill(
                    market_st.connected,
                    market_st.reconnect_count,
                    last_reconnect_count,
                    pending_initial_backfill,
                ) || market_gap_resync;
                let public_needs_backfill = (pub_st.connected
                    && pub_st.reconnect_count > last_public_reconnect_count)
                    || public_gap_resync;

                if market_needs_backfill || public_needs_backfill {
                    if market_needs_backfill {
                        pending_initial_backfill = false;
                        last_reconnect_count = market_st.reconnect_count;
                    }
                    if public_needs_backfill {
                        last_public_reconnect_count = pub_st.reconnect_count;
                    }
                    backfill_seq = backfill_seq.wrapping_add(1);
                    let my_bf_seq = backfill_seq;
                    active_backfill_seq.store(my_bf_seq, Ordering::SeqCst);
                    let pool_holder = backfill_pool.clone();
                    let specs = backfill_specs.clone();
                    let bf_clock = backfill_clock.clone();
                    let bf_specs_inflight = backfill_specs_inflight.clone();
                    let app_bf = status_app.clone();
                    let cancel_bf = status_cancel.clone();
                    let gen_bf = status_gen_arc.clone();
                    let sym_bf = status_sym.clone();
                    let int_bf = status_int.clone();
                    let seq_guard = active_backfill_seq.clone();
                    tauri::async_runtime::spawn(async move {
                        let pool = pool_holder.read().await.clone();
                        let client =
                            FuturesMarketClient::with_shared_cache_and_clock(pool, specs, bf_clock)
                                .with_specs_inflight(bf_specs_inflight);
                        let snap_opt = fetch_futures_backfill_with_retry(&cancel_bf, || {
                            client.fetch_market_snapshot(&sym_bf, &int_bf)
                        })
                        .await;
                        if let Some(snap) = snap_opt {
                            if cancel_bf.is_cancelled()
                                || gen_bf.load(Ordering::SeqCst) != stream_gen
                                || seq_guard.load(Ordering::SeqCst) != my_bf_seq
                            {
                                return;
                            }
                            if let Some(last_bar) = snap.klines.last() {
                                let _ = app_bf.emit(
                                    "futures-kline-update",
                                    FuturesKlineUpdate {
                                        symbol: sym_bf.clone(),
                                        interval: int_bf.clone(),
                                        bar: last_bar.clone(),
                                    },
                                );
                            }
                            if !snap.depth.bids.is_empty() || !snap.depth.asks.is_empty() {
                                let _ = app_bf.emit("futures-depth-update", &snap.depth);
                            }
                            let _ = app_bf.emit("futures-market-backfill", &snap);
                        } else if !cancel_bf.is_cancelled()
                            && gen_bf.load(Ordering::SeqCst) == stream_gen
                            && seq_guard.load(Ordering::SeqCst) == my_bf_seq
                        {
                            let _ = app_bf.emit(
                                "futures-market-backfill-error",
                                serde_json::json!({
                                    "symbol": sym_bf,
                                    "interval": int_bf,
                                    "message": "重连补帧多次重试失败，当前 K 线或盘口可能存在短时缺口，请手动刷新",
                                }),
                            );
                        }
                    });
                }
            }
        });

        tauri::async_runtime::spawn(async move {
            let mut last_tick_forward = Instant::now() - Duration::from_secs(1);
            let mut clock_offset_ms: Option<i64> = None;
            let mut throttle = FuturesEmitThrottle::new(
                Duration::from_millis(120),
                Duration::from_millis(150),
            );
            loop {
                let flush_sleep = async {
                    match throttle.next_flush_at() {
                        Some(deadline) => {
                            tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await
                        }
                        None => std::future::pending::<()>().await,
                    }
                };
                tokio::select! {
                    biased;
                    _ = child_cancel.cancelled() => break,
                    _ = flush_sleep => {
                        if stream_gen_arc.load(Ordering::SeqCst) != stream_gen {
                            break;
                        }
                        let now = Instant::now();
                        let (tr_opt, ob_opt) = throttle.flush_due(now);
                        if let Some(tr) = tr_opt {
                            if tr.symbol.eq_ignore_ascii_case(&sub_symbol) {
                                let _ = app.emit("futures-trade-tick", &tr);
                            }
                        }
                        if let Some(ob) = ob_opt {
                            if ob.symbol.eq_ignore_ascii_case(&sub_symbol) {
                                let _ = app.emit("futures-depth-update", ob);
                            }
                        }
                        if let Some(kl) = throttle.flush_due_kline(now) {
                            let _ = app.emit("futures-kline-update", kl);
                        }
                    }
                    ev_opt = rx.recv() => {
                        if stream_gen_arc.load(Ordering::SeqCst) != stream_gen {
                            break;
                        }
                        let Some(ev) = ev_opt else {
                            break;
                        };
                        match ev {
                            FuturesWsEvent::Kline { symbol, interval, bar } => {
                                if !symbol.eq_ignore_ascii_case(&sub_symbol) || interval != sub_interval {
                                    continue;
                                }
                                // Only synthesize aligned event_time_ms once server clock offset is calibrated
                                // so a fast local OS clock never drops authentic !miniTicker@arr frames.
                                if let Some(offset_ms) = clock_offset_ms {
                                    let now_ms = SystemTime::now()
                                        .duration_since(UNIX_EPOCH)
                                        .map(|d| d.as_millis() as i64)
                                        .unwrap_or(0);
                                    let aligned_ms = now_ms.saturating_add(offset_ms);
                                    if aligned_ms > 0
                                        && last_tick_forward.elapsed() >= Duration::from_millis(200)
                                        && bar.close.is_finite()
                                        && bar.close > 0.0
                                    {
                                        last_tick_forward = Instant::now();
                                        let _ = ticker_tx.send(vec![TickerTick {
                                            symbol: symbol.clone(),
                                            last_price: bar.close,
                                            open_price: 0.0,
                                            high_price: 0.0,
                                            low_price: 0.0,
                                            quote_volume: 0.0,
                                            event_time_ms: aligned_ms,
                                        }]);
                                    }
                                }
                                if let Some(emit_kl) = throttle.on_kline(
                                    Instant::now(),
                                    FuturesKlineUpdate { symbol, interval, bar },
                                ) {
                                    let _ = app.emit("futures-kline-update", emit_kl);
                                }
                            }
                            FuturesWsEvent::Depth(ob) => {
                                if !ob.symbol.eq_ignore_ascii_case(&sub_symbol) {
                                    continue;
                                }
                                if let Some(emit_ob) = throttle.on_depth(Instant::now(), ob) {
                                    let _ = app.emit("futures-depth-update", emit_ob);
                                }
                            }
                            FuturesWsEvent::Trade(tr) => {
                                if !tr.symbol.eq_ignore_ascii_case(&sub_symbol) {
                                    continue;
                                }
                                let now_ms = SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .map(|d| d.as_millis() as i64)
                                    .unwrap_or(tr.timestamp_ms);
                                if tr.timestamp_ms > 0 {
                                    clock_offset_ms = Some(tr.timestamp_ms - now_ms);
                                }
                                if tr.timestamp_ms > 0
                                    && last_tick_forward.elapsed() >= Duration::from_millis(200)
                                {
                                    if let Some(tick) = trade_tick_to_ticker_update(&tr, now_ms) {
                                        last_tick_forward = Instant::now();
                                        let _ = ticker_tx.send(vec![tick]);
                                    }
                                }
                                if let Some(emit_tr) = throttle.on_trade(Instant::now(), tr) {
                                    let _ = app.emit("futures-trade-tick", &emit_tr);
                                }
                            }
                            FuturesWsEvent::MarkPrice(mp) => {
                                if mp.event_time_ms > 0 {
                                    let now_ms = SystemTime::now()
                                        .duration_since(UNIX_EPOCH)
                                        .map(|d| d.as_millis() as i64)
                                        .unwrap_or(mp.event_time_ms);
                                    if clock_offset_ms.is_none() {
                                        clock_offset_ms = Some(mp.event_time_ms - now_ms);
                                    }
                                }
                                if mp.mark_price.is_finite() && mp.mark_price > 0.0 {
                                    let now_ms = SystemTime::now()
                                        .duration_since(UNIX_EPOCH)
                                        .map(|d| d.as_millis() as i64)
                                        .unwrap_or(mp.event_time_ms);
                                    let sym_up = mp.symbol.trim().to_ascii_uppercase();
                                    if !sym_up.is_empty() {
                                        let mut marks = mark_prices_store.write().await;
                                        let mut recv = mark_price_recv_store.write().await;
                                        marks.insert(sym_up.clone(), (mp.mark_price, now_ms));
                                        recv.insert(sym_up, Instant::now());
                                        if marks.len() > MAX_MARKET_PRICE_CACHE_ENTRIES
                                            || should_run_periodic_prune(
                                                &mark_price_prune_ms,
                                                now_ms,
                                                MARKET_PRICE_PRUNE_INTERVAL_MS,
                                            )
                                        {
                                            prune_mark_prices_maps(
                                                &mut marks,
                                                &mut recv,
                                                now_ms,
                                                Duration::from_secs(MARKET_CACHE_STALE_EVICT_SECS),
                                                MAX_MARKET_PRICE_CACHE_ENTRIES,
                                            );
                                        }
                                    }
                                }
                                if mp.symbol.eq_ignore_ascii_case(&sub_symbol) {
                                    let _ = app.emit("futures-mark-price-update", &mp);
                                }
                            }
                        }
                    }
                }
            }
        });
    }

    /// Authoritative real-time `@markPrice@1s` stream snapshot only (never falls back to `last_price`
    /// from `!miniTicker@arr` or stale `derivatives_cache` snapshots).
    pub async fn snapshot_mark_prices(&self) -> HashMap<String, f64> {
        let server_now_ms = self.futures_server_clock.server_now_ms();
        let max_age = Duration::from_secs(60);
        let mut out: HashMap<String, f64> = HashMap::new();
        let mguard = self.latest_mark_prices.read().await;
        let mrecv = self.latest_mark_price_received_at.read().await;
        for (sym, &(mp, updated_ms)) in mguard.iter() {
            if !mp.is_finite() || mp <= 0.0 {
                continue;
            }
            let key = sym.trim().to_ascii_uppercase();
            if key.is_empty() {
                continue;
            }
            let is_fresh = match mrecv.get(&key).or_else(|| mrecv.get(sym)) {
                Some(inst) => inst.elapsed() <= max_age,
                None => updated_ms > 0 && server_now_ms.saturating_sub(updated_ms) <= 60_000,
            };
            if is_fresh {
                out.insert(key, mp);
            }
        }
        out
    }

    /// Best-available market reference prices for hidden-position penetration (`position_show = false`),
    /// layering `!miniTicker@arr` `last_price` < `derivatives_cache` < `@markPrice@1s`.
    pub async fn snapshot_reference_prices(&self) -> HashMap<String, f64> {
        let server_now_ms = self.futures_server_clock.server_now_ms();
        let max_ws_age = Duration::from_secs(60);
        let mut out: HashMap<String, f64> = HashMap::new();
        {
            let guard = self.latest_ticks.read().await;
            let trecv = self.latest_tick_received_at.read().await;
            for (sym, tick) in guard.iter() {
                if !tick.last_price.is_finite() || tick.last_price <= 0.0 {
                    continue;
                }
                let key = sym.trim().to_ascii_uppercase();
                if key.is_empty() {
                    continue;
                }
                let is_fresh = match trecv.get(&key).or_else(|| trecv.get(sym)) {
                    Some(inst) => inst.elapsed() <= max_ws_age,
                    None => {
                        tick.event_time_ms > 0
                            && server_now_ms.saturating_sub(tick.event_time_ms) <= 60_000
                    }
                };
                if is_fresh {
                    out.insert(key, tick.last_price);
                }
            }
        }
        {
            let dguard = self.derivatives_cache.read().await;
            for ov in dguard.values() {
                if ov.fetched_at_ms > 0 && server_now_ms.saturating_sub(ov.fetched_at_ms) <= 120_000 {
                    if ov.mark_price.is_finite() && ov.mark_price > 0.0 {
                        let key = ov.symbol.trim().to_ascii_uppercase();
                        if !key.is_empty() {
                            out.insert(key, ov.mark_price);
                        }
                    }
                    for item in ov
                        .funding_top_positive
                        .iter()
                        .chain(ov.funding_top_negative.iter())
                    {
                        if item.mark_price.is_finite() && item.mark_price > 0.0 {
                            let key = item.symbol.trim().to_ascii_uppercase();
                            if !key.is_empty() {
                                out.insert(key, item.mark_price);
                            }
                        }
                    }
                }
            }
        }
        {
            let mguard = self.latest_mark_prices.read().await;
            let mrecv = self.latest_mark_price_received_at.read().await;
            for (sym, &(mp, updated_ms)) in mguard.iter() {
                if !mp.is_finite() || mp <= 0.0 {
                    continue;
                }
                let key = sym.trim().to_ascii_uppercase();
                if key.is_empty() {
                    continue;
                }
                let is_fresh = match mrecv.get(&key).or_else(|| mrecv.get(sym)) {
                    Some(inst) => inst.elapsed() <= max_ws_age,
                    None => updated_ms > 0 && server_now_ms.saturating_sub(updated_ms) <= 60_000,
                };
                if is_fresh {
                    out.insert(key, mp);
                }
            }
        }
        out
    }

    pub async fn restart_anomaly_ws_stream_async(&self, proxy_mode: ProxyMode) {
        let _stream_guard = self
            .ws_stream_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.restart_anomaly_ws_stream_locked(proxy_mode);
    }

    fn restart_anomaly_ws_stream_locked(&self, proxy_mode: ProxyMode) {
        let rt = tauri::async_runtime::handle();
        let _rt_guard = rt.inner().enter();
        let child_cancel = self.shutdown.child_token();
        {
            let mut guard = self
                .anomaly_ws_cancel
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(prev) = guard.take() {
                prev.cancel();
            }
            *guard = Some(child_cancel.clone());
        }
        let (stream_gen, initial_status) = {
            let _emit_guard = self
                .anomaly_status_emit_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let next_gen = self.anomaly_stream_gen.fetch_add(1, Ordering::SeqCst) + 1;
            let initial_status = AnomalyWsStatus {
                connected: false,
                using_proxy: false,
                connected_at_ms: None,
                last_error: None,
                ..self.anomaly_ws_status_tx.borrow().clone()
            };
            self.anomaly_ws_status_tx.send_replace(initial_status.clone());
            (next_gen, initial_status)
        };
        let gen_arc = self.anomaly_stream_gen.clone();
        let anomaly_urls: Vec<String> = DEFAULT_ANOMALY_WS_URLS
            .iter()
            .map(|u| (*u).to_string())
            .collect();
        let min_whale_usdt = {
            let cfg = self.get_anomaly_config_cached();
            (cfg.whale_trade_usdt * 0.5).clamp(1_000.0, 250_000.0)
        };
        let (local_status_tx, local_status_rx) = watch::channel(initial_status);
        spawn_anomaly_status_forwarder_with_lock(
            local_status_rx,
            self.anomaly_ws_status_tx.clone(),
            gen_arc,
            stream_gen,
            self.anomaly_status_emit_lock.clone(),
            child_cancel.clone(),
        );
        std::mem::drop(spawn_anomaly_ws_stream_with_status(
            anomaly_urls,
            proxy_mode,
            min_whale_usdt,
            self.anomaly_ws_tx.clone(),
            local_status_tx,
            child_cancel,
        ));
    }

    /// Safe to call from both synchronous `.setup()` and asynchronous Tokio contexts.
    pub(crate) fn restart_ws_stream(&self, proxy_mode: ProxyMode) {
        let _stream_guard = self
            .ws_stream_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let _futures_guard = self
            .futures_stream_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.restart_ws_stream_inner(proxy_mode.clone());
        self.restart_futures_ws_stream_locked(proxy_mode, true);
    }

    pub async fn restart_ws_stream_async(&self, proxy_mode: ProxyMode) {
        self.restart_ws_stream(proxy_mode);
    }

    fn restart_ws_stream_inner(&self, proxy_mode: ProxyMode) {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        self.last_ws_restart_ms.store(now_ms, Ordering::Relaxed);
        bcm_binance::reset_ws_prefer_fallback_proxy();
        let rt = tauri::async_runtime::handle();
        let _rt_guard = rt.inner().enter();
        let child_cancel = self.shutdown.child_token();
        {
            let mut guard = self
                .ws_worker_cancel
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(prev) = guard.take() {
                prev.cancel();
            }
            *guard = Some(child_cancel.clone());
        }
        let ws_urls: Vec<String> = DEFAULT_FSTREAM_WS_URLS
            .iter()
            .map(|u| (*u).to_string())
            .collect();
        let (ws_only_tx, mut ws_only_rx) = broadcast::channel::<Vec<TickerTick>>(256);
        std::mem::drop(spawn_mini_ticker_stream_with_proxy(
            ws_urls,
            proxy_mode.clone(),
            ws_only_tx,
            child_cancel.clone(),
        ));
        let ticker_tx_fwd = self.ticker_tx.clone();
        let last_ws_ms = self.last_ws_mini_ticker_ms.clone();
        let fwd_clock = self.futures_server_clock.clone();
        let fwd_cancel = child_cancel;
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = fwd_cancel.cancelled() => break,
                    res = ws_only_rx.recv() => match res {
                        Ok(batch) if !batch.is_empty() => {
                            if let Some(max_ev_ts) = batch
                                .iter()
                                .map(|t| t.event_time_ms)
                                .filter(|&t| t > 0)
                                .max()
                            {
                                fwd_clock.seed_from_exchange_event_if_unsynced(max_ev_ts);
                            }
                            let now_ms = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .map(|d| d.as_millis() as i64)
                                .unwrap_or(0);
                            last_ws_ms.store(now_ms, Ordering::Relaxed);
                            let _ = ticker_tx_fwd.send(batch);
                        }
                        Ok(_) => {}
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            eprintln!("[bcm-app] ws_only_rx lagged by {skipped} batches");
                            continue;
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        });

        self.restart_anomaly_ws_stream_locked(proxy_mode);
    }

    pub fn get_settings_sync(&self) -> Result<AppSettings, String> {
        Ok(self
            .settings_cache
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone())
    }

    pub fn save_settings_sync(&self, settings: AppSettings) -> Result<(), String> {
        self.ensure_db_writable()?;
        validate_settings_bounds(&settings)?;
        bcm_binance::validate_proxy_mode(&settings.proxy_mode).map_err(|e| e.to_string())?;
        let _op_guard = self
            .settings_op_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if self.settings_persistence_locked.load(Ordering::SeqCst) {
            return Err("启动读取基础配置时发生数据库异常，已锁定磁盘写回以保护原配置".into());
        }
        self.active_storage()
            .save_settings(&settings)
            .map_err(|e| e.to_string())?;
        let mut cache = self
            .settings_cache
            .write()
            .unwrap_or_else(|p| p.into_inner());
        *cache = settings;
        Ok(())
    }

    pub fn get_anomaly_config_cached(&self) -> AnomalyRuleConfig {
        *self
            .anomaly_config_cache
            .read()
            .unwrap_or_else(|p| p.into_inner())
    }

    pub fn save_anomaly_config_sync(&self, config: &AnomalyRuleConfig) -> Result<(), String> {
        self.ensure_db_writable()?;
        let _op_guard = self
            .anomaly_config_op_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if self.anomaly_cfg_persistence_locked.load(Ordering::SeqCst) {
            return Err("启动读取异动规则时发生数据库异常，已锁定磁盘写回以保护原配置".into());
        }
        self.active_storage()
            .save_anomaly_config(config)
            .map_err(|e| e.to_string())?;
        let mut cache = self
            .anomaly_config_cache
            .write()
            .unwrap_or_else(|p| p.into_inner());
        *cache = *config;
        Ok(())
    }

    pub fn list_price_alert_rules_arc(&self) -> Arc<Vec<PriceAlertRule>> {
        self.price_alert_rules_cache
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn list_price_alert_rules_cached(&self) -> Vec<PriceAlertRule> {
        (**self
            .price_alert_rules_cache
            .read()
            .unwrap_or_else(|p| p.into_inner()))
        .clone()
    }

    pub fn upsert_price_alert_rule_sync(
        &self,
        rule: &PriceAlertRule,
    ) -> Result<Vec<PriceAlertRule>, String> {
        self.ensure_db_writable()?;
        let trimmed_id = rule.id.trim();
        if trimmed_id.is_empty()
            || trimmed_id.len() > 128
            || trimmed_id
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err("预警规则 ID 不能为空、不可包含空白或控制字符且长度不得超过 128 个字符".into());
        }
        let sym = rule.symbol.trim();
        if sym.is_empty()
            || sym.len() > 32
            || !sym.chars().all(|c| c.is_ascii_alphanumeric())
            || !rule.target_price.is_finite()
            || rule.target_price <= 0.0
            || rule.target_price > 10_000_000.0
        {
            return Err("请输入合法的合约代码与 0 至 10,000,000 之间的预警目标价".into());
        }
        if rule.note.trim().chars().count() > 200 || rule.note.chars().any(char::is_control) {
            return Err("预警备注请控制在 200 个字符以内且不可包含控制字符".into());
        }
        let mut clean = rule.clone();
        clean.id = trimmed_id.to_string();
        clean.symbol = sym.to_ascii_uppercase();
        clean.note = rule.note.trim().to_string();

        let _op_guard = self
            .price_alert_rules_op_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        {
            let cache = self
                .price_alert_rules_cache
                .read()
                .unwrap_or_else(|p| p.into_inner());
            let is_existing = cache.iter().any(|r| r.id == clean.id);
            if !is_existing && cache.len() >= MAX_PRICE_ALERT_RULES {
                return Err(format!("最多可配置 {MAX_PRICE_ALERT_RULES} 条价格预警规则"));
            }
        }

        self.active_storage()
            .upsert_price_alert_rule(&clean)
            .map_err(|e| e.to_string())?;
        if let Ok(mut pending) = self.pending_price_rule_updates.lock() {
            pending.remove(&clean.id);
        }

        let mut cache = self
            .price_alert_rules_cache
            .write()
            .unwrap_or_else(|p| p.into_inner());
        let list_mut = Arc::make_mut(&mut *cache);
        if let Some(slot) = list_mut.iter_mut().find(|r| r.id == clean.id) {
            *slot = clean;
        } else {
            list_mut.push(clean);
        }
        list_mut.sort_by_key(|a| std::cmp::Reverse(a.created_at_ms));
        Ok((**cache).clone())
    }

    pub fn toggle_square_bookmark_sync(
        &self,
        post: &SquarePost,
    ) -> Result<Vec<SquarePost>, String> {
        self.ensure_db_writable()?;
        let storage = self.active_storage();
        let pid = post.id.trim();
        if pid.is_empty()
            || pid.len() > 128
            || pid.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err("广场帖子 ID 不能为空、不可含空白字符且长度不得超过 128 个字符".into());
        }
        let _bookmark_guard = self
            .square_bookmark_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if storage.is_square_bookmarked(pid).map_err(|e| e.to_string())? {
            storage
                .remove_square_bookmark(pid)
                .map_err(|e| e.to_string())?;
            let rows = storage
                .list_square_bookmark_jsons()
                .map_err(|e| e.to_string())?;
            return Ok(rows
                .into_iter()
                .filter_map(|r| parse_sanitized_square_post(&r))
                .collect());
        }
        let author_name = post.author_name.trim();
        if author_name.chars().count() > 256 || author_name.chars().any(char::is_control) {
            return Err("帖子作者名称长度不得超过 256 个字符且不可包含控制字符".into());
        }
        if let Some(ref title) = post.title {
            if title.trim().chars().count() > 512 || title.chars().any(char::is_control) {
                return Err("帖子标题长度不得超过 512 个字符且不可包含控制字符".into());
            }
        }
        if post.body.chars().count() > 100_000 {
            return Err("帖子正文过长，不得超过 100000 个字符".into());
        }
        if post.images.len() > 50 || post.coin_tags.len() > 50 || post.hashtags.len() > 50 {
            return Err("帖子附带图片或标签数量超出上限".into());
        }
        let clean_avatar = validate_optional_trusted_media_url(
            post.author_avatar.as_deref(),
            "作者头像链接",
            512,
        )?;
        let clean_web_link = validate_optional_square_web_link(
            post.web_link.as_deref(),
            "帖子原文链接",
            1024,
        )?;
        let mut clean_images = Vec::with_capacity(post.images.len());
        for img in &post.images {
            if let Some(trusted) =
                validate_optional_trusted_media_url(Some(img.as_str()), "帖子图片链接", 1024)?
            {
                clean_images.push(trusted);
            }
        }
        let mut clean_post = post.clone();
        clean_post.id = pid.to_string();
        clean_post.author_name = author_name.to_string();
        clean_post.author_avatar = clean_avatar;
        clean_post.web_link = clean_web_link;
        clean_post.images = clean_images;
        sanitize_square_post_media(&mut clean_post);

        let raw = serde_json::to_string(&clean_post).map_err(|e| e.to_string())?;
        if raw.len() > MAX_SQUARE_BOOKMARK_JSON_BYTES {
            return Err("收藏帖子序列化体积超出 256KB 上限".into());
        }
        let storage = self.active_storage();
        storage
            .toggle_square_bookmark(pid, &raw)
            .map_err(|e| e.to_string())?;
        let rows = storage
            .list_square_bookmark_jsons()
            .map_err(|e| e.to_string())?;
        Ok(rows
            .into_iter()
            .filter_map(|r| parse_sanitized_square_post(&r))
            .collect())
    }

    pub fn delete_price_alert_rule_sync(&self, id: &str) -> Result<Vec<PriceAlertRule>, String> {
        let valid_id = validate_non_empty_id(id, "预警规则 ID")?;
        self.ensure_db_writable()?;
        let _op_guard = self
            .price_alert_rules_op_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.active_storage()
            .delete_price_alert_rule(&valid_id)
            .map_err(|e| e.to_string())?;
        if let Ok(mut pending) = self.pending_price_rule_updates.lock() {
            pending.remove(&valid_id);
        }
        let mut cache = self
            .price_alert_rules_cache
            .write()
            .unwrap_or_else(|p| p.into_inner());
        let list_mut = Arc::make_mut(&mut *cache);
        list_mut.retain(|r| r.id.trim() != valid_id);
        Ok((**cache).clone())
    }

    pub fn mark_price_alert_rules_triggered_in_memory(
        &self,
        updates: &[(String, bool, i64)],
    ) {
        if updates.is_empty() {
            return;
        }
        let mut cache = self
            .price_alert_rules_cache
            .write()
            .unwrap_or_else(|p| p.into_inner());
        let list_mut = Arc::make_mut(&mut *cache);
        for (rid, disable, ts) in updates {
            let trimmed = rid.trim();
            if let Some(rule) = list_mut.iter_mut().find(|r| r.id == trimmed) {
                if *disable {
                    rule.enabled = false;
                }
                rule.triggered_at_ms = Some(*ts);
            }
        }
    }

    pub fn persist_price_alert_rules_triggered_to_storage(
        &self,
        updates: &[(String, bool, i64)],
    ) -> Result<(), String> {
        let _op_guard = self
            .price_alert_rules_op_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.persist_price_alert_rules_triggered_to_storage_locked(updates)
    }

    fn persist_price_alert_rules_triggered_to_storage_locked(
        &self,
        updates: &[(String, bool, i64)],
    ) -> Result<(), String> {
        let mut merged_map: HashMap<String, (bool, i64)> = self
            .pending_price_rule_updates
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        for (id, disable, ts) in updates {
            let trimmed = id.trim().to_string();
            merged_map
                .entry(trimmed)
                .and_modify(|(d, prev_ts)| {
                    *d |= *disable;
                    *prev_ts = (*prev_ts).max(*ts);
                })
                .or_insert((*disable, *ts));
        }
        if merged_map.is_empty() {
            return Ok(());
        }
        let merged_vec: Vec<(String, bool, i64)> = merged_map
            .iter()
            .map(|(k, (d, ts))| (k.clone(), *d, *ts))
            .collect();
        match self
            .active_storage()
            .mark_price_alert_rules_triggered_batch(&merged_vec)
        {
            Ok(_) => {
                if let Ok(mut pending) = self.pending_price_rule_updates.lock() {
                    for k in merged_map.keys() {
                        pending.remove(k);
                    }
                }
                Ok(())
            }
            Err(err) => {
                if let Ok(mut pending) = self.pending_price_rule_updates.lock() {
                    for (k, v) in merged_map {
                        pending
                            .entry(k)
                            .and_modify(|(d, prev_ts)| {
                                *d |= v.0;
                                *prev_ts = (*prev_ts).max(v.1);
                            })
                            .or_insert(v);
                    }
                }
                eprintln!("[bcm-app] failed to persist triggered price alert rules: {err}");
                Err(format!("部分价格预警触发状态落盘失败: {err}"))
            }
        }
    }

    pub fn mark_price_alert_rules_triggered_sync(
        &self,
        updates: &[(String, bool, i64)],
    ) -> Result<(), String> {
        let _op_guard = self
            .price_alert_rules_op_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let has_pending = self
            .pending_price_rule_updates
            .lock()
            .map(|g| !g.is_empty())
            .unwrap_or(false);
        if updates.is_empty() && !has_pending {
            return Ok(());
        }
        // Update in-memory cache under a brief write lock and release it BEFORE disk I/O
        // so tick readers are never blocked across SQLite transactions.
        self.mark_price_alert_rules_triggered_in_memory(updates);
        self.persist_price_alert_rules_triggered_to_storage_locked(updates)
    }

    pub fn list_watched_traders_cached(&self) -> Vec<WatchedTraderRecord> {
        self.watched_traders_cache
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn find_watched_trader_cached(&self, portfolio_id: &str) -> Option<WatchedTraderRecord> {
        let trimmed = portfolio_id.trim();
        self.watched_traders_cache
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .find(|w| w.portfolio_id == trimmed)
            .cloned()
    }

    pub async fn purge_trader_memory_caches(&self, portfolio_id: &str) {
        let trimmed = portfolio_id.trim();
        self.latest_trader_snapshots.write().await.remove(trimmed);
        self.latest_trader_snapshot_epochs
            .write()
            .await
            .remove(trimmed);
        self.trader_snapshot_cache
            .write()
            .await
            .retain(|(pid, _), _| pid != trimmed);
        self.watched_trader_positions_cache
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .remove(trimmed);
        self.rebuild_watched_trader_symbol_contexts();
    }

    pub fn upsert_watched_trader_sync(
        &self,
        record: &WatchedTraderRecord,
    ) -> Result<Vec<WatchedTraderRecord>, String> {
        self.ensure_db_writable()?;
        let pid = record.portfolio_id.trim();
        if pid.is_empty()
            || pid.len() > 64
            || !pid
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err("带单员 Portfolio ID 格式无效，仅支持 1–64 位字母、数字、下划线或连字符".into());
        }
        let nick = record.nickname.trim();
        if nick.chars().count() > 128 || nick.chars().any(char::is_control) {
            return Err("带单员昵称过长或包含非法控制字符，请控制在 128 个字符以内".into());
        }
        let clean_avatar = validate_optional_trusted_media_url(
            record.avatar_url.as_deref(),
            "带单员头像链接",
            512,
        )?;
        let mut clean = record.clone();
        clean.portfolio_id = pid.to_string();
        clean.nickname = nick.to_string();
        clean.avatar_url = clean_avatar;
        let next = {
            let _op_guard = self
                .watched_traders_op_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            {
                let cache = self
                    .watched_traders_cache
                    .read()
                    .unwrap_or_else(|p| p.into_inner());
                let is_existing = cache.iter().any(|w| w.portfolio_id == clean.portfolio_id);
                if !is_existing && cache.len() >= MAX_WATCHED_TRADERS {
                    return Err(format!("最多可同时监控 {MAX_WATCHED_TRADERS} 位带单员"));
                }
            }
            let storage = self.active_storage();
            storage
                .upsert_watched_trader(&clean)
                .map_err(|e| e.to_string())?;
            let list = sanitize_watched_traders(
                storage
                    .list_watched_traders()
                    .map_err(|e| e.to_string())?,
            );
            let mut cache = self
                .watched_traders_cache
                .write()
                .unwrap_or_else(|p| p.into_inner());
            *cache = list.clone();
            list
        };
        self.signal_watched_traders_changed();
        Ok(next)
    }

    pub fn upsert_watched_square_creator_sync(
        &self,
        record: &WatchedSquareCreatorRecord,
    ) -> Result<Vec<WatchedSquareCreatorRecord>, String> {
        self.ensure_db_writable()?;
        let aid = record.author_id.trim();
        if aid.is_empty()
            || aid.len() > 64
            || aid.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err("作者 ID 不能为空、不可含空白字符且长度不得超过 64 个字符".into());
        }
        let author_name = record.author_name.trim();
        if author_name.is_empty()
            || author_name.chars().count() > 128
            || author_name.chars().any(char::is_control)
        {
            return Err("作者名称不能为空且长度不得超过 128 个字符".into());
        }
        let username = record.username.trim();
        if username.chars().count() > 128 || username.chars().any(char::is_control) {
            return Err("作者用户名长度不得超过 128 个字符且不可包含控制字符".into());
        }
        let clean_avatar = validate_optional_trusted_media_url(
            record.avatar_url.as_deref(),
            "作者头像链接",
            512,
        )?;
        let clean_last_seen = record
            .last_seen_post_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                if s.len() > 128 || s.chars().any(char::is_control) {
                    Err("最近已读帖子编号长度不得超过 128 个字符且不可包含控制字符".to_string())
                } else {
                    Ok(s.to_string())
                }
            })
            .transpose()?;

        let _guard = self
            .watched_square_creators_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let storage = self.active_storage();
        let existing = storage
            .list_watched_square_creators()
            .map_err(|e| e.to_string())?;
        if !existing.iter().any(|c| c.author_id == aid)
            && existing.len() >= MAX_WATCHED_SQUARE_CREATORS
        {
            return Err(format!("最多可同时订阅 {MAX_WATCHED_SQUARE_CREATORS} 位广场作者"));
        }

        let clean = WatchedSquareCreatorRecord {
            author_id: aid.to_string(),
            username: username.to_string(),
            author_name: author_name.to_string(),
            avatar_url: clean_avatar,
            alerts_enabled: record.alerts_enabled,
            phone_call_enabled: record.phone_call_enabled,
            last_seen_post_id: clean_last_seen,
            last_seen_post_ts: record.last_seen_post_ts,
            added_at_ms: record.added_at_ms,
        };
        storage
            .upsert_watched_square_creator(&clean)
            .map_err(|e| e.to_string())?;
        storage
            .list_watched_square_creators()
            .map(sanitize_watched_creators)
            .map_err(|e| e.to_string())
    }

    pub fn remove_watched_trader_sync(
        &self,
        portfolio_id: &str,
    ) -> Result<Vec<WatchedTraderRecord>, String> {
        let valid_pid = validate_non_empty_id(portfolio_id, "带单员 ID")?;
        self.ensure_db_writable()?;
        let next = {
            let _op_guard = self
                .watched_traders_op_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            self.active_storage()
                .remove_watched_trader(&valid_pid)
                .map_err(|e| e.to_string())?;
            let mut cache = self
                .watched_traders_cache
                .write()
                .unwrap_or_else(|p| p.into_inner());
            cache.retain(|w| w.portfolio_id != valid_pid);
            if let Ok(mut w) = self.latest_trader_snapshots.try_write() {
                w.remove(&valid_pid);
            }
            if let Ok(mut w) = self.latest_trader_snapshot_epochs.try_write() {
                w.remove(&valid_pid);
            }
            if let Ok(mut w) = self.trader_snapshot_cache.try_write() {
                w.retain(|(pid, _), _| pid != &valid_pid);
            }
            self.watched_trader_positions_cache
                .write()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&valid_pid);
            cache.clone()
        };
        self.signal_watched_traders_changed();
        Ok(next)
    }

    /// Removes a watched trader while holding the per-trader inflight lock so concurrent
    /// poller/snapshot fetches cannot resurrect memory caches or orphan DB rows.
    pub async fn remove_watched_trader_and_purge(
        self: &Arc<Self>,
        portfolio_id: &str,
    ) -> Result<Vec<WatchedTraderRecord>, String> {
        let valid_pid = validate_non_empty_id(portfolio_id, "带单员 ID")?;
        let pid_lock = acquire_inflight_lock(&self.trader_snapshot_inflight, valid_pid.clone()).await;
        let _permit = pid_lock.lock().await;
        let storage_state = Arc::clone(self);
        let pid_for_sync = valid_pid.clone();
        let res = tokio::task::spawn_blocking(move || {
            storage_state.remove_watched_trader_sync(&pid_for_sync)
        })
        .await
        .map_err(|e| format!("移除监控带单员任务异常: {e}"))??;
        self.purge_trader_memory_caches(&valid_pid).await;
        Ok(res)
    }

    pub fn begin_proxy_probe_token(&self) -> CancellationToken {
        let token = self.shutdown.child_token();
        let mut guard = self
            .proxy_probe_cancel
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(prev) = guard.take() {
            prev.cancel();
        }
        *guard = Some(token.clone());
        token
    }

    pub fn cancel_background_proxy_probe(&self) {
        let mut guard = self
            .proxy_probe_cancel
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(prev) = guard.take() {
            prev.cancel();
        }
    }

    pub async fn apply_and_save_settings(
        &self,
        settings: AppSettings,
    ) -> Result<Option<(Arc<EndpointPool>, Arc<EndpointPool>)>, String> {
        let _save_guard = self.save_settings_lock.lock().await;
        Ok(self
            .apply_and_save_settings_locked(settings)
            .await?
            .2
            .map(|(fapi, bapi, _)| (fapi, bapi)))
    }

    pub fn redact_settings_for_frontend(settings: &AppSettings) -> AppSettings {
        let mut out = settings.clone();
        if let ProxyMode::CustomProxy { ref mut url } = out.proxy_mode {
            *url = bcm_core::redact_url_userinfo(url);
        }
        out
    }

    fn preserve_redacted_custom_proxy(
        mut incoming: AppSettings,
        current_proxy: Option<&ProxyMode>,
    ) -> AppSettings {
        if let (
            ProxyMode::CustomProxy { ref mut url },
            Some(ProxyMode::CustomProxy { url: prev_url }),
        ) = (&mut incoming.proxy_mode, current_proxy)
        {
            if bcm_core::url_has_redacted_userinfo(url)
                && url.trim() == bcm_core::redact_url_userinfo(prev_url)
            {
                *url = prev_url.clone();
            }
        }
        incoming
    }

    pub async fn save_settings_with_host_effects(
        &self,
        settings: AppSettings,
        app: &AppHandle,
    ) -> Result<(), String> {
        let _save_guard = self.save_settings_lock.lock().await;
        let (popup_enabled, settings_for_emit, maybe_probe) =
            self.apply_and_save_settings_locked(settings).await?;
        spawn_settings_probe_task(maybe_probe);
        let _ = app.emit("settings-updated", &settings_for_emit);
        if self.feishu_alarm.is_active()
            && !self.feishu_alarm.is_manual_test()
            && (!settings_for_emit.feishu_enabled
                || !settings_for_emit.is_feishu_continuous_alarm_enabled())
        {
            let _ = self.stop_feishu_alarm_inner(Some(app));
        }
        if !popup_enabled && !self.feishu_alarm.is_active() {
            let _ = self.clear_overlay_alerts_and_bump();
            let _ = app.emit_to("alert-overlay", "alert-overlay-sync", Vec::<AlertEvent>::new());
            #[cfg(desktop)]
            if let Some(overlay) = app.get_webview_window("alert-overlay") {
                let _ = overlay.hide();
            }
        }
        Ok(())
    }

    async fn apply_and_save_settings_locked(
        &self,
        settings: AppSettings,
    ) -> Result<
        (
            bool,
            AppSettings,
            Option<(Arc<EndpointPool>, Arc<EndpointPool>, CancellationToken)>,
        ),
        String,
    > {
        self.apply_and_save_settings_locked_inner(settings, false)
            .await
    }

    async fn apply_and_save_settings_locked_inner(
        &self,
        settings: AppSettings,
        force_unlock_corrupt: bool,
    ) -> Result<
        (
            bool,
            AppSettings,
            Option<(Arc<EndpointPool>, Arc<EndpointPool>, CancellationToken)>,
        ),
        String,
    > {
        self.ensure_db_writable()?;
        validate_settings_bounds(&settings)?;
        if !force_unlock_corrupt && self.settings_persistence_locked.load(Ordering::SeqCst) {
            return Err("启动读取基础配置时发生数据库异常，已锁定磁盘写回以保护原配置".into());
        }
        let prev_proxy = self.get_settings_sync().map(|s| s.proxy_mode).ok();
        let settings = if force_unlock_corrupt {
            settings
        } else {
            Self::preserve_redacted_custom_proxy(settings, prev_proxy.as_ref())
        };
        if !force_unlock_corrupt
            && self.custom_proxy_secret_locked.load(Ordering::SeqCst)
            && matches!(
                settings.proxy_mode,
                ProxyMode::CustomProxy { ref url } if bcm_core::url_has_redacted_userinfo(url)
            )
        {
            return Err(
                "自定义代理凭据解密失败，已锁定保护原加密配置；请在「免梯网络」重新填写完整代理地址或切换网络模式"
                    .into(),
            );
        }
        let popup_enabled = settings.popup_enabled;
        let settings_for_emit = Self::redact_settings_for_frontend(&settings);
        let proxy_changed = prev_proxy.as_ref() != Some(&settings.proxy_mode);

        let storage = self.active_storage();
        let cooldowns = self.egress_cooldowns.clone();
        let settings_for_io = settings.clone();
        let op_lock = self.settings_op_lock.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            let built = if proxy_changed {
                let new_pool = Arc::new(Self::build_fapi_pool(
                    settings_for_io.proxy_mode.clone(),
                    cooldowns.clone(),
                )?);
                let new_bapi = Arc::new(Self::build_bapi_pool(
                    settings_for_io.proxy_mode.clone(),
                    cooldowns,
                )?);
                let cg_prepared = DerivativesHttpPool::build_cg_client_for(&settings_for_io.proxy_mode);
                Some((new_pool, new_bapi, cg_prepared))
            } else {
                bcm_binance::validate_proxy_mode(&settings_for_io.proxy_mode)
                    .map_err(|e| e.to_string())?;
                None
            };
            let _op_guard = op_lock.lock().unwrap_or_else(|p| p.into_inner());
            storage
                .save_settings(&settings_for_io)
                .map_err(|e| e.to_string())?;
            Ok::<_, String>(built)
        })
        .await
        .map_err(|e| format!("保存配置任务异常: {e}"))??;

        {
            let mut cache = self
                .settings_cache
                .write()
                .unwrap_or_else(|p| p.into_inner());
            *cache = settings.clone();
        }
        self.custom_proxy_secret_locked.store(false, Ordering::SeqCst);
        if force_unlock_corrupt {
            self.settings_persistence_locked
                .store(false, Ordering::SeqCst);
        }
        if let Ok(mut w) = self.startup_warnings.write() {
            w.retain(|msg| {
                !Self::is_custom_proxy_startup_warning(msg)
                    && !(force_unlock_corrupt && msg.contains("启动读取基础配置失败"))
            });
        }

        if let Some((new_pool, new_bapi, (cg_sig, cg_client))) = prepared {
            self.apply_proxy_pools(
                settings.proxy_mode.clone(),
                new_pool.clone(),
                new_bapi.clone(),
                |pool, proxy| {
                    pool.apply_prepared_proxy(proxy, cg_sig, cg_client);
                },
            )
            .await;
            let probe_cancel = self.begin_proxy_probe_token();
            Ok((
                popup_enabled,
                settings_for_emit,
                Some((new_pool, new_bapi, probe_cancel)),
            ))
        } else {
            self.refresh_runtime_system_proxy_pools(settings.proxy_mode)
                .await;
            Ok((popup_enabled, settings_for_emit, None))
        }
    }

    fn validate_secret_entry(key: &str, value: &str) -> Result<Option<String>, String> {
        if !ALLOWED_SECRET_KEYS.contains(&key) {
            return Err(format!("不支持的密钥配置项：{key}"));
        }
        let trimmed = value.trim();
        if trimmed.len() > 2048 {
            return Err("密钥或配置链接长度超出 2048 字符上限".into());
        }
        if trimmed.is_empty() {
            return Ok(None);
        }
        if trimmed.chars().any(char::is_control) {
            return Err("密钥或凭据不得包含换行或控制字符".into());
        }
        if key == "feishu_webhook" {
            if trimmed.chars().count() > 2048 {
                return Err("飞书 Webhook 地址长度不得超过 2048 个字符".into());
            }
            bcm_notify::channels::validate_feishu_webhook_url(trimmed)
                .map_err(|e| e.to_string())?;
        } else if key == "ntfy_topic_url" {
            if trimmed.chars().count() > 2048 {
                return Err("ntfy 频道地址长度不得超过 2048 个字符".into());
            }
            bcm_notify::channels::validate_ntfy_topic_url(trimmed).map_err(|e| e.to_string())?;
        } else {
            if trimmed.chars().any(char::is_whitespace) {
                return Err("密钥或令牌内部不得包含空白字符".into());
            }
            if trimmed.chars().count() > 512 {
                return Err("密钥或令牌长度不得超过 512 个字符".into());
            }
        }
        Ok(Some(trimmed.to_string()))
    }

    pub fn save_secret_sync(&self, key: &str, value: &str) -> Result<(), String> {
        self.ensure_db_writable()?;
        let normalized = Self::validate_secret_entry(key, value)?;
        let storage = self.active_storage();
        let res = match normalized {
            None => storage.delete_secret(key).map_err(|e| e.to_string()),
            Some(trimmed) => storage.set_secret(key, &trimmed).map_err(|e| e.to_string()),
        };
        if res.is_ok() && key == "coinglass_api_key" {
            self.invalidate_coinglass_api_key_cache();
        }
        if res.is_ok() && key == "feishu_webhook" {
            self.refresh_feishu_webhook_configured_cache();
        }
        res
    }

    pub fn save_secrets_batch_sync(&self, entries: &[(String, String)]) -> Result<(), String> {
        self.ensure_db_writable()?;
        if entries.is_empty() {
            return Ok(());
        }
        let mut validated: Vec<(&str, String)> = Vec::with_capacity(entries.len());
        for (key, value) in entries {
            let trimmed = Self::validate_secret_entry(key, value)?.unwrap_or_default();
            validated.push((key.as_str(), trimmed));
        }
        let has_cg = validated.iter().any(|(k, _)| *k == "coinglass_api_key");
        let has_feishu = validated.iter().any(|(k, _)| *k == "feishu_webhook");
        let pairs: Vec<(&str, &str)> = validated
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .collect();
        let res = self
            .active_storage()
            .set_secrets_batch(&pairs)
            .map_err(|e| e.to_string());
        if res.is_ok() && has_cg {
            self.invalidate_coinglass_api_key_cache();
        }
        if res.is_ok() && has_feishu {
            self.refresh_feishu_webhook_configured_cache();
        }
        res
    }

    fn read_secret_checked(
        &self,
        key: &str,
        decrypt_errors: &mut Vec<(String, String)>,
    ) -> Option<zeroize::Zeroizing<String>> {
        read_secret_checked_from_storage(&self.active_storage(), key, decrypt_errors)
    }

    pub fn load_channel_secrets_with_errors(
        &self,
    ) -> Result<(ChannelSecrets, Vec<(String, String)>), String> {
        load_channel_secrets_with_errors_from_storage(&self.active_storage())
    }

    pub fn load_channel_secrets_sync(&self) -> Result<ChannelSecrets, String> {
        let (secrets, _) = self.load_channel_secrets_with_errors()?;
        Ok(secrets)
    }

    pub fn get_secret_status_sync(&self) -> Result<SecretStatus, String> {
        let (secrets, mut decrypt_errors) = self.load_channel_secrets_with_errors()?;
        let mask_opt = |key: &str, opt: Option<&str>, errs: &[(String, String)]| -> (bool, String) {
            if errs.iter().any(|(k, _)| k == key) {
                return (false, DECRYPT_FAILED_MASK.to_string());
            }
            match opt {
                Some(raw) if !raw.trim().is_empty() => (true, redact_secret(raw)),
                _ => (false, "<empty>".to_string()),
            }
        };
        let (has_feishu_webhook, feishu_webhook_masked) = mask_opt(
            "feishu_webhook",
            secrets.feishu_webhook_url.as_deref().map(String::as_str),
            &decrypt_errors,
        );
        let (has_pushplus_token, pushplus_token_masked) = mask_opt(
            "pushplus_token",
            secrets.pushplus_token.as_deref().map(String::as_str),
            &decrypt_errors,
        );
        let (has_wxpusher_app_token, wxpusher_app_token_masked) = mask_opt(
            "wxpusher_app_token",
            secrets.wxpusher_app_token.as_deref().map(String::as_str),
            &decrypt_errors,
        );
        let (has_wxpusher_uid, wxpusher_uid_masked) = mask_opt(
            "wxpusher_uid",
            secrets.wxpusher_uid.as_deref().map(String::as_str),
            &decrypt_errors,
        );
        let (has_miaotixing_id, miaotixing_id_masked) = mask_opt(
            "miaotixing_id",
            secrets.miaotixing_id.as_deref().map(String::as_str),
            &decrypt_errors,
        );
        let (has_ntfy_topic_url, ntfy_topic_url_masked) = mask_opt(
            "ntfy_topic_url",
            secrets.ntfy_topic_url.as_deref().map(String::as_str),
            &decrypt_errors,
        );
        let mut mask_key = |k: &str| -> (bool, String) {
            let val = self.read_secret_checked(k, &mut decrypt_errors);
            mask_opt(k, val.as_deref().map(String::as_str), &decrypt_errors)
        };
        let (has_coinglass_api_key, coinglass_api_key_masked) = mask_key("coinglass_api_key");
        let (has_binance_readonly_api_key, binance_readonly_api_key_masked) =
            mask_key("binance_readonly_api_key");
        let (has_binance_readonly_api_secret, binance_readonly_api_secret_masked) =
            mask_key("binance_readonly_api_secret");
        let (has_binance_testnet_api_key, binance_testnet_api_key_masked) =
            mask_key("binance_testnet_api_key");
        let (has_binance_testnet_api_secret, binance_testnet_api_secret_masked) =
            mask_key("binance_testnet_api_secret");
        let (has_ai_filter_api_key, ai_filter_api_key_masked) = mask_key("ai_filter_api_key");
        let _ = self.read_secret_checked("custom_proxy_url", &mut decrypt_errors);
        let mut failed_keys: Vec<String> = decrypt_errors.into_iter().map(|(k, _)| k).collect();
        if self.custom_proxy_secret_locked.load(Ordering::SeqCst)
            && !failed_keys.iter().any(|k| k == "custom_proxy_url")
        {
            failed_keys.push("custom_proxy_url".to_string());
        }

        Ok(SecretStatus {
            has_feishu_webhook,
            has_pushplus_token,
            has_wxpusher_app_token,
            has_wxpusher_uid,
            has_miaotixing_id,
            has_ntfy_topic_url: Some(has_ntfy_topic_url),
            has_coinglass_api_key,
            has_binance_readonly_api_key,
            has_binance_readonly_api_secret,
            has_binance_testnet_api_key,
            has_binance_testnet_api_secret,
            has_ai_filter_api_key,
            feishu_webhook_masked,
            pushplus_token_masked,
            wxpusher_app_token_masked,
            wxpusher_uid_masked,
            miaotixing_id_masked,
            ntfy_topic_url_masked: Some(ntfy_topic_url_masked),
            coinglass_api_key_masked,
            binance_readonly_api_key_masked,
            binance_readonly_api_secret_masked,
            binance_testnet_api_key_masked,
            binance_testnet_api_secret_masked,
            ai_filter_api_key_masked,
            secret_storage_backend: self
                .secret_storage_backend
                .read()
                .map(|b| b.clone())
                .unwrap_or_else(|_| secret_storage_backend_name().to_string()),
            undecryptable_keys: (!failed_keys.is_empty()).then_some(failed_keys),
        })
    }

    pub fn list_alerts_sync(&self, limit: usize) -> Result<Vec<StoredAlertRecord>, String> {
        self.active_storage()
            .list_alerts(limit.clamp(1, 200))
            .map_err(|e| e.to_string())
    }

    pub async fn snapshot_all_endpoint_health(&self) -> Vec<EndpointHealth> {
        let fapi_pool = self.endpoint_pool.read().await.clone();
        let bapi_pool = self.bapi_pool.read().await.clone();
        let (fapi, bapi) = tokio::join!(fapi_pool.snapshot_health(), bapi_pool.snapshot_health());
        Self::merge_endpoint_health(fapi, bapi)
    }

    async fn refresh_runtime_system_proxy_pools(&self, proxy_mode: ProxyMode) {
        if matches!(proxy_mode, ProxyMode::CustomProxy { .. }) {
            return;
        }
        let fapi_pool = self.endpoint_pool.read().await.clone();
        let bapi_pool = self.bapi_pool.read().await.clone();
        let (latest_sig, fapi_refreshed, bapi_refreshed) = tokio::task::spawn_blocking(move || {
            let latest_sig = bcm_binance::current_system_proxy_signature();
            let fapi_refreshed = fapi_pool.refresh_system_proxy_if_changed();
            let bapi_refreshed = bapi_pool.refresh_system_proxy_if_changed();
            (latest_sig, fapi_refreshed, bapi_refreshed)
        })
        .await
        .unwrap_or((None, false, false));

        let cg_needs_refresh = {
            let cg_guard = self.derivatives_http_pool.read().await;
            !cg_guard.matches_proxy_mode_and_sig(&proxy_mode, latest_sig.as_deref())
        };
        let cg_prepared = if cg_needs_refresh {
            let proxy_for_blocking = proxy_mode.clone();
            tokio::task::spawn_blocking(move || {
                DerivativesHttpPool::build_cg_client_for(&proxy_for_blocking)
            })
            .await
            .ok()
        } else {
            None
        };

        let state_sig_changed = {
            let mut guard = self
                .last_system_proxy_sig
                .write()
                .unwrap_or_else(|p| p.into_inner());
            if *guard != latest_sig {
                *guard = latest_sig.clone();
                true
            } else {
                false
            }
        };
        let cg_refreshed = if let Some((cg_sig, cg_client)) = cg_prepared {
            let mut cg_guard = self.derivatives_http_pool.write().await;
            cg_guard.apply_prepared_proxy(&proxy_mode, cg_sig, cg_client)
        } else {
            false
        };
        let notify_bus = self.notify_bus.clone();
        let proxy_for_notify = proxy_mode.clone();
        let notify_refreshed = tokio::task::spawn_blocking(move || {
            notify_bus.sync_proxy(&proxy_for_notify, latest_sig)
        })
        .await
        .unwrap_or(false);
        if state_sig_changed || fapi_refreshed || bapi_refreshed || cg_refreshed || notify_refreshed {
            self.prefer_system_updater.store(false, Ordering::SeqCst);
            bcm_binance::reset_ws_prefer_fallback_proxy();
            self.bump_network_epoch_and_clear_caches().await;
            self.restart_ws_stream_async(proxy_mode).await;
        }
    }

    pub async fn sync_system_proxy_if_changed(&self) {
        let initial_mode = self
            .get_settings_sync()
            .map(|s| s.proxy_mode)
            .unwrap_or_default();
        if matches!(initial_mode, ProxyMode::CustomProxy { .. }) {
            return;
        }
        let latest_sig = tokio::task::spawn_blocking(bcm_binance::current_system_proxy_signature)
            .await
            .ok()
            .flatten();
        let changed = {
            let guard = self
                .last_system_proxy_sig
                .read()
                .unwrap_or_else(|p| p.into_inner());
            *guard != latest_sig
        };
        if changed {
            let _save_guard = self.save_settings_lock.lock().await;
            let current_mode = self
                .get_settings_sync()
                .map(|s| s.proxy_mode)
                .unwrap_or_default();
            if matches!(current_mode, ProxyMode::CustomProxy { .. }) {
                return;
            }
            self.refresh_runtime_system_proxy_pools(current_mode).await;
        }
    }

    pub(crate) fn apply_android_system_proxy_info(
        info: tauri_plugin_bcm_android::AndroidSystemProxyInfo,
    ) {
        bcm_binance::set_android_system_proxy(Some(bcm_binance::AndroidSystemProxySnapshot {
            https_proxy: info.https_proxy,
            http_proxy: info.http_proxy,
            all_proxy: info.all_proxy,
            pac_url: info.pac_url,
            bypass_rules: info.bypass_rules,
        }));
    }

    pub async fn sync_android_system_proxy(&self, app: Option<&AppHandle>) {
        #[cfg(target_os = "android")]
        {
            use tauri_plugin_bcm_android::BcmAndroidExt;
            let app_opt = app.cloned().or_else(|| {
                self.futures_app_handle
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
            });
            if let Some(handle) = app_opt {
                if let Ok(info) = handle.bcm_android().get_system_proxy().await {
                    Self::apply_android_system_proxy_info(info);
                }
            }
        }
        #[cfg(not(target_os = "android"))]
        let _ = app;
    }

    pub async fn handle_android_network_change(&self) {
        self.sync_android_system_proxy(None).await;
        let _save_guard = self.save_settings_lock.lock().await;
        let proxy_mode = self
            .get_settings_sync()
            .map(|s| s.proxy_mode)
            .unwrap_or_default();
        let cooldowns = self.egress_cooldowns.clone();
        let proxy_for_build = proxy_mode.clone();
        if let Ok(Ok((new_pool, new_bapi, cg_prepared))) = tokio::task::spawn_blocking(move || {
            let fapi = Arc::new(Self::build_fapi_pool(
                proxy_for_build.clone(),
                cooldowns.clone(),
            )?);
            let bapi = Arc::new(Self::build_bapi_pool(proxy_for_build.clone(), cooldowns)?);
            let cg = DerivativesHttpPool::build_cg_client_for(&proxy_for_build);
            Ok::<_, String>((fapi, bapi, cg))
        })
        .await
        {
            self.apply_proxy_pools(proxy_mode, new_pool, new_bapi, |pool, proxy| {
                pool.apply_prepared_proxy(proxy, cg_prepared.0, cg_prepared.1);
            })
            .await;
        } else {
            self.prefer_system_updater.store(false, Ordering::SeqCst);
            bcm_binance::reset_ws_prefer_fallback_proxy();
            self.bump_network_epoch_and_clear_caches().await;
            self.restart_ws_stream_async(proxy_mode).await;
        }
    }

    pub async fn sync_android_foreground_status(&self, app: Option<&AppHandle>) {
        if let Some(handle) = app {
            #[cfg(target_os = "android")]
            {
                use tauri_plugin_bcm_android::BcmAndroidExt;
                if let Ok(st) = handle.bcm_android().get_status().await {
                    if !st.foreground_service_active
                        && matches!(
                            st.last_stop_reason.as_deref(),
                            Some("user_stopped" | "timeout_data_sync_6h" | "orphan_restart_aborted")
                        )
                    {
                        if let Ok(updated) =
                            self.persist_mobile_background_service_setting(false).await
                        {
                            let _ = handle.emit(
                                "settings-updated",
                                Self::redact_settings_for_frontend(&updated),
                            );
                        }
                    }
                    let _ = handle.emit("mobile-monitoring-status", &st);
                }
            }
            #[cfg(not(target_os = "android"))]
            let _ = handle;
        }
    }

    pub async fn handle_android_resume(&self, app: Option<&AppHandle>) -> bool {
        if self.shutdown.is_cancelled() {
            return false;
        }
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let reconnected = if self.should_reconnect_ws_on_resume(now_ms) {
            let proxy_mode = self
                .get_settings_sync()
                .map(|s| s.proxy_mode)
                .unwrap_or_default();
            self.restart_ws_stream_async(proxy_mode).await;
            true
        } else {
            false
        };
        self.sync_android_foreground_status(app).await;
        reconnected
    }

    pub async fn handle_android_native_events(
        &self,
        app: Option<&AppHandle>,
        events: Vec<tauri_plugin_bcm_android::AndroidNativeEvent>,
    ) {
        let mut need_network_rebuild = false;
        let mut need_resume_sync = false;
        for ev in events {
            match ev.event_type.as_str() {
                "serviceStopped" | "serviceTimeout" => {
                    let is_timeout = ev.event_type == "serviceTimeout"
                        || ev.reason.as_deref() == Some("timeout_data_sync_6h");
                    match self.persist_mobile_background_service_setting(false).await {
                        Ok(updated) => {
                            if let Some(handle) = app {
                                let _ = handle.emit(
                                    "settings-updated",
                                    Self::redact_settings_for_frontend(&updated),
                                );
                            }
                        }
                        Err(err) => {
                            eprintln!(
                                "[bcm-app] failed to sync android_bg_keepalive_enabled=false after {}: {err}",
                                ev.event_type
                            );
                        }
                    }
                    if is_timeout {
                        self.record_startup_warning(
                            "受 Android 15+ dataSync 前台服务每 24 小时 6 小时系统限制，安卓后台保活已自动暂停；请重新开启监控或配置 ntfy/微信强提醒",
                        );
                    }
                    if let Some(handle) = app {
                        #[cfg(target_os = "android")]
                        {
                            use tauri_plugin_bcm_android::BcmAndroidExt;
                            if let Ok(st) = handle.bcm_android().get_status().await {
                                let _ = handle.emit("mobile-monitoring-status", &st);
                            }
                        }
                        #[cfg(not(target_os = "android"))]
                        let _ = handle;
                    }
                }
                "networkChanged" => {
                    if let Some(sp) = ev.system_proxy {
                        Self::apply_android_system_proxy_info(sp);
                    }
                    need_network_rebuild = true;
                }
                "appResumed" => {
                    need_resume_sync = true;
                }
                "appPaused" => {}
                _ => {}
            }
        }
        if need_network_rebuild {
            self.handle_android_network_change().await;
            if need_resume_sync {
                self.sync_android_foreground_status(app).await;
            }
        } else if need_resume_sync {
            self.sync_android_system_proxy(app).await;
            let _ = self.handle_android_resume(app).await;
        }
    }

    pub async fn probe_all_endpoints(&self) -> Vec<EndpointHealth> {
        self.sync_android_system_proxy(None).await;
        let (fapi_pool, bapi_pool) = {
            let _save_guard = self.save_settings_lock.lock().await;
            self.cancel_background_proxy_probe();
            let proxy_mode = self
                .get_settings_sync()
                .map(|s| s.proxy_mode)
                .unwrap_or_default();
            self.refresh_runtime_system_proxy_pools(proxy_mode).await;
            (
                self.endpoint_pool.read().await.clone(),
                self.bapi_pool.read().await.clone(),
            )
        };
        let (fapi, bapi) = tokio::join!(
            fapi_pool.probe_all(FAPI_HEALTH_PATH),
            bapi_pool.probe_all(BAPI_HEALTH_PATH)
        );
        Self::merge_endpoint_health(fapi, bapi)
    }

    fn merge_endpoint_health(
        mut primary: Vec<EndpointHealth>,
        bapi: Vec<EndpointHealth>,
    ) -> Vec<EndpointHealth> {
        for bh in bapi {
            if let Some(existing) = primary.iter_mut().find(|p| p.base_url == bh.base_url) {
                if (!existing.healthy && bh.healthy)
                    || (existing.latency_ms.is_none() && bh.latency_ms.is_some())
                {
                    *existing = bh;
                }
            } else {
                primary.push(bh);
            }
        }
        primary
    }

    fn schedule_alert_overflow_flush(self: &Arc<Self>, priority: bool) {
        let state_bg = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            tokio::select! {
                _ = state_bg.shutdown.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
            }
            let summary_opt = {
                let fallback_now = state_bg.futures_server_clock.server_now_ms();
                let lock = if priority {
                    &state_bg.alert_priority_overflow_state
                } else {
                    &state_bg.alert_overflow_state
                };
                let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                guard.take_summary_event(fallback_now)
            };
            if let Some(summary_ev) = summary_opt {
                let sem = if priority {
                    &state_bg.alert_dispatch_priority_sem
                } else {
                    &state_bg.alert_dispatch_sem
                };
                let Ok(_exec_permit) = sem.acquire().await else {
                    return;
                };
                if let Err(err) = state_bg.dispatch_and_record_alert_with_alarm(&summary_ev).await {
                    eprintln!("[bcm-app] overflow summary dispatch failed: {err}");
                }
            }
        });
    }

    fn schedule_text_burst_flush(self: &Arc<Self>, delay_secs: u64) {
        if self.is_sandbox()
            || self
                .text_burst_flush_scheduled
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            return;
        }
        let state_bg = Arc::clone(self);
        let mut wait = Duration::from_secs(delay_secs.saturating_add(1).min(3_605));
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::select! {
                    _ = state_bg.shutdown.cancelled() => {
                        state_bg.text_burst_flush_scheduled.store(false, Ordering::SeqCst);
                        return;
                    }
                    _ = tokio::time::sleep(wait) => {}
                }
                let cooldown_secs = state_bg
                    .get_settings_sync()
                    .map(|s| s.effective_text_cooldown_secs())
                    .unwrap_or(30);
                let now_ms = state_bg.futures_server_clock.server_now_ms();
                match state_bg
                    .notify_bus
                    .take_pending_text_summary_event_if_due(now_ms, cooldown_secs)
                {
                    Err(remaining) => {
                        wait = remaining
                            .saturating_add(Duration::from_millis(50))
                            .min(Duration::from_secs(3_605));
                    }
                    Ok(Some(summary_ev)) => {
                        state_bg
                            .text_burst_flush_scheduled
                            .store(false, Ordering::SeqCst);
                        if let Ok(_exec_permit) = state_bg.alert_dispatch_sem.acquire().await {
                            if let Err(err) = state_bg.dispatch_and_record_alert(&summary_ev).await
                            {
                                eprintln!(
                                    "[bcm-app] text burst trailing summary dispatch failed: {err}"
                                );
                            }
                        }
                        if state_bg.notify_bus.has_pending_text_summary() && cooldown_secs > 0 {
                            state_bg.schedule_text_burst_flush(cooldown_secs);
                        }
                        break;
                    }
                    Ok(None) => {
                        state_bg
                            .text_burst_flush_scheduled
                            .store(false, Ordering::SeqCst);
                        break;
                    }
                }
            }
        });
    }

    fn ensure_alert_persist_worker_started(self: &Arc<Self>) {
        let rx_opt = self
            .alert_persist_rx
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        let Some(mut rx) = rx_opt else {
            return;
        };
        let state_bg = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            const MAX_DRAIN_BATCH: usize = 64;
            loop {
                let first = tokio::select! {
                    biased;
                    _ = state_bg.shutdown.cancelled() => {
                        loop {
                            let mut tail = Vec::new();
                            while tail.len() < MAX_DRAIN_BATCH {
                                match rx.try_recv() {
                                    Ok(ev) => tail.push(ev),
                                    Err(_) => break,
                                }
                            }
                            if tail.is_empty() {
                                break;
                            }
                            let storage = state_bg.active_storage();
                            let _ = tokio::task::spawn_blocking(move || {
                                storage.append_alerts_ignore_batch(&tail)
                            })
                            .await;
                        }
                        break;
                    }
                    msg = rx.recv() => match msg {
                        Some(ev) => ev,
                        None => break,
                    }
                };
                let mut batch = Vec::with_capacity(MAX_DRAIN_BATCH);
                batch.push(first);
                while batch.len() < MAX_DRAIN_BATCH {
                    match rx.try_recv() {
                        Ok(ev) => batch.push(ev),
                        Err(_) => break,
                    }
                }
                let storage = state_bg.active_storage();
                let res = tokio::task::spawn_blocking(move || {
                    storage.append_alerts_ignore_batch(&batch)
                })
                .await;
                match res {
                    Ok(Ok(())) => {}
                    Ok(Err(err)) => {
                        eprintln!("[bcm-app] alert batch sqlite persist failed: {err}");
                    }
                    Err(join_err) => {
                        eprintln!("[bcm-app] alert batch sqlite persist panicked: {join_err}");
                    }
                }
            }
        });
    }

    pub(crate) fn record_degraded_drop_warning(&self, msg: &str) {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        if should_run_periodic_prune(&self.alert_drop_warned_at_ms, now_ms, 60_000) {
            self.record_startup_warning(msg);
        }
    }

    pub(crate) fn enqueue_alert_log_persist(self: &Arc<Self>, event: AlertEvent) {
        self.ensure_alert_persist_worker_started();
        if let Err(err) = self.alert_persist_tx.try_send(event) {
            self.alert_persist_dropped_count
                .fetch_add(1, Ordering::Relaxed);
            eprintln!("[bcm-app] alert sqlite persist queue full/closed, dropped local alert log: {err}");
            self.record_degraded_drop_warning(
                "极端行情告警写入队列达到上限，部分普通历史记录已降级合并；请检查本机磁盘 I/O 或稍后查看摘要",
            );
        }
    }

    pub fn spawn_alert_dispatch(self: &Arc<Self>, event: AlertEvent) {
        // Persist to local SQLite immediately on a dedicated writer queue so slow/blocked
        // outbound webhooks or saturated dispatch queues never drop local alert history.
        self.enqueue_alert_log_persist(event.clone());

        if event.is_high_priority_user_alert() {
            let Ok(queue_permit) = self
                .alert_dispatch_priority_queue_sem
                .clone()
                .try_acquire_owned()
            else {
                self.alert_dispatch_dropped_count
                    .fetch_add(1, Ordering::Relaxed);
                eprintln!("[bcm-app] priority alert dispatch queue saturated (>64), coalescing overflow");
                let should_spawn = self
                    .alert_priority_overflow_state
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .record(&event);
                if should_spawn {
                    self.schedule_alert_overflow_flush(true);
                }
                return;
            };
            let state_bg = Arc::clone(self);
            tauri::async_runtime::spawn(async move {
                let _queue_guard = queue_permit;
                let Ok(_exec_permit) = state_bg.alert_dispatch_priority_sem.acquire().await else {
                    return;
                };
                if let Err(err) = state_bg.dispatch_and_record_alert_with_alarm(&event).await {
                    eprintln!(
                        "[bcm-app] priority dispatch_and_record_alert failed (id={}, category={:?}): {err}",
                        event.id, event.category
                    );
                }
            });
            return;
        }

        let Ok(queue_permit) = self.alert_dispatch_queue_sem.clone().try_acquire_owned() else {
            self.alert_dispatch_dropped_count
                .fetch_add(1, Ordering::Relaxed);
            eprintln!("[bcm-app] alert dispatch queue saturated (>64), coalescing into overflow summary");
            self.record_degraded_drop_warning(
                "极端行情外发告警队列已饱和，超限通知已自动合并为拥堵摘要，全部完整明细已保留在本地告警历史",
            );
            let should_spawn = self
                .alert_overflow_state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .record(&event);
            if should_spawn {
                self.schedule_alert_overflow_flush(false);
            }
            return;
        };
        let state_bg = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let _queue_guard = queue_permit;
            let Ok(_exec_permit) = state_bg.alert_dispatch_sem.acquire().await else {
                return;
            };
            if let Err(err) = state_bg.dispatch_and_record_alert_with_alarm(&event).await {
                eprintln!(
                    "[bcm-app] dispatch_and_record_alert failed (id={}, category={:?}): {err}",
                    event.id, event.category
                );
            }
            if state_bg.notify_bus.has_pending_text_summary() {
                let delay = state_bg
                    .get_settings_sync()
                    .map(|s| s.effective_text_cooldown_secs())
                    .unwrap_or(30);
                if delay > 0 {
                    state_bg.schedule_text_burst_flush(delay);
                }
            }
        });
    }

    pub async fn dispatch_and_record_alert_with_alarm(
        self: &Arc<Self>,
        event: &AlertEvent,
    ) -> Result<DispatchOutcome, String> {
        let mut started_feishu_alarm = false;
        if !self.is_sandbox() && self.will_trigger_feishu_alarm(event) {
            let interval_secs = self
                .get_settings_sync()
                .map(|s| s.effective_feishu_alarm_interval_secs())
                .unwrap_or(15);
            match self
                .feishu_alarm
                .start_or_update(self, event.clone(), interval_secs, false)
                .await
            {
                Ok(_) => {
                    started_feishu_alarm = true;
                }
                Err(err) => {
                    eprintln!("[bcm-app] failed to start feishu continuous alarm: {err}");
                    self.refresh_feishu_webhook_configured_cache();
                    let popup_enabled = self
                        .get_settings_sync()
                        .map(|s| s.popup_enabled)
                        .unwrap_or(false);
                    if !popup_enabled && !self.feishu_alarm.is_active() {
                        let _ = self.stop_feishu_alarm_with_error(
                            self.main_app_handle_clone().as_ref(),
                            sanitize_error_for_ui(&err),
                        );
                    }
                }
            }
        }
        self.dispatch_and_record_alert_inner(event, started_feishu_alarm)
            .await
    }

    pub async fn dispatch_and_record_alert(
        &self,
        event: &AlertEvent,
    ) -> Result<DispatchOutcome, String> {
        self.dispatch_and_record_alert_inner(event, false).await
    }

    async fn dispatch_and_record_alert_inner(
        &self,
        event: &AlertEvent,
        handled_by_feishu_alarm: bool,
    ) -> Result<DispatchOutcome, String> {
        let pre_storage = self.active_storage();
        let pre_event = event.clone();
        tokio::task::spawn_blocking(move || {
            pre_storage.append_alerts_ignore_batch(std::slice::from_ref(&pre_event))
        })
        .await
        .map_err(|e| format!("预写入告警历史任务异常: {e}"))?
        .map_err(|e| e.to_string())?;

        let outcome = if self.is_sandbox() {
            DispatchOutcome::default()
        } else {
            let settings = self.get_settings_sync()?;
            let dispatch_settings = if handled_by_feishu_alarm {
                AppSettings {
                    feishu_enabled: false,
                    ..settings.clone()
                }
            } else {
                settings.clone()
            };
            let notify_bus = self.notify_bus.clone();
            let storage = self.active_storage();
            let proxy_for_sync = dispatch_settings.proxy_mode.clone();
            let (secrets, decrypt_errors) = tokio::task::spawn_blocking(move || {
                let sig = if matches!(proxy_for_sync, ProxyMode::CustomProxy { .. }) {
                    None
                } else {
                    bcm_binance::current_system_proxy_signature()
                };
                notify_bus.sync_proxy(&proxy_for_sync, sig);
                load_channel_secrets_with_errors_from_storage(&storage)
            })
            .await
            .map_err(|e| format!("读取告警通道密钥任务异常: {e}"))??;
            let mut res = self
                .notify_bus
                .dispatch(event, &dispatch_settings, &secrets)
                .await;
            for (failed_key, _err) in decrypt_errors {
                let key_label = secret_key_label_zh(&failed_key);
                let kind = match failed_key.as_str() {
                    "pushplus_token" => {
                        if settings.wechat_pushplus_enabled {
                            res.errors.retain(|(c, _)| *c != ChannelKind::WechatPushPlus);
                            res.errors.push((
                                ChannelKind::WechatPushPlus,
                                format!("已保存的{key_label}无法解密，请重新保存"),
                            ));
                        }
                        if settings.voice_phone_enabled
                            && settings.voice_phone_provider
                                == bcm_core::VoicePhoneProvider::PushPlusVoice
                        {
                            res.errors.retain(|(c, _)| *c != ChannelKind::VoicePhonePushPlus);
                            res.errors.push((
                                ChannelKind::VoicePhonePushPlus,
                                format!("已保存的{key_label}无法解密，请重新保存"),
                            ));
                        }
                        continue;
                    }
                    "feishu_webhook" if settings.feishu_enabled => Some(ChannelKind::FeishuWebhook),
                    "wxpusher_app_token" | "wxpusher_uid" if settings.wxpusher_enabled => {
                        Some(ChannelKind::WechatWxPusher)
                    }
                    "miaotixing_id"
                        if settings.voice_phone_enabled
                            && settings.voice_phone_provider
                                == bcm_core::VoicePhoneProvider::Miaotixing =>
                    {
                        Some(ChannelKind::VoicePhoneMiaotixing)
                    }
                    "ntfy_topic_url" if settings.ntfy_enabled.unwrap_or(false) => {
                        Some(ChannelKind::NtfyPush)
                    }
                    _ => None,
                };
                if let Some(ch) = kind {
                    res.errors.retain(|(c, _)| *c != ch);
                    res.errors.push((
                        ch,
                        format!("已保存的{key_label}无法解密，请重新保存"),
                    ));
                }
            }
            res
        };
        let mut delivered_names: Vec<String> = outcome
            .delivered
            .iter()
            .map(|c| c.label_zh().to_string())
            .collect();
        if handled_by_feishu_alarm {
            delivered_names.push("飞书持续闹钟".to_string());
        }
        if !delivered_names.is_empty() {
            let storage = self.active_storage();
            let event_owned = event.clone();
            tokio::task::spawn_blocking(move || {
                storage.update_alert_delivered_channels(&event_owned, &delivered_names)
            })
            .await
            .map_err(|e| format!("更新告警触达通道任务异常: {e}"))?
            .map_err(|e| e.to_string())?;
        }
        Ok(outcome)
    }

    pub async fn dispatch_and_record_demo_alert(
        &self,
    ) -> Result<(AlertEvent, DispatchOutcome), String> {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let ev = AlertEvent {
            id: format!("demo-{now_ms}"),
            category: AlertCategory::SystemTest,
            severity: AlertSeverity::CriticalPhone,
            cooldown_key: "DEMO:BTCUSDT".into(),
            title: "BTCUSDT 重点信号置顶与语音联动演示".into(),
            summary: "带单员建仓 / 短线精灵急跌触发时将置顶弹出并按配置拨打国内直呼语音电话。".into(),
            symbol: Some("BTCUSDT".into()),
            timestamp_ms: now_ms,
        };
        let outcome = self.dispatch_and_record_alert(&ev).await?;
        Ok((ev, outcome))
    }

    pub async fn run_test_channel(&self, kind: ChannelKind) -> Result<TestChannelResult, String> {
        if self.is_sandbox() {
            return Ok(TestChannelResult {
                ok: false,
                message: "试用分身已屏蔽外发通道".into(),
            });
        }
        let proxy_mode = self
            .get_settings_sync()
            .map(|s| s.proxy_mode)
            .unwrap_or_default();
        let notify_bus = self.notify_bus.clone();
        let storage = self.active_storage();
        let (secrets, decrypt_errors) = tokio::task::spawn_blocking(move || {
            let sig = if matches!(proxy_mode, ProxyMode::CustomProxy { .. }) {
                None
            } else {
                bcm_binance::current_system_proxy_signature()
            };
            notify_bus.sync_proxy(&proxy_mode, sig);
            load_channel_secrets_with_errors_from_storage(&storage)
        })
        .await
        .map_err(|e| format!("读取测试通道密钥任务异常: {e}"))??;
        let label = kind.label_zh();
        let required_keys: &[&str] = match kind {
            ChannelKind::FeishuWebhook => &["feishu_webhook"],
            ChannelKind::WechatPushPlus | ChannelKind::VoicePhonePushPlus => &["pushplus_token"],
            ChannelKind::WechatWxPusher => &["wxpusher_app_token", "wxpusher_uid"],
            ChannelKind::VoicePhoneMiaotixing => &["miaotixing_id"],
            ChannelKind::NtfyPush => &["ntfy_topic_url"],
        };
        if let Some((failed_key, _err)) = decrypt_errors
            .iter()
            .find(|(k, _)| required_keys.contains(&k.as_str()))
        {
            let key_label = secret_key_label_zh(failed_key);
            return Ok(TestChannelResult {
                ok: false,
                message: sanitize_error_for_ui(&format!(
                    "{label} 已保存的{key_label}无法解密（可能更换设备或主密钥已重建），请重新保存"
                )),
            });
        }
        match self.notify_bus.send_test(kind, &secrets).await {
            Ok(()) => Ok(TestChannelResult {
                ok: true,
                message: format!("{label} 测试消息/语音电话拨号请求已成功送达"),
            }),
            Err(err) => Ok(TestChannelResult {
                ok: false,
                message: sanitize_error_for_ui(&format!("{label} 测试未通过：{err}")),
            }),
        }
    }
}

#[cfg(any(desktop, test))]
pub(crate) const ALERT_OVERLAY_LOGICAL_WIDTH: f64 = 380.0;
#[cfg(any(desktop, test))]
pub(crate) const ALERT_OVERLAY_LOGICAL_HEIGHT: f64 = 184.0;
#[cfg(any(desktop, test))]
const ALERT_OVERLAY_MARGIN_X_LOGICAL: f64 = 20.0;
#[cfg(any(desktop, test))]
const ALERT_OVERLAY_WORK_AREA_MARGIN_Y_LOGICAL: f64 = 16.0;
#[cfg(any(desktop, test))]
const ALERT_OVERLAY_FALLBACK_MARGIN_Y_LOGICAL: f64 = 64.0;

#[cfg(any(desktop, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AlertOverlayLayout {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Compute the physical `(x, y, width, height)` layout for the desktop `#alert-overlay`
/// window inside the target monitor's area, accounting for DPI `scale_factor` and
/// negative multi-monitor origins using `i64` intermediate math.
#[cfg(any(desktop, test))]
pub(crate) fn compute_alert_overlay_position(
    area_x: i32,
    area_y: i32,
    area_width: u32,
    area_height: u32,
    scale_factor: f64,
    margin_x_logical: f64,
    margin_y_logical: f64,
) -> AlertOverlayLayout {
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    let win_w = ((ALERT_OVERLAY_LOGICAL_WIDTH * scale).round() as i64).clamp(1, i32::MAX as i64);
    let win_h = ((ALERT_OVERLAY_LOGICAL_HEIGHT * scale).round() as i64).clamp(1, i32::MAX as i64);
    let margin_x = ((margin_x_logical * scale).round() as i64).max(0);
    let margin_y = ((margin_y_logical * scale).round() as i64).max(0);

    let area_x64 = area_x as i64;
    let area_y64 = area_y as i64;
    let area_w64 = area_width as i64;
    let area_h64 = area_height as i64;

    let max_x = area_x64 + (area_w64 - win_w).max(0);
    let max_y = area_y64 + (area_h64 - win_h).max(0);

    let desired_x = area_x64 + area_w64 - win_w - margin_x;
    let desired_y = area_y64 + area_h64 - win_h - margin_y;

    let x = desired_x
        .clamp(area_x64, max_x)
        .clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    let y = desired_y
        .clamp(area_y64, max_y)
        .clamp(i32::MIN as i64, i32::MAX as i64) as i32;

    AlertOverlayLayout {
        x,
        y,
        width: win_w as u32,
        height: win_h as u32,
    }
}

#[cfg(any(desktop, test))]
fn advance_overlay_queue_on_timeout(
    gen_tracker: &OverlayGeneration,
    pending_alerts: &Mutex<VecDeque<AlertEvent>>,
    gen_id: u64,
) -> Option<(Option<u64>, Vec<AlertEvent>)> {
    let mut guard = pending_alerts.lock().unwrap_or_else(|p| p.into_inner());
    if !gen_tracker.is_current(gen_id) {
        return None;
    }
    guard.pop_front();
    if guard.is_empty() {
        Some((None, Vec::new()))
    } else {
        let next_gen = gen_tracker.bump();
        let snapshot: Vec<AlertEvent> = guard.iter().cloned().collect();
        Some((Some(next_gen), snapshot))
    }
}

#[cfg(desktop)]
fn schedule_overlay_auto_hide(
    app: AppHandle,
    gen_tracker: Arc<OverlayGeneration>,
    pending_alerts: Arc<Mutex<VecDeque<AlertEvent>>>,
    initial_gen_id: u64,
) {
    tauri::async_runtime::spawn(async move {
        let mut current_gen = initial_gen_id;
        loop {
            tokio::time::sleep(Duration::from_secs(6)).await;
            match advance_overlay_queue_on_timeout(&gen_tracker, &pending_alerts, current_gen) {
                None => break,
                Some((None, _empty)) => {
                    if gen_tracker.is_current(current_gen) {
                        let _ = app.emit_to(
                            "alert-overlay",
                            "alert-overlay-sync",
                            Vec::<AlertEvent>::new(),
                        );
                    }
                    let app_main = app.clone();
                    let gen_check = gen_tracker.clone();
                    let _ = app.run_on_main_thread(move || {
                        if gen_check.is_current(current_gen) {
                            if let Some(overlay) = app_main.get_webview_window("alert-overlay") {
                                let _ = overlay.hide();
                            }
                        }
                    });
                    break;
                }
                Some((Some(next_gen), snapshot)) => {
                    if gen_tracker.is_current(next_gen) {
                        let _ = app.emit_to("alert-overlay", "alert-overlay-sync", &snapshot);
                    }
                    current_gen = next_gen;
                }
            }
        }
    });
}

pub fn present_alert_on_host(
    app: &AppHandle,
    state: &AppCoreState,
    ev: &AlertEvent,
    wake_popup_and_tts: bool,
) {
    if !wake_popup_and_tts {
        if let Some(snapshot) = state.update_overlay_alert_silent(ev.clone()) {
            let _ = app.emit_to("alert-overlay", "alert-overlay-sync", &snapshot);
        }
        let _ = app.emit("alert-toast-silent-update", ev);
        return;
    }

    let _ = app.emit("alert-event", ev);

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    #[cfg(target_os = "android")]
    if !state.is_sandbox() && state.should_post_android_notification(ev, now_ms) {
        use tauri_plugin_bcm_android::{AndroidAlertPayload, BcmAndroidExt};
        let app_clone = app.clone();
        let payload = AndroidAlertPayload {
            id: ev.id.clone(),
            title: ev.title.clone(),
            summary: ev.summary.clone(),
            severity: Some(format!("{:?}", ev.severity)),
            symbol: ev.symbol.clone(),
        };
        tauri::async_runtime::spawn(async move {
            match app_clone
                .bcm_android()
                .post_alert_notification(payload)
                .await
            {
                Ok(true) => {
                    let _ = app_clone.emit(
                        "android-notification-status",
                        AndroidNotificationStatusEvent {
                            posted: true,
                            permission_granted: true,
                            error: None,
                        },
                    );
                }
                Ok(false) => {
                    eprintln!(
                        "[bcm-app] android post_alert_notification skipped: POST_NOTIFICATIONS not granted"
                    );
                    let _ = app_clone.emit(
                        "android-notification-status",
                        AndroidNotificationStatusEvent {
                            posted: false,
                            permission_granted: false,
                            error: Some(
                                "Android 系统通知权限未授予，实盘告警无法弹出状态栏通知，请前往设置开启通知权限"
                                    .to_string(),
                            ),
                        },
                    );
                }
                Err(err) => {
                    let safe_err = sanitize_error_for_ui(&err);
                    eprintln!("[bcm-app] android post_alert_notification failed: {safe_err}");
                    let _ = app_clone.emit(
                        "android-notification-status",
                        AndroidNotificationStatusEvent {
                            posted: false,
                            permission_granted: true,
                            error: Some(format!("Android 系统通知发送失败: {safe_err}")),
                        },
                    );
                }
            }
        });
    }

    if !state.should_wake_popup(ev, now_ms) {
        return;
    }

    #[cfg(not(desktop))]
    {
        let _ = state.record_overlay_alert_and_bump(ev.clone());
    }

    #[cfg(desktop)]
    {
        let overlay_opt = app.get_webview_window("alert-overlay").or_else(|| {
            if !state.is_sandbox() {
                crate::build_desktop_alert_overlay_window(app)
            } else {
                None
            }
        });
        let Some(overlay) = overlay_opt else {
            if !state.is_sandbox() {
                let _ = app.emit_to("main", "alert-overlay-fallback", ev);
            }
            return;
        };

        let (gen_id, snapshot) = state.record_overlay_alert_and_bump(ev.clone());
        let _ = app.emit_to("alert-overlay", "alert-overlay-sync", &snapshot);

        let target_monitor = app
            .get_webview_window("main")
            .and_then(|main_win| main_win.current_monitor().ok().flatten())
            .or_else(|| overlay.current_monitor().ok().flatten())
            .or_else(|| overlay.primary_monitor().ok().flatten());
        if let Some(monitor) = target_monitor {
            let work_area = monitor.work_area();
            let (area_x, area_y, area_w, area_h, margin_y_logical) =
                if work_area.size.width > 0 && work_area.size.height > 0 {
                    (
                        work_area.position.x,
                        work_area.position.y,
                        work_area.size.width,
                        work_area.size.height,
                        ALERT_OVERLAY_WORK_AREA_MARGIN_Y_LOGICAL,
                    )
                } else {
                    let size = monitor.size();
                    let pos = monitor.position();
                    (
                        pos.x,
                        pos.y,
                        size.width,
                        size.height,
                        ALERT_OVERLAY_FALLBACK_MARGIN_Y_LOGICAL,
                    )
                };
            let layout = compute_alert_overlay_position(
                area_x,
                area_y,
                area_w,
                area_h,
                monitor.scale_factor(),
                ALERT_OVERLAY_MARGIN_X_LOGICAL,
                margin_y_logical,
            );
            #[cfg(target_os = "macos")]
            {
                let _ = overlay.set_position(PhysicalPosition::new(layout.x, layout.y));
                let _ = overlay.set_size(LogicalSize::new(
                    ALERT_OVERLAY_LOGICAL_WIDTH,
                    ALERT_OVERLAY_LOGICAL_HEIGHT,
                ));
                let _ = overlay.set_position(PhysicalPosition::new(layout.x, layout.y));
            }
            #[cfg(not(target_os = "macos"))]
            {
                let target_size = PhysicalSize::new(layout.width, layout.height);
                let target_pos = PhysicalPosition::new(layout.x, layout.y);
                let _ = overlay.set_size(target_size);
                let _ = overlay.set_position(target_pos);
                let _ = overlay.set_size(target_size);
                let _ = overlay.set_position(target_pos);
            }
        }
        let _ = overlay.show();
        let keep_overlay_for_alarm =
            state.feishu_alarm.is_active() || (!state.is_sandbox() && state.will_trigger_feishu_alarm(ev));
        if !keep_overlay_for_alarm {
            schedule_overlay_auto_hide(
                app.clone(),
                state.overlay_gen.clone(),
                state.overlay_pending_alerts.clone(),
                gen_id,
            );
        }
    }
}

#[tauri::command]
pub async fn get_runtime_profile(
    app: AppHandle,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<RuntimeProfileInfo, String> {
    let app_version = app.package_info().version.to_string();
    Ok(state.get_runtime_profile_info_with_version(app_version))
}

fn spawn_settings_probe_task(
    maybe_probe: Option<(Arc<EndpointPool>, Arc<EndpointPool>, CancellationToken)>,
) {
    if let Some((new_fapi, new_bapi, probe_cancel)) = maybe_probe {
        tauri::async_runtime::spawn(async move {
            tokio::select! {
                _ = probe_cancel.cancelled() => {}
                _ = async {
                    let _ = tokio::join!(
                        new_fapi.probe_all(FAPI_HEALTH_PATH),
                        new_bapi.probe_all(BAPI_HEALTH_PATH)
                    );
                } => {}
            }
        });
    }
}

impl AppCoreState {
    pub async fn reset_corrupt_settings_and_unlock_sync(&self) -> Result<AppSettings, String> {
        let (settings_for_emit, _probe) = self.reset_corrupt_settings_and_unlock_with_probe().await?;
        Ok(settings_for_emit)
    }

    pub async fn reset_corrupt_settings_and_unlock_with_probe(
        &self,
    ) -> Result<
        (
            AppSettings,
            Option<(Arc<EndpointPool>, Arc<EndpointPool>, CancellationToken)>,
        ),
        String,
    > {
        let _save_guard = self.save_settings_lock.lock().await;
        let defaults = AppSettings::default();
        let (_popup, settings_for_emit, maybe_probe) = self
            .apply_and_save_settings_locked_inner(defaults, true)
            .await?;
        Ok((settings_for_emit, maybe_probe))
    }

    pub async fn reset_corrupt_anomaly_config_and_unlock_sync(
        &self,
    ) -> Result<AnomalyRuleConfig, String> {
        let _save_guard = self.save_settings_lock.lock().await;
        self.ensure_db_writable()?;
        let defaults = AnomalyRuleConfig::default();
        let storage = self.active_storage();
        let for_io = defaults;
        let op_lock = self.anomaly_config_op_lock.clone();
        tokio::task::spawn_blocking(move || {
            let _op_guard = op_lock.lock().unwrap_or_else(|p| p.into_inner());
            storage
                .save_anomaly_config(&for_io)
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("重置异动规则任务异常: {e}"))??;
        {
            let mut cache = self
                .anomaly_config_cache
                .write()
                .unwrap_or_else(|p| p.into_inner());
            *cache = defaults;
        }
        self.anomaly_cfg_persistence_locked
            .store(false, Ordering::SeqCst);
        if let Ok(mut w) = self.startup_warnings.write() {
            w.retain(|msg| !msg.contains("启动读取异动规则配置失败"));
        }
        Ok(defaults)
    }
}

#[tauri::command]
pub async fn retry_open_persistent_db(
    app: AppHandle,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<RuntimeProfileInfo, String> {
    let app_version = app.package_info().version.to_string();
    sanitize_ui_result(state.retry_open_persistent_db_with_version(&app_version).await)
}

#[tauri::command]
pub async fn reset_corrupt_settings_and_unlock(
    app: AppHandle,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<AppSettings, String> {
    let (settings_for_emit, maybe_probe) =
        sanitize_ui_result(state.reset_corrupt_settings_and_unlock_with_probe().await)?;
    spawn_settings_probe_task(maybe_probe);
    let _ = app.emit("settings-updated", &settings_for_emit);
    Ok(settings_for_emit)
}

#[tauri::command]
pub async fn reset_corrupt_anomaly_config_and_unlock(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<AnomalyRuleConfig, String> {
    sanitize_ui_result(state.reset_corrupt_anomaly_config_and_unlock_sync().await)
}

#[tauri::command]
pub async fn get_settings(state: State<'_, Arc<AppCoreState>>) -> Result<AppSettings, String> {
    sanitize_ui_result(
        state
            .get_settings_sync()
            .map(|s| AppCoreState::redact_settings_for_frontend(&s)),
    )
}

#[tauri::command]
pub async fn get_overlay_theme(state: State<'_, Arc<AppCoreState>>) -> Result<ThemeMode, String> {
    sanitize_ui_result(state.get_settings_sync().map(|s| s.theme))
}

#[tauri::command]
pub async fn save_settings(
    settings: AppSettings,
    app: AppHandle,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<(), String> {
    sanitize_ui_result(state.save_settings_with_host_effects(settings, &app).await)
}

#[tauri::command]
pub async fn save_secret(
    key: String,
    value: String,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<(), String> {
    let st = state.inner().clone();
    let is_cg = key == "coinglass_api_key";
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || st.save_secret_sync(&key, &value))
            .await
            .map_err(|e| format!("保存密钥任务异常: {e}"))?,
    )?;
    if is_cg {
        state.derivatives_cache.write().await.clear();
        let cg_cache = state.derivatives_http_pool.read().await.cg_cache().clone();
        *cg_cache.write().await = None;
    }
    Ok(())
}

#[tauri::command]
pub async fn save_secrets_batch(
    entries: Vec<SecretBatchEntryInput>,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<(), String> {
    let st = state.inner().clone();
    let is_cg = entries.iter().any(|e| e.key == "coinglass_api_key");
    let pairs: Vec<(String, String)> = entries.into_iter().map(|e| (e.key, e.value)).collect();
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || st.save_secrets_batch_sync(&pairs))
            .await
            .map_err(|e| format!("批量保存密钥任务异常: {e}"))?,
    )?;
    if is_cg {
        state.derivatives_cache.write().await.clear();
        let cg_cache = state.derivatives_http_pool.read().await.cg_cache().clone();
        *cg_cache.write().await = None;
    }
    Ok(())
}

#[tauri::command]
pub async fn get_secret_status(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<SecretStatus, String> {
    let st = state.inner().clone();
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || st.get_secret_status_sync())
            .await
            .map_err(|e| format!("读取密钥状态任务异常: {e}"))?,
    )
}

impl AppCoreState {
    pub async fn import_config_backup_and_reload(
        &self,
        backup_content: &str,
        passphrase: Option<&str>,
        mode: BackupImportMode,
    ) -> Result<(BackupImportResult, AppSettings, bool), String> {
        let _save_guard = self.save_settings_lock.lock().await;
        self.ensure_db_writable()?;
        let prev_proxy = self.get_settings_sync().map(|s| s.proxy_mode).ok();
        let storage = self.active_storage();
        let content_owned = backup_content.to_string();
        let pass_owned = passphrase.map(ToOwned::to_owned);
        let cooldowns = self.egress_cooldowns.clone();
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);

        let (
            import_res,
            core,
            strategy_hydrated,
            meme_hydrated,
            rebuilt_pools,
        ) = tokio::task::spawn_blocking(move || {
            let prepared = storage
                .inspect_backup_for_import(&content_owned, pass_owned.as_deref(), mode)
                .map_err(|e| e.to_string())?;

            // Validate every section BEFORE writing anything to SQLite.
            for entry in &prepared.secrets {
                let key = entry.key.trim();
                let val = entry.value.trim();
                if key == "custom_proxy_url" {
                    if val.len() > 2048 || val.chars().any(char::is_control) {
                        return Err("备份中的自定义代理凭据格式无效".into());
                    }
                    if !val.is_empty() {
                        bcm_binance::validate_proxy_mode(&ProxyMode::CustomProxy {
                            url: val.to_string(),
                        })
                        .map_err(|e| e.to_string())?;
                    }
                } else {
                    Self::validate_secret_entry(key, val)?;
                }
            }

            if let Some(ref settings) = prepared.settings {
                validate_settings_bounds(settings)?;
                let effective_proxy = match &settings.proxy_mode {
                    ProxyMode::CustomProxy { url } if bcm_core::url_has_redacted_userinfo(url) => {
                        if let Some(full) = prepared
                            .secrets
                            .iter()
                            .find(|s| s.key == "custom_proxy_url")
                            .map(|s| s.value.trim())
                            .filter(|v| !v.is_empty())
                        {
                            ProxyMode::CustomProxy {
                                url: full.to_string(),
                            }
                        } else if let Ok(Some(existing_full)) = storage.get_secret("custom_proxy_url")
                        {
                            ProxyMode::CustomProxy {
                                url: existing_full.to_string(),
                            }
                        } else {
                            return Err("自定义代理凭据缺失，无法验证代理配置".into());
                        }
                    }
                    other => other.clone(),
                };
                bcm_binance::validate_proxy_mode(&effective_proxy).map_err(|e| e.to_string())?;
            }

            if let Some(ref anomaly_cfg) = prepared.anomaly_config {
                validate_anomaly_rule_config(anomaly_cfg)?;
            }
            if prepared.watched_traders.len() > MAX_WATCHED_TRADERS {
                return Err(format!("备份中关注带单员数量超出上限（最多 {MAX_WATCHED_TRADERS} 名）"));
            }
            if prepared.price_alert_rules.len() > MAX_PRICE_ALERT_RULES {
                return Err(format!("备份中价格闹钟数量超出上限（最多 {MAX_PRICE_ALERT_RULES} 条）"));
            }
            if prepared.watched_square_creators.len() > MAX_WATCHED_SQUARE_CREATORS {
                return Err(format!(
                    "备份中广场关注创作者数量超出上限（最多 {MAX_WATCHED_SQUARE_CREATORS} 名）"
                ));
            }
            if let Some(ref strat) = prepared.strategy_state {
                let _: StrategyConfig = serde_json::from_str(&strat.config_json)
                    .map_err(|e| format!("备份策略配置 JSON 无效: {e}"))?;
                let _: PaperPortfolio = serde_json::from_str(&strat.portfolio_json)
                    .map_err(|e| format!("备份策略模拟盘 JSON 无效: {e}"))?;
            }
            if let Some(ref meme) = prepared.meme_sniper_state {
                let _: MemeSniperConfig = serde_json::from_str(&meme.config_json)
                    .map_err(|e| format!("备份金狗雷达配置 JSON 无效: {e}"))?;
                let _: MemeSniperPortfolio = serde_json::from_str(&meme.portfolio_json)
                    .map_err(|e| format!("备份金狗模拟盘 JSON 无效: {e}"))?;
            }

            // Pre-build proxy pools BEFORE committing SQLite so pool failure never leaves DB/cache torn.
            let target_proxy = if let Some(ref settings) = prepared.settings {
                match (&settings.proxy_mode, mode) {
                    (ProxyMode::CustomProxy { url }, _)
                        if bcm_core::url_has_redacted_userinfo(url) =>
                    {
                        if let Some(full) = prepared
                            .secrets
                            .iter()
                            .find(|s| s.key == "custom_proxy_url")
                            .map(|s| s.value.trim())
                            .filter(|v| !v.is_empty())
                        {
                            Some(ProxyMode::CustomProxy {
                                url: full.to_string(),
                            })
                        } else {
                            storage
                                .get_secret("custom_proxy_url")
                                .ok()
                                .flatten()
                                .map(|z| ProxyMode::CustomProxy {
                                    url: z.to_string(),
                                })
                        }
                    }
                    (other, BackupImportMode::Replace) => Some(other.clone()),
                    (other, BackupImportMode::Merge) => {
                        if prev_proxy.is_none() {
                            Some(other.clone())
                        } else {
                            None
                        }
                    }
                }
            } else {
                None
            };
            let rebuilt_pools = if let Some(ref next_p) = target_proxy {
                if prev_proxy.as_ref() != Some(next_p) {
                    let (new_pool, new_bapi, pool_warn) =
                        Self::build_startup_pools_with_fail_closed(next_p, cooldowns)?;
                    if let Some(msg) = pool_warn {
                        log_event(LogLevel::Warn, "backup", &msg);
                    }
                    let cg_prepared = DerivativesHttpPool::build_cg_client_for(next_p);
                    Some((Arc::new(new_pool), Arc::new(new_bapi), cg_prepared))
                } else {
                    None
                }
            } else {
                None
            };

            let res = storage
                .commit_prepared_backup(&prepared, mode)
                .map_err(|e| e.to_string())?;
            let core = Self::hydrate_core_tables(&storage);
            let strategy_hydrated = Self::hydrate_strategy_state(&storage, now_ms);
            let meme_hydrated = Self::hydrate_meme_state(&storage);
            Ok::<_, String>((res, core, strategy_hydrated, meme_hydrated, rebuilt_pools))
        })
        .await
        .map_err(|e| format!("导入配置备份任务异常: {e}"))??;

        let next_settings = core.settings;
        let next_proxy = next_settings.proxy_mode.clone();
        let settings_for_emit = Self::redact_settings_for_frontend(&next_settings);
        let popup_enabled = next_settings.popup_enabled;

        self.invalidate_coinglass_api_key_cache();
        {
            let _op_guard = self
                .settings_op_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let mut sc = self.settings_cache.write().unwrap_or_else(|p| p.into_inner());
            *sc = next_settings;
        }
        {
            let _op_guard = self
                .anomaly_config_op_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let mut ac = self
                .anomaly_config_cache
                .write()
                .unwrap_or_else(|p| p.into_inner());
            *ac = core.anomaly_cfg;
        }
        {
            let _rules_op = self
                .price_alert_rules_op_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let mut pr = self
                .price_alert_rules_cache
                .write()
                .unwrap_or_else(|p| p.into_inner());
            *pr = Arc::new(core.price_rules);
            if let Ok(mut pending) = self.pending_price_rule_updates.lock() {
                pending.clear();
            }
        }
        {
            let _op_guard = self
                .watched_traders_op_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let mut wt = self
                .watched_traders_cache
                .write()
                .unwrap_or_else(|p| p.into_inner());
            *wt = core.watched_traders;
        }
        {
            self.bump_strategy_epoch();
            let _strat_guard = self.strategy_op_lock.lock().await;
            {
                let mut cfg_guard = self.strategy_config.write().await;
                let mut port_guard = self.paper_portfolio.write().await;
                *cfg_guard = strategy_hydrated.0;
                *port_guard = strategy_hydrated.1;
            }
            self.testnet_failed_bar_guard.write().await.clear();
            self.bump_strategy_epoch();
        }
        {
            self.meme_epoch.fetch_add(1, Ordering::SeqCst);
            let _meme_guard = self.meme_op_lock.lock().await;
            {
                let mut cfg_guard = self.meme_sniper_config.write().await;
                let mut port_guard = self.meme_sniper_portfolio.write().await;
                *cfg_guard = meme_hydrated.0;
                *port_guard = meme_hydrated.1;
            }
            self.meme_epoch.fetch_add(1, Ordering::SeqCst);
        }

        self.watched_trader_positions_cache
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        self.refresh_feishu_webhook_configured_cache();
        let newer_locked = self.newer_schema_locked.load(Ordering::SeqCst);
        self.settings_persistence_locked
            .store(core.settings_persistence_locked || newer_locked, Ordering::SeqCst);
        self.custom_proxy_secret_locked
            .store(core.custom_proxy_secret_locked, Ordering::SeqCst);
        self.anomaly_cfg_persistence_locked
            .store(core.anomaly_cfg_persistence_locked || newer_locked, Ordering::SeqCst);
        self.strategy_persistence_locked
            .store(strategy_hydrated.2 || newer_locked, Ordering::SeqCst);
        self.meme_persistence_locked
            .store(meme_hydrated.2 || newer_locked, Ordering::SeqCst);
        if let Ok(mut w) = self.startup_warnings.write() {
            if !core.custom_proxy_secret_locked {
                w.retain(|msg| !Self::is_custom_proxy_startup_warning(msg));
            }
            if !core.settings_persistence_locked && !newer_locked {
                w.retain(|msg| !msg.contains("启动读取基础配置失败"));
            }
            if !core.anomaly_cfg_persistence_locked && !newer_locked {
                w.retain(|msg| !msg.contains("启动读取异动规则配置失败"));
            }
            for msg in core.warnings {
                push_bounded_startup_warning(&mut w, sanitize_error_for_ui(&msg));
            }
        }

        self.derivatives_cache.write().await.clear();
        let cg_cache = self.derivatives_http_pool.read().await.cg_cache().clone();
        *cg_cache.write().await = None;

        if let Some((new_pool, new_bapi, (cg_sig, cg_client))) = rebuilt_pools {
            self.apply_proxy_pools(next_proxy, new_pool, new_bapi, |pool, proxy| {
                pool.apply_prepared_proxy(proxy, cg_sig, cg_client);
            })
            .await;
        } else {
            self.refresh_runtime_system_proxy_pools(next_proxy).await;
            self.clear_copy_and_trader_caches().await;
        }
        self.signal_watched_traders_changed();
        log_event(
            LogLevel::Info,
            "backup",
            &format!(
                "imported config backup mode={:?} secrets={} traders={}",
                import_res.mode,
                import_res.imported_secrets_count,
                import_res.summary.watched_traders_count
            ),
        );
        Ok((import_res, settings_for_emit, popup_enabled))
    }

    pub async fn build_diagnostic_report_for_version(
        &self,
        app_version: &str,
    ) -> Result<DiagnosticReport, String> {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let profile = self.get_runtime_profile_info_with_version(app_version);
        let proxy_desc = match self.get_settings_sync().map(|s| s.proxy_mode) {
            Ok(ProxyMode::DirectFirstAuto) => "DirectFirstAuto".to_string(),
            Ok(ProxyMode::SystemProxy) => "SystemProxy".to_string(),
            Ok(ProxyMode::CustomProxy { url }) => {
                format!("CustomProxy({})", bcm_core::redact_url_userinfo(&url))
            }
            Err(_) => "unknown".to_string(),
        };
        let endpoints = self.endpoint_pool.read().await.snapshot_health().await;
        let anomaly_ws = self.anomaly_ws_status_tx.borrow().clone();
        let futures_ws = self.futures_ws_status_tx.borrow().clone();
        let secret_backend = self
            .secret_storage_backend
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "unknown".to_string());
        let storage = self.active_storage();
        let (db_summary, recent_logs) = tokio::task::spawn_blocking(move || {
            (
                storage.diagnostic_db_summary().ok(),
                read_recent_app_logs(120),
            )
        })
        .await
        .map_err(|e| format!("收集诊断信息任务异常: {e}"))?;

        let platform = format!("{}/{}", std::env::consts::OS, std::env::consts::ARCH);
        let runtime_profile = profile
            .profile
            .clone()
            .unwrap_or_else(|| "primary".to_string());
        let worker_panic_count = self.worker_panic_count();

        let mut md = Vec::new();
        md.push("# BCM Terminal 脱敏诊断报告".to_string());
        md.push(String::new());
        md.push(format!("- 应用版本: `v{app_version}`"));
        md.push(format!("- 运行平台: `{platform}`"));
        md.push(format!("- 运行档案: `{runtime_profile}` (sandbox={})", profile.sandbox));
        md.push(format!("- 网络策略: `{}`", redact_log_message(&proxy_desc)));
        md.push(format!("- 密钥存储后端: `{}`", redact_log_message(&secret_backend)));
        md.push(format!(
            "- 数据库状态: degraded={} | worker_panics={worker_panic_count}",
            profile.db_degraded
        ));
        if let Some(ref db_err) = profile.db_error_summary {
            md.push(format!("- 数据库异常摘要: {}", redact_log_message(db_err)));
        }
        if let Some(ref db) = db_summary {
            md.push(format!(
                "- SQLite 自检: read_ops={} write_ops={} newer_schema={:?} corrupt_recovered={} traders={} price_rules={} square_creators={} bookmarks={} secrets={}",
                db.read_ops,
                db.write_ops,
                db.newer_schema_version,
                db.recovered_from_corrupt_db,
                db.watched_traders_count,
                db.price_alert_rules_count,
                db.watched_square_creators_count,
                db.square_bookmarks_count,
                db.secrets_count
            ));
        }

        md.push(String::new());
        md.push("## WebSocket 与节点健康".to_string());
        md.push(format!(
            "- 异动流 WS: connected={} using_proxy={} total_frames={} active_endpoint={} last_error={}",
            anomaly_ws.connected,
            anomaly_ws.using_proxy,
            anomaly_ws.total_frames,
            redact_log_message(&anomaly_ws.active_endpoint),
            anomaly_ws
                .last_error
                .as_deref()
                .map(redact_log_message)
                .unwrap_or_else(|| "none".to_string())
        ));
        md.push(format!(
            "- 合约盘口 WS: symbol={} interval={} connected={} reconnecting={} using_proxy={} reconnect_count={} active_endpoint={} last_error={}",
            futures_ws.symbol,
            futures_ws.interval,
            futures_ws.connected,
            futures_ws.reconnecting,
            futures_ws.using_proxy,
            futures_ws.reconnect_count,
            redact_log_message(&futures_ws.active_endpoint),
            futures_ws
                .last_error
                .as_deref()
                .map(redact_log_message)
                .unwrap_or_else(|| "none".to_string())
        ));
        for ep in &endpoints {
            let err_note = ep
                .last_error
                .as_deref()
                .map(redact_log_message)
                .unwrap_or_else(|| "none".to_string());
            md.push(format!(
                "- 节点 `{}`: healthy={} via_proxy={} latency_ms={:?} last_error={}",
                ep.base_url, ep.healthy, ep.via_proxy, ep.latency_ms, err_note
            ));
        }

        if let Some(warns) = profile.startup_warnings.as_ref().filter(|w| !w.is_empty()) {
            md.push(String::new());
            md.push("## 启动告警".to_string());
            for w in warns {
                md.push(format!("- {}", redact_log_message(w)));
            }
        }

        md.push(String::new());
        md.push(format!("## 近期脱敏运行日志（最近 {} 条）", recent_logs.len()));
        if recent_logs.is_empty() {
            md.push("- （暂无持久化日志记录）".to_string());
        } else {
            md.push("```text".to_string());
            for line in &recent_logs {
                md.push(redact_log_message(line));
            }
            md.push("```".to_string());
        }

        let markdown_text = md.join("\n");
        let filename = format!("bcm-terminal-diagnostics-v{app_version}-{now_ms}.md");
        Ok(DiagnosticReport {
            filename,
            generated_at_ms: now_ms,
            app_version: app_version.to_string(),
            platform,
            runtime_profile,
            db_degraded: profile.db_degraded,
            worker_panic_count,
            recent_logs_count: recent_logs.len() as u32,
            markdown_text,
        })
    }
}

#[tauri::command]
pub async fn export_config_backup(
    options: BackupExportOptions,
    app: AppHandle,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<BackupExportResult, String> {
    let app_version = app.package_info().version.to_string();
    let storage = state.active_storage();
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || {
            storage
                .export_backup(&app_version, &options)
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("导出配置备份任务异常: {e}"))?,
    )
}

#[tauri::command]
pub async fn preview_config_backup(
    backup_content: String,
    passphrase: Option<String>,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<BackupPreviewResult, String> {
    let storage = state.active_storage();
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || {
            storage
                .preview_backup(&backup_content, passphrase.as_deref())
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("预览配置备份任务异常: {e}"))?,
    )
}

#[tauri::command]
pub async fn import_config_backup(
    backup_content: String,
    passphrase: Option<String>,
    mode: BackupImportMode,
    app: AppHandle,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<BackupImportResult, String> {
    let (res, settings_for_emit, popup_enabled) = sanitize_ui_result(
        state
            .import_config_backup_and_reload(&backup_content, passphrase.as_deref(), mode)
            .await,
    )?;
    let _ = app.emit("settings-updated", &settings_for_emit);
    let strategy_snapshot = state.get_strategy_dashboard_state().await;
    let _ = app.emit("strategy-state-updated", &strategy_snapshot);
    let meme_snapshot = state.get_meme_radar_dashboard_state().await;
    let _ = app.emit("meme-radar-updated", &meme_snapshot);
    if !popup_enabled {
        let _ = state.clear_overlay_alerts_and_bump();
        let _ = app.emit_to("alert-overlay", "alert-overlay-sync", Vec::<AlertEvent>::new());
        #[cfg(desktop)]
        if let Some(overlay) = app.get_webview_window("alert-overlay") {
            let _ = overlay.hide();
        }
    }
    Ok(res)
}

#[tauri::command]
pub async fn export_diagnostic_report(
    app: AppHandle,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<DiagnosticReport, String> {
    let app_version = app.package_info().version.to_string();
    sanitize_ui_result(
        state
            .build_diagnostic_report_for_version(&app_version)
            .await,
    )
}

#[tauri::command]
pub async fn test_channel(
    kind: ChannelKind,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<TestChannelResult, String> {
    sanitize_ui_result(state.run_test_channel(kind).await)
}

#[tauri::command]
pub async fn test_coinglass_api_key(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<TestChannelResult, String> {
    let storage = state.active_storage();
    let cg_key = sanitize_ui_result(
        tokio::task::spawn_blocking(move || -> Result<String, String> {
            let k = storage
                .get_secret("coinglass_api_key")
                .map_err(|_| {
                    "已保存的 CoinGlass API Key 无法解密（可能更换设备或主密钥已重建），请重新保存"
                        .to_string()
                })?
                .unwrap_or_default();
            Ok(k.as_str().to_string())
        })
        .await
        .map_err(|e| format!("读取 CoinGlass 密钥任务异常: {e}"))?,
    )?;
    if cg_key.trim().is_empty() {
        return Ok(TestChannelResult {
            ok: false,
            message: "请先在上方保存 CoinGlass API Key".into(),
        });
    }
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let client = state.derivatives_client().await;
    match client.verify_coinglass_api_key(&cg_key, now_ms).await {
        Ok(count) => Ok(TestChannelResult {
            ok: true,
            message: format!("CoinGlass 接口连通正常，已获取 {count} 个币种的 1 小时全网爆仓数据"),
        }),
        Err(err) => Ok(TestChannelResult {
            ok: false,
            message: sanitize_error_for_ui(&format!("CoinGlass 连通失败：{err}")),
        }),
    }
}

#[tauri::command]
pub async fn probe_endpoints(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<EndpointHealth>, String> {
    Ok(state.probe_all_endpoints().await)
}

#[tauri::command]
pub async fn get_endpoint_health(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<EndpointHealth>, String> {
    Ok(state.snapshot_all_endpoint_health().await)
}

#[tauri::command]
pub async fn list_alerts(
    limit: usize,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<StoredAlertRecord>, String> {
    let st = state.inner().clone();
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || st.list_alerts_sync(limit))
            .await
            .map_err(|e| format!("读取告警记录任务异常: {e}"))?,
    )
}

pub fn trade_tick_to_ticker_update(tr: &PublicTradeTick, now_ms: i64) -> Option<TickerTick> {
    if !tr.price.is_finite() || tr.price <= 0.0 || tr.symbol.trim().is_empty() {
        return None;
    }
    let ts = if tr.timestamp_ms > 0 {
        tr.timestamp_ms
    } else {
        now_ms
    };
    Some(TickerTick {
        symbol: tr.symbol.trim().to_ascii_uppercase(),
        last_price: tr.price,
        open_price: 0.0,
        high_price: 0.0,
        low_price: 0.0,
        quote_volume: 0.0,
        event_time_ms: ts,
    })
}

impl AppCoreState {
    pub async fn prune_stale_market_prices(&self, max_age: Duration) {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        {
            let mut map = self.latest_ticks.write().await;
            let mut recv = self.latest_tick_received_at.write().await;
            prune_ticks_maps(
                &mut map,
                &mut recv,
                now_ms,
                max_age,
                MAX_MARKET_PRICE_CACHE_ENTRIES,
            );
        }
        {
            let mut marks = self.latest_mark_prices.write().await;
            let mut recv = self.latest_mark_price_received_at.write().await;
            prune_mark_prices_maps(
                &mut marks,
                &mut recv,
                now_ms,
                max_age,
                MAX_MARKET_PRICE_CACHE_ENTRIES,
            );
        }
    }

    pub(crate) async fn prune_testnet_failed_bar_guard(
        &self,
        active_symbols: &[String],
        open_position_symbols: &[String],
    ) {
        let allowed: HashSet<String> = active_symbols
            .iter()
            .chain(open_position_symbols.iter())
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .collect();
        let mut guard = self.testnet_failed_bar_guard.write().await;
        guard.retain(|key, _| {
            key.split(':')
                .next()
                .is_some_and(|sym| allowed.contains(sym))
        });
    }

    pub async fn record_ticker_batch(&self, batch: Vec<TickerTick>) {
        if batch.is_empty() {
            return;
        }
        let now_inst = Instant::now();
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let mut map = self.latest_ticks.write().await;
        let mut recv = self.latest_tick_received_at.write().await;
        for tick in batch {
            let sym_up = tick.symbol.trim().to_ascii_uppercase();
            if merge_ticker_into_map(&mut map, tick) && !sym_up.is_empty() {
                recv.insert(sym_up, now_inst);
            }
        }
        if map.len() > MAX_MARKET_PRICE_CACHE_ENTRIES
            || should_run_periodic_prune(
                &self.last_tick_prune_ms,
                now_ms,
                MARKET_PRICE_PRUNE_INTERVAL_MS,
            )
        {
            prune_ticks_maps(
                &mut map,
                &mut recv,
                now_ms,
                Duration::from_secs(MARKET_CACHE_STALE_EVICT_SECS),
                MAX_MARKET_PRICE_CACHE_ENTRIES,
            );
        }
    }
}

pub fn merge_ticker_into_map(map: &mut HashMap<String, TickerTick>, tick: TickerTick) -> bool {
    if !tick.last_price.is_finite() || tick.last_price <= 0.0 || tick.symbol.trim().is_empty() {
        return false;
    }
    let sym = tick.symbol.trim().to_ascii_uppercase();
    match map.get_mut(&sym) {
        Some(existing) => {
            if existing.event_time_ms > 0
                && (tick.event_time_ms <= 0 || existing.event_time_ms > tick.event_time_ms)
                && existing.last_price > 0.0
            {
                // Older REST snapshot arrived after a newer WS trade tick: backfill 24h metadata only.
                if existing.open_price <= 0.0 && tick.open_price > 0.0 {
                    existing.open_price = tick.open_price;
                    existing.quote_volume = tick.quote_volume;
                    existing.high_price = tick.high_price.max(existing.last_price);
                    existing.low_price = if tick.low_price > 0.0 {
                        tick.low_price.min(existing.last_price)
                    } else {
                        existing.last_price
                    };
                }
                return false;
            }
            if tick.open_price <= 0.0
                && tick.high_price <= 0.0
                && tick.low_price <= 0.0
                && tick.quote_volume <= 0.0
            {
                // Trade-derived update: keep 24h open/volume while rolling live price & 24h bounds.
                existing.last_price = tick.last_price;
                if existing.high_price > 0.0 {
                    existing.high_price = existing.high_price.max(tick.last_price);
                }
                if existing.low_price > 0.0 {
                    existing.low_price = existing.low_price.min(tick.last_price);
                }
                if tick.event_time_ms > existing.event_time_ms {
                    existing.event_time_ms = tick.event_time_ms;
                }
            } else {
                *existing = TickerTick {
                    symbol: sym,
                    ..tick
                };
            }
            true
        }
        None => {
            map.insert(
                sym.clone(),
                TickerTick {
                    symbol: sym,
                    ..tick
                },
            );
            true
        }
    }
}

#[tauri::command]
pub async fn get_initial_ticks(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<TickerTick>, String> {
    let guard = state.latest_ticks.read().await;
    Ok(guard.values().cloned().collect())
}

#[tauri::command]
pub async fn trigger_demo_alert(
    app: AppHandle,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<DispatchOutcome, String> {
    let (ev, outcome) = sanitize_ui_result(state.dispatch_and_record_demo_alert().await)?;
    present_alert_on_host(&app, &state, &ev, true);
    Ok(outcome)
}

#[tauri::command]
pub async fn get_overlay_pending_alerts(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<AlertEvent>, String> {
    Ok(state.list_overlay_pending_alerts())
}

#[tauri::command]
pub async fn dismiss_alert_overlay(
    app: AppHandle,
    state: State<'_, Arc<AppCoreState>>,
    alert_id: Option<String>,
    jump_symbol: Option<String>,
) -> Result<(), String> {
    if let Some(clean_sym) = jump_symbol
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 24 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .map(|s| s.to_ascii_uppercase())
    {
        #[cfg(desktop)]
        crate::restore_desktop_main_window(&app);
        let _ = app.emit_to("main", "overlay-jump-symbol", clean_sym);
    } else if state.feishu_alarm.is_active() {
        let _ = state.feishu_alarm.stop(Some(&app));
    }
    if let Some(id) = alert_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let (gen_id, snapshot) = state.remove_overlay_alert_and_bump(id);
        let _ = app.emit_to("alert-overlay", "alert-overlay-sync", &snapshot);
        #[cfg(not(desktop))]
        let _ = gen_id;
        #[cfg(desktop)]
        if snapshot.is_empty() {
            if let Some(overlay) = app.get_webview_window("alert-overlay") {
                let _ = overlay.hide();
            }
        } else if !state.feishu_alarm.is_active() {
            schedule_overlay_auto_hide(
                app,
                state.overlay_gen.clone(),
                state.overlay_pending_alerts.clone(),
                gen_id,
            );
        }
        return Ok(());
    }

    let _ = state.clear_overlay_alerts_and_bump();
    let _ = app.emit_to("alert-overlay", "alert-overlay-sync", Vec::<AlertEvent>::new());
    #[cfg(not(desktop))]
    let _ = app;
    #[cfg(desktop)]
    if let Some(overlay) = app.get_webview_window("alert-overlay") {
        let _ = overlay.hide();
    }
    Ok(())
}

#[tauri::command]
pub async fn get_feishu_alarm_status(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<crate::feishu_alarm::FeishuAlarmStatus, String> {
    Ok(state.feishu_alarm.status())
}

#[tauri::command]
pub async fn stop_feishu_alarm(
    app: AppHandle,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<crate::feishu_alarm::FeishuAlarmStatus, String> {
    Ok(state.stop_feishu_alarm_inner(Some(&app)))
}

#[tauri::command]
pub async fn test_feishu_alarm(
    app: AppHandle,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<crate::feishu_alarm::FeishuAlarmStatus, String> {
    if state.is_sandbox() {
        return Err("试用分身已屏蔽飞书外发通道".into());
    }
    let settings = sanitize_ui_result(state.get_settings_sync())?;
    let storage = state.active_storage();
    let has_webhook = tokio::task::spawn_blocking(move || {
        crate::feishu_alarm::feishu_webhook_configured(&storage)
    })
    .await
    .map_err(|e| format!("读取飞书配置任务异常: {e}"))?;
    if !has_webhook {
        return Err("请先填写并保存飞书 Webhook 地址".into());
    }
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let ev = AlertEvent {
        id: format!("feishu-alarm-demo-{now_ms}"),
        category: AlertCategory::TraderAction,
        severity: AlertSeverity::CriticalPhone,
        cooldown_key: format!("trader:demo:alarm:{now_ms}"),
        title: "[测试信号] BTCUSDT 带单员操作 / 持仓异动连响闹钟演示".into(),
        summary: "请通过飞书卡片按钮、桌面悬浮窗或主窗口顶部横幅测试一键手动停止。".into(),
        symbol: Some("BTCUSDT".into()),
        timestamp_ms: now_ms,
    };
    let interval_secs = settings.effective_feishu_alarm_interval_secs();
    let status = sanitize_ui_result(
        state
            .feishu_alarm
            .start_or_update_with_mode(&state, ev.clone(), interval_secs, false, true)
            .await,
    )?;
    present_alert_on_host(&app, &state, &ev, true);
    Ok(status)
}

#[tauri::command]
pub async fn query_copy_lobby(
    query: LobbyQuery,
    force: Option<bool>,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<LobbyPage, String> {
    let clean_query = sanitize_ui_result(validate_lobby_query(&query))?;
    let max_age_ms = if force.unwrap_or(false) {
        0
    } else {
        AppCoreState::COPY_LOBBY_CACHE_TTL_MS
    };
    sanitize_ui_result(
        state
            .get_or_fetch_copy_lobby(&clean_query, max_age_ms)
            .await
            .map_err(|e| e.to_string()),
    )
}

#[tauri::command]
pub async fn get_cached_copy_lobby(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Option<LobbyPage>, String> {
    let st = state.inner().clone();
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || st.load_cached_copy_lobby_sync())
            .await
            .map_err(|e| format!("读取跟单大厅缓存任务异常: {e}"))?,
    )
}

#[tauri::command]
pub async fn get_trader_snapshot(
    portfolio_id: String,
    time_range: String,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<TraderFullSnapshot, String> {
    let client = state.copy_client().await;
    sanitize_ui_result(
        state
            .get_or_fetch_trader_snapshot_with_client(
                &client,
                &portfolio_id,
                &time_range,
                AppCoreState::TRADER_SNAPSHOT_CACHE_TTL_MS,
            )
            .await
            .map_err(|e| e.to_string()),
    )
}

#[tauri::command]
pub async fn get_cached_trader_snapshots(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<TraderFullSnapshot>, String> {
    let watched = state.list_watched_traders_cached();
    let mut out = Vec::with_capacity(watched.len());
    for w in watched {
        if let Some(snap) = state.load_latest_trader_snapshot(&w.portfolio_id).await {
            out.push(snap);
        }
    }
    Ok(out)
}

#[tauri::command]
pub async fn list_watched_traders(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<WatchedTraderRecord>, String> {
    Ok(state.list_watched_traders_cached())
}

#[tauri::command]
pub async fn upsert_watched_trader(
    record: WatchedTraderRecord,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<WatchedTraderRecord>, String> {
    let st = state.inner().clone();
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || st.upsert_watched_trader_sync(&record))
            .await
            .map_err(|e| format!("保存监控带单员任务异常: {e}"))?,
    )
}

#[tauri::command]
pub async fn remove_watched_trader(
    portfolio_id: String,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<WatchedTraderRecord>, String> {
    sanitize_ui_result(state.inner().remove_watched_trader_and_purge(&portfolio_id).await)
}

#[tauri::command]
pub async fn get_derivatives_overview(
    symbol: String,
    period: String,
    force: Option<bool>,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<DerivativesOverview, String> {
    state
        .get_derivatives_overview_sync(&symbol, &period, force.unwrap_or(false))
        .await
}

#[tauri::command]
pub async fn list_elf_anomalies(
    limit: usize,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<ElfAnomalyItem>, String> {
    let storage = state.active_storage();
    let clamped = limit.clamp(1, 300);
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || storage.list_elf_anomalies(clamped).map_err(|e| e.to_string()))
            .await
            .map_err(|e| format!("读取短线精灵记录任务异常: {e}"))?,
    )
}

#[tauri::command]
pub async fn get_anomaly_rule_config(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<AnomalyRuleConfig, String> {
    Ok(state.get_anomaly_config_cached())
}

#[tauri::command]
pub async fn get_anomaly_ws_status(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<AnomalyWsStatus, String> {
    Ok(state.anomaly_ws_status_tx.borrow().clone())
}

pub fn validate_anomaly_rule_config(config: &AnomalyRuleConfig) -> Result<(), String> {
    let valid_floats = config.rapid_move_1m_pct.is_finite()
        && (0.1..=100.0).contains(&config.rapid_move_1m_pct)
        && config.rapid_move_5m_pct.is_finite()
        && (0.2..=200.0).contains(&config.rapid_move_5m_pct)
        && config.volume_surge_mult.is_finite()
        && (1.2..=100.0).contains(&config.volume_surge_mult)
        && config.whale_trade_usdt.is_finite()
        && (1_000.0..=100_000_000.0).contains(&config.whale_trade_usdt)
        && config.single_liq_usdt.is_finite()
        && (1_000.0..=500_000_000.0).contains(&config.single_liq_usdt)
        && config.cascade_liq_60s_usdt.is_finite()
        && (1_000.0..=500_000_000.0).contains(&config.cascade_liq_60s_usdt)
        && config.extreme_funding_pct.is_finite()
        && (0.01..=10.0).contains(&config.extreme_funding_pct)
        && config.oi_surge_5m_pct.is_finite()
        && (0.2..=500.0).contains(&config.oi_surge_5m_pct)
        && (30..=86_400).contains(&config.symbol_cooldown_secs);
    if !valid_floats {
        return Err("异动阈值必须为合理区间内的有限正数，且冷却秒数须在 30 至 86400 秒之间".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn save_anomaly_rule_config(
    config: AnomalyRuleConfig,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<AnomalyRuleConfig, String> {
    validate_anomaly_rule_config(&config)?;
    let _save_guard = state.save_settings_lock.lock().await;
    let prev_whale = state.get_anomaly_config_cached().whale_trade_usdt;
    let st = state.inner().clone();
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || st.save_anomaly_config_sync(&config))
            .await
            .map_err(|e| format!("保存异动配置任务异常: {e}"))?,
    )?;
    if (prev_whale - config.whale_trade_usdt).abs() > 1.0 {
        let proxy = state
            .get_settings_sync()
            .map(|s| s.proxy_mode)
            .unwrap_or_default();
        state.restart_anomaly_ws_stream_async(proxy).await;
    }
    Ok(config)
}

#[tauri::command]
pub async fn list_price_alert_rules(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<PriceAlertRule>, String> {
    Ok(state.list_price_alert_rules_cached())
}

#[tauri::command]
pub async fn upsert_price_alert_rule(
    rule: PriceAlertRule,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<PriceAlertRule>, String> {
    let st = state.inner().clone();
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || st.upsert_price_alert_rule_sync(&rule))
            .await
            .map_err(|e| format!("保存点位预警规则任务异常: {e}"))?,
    )
}

#[tauri::command]
pub async fn delete_price_alert_rule(
    id: String,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<PriceAlertRule>, String> {
    let st = state.inner().clone();
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || st.delete_price_alert_rule_sync(&id))
            .await
            .map_err(|e| format!("删除点位预警规则任务异常: {e}"))?,
    )
}

#[tauri::command]
pub async fn get_futures_ws_status(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<FuturesWsStatus, String> {
    Ok(state.futures_ws_status_tx.borrow().clone())
}

#[tauri::command]
pub async fn get_futures_market_snapshot(
    symbol: String,
    interval: String,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<FuturesMarketSnapshot, String> {
    let client = state.futures_client().await;
    sanitize_ui_result(
        client
            .fetch_market_snapshot(&symbol, &interval)
            .await
            .map_err(|e| e.to_string()),
    )
}

fn prepare_futures_subscription(
    state: &AppCoreState,
    symbol: &str,
    interval: &str,
) -> Result<(String, &'static str, u64), String> {
    let sym = validate_futures_symbol(symbol).map_err(|e| e.to_string())?;
    let int = normalize_kline_interval(interval).map_err(|e| e.to_string())?;
    let seq = state.futures_sub_seq.fetch_add(1, Ordering::SeqCst) + 1;
    Ok((sym, int, seq))
}

#[tauri::command]
pub async fn subscribe_futures_market(
    symbol: String,
    interval: String,
    app: AppHandle,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<(), String> {
    let (sym, int, seq) = sanitize_ui_result(prepare_futures_subscription(&state, &symbol, &interval))?;
    state.set_futures_app_handle(app);
    sanitize_ui_result(
        state
            .subscribe_futures_stream_with_seq_async(&sym, int, seq)
            .await,
    )
}

#[tauri::command]
pub async fn query_square_feed(
    query: SquareFeedQuery,
    force: Option<bool>,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<SquareFeedPage, String> {
    let max_age_ms = if force.unwrap_or(false) {
        0
    } else {
        AppCoreState::SQUARE_FEED_CACHE_TTL_MS
    };
    sanitize_ui_result(
        state
            .get_or_fetch_square_feed(&query, max_age_ms)
            .await
            .map_err(|e| e.to_string()),
    )
}

#[tauri::command]
pub async fn get_square_comments(
    post_id: String,
    page_index: u32,
    page_size: u32,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<SquareCommentsPage, String> {
    let client = state.square_client().await;
    sanitize_ui_result(
        client
            .fetch_comments(&post_id, page_index, page_size)
            .await
            .map_err(|e| e.to_string()),
    )
}

#[tauri::command]
pub async fn fetch_trusted_media_image(
    url: String,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<String, String> {
    sanitize_ui_result(state.fetch_trusted_media_image(&url).await)
}

#[tauri::command]
pub async fn list_watched_square_creators(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<WatchedSquareCreatorRecord>, String> {
    let storage = state.active_storage();
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || {
            storage
                .list_watched_square_creators()
                .map(sanitize_watched_creators)
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("读取关注博主任务异常: {e}"))?,
    )
}

#[tauri::command]
pub async fn upsert_watched_square_creator(
    record: WatchedSquareCreatorRecord,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<WatchedSquareCreatorRecord>, String> {
    let st = state.inner().clone();
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || st.upsert_watched_square_creator_sync(&record))
            .await
            .map_err(|e| format!("保存关注博主任务异常: {e}"))?,
    )
}

#[tauri::command]
pub async fn remove_watched_square_creator(
    author_id: String,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<WatchedSquareCreatorRecord>, String> {
    let valid_author_id = sanitize_ui_result(validate_non_empty_id(&author_id, "广场博主 ID"))?;
    sanitize_ui_result(state.ensure_db_writable())?;
    let storage = state.active_storage();
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || {
            storage
                .remove_watched_square_creator(&valid_author_id)
                .map_err(|e| e.to_string())?;
            storage
                .list_watched_square_creators()
                .map(sanitize_watched_creators)
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("移除关注博主任务异常: {e}"))?,
    )
}

#[tauri::command]
pub async fn list_square_bookmarks(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<SquarePost>, String> {
    let storage = state.active_storage();
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || {
            let rows = storage
                .list_square_bookmark_jsons()
                .map_err(|e| e.to_string())?;
            Ok(rows
                .into_iter()
                .filter_map(|raw| parse_sanitized_square_post(&raw))
                .collect())
        })
        .await
        .map_err(|e| format!("读取广场收藏任务异常: {e}"))?,
    )
}

#[tauri::command]
pub async fn toggle_square_bookmark(
    post: SquarePost,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<SquarePost>, String> {
    let st = state.inner().clone();
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || st.toggle_square_bookmark_sync(&post))
            .await
            .map_err(|e| format!("切换广场收藏任务异常: {e}"))?,
    )
}

#[tauri::command]
pub async fn list_cached_square_posts(
    limit: usize,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<SquarePost>, String> {
    let storage = state.active_storage();
    let clamped = limit.clamp(1, 250);
    sanitize_ui_result(
        tokio::task::spawn_blocking(move || {
            let rows = storage
                .list_square_cached_post_jsons(clamped)
                .map_err(|e| e.to_string())?;
            Ok(rows
                .into_iter()
                .filter_map(|raw| parse_sanitized_square_post(&raw))
                .collect())
        })
        .await
        .map_err(|e| format!("读取广场缓存任务异常: {e}"))?,
    )
}

#[tauri::command]
pub async fn get_personal_account_snapshot(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<PersonalAccountSnapshot, String> {
    let st = state.inner().clone();
    let (api_key, api_secret) = sanitize_ui_result(
        tokio::task::spawn_blocking(move || st.load_personal_api_credentials_sync())
            .await
            .map_err(|e| format!("读取个人只读 API 密钥任务异常: {e}"))?,
    )?;
    let client = state.personal_client().await;
    sanitize_ui_result(
        client
            .fetch_personal_account(&api_key, &api_secret)
            .await
            .map_err(|e| e.to_string()),
    )
}

#[tauri::command]
pub async fn compare_personal_with_trader(
    portfolio_id: String,
    copy_ratio: f64,
    time_range: Option<String>,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<PositionComparisonReport, String> {
    let st = state.inner().clone();
    let (api_key, api_secret) = sanitize_ui_result(
        tokio::task::spawn_blocking(move || st.load_personal_api_credentials_sync())
            .await
            .map_err(|e| format!("读取个人只读 API 密钥任务异常: {e}"))?,
    )?;
    let pid = portfolio_id.trim().to_string();
    if pid.is_empty() {
        return Err("请选择要对照的带单员".into());
    }
    bcm_core::validate_copy_ratio(copy_ratio).map_err(|e| e.to_string())?;
    let range = time_range.unwrap_or_else(|| "30D".to_string());
    let personal_client = state.personal_client().await;
    let copy_client = state.copy_client().await;

    let (personal_res, trader_res) = tokio::join!(
        personal_client.fetch_personal_account(&api_key, &api_secret),
        state.get_or_fetch_trader_snapshot_with_client(
            &copy_client,
            &pid,
            &range,
            AppCoreState::TRADER_SNAPSHOT_CACHE_TTL_MS,
        )
    );
    let personal = sanitize_ui_result(personal_res.map_err(|e| e.to_string()))?;
    let trader_snap = match trader_res {
        Ok(sn) => sn,
        Err(live_err) => sanitize_ui_result(
            state
                .load_latest_trader_snapshot(&pid)
                .await
                .ok_or_else(|| live_err.to_string()),
        )?,
    };

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    compare_personal_vs_trader(
        &personal,
        &TraderComparisonInput {
            portfolio_id: &trader_snap.portfolio_id,
            nickname: &trader_snap.nickname,
            margin_balance_usdt: trader_snap.margin_balance_usdt,
            effective_leverage: trader_snap.leverage_summary.effective_leverage,
            positions: &trader_snap.positions,
        },
        copy_ratio,
        now_ms,
    )
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn format_updater_error_zh(action: &str, err: &tauri_plugin_updater::Error) -> String {
    format_updater_error_zh_with_phase(action, err, false)
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn format_updater_error_zh_with_phase(
    action: &str,
    err: &tauri_plugin_updater::Error,
    finished_download: bool,
) -> String {
    let raw = err.to_string();
    let lower = raw.to_ascii_lowercase();
    if lower.contains("signature") || lower.contains("verify") || lower.contains("signed") {
        return format!("{action}：更新包签名或版本校验未通过，为保障安全已中止安装，请稍后重试");
    }
    if finished_download {
        if lower.contains("cancel") || lower.contains("authorization") || lower.contains("osascript") {
            return format!("{action}：系统管理员授权已取消或未完成，更新包已下载但未替换安装");
        }
        if lower.contains("timed out") || lower.contains("timeout") {
            return format!("{action}：本机授权或安装阶段超时，请检查系统授权弹窗后重试");
        }
        let sanitized = bcm_core::sanitize_error_for_ui(&raw);
        return format!("{action}：本机安装阶段失败（{sanitized}）");
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        format!("{action}：连接更新服务器超时，可在「免梯网络」配置代理后重试")
    } else if lower.contains("error sending request")
        || lower.contains("connect")
        || lower.contains("dns")
        || lower.contains("network")
        || lower.contains("download request failed")
        || lower.contains("status:")
        || lower.contains("socks")
        || lower.contains("proxy")
        || lower.contains("scheme")
    {
        format!("{action}：无法连接到 GitHub 更新服务器，可在「免梯网络」配置代理或前往 Releases 页面下载")
    } else if lower.contains("release json") || lower.contains("deserialize") {
        format!("{action}：未能获取到有效的版本更新清单，请稍后重试")
    } else {
        let sanitized = bcm_core::sanitize_error_for_ui(&raw);
        format!("{action}：{sanitized}")
    }
}

#[cfg(any(test, target_os = "windows", target_os = "macos"))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum UpdaterProxyStrategy {
    Direct,
    System,
    Custom(tauri::Url),
}

#[cfg(any(test, target_os = "windows", target_os = "macos"))]
fn has_effective_system_proxy() -> bool {
    bcm_binance::has_usable_https_system_proxy()
}

#[cfg(any(test, target_os = "windows", target_os = "macos"))]
fn plan_download_fallback_strategy(
    proxy_mode: &ProxyMode,
    used_strategy: &UpdaterProxyStrategy,
    has_sys_proxy: bool,
    retryable: bool,
) -> Option<UpdaterProxyStrategy> {
    if !retryable || !matches!(proxy_mode, ProxyMode::DirectFirstAuto) {
        return None;
    }
    match used_strategy {
        UpdaterProxyStrategy::Direct if has_sys_proxy => Some(UpdaterProxyStrategy::System),
        UpdaterProxyStrategy::System => Some(UpdaterProxyStrategy::Direct),
        _ => None,
    }
}

#[cfg(test)]
fn plan_updater_passes(
    proxy_mode: &ProxyMode,
    has_system_proxy: bool,
) -> Result<Vec<UpdaterProxyStrategy>, String> {
    plan_updater_passes_ordered(proxy_mode, has_system_proxy, false)
}

#[cfg(any(test, target_os = "windows", target_os = "macos"))]
fn plan_updater_passes_ordered(
    proxy_mode: &ProxyMode,
    has_system_proxy: bool,
    prefer_system_first: bool,
) -> Result<Vec<UpdaterProxyStrategy>, String> {
    match proxy_mode {
        ProxyMode::DirectFirstAuto => {
            let passes = if prefer_system_first && has_system_proxy {
                vec![UpdaterProxyStrategy::System, UpdaterProxyStrategy::Direct]
            } else {
                let mut p = vec![UpdaterProxyStrategy::Direct];
                if has_system_proxy {
                    p.push(UpdaterProxyStrategy::System);
                }
                p
            };
            Ok(passes)
        }
        ProxyMode::SystemProxy => Ok(vec![UpdaterProxyStrategy::System]),
        ProxyMode::CustomProxy { url } => {
            bcm_binance::validate_proxy_mode(proxy_mode).map_err(|e| e.to_string())?;
            let parsed = tauri::Url::parse(url.trim()).map_err(|_| {
                "在线更新代理地址格式无效，请检查协议、主机与端口格式".to_string()
            })?;
            Ok(vec![UpdaterProxyStrategy::Custom(parsed)])
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn is_retryable_updater_error(err: &tauri_plugin_updater::Error) -> bool {
    matches!(
        err,
        tauri_plugin_updater::Error::Reqwest(_)
            | tauri_plugin_updater::Error::Network(_)
            | tauri_plugin_updater::Error::ReleaseNotFound
    )
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn is_retryable_download_error(err: &tauri_plugin_updater::Error, finished_download: bool) -> bool {
    if finished_download {
        return false;
    }
    is_retryable_updater_error(err)
        || matches!(
            err,
            tauri_plugin_updater::Error::Io(_) | tauri_plugin_updater::Error::Http(_)
        )
}

#[cfg(any(test, all(desktop, not(target_os = "linux"))))]
struct UpdateInstallGuard<'a>(&'a AtomicBool);

#[cfg(any(test, all(desktop, not(target_os = "linux"))))]
impl Drop for UpdateInstallGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[cfg(any(test, all(desktop, not(target_os = "linux"))))]
fn try_begin_update_install(flag: &AtomicBool) -> Result<UpdateInstallGuard<'_>, String> {
    if flag
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("在线更新安装正在进行中，请勿重复点击".into());
    }
    Ok(UpdateInstallGuard(flag))
}

#[cfg(any(test, target_os = "windows", target_os = "macos"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppUpdaterCapability {
    InAppInstall,
    ReadOnlyReleaseNotify,
}

#[cfg(any(test, target_os = "windows", target_os = "macos"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetPlatformKind {
    Windows,
    MacOs,
    Linux,
    Other,
}

#[cfg(any(test, target_os = "windows", target_os = "macos"))]
impl TargetPlatformKind {
    const fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else {
            Self::Other
        }
    }
}

#[cfg(any(test, target_os = "windows", target_os = "macos"))]
fn resolve_updater_capability(
    is_desktop: bool,
    platform: TargetPlatformKind,
    bundle: Option<tauri::utils::config::BundleType>,
    is_sandbox: bool,
) -> AppUpdaterCapability {
    if !is_desktop || is_sandbox {
        return AppUpdaterCapability::ReadOnlyReleaseNotify;
    }
    match platform {
        TargetPlatformKind::Windows => match bundle {
            Some(tauri::utils::config::BundleType::Nsis)
            | Some(tauri::utils::config::BundleType::Msi) => AppUpdaterCapability::InAppInstall,
            _ => AppUpdaterCapability::ReadOnlyReleaseNotify,
        },
        TargetPlatformKind::MacOs => match bundle {
            Some(tauri::utils::config::BundleType::App) | None => {
                AppUpdaterCapability::InAppInstall
            }
            _ => AppUpdaterCapability::ReadOnlyReleaseNotify,
        },
        TargetPlatformKind::Linux | TargetPlatformKind::Other => {
            AppUpdaterCapability::ReadOnlyReleaseNotify
        }
    }
}

#[cfg(any(test, target_os = "windows", target_os = "macos"))]
fn current_updater_capability(is_sandbox: bool) -> AppUpdaterCapability {
    resolve_updater_capability(
        cfg!(desktop),
        TargetPlatformKind::current(),
        tauri::utils::platform::bundle_type(),
        is_sandbox,
    )
}

#[derive(Debug, Deserialize)]
struct UpdaterManifestMeta {
    version: String,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    pub_date: Option<String>,
}

fn parse_semver_key(raw: &str) -> Result<(u64, u64, u64, bool, String), String> {
    let clean = raw.trim().trim_start_matches(['v', 'V']);
    let without_build = clean.split('+').next().unwrap_or(clean);
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts
        .next()
        .and_then(|p| p.parse::<u64>().ok())
        .ok_or_else(|| format!("无效版本号: {raw}"))?;
    let minor = parts
        .next()
        .and_then(|p| p.parse::<u64>().ok())
        .ok_or_else(|| format!("无效版本号: {raw}"))?;
    let patch = parts
        .next()
        .and_then(|p| p.parse::<u64>().ok())
        .ok_or_else(|| format!("无效版本号: {raw}"))?;
    if parts.next().is_some() {
        return Err(format!("无效版本号: {raw}"));
    }
    Ok((
        major,
        minor,
        patch,
        pre.is_none(),
        pre.unwrap_or_default().to_string(),
    ))
}

fn compare_prerelease_identifiers(cur: &str, cand: &str) -> std::cmp::Ordering {
    let cur_parts: Vec<&str> = cur.split('.').collect();
    let cand_parts: Vec<&str> = cand.split('.').collect();
    for (a, b) in cur_parts.iter().zip(cand_parts.iter()) {
        let a_num = (!a.is_empty() && a.bytes().all(|ch| ch.is_ascii_digit()))
            .then(|| a.parse::<u128>().ok())
            .flatten();
        let b_num = (!b.is_empty() && b.bytes().all(|ch| ch.is_ascii_digit()))
            .then(|| b.parse::<u128>().ok())
            .flatten();
        let ord = match (a_num, b_num) {
            (Some(an), Some(bn)) => an.cmp(&bn),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.cmp(b),
        };
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    cur_parts.len().cmp(&cand_parts.len())
}

fn is_newer_semver(current: &str, candidate: &str) -> Result<bool, String> {
    let cur = parse_semver_key(current)?;
    let cand = parse_semver_key(candidate)?;
    if (cand.0, cand.1, cand.2) != (cur.0, cur.1, cur.2) {
        return Ok((cand.0, cand.1, cand.2) > (cur.0, cur.1, cur.2));
    }
    if cand.3 != cur.3 {
        // Stable release (true) > prerelease (false)
        return Ok(cand.3 && !cur.3);
    }
    Ok(!cand.3 && compare_prerelease_identifiers(&cur.4, &cand.4) == std::cmp::Ordering::Less)
}

async fn check_readonly_release_manifest_with_clients(
    current_version: &str,
    manifest_url: &str,
    clients: &ProxyHttpClients,
) -> Result<AppUpdateInfo, String> {
    let body = clients
        .get_text_with_fallback(manifest_url)
        .await
        .map_err(|e| format!("检查版本更新失败：{e}"))?;
    let meta: UpdaterManifestMeta = serde_json::from_str(&body)
        .map_err(|_| "检查版本更新失败：未能解析到有效的版本更新清单，请稍后重试".to_string())?;
    let latest_clean = meta.version.trim().trim_start_matches(['v', 'V']).to_string();
    let update_available = is_newer_semver(current_version, &latest_clean)
        .map_err(|_| "检查版本更新失败：远端版本清单中的版本号格式无效".to_string())?;
    if update_available {
        Ok(AppUpdateInfo {
            supported: false,
            update_available: true,
            current_version: current_version.to_string(),
            latest_version: Some(latest_clean.clone()),
            release_notes: meta.notes,
            published_at: meta.pub_date,
            release_url: format!(
                "https://github.com/Aw999Lab/bcm-terminal/releases/tag/v{latest_clean}"
            ),
        })
    } else {
        Ok(AppUpdateInfo {
            supported: false,
            update_available: false,
            current_version: current_version.to_string(),
            latest_version: None,
            release_notes: None,
            published_at: None,
            release_url: GITHUB_RELEASES_LATEST_URL.to_string(),
        })
    }
}

async fn check_readonly_release_manifest(
    current_version: &str,
    proxy_mode: &ProxyMode,
    manifest_url_override: Option<&str>,
) -> Result<AppUpdateInfo, String> {
    let proxy_owned = proxy_mode.clone();
    let clients = tokio::task::spawn_blocking(move || {
        ProxyHttpClients::build_for_release_manifest(
            &proxy_owned,
            Duration::from_secs(12),
            Some(bcm_binance::CLIENT_USER_AGENT),
        )
    })
    .await
    .map_err(|e| format!("检查版本更新失败：{e}"))?
    .map_err(|e| format!("检查版本更新失败：{e}"))?;
    let url = manifest_url_override.unwrap_or(GITHUB_UPDATER_MANIFEST_URL);
    check_readonly_release_manifest_with_clients(current_version, url, &clients).await
}

#[cfg(windows)]
fn perform_windows_update_before_exit<R: tauri::Runtime>(
    app_handle: &AppHandle<R>,
    _shutdown: &tokio_util::sync::CancellationToken,
) {
    // Remove only the tray icon right before ShellExecuteW spawns the installer (so Explorer does
    // not keep a ghost icon after std::process::exit(0)), while keeping `shutdown` and
    // `resources_table` intact in case UAC is cancelled and install_app_update restores the tray.
    let _ = app_handle.remove_tray_by_id("main-tray");
    if let Some(state) = app_handle.try_state::<Arc<AppCoreState>>() {
        let storage = state.active_storage();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            if let Err(err) = storage.wal_checkpoint_truncate() {
                eprintln!("[bcm-app] pre-update WAL checkpoint failed: {err}");
            }
            let _ = tx.send(());
        });
        let _ = rx.recv_timeout(Duration::from_millis(800));
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn build_desktop_updater_for_strategy<R: tauri::Runtime>(
    app: &AppHandle<R>,
    strategy: &UpdaterProxyStrategy,
    resolved_system_proxy: Option<&bcm_binance::ResolvedSystemProxy>,
    endpoints_override: Option<Vec<tauri::Url>>,
    on_before_exit: Option<tokio_util::sync::CancellationToken>,
) -> Result<tauri_plugin_updater::Updater, String> {
    use tauri_plugin_updater::UpdaterExt;

    bcm_binance::ensure_rustls_provider();
    let system_proxy_for_client = if matches!(strategy, UpdaterProxyStrategy::System) {
        if let Some(resolved) = resolved_system_proxy {
            if let Some(ref err) = resolved.invalid_error {
                return Err(format!("系统代理配置无效：{err}"));
            }
            resolved.has_https_or_all_proxy().then(|| resolved.clone())
        } else {
            None
        }
    } else {
        None
    };

    let mut builder = app.updater_builder().configure_client(move |mut client| {
        client = client
            .connect_timeout(Duration::from_secs(5))
            .read_timeout(Duration::from_secs(30));
        if let Some(ref resolved) = system_proxy_for_client {
            return bcm_binance::configure_system_proxy_on_reqwest_builder_or_fail_closed(
                client,
                resolved,
                Duration::from_secs(5),
                Duration::from_secs(30),
            );
        }
        client
    });
    if let Some(shutdown) = on_before_exit {
        #[cfg(windows)]
        {
            let app_handle = app.clone();
            builder = builder.on_before_exit(move || {
                perform_windows_update_before_exit(&app_handle, &shutdown);
            });
        }
        #[cfg(not(windows))]
        let _ = shutdown;
    }
    if let Some(endpoints) = endpoints_override {
        builder = builder
            .endpoints(endpoints)
            .map_err(|e| format_updater_error_zh("初始化在线更新器失败", &e))?;
    }
    builder = match strategy {
        UpdaterProxyStrategy::Direct => builder.no_proxy(),
        UpdaterProxyStrategy::System => builder,
        UpdaterProxyStrategy::Custom(url) => builder.proxy(url.clone()),
    };
    builder
        .build()
        .map_err(|e| format_updater_error_zh("初始化在线更新器失败", &e))
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
async fn check_desktop_updater_with_passes<R: tauri::Runtime>(
    app: &AppHandle<R>,
    passes: Vec<UpdaterProxyStrategy>,
    endpoints_override: Option<Vec<tauri::Url>>,
    on_before_exit: Option<tokio_util::sync::CancellationToken>,
) -> Result<(Option<tauri_plugin_updater::Update>, UpdaterProxyStrategy), String> {
    const CHECK_TIMEOUT: Duration = Duration::from_secs(12);
    let resolved_sys_proxy = if passes
        .iter()
        .any(|p| matches!(p, UpdaterProxyStrategy::System))
    {
        Some(bcm_binance::resolve_system_proxy_async().await)
    } else {
        None
    };
    let total_passes = passes.len();
    let mut last_err: Option<String> = None;

    for (idx, strategy) in passes.into_iter().enumerate() {
        let updater = build_desktop_updater_for_strategy(
            app,
            &strategy,
            resolved_sys_proxy.as_ref(),
            endpoints_override.clone(),
            on_before_exit.clone(),
        )?;
        let has_next = idx + 1 < total_passes;
        match tokio::time::timeout(CHECK_TIMEOUT, updater.check()).await {
            Ok(Ok(update)) => return Ok((update, strategy)),
            Ok(Err(err)) => {
                let can_fallback = has_next && is_retryable_updater_error(&err);
                let msg = format_updater_error_zh("检查版本更新失败", &err);
                if can_fallback {
                    last_err = Some(msg);
                    continue;
                }
                return Err(msg);
            }
            Err(_) => {
                let msg =
                    "检查版本更新失败：连接更新服务器超时，可在「免梯网络」配置代理后重试".to_string();
                if has_next {
                    last_err = Some(msg);
                    continue;
                }
                return Err(msg);
            }
        }
    }

    Err(last_err.unwrap_or_else(|| "检查版本更新失败：未能完成更新检查".into()))
}

#[cfg(all(test, any(target_os = "windows", target_os = "macos")))]
async fn check_desktop_updater<R: tauri::Runtime>(
    app: &AppHandle<R>,
    proxy_mode: &ProxyMode,
    has_system_proxy: bool,
    endpoints_override: Option<Vec<tauri::Url>>,
    on_before_exit: Option<tokio_util::sync::CancellationToken>,
) -> Result<(Option<tauri_plugin_updater::Update>, UpdaterProxyStrategy), String> {
    check_desktop_updater_ordered(
        app,
        proxy_mode,
        has_system_proxy,
        false,
        endpoints_override,
        on_before_exit,
    )
    .await
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
async fn check_desktop_updater_ordered<R: tauri::Runtime>(
    app: &AppHandle<R>,
    proxy_mode: &ProxyMode,
    has_system_proxy: bool,
    prefer_system_first: bool,
    endpoints_override: Option<Vec<tauri::Url>>,
    on_before_exit: Option<tokio_util::sync::CancellationToken>,
) -> Result<(Option<tauri_plugin_updater::Update>, UpdaterProxyStrategy), String> {
    let passes = plan_updater_passes_ordered(proxy_mode, has_system_proxy, prefer_system_first)?;
    check_desktop_updater_with_passes(app, passes, endpoints_override, on_before_exit).await
}

#[tauri::command]
pub async fn check_app_update(
    app: AppHandle,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<AppUpdateInfo, String> {
    let current_version = app.package_info().version.to_string();
    let proxy_mode = state
        .get_settings_sync()
        .map(|s| s.proxy_mode)
        .unwrap_or_default();

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = app;
        sanitize_ui_result(
            check_readonly_release_manifest(&current_version, &proxy_mode, None).await,
        )
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        if current_updater_capability(state.is_sandbox())
            == AppUpdaterCapability::ReadOnlyReleaseNotify
        {
            return sanitize_ui_result(
                check_readonly_release_manifest(&current_version, &proxy_mode, None).await,
            );
        }
        let has_sys_proxy = tokio::task::spawn_blocking(has_effective_system_proxy)
            .await
            .unwrap_or(false);
        let prefer_sys = state.prefer_system_updater.load(Ordering::SeqCst);
        let (update, used_strategy) = sanitize_ui_result(
            check_desktop_updater_ordered(&app, &proxy_mode, has_sys_proxy, prefer_sys, None, None).await,
        )?;
        state.prefer_system_updater.store(
            matches!(proxy_mode, ProxyMode::DirectFirstAuto)
                && used_strategy == UpdaterProxyStrategy::System,
            Ordering::SeqCst,
        );
        if let Some(u) = update {
            let release_url = format!(
                "https://github.com/Aw999Lab/bcm-terminal/releases/tag/v{}",
                u.version.trim_start_matches('v')
            );
            Ok(AppUpdateInfo {
                supported: true,
                update_available: true,
                current_version,
                latest_version: Some(u.version),
                release_notes: u.body,
                published_at: u.date.map(|d| d.to_string()),
                release_url,
            })
        } else {
            Ok(AppUpdateInfo {
                supported: true,
                update_available: false,
                current_version,
                latest_version: None,
                release_notes: None,
                published_at: None,
                release_url: GITHUB_RELEASES_LATEST_URL.to_string(),
            })
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
const OVERALL_UPDATE_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(240);

#[cfg(any(target_os = "windows", target_os = "macos"))]
struct UpdateProgressThrottle {
    last_emitted_pct: i64,
    last_emitted_bytes: u64,
    last_emitted_at: Option<Instant>,
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl UpdateProgressThrottle {
    const UNKNOWN_TOTAL_MIN_BYTES_DELTA: u64 = 64 * 1024;
    const UNKNOWN_TOTAL_MIN_INTERVAL: Duration = Duration::from_millis(100);

    fn new() -> Self {
        Self {
            last_emitted_pct: -1,
            last_emitted_bytes: 0,
            last_emitted_at: None,
        }
    }

    fn should_emit(&mut self, done: u64, pct: Option<u8>, now: Instant) -> bool {
        let pct_i64 = pct.map(i64::from).unwrap_or(-2);
        let emit = if pct_i64 >= 0 {
            self.last_emitted_pct != pct_i64
        } else {
            self.last_emitted_at.is_none_or(|prev| {
                done.saturating_sub(self.last_emitted_bytes) >= Self::UNKNOWN_TOTAL_MIN_BYTES_DELTA
                    || now.saturating_duration_since(prev) >= Self::UNKNOWN_TOTAL_MIN_INTERVAL
            })
        };
        if emit {
            self.last_emitted_pct = pct_i64;
            self.last_emitted_bytes = done;
            self.last_emitted_at = Some(now);
        }
        emit
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
async fn await_download_with_phase_timeout<F>(
    timeout_dur: Duration,
    download_finished: &std::sync::atomic::AtomicBool,
    finished_rx: Option<watch::Receiver<bool>>,
    fut: F,
) -> Result<(), (tauri_plugin_updater::Error, bool)>
where
    F: std::future::Future<Output = Result<(), tauri_plugin_updater::Error>>,
{
    tokio::pin!(fut);
    let sleep = tokio::time::sleep(timeout_dur);
    tokio::pin!(sleep);
    let mut rx = finished_rx;
    if !download_finished.load(Ordering::SeqCst) {
        tokio::select! {
            biased;
            res = &mut fut => {
                let done = download_finished.load(Ordering::SeqCst);
                return res.map_err(|e| (e, done));
            }
            _ = async {
                match rx.as_mut() {
                    Some(r) => {
                        if r.wait_for(|&d| d).await.is_err() {
                            std::future::pending::<()>().await;
                        }
                    }
                    None => std::future::pending::<()>().await,
                }
            } => {}
            _ = &mut sleep => {
                if !download_finished.load(Ordering::SeqCst) {
                    return Err((
                        tauri_plugin_updater::Error::Network("download update timed out".to_string()),
                        false,
                    ));
                }
            }
        }
    }
    match fut.await {
        Ok(()) => Ok(()),
        Err(err) => Err((err, true)),
    }
}

#[cfg(all(test, any(target_os = "windows", target_os = "macos")))]
async fn await_download_with_overall_timeout<F>(
    timeout_dur: Duration,
    download_finished: &std::sync::atomic::AtomicBool,
    fut: F,
) -> Result<(), (tauri_plugin_updater::Error, bool)>
where
    F: std::future::Future<Output = Result<(), tauri_plugin_updater::Error>>,
{
    await_download_with_phase_timeout(timeout_dur, download_finished, None, fut).await
}

#[cfg(all(desktop, not(target_os = "linux")))]
async fn run_desktop_download_and_install(
    update: tauri_plugin_updater::Update,
    app: &AppHandle,
) -> Result<(), (tauri_plugin_updater::Error, bool)> {
    let downloaded = Arc::new(AtomicU64::new(0));
    let total_known = Arc::new(Mutex::new(None::<u64>));
    let throttle = Arc::new(Mutex::new(UpdateProgressThrottle::new()));
    let download_finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (finished_tx, finished_rx) = watch::channel(false);
    let app_for_progress = app.clone();
    let app_for_finish = app.clone();
    let downloaded_for_finish = Arc::clone(&downloaded);
    let total_for_progress = Arc::clone(&total_known);
    let total_for_finish = Arc::clone(&total_known);
    let download_finished_cb = Arc::clone(&download_finished);

    let fut = update.download_and_install(
        move |chunk_len, content_len| {
            let done = downloaded.fetch_add(chunk_len as u64, Ordering::Relaxed)
                + chunk_len as u64;
            if let Some(total) = content_len {
                if let Ok(mut g) = total_for_progress.lock() {
                    *g = Some(total);
                }
            }
            let pct = content_len
                .filter(|&total| total > 0)
                .map(|total| ((done.saturating_mul(100)) / total).min(100) as u8);
            let should_emit = throttle
                .lock()
                .map(|mut t| t.should_emit(done, pct, Instant::now()))
                .unwrap_or(false);
            if should_emit {
                let _ = app_for_progress.emit(
                    "app-update-progress",
                    AppUpdateProgress {
                        downloaded_bytes: done,
                        total_bytes: content_len,
                        percent: pct,
                    },
                );
            }
        },
        move || {
            download_finished_cb.store(true, Ordering::SeqCst);
            let _ = finished_tx.send(true);
            let done = downloaded_for_finish.load(Ordering::Relaxed);
            let total = total_for_finish.lock().ok().and_then(|g| *g);
            let _ = app_for_finish.emit(
                "app-update-progress",
                AppUpdateProgress {
                    downloaded_bytes: done,
                    total_bytes: total,
                    percent: Some(100),
                },
            );
        },
    );
    await_download_with_phase_timeout(
        OVERALL_UPDATE_DOWNLOAD_TIMEOUT,
        download_finished.as_ref(),
        Some(finished_rx),
        fut,
    )
    .await
}

#[cfg(any(all(test, any(target_os = "windows", target_os = "macos")), target_os = "macos"))]
fn can_auto_restart_from_current_binary<T, E: std::fmt::Display>(
    current_bin_res: Result<T, E>,
) -> Result<(), String> {
    current_bin_res.map(|_| ()).map_err(|err| {
        eprintln!("[bcm-app] macOS auto-restart unavailable ({err})");
        "新版本已安装完成，但检测到当前经由符号链接路径启动，无法自动重启；请手动退出并重新打开 BCM Terminal 完成切换"
            .to_string()
    })
}

#[tauri::command]
pub async fn install_app_update(
    app: AppHandle,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<bool, String> {
    if state.is_sandbox() {
        return Err(
            "试用分身沙盒模式下已禁止端内在线更新，避免覆盖正式版安装目录，请退出分身或前往 GitHub Releases 手动下载"
                .into(),
        );
    }

    #[cfg(not(desktop))]
    {
        let _ = app;
        Err("移动端请前往 GitHub Releases 下载最新 APK 覆盖安装（本地配置将完整保留）".into())
    }

    #[cfg(target_os = "linux")]
    {
        let _ = app;
        Err("Linux 版暂不支持端内静默安装，请前往 GitHub Releases 下载最新 .deb 安装包或独立二进制覆盖升级（本地配置将完整保留）".into())
    }

    #[cfg(all(desktop, not(target_os = "linux")))]
    {
        #[cfg(target_os = "windows")]
        if !matches!(
            tauri::utils::platform::bundle_type(),
            Some(tauri::utils::config::BundleType::Nsis)
                | Some(tauri::utils::config::BundleType::Msi)
        ) {
            return Err("当前运行的是 Windows 独立便携单文件版（.exe），端内安装会额外安装到系统目录造成双版本并存；请前往 GitHub Releases 下载新版便携 .exe 直接替换当前文件（本地配置与数据库完整保留）".into());
        }

        let _install_guard = try_begin_update_install(&state.update_install_in_flight)?;
        let proxy_mode = state
            .get_settings_sync()
            .map(|s| s.proxy_mode)
            .unwrap_or_default();
        let has_sys_proxy = tokio::task::spawn_blocking(has_effective_system_proxy)
            .await
            .unwrap_or(false);
        let prefer_sys = state.prefer_system_updater.load(Ordering::SeqCst);
        let (Some(update), used_strategy) = sanitize_ui_result(
            check_desktop_updater_ordered(
                &app,
                &proxy_mode,
                has_sys_proxy,
                prefer_sys,
                None,
                Some(state.shutdown.clone()),
            )
            .await,
        )?
        else {
            return Ok(false);
        };
        state.prefer_system_updater.store(
            matches!(proxy_mode, ProxyMode::DirectFirstAuto)
                && used_strategy == UpdaterProxyStrategy::System,
            Ordering::SeqCst,
        );

        if let Err((err, finished_download)) =
            run_desktop_download_and_install(update, &app).await
        {
            #[cfg(target_os = "windows")]
            if state.is_tray_available() && app.tray_by_id("main-tray").is_none() {
                let _ = crate::ensure_desktop_tray(&app, state.shutdown.clone());
            }
            let Some(fallback_strategy) = plan_download_fallback_strategy(
                &proxy_mode,
                &used_strategy,
                has_sys_proxy,
                is_retryable_download_error(&err, finished_download),
            ) else {
                return Err(sanitize_error_for_ui(&format_updater_error_zh_with_phase(
                    "下载并安装更新失败",
                    &err,
                    finished_download,
                )));
            };
            let _ = app.emit(
                "app-update-progress",
                AppUpdateProgress {
                    downloaded_bytes: 0,
                    total_bytes: None,
                    percent: Some(0),
                },
            );
            let (Some(fallback_update), _) = sanitize_ui_result(
                check_desktop_updater_with_passes(
                    &app,
                    vec![fallback_strategy.clone()],
                    None,
                    Some(state.shutdown.clone()),
                )
                .await,
            )?
            else {
                return Ok(false);
            };
            run_desktop_download_and_install(fallback_update, &app)
                .await
                .map_err(|(e, done)| {
                    #[cfg(target_os = "windows")]
                    if state.is_tray_available() && app.tray_by_id("main-tray").is_none() {
                        let _ = crate::ensure_desktop_tray(&app, state.shutdown.clone());
                    }
                    sanitize_error_for_ui(&format_updater_error_zh_with_phase(
                        "下载并安装更新失败",
                        &e,
                        done,
                    ))
                })?;
            state.prefer_system_updater.store(
                fallback_strategy == UpdaterProxyStrategy::System,
                Ordering::SeqCst,
            );
        }

        #[cfg(not(target_os = "windows"))]
        {
            #[cfg(target_os = "macos")]
            can_auto_restart_from_current_binary(tauri::process::current_binary(&app.env()))?;

            let storage = state.active_storage();
            let shutdown = state.shutdown.clone();
            shutdown.cancel();
            let checkpoint_res = tokio::time::timeout(
                Duration::from_millis(800),
                tokio::task::spawn_blocking(move || {
                    crate::shutdown_and_checkpoint_storage(
                        &shutdown,
                        storage.as_ref(),
                        Duration::from_millis(60),
                    )
                }),
            )
            .await;
            match checkpoint_res {
                Ok(Ok(Ok(()))) => {
                    state
                        .exit_checkpoint_completed
                        .store(true, Ordering::SeqCst);
                }
                Ok(Ok(Err(err))) => {
                    eprintln!("[bcm-app] pre-restart WAL checkpoint failed: {err}");
                }
                Ok(Err(join_err)) => {
                    eprintln!("[bcm-app] pre-restart WAL checkpoint panicked: {join_err}");
                }
                Err(_) => {
                    eprintln!("[bcm-app] pre-restart WAL checkpoint timed out after 800ms");
                }
            }
            app.request_restart();
            Ok(true)
        }

        #[cfg(target_os = "windows")]
        {
            Ok(true)
        }
    }
}

impl AppCoreState {
    pub async fn append_strategy_log(&self, level: &str, symbol: &str, message: String) {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let safe_message = sanitize_error_for_ui(&message);
        let mut logs = self.strategy_logs.write().await;
        logs.push_front(StrategyLogEntry {
            timestamp_ms: now_ms,
            level: level.to_string(),
            symbol: symbol.to_string(),
            message: safe_message,
        });
        while logs.len() > 80 {
            logs.pop_back();
        }
    }

    async fn write_strategy_snapshot_to_storage(
        &self,
        cfg: &StrategyConfig,
        port: &PaperPortfolio,
    ) -> Result<(), String> {
        let cfg_json = serde_json::to_string(cfg).map_err(|e| e.to_string())?;
        let port_json = serde_json::to_string(port).map_err(|e| e.to_string())?;
        let storage = self.active_storage();
        tokio::task::spawn_blocking(move || {
            storage
                .save_strategy_state(&cfg_json, &port_json)
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("策略状态写盘任务异常: {e}"))?
    }

    pub async fn persist_strategy_state(&self) -> Result<(), String> {
        let _op_guard = self.strategy_op_lock.lock().await;
        self.ensure_db_writable()?;
        if self.strategy_persistence_locked.load(Ordering::SeqCst) {
            return Err("策略启动加载异常，已锁定磁盘写回以保护原存档不被默认值覆盖；请先重置模拟盘".into());
        }
        let cfg = self.strategy_config.read().await.clone();
        let port = self.paper_portfolio.read().await.clone();
        self.write_strategy_snapshot_to_storage(&cfg, &port).await
    }

    pub async fn get_futures_specs_snapshot(&self) -> HashMap<String, SymbolTradeSpec> {
        let cached = self.futures_specs_cache.read().await.clone();
        if !cached.is_empty() {
            return cached;
        }
        let client = self.futures_client().await;
        client.get_or_fetch_exchange_specs().await.unwrap_or_default()
    }

    pub async fn get_strategy_dashboard_state(&self) -> StrategyDashboardState {
        let mut portfolio = self.paper_portfolio.read().await.clone();
        if let Some(reason) = portfolio.circuit_breaker_reason.as_deref() {
            portfolio.circuit_breaker_reason = Some(sanitize_error_for_ui(reason));
        }
        let attribution = Some(compute_trade_attribution(&portfolio.closed_trades));
        StrategyDashboardState {
            config: self.strategy_config.read().await.clone(),
            portfolio,
            logs: self.strategy_logs.read().await.iter().cloned().collect(),
            attribution,
        }
    }

    pub async fn save_strategy_config_sync(
        &self,
        config: StrategyConfig,
    ) -> Result<StrategyDashboardState, String> {
        self.save_strategy_config_with_testnet_url(config, None).await
    }

    pub(crate) async fn save_strategy_config_with_testnet_url(
        &self,
        config: StrategyConfig,
        testnet_base_url: Option<&str>,
    ) -> Result<StrategyDashboardState, String> {
        self.ensure_db_writable()?;
        if self.strategy_persistence_locked.load(Ordering::SeqCst) {
            return Err("策略启动加载异常，已锁定配置写入以保护原磁盘存档；请先点击「重置模拟盘 / 解除熔断」".into());
        }
        if config.ai_filter.enabled || !config.ai_filter.endpoint_url.trim().is_empty() {
            bcm_strategy::validate_ai_endpoint_url(&config.ai_filter.endpoint_url)?;
        }
        let model_trimmed = config.ai_filter.model.trim();
        if config.ai_filter.enabled && model_trimmed.is_empty() {
            return Err("启用 AI 行情过滤时，AI 模型名称不能为空".into());
        }
        if model_trimmed.chars().count() > 128 || config.ai_filter.model.chars().any(char::is_control) {
            return Err("AI 模型名称长度不得超过 128 个字符且不可包含控制字符".into());
        }
        let clean = RiskGuard::sanitize_config(config);
        let mut migrated_preset_positions = false;
        let mut migrated_tp_symbols: Vec<String> = Vec::new();
        let mut preset_migrate_log: Option<String> = None;
        let target_epoch: u64;
        {
            let _op_guard = self.strategy_op_lock.lock().await;
            let entry_epoch = self.strategy_epoch.load(Ordering::SeqCst);
            let (next_cfg, mut next_paper, prev_preset) = {
                let cfg_guard = self.strategy_config.read().await;
                let paper_guard = self.paper_portfolio.read().await;
                if clean.auto_enabled && paper_guard.kill_switch_triggered {
                    return Err("Kill Switch 已激活，请先点击「重置模拟盘 / 解除熔断」后再启动".into());
                }
                let prev_mode = cfg_guard.mode;
                let mode_changed = prev_mode != clean.mode;
                let has_pending_closes = !paper_guard.pending_testnet_closes.is_empty();
                if mode_changed && (!paper_guard.open_positions.is_empty() || has_pending_closes) {
                    let open_syms: Vec<String> = paper_guard
                        .open_positions
                        .iter()
                        .map(|p| p.symbol.clone())
                        .collect();
                    let pending_syms = paper_guard.pending_testnet_closes.clone();
                    let msg = match (prev_mode, clean.mode) {
                        (ExecutionMode::Paper, ExecutionMode::BinanceTestnet)
                            if !open_syms.is_empty() =>
                        {
                            format!(
                                "本地模拟盘仍有 {} 个未平仓位（{}），切换至币安测试网 Testnet 前请先点击「紧急一键全平」平仓后再切换",
                                open_syms.len(),
                                open_syms.join("、")
                            )
                        }
                        (ExecutionMode::BinanceTestnet, ExecutionMode::Paper)
                            if !open_syms.is_empty() && !pending_syms.is_empty() =>
                        {
                            format!(
                                "Testnet 托管账本仍有 {} 个未平仓位（{}）及 {} 个待补平标的（{}），切回本地模拟盘前请先点击「紧急一键全平」平仓并解除绑定",
                                open_syms.len(),
                                open_syms.join("、"),
                                pending_syms.len(),
                                pending_syms.join("、")
                            )
                        }
                        (ExecutionMode::BinanceTestnet, ExecutionMode::Paper)
                            if !open_syms.is_empty() =>
                        {
                            format!(
                                "Testnet 托管账本仍有 {} 个未平仓位（{}），切回本地模拟盘前请先点击「紧急一键全平」平仓并解除绑定",
                                open_syms.len(),
                                open_syms.join("、")
                            )
                        }
                        (ExecutionMode::BinanceTestnet, ExecutionMode::Paper)
                            if !pending_syms.is_empty() =>
                        {
                            format!(
                                "Testnet 仍有 {} 个待补平标的队列未完成（{}），切回本地模拟盘前请等待自动补平或点击「紧急一键全平」清理后再切换",
                                pending_syms.len(),
                                pending_syms.join("、")
                            )
                        }
                        _ => format!(
                            "当前仍有未完成的 Testnet 待补平队列（{}），请先清理后再切换执行模式",
                            pending_syms.join("、")
                        ),
                    };
                    return Err(msg);
                }
                (cfg_guard.clone(), paper_guard.clone(), cfg_guard.preset)
            };

            let prev_mode = next_cfg.mode;
            let mode_changed = prev_mode != clean.mode;
            let interval_changed = next_cfg.interval != clean.interval;
            let preset_changed = next_cfg.preset != clean.preset;
            let now_day = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0)
                / 86_400_000;
            let committed_cfg = clean.clone();
            if interval_changed || mode_changed || preset_changed {
                next_paper.last_bar_open_time_ms.clear();
                if preset_changed && !next_paper.open_positions.is_empty() {
                    for pos in &mut next_paper.open_positions {
                        pos.take_profit_price = None;
                        migrated_tp_symbols.push(pos.symbol.clone());
                    }
                    migrated_preset_positions = true;
                }
                if mode_changed {
                    let was_testnet_synced = next_paper.testnet_balance_synced;
                    next_paper.testnet_balance_synced = false;
                    next_paper.testnet_unpnl_in_avail = 0.0;
                    next_paper.testnet_cross_unpnl_tracked = false;
                    next_paper.testnet_external_locked_usdt = 0.0;
                    if prev_mode == ExecutionMode::Paper
                        && clean.mode == ExecutionMode::BinanceTestnet
                    {
                        next_paper.paper_saved_ledger = Some(PaperLedgerSnapshot {
                            day_bucket: next_paper.last_day_bucket,
                            available_margin_usdt: next_paper.available_margin_usdt,
                            daily_anchor_equity_usdt: next_paper.daily_anchor_equity_usdt,
                            circuit_breaker_reason: if next_paper.kill_switch_triggered {
                                None
                            } else {
                                next_paper.circuit_breaker_reason.clone()
                            },
                            persistent_breaker_lock: !next_paper.kill_switch_triggered
                                && next_paper.has_persistent_breaker_lock(),
                        });
                        if let Some(saved_tn) = next_paper
                            .testnet_saved_ledger
                            .as_ref()
                            .filter(|s| {
                                let s_persistent = s.persistent_breaker_lock
                                    || s.circuit_breaker_reason.as_deref().is_some_and(
                                        PaperPortfolio::is_persistent_system_breaker_reason,
                                    );
                                (s.day_bucket >= now_day || s_persistent)
                                    && s.daily_anchor_equity_usdt.is_finite()
                                    && s.daily_anchor_equity_usdt > 0.0
                            })
                            .cloned()
                        {
                            next_paper.last_day_bucket = saved_tn.day_bucket;
                            next_paper.daily_anchor_equity_usdt = saved_tn.daily_anchor_equity_usdt;
                        }
                        if !next_paper.kill_switch_triggered {
                            next_paper.circuit_breaker_reason = next_paper
                                .testnet_saved_breaker
                                .as_ref()
                                .filter(|(d, r)| {
                                    *d >= now_day
                                        || next_paper.testnet_saved_breaker_persistent
                                        || PaperPortfolio::is_persistent_system_breaker_reason(r)
                                })
                                .map(|(_, r)| r.clone())
                                .or_else(|| {
                                    next_paper
                                        .testnet_saved_ledger
                                        .as_ref()
                                        .filter(|s| {
                                            s.day_bucket >= now_day
                                                || s.persistent_breaker_lock
                                                || s.circuit_breaker_reason.as_deref().is_some_and(
                                                    PaperPortfolio::is_persistent_system_breaker_reason,
                                                )
                                        })
                                        .and_then(|s| s.circuit_breaker_reason.clone())
                                });
                            next_paper.persistent_breaker_lock =
                                next_paper.circuit_breaker_reason.is_some()
                                    && (next_paper.testnet_saved_breaker_persistent
                                        || next_paper
                                            .testnet_saved_ledger
                                            .as_ref()
                                            .is_some_and(|s| s.persistent_breaker_lock)
                                        || next_paper
                                            .circuit_breaker_reason
                                            .as_deref()
                                            .is_some_and(
                                                PaperPortfolio::is_persistent_system_breaker_reason,
                                            ));
                            next_paper.last_breaker_day_bucket =
                                next_paper.circuit_breaker_reason.as_ref().map(|_| now_day);
                        }
                    } else if prev_mode == ExecutionMode::BinanceTestnet
                        && clean.mode == ExecutionMode::Paper
                    {
                        if was_testnet_synced {
                            next_paper.testnet_saved_ledger = Some(PaperLedgerSnapshot {
                                day_bucket: next_paper.last_day_bucket,
                                available_margin_usdt: next_paper.available_margin_usdt,
                                daily_anchor_equity_usdt: next_paper.daily_anchor_equity_usdt,
                                circuit_breaker_reason: if next_paper.kill_switch_triggered {
                                    None
                                } else {
                                    next_paper.circuit_breaker_reason.clone()
                                },
                                persistent_breaker_lock: !next_paper.kill_switch_triggered
                                    && next_paper.has_persistent_breaker_lock(),
                            });
                        }
                        if !next_paper.kill_switch_triggered {
                            if let Some(reason) = next_paper.circuit_breaker_reason.clone() {
                                next_paper.testnet_saved_breaker_persistent =
                                    next_paper.has_persistent_breaker_lock();
                                next_paper.testnet_saved_breaker =
                                    Some((next_paper.last_day_bucket, reason));
                            } else {
                                next_paper.testnet_saved_breaker = None;
                                next_paper.testnet_saved_breaker_persistent = false;
                            }
                            next_paper.persistent_breaker_lock = false;
                        }
                        if let Some(saved) = next_paper.paper_saved_ledger.clone() {
                            next_paper.available_margin_usdt = saved.available_margin_usdt;
                            let saved_persistent = saved.persistent_breaker_lock
                                || saved
                                    .circuit_breaker_reason
                                    .as_deref()
                                    .is_some_and(PaperPortfolio::is_persistent_system_breaker_reason);
                            if saved.day_bucket >= now_day || saved_persistent {
                                next_paper.last_day_bucket = saved.day_bucket;
                                next_paper.daily_anchor_equity_usdt =
                                    saved.daily_anchor_equity_usdt;
                                if !next_paper.kill_switch_triggered {
                                    next_paper.circuit_breaker_reason =
                                        saved.circuit_breaker_reason;
                                    next_paper.persistent_breaker_lock =
                                        next_paper.circuit_breaker_reason.is_some()
                                            && saved_persistent;
                                    next_paper.last_breaker_day_bucket = next_paper
                                        .circuit_breaker_reason
                                        .as_ref()
                                        .map(|_| saved.day_bucket);
                                }
                            } else {
                                next_paper.last_day_bucket = now_day;
                                next_paper.daily_anchor_equity_usdt = saved.available_margin_usdt;
                                if !next_paper.kill_switch_triggered {
                                    next_paper.circuit_breaker_reason = None;
                                    next_paper.persistent_breaker_lock = false;
                                    next_paper.last_breaker_day_bucket = None;
                                }
                            }
                        } else {
                            next_paper.available_margin_usdt = clean.risk.initial_capital_usdt;
                            next_paper.daily_anchor_equity_usdt = clean.risk.initial_capital_usdt;
                            if !next_paper.kill_switch_triggered {
                                next_paper.circuit_breaker_reason = None;
                                next_paper.persistent_breaker_lock = false;
                                next_paper.last_breaker_day_bucket = None;
                            }
                        }
                        next_paper.refresh_equity();
                    } else {
                        if !next_paper.kill_switch_triggered {
                            next_paper.circuit_breaker_reason = None;
                            next_paper.last_breaker_day_bucket = None;
                        }
                        if clean.mode == ExecutionMode::Paper {
                            next_paper.available_margin_usdt = clean.risk.initial_capital_usdt;
                            next_paper.daily_anchor_equity_usdt = clean.risk.initial_capital_usdt;
                            next_paper.refresh_equity();
                        }
                    }
                }
            } else {
                next_paper.prune_last_bar_symbols(&clean.symbols);
            }

            // Persist prepared state BEFORE mutating in-memory config, portfolio, or epoch.
            self.write_strategy_snapshot_to_storage(&committed_cfg, &next_paper)
                .await?;

            {
                // Lock order everywhere: strategy_config -> paper_portfolio, zero .await inside.
                let mut cfg_guard = self.strategy_config.write().await;
                let mut paper = self.paper_portfolio.write().await;
                if self.strategy_epoch.load(Ordering::SeqCst) != entry_epoch {
                    return Err("操作期间检测到策略状态被紧急终止或并发重置，已中止写回以保留当前安全状态".into());
                }
                *cfg_guard = committed_cfg;
                *paper = next_paper;
            }
            self.testnet_failed_bar_guard.write().await.clear();
            target_epoch = self.bump_strategy_epoch();
            if migrated_preset_positions {
                preset_migrate_log = Some(format!(
                    "切换策略预设（{} -> {}）：已清空 K 线缓存并清除旧持仓预设止盈目标，现有硬止损继续保留",
                    prev_preset.label_zh(),
                    clean.preset.label_zh()
                ));
            }
        }
        if migrated_preset_positions {
            if let Some(msg) = preset_migrate_log {
                self.append_strategy_log("WARN", "SYSTEM", msg).await;
            }
            if clean.mode == ExecutionMode::BinanceTestnet && !self.is_sandbox() {
                let storage_for_secrets = self.active_storage();
                let creds_res = tokio::task::spawn_blocking(move || {
                    (
                        storage_for_secrets
                            .get_secret("binance_testnet_api_key")
                            .map_err(|e| e.to_string()),
                        storage_for_secrets
                            .get_secret("binance_testnet_api_secret")
                            .map_err(|e| e.to_string()),
                    )
                })
                .await;
                let mut failed_tp_syms: Vec<String> = Vec::new();
                let mut cancelled_tp_syms: Vec<String> = Vec::new();
                if let Ok((Ok(Some(k)), Ok(Some(s)))) = creds_res {
                    let proxy_mode = self
                        .get_settings_sync()
                        .map(|st| st.proxy_mode)
                        .unwrap_or_default();
                    match TestnetExecutor::new_with_proxy_async(testnet_base_url, &proxy_mode).await {
                        Ok(exec) => {
                            for sym in &migrated_tp_symbols {
                                if self.strategy_epoch.load(Ordering::SeqCst) != target_epoch {
                                    break;
                                }
                                match exec.cancel_take_profit_orders(&k, &s, sym).await {
                                    Ok(cancelled) => {
                                        cancelled_tp_syms.push(sym.clone());
                                        if cancelled > 0 {
                                            self.append_strategy_log(
                                                "INFO",
                                                sym,
                                                format!(
                                                    "切换策略预设已同步撤销 Testnet {cancelled} 笔旧止盈单 (TAKE_PROFIT_MARKET)，保留硬止损保护"
                                                ),
                                            )
                                            .await;
                                        }
                                    }
                                    Err(err) => {
                                        failed_tp_syms.push(sym.clone());
                                        self.append_strategy_log(
                                            "WARN",
                                            sym,
                                            format!(
                                                "切换策略预设已清除本地止盈，但撤销 Testnet 旧止盈单失败（将在策略周期自动重试）: {err}"
                                            ),
                                        )
                                        .await;
                                    }
                                }
                            }
                        }
                        Err(err) => {
                            failed_tp_syms.extend(migrated_tp_symbols.iter().cloned());
                            self.append_strategy_log(
                                "WARN",
                                "TESTNET",
                                format!(
                                    "切换策略预设已清除本地止盈，但初始化 Testnet 执行器撤单失败（将在策略周期自动重试）: {err}"
                                ),
                            )
                            .await;
                        }
                    }
                }
                if self.strategy_epoch.load(Ordering::SeqCst) == target_epoch
                    && (!cancelled_tp_syms.is_empty() || !failed_tp_syms.is_empty())
                {
                    let _op_guard = self.strategy_op_lock.lock().await;
                    if self.strategy_epoch.load(Ordering::SeqCst) == target_epoch {
                        let (next_cfg, next_paper) = {
                            let cfg_r = self.strategy_config.read().await.clone();
                            let mut paper_c = self.paper_portfolio.read().await.clone();
                            if !cancelled_tp_syms.is_empty() {
                                paper_c.remove_pending_testnet_tp_cancels(&cancelled_tp_syms);
                            }
                            if !failed_tp_syms.is_empty() {
                                paper_c.queue_pending_testnet_tp_cancels(&failed_tp_syms);
                            }
                            (cfg_r, paper_c)
                        };
                        match self
                            .write_strategy_snapshot_to_storage(&next_cfg, &next_paper)
                            .await
                        {
                            Ok(()) => {
                                let mut paper_w = self.paper_portfolio.write().await;
                                *paper_w = next_paper;
                            }
                            Err(err) => {
                                self.append_strategy_log(
                                    "WARN",
                                    "TESTNET",
                                    format!("更新 Testnet 待撤止盈队列写盘失败: {err}"),
                                )
                                .await;
                            }
                        }
                    }
                }
            }
        }
        self.append_strategy_log(
            "INFO",
            "SYSTEM",
            format!(
                "已更新自动策略配置: 模式={}, 预设={}, 托管={}",
                clean.mode.label_zh(),
                clean.preset.label_zh(),
                if clean.auto_enabled { "开启" } else { "关闭" }
            ),
        )
        .await;
        Ok(self.get_strategy_dashboard_state().await)
    }

    pub async fn reset_paper_portfolio_sync(
        &self,
        initial_capital_usdt: f64,
    ) -> Result<StrategyDashboardState, String> {
        self.ensure_db_writable()?;
        let _op_guard = self.strategy_op_lock.lock().await;
        let entry_epoch = self.strategy_epoch.load(Ordering::SeqCst);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let mut next_cfg = {
            let cfg_guard = self.strategy_config.read().await;
            let paper_guard = self.paper_portfolio.read().await;
            if cfg_guard.mode == ExecutionMode::BinanceTestnet && cfg_guard.auto_enabled {
                return Err(
                    "当前处于币安测试网 (Testnet) 自动托管运行中，禁止直接重置基准；请先点击「仅保存配置 / 停止托管」或「紧急一键全平」停机后再重置"
                        .into(),
                );
            }
            if !paper_guard.open_positions.is_empty()
                || !paper_guard.pending_testnet_closes.is_empty()
            {
                let open_syms: Vec<String> = paper_guard
                    .open_positions
                    .iter()
                    .map(|p| p.symbol.clone())
                    .collect();
                let pending_syms = &paper_guard.pending_testnet_closes;
                let scope = if cfg_guard.mode == ExecutionMode::BinanceTestnet {
                    "Testnet 托管账本"
                } else {
                    "模拟盘账本"
                };
                if !open_syms.is_empty() && !pending_syms.is_empty() {
                    return Err(format!(
                        "{scope}仍有 {} 个未平仓位（{}）及 {} 个待补平标的（{}），禁止直接重置并抹除持仓；请先点击「紧急一键全平」平仓并等待补平完成后再重置",
                        open_syms.len(),
                        open_syms.join("、"),
                        pending_syms.len(),
                        pending_syms.join("、")
                    ));
                }
                if !open_syms.is_empty() {
                    return Err(format!(
                        "{scope}仍有 {} 个未平仓位（{}），禁止直接重置并抹除持仓；请先点击「紧急一键全平」平仓后再重置",
                        open_syms.len(),
                        open_syms.join("、")
                    ));
                }
                return Err(format!(
                    "{scope}仍有 {} 个 Testnet 待补平标的队列未完成（{}），禁止直接重置；请等待自动补平或点击「紧急一键全平」清理后再重置",
                    pending_syms.len(),
                    pending_syms.join("、")
                ));
            }
            cfg_guard.clone()
        };
        next_cfg.risk.initial_capital_usdt = initial_capital_usdt;
        next_cfg = RiskGuard::sanitize_config(next_cfg);
        let cap = next_cfg.risk.initial_capital_usdt;
        let next_paper = PaperPortfolio::new(cap, now_ms);

        // Persist first BEFORE unlocking strategy_persistence_locked or mutating in-memory state.
        self.write_strategy_snapshot_to_storage(&next_cfg, &next_paper)
            .await?;

        let reset_mode = next_cfg.mode;
        {
            let mut cfg = self.strategy_config.write().await;
            let mut paper = self.paper_portfolio.write().await;
            if self.strategy_epoch.load(Ordering::SeqCst) != entry_epoch {
                return Err("重置期间检测到策略状态被紧急终止或并发更新，已中止写回以保留当前安全状态".into());
            }
            *cfg = next_cfg;
            *paper = next_paper;
        }
        self.testnet_failed_bar_guard.write().await.clear();
        self.strategy_persistence_locked.store(false, Ordering::SeqCst);
        self.bump_strategy_epoch();
        let reset_log_msg = if reset_mode == ExecutionMode::BinanceTestnet {
            format!("已重置 Testnet 风控基准至 {cap:.2} USDT 并解除 Kill Switch 熔断")
        } else {
            format!("已重置模拟盘账户至 {cap:.2} USDT 并解除 Kill Switch 熔断")
        };
        self.append_strategy_log("INFO", "SYSTEM", reset_log_msg)
            .await;
        Ok(self.get_strategy_dashboard_state().await)
    }

    pub async fn trigger_strategy_kill_switch_sync(&self) -> Result<StrategyDashboardState, String> {
        self.trigger_strategy_kill_switch_with_testnet_url(None)
            .await
    }

    pub(crate) async fn trigger_strategy_kill_switch_with_testnet_url(
        &self,
        testnet_base_url: Option<&str>,
    ) -> Result<StrategyDashboardState, String> {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let (cfg, closed_paper, open_syms, pending_closes, ks_epoch) = {
            let mut guard = self.strategy_config.write().await;
            let mut paper = self.paper_portfolio.write().await;
            let ks_epoch = self.bump_strategy_epoch();
            guard.auto_enabled = false;
            let syms: Vec<String> = paper
                .open_positions
                .iter()
                .map(|p| p.symbol.clone())
                .collect();
            let pending = paper.pending_testnet_closes.clone();
            let closed = paper.emergency_close_all("用户触发紧急一键全平 (Kill Switch)", now_ms);
            (guard.clone(), closed, syms, pending, ks_epoch)
        };
        {
            // Maintain global lock ordering (strategy_cycle_lock -> strategy_op_lock) and never
            // hold one lock while acquiring the other.
            let _cycle_guard = self.strategy_cycle_lock.lock().await;
        }
        {
            let _op_guard = self.strategy_op_lock.lock().await;
        }
        self.testnet_failed_bar_guard.write().await.clear();
        self.append_strategy_log(
            "WARN",
            "SYSTEM",
            format!("触发紧急 Kill Switch：已停止自动托管并平掉 {closed_paper} 个模拟持仓"),
        )
        .await;

        let mut testnet_close_err: Option<String> = None;
        let mut testnet_actions: Vec<String> = Vec::new();
        if cfg.mode == ExecutionMode::BinanceTestnet && !self.is_sandbox() {
            let storage = self.active_storage();
            let (key_res, sec_res) = tokio::task::spawn_blocking(move || {
                (
                    storage.get_secret("binance_testnet_api_key"),
                    storage.get_secret("binance_testnet_api_secret"),
                )
            })
            .await
            .map_err(|e| format!("读取 Testnet 密钥任务异常: {e}"))?;
            match (key_res, sec_res) {
                (Ok(Some(key)), Ok(Some(sec))) => {
                    let specs = tokio::time::timeout(
                        Duration::from_secs(2),
                        self.get_futures_specs_snapshot(),
                    )
                    .await
                    .unwrap_or_default();
                    let mut cancel_syms = cfg.symbols.clone();
                    cancel_syms.extend(open_syms);
                    cancel_syms.extend(pending_closes.clone());
                    let proxy_mode = self
                        .get_settings_sync()
                        .map(|s| s.proxy_mode)
                        .unwrap_or_default();
                    match TestnetExecutor::new_with_proxy_async(testnet_base_url, &proxy_mode).await {
                        Ok(exec) => {
                            match exec
                                .emergency_close_all(&key, &sec, &cancel_syms, &specs)
                                .await
                            {
                                Ok(actions) => {
                                    testnet_actions = actions;
                                }
                                Err(err) => {
                                    testnet_close_err = Some(err);
                                }
                            }
                        }
                        Err(err) => {
                            testnet_close_err = Some(err);
                        }
                    }
                }
                (Err(_err), _) | (_, Err(_err)) => {
                    testnet_close_err = Some("Testnet API 密钥无法解密，请重新保存并核查持仓".to_string());
                }
                _ => {}
            }
        }

        for act in testnet_actions {
            self.append_strategy_log("WARN", "TESTNET", act).await;
        }
        if let Some(ref err) = testnet_close_err {
            let safe_err = sanitize_error_for_ui(err);
            self.append_strategy_log(
                "ERROR",
                "TESTNET",
                format!("Testnet Kill Switch 清仓报错: {safe_err}"),
            )
            .await;
        }

        let mut stale_epoch_skipped = false;
        let persist_res = {
            let _op_guard = self.strategy_op_lock.lock().await;
            if self.strategy_epoch.load(Ordering::SeqCst) != ks_epoch {
                stale_epoch_skipped = true;
                Ok(())
            } else {
                if testnet_close_err.is_none() && !pending_closes.is_empty() {
                    let mut paper = self.paper_portfolio.write().await;
                    paper.remove_pending_testnet_closes(&pending_closes);
                }
                if let Some(ref err) = testnet_close_err {
                    let safe_err = sanitize_error_for_ui(err);
                    let mut paper = self.paper_portfolio.write().await;
                    paper.trigger_persistent_circuit_breaker(format!(
                        "Testnet Kill Switch 清仓报错，请立即人工核查测试网持仓: {safe_err}"
                    ));
                }
                if let Err(e) = self.ensure_db_writable() {
                    Err(e)
                } else if self.strategy_persistence_locked.load(Ordering::SeqCst) {
                    Err("策略启动加载异常，已锁定磁盘写回以保护原存档不被默认值覆盖；请先重置模拟盘".into())
                } else {
                    let cur_cfg = self.strategy_config.read().await.clone();
                    let cur_port = self.paper_portfolio.read().await.clone();
                    self.write_strategy_snapshot_to_storage(&cur_cfg, &cur_port).await
                }
            }
        };
        if stale_epoch_skipped {
            self.append_strategy_log(
                "WARN",
                "SYSTEM",
                "Kill Switch 同步返回期间检测到策略配置或模拟盘已并发重置，已跳过旧状态写回以保留最新账本".into(),
            )
            .await;
        }
        if let Err(persist_err) = persist_res {
            let safe_persist = sanitize_error_for_ui(&persist_err);
            self.append_strategy_log(
                "ERROR",
                "SYSTEM",
                format!("紧急 Kill Switch 已在内存立即止损停机，但状态写盘失败（重启后可能恢复旧存档）: {safe_persist}"),
            )
            .await;
            if let Some(ref tn_err) = testnet_close_err {
                let safe_tn = sanitize_error_for_ui(tn_err);
                return Err(format!(
                    "模拟盘已立即在内存中停止并熔断，但 Testnet 清仓报错 ({safe_tn}) 且状态写盘失败: {safe_persist}"
                ));
            }
            return Err(format!(
                "模拟盘已立即在内存中停止并熔断，但状态写盘失败（重启后可能恢复旧存档）: {safe_persist}"
            ));
        }
        if let Some(ref err) = testnet_close_err {
            let safe_err = sanitize_error_for_ui(err);
            if stale_epoch_skipped {
                return Err(format!(
                    "Testnet Kill Switch 清仓报错，请立即人工检查测试网持仓（期间策略状态已被并发重置）: {safe_err}"
                ));
            }
            return Err(format!(
                "模拟盘已停止并熔断，但 Testnet 清仓报错，请立即人工检查测试网持仓: {safe_err}"
            ));
        }
        Ok(self.get_strategy_dashboard_state().await)
    }
    pub async fn run_strategy_backtest_sync(
        &self,
        symbol: &str,
        interval: &str,
        preset: StrategyPreset,
        limit: Option<usize>,
        risk: Option<StrategyRiskConfig>,
        event_catalyst: Option<EventCatalystConfig>,
    ) -> Result<BacktestReport, String> {
        self.run_strategy_backtest_with_options_sync(
            symbol,
            interval,
            preset,
            limit,
            risk,
            event_catalyst,
            None,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn run_strategy_backtest_with_options_sync(
        &self,
        symbol: &str,
        interval: &str,
        preset: StrategyPreset,
        limit: Option<usize>,
        risk: Option<StrategyRiskConfig>,
        event_catalyst: Option<EventCatalystConfig>,
        cost_multiplier: Option<f64>,
        walk_forward: Option<bool>,
    ) -> Result<BacktestReport, String> {
        let (sym, int, bars, spec) =
            fetch_closed_backtest_bars_and_spec(self, symbol, interval, limit).await?;
        let (effective_risk, mut event_cfg) = {
            let guard = self.strategy_config.read().await;
            let sanitized = RiskGuard::sanitize_config(StrategyConfig {
                risk: risk.unwrap_or_else(|| guard.risk.clone()),
                event_catalyst: event_catalyst.unwrap_or_else(|| guard.event_catalyst.clone()),
                ..guard.clone()
            });
            (sanitized.risk, sanitized.event_catalyst)
        };
        // Historical backtests replay past K-lines, so do not silence signals with live pause switch.
        event_cfg.pause_before_macro_event = false;
        let opts = BacktestOptions {
            cost_multiplier: cost_multiplier.unwrap_or(1.0),
            walk_forward: walk_forward.unwrap_or(true),
        };
        tokio::task::spawn_blocking(move || {
            run_backtest_with_options(
                &sym,
                int,
                preset,
                &bars,
                &effective_risk,
                Some(&spec),
                Some(&event_cfg),
                opts,
            )
        })
        .await
        .map_err(|e| format!("回测计算任务异常: {e}"))
    }

    pub async fn compare_strategy_presets_sync(
        &self,
        symbol: &str,
        interval: &str,
        limit: Option<usize>,
        risk: Option<StrategyRiskConfig>,
        event_catalyst: Option<EventCatalystConfig>,
    ) -> Result<Vec<BacktestReport>, String> {
        self.compare_strategy_presets_with_options_sync(
            symbol,
            interval,
            limit,
            risk,
            event_catalyst,
            None,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn compare_strategy_presets_with_options_sync(
        &self,
        symbol: &str,
        interval: &str,
        limit: Option<usize>,
        risk: Option<StrategyRiskConfig>,
        event_catalyst: Option<EventCatalystConfig>,
        cost_multiplier: Option<f64>,
        walk_forward: Option<bool>,
    ) -> Result<Vec<BacktestReport>, String> {
        let (sym, int, bars, spec) =
            fetch_closed_backtest_bars_and_spec(self, symbol, interval, limit).await?;
        let (effective_risk, mut event_cfg) = {
            let guard = self.strategy_config.read().await;
            let sanitized = RiskGuard::sanitize_config(StrategyConfig {
                risk: risk.unwrap_or_else(|| guard.risk.clone()),
                event_catalyst: event_catalyst.unwrap_or_else(|| guard.event_catalyst.clone()),
                ..guard.clone()
            });
            (sanitized.risk, sanitized.event_catalyst)
        };
        event_cfg.pause_before_macro_event = false;
        let opts = BacktestOptions {
            cost_multiplier: cost_multiplier.unwrap_or(1.0),
            walk_forward: walk_forward.unwrap_or(true),
        };
        tokio::task::spawn_blocking(move || {
            StrategyPreset::all()
                .iter()
                .map(|&preset| {
                    run_backtest_with_options(
                        &sym,
                        int,
                        preset,
                        &bars,
                        &effective_risk,
                        Some(&spec),
                        Some(&event_cfg),
                        opts,
                    )
                })
                .collect()
        })
        .await
        .map_err(|e| format!("多策略对比回测任务异常: {e}"))
    }

    pub async fn export_trade_review_sync(
        &self,
        kind: TradeReviewExportKind,
        format: TradeReviewExportFormat,
        backtest_trades: Option<Vec<SimulatedTrade>>,
    ) -> Result<TradeReviewExportResult, String> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs().to_string())
            .unwrap_or_else(|_| "0".to_string());
        match kind {
            TradeReviewExportKind::StrategyClosedTrades => {
                let trades = self.paper_portfolio.read().await.closed_trades.clone();
                export_simulated_trades_review(&trades, "strategy-trades", format, &stamp)
            }
            TradeReviewExportKind::MemeClosedTrades => {
                let trades = self.meme_sniper_portfolio.read().await.closed_trades.clone();
                export_meme_trades_review(&trades, format, &stamp)
            }
            TradeReviewExportKind::BacktestTrades => {
                let trades: Vec<SimulatedTrade> = backtest_trades
                    .unwrap_or_default()
                    .into_iter()
                    .take(2_000)
                    .collect();
                export_simulated_trades_review(&trades, "backtest-trades", format, &stamp)
            }
            TradeReviewExportKind::AlertLogs => {
                let storage = self.active_storage();
                let alerts = tokio::task::spawn_blocking(move || {
                    storage.list_alerts(1000).map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| format!("读取告警复盘记录任务异常: {e}"))??;
                let rows: Vec<AlertReviewRecord> = alerts
                    .into_iter()
                    .map(|rec| AlertReviewRecord {
                        id: rec.event.id,
                        category: format!("{:?}", rec.event.category),
                        severity: format!("{:?}", rec.event.severity),
                        symbol: rec.event.symbol.unwrap_or_default(),
                        title: rec.event.title,
                        summary: rec.event.summary,
                        timestamp_ms: rec.event.timestamp_ms,
                        delivered_channels: rec.delivered_channels,
                    })
                    .collect();
                export_alert_logs_review(&rows, format, &stamp)
            }
        }
    }

    async fn write_meme_snapshot_to_storage(
        &self,
        cfg: &MemeSniperConfig,
        port: &MemeSniperPortfolio,
    ) -> Result<(), String> {
        let cfg_json = serde_json::to_string(cfg).map_err(|e| e.to_string())?;
        let port_json = serde_json::to_string(port).map_err(|e| e.to_string())?;
        let storage = self.active_storage();
        tokio::task::spawn_blocking(move || {
            storage
                .save_meme_sniper_state(&cfg_json, &port_json)
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("金狗状态写盘任务异常: {e}"))?
    }

    pub async fn persist_meme_sniper_state(&self) -> Result<(), String> {
        self.ensure_db_writable()?;
        if self.meme_persistence_locked.load(Ordering::SeqCst) {
            return Err("金狗狙击启动加载异常，已锁定磁盘写回以保护原存档不被默认值覆盖；请先重置金狗模拟盘".into());
        }
        let cfg = self.meme_sniper_config.read().await.clone();
        let port = self.meme_sniper_portfolio.read().await.clone();
        self.write_meme_snapshot_to_storage(&cfg, &port).await
    }

    pub async fn meme_open_price_pairs(&self) -> Vec<(String, String)> {
        let port = self.meme_sniper_portfolio.read().await;
        port.open_positions
            .iter()
            .map(|p| (p.chain.clone(), p.token_address.clone()))
            .collect()
    }

    pub async fn get_meme_radar_dashboard_state(&self) -> MemeRadarDashboardState {
        let portfolio = self.meme_sniper_portfolio.read().await.clone();
        let attribution = Some(compute_meme_trade_attribution(&portfolio.closed_trades));
        MemeRadarDashboardState {
            config: self.meme_sniper_config.read().await.clone(),
            portfolio,
            candidates: self.meme_candidates.read().await.clone(),
            last_scan_ms: *self.meme_last_scan_ms.read().await,
            last_error: self.meme_last_error.read().await.clone(),
            attribution,
        }
    }

    pub async fn save_meme_sniper_config_sync(
        &self,
        config: MemeSniperConfig,
    ) -> Result<MemeRadarDashboardState, String> {
        self.ensure_db_writable()?;
        if self.meme_persistence_locked.load(Ordering::SeqCst) {
            return Err("金狗狙击启动加载异常，已锁定配置写入以保护原磁盘存档；请先重置金狗模拟盘".into());
        }
        let clean = config.sanitize();
        let _op_guard = self.meme_op_lock.lock().await;
        let next_port = {
            let port_guard = self.meme_sniper_portfolio.read().await;
            if port_guard.open_positions.is_empty()
                && port_guard.closed_trades.is_empty()
                && (port_guard.initial_capital_usdt - clean.initial_capital_usdt).abs() > f64::EPSILON
            {
                MemeSniperPortfolio::new(clean.initial_capital_usdt)
            } else {
                port_guard.clone()
            }
        };
        // Persist BEFORE mutating in-memory config, portfolio, or epoch.
        self.write_meme_snapshot_to_storage(&clean, &next_port)
            .await?;

        {
            let mut cfg_guard = self.meme_sniper_config.write().await;
            let mut port_guard = self.meme_sniper_portfolio.write().await;
            *cfg_guard = clean.clone();
            *port_guard = next_port;
        }
        self.meme_epoch.fetch_add(1, Ordering::SeqCst);
        *self.meme_last_error.write().await = None;
        self.append_strategy_log(
            "INFO",
            "MEME",
            format!(
                "已更新链上金狗配置: 自动扫链={} 自动模拟冲={} 单笔{:.0}U 最低分={}",
                clean.auto_scan_enabled,
                clean.auto_paper_snipe,
                clean.budget_per_snipe_usdt,
                clean.min_score
            ),
        )
        .await;
        Ok(self.get_meme_radar_dashboard_state().await)
    }

    pub async fn apply_meme_scan_outcome(
        &self,
        cfg: &MemeSniperConfig,
        scan_res: Result<Vec<GoldenDogCandidate>, String>,
        mut price_map: HashMap<String, f64>,
        now_ms: i64,
        expected_epoch: Option<u64>,
    ) -> Result<(), String> {
        let _op_guard = self.meme_op_lock.lock().await;
        if expected_epoch.is_some_and(|exp| self.meme_epoch.load(Ordering::SeqCst) != exp) {
            return Ok(());
        }
        let mut log_events = Vec::new();
        let mut dirty = false;
        let mut staged_cands: Option<Vec<GoldenDogCandidate>> = None;
        let mut staged_scan_ms: Option<i64> = None;
        let staged_err: Option<Option<String>>;
        let live_cfg = self.meme_sniper_config.read().await.clone().sanitize();
        let mut next_port = self.meme_sniper_portfolio.read().await.clone();
        let ret_err = match scan_res {
            Ok(cands) => {
                for cand in &cands {
                    if cand.price_usd.is_finite() && cand.price_usd > 0.0 {
                        price_map
                            .entry(chain_address_key(&cand.chain, &cand.token_address))
                            .or_insert(cand.price_usd);
                    }
                }
                if expected_epoch.is_some_and(|exp| self.meme_epoch.load(Ordering::SeqCst) != exp) {
                    return Ok(());
                }
                staged_cands = Some(cands.clone());
                staged_scan_ms = Some(now_ms);
                staged_err = Some(None);
                let prev_snap = snapshot_meme_positions(&next_port.open_positions);
                let mtm_events = next_port.mark_to_market(&price_map, &live_cfg, now_ms);
                if !mtm_events.is_empty() || meme_positions_mutated(&prev_snap, &next_port.open_positions) {
                    dirty = true;
                    log_events.extend(mtm_events);
                }
                if live_cfg.auto_paper_snipe {
                    for cand in &cands {
                        if next_port.open_positions.len() >= live_cfg.max_open_dogs as usize {
                            break;
                        }
                        if !cand.audit.passed
                            || cand.score < live_cfg.min_score
                            || !cand.liquidity_usd.is_finite()
                            || cand.liquidity_usd < live_cfg.min_liquidity_usd
                            || !cand.fdv_usd.is_finite()
                            || cand.fdv_usd < live_cfg.min_fdv_usd
                            || cand.fdv_usd > live_cfg.max_fdv_usd
                        {
                            continue;
                        }
                        let cand_key = chain_address_key(&cand.chain, &cand.token_address);
                        if next_port
                            .open_positions
                            .iter()
                            .any(|p| chain_address_key(&p.chain, &p.token_address) == cand_key)
                        {
                            continue;
                        }
                        if let Ok(pos) = next_port.snipe_buy(cand, &live_cfg, now_ms) {
                            dirty = true;
                            log_events.push(format!(
                                "自动模拟冲狗 {} ({}) 评分={} 入场={:.8}",
                                pos.symbol, pos.chain, cand.score, pos.entry_price_usd
                            ));
                        }
                    }
                }
                let _ = cfg;
                None
            }
            Err(err) => {
                if expected_epoch.is_some_and(|exp| self.meme_epoch.load(Ordering::SeqCst) != exp) {
                    return Ok(());
                }
                let safe_err = sanitize_error_for_ui(&err);
                staged_err = Some(Some(safe_err));
                if !price_map.is_empty() {
                    let prev_snap = snapshot_meme_positions(&next_port.open_positions);
                    let mtm_events = next_port.mark_to_market(&price_map, &live_cfg, now_ms);
                    if !mtm_events.is_empty()
                        || meme_positions_mutated(&prev_snap, &next_port.open_positions)
                    {
                        dirty = true;
                        log_events.extend(mtm_events);
                    }
                }
                log_events.push(format!("链上扫链失败: {err}"));
                Some(err)
            }
        };

        if let Some(cands) = staged_cands {
            *self.meme_candidates.write().await = cands;
        }
        if let Some(scan_ms) = staged_scan_ms {
            *self.meme_last_scan_ms.write().await = scan_ms;
        }
        if let Some(err_opt) = staged_err {
            *self.meme_last_error.write().await = err_opt;
        }

        if dirty {
            if expected_epoch.is_some_and(|exp| self.meme_epoch.load(Ordering::SeqCst) != exp) {
                return Ok(());
            }
            self.ensure_db_writable()?;
            if self.meme_persistence_locked.load(Ordering::SeqCst) {
                return Err("金狗狙击启动加载异常，已锁定磁盘写回以保护原存档不被默认值覆盖；请先重置金狗模拟盘".into());
            }
            // Persist BEFORE committing next_port to in-memory portfolio.
            self.write_meme_snapshot_to_storage(&live_cfg, &next_port)
                .await?;
            *self.meme_sniper_portfolio.write().await = next_port;
        }

        for msg in log_events {
            let level = if msg.starts_with("链上扫链失败") {
                "WARN"
            } else {
                "INFO"
            };
            self.append_strategy_log(level, "MEME", msg).await;
        }
        if let Some(err) = ret_err {
            Err(err)
        } else {
            Ok(())
        }
    }

    /// Refreshes open paper meme positions' mark-to-market risk (2x principal-out & hard stop-loss)
    /// independently of `auto_scan_enabled`, persisting price updates when changed.
    pub async fn apply_meme_mtm_only_outcome(
        &self,
        price_map: HashMap<String, f64>,
        now_ms: i64,
        expected_epoch: Option<u64>,
    ) -> Result<bool, String> {
        let _op_guard = self.meme_op_lock.lock().await;
        if expected_epoch.is_some_and(|exp| self.meme_epoch.load(Ordering::SeqCst) != exp) {
            return Ok(false);
        }
        if price_map.is_empty() {
            return Ok(false);
        }
        let live_cfg = self.meme_sniper_config.read().await.clone().sanitize();
        let mut next_port = self.meme_sniper_portfolio.read().await.clone();
        if next_port.open_positions.is_empty() {
            return Ok(false);
        }
        let prev_snap = snapshot_meme_positions(&next_port.open_positions);
        let mtm_events = next_port.mark_to_market(&price_map, &live_cfg, now_ms);
        let dirty = !mtm_events.is_empty() || meme_positions_mutated(&prev_snap, &next_port.open_positions);
        if dirty {
            if expected_epoch.is_some_and(|exp| self.meme_epoch.load(Ordering::SeqCst) != exp) {
                return Ok(false);
            }
            self.ensure_db_writable()?;
            if self.meme_persistence_locked.load(Ordering::SeqCst) {
                return Err("金狗狙击启动加载异常，已锁定磁盘写回以保护原存档不被默认值覆盖；请先重置金狗模拟盘".into());
            }
            self.write_meme_snapshot_to_storage(&live_cfg, &next_port)
                .await?;
            *self.meme_sniper_portfolio.write().await = next_port;
            for msg in mtm_events {
                self.append_strategy_log("INFO", "MEME", msg).await;
            }
        }
        Ok(dirty)
    }

    pub async fn scan_golden_dogs_now_sync(&self) -> Result<MemeRadarDashboardState, String> {
        self.scan_golden_dogs_now_with_urls(None, None, None).await
    }

    pub(crate) async fn scan_golden_dogs_now_with_urls(
        &self,
        dex_base: Option<&str>,
        rugcheck_base: Option<&str>,
        goplus_base: Option<&str>,
    ) -> Result<MemeRadarDashboardState, String> {
        let start_epoch = self.meme_epoch.load(Ordering::SeqCst);
        let my_scan_seq = self.meme_scan_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let cfg = self.meme_sniper_config.read().await.clone().sanitize();
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let (scan_res, price_report) = if self.is_sandbox() {
            (
                Ok(sample_sandbox_candidates(now_ms)),
                MtmPriceFetchResult::default(),
            )
        } else {
            let proxy_mode = self
                .get_settings_sync()
                .map(|s| s.proxy_mode)
                .unwrap_or_default();
            let price_pairs = self.meme_open_price_pairs().await;
            let pr = if price_pairs.is_empty() {
                MtmPriceFetchResult::default()
            } else {
                match dex_base {
                    Some(base) => {
                        fetch_token_prices_usd_with_report_and_proxy(&price_pairs, base, &proxy_mode)
                            .await
                    }
                    None => {
                        fetch_token_prices_usd_with_report_proxy(&price_pairs, &proxy_mode).await
                    }
                }
            };
            let outcome = if let Some(secs) = pr.rate_limited_retry_secs {
                bcm_strategy::OnchainScanOutcome {
                    result: Err(format!(
                        "DexScreener 链上报价触发 HTTP 429 限流，已跳过本轮扫链，请等待 {secs}s 后重试"
                    )),
                    rate_limited_retry_secs: Some(secs),
                }
            } else {
                match (dex_base, rugcheck_base, goplus_base) {
                    (Some(d), Some(r), Some(g)) => {
                        scan_golden_dogs_with_report_and_proxy(
                            cfg.chain,
                            &cfg,
                            now_ms,
                            d,
                            r,
                            g,
                            &proxy_mode,
                        )
                        .await
                    }
                    _ => {
                        scan_golden_dogs_with_report_proxy(cfg.chain, &cfg, now_ms, &proxy_mode)
                            .await
                    }
                }
            };
            if let Some(secs) = outcome.rate_limited_retry_secs {
                self.append_strategy_log(
                    "WARN",
                    "MEME",
                    format!("DexScreener 手动扫链触发 HTTP 429 限流，建议退避 {secs}s"),
                )
                .await;
            }
            (outcome.result, pr)
        };
        if let Some(ref price_err) = price_report.error {
            self.append_strategy_log(
                "WARN",
                "MEME",
                format!("金狗持仓 MTM 链上报价异常: {price_err}"),
            )
            .await;
        }
        let apply_res = {
            let _cycle_guard = self.meme_cycle_lock.lock().await;
            if self.meme_scan_seq.load(Ordering::SeqCst) == my_scan_seq
                && self.meme_epoch.load(Ordering::SeqCst) == start_epoch
            {
                let res = self
                    .apply_meme_scan_outcome(
                        &cfg,
                        scan_res,
                        price_report.prices,
                        now_ms,
                        Some(start_epoch),
                    )
                    .await;
                if res.is_ok() {
                    if let Some(price_err) = price_report.error {
                        *self.meme_last_error.write().await = Some(sanitize_error_for_ui(&price_err));
                    }
                }
                res
            } else {
                Ok(())
            }
        };
        let snapshot = self.get_meme_radar_dashboard_state().await;
        apply_res.map(|()| snapshot)
    }

    pub async fn paper_snipe_golden_dog_sync(
        &self,
        token_address: &str,
    ) -> Result<MemeRadarDashboardState, String> {
        self.paper_snipe_golden_dog_on_chain_sync(token_address, None)
            .await
    }

    pub async fn paper_snipe_golden_dog_on_chain_sync(
        &self,
        token_address: &str,
        chain: Option<&str>,
    ) -> Result<MemeRadarDashboardState, String> {
        self.ensure_db_writable()?;
        if self.meme_persistence_locked.load(Ordering::SeqCst) {
            return Err("金狗狙击启动加载异常，已锁定模拟盘写回以保护原磁盘存档；请先重置金狗模拟盘".into());
        }
        let _op_guard = self.meme_op_lock.lock().await;
        let target = token_address.trim();
        let target_chain = chain.map(|c| c.trim().to_ascii_lowercase()).filter(|c| !c.is_empty());
        let cand = {
            let cands = self.meme_candidates.read().await;
            cands
                .iter()
                .find(|c| {
                    let chain_ok = target_chain
                        .as_ref()
                        .is_none_or(|ch| c.chain.eq_ignore_ascii_case(ch));
                    chain_ok
                        && normalize_chain_address(&c.chain, &c.token_address)
                            == normalize_chain_address(&c.chain, target)
                })
                .cloned()
        }
        .ok_or_else(|| "未在当前雷达列表中找到该代币，请先扫描".to_string())?;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let cfg = self.meme_sniper_config.read().await.clone().sanitize();
        let mut next_port = self.meme_sniper_portfolio.read().await.clone();
        let pos = next_port.snipe_buy(&cand, &cfg, now_ms)?;
        self.write_meme_snapshot_to_storage(&cfg, &next_port).await?;
        *self.meme_sniper_portfolio.write().await = next_port;
        *self.meme_last_error.write().await = None;
        self.append_strategy_log(
            "INFO",
            "MEME",
            format!(
                "手动模拟冲狗 {} ({}) 评分={} 投入={:.2}U",
                pos.symbol, pos.chain, cand.score, pos.cost_usdt
            ),
        )
        .await;
        Ok(self.get_meme_radar_dashboard_state().await)
    }

    pub async fn close_paper_meme_position_sync(
        &self,
        position_id: &str,
    ) -> Result<MemeRadarDashboardState, String> {
        self.ensure_db_writable()?;
        if self.meme_persistence_locked.load(Ordering::SeqCst) {
            return Err("金狗狙击启动加载异常，已锁定模拟盘写回以保护原磁盘存档；请先重置金狗模拟盘".into());
        }
        let _op_guard = self.meme_op_lock.lock().await;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let cfg = self.meme_sniper_config.read().await.clone();
        let mut next_port = self.meme_sniper_portfolio.read().await.clone();
        let trade = next_port.close_position(position_id.trim(), now_ms)?;
        self.write_meme_snapshot_to_storage(&cfg, &next_port).await?;
        *self.meme_sniper_portfolio.write().await = next_port;
        *self.meme_last_error.write().await = None;
        self.append_strategy_log(
            "INFO",
            "MEME",
            format!(
                "手动平仓土狗 {} ({}) 净盈亏 {:+.2}U ({:+.1}%)",
                trade.symbol, trade.chain, trade.pnl_usdt, trade.pnl_pct
            ),
        )
        .await;
        Ok(self.get_meme_radar_dashboard_state().await)
    }

    pub async fn reset_paper_meme_portfolio_sync(
        &self,
        initial_capital_usdt: f64,
    ) -> Result<MemeRadarDashboardState, String> {
        self.ensure_db_writable()?;
        let _op_guard = self.meme_op_lock.lock().await;
        let mut next_cfg = self.meme_sniper_config.read().await.clone();
        next_cfg.initial_capital_usdt = initial_capital_usdt;
        next_cfg = next_cfg.sanitize();
        let applied_cap = next_cfg.initial_capital_usdt;
        let next_port = MemeSniperPortfolio::new(applied_cap);
        // Persist first BEFORE unlocking meme_persistence_locked or mutating memory.
        self.write_meme_snapshot_to_storage(&next_cfg, &next_port)
            .await?;
        {
            let mut cfg = self.meme_sniper_config.write().await;
            let mut port = self.meme_sniper_portfolio.write().await;
            *cfg = next_cfg;
            *port = next_port;
        }
        self.meme_epoch.fetch_add(1, Ordering::SeqCst);
        *self.meme_last_error.write().await = None;
        self.meme_persistence_locked.store(false, Ordering::SeqCst);
        self.append_strategy_log(
            "INFO",
            "MEME",
            format!("重置链上金狗模拟盘本金至 {:.2}U", applied_cap),
        )
        .await;
        Ok(self.get_meme_radar_dashboard_state().await)
    }

    pub fn validate_mobile_background_service_writable(&self) -> Result<(), String> {
        self.ensure_db_writable()?;
        if self.settings_persistence_locked.load(Ordering::SeqCst) {
            return Err("设置持久化已锁定，无法保存后台保活偏好".into());
        }
        let current = self.get_settings_sync()?;
        if self.custom_proxy_secret_locked.load(Ordering::SeqCst)
            && matches!(
                current.proxy_mode,
                ProxyMode::CustomProxy { ref url } if bcm_core::url_has_redacted_userinfo(url)
            )
        {
            return Err(
                "自定义代理凭据解密失败，已锁定保护原加密配置；请在「免梯网络」重新保存代理或切换网络模式后再变更后台保活"
                    .into(),
            );
        }
        Ok(())
    }

    pub async fn persist_mobile_background_service_setting(
        &self,
        enabled: bool,
    ) -> Result<AppSettings, String> {
        self.validate_mobile_background_service_writable()?;
        let _save_guard = self.save_settings_lock.lock().await;
        self.validate_mobile_background_service_writable()?;
        let mut current = self.get_settings_sync()?;
        current.android_bg_keepalive_enabled = Some(enabled);
        let storage = self.active_storage();
        let for_io = current.clone();
        tokio::task::spawn_blocking(move || storage.save_settings(&for_io))
            .await
            .map_err(|e| format!("保存后台保活设置任务异常: {e}"))?
            .map_err(|e| format!("保存后台保活设置失败: {e}"))?;
        if let Ok(mut cache) = self.settings_cache.write() {
            *cache = current.clone();
        }
        Ok(current)
    }
}

pub(crate) fn extract_closed_bars(mut bars: Vec<KlineBar>) -> Vec<KlineBar> {
    while bars.last().is_some_and(|b| !b.is_closed) {
        bars.pop();
    }
    bars
}

async fn fetch_closed_backtest_bars_and_spec(
    state: &AppCoreState,
    symbol: &str,
    interval: &str,
    limit: Option<usize>,
) -> Result<(String, &'static str, Vec<KlineBar>, SymbolTradeSpec), String> {
    let sym = validate_futures_symbol(symbol).map_err(|e| e.to_string())?;
    let int = normalize_kline_interval(interval).map_err(|e| e.to_string())?;
    let target_closed = limit.unwrap_or(500).clamp(80, 1499);
    let fetch_lim = (target_closed + 1).min(1500);
    let client = state.futures_client().await;
    let (bars_res, spec) = tokio::join!(
        client.fetch_klines(&sym, int, fetch_lim),
        client.get_or_fetch_spec(&sym)
    );
    let raw_bars = bars_res.map_err(|e| format!("拉取 {sym} {int} 历史K线失败: {e}"))?;
    let closed_bars = extract_closed_bars(raw_bars);
    if closed_bars.len() < 55 {
        return Err(format!(
            "拉取 {sym} {int} 已收盘历史K线不足（仅 {} 根）",
            closed_bars.len()
        ));
    }
    Ok((sym, int, closed_bars, spec))
}

#[tauri::command]
pub async fn get_strategy_state(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<StrategyDashboardState, String> {
    Ok(state.get_strategy_dashboard_state().await)
}

#[tauri::command]
pub async fn save_strategy_config(
    config: StrategyConfig,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<StrategyDashboardState, String> {
    sanitize_ui_result(state.save_strategy_config_sync(config).await)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn run_strategy_backtest(
    symbol: String,
    interval: String,
    preset: StrategyPreset,
    limit: Option<usize>,
    risk: Option<StrategyRiskConfig>,
    event_catalyst: Option<EventCatalystConfig>,
    cost_multiplier: Option<f64>,
    walk_forward: Option<bool>,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<BacktestReport, String> {
    sanitize_ui_result(
        state
            .run_strategy_backtest_with_options_sync(
                &symbol,
                &interval,
                preset,
                limit,
                risk,
                event_catalyst,
                cost_multiplier,
                walk_forward,
            )
            .await,
    )
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn compare_strategy_presets(
    symbol: String,
    interval: String,
    limit: Option<usize>,
    risk: Option<StrategyRiskConfig>,
    event_catalyst: Option<EventCatalystConfig>,
    cost_multiplier: Option<f64>,
    walk_forward: Option<bool>,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<Vec<BacktestReport>, String> {
    sanitize_ui_result(
        state
            .compare_strategy_presets_with_options_sync(
                &symbol,
                &interval,
                limit,
                risk,
                event_catalyst,
                cost_multiplier,
                walk_forward,
            )
            .await,
    )
}

#[tauri::command]
pub async fn export_trade_review(
    kind: TradeReviewExportKind,
    format: TradeReviewExportFormat,
    backtest_trades: Option<Vec<SimulatedTrade>>,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<TradeReviewExportResult, String> {
    sanitize_ui_result(
        state
            .export_trade_review_sync(kind, format, backtest_trades)
            .await,
    )
}

#[tauri::command]
pub async fn reset_paper_portfolio(
    initial_capital_usdt: f64,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<StrategyDashboardState, String> {
    sanitize_ui_result(state.reset_paper_portfolio_sync(initial_capital_usdt).await)
}

#[tauri::command]
pub async fn trigger_strategy_kill_switch(
    app: AppHandle,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<StrategyDashboardState, String> {
    match state.trigger_strategy_kill_switch_sync().await {
        Ok(snapshot) => {
            let _ = app.emit("strategy-state-updated", &snapshot);
            Ok(snapshot)
        }
        Err(err) => {
            let snapshot = state.get_strategy_dashboard_state().await;
            let _ = app.emit("strategy-state-updated", &snapshot);
            Err(sanitize_error_for_ui(&err))
        }
    }
}

#[tauri::command]
pub async fn test_testnet_connection(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<TestChannelResult, String> {
    if state.is_sandbox() {
        return Ok(TestChannelResult {
            ok: false,
            message: "试用分身已屏蔽 Testnet 外发请求".into(),
        });
    }
    let storage = state.active_storage();
    let (key, sec) = sanitize_ui_result(
        tokio::task::spawn_blocking(
            move || -> Result<(zeroize::Zeroizing<String>, zeroize::Zeroizing<String>), String> {
            let key = storage
                .get_secret("binance_testnet_api_key")
                .map_err(|_| "已保存的 Testnet API Key 无法解密（可能更换设备或主密钥已重建），请重新保存".to_string())?
                .unwrap_or_default();
            let sec = storage
                .get_secret("binance_testnet_api_secret")
                .map_err(|_| "已保存的 Testnet API Secret 无法解密（可能更换设备或主密钥已重建），请重新保存".to_string())?
                .unwrap_or_default();
            Ok((key, sec))
        })
        .await
        .map_err(|e| format!("读取 Testnet 密钥任务异常: {e}"))?,
    )?;
    let proxy_mode = state
        .get_settings_sync()
        .map(|s| s.proxy_mode)
        .unwrap_or_default();
    let exec =
        sanitize_ui_result(TestnetExecutor::new_with_proxy_async(None, &proxy_mode).await)?;
    match exec.fetch_usdt_balance(&key, &sec).await {
        Ok(bal) => Ok(TestChannelResult {
            ok: true,
            message: format!("Binance Futures Testnet 连通正常，可用测试保证金 {bal:.2} USDT"),
        }),
        Err(err) => Ok(TestChannelResult {
            ok: false,
            message: sanitize_error_for_ui(&format!("Testnet 连通失败: {err}")),
        }),
    }
}

#[tauri::command]
pub async fn get_meme_radar_state(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<MemeRadarDashboardState, String> {
    Ok(state.get_meme_radar_dashboard_state().await)
}

#[tauri::command]
pub async fn save_meme_sniper_config(
    config: MemeSniperConfig,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<MemeRadarDashboardState, String> {
    sanitize_ui_result(state.save_meme_sniper_config_sync(config).await)
}

#[tauri::command]
pub async fn scan_golden_dogs_now(
    state: State<'_, Arc<AppCoreState>>,
) -> Result<MemeRadarDashboardState, String> {
    sanitize_ui_result(state.scan_golden_dogs_now_sync().await)
}

#[tauri::command]
pub async fn paper_snipe_golden_dog(
    token_address: String,
    chain: Option<String>,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<MemeRadarDashboardState, String> {
    sanitize_ui_result(
        state
            .paper_snipe_golden_dog_on_chain_sync(&token_address, chain.as_deref())
            .await,
    )
}

pub(crate) use bcm_core::validate_allowed_external_url;

#[tauri::command]
pub async fn open_external_url(app: AppHandle, url: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let safe_url = sanitize_ui_result(validate_allowed_external_url(&url))?;
    sanitize_ui_result(
        app.opener()
            .open_url(safe_url, None::<&str>)
            .map_err(|_| "打开系统浏览器失败，请检查默认浏览器设置或手动复制链接打开".to_string()),
    )
}

#[tauri::command]
pub async fn close_paper_meme_position(
    position_id: String,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<MemeRadarDashboardState, String> {
    sanitize_ui_result(state.close_paper_meme_position_sync(&position_id).await)
}

#[tauri::command]
pub async fn reset_paper_meme_portfolio(
    initial_capital_usdt: f64,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<MemeRadarDashboardState, String> {
    sanitize_ui_result(state.reset_paper_meme_portfolio_sync(initial_capital_usdt).await)
}

#[tauri::command]
pub async fn get_mobile_monitoring_status(
    app: AppHandle,
) -> Result<tauri_plugin_bcm_android::MobileMonitoringStatus, String> {
    use tauri_plugin_bcm_android::BcmAndroidExt;
    sanitize_ui_result(app.bcm_android().get_status().await)
}

#[tauri::command]
pub async fn request_mobile_notification_permission(
    app: AppHandle,
) -> Result<tauri_plugin_bcm_android::MobileMonitoringStatus, String> {
    use tauri_plugin_bcm_android::BcmAndroidExt;
    sanitize_ui_result(app.bcm_android().request_notification_permission().await)
}

#[tauri::command]
pub async fn set_mobile_background_service(
    enabled: bool,
    app: AppHandle,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<tauri_plugin_bcm_android::MobileMonitoringStatus, String> {
    use tauri_plugin_bcm_android::BcmAndroidExt;
    sanitize_ui_result(state.validate_mobile_background_service_writable())?;
    if enabled {
        if let Ok(cur) = app.bcm_android().get_status().await {
            if cur.supported && !cur.post_notifications_granted && cur.sdk_int >= 33 {
                let _ = app.bcm_android().request_notification_permission().await;
            }
        }
    }
    let status = sanitize_ui_result(app.bcm_android().set_foreground_service(enabled).await)?;
    match state.persist_mobile_background_service_setting(enabled).await {
        Ok(current) => {
            let _ = app.emit(
                "settings-updated",
                AppCoreState::redact_settings_for_frontend(&current),
            );
            let _ = app.emit("mobile-monitoring-status", &status);
            Ok(status)
        }
        Err(err) => {
            let _ = app.bcm_android().set_foreground_service(!enabled).await;
            eprintln!("[bcm-app] set_mobile_background_service failed to persist settings: {err}");
            Err(sanitize_error_for_ui(&format!(
                "后台保活设置写盘失败（已回滚服务状态）: {err}"
            )))
        }
    }
}

#[tauri::command]
pub async fn open_mobile_battery_optimization_settings(
    app: AppHandle,
) -> Result<tauri_plugin_bcm_android::MobileMonitoringStatus, String> {
    use tauri_plugin_bcm_android::BcmAndroidExt;
    sanitize_ui_result(app.bcm_android().open_battery_optimization_settings().await)
}

#[tauri::command]
pub async fn open_mobile_notification_settings(
    app: AppHandle,
) -> Result<tauri_plugin_bcm_android::MobileMonitoringStatus, String> {
    use tauri_plugin_bcm_android::BcmAndroidExt;
    sanitize_ui_result(app.bcm_android().open_notification_settings().await)
}

#[tauri::command]
pub fn sandbox_bridge_reply(
    id: String,
    ok: bool,
    value: Option<serde_json::Value>,
    error: Option<String>,
    state: State<'_, Arc<AppCoreState>>,
) -> Result<(), String> {
    if !state.is_sandbox() {
        return Err("禁止在非沙箱模式下调用沙箱测试桥".to_string());
    }
    let _ = state.sandbox_bridge.complete_reply(
        &id,
        crate::sandbox_bridge::BridgeEvalReply { ok, value, error },
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bcm_core::ThemeMode;

    #[test]
    fn test_save_settings_and_secret_masking_state() {
        let state = AppCoreState::new_in_memory().expect("in-memory app state");

        let next = AppSettings {
            theme: ThemeMode::Light,
            voice_phone_enabled: true,
            ..AppSettings::default()
        };
        state
            .save_settings_sync(next.clone())
            .expect("save settings");
        assert_eq!(state.get_settings_sync().expect("get settings"), next);

        state
            .save_secret_sync("pushplus_token", "pp_tok_secret_1234")
            .expect("save secret");

        let status = state.get_secret_status_sync().expect("secret status");
        assert!(status.has_pushplus_token);
        assert_eq!(status.pushplus_token_masked, "pp_t****1234");
        assert!(!status.pushplus_token_masked.contains("secret"));
    }

    #[tokio::test]
    async fn test_trigger_demo_alert_persists_to_alert_logs() {
        let state = AppCoreState::new_in_memory().expect("in-memory app state");
        let (ev, _outcome) = state
            .dispatch_and_record_demo_alert()
            .await
            .expect("dispatch demo");

        let logs = state.list_alerts_sync(10).expect("list alerts");
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].event.id, ev.id);
    }

    #[tokio::test]
    async fn test_invalid_custom_proxy_rejected_and_corrupt_proxy_preserves_disk_db() {
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let tmp = temp_dir.path().join("bcm_proxy_test.sqlite3");
        let state = AppCoreState::open_at(&tmp).expect("open disk state");
        state
            .save_secret_sync("pushplus_token", "pp_disk_survives_9999")
            .expect("save secret");

        let bad_settings = AppSettings {
            proxy_mode: ProxyMode::CustomProxy {
                url: "://not-a-valid-proxy-url".into(),
            },
            ..AppSettings::default()
        };
        let err = state
            .apply_and_save_settings(bad_settings.clone())
            .await
            .expect_err("invalid custom proxy must be rejected before persisting");
        assert!(err.contains("自定义代理地址"), "got: {err}");

        // Even if bad proxy settings were written to disk earlier, reopening MUST keep disk DB!
        state.active_storage()
            .save_settings(&bad_settings)
            .expect("force bad settings on disk");
        drop(state);

        let reopened = AppCoreState::open_at(&tmp).expect("reopen must preserve disk db");
        let st = reopened.get_secret_status_sync().expect("status");
        assert!(
            st.has_pushplus_token,
            "On-disk secrets must survive invalid proxy fallback"
        );
        drop(reopened);
    }

    #[test]
    fn test_overlay_generation_and_close_to_tray_policy() {
        assert!(crate::should_hide_on_window_close("main"));
        assert!(!crate::should_hide_on_window_close("other"));
        const {
            assert!(
                ALERT_OVERLAY_LOGICAL_HEIGHT >= 176.0,
                "overlay height must leave room for multi-line title/summary without immediate scrollbar clipping"
            );
        }

        let tracker = OverlayGeneration::default();
        let g1 = tracker.bump();
        let g2 = tracker.bump();
        assert!(!tracker.is_current(g1));
        assert!(tracker.is_current(g2));
    }

    #[tokio::test]
    async fn test_overlay_pending_alerts_buffer_dedups_and_clears() {
        let state = AppCoreState::new_in_memory().expect("in-memory app state");
        let make_ev = |id: &str, title: &str| AlertEvent {
            id: id.to_string(),
            category: AlertCategory::TraderAction,
            severity: AlertSeverity::CriticalPhone,
            cooldown_key: format!("k:{id}"),
            title: title.to_string(),
            summary: "summary".to_string(),
            symbol: Some("BTCUSDT".to_string()),
            timestamp_ms: 1796426900000,
        };

        let (g1, snap1) = state.record_overlay_alert_and_bump(make_ev("ev-1", "首条"));
        let (g2, _) = state.record_overlay_alert_and_bump(make_ev("ev-2", "次条"));
        let (g3, list) = state.record_overlay_alert_and_bump(make_ev("ev-1", "首条更新"));
        assert_eq!(snap1.len(), 1);
        assert!(g1 < g2 && g2 < g3);
        assert!(!state.overlay_gen.is_current(g1));
        assert!(state.overlay_gen.is_current(g3));

        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "ev-1");
        assert_eq!(list[0].title, "首条更新");
        assert_eq!(list[1].id, "ev-2");

        assert!(state.update_overlay_alert_silent(make_ev("absent", "无此项")).is_none());
        let list2 = state
            .update_overlay_alert_silent(make_ev("ev-2", "静默更新"))
            .expect("existing ev-2 updated");
        assert_eq!(list2[1].title, "静默更新");

        let (g4, after_remove) = state.remove_overlay_alert_and_bump("ev-1");
        assert!(g4 > g3);
        assert_eq!(after_remove.len(), 1);
        assert_eq!(after_remove[0].id, "ev-2");

        let g5 = state.clear_overlay_alerts_and_bump();
        assert!(g5 > g4);
        assert!(state.list_overlay_pending_alerts().is_empty());
    }

    #[tokio::test]
    async fn test_advance_overlay_queue_on_timeout_pops_single_item_and_preserves_remaining() {
        let state = AppCoreState::new_in_memory().expect("in-memory app state");
        let make_ev = |id: &str, title: &str| AlertEvent {
            id: id.to_string(),
            category: AlertCategory::TraderAction,
            severity: AlertSeverity::CriticalPhone,
            cooldown_key: format!("k:{id}"),
            title: title.to_string(),
            summary: "summary".to_string(),
            symbol: Some("BTCUSDT".to_string()),
            timestamp_ms: 1796426900000,
        };

        let (g1, _) = state.record_overlay_alert_and_bump(make_ev("ev-1", "首条"));
        let (g2, _) = state.record_overlay_alert_and_bump(make_ev("ev-2", "次条"));
        let (g3, _) = state.record_overlay_alert_and_bump(make_ev("ev-3", "三条"));

        // Stale generation timer must be a no-op
        assert!(
            advance_overlay_queue_on_timeout(
                &state.overlay_gen,
                &state.overlay_pending_alerts,
                g1,
            )
            .is_none()
        );
        assert_eq!(state.list_overlay_pending_alerts().len(), 3);

        // Current generation pops ONLY the front item and advances to ev-2 with a bumped gen
        let (next_gen_opt, snap1) = advance_overlay_queue_on_timeout(
            &state.overlay_gen,
            &state.overlay_pending_alerts,
            g3,
        )
        .expect("current gen advances");
        let g4 = next_gen_opt.expect("remaining alerts require next auto-hide generation");
        assert!(g4 > g3);
        assert!(!state.overlay_gen.is_current(g2));
        assert!(state.overlay_gen.is_current(g4));
        assert_eq!(snap1.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec!["ev-2", "ev-3"]);

        // Second timeout pops ev-2 and keeps ev-3
        let (next_gen_opt2, snap2) = advance_overlay_queue_on_timeout(
            &state.overlay_gen,
            &state.overlay_pending_alerts,
            g4,
        )
        .expect("second advance");
        let g5 = next_gen_opt2.expect("ev-3 still remaining");
        assert_eq!(snap2.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec!["ev-3"]);

        // Final timeout pops ev-3 and signals empty queue (None next_gen)
        let (next_gen_opt3, snap3) = advance_overlay_queue_on_timeout(
            &state.overlay_gen,
            &state.overlay_pending_alerts,
            g5,
        )
        .expect("final pop");
        assert!(next_gen_opt3.is_none());
        assert!(snap3.is_empty());
        assert!(state.list_overlay_pending_alerts().is_empty());
    }

    #[tokio::test]
    async fn test_non_proxy_save_settings_preserves_pools_and_health_includes_bapi_pool() {
        let state = AppCoreState::new_in_memory().expect("state");
        let fapi_before = state.endpoint_pool.read().await.clone();
        let bapi_before = state.bapi_pool.read().await.clone();

        // Saving a non-proxy setting (theme/TTS) MUST preserve learned pool instances
        let mut s = state.get_settings_sync().expect("settings");
        s.tts_enabled = !s.tts_enabled;
        let _ = state.apply_and_save_settings(s).await.expect("save non-proxy");

        let fapi_after = state.endpoint_pool.read().await.clone();
        let bapi_after = state.bapi_pool.read().await.clone();
        assert!(
            Arc::ptr_eq(&fapi_before, &fapi_after),
            "Non-proxy settings save must not wipe learned fapi_pool state"
        );
        assert!(
            Arc::ptr_eq(&bapi_before, &bapi_after),
            "Non-proxy settings save must not wipe learned bapi_pool state"
        );

        let all_health = state.snapshot_all_endpoint_health().await;
        assert!(
            all_health.iter().any(|h| h.base_url == "https://www.binance.info"),
            "Combined endpoint health must include bapi_pool mirrors"
        );

        // Non-proxy branch must still reject malformed custom proxy if forced on disk
        let bad_custom = AppSettings {
            proxy_mode: ProxyMode::CustomProxy {
                url: "://invalid-proxy".into(),
            },
            ..AppSettings::default()
        };
        state.active_storage()
            .save_settings(&bad_custom)
            .expect("seed bad proxy");
        let err = state
            .apply_and_save_settings(AppSettings {
                theme: bcm_core::ThemeMode::Light,
                ..bad_custom
            })
            .await
            .expect_err("non-proxy save must still validate custom proxy URL");
        assert!(err.contains("自定义代理地址"), "got: {err}");
    }

    #[test]
    fn test_validate_anomaly_rule_config_rejects_negative_or_short_cooldown() {
        let bad = AnomalyRuleConfig {
            rapid_move_5m_pct: -1.0,
            ..Default::default()
        };
        assert!(validate_anomaly_rule_config(&bad).is_err());

        let bad_cd = AnomalyRuleConfig {
            symbol_cooldown_secs: 5,
            ..Default::default()
        };
        assert!(validate_anomaly_rule_config(&bad_cd).is_err());
    }

    #[test]
    fn test_subscribe_futures_stream_validates_symbol_and_interval_and_tracks_active_sub() {
        let state = AppCoreState::new_in_memory().expect("state");
        assert!(state.subscribe_futures_stream("BTCUSDT", "99x").is_err());
        assert!(state.subscribe_futures_stream("INVALID SYMBOL!", "15m").is_err());
        {
            let sub = state.active_futures_sub.lock().unwrap();
            assert_eq!(*sub, ("BTCUSDT".to_string(), "15m".to_string()));
        }

        state
            .subscribe_futures_stream("ethusdt", "4h")
            .expect("valid futures sub");
        let sub = state.active_futures_sub.lock().unwrap();
        assert_eq!(*sub, ("ETHUSDT".to_string(), "4h".to_string()));
    }

    #[test]
    fn test_subscribe_futures_stream_preserves_active_ws_token_on_identical_resubscribe() {
        let state = AppCoreState::new_in_memory().expect("state");
        let active_token = CancellationToken::new();
        {
            let mut guard = state.futures_ws_cancel.lock().unwrap();
            *guard = Some(active_token.clone());
        }

        // Re-subscribing to the already-active (BTCUSDT, 15m) must NOT cancel the live WS token
        state
            .subscribe_futures_stream("btcusdt", "15m")
            .expect("idempotent subscribe");
        assert!(
            !active_token.is_cancelled(),
            "identical symbol+interval resubscribe must not tear down active futures WS stream"
        );

        // Switching to a different symbol/interval MUST cancel the previous WS token
        state
            .subscribe_futures_stream("SOLUSDT", "5m")
            .expect("switch subscribe");
        assert!(
            active_token.is_cancelled(),
            "switching symbol/interval must cancel previous futures WS stream"
        );
    }

    #[test]
    fn test_futures_emit_throttle_coalesces_bursts_and_flushes_trailing() {
        let mut throttle =
            FuturesEmitThrottle::new(Duration::from_millis(120), Duration::from_millis(150));
        let t0 = Instant::now();
        let mk_trade = |id: i64, price: f64| PublicTradeTick {
            id,
            symbol: "SOLUSDT".to_string(),
            price,
            qty: 1.0,
            is_buyer_maker: false,
            timestamp_ms: 1796451800000 + id,
        };
        let mk_depth = |ts: i64| OrderBookSnapshot {
            symbol: "SOLUSDT".to_string(),
            asks: vec![],
            bids: vec![],
            updated_at_ms: ts,
        };

        // Leading-edge trade and depth emit immediately
        assert_eq!(throttle.on_trade(t0, mk_trade(1, 210.0)).unwrap().id, 1);
        assert_eq!(
            throttle.on_depth(t0, mk_depth(100)).unwrap().updated_at_ms,
            100
        );
        assert!(throttle.next_flush_at().is_none());

        // Burst within throttle window gets buffered, keeping only the latest item
        assert!(throttle
            .on_trade(t0 + Duration::from_millis(20), mk_trade(2, 210.5))
            .is_none());
        assert!(throttle
            .on_trade(t0 + Duration::from_millis(40), mk_trade(3, 211.0))
            .is_none());
        assert!(throttle
            .on_depth(t0 + Duration::from_millis(50), mk_depth(200))
            .is_none());
        assert_eq!(
            throttle.next_flush_at(),
            Some(t0 + Duration::from_millis(120))
        );

        // Before 120ms, nothing flushes
        assert_eq!(throttle.flush_due(t0 + Duration::from_millis(110)), (None, None));

        // At 120ms, latest buffered trade flushes; depth still waits until 150ms
        let (flushed_tr, flushed_ob) = throttle.flush_due(t0 + Duration::from_millis(120));
        assert_eq!(flushed_tr.unwrap().id, 3);
        assert!(flushed_ob.is_none());
        assert_eq!(
            throttle.next_flush_at(),
            Some(t0 + Duration::from_millis(150))
        );

        // At 150ms, latest buffered depth flushes and queue becomes idle
        let (flushed_tr2, flushed_ob2) = throttle.flush_due(t0 + Duration::from_millis(150));
        assert!(flushed_tr2.is_none());
        assert_eq!(flushed_ob2.unwrap().updated_at_ms, 200);
        assert!(throttle.next_flush_at().is_none());

        // Kline throttling: intra-bar forming updates coalesce within 120ms, closed bar flushes immediately
        let mk_kline = |close: f64, is_closed: bool| FuturesKlineUpdate {
            symbol: "SOLUSDT".to_string(),
            interval: "15m".to_string(),
            bar: bcm_core::KlineBar {
                open_time_ms: 1796451300000,
                open: 210.0,
                high: close + 0.5,
                low: 209.5,
                close,
                volume: 100.0,
                close_time_ms: 1796452200000,
                quote_volume: 21000.0,
                is_closed,
            },
        };
        let t1 = t0 + Duration::from_millis(200);
        assert_eq!(throttle.on_kline(t1, mk_kline(210.5, false)).unwrap().bar.close, 210.5);
        assert!(throttle.on_kline(t1 + Duration::from_millis(30), mk_kline(210.8, false)).is_none());
        assert!(throttle.on_kline(t1 + Duration::from_millis(60), mk_kline(211.2, false)).is_none());
        assert!(throttle.flush_due_kline(t1 + Duration::from_millis(100)).is_none());
        let flushed_kl = throttle.flush_due_kline(t1 + Duration::from_millis(120)).unwrap();
        assert_eq!(flushed_kl.bar.close, 211.2);
        // Closed bar bypasses throttle immediately
        let closed_kl = throttle.on_kline(t1 + Duration::from_millis(130), mk_kline(211.9, true)).unwrap();
        assert!(closed_kl.bar.is_closed);
    }

    #[test]
    fn test_personal_api_disabled_by_default_and_secret_status_masks_readonly_keys() {
        let state = AppCoreState::new_in_memory().expect("in-memory state");
        let settings = state.get_settings_sync().expect("settings");
        assert!(
            !settings.personal_readonly_api_enabled,
            "personal read-only API must default to OFF"
        );

        state
            .save_secret_sync("binance_readonly_api_key", "bn_ro_key_1234567890abcd")
            .expect("save api key");
        state
            .save_secret_sync("binance_readonly_api_secret", "bn_ro_sec_0987654321zyxw")
            .expect("save api secret");

        let status = state.get_secret_status_sync().expect("secret status");
        assert!(status.has_binance_readonly_api_key);
        assert!(status.has_binance_readonly_api_secret);
        assert_eq!(status.binance_readonly_api_key_masked, "bn_r****abcd");
        assert_eq!(status.binance_readonly_api_secret_masked, "bn_r****zyxw");
        assert!(!status.secret_storage_backend.is_empty());

        // While disabled, loading personal API credentials MUST be rejected
        let disabled_err = state
            .load_personal_api_credentials_sync()
            .expect_err("disabled personal API must refuse credential loading");
        assert!(disabled_err.contains("默认关闭"));

        // Enabling allows loading encrypted credentials
        state
            .save_settings_sync(AppSettings {
                personal_readonly_api_enabled: true,
                ..settings
            })
            .expect("enable personal api");
        let (k, s) = state
            .load_personal_api_credentials_sync()
            .expect("enabled personal API loads decrypted keys");
        assert_eq!(k.as_str(), "bn_ro_key_1234567890abcd");
        assert_eq!(s.as_str(), "bn_ro_sec_0987654321zyxw");
    }

    #[test]
    fn test_restart_ws_stream_without_tokio_reactor_succeeds() {
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let tmp = temp_dir.path().join("bcm_ws_reactor_test.sqlite3");
        let state = AppCoreState::open_at(&tmp).expect("open disk state");
        state.restart_ws_stream(ProxyMode::default());
        state.shutdown.cancel();
        drop(state);
    }

    #[tokio::test]
    async fn test_issue_639_restart_ws_stream_inside_tokio_runtime_does_not_panic() {
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let tmp = temp_dir.path().join("bcm_ws_inside_tokio_test.sqlite3");
        let state = AppCoreState::open_at(&tmp).expect("open disk state");
        state.restart_ws_stream(ProxyMode::default());
        state.shutdown.cancel();
        drop(state);
    }

    #[test]
    fn test_merge_ticker_preserves_24hr_stats_on_trade_tick_and_ignores_stale_rest() {
        let mut map = HashMap::new();
        // 1) Initial 24hr REST snapshot populates open/high/low/quote_volume
        merge_ticker_into_map(
            &mut map,
            TickerTick {
                symbol: "BTCUSDT".into(),
                last_price: 44800.0,
                open_price: 44000.0,
                high_price: 45100.0,
                low_price: 43500.0,
                quote_volume: 1_500_000_000.0,
                event_time_ms: 1_796_554_000_000,
            },
        );
        // 2) Live trade tick arrives later and updates last_price while preserving 24h open_price
        let trade = PublicTradeTick {
            id: 42,
            symbol: "BTCUSDT".into(),
            price: 45200.0,
            qty: 0.5,
            is_buyer_maker: false,
            timestamp_ms: 1_796_554_005_000,
        };
        let tick_upd = trade_tick_to_ticker_update(&trade, 1_796_554_005_000).expect("trade tick");
        merge_ticker_into_map(&mut map, tick_upd);
        let after_trade = map.get("BTCUSDT").expect("btc");
        assert!((after_trade.last_price - 45200.0).abs() < 1e-6);
        assert!((after_trade.open_price - 44000.0).abs() < 1e-6);
        assert!((after_trade.high_price - 45200.0).abs() < 1e-6);
        assert!((after_trade.quote_volume - 1_500_000_000.0).abs() < 1e-6);

        // 3) Stale REST snapshot (older event_time_ms) must NOT overwrite newer trade last_price
        merge_ticker_into_map(
            &mut map,
            TickerTick {
                symbol: "BTCUSDT".into(),
                last_price: 44750.0,
                open_price: 44000.0,
                high_price: 45100.0,
                low_price: 43500.0,
                quote_volume: 1_500_000_000.0,
                event_time_ms: 1_796_554_001_000,
            },
        );
        assert!((map.get("BTCUSDT").unwrap().last_price - 45200.0).abs() < 1e-6);

        // 4) A full 24h tick with open_price == 0.0 but positive high/low/quote_volume must update 24h fields
        merge_ticker_into_map(
            &mut map,
            TickerTick {
                symbol: "BTCUSDT".into(),
                last_price: 45300.0,
                open_price: 0.0,
                high_price: 45500.0,
                low_price: 43000.0,
                quote_volume: 1_900_000_000.0,
                event_time_ms: 1_796_554_010_000,
            },
        );
        let after_zero_open_full = map.get("BTCUSDT").expect("btc zero-open full");
        assert!((after_zero_open_full.high_price - 45500.0).abs() < 1e-6);
        assert!((after_zero_open_full.low_price - 43000.0).abs() < 1e-6);
        assert!((after_zero_open_full.quote_volume - 1_900_000_000.0).abs() < 1e-6);
    }

    #[test]
    fn test_trade_tick_to_ticker_update_does_not_forge_24h_bounds() {
        let trade = PublicTradeTick {
            id: 99,
            symbol: "BTCUSDT".into(),
            price: 47_547.7,
            qty: 0.1,
            is_buyer_maker: false,
            timestamp_ms: 1_796_554_010_000,
        };
        // Even if host local clock is ahead, keep exchange timestamp so 24h WS updates aren't shadowed
        let tick = trade_tick_to_ticker_update(&trade, 1_796_554_099_000).expect("trade tick");
        assert_eq!(tick.open_price, 0.0);
        assert_eq!(tick.high_price, 0.0);
        assert_eq!(tick.low_price, 0.0);
        assert_eq!(tick.quote_volume, 0.0);
        assert_eq!(tick.event_time_ms, 1_796_554_010_000);

        // Partial trade tick before 24h snapshot must backfill cleanly once 24h snapshot arrives
        let mut map = HashMap::new();
        merge_ticker_into_map(&mut map, tick.clone());
        merge_ticker_into_map(
            &mut map,
            TickerTick {
                symbol: "BTCUSDT".into(),
                last_price: 47_540.0,
                open_price: 47_000.0,
                high_price: 48_750.0,
                low_price: 46_045.3,
                quote_volume: 1_800_000_000.0,
                event_time_ms: 1_796_554_005_000,
            },
        );
        let backfilled = map.get("BTCUSDT").expect("backfilled btc");
        assert!((backfilled.last_price - 47_547.7).abs() < 1e-6);
        assert!((backfilled.high_price - 48_750.0).abs() < 1e-6);
        assert!((backfilled.low_price - 46_045.3).abs() < 1e-6);
        assert!((backfilled.open_price - 47_000.0).abs() < 1e-6);
    }

    #[tokio::test]
    async fn test_sandbox_blocks_outbound_notifications_and_test_channel() {
        use bcm_notify::NotifyEndpointOverrides;
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
        let addr = listener.local_addr().expect("addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let h = hits_clone.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = socket.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let body = r#"{"code":200,"msg":"ok"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let base_url = format!("http://{addr}");
        let bus = Arc::new(NotificationBus::new_with_endpoints_no_proxy(
            NotifyEndpointOverrides {
                pushplus_wechat_url: format!("{base_url}/pp_wechat"),
                pushplus_voice_url: format!("{base_url}/pp_voice"),
                wxpusher_url: format!("{base_url}/wxpusher"),
                miaotixing_url: format!("{base_url}/miao"),
            },
        ));

        let mut state = AppCoreState::new_in_memory().expect("in-memory state");
        state.set_notify_bus_for_test(bus);
        state.set_runtime_profile(Some("dogfood".into()));
        state
            .save_settings_sync(AppSettings {
                feishu_enabled: true,
                wechat_pushplus_enabled: true,
                wxpusher_enabled: true,
                voice_phone_enabled: true,
                ..AppSettings::default()
            })
            .expect("save settings");
        state
            .save_secret_sync("feishu_webhook", &format!("{base_url}/feishu"))
            .expect("feishu secret");
        state
            .save_secret_sync("pushplus_token", "pp_tok_sandbox_test")
            .expect("pp secret");

        let (_ev, outcome) = state
            .dispatch_and_record_demo_alert()
            .await
            .expect("demo alert in sandbox must still succeed locally");
        assert!(
            outcome.delivered.is_empty(),
            "sandbox must not report delivered outbound channels"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "sandbox must never send HTTP notifications"
        );
        let logs = state.list_alerts_sync(10).expect("alert logs");
        assert_eq!(logs.len(), 1, "alert must still be recorded in SQLite");

        let test_res = state
            .run_test_channel(ChannelKind::WechatPushPlus)
            .await
            .expect("test channel result");
        assert!(!test_res.ok);
        assert!(
            test_res.message.contains("试用分身已屏蔽外发通道"),
            "unexpected test_channel message: {}",
            test_res.message
        );
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn test_derivatives_overview_cache_coalesces_concurrent_bursts() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let oi_hits = Arc::new(AtomicUsize::new(0));
        let oi_hits_clone = oi_hits.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let hits = oi_hits_clone.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let now_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0);
                    let fut_next = now_ms + 3_600_000;
                    let body = if first.contains("/fapi/v1/premiumIndex?symbol=BTCUSDT") {
                        format!(
                            r#"{{"symbol":"BTCUSDT","markPrice":"45100.0","indexPrice":"45110.0","lastFundingRate":"0.0001","nextFundingTime":{fut_next}}}"#
                        )
                    } else if first.contains("/fapi/v1/premiumIndex") {
                        format!(
                            r#"[{{"symbol":"BTCUSDT","markPrice":"45100.0","indexPrice":"45110.0","lastFundingRate":"0.0001","nextFundingTime":{fut_next}}}]"#
                        )
                    } else if first.contains("/futures/data/openInterestHist") {
                        hits.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(60)).await;
                        r#"[{"symbol":"BTCUSDT","sumOpenInterest":"110000.0","sumOpenInterestValue":"4950000000.0","timestamp":1796453100000},{"symbol":"BTCUSDT","sumOpenInterest":"113700.0","sumOpenInterestValue":"5127870000.0","timestamp":1796453400000}]"#.to_string()
                    } else if first.contains("/futures/data/topLongShortPositionRatio") {
                        r#"[{"symbol":"BTCUSDT","longAccount":"0.60","shortAccount":"0.40","longShortRatio":"1.50","timestamp":1796453400000}]"#.to_string()
                    } else if first.contains("/futures/data/takerlongshortRatio") {
                        r#"[{"buySellRatio":"1.10","buyVol":"550.0","sellVol":"500.0","timestamp":1796453400000}]"#.to_string()
                    } else {
                        "[]".to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);
        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));

        let (r1, r2, r3) = tokio::join!(
            state.get_or_fetch_derivatives_overview_with_client(
                &client,
                "BTCUSDT",
                "5m",
                AppCoreState::DERIVATIVES_CACHE_TTL_MS,
            ),
            state.get_or_fetch_derivatives_overview_with_client(
                &client,
                "btcusdt",
                "5m",
                AppCoreState::DERIVATIVES_CACHE_TTL_MS,
            ),
            state.get_or_fetch_derivatives_overview_with_client(
                &client,
                "BTCUSDT",
                "5m",
                AppCoreState::DERIVATIVES_CACHE_TTL_MS,
            ),
        );
        let ov1 = r1.expect("ov1");
        let ov2 = r2.expect("ov2");
        let ov3 = r3.expect("ov3");
        let ov4 = state
            .get_or_fetch_derivatives_overview_with_client(
                &client,
                "BTCUSDT",
                "5m",
                AppCoreState::DERIVATIVES_CACHE_TTL_MS,
            )
            .await
            .expect("ov4 cached");

        assert_eq!(ov1.symbol, "BTCUSDT");
        assert!((ov2.current_oi_usdt - ov1.current_oi_usdt).abs() < 1.0);
        assert!((ov3.current_oi_usdt - ov1.current_oi_usdt).abs() < 1.0);
        assert!((ov4.current_oi_usdt - ov1.current_oi_usdt).abs() < 1.0);
        assert_eq!(
            oi_hits.load(Ordering::SeqCst),
            1,
            "Concurrent startup callers + cache hit must issue only 1 upstream OI request"
        );
    }

    #[test]
    fn test_should_wake_popup_respects_opt_in_and_15s_cooldown() {
        let state = AppCoreState::new_in_memory().expect("state");

        // Runtime profile reflects has_alert_overlay in desktop vs sandbox mode and forwards app_version
        let normal_info = state.get_runtime_profile_info_with_version("0.5.4");
        assert_eq!(normal_info.has_alert_overlay, cfg!(desktop));
        assert_eq!(normal_info.app_version, "0.5.4");
        state.set_runtime_profile(Some("dogfood".into()));
        assert!(!state.get_runtime_profile_info().has_alert_overlay);
        state.set_runtime_profile(None);

        let make_ev = |category: AlertCategory, severity: AlertSeverity| AlertEvent {
            id: "ev-1".into(),
            category,
            severity,
            cooldown_key: "k".into(),
            title: "t".into(),
            summary: "s".into(),
            symbol: Some("BTCUSDT".into()),
            timestamp_ms: 100_000,
        };

        let trader_ev = make_ev(AlertCategory::TraderAction, AlertSeverity::Important);
        let critical_ev = make_ev(AlertCategory::MarketAnomaly, AlertSeverity::CriticalPhone);
        let test_ev = make_ev(AlertCategory::SystemTest, AlertSeverity::CriticalPhone);

        // Default OFF: nothing wakes popup
        assert!(!state.should_wake_popup(&trader_ev, 100_000));
        assert!(!state.should_wake_popup(&critical_ev, 100_000));
        assert!(!state.should_wake_popup(&test_ev, 100_000));

        // Manually opt in
        let mut s = state.get_settings_sync().expect("settings");
        s.popup_enabled = true;
        state.save_settings_sync(s).expect("save opt-in");

        // First non-critical event fires, second within 15s is throttled
        assert!(state.should_wake_popup(&trader_ev, 100_000));
        assert!(!state.should_wake_popup(&trader_ev, 110_000));
        // CriticalPhone and SystemTest bypass 15s host cooldown
        assert!(state.should_wake_popup(&critical_ev, 110_500));
        assert!(state.should_wake_popup(&test_ev, 111_000));
        // Still within 15s of last popup -> routine event throttled; >= 15s later fires again
        assert!(!state.should_wake_popup(&trader_ev, 120_000));
        assert!(state.should_wake_popup(&trader_ev, 126_000));
    }

    #[tokio::test]
    async fn test_strategy_config_sanitize_kill_switch_and_reset() {
        let state = AppCoreState::new_in_memory().expect("state");
        let dirty = StrategyConfig {
            auto_enabled: true,
            preset: StrategyPreset::RegimeAdaptive,
            symbols: vec![" btc usdt ".into(), "MUUSDT".into()],
            interval: "1h".into(),
            risk: bcm_strategy::StrategyRiskConfig {
                risk_per_trade_pct: 50.0,
                max_leverage: 100,
                daily_max_drawdown_pct: 80.0,
                max_open_positions: 20,
                initial_capital_usdt: 2_000.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let saved = state
            .save_strategy_config_sync(dirty)
            .await
            .expect("save strategy config");
        assert!(saved.config.auto_enabled);
        assert_eq!(saved.config.risk.max_leverage, 20);
        assert!((saved.config.risk.risk_per_trade_pct - 5.0).abs() < 1e-6);

        // Trigger Kill Switch disables automation and blocks restart until reset
        let killed = state
            .trigger_strategy_kill_switch_sync()
            .await
            .expect("kill switch");
        assert!(!killed.config.auto_enabled);
        assert!(killed.portfolio.kill_switch_triggered);
        assert!(state
            .save_strategy_config_sync(StrategyConfig {
                auto_enabled: true,
                ..Default::default()
            })
            .await
            .is_err());

        let reset = state
            .reset_paper_portfolio_sync(3_000.0)
            .await
            .expect("reset");
        assert!(!reset.portfolio.kill_switch_triggered);
        assert!((reset.portfolio.equity_usdt - 3_000.0).abs() < 1e-6);
    }

    #[tokio::test]
    async fn test_square_feed_cache_coalesces_inflight_and_respects_force_refresh() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        const {
            assert!(
                BAPI_POOL_TIMEOUT_SECS >= 10,
                "bapi_pool timeout must allow 240KB Square payloads to settle"
            );
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let h = hits_clone.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let seq = h.fetch_add(1, Ordering::SeqCst) + 1;
                    tokio::time::sleep(Duration::from_millis(60)).await;
                    let body = format!(
                        r#"{{"code":"000000","data":{{"contents":[{{"id":"sq-{seq}","cardType":"BUZZ_SHORT","contentType":1,"authorName":"广场信号源","squareAuthorId":"UID_SQ","username":"sq_user","date":1796539000,"content":"第 {seq} 次拉取 $BTCUSDT","likeCount":5,"commentCount":1,"quoteCount":0,"shareCount":0,"viewCount":100}}]}},"success":true}}"#
                    );
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = SquareClient::new(pool);
        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));
        let query = SquareFeedQuery {
            tab: SquareFeedTab::Discover,
            page_index: 1,
            page_size: 12,
            coin: None,
        };

        let (r1, r2) = tokio::join!(
            state.get_or_fetch_square_feed_with_client(
                &client,
                &query,
                AppCoreState::SQUARE_FEED_CACHE_TTL_MS,
            ),
            state.get_or_fetch_square_feed_with_client(
                &client,
                &query,
                AppCoreState::SQUARE_FEED_CACHE_TTL_MS,
            ),
        );
        let p1 = r1.expect("p1");
        let p2 = r2.expect("p2");
        assert_eq!(p1.posts.len(), 1);
        assert_eq!(p2.posts[0].id, p1.posts[0].id);

        // Warm cache hit within TTL
        let p3 = state
            .get_or_fetch_square_feed_with_client(
                &client,
                &query,
                AppCoreState::SQUARE_FEED_CACHE_TTL_MS,
            )
            .await
            .expect("p3 cached");
        assert_eq!(p3.posts[0].id, "sq-1");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "Concurrent startup pre-warm + SquareView open + warm read must issue only 1 HTTP request"
        );

        // SQLite cached posts must also be populated
        let db_cached = state.active_storage()
            .list_square_cached_post_jsons(10)
            .expect("list cached");
        assert!(db_cached.iter().any(|raw| raw.contains("sq-1")));

        // Force refresh (max_age_ms = 0) bypasses cache
        let p4 = state
            .get_or_fetch_square_feed_with_client(&client, &query, 0)
            .await
            .expect("p4 force refresh");
        assert_eq!(p4.posts[0].id, "sq-2");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn test_reset_paper_portfolio_clamps_extreme_and_nonfinite_capital() {
        let state = AppCoreState::new_in_memory().expect("state");
        let huge = state
            .reset_paper_portfolio_sync(1e308)
            .await
            .expect("reset huge");
        assert!(
            (huge.config.risk.initial_capital_usdt - 10_000_000.0).abs() < 1e-6,
            "1e308 must clamp to 10_000_000.0, got {}",
            huge.config.risk.initial_capital_usdt
        );

        let nan_res = state
            .reset_paper_portfolio_sync(f64::NAN)
            .await
            .expect("reset nan");
        assert!(
            (nan_res.config.risk.initial_capital_usdt - 1_000.0).abs() < 1e-6,
            "NaN must fallback to 1_000.0, got {}",
            nan_res.config.risk.initial_capital_usdt
        );

        let neg_res = state
            .reset_paper_portfolio_sync(-500.0)
            .await
            .expect("reset neg");
        assert!((neg_res.config.risk.initial_capital_usdt - 10.0).abs() < 1e-6);
    }

    #[tokio::test]
    async fn test_get_or_fetch_trader_snapshot_coalesces_concurrent_and_reuses_cache_and_range_stats() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let detail_hits = Arc::new(AtomicUsize::new(0));
        let orders_hits = Arc::new(AtomicUsize::new(0));
        let perf_hits = Arc::new(AtomicUsize::new(0));

        let dh = detail_hits.clone();
        let oh = orders_hits.clone();
        let ph = perf_hits.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let d = dh.clone();
                let o = oh.clone();
                let p = ph.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let body = if first.contains("lead-portfolio/detail?") {
                        d.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(40)).await;
                        r#"{"code":"000000","data":{"leadPortfolioId":"5108371059752839168","nickname":"鎏渊","status":"ACTIVE","marginBalance":"100000.0","positionShow":false},"success":true}"#.to_string()
                    } else if first.contains("order-history") {
                        o.fetch_add(1, Ordering::SeqCst);
                        r#"{"code":"000000","data":{"total":1,"list":[{"symbol":"BTCUSDT","side":"BUY","positionSide":"LONG","executedQty":0.5,"avgPrice":90000.0,"totalPnl":0.0,"orderTime":1796000000000,"orderUpdateTime":1796000000000}]},"success":true}"#.to_string()
                    } else if first.contains("lead-portfolio/performance?") {
                        p.fetch_add(1, Ordering::SeqCst);
                        let roi = if first.contains("timeRange=7D") { 12.5 } else { 90.0 };
                        format!(r#"{{"code":"000000","data":{{"roi":{roi},"pnl":1000.0,"mdd":5.0,"winRate":60.0,"winOrders":3,"totalOrder":5}},"success":true}}"#)
                    } else if first.contains("lead-portfolio/chart-data?") {
                        r#"{"code":"000000","data":[{"dateTime":1796000000000,"value":10.0}],"success":true}"#.to_string()
                    } else if first.contains("lead-portfolio/performance/coin?") {
                        r#"{"code":"000000","data":{"data":[{"asset":"BTC","volume":100.0}]},"success":true}"#.to_string()
                    } else {
                        r#"{"code":"000000","data":{"total":0,"list":[]},"success":true}"#.to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));

        // Concurrent 30D + 30D + 7D requests for the same pid serialize via per-pid inflight lock:
        // only 1 full snapshot fetch (detail_hits=1, orders_hits=1), and 7D reuses positions + fetches range stats.
        let (r1, r2, r3, r_7d_concurrent) = tokio::join!(
            state.get_or_fetch_trader_snapshot_with_client(
                &client,
                "5108371059752839168",
                "30D",
                AppCoreState::TRADER_SNAPSHOT_CACHE_TTL_MS,
            ),
            state.get_or_fetch_trader_snapshot_with_client(
                &client,
                "5108371059752839168",
                "30D",
                AppCoreState::TRADER_SNAPSHOT_CACHE_TTL_MS,
            ),
            state.get_or_fetch_trader_snapshot_with_client(
                &client,
                "5108371059752839168",
                "30D",
                AppCoreState::TRADER_SNAPSHOT_CACHE_TTL_MS,
            ),
            state.get_or_fetch_trader_snapshot_with_client(
                &client,
                "5108371059752839168",
                "7D",
                AppCoreState::TRADER_SNAPSHOT_CACHE_TTL_MS,
            ),
        );
        let s1 = r1.expect("s1");
        let s2 = r2.expect("s2");
        let s3 = r3.expect("s3");
        let s7d = r_7d_concurrent.expect("7D concurrent stats switch");
        let s4 = state
            .get_or_fetch_trader_snapshot_with_client(
                &client,
                "5108371059752839168",
                "30D",
                AppCoreState::TRADER_SNAPSHOT_CACHE_TTL_MS,
            )
            .await
            .expect("s4 cached");

        assert_eq!(s1.nickname, "鎏渊");
        assert_eq!(s2.nickname, "鎏渊");
        assert_eq!(s3.nickname, "鎏渊");
        assert_eq!(s4.nickname, "鎏渊");
        assert_eq!(s7d.time_range, "7D");
        assert!((s7d.roi_30d - 12.5).abs() < 1e-6);
        assert_eq!(s7d.positions.len(), s1.positions.len());
        assert_eq!(detail_hits.load(Ordering::SeqCst), 1);
        assert_eq!(orders_hits.load(Ordering::SeqCst), 1);
        assert_eq!(perf_hits.load(Ordering::SeqCst), 2);

        // Anti-daisy-chain check: even if fetched_at_ms is fresh, an aged positions_fetched_at_ms (>30s)
        // must trigger a full fetch rather than reusing stale positions indefinitely.
        {
            let now_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            let mut w = state.trader_snapshot_cache.write().await;
            let stale_pos_ts = now_ms - AppCoreState::TRADER_SNAPSHOT_POSITIONS_REUSE_TTL_MS - 5_000;
            for (pts, snap) in w.values_mut() {
                *pts = stale_pos_ts;
                snap.fetched_at_ms = now_ms;
            }
        }
        let s90d = state
            .get_or_fetch_trader_snapshot_with_client(
                &client,
                "5108371059752839168",
                "90D",
                AppCoreState::TRADER_SNAPSHOT_CACHE_TTL_MS,
            )
            .await
            .expect("90D with stale positions must full-refetch");
        assert_eq!(s90d.time_range, "90D");
        assert_eq!(detail_hits.load(Ordering::SeqCst), 2);
        assert_eq!(orders_hits.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn test_copy_lobby_cache_coalesces_inflight_persists_default_and_respects_force_refresh() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let h = hits_clone.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let seq = h.fetch_add(1, Ordering::SeqCst) + 1;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    let nick = if req.contains(r#""timeRange":"7D""#) {
                        format!("七日榜-{seq}")
                    } else {
                        format!("默认榜-{seq}")
                    };
                    let body = format!(
                        r#"{{"code":"000000","data":{{"total":1,"list":[{{"leadPortfolioId":"5108371059752839168","nickname":"{nick}","currentCopyCount":10,"maxCopyCount":600,"roi":120.0,"pnl":100000.0,"aum":500000.0,"mdd":10.0,"winRate":65.0,"chartItems":[]}}]}},"success":true}}"#
                    );
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));
        let default_query = LobbyQuery {
            page_number: 1,
            page_size: 20,
            time_range: "30D".into(),
            data_type: "PNL".into(),
            nickname: "".into(),
            hide_full: false,
        };

        // Concurrent startup prewarm + UI mount coalesce into 1 upstream request
        let (r1, r2) = tokio::join!(
            state.get_or_fetch_copy_lobby_with_client(
                &client,
                &default_query,
                AppCoreState::COPY_LOBBY_CACHE_TTL_MS,
            ),
            state.get_or_fetch_copy_lobby_with_client(
                &client,
                &default_query,
                AppCoreState::COPY_LOBBY_CACHE_TTL_MS,
            ),
        );
        let p1 = r1.expect("p1");
        let p2 = r2.expect("p2");
        assert_eq!(p1.items[0].nickname, "默认榜-1");
        assert_eq!(p2.items[0].nickname, "默认榜-1");

        // Warm hit within TTL reuses memory cache
        let p3 = state
            .get_or_fetch_copy_lobby_with_client(
                &client,
                &default_query,
                AppCoreState::COPY_LOBBY_CACHE_TTL_MS,
            )
            .await
            .expect("p3 cached");
        assert_eq!(p3.items[0].nickname, "默认榜-1");
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Default page persisted to SQLite fallback
        let db_cached = state
            .load_cached_copy_lobby_sync()
            .expect("load sqlite lobby")
            .expect("default lobby cached");
        assert_eq!(db_cached.items[0].nickname, "默认榜-1");

        // Non-default query hits upstream and must NOT overwrite default SQLite cache
        let q7d = LobbyQuery {
            time_range: "7D".into(),
            ..default_query.clone()
        };
        let p7d = state
            .get_or_fetch_copy_lobby_with_client(
                &client,
                &q7d,
                AppCoreState::COPY_LOBBY_CACHE_TTL_MS,
            )
            .await
            .expect("7d");
        assert_eq!(p7d.items[0].nickname, "七日榜-2");
        assert_eq!(
            state
                .load_cached_copy_lobby_sync()
                .expect("reload")
                .expect("still default")
                .items[0]
                .nickname,
            "默认榜-1"
        );

        // Force refresh (max_age_ms = 0) bypasses memory cache and updates SQLite fallback
        let p4 = state
            .get_or_fetch_copy_lobby_with_client(&client, &default_query, 0)
            .await
            .expect("p4 force refresh");
        assert_eq!(p4.items[0].nickname, "默认榜-3");
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        assert_eq!(
            state
                .load_cached_copy_lobby_sync()
                .expect("reload updated")
                .expect("updated default")
                .items[0]
                .nickname,
            "默认榜-3"
        );
    }

    #[tokio::test]
    async fn test_save_secret_and_strategy_config_reject_insecure_remote_urls() {
        let state = AppCoreState::new_in_memory().expect("in-memory state");

        assert!(
            state
                .save_secret_sync("feishu_webhook", "http://open.feishu.cn/open-apis/bot/v2/hook/abc")
                .is_err(),
            "remote http:// feishu_webhook must be rejected"
        );
        assert!(
            state
                .save_secret_sync("feishu_webhook", "not-a-url")
                .is_err(),
            "malformed feishu_webhook must be rejected"
        );
        assert!(
            state
                .save_secret_sync("feishu_webhook", "https://open.feishu.cn/open-apis/bot/v2/hook/abc")
                .is_ok(),
            "https:// feishu_webhook must succeed"
        );
        assert!(
            state.save_secret_sync("feishu_webhook", "").is_ok(),
            "clearing feishu_webhook with empty string must succeed"
        );

        let bad_strategy = StrategyConfig {
            ai_filter: bcm_strategy::AiFilterConfig {
                enabled: true,
                endpoint_url: "http://remote-ai.example.com/v1/chat/completions".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(
            state.save_strategy_config_sync(bad_strategy).await.is_err(),
            "remote http:// ai_filter.endpoint_url must be rejected by save_strategy_config_sync"
        );

        let local_strategy = StrategyConfig {
            ai_filter: bcm_strategy::AiFilterConfig {
                enabled: true,
                endpoint_url: "http://127.0.0.1:11434/v1/chat/completions".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(
            state.save_strategy_config_sync(local_strategy).await.is_ok(),
            "loopback http:// ai_filter.endpoint_url must be allowed"
        );
    }

    #[tokio::test]
    async fn test_hot_path_caches_avoid_sqlite_reads_and_invalidate_on_writes() {
        use bcm_anomaly::PriceCondition;
        use bcm_core::WatchTier;

        let state = AppCoreState::new_in_memory().expect("in-memory state");
        let reads_before = state.active_storage().read_ops_count();

        for _ in 0..25 {
            let _ = state.get_settings_sync().expect("cached settings");
            let _ = state.get_anomaly_config_cached();
            let _ = state.list_price_alert_rules_cached();
            let _ = state.list_watched_traders_cached();
        }
        assert_eq!(
            state.active_storage().read_ops_count(),
            reads_before,
            "Repeated reads of settings/anomaly_config/rules/watched_traders must hit memory cache with 0 SQLite reads"
        );

        // Mutations must invalidate/update the memory caches immediately
        let mut next_settings = state.get_settings_sync().expect("settings");
        next_settings.voice_phone_enabled = true;
        state
            .save_settings_sync(next_settings)
            .expect("save settings");
        assert!(state.get_settings_sync().unwrap().voice_phone_enabled);

        let mut next_cfg = state.get_anomaly_config_cached();
        next_cfg.rapid_move_1m_pct = 5.5;
        state
            .save_anomaly_config_sync(&next_cfg)
            .expect("save anomaly cfg");
        assert!((state.get_anomaly_config_cached().rapid_move_1m_pct - 5.5).abs() < 1e-6);

        let rules_after_add = state
            .upsert_price_alert_rule_sync(&PriceAlertRule {
                id: "r-cache-1".into(),
                symbol: "BTCUSDT".into(),
                condition: PriceCondition::CrossAbove,
                target_price: 99_000.0,
                note: "cache test".into(),
                phone_call_enabled: true,
                one_shot: true,
                enabled: true,
                triggered_at_ms: None,
                created_at_ms: 1_000,
            })
            .expect("upsert rule");
        assert_eq!(rules_after_add.len(), 1);
        assert_eq!(state.list_price_alert_rules_cached().len(), 1);
        let rules_after_del = state
            .delete_price_alert_rule_sync("r-cache-1")
            .expect("delete rule");
        assert!(rules_after_del.is_empty());
        assert!(state.list_price_alert_rules_cached().is_empty());

        // Rule IDs with surrounding whitespace must still be evicted from cache on delete
        let _ = state
            .upsert_price_alert_rule_sync(&PriceAlertRule {
                id: "  r-cache-ws  ".into(),
                symbol: "ETHUSDT".into(),
                condition: PriceCondition::CrossBelow,
                target_price: 2_000.0,
                note: "ws".into(),
                phone_call_enabled: false,
                one_shot: true,
                enabled: true,
                triggered_at_ms: None,
                created_at_ms: 2_000,
            })
            .expect("upsert ws rule");
        let after_ws_del = state
            .delete_price_alert_rule_sync("r-cache-ws")
            .expect("delete ws rule");
        assert!(after_ws_del.is_empty());
        assert!(state.list_price_alert_rules_cached().is_empty());

        let watched_after_add = state
            .upsert_watched_trader_sync(&WatchedTraderRecord {
                portfolio_id: "5108371059752839168".into(),
                nickname: "鎏渊".into(),
                avatar_url: None,
                tier: WatchTier::VipSubSecond,
                alerts_enabled: true,
                phone_call_enabled: false,
                added_at_ms: 1_000,
            })
            .expect("upsert trader");
        assert_eq!(watched_after_add.len(), 1);
        assert_eq!(state.list_watched_traders_cached().len(), 1);
        let watched_after_del = state
            .remove_watched_trader_sync("5108371059752839168")
            .expect("remove trader");
        assert!(watched_after_del.is_empty());
        assert!(state.list_watched_traders_cached().is_empty());
    }

    #[tokio::test]
    async fn test_derivatives_client_shares_cg_cache_and_bounds_cache_and_inflight() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let state = AppCoreState::new_in_memory().expect("state");

        // Shared CoinGlass cache & HTTP client across repeated derivatives_client() calls
        let c1 = state.derivatives_client().await;
        let c2 = state.derivatives_client().await;
        assert!(
            Arc::ptr_eq(c1.cg_cache(), c2.cg_cache()),
            "DerivativesClient instances must share AppCoreState cg_cache"
        );
        assert!(Arc::ptr_eq(
            c1.cg_cache(),
            state.derivatives_http_pool.read().await.cg_cache()
        ));

        // Mock upstream for 40 distinct symbols + 40 distinct square feed pages
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let now_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0);
                    let fut_next = now_ms + 3_600_000;
                    let body = if first.contains("/fapi/v1/premiumIndex?") {
                        format!(
                            r#"{{"symbol":"BTCUSDT","markPrice":"45100.0","indexPrice":"45110.0","lastFundingRate":"0.0001","nextFundingTime":{fut_next}}}"#
                        )
                    } else if first.contains("/fapi/v1/premiumIndex") {
                        format!(
                            r#"[{{"symbol":"BTCUSDT","markPrice":"45100.0","indexPrice":"45110.0","lastFundingRate":"0.0001","nextFundingTime":{fut_next}}}]"#
                        )
                    } else if first.contains("/futures/data/openInterestHist") {
                        r#"[{"symbol":"BTCUSDT","sumOpenInterest":"110000.0","sumOpenInterestValue":"4950000000.0","timestamp":1796453100000},{"symbol":"BTCUSDT","sumOpenInterest":"113700.0","sumOpenInterestValue":"5127870000.0","timestamp":1796453400000}]"#.to_string()
                    } else if first.contains("/bapi/composite/") {
                        r#"{"code":"000000","data":{"contents":[]},"success":true}"#.to_string()
                    } else {
                        "[]".to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let deriv_client = DerivativesClient::with_proxy(pool.clone(), &ProxyMode::DirectFirstAuto);
        let square_client = SquareClient::new(pool);

        for i in 0..40 {
            let sym = format!("SYM{i}USDT");
            let _ = state
                .get_or_fetch_derivatives_overview_with_client(
                    &deriv_client,
                    &sym,
                    "5m",
                    AppCoreState::DERIVATIVES_CACHE_TTL_MS,
                )
                .await
                .expect("deriv fetch");
            let _ = state
                .get_or_fetch_square_feed_with_client(
                    &square_client,
                    &SquareFeedQuery {
                        tab: SquareFeedTab::Discover,
                        page_index: (i as u32) + 1,
                        page_size: 12,
                        coin: None,
                    },
                    AppCoreState::SQUARE_FEED_CACHE_TTL_MS,
                )
                .await
                .expect("square fetch");
        }

        assert!(
            state.derivatives_cache.read().await.len() <= MAX_DERIVATIVES_CACHE_ENTRIES,
            "derivatives_cache must remain bounded at {MAX_DERIVATIVES_CACHE_ENTRIES}"
        );
        assert!(
            state.derivatives_inflight.lock().await.len() <= 1,
            "completed derivatives_inflight entries must be pruned"
        );
        assert!(
            state.square_feed_inflight.lock().await.len() <= 1,
            "completed square_feed_inflight entries must be pruned"
        );
    }

    #[tokio::test]
    async fn test_channel_test_and_alert_logs_use_localized_zh_names() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let state = AppCoreState::new_in_memory().expect("in-memory state");
        let res = state
            .run_test_channel(ChannelKind::FeishuWebhook)
            .await
            .expect("test channel result");
        assert!(!res.ok);
        assert!(
            res.message.contains("飞书卡片") && !res.message.contains("FeishuWebhook"),
            "run_test_channel must display Chinese channel name, got: {}",
            res.message
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = socket.read(&mut buf).await;
                    let body = r#"{"code":0,"msg":"success"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        state
            .save_secret_sync("feishu_webhook", &format!("http://{addr}/hook"))
            .expect("save feishu");
        let mut settings = state.get_settings_sync().expect("settings");
        settings.feishu_enabled = true;
        state.save_settings_sync(settings).expect("save settings");

        let (_ev, outcome) = state
            .dispatch_and_record_demo_alert()
            .await
            .expect("dispatch demo");
        assert_eq!(outcome.delivered, vec![ChannelKind::FeishuWebhook]);
        let logs = state.list_alerts_sync(10).expect("list alerts");
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].delivered_channels, vec!["飞书卡片".to_string()]);
    }

    #[tokio::test]
    async fn test_proxy_switch_cancels_stale_probe_token_and_preserves_latest_settings() {
        let state = AppCoreState::new_in_memory().expect("in-memory state");

        let t1 = state.begin_proxy_probe_token();
        assert!(!t1.is_cancelled());

        // Switching proxy again cancels previous background probe token immediately
        let t2 = state.begin_proxy_probe_token();
        assert!(t1.is_cancelled(), "stale proxy probe token must be cancelled");
        assert!(!t2.is_cancelled());

        // Explicit probe cancels pending background proxy probe token
        state.cancel_background_proxy_probe();
        assert!(t2.is_cancelled(), "explicit probe must cancel background proxy probe token");

        // Rapid proxy switching updates both cache and SQLite cleanly
        let s1 = AppSettings {
            proxy_mode: ProxyMode::SystemProxy,
            ..AppSettings::default()
        };
        let pools1 = state
            .apply_and_save_settings(s1)
            .await
            .expect("switch to system_proxy");
        assert!(pools1.is_some());

        let s2 = AppSettings {
            proxy_mode: ProxyMode::DirectFirstAuto,
            ..AppSettings::default()
        };
        let pools2 = state
            .apply_and_save_settings(s2)
            .await
            .expect("switch back to direct_first_auto");
        assert!(pools2.is_some());

        let cached = state.get_settings_sync().expect("cached settings");
        let stored = state.active_storage().load_settings().expect("stored settings");
        assert_eq!(cached.proxy_mode, ProxyMode::DirectFirstAuto);
        assert_eq!(stored.proxy_mode, ProxyMode::DirectFirstAuto);
    }

    #[test]
    fn test_per_key_secret_decryption_failure_isolates_corrupted_row() {
        use bcm_storage::{SecretCipher, StorageError};

        struct SingleKeyFailCipher;
        impl SecretCipher for SingleKeyFailCipher {
            fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, StorageError> {
                Ok(plaintext.to_vec())
            }
            fn open(&self, ciphertext: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>, StorageError> {
                if ciphertext.windows(b"feishu".len()).any(|w| w == b"feishu") {
                    return Err(StorageError::SecretDecryptFailed);
                }
                Ok(zeroize::Zeroizing::new(ciphertext.to_vec()))
            }
        }

        let storage = Arc::new(
            Storage::open_in_memory(Arc::new(SingleKeyFailCipher)).expect("in-memory storage"),
        );
        storage
            .set_secret("feishu_webhook", "https://open.feishu.cn/open-apis/bot/v2/hook/abc123")
            .expect("save feishu");
        storage
            .set_secret("pushplus_token", "pp_valid_token_987654")
            .expect("save pushplus");
        storage
            .set_secret("coinglass_api_key", "cg_valid_key_112233")
            .expect("save coinglass");

        let state = AppCoreState::from_storage(storage).expect("from_storage");
        let channel_secrets = state
            .load_channel_secrets_sync()
            .expect("load_channel_secrets_sync must isolate single undecryptable key");
        assert!(channel_secrets.feishu_webhook_url.is_none());
        assert_eq!(
            channel_secrets.pushplus_token.as_deref().map(String::as_str),
            Some("pp_valid_token_987654")
        );

        let status = state
            .get_secret_status_sync()
            .expect("get_secret_status_sync must isolate single undecryptable key");
        assert!(!status.has_feishu_webhook);
        assert!(status.has_pushplus_token);
        assert!(status.has_coinglass_api_key);
    }

    #[test]
    fn test_open_at_recovers_corrupt_db_and_preserves_clean_startup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("bcm_corrupt_open_at.sqlite3");
        let wal_path = std::path::PathBuf::from(format!("{}-wal", db_path.display()));
        std::fs::write(&db_path, b"corrupt-db-bytes").expect("write corrupt db");
        std::fs::write(&wal_path, b"corrupt-wal-bytes").expect("write corrupt wal");

        let state = AppCoreState::open_at(&db_path)
            .expect("AppCoreState::open_at must self-heal from corrupt DB/WAL");
        let settings = state.get_settings_sync().expect("settings after recovery");
        assert_eq!(settings, AppSettings::default());
        drop(state);
    }

    #[tokio::test]
    async fn test_kill_switch_persists_state_even_when_testnet_secret_decryption_fails() {
        use bcm_strategy::ExecutionMode;
        use bcm_storage::{SecretCipher, StorageError};

        struct TestnetFailCipher;
        impl SecretCipher for TestnetFailCipher {
            fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, StorageError> {
                Ok(plaintext.to_vec())
            }
            fn open(&self, _ciphertext: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>, StorageError> {
                Err(StorageError::SecretDecryptFailed)
            }
        }

        let storage = Arc::new(
            Storage::open_in_memory(Arc::new(TestnetFailCipher)).expect("in-memory storage"),
        );
        storage
            .set_secret("binance_testnet_api_key", "tn-key")
            .expect("seed key");
        storage
            .set_secret("binance_testnet_api_secret", "tn-sec")
            .expect("seed sec");

        let state = AppCoreState::from_storage(storage).expect("from_storage");
        {
            let mut cfg = state.strategy_config.write().await;
            cfg.auto_enabled = true;
            cfg.mode = ExecutionMode::BinanceTestnet;
        }
        state.persist_strategy_state().await.expect("seed strategy_state");

        let err = state
            .trigger_strategy_kill_switch_sync()
            .await
            .expect_err("corrupted testnet secret must still surface warning");
        assert!(err.contains("Testnet 清仓报错"));

        let (persisted_cfg_raw, persisted_port_raw) = state.active_storage()
            .load_strategy_state()
            .expect("load persisted strategy_state")
            .expect("row must exist");
        let persisted_cfg: bcm_strategy::StrategyConfig =
            serde_json::from_str(&persisted_cfg_raw).expect("parse cfg");
        let persisted_port: bcm_strategy::PaperPortfolio =
            serde_json::from_str(&persisted_port_raw).expect("parse portfolio");
        assert!(
            !persisted_cfg.auto_enabled,
            "kill switch MUST persist auto_enabled=false even if Testnet secret decrypt fails"
        );
        assert!(persisted_port.kill_switch_triggered);
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    async fn spawn_mock_http_204_server() -> (std::net::SocketAddr, Arc<std::sync::atomic::AtomicBool>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock http");
        let addr = listener.local_addr().expect("mock http addr");
        let hit = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let hit_clone = Arc::clone(&hit);
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let hit_inner = Arc::clone(&hit_clone);
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = sock.read(&mut buf).await;
                    hit_inner.store(true, Ordering::SeqCst);
                    let _ = sock
                        .write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                });
            }
        });
        (addr, hit)
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    async fn spawn_mock_socks5_relay(
        target: std::net::SocketAddr,
    ) -> (std::net::SocketAddr, Arc<std::sync::atomic::AtomicBool>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock socks5");
        let addr = listener.local_addr().expect("mock socks5 addr");
        let hit = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let hit_clone = Arc::clone(&hit);
        tokio::spawn(async move {
            loop {
                let Ok((mut client, _)) = listener.accept().await else {
                    break;
                };
                let hit_inner = Arc::clone(&hit_clone);
                tokio::spawn(async move {
                    let mut greeting = [0u8; 2];
                    if client.read_exact(&mut greeting).await.is_err() || greeting[0] != 0x05 {
                        return;
                    }
                    let mut methods = vec![0u8; greeting[1] as usize];
                    if client.read_exact(&mut methods).await.is_err() {
                        return;
                    }
                    if client.write_all(&[0x05, 0x00]).await.is_err() {
                        return;
                    }
                    let mut req_head = [0u8; 4];
                    if client.read_exact(&mut req_head).await.is_err() {
                        return;
                    }
                    match req_head[3] {
                        0x01 => {
                            let mut dst = [0u8; 6];
                            if client.read_exact(&mut dst).await.is_err() {
                                return;
                            }
                        }
                        0x03 => {
                            let mut len = [0u8; 1];
                            if client.read_exact(&mut len).await.is_err() {
                                return;
                            }
                            let mut dst = vec![0u8; len[0] as usize + 2];
                            if client.read_exact(&mut dst).await.is_err() {
                                return;
                            }
                        }
                        0x04 => {
                            let mut dst = [0u8; 18];
                            if client.read_exact(&mut dst).await.is_err() {
                                return;
                            }
                        }
                        _ => return,
                    }
                    hit_inner.store(true, Ordering::SeqCst);
                    if let Ok(mut upstream) = tokio::net::TcpStream::connect(target).await {
                        let _ = client
                            .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                            .await;
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                    }
                });
            }
        });
        (addr, hit)
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    fn build_mock_updater_app() -> tauri::App<tauri::test::MockRuntime> {
        let mut ctx = tauri::test::mock_context(tauri::test::noop_assets());
        ctx.config_mut().plugins.0.insert(
            "updater".into(),
            serde_json::json!({
                "pubkey": "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDAwMDAwMDAwMDAwMDAwMDAKUldTQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUEK",
                "endpoints": []
            }),
        );
        tauri::test::mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(ctx)
            .expect("build mock tauri app")
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[tokio::test]
    async fn test_updater_supports_socks5_custom_proxy_end_to_end() {
        let (http_addr, http_hit) = spawn_mock_http_204_server().await;
        let (socks_addr, socks_hit) = spawn_mock_socks5_relay(http_addr).await;

        let app = build_mock_updater_app();
        let endpoint: tauri::Url = format!("http://{http_addr}/latest.json")
            .parse()
            .expect("endpoint url");

        for scheme in ["socks5", "socks5h"] {
            http_hit.store(false, Ordering::SeqCst);
            socks_hit.store(false, Ordering::SeqCst);
            let mode = ProxyMode::CustomProxy {
                url: format!("{scheme}://{socks_addr}"),
            };
            let res = check_desktop_updater(
                app.handle(),
                &mode,
                true,
                Some(vec![endpoint.clone()]),
                None,
            )
            .await
            .map(|(opt, strat)| (opt.is_some(), strat));

            assert!(
                res.is_ok(),
                "updater check via {scheme}:// proxy must succeed, got: {res:?}"
            );
            assert!(
                socks_hit.load(Ordering::SeqCst),
                "updater must connect through the configured {scheme}:// proxy"
            );
            assert!(
                http_hit.load(Ordering::SeqCst),
                "{scheme}:// relay must reach the mock update endpoint"
            );
        }
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[tokio::test]
    async fn test_updater_system_strategy_honors_explicit_socks5_and_fails_closed_on_invalid() {
        let (http_addr, http_hit) = spawn_mock_http_204_server().await;
        let (socks_addr, socks_hit) = spawn_mock_socks5_relay(http_addr).await;

        let app = build_mock_updater_app();
        let endpoint: tauri::Url = format!("http://{http_addr}/latest.json")
            .parse()
            .expect("endpoint url");

        // 1) macOS SOCKS-only / Windows socks= system proxy must route updater through SOCKS5
        let resolved_socks = bcm_binance::ResolvedSystemProxy {
            all_proxy: Some(format!("socks5h://{socks_addr}")),
            signature: Some(format!("macos=socks={socks_addr}")),
            ..bcm_binance::ResolvedSystemProxy::default()
        };
        let updater = build_desktop_updater_for_strategy(
            app.handle(),
            &UpdaterProxyStrategy::System,
            Some(&resolved_socks),
            Some(vec![endpoint.clone()]),
            None,
        )
        .expect("build updater with resolved socks5 system proxy");
        let check_res = updater.check().await.map(|opt| opt.is_some());
        assert!(
            check_res.is_ok(),
            "updater System strategy with SOCKS5 must succeed, got: {check_res:?}"
        );
        assert!(socks_hit.load(Ordering::SeqCst));
        assert!(http_hit.load(Ordering::SeqCst));

        // 2) Invalid system proxy must fail closed before building updater
        let bad_resolved = bcm_binance::ResolvedSystemProxy {
            invalid_error: Some("invalid system proxy env HTTPS_PROXY".into()),
            signature: Some("invalid=1".into()),
            ..bcm_binance::ResolvedSystemProxy::default()
        };
        let bad_res = build_desktop_updater_for_strategy(
            app.handle(),
            &UpdaterProxyStrategy::System,
            Some(&bad_resolved),
            Some(vec![endpoint]),
            None,
        );
        assert!(bad_res.is_err());
    }

    #[cfg(desktop)]
    #[test]
    fn test_updater_plan_passes_direct_first_and_proxy_validation() {
        assert_eq!(
            has_effective_system_proxy(),
            bcm_binance::has_usable_https_system_proxy(),
            "has_effective_system_proxy must reflect actual usable HTTPS system proxy detection"
        );
        assert_eq!(
            plan_updater_passes(&ProxyMode::DirectFirstAuto, false).unwrap(),
            vec![UpdaterProxyStrategy::Direct]
        );
        assert_eq!(
            plan_updater_passes(&ProxyMode::DirectFirstAuto, true).unwrap(),
            vec![UpdaterProxyStrategy::Direct, UpdaterProxyStrategy::System]
        );
        assert_eq!(
            plan_updater_passes(&ProxyMode::SystemProxy, false).unwrap(),
            vec![UpdaterProxyStrategy::System]
        );
        assert_eq!(
            plan_updater_passes(
                &ProxyMode::CustomProxy {
                    url: " socks5://127.0.0.1:1080 ".into()
                },
                true
            )
            .unwrap(),
            vec![UpdaterProxyStrategy::Custom(
                "socks5://127.0.0.1:1080".parse().unwrap()
            )]
        );
        assert!(
            plan_updater_passes(
                &ProxyMode::CustomProxy {
                    url: "ftp://127.0.0.1:21".into()
                },
                true
            )
            .is_err()
        );
        assert!(
            plan_updater_passes(&ProxyMode::CustomProxy { url: "  ".into() }, true).is_err()
        );
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[tokio::test]
    async fn test_updater_direct_first_auto_prefers_direct_and_falls_back_on_error() {
        let (http_addr, http_hit) = spawn_mock_http_204_server().await;
        let (socks_addr, socks_hit) = spawn_mock_socks5_relay(http_addr).await;
        let app = build_mock_updater_app();
        let proxy_url: tauri::Url = format!("socks5://{socks_addr}").parse().unwrap();

        // 1. Direct succeeds -> does not touch fallback proxy.
        let direct_endpoint: tauri::Url = format!("http://{http_addr}/latest.json").parse().unwrap();
        let (update, used) = check_desktop_updater_with_passes(
            app.handle(),
            vec![
                UpdaterProxyStrategy::Direct,
                UpdaterProxyStrategy::Custom(proxy_url.clone()),
            ],
            Some(vec![direct_endpoint]),
            None,
        )
        .await
        .expect("direct pass should succeed");
        assert!(update.is_none());
        assert_eq!(used, UpdaterProxyStrategy::Direct);
        assert!(http_hit.load(Ordering::SeqCst));
        assert!(
            !socks_hit.load(Ordering::SeqCst),
            "DirectFirstAuto must not touch fallback proxy when direct succeeds"
        );

        // 2. Direct fails (closed local port) -> falls back to proxy pass and succeeds.
        http_hit.store(false, Ordering::SeqCst);
        socks_hit.store(false, Ordering::SeqCst);
        let closed_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind closed listener");
        let closed_addr = closed_listener.local_addr().expect("closed addr");
        drop(closed_listener);

        let closed_endpoint: tauri::Url =
            format!("http://{closed_addr}/latest.json").parse().unwrap();
        let (update, used) = check_desktop_updater_with_passes(
            app.handle(),
            vec![
                UpdaterProxyStrategy::Direct,
                UpdaterProxyStrategy::Custom(proxy_url.clone()),
            ],
            Some(vec![closed_endpoint]),
            None,
        )
        .await
        .expect("fallback proxy pass should succeed after direct failure");
        assert!(update.is_none());
        assert_eq!(used, UpdaterProxyStrategy::Custom(proxy_url));
        assert!(socks_hit.load(Ordering::SeqCst));
        assert!(http_hit.load(Ordering::SeqCst));
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[tokio::test]
    async fn test_updater_custom_proxy_never_falls_back_to_direct() {
        let (http_addr, http_hit) = spawn_mock_http_204_server().await;
        let closed_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind closed listener");
        let closed_proxy_addr = closed_listener.local_addr().expect("closed proxy addr");
        drop(closed_listener);

        let app = build_mock_updater_app();
        let endpoint: tauri::Url = format!("http://{http_addr}/latest.json").parse().unwrap();
        let mode = ProxyMode::CustomProxy {
            url: format!("socks5://{closed_proxy_addr}"),
        };
        let err = check_desktop_updater(app.handle(), &mode, true, Some(vec![endpoint]), None)
            .await
            .err()
            .expect("dead custom proxy must fail rather than falling back to direct");
        assert!(
            err.contains("无法连接到 GitHub 更新服务器") || err.contains("检查版本更新失败"),
            "unexpected error: {err}"
        );
        assert!(
            !http_hit.load(Ordering::SeqCst),
            "CustomProxy must never bypass directly to endpoint when proxy fails"
        );

        let dl_msg = format_updater_error_zh(
            "下载并安装更新失败",
            &tauri_plugin_updater::Error::Network(
                "Download request failed with status: 403 Forbidden".into(),
            ),
        );
        assert!(
            dl_msg.contains("无法连接到 GitHub 更新服务器"),
            "HTTP 403/network download error must map to Chinese guidance, got: {dl_msg}"
        );
    }

    #[test]
    fn test_compute_alert_overlay_position_handles_high_dpi_and_negative_monitors() {
        // 1.0x: 1920x1032 work area at (0, 0) -> 380x184 overlay with (20, 16) margin
        let l_1x = compute_alert_overlay_position(
            0,
            0,
            1920,
            1032,
            1.0,
            ALERT_OVERLAY_MARGIN_X_LOGICAL,
            ALERT_OVERLAY_WORK_AREA_MARGIN_Y_LOGICAL,
        );
        assert_eq!(l_1x.x, 1920 - 380 - 20);
        assert_eq!(l_1x.y, 1032 - 184 - 16);
        assert_eq!((l_1x.width, l_1x.height), (380, 184));

        // 1.25x, 1.333x, 1.75x fractional DPI scales
        for (scale, exp_w, exp_h, exp_mx, exp_my) in [
            (1.25, 475, 230, 25, 20),
            (1.333, 507, 245, 27, 21),
            (1.75, 665, 322, 35, 28),
        ] {
            let layout = compute_alert_overlay_position(
                0,
                0,
                2560,
                1380,
                scale,
                ALERT_OVERLAY_MARGIN_X_LOGICAL,
                ALERT_OVERLAY_WORK_AREA_MARGIN_Y_LOGICAL,
            );
            assert_eq!((layout.width, layout.height), (exp_w, exp_h));
            assert_eq!(layout.x + exp_w as i32, 2560 - exp_mx);
            assert_eq!(layout.y + exp_h as i32, 1380 - exp_my);
        }

        // 1.5x Windows scaling: 2880x1548 work area at (0, 0) -> 570x276 overlay with (30, 24) margin
        let l_15x = compute_alert_overlay_position(
            0,
            0,
            2880,
            1548,
            1.5,
            ALERT_OVERLAY_MARGIN_X_LOGICAL,
            ALERT_OVERLAY_WORK_AREA_MARGIN_Y_LOGICAL,
        );
        assert_eq!(l_15x.x + 570, 2880 - 30);
        assert_eq!(l_15x.y + 276, 1548 - 24);
        assert_eq!((l_15x.width, l_15x.height), (570, 276));

        // 2.0x macOS Retina / 4K scaling: 3840x2064 work area at (0, 0) -> 760x368 overlay with (40, 32) margin
        let l_2x = compute_alert_overlay_position(
            0,
            0,
            3840,
            2064,
            2.0,
            ALERT_OVERLAY_MARGIN_X_LOGICAL,
            ALERT_OVERLAY_WORK_AREA_MARGIN_Y_LOGICAL,
        );
        assert_eq!(l_2x.x + 760, 3840 - 40);
        assert_eq!(l_2x.y + 368, 2064 - 32);
        assert_eq!((l_2x.width, l_2x.height), (760, 368));

        // 150% DPI on 1920x1080 physical display: 1920x1020 work area -> must NOT clip off right/bottom
        let l_1080_15x = compute_alert_overlay_position(
            0,
            0,
            1920,
            1020,
            1.5,
            ALERT_OVERLAY_MARGIN_X_LOGICAL,
            ALERT_OVERLAY_WORK_AREA_MARGIN_Y_LOGICAL,
        );
        assert_eq!(l_1080_15x.x + 570, 1920 - 30);
        assert_eq!(l_1080_15x.y + 276, 1020 - 24);

        // Secondary monitor to the left/above primary with negative physical origin
        let l_neg = compute_alert_overlay_position(
            -2560,
            -300,
            2560,
            1368,
            1.5,
            ALERT_OVERLAY_MARGIN_X_LOGICAL,
            ALERT_OVERLAY_WORK_AREA_MARGIN_Y_LOGICAL,
        );
        assert_eq!(l_neg.x, -2560 + 2560 - 570 - 30);
        assert_eq!(l_neg.y, -300 + 1368 - 276 - 24);
        assert!(l_neg.x >= -2560 && l_neg.x + 570 <= 0);
        assert!(l_neg.y >= -300 && l_neg.y + 276 <= -300 + 1368);

        // Very small monitor & zero work area -> clamp cleanly to monitor origin
        let l_tiny = compute_alert_overlay_position(
            -500,
            100,
            300,
            120,
            2.0,
            ALERT_OVERLAY_MARGIN_X_LOGICAL,
            ALERT_OVERLAY_WORK_AREA_MARGIN_Y_LOGICAL,
        );
        assert_eq!((l_tiny.x, l_tiny.y), (-500, 100));

        let l_zero = compute_alert_overlay_position(
            -100,
            -50,
            0,
            0,
            1.5,
            ALERT_OVERLAY_MARGIN_X_LOGICAL,
            ALERT_OVERLAY_WORK_AREA_MARGIN_Y_LOGICAL,
        );
        assert_eq!((l_zero.x, l_zero.y), (-100, -50));

        // Large u32::MAX area with positive origin does not skew via premature i32 saturation
        let l_huge = compute_alert_overlay_position(
            500,
            300,
            u32::MAX,
            u32::MAX,
            1.0,
            ALERT_OVERLAY_MARGIN_X_LOGICAL,
            ALERT_OVERLAY_WORK_AREA_MARGIN_Y_LOGICAL,
        );
        assert_eq!((l_huge.x, l_huge.y), (i32::MAX, i32::MAX));

        // Fallback full-monitor margin & invalid scale_factor guard
        let l_fb = compute_alert_overlay_position(
            0,
            0,
            1920,
            1080,
            f64::NAN,
            ALERT_OVERLAY_MARGIN_X_LOGICAL,
            ALERT_OVERLAY_FALLBACK_MARGIN_Y_LOGICAL,
        );
        assert_eq!((l_fb.x, l_fb.y), (1920 - 380 - 20, 1080 - 184 - 64));
        assert_eq!((l_fb.width, l_fb.height), (380, 184));
    }

    #[tokio::test]
    async fn test_save_strategy_config_rejects_mode_switch_with_open_positions() {
        let state = AppCoreState::new_in_memory().expect("in-memory");
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.open_positions.push(bcm_strategy::AutoPosition {
                symbol: "BTCUSDT".into(),
                side: bcm_core::PositionSideLabel::Long,
                qty: 0.02,
                entry_price: 50_000.0,
                mark_price: 50_100.0,
                initial_stop: 49_000.0,
                stop_price: 49_000.0,
                take_profit_price: None,
                liquidation_price: 40_000.0,
                leverage: 5,
                margin_used_usdt: 200.0,
                unrealized_pnl_usdt: 2.0,
                pyramid_count: 0,
                partial_taken: false,
                opened_at_ms: 1_000,
                entry_fee_usdt: 0.5,
                opened_bar_open_time_ms: None,
                ..Default::default()
            });
        }

        let err = state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::BinanceTestnet,
                ..Default::default()
            })
            .await
            .expect_err("switching Paper -> BinanceTestnet with open positions must be rejected");
        assert!(err.contains("未平仓位") && err.contains("BTCUSDT"));
        assert_eq!(state.strategy_config.read().await.mode, ExecutionMode::Paper);

        state.paper_portfolio.write().await.open_positions.clear();
        state.paper_portfolio.write().await.circuit_breaker_reason = Some("旧模式日内熔断".into());
        let saved = state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::BinanceTestnet,
                ..Default::default()
            })
            .await
            .expect("switching mode with flat portfolio must succeed");
        assert_eq!(saved.config.mode, ExecutionMode::BinanceTestnet);
        assert!(!state.paper_portfolio.read().await.testnet_balance_synced);
        assert!(state
            .paper_portfolio
            .read()
            .await
            .circuit_breaker_reason
            .is_none());

        // Switching back BinanceTestnet -> Paper on the same UTC day must restore Paper's same-day breaker & ledger
        state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::Paper,
                ..Default::default()
            })
            .await
            .expect("ensure paper");
        let now_day = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
            / 86_400_000;
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.last_day_bucket = now_day;
            paper.available_margin_usdt = 950.0;
            paper.daily_anchor_equity_usdt = 1_000.0;
            paper.refresh_equity();
            paper.circuit_breaker_reason = Some("触发日内最大回撤熔断 (-5.00% >= 阈值 -3.00%)".into());
        }
        // Switch Paper -> Testnet -> Paper on the same day
        state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::BinanceTestnet,
                ..Default::default()
            })
            .await
            .expect("paper -> testnet");
        state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::Paper,
                ..Default::default()
            })
            .await
            .expect("testnet -> paper");
        {
            let paper = state.paper_portfolio.read().await;
            assert!(
                paper.circuit_breaker_reason.is_some(),
                "same-day Paper -> Testnet -> Paper toggle must NOT erase Paper daily breaker lock"
            );
            assert!(
                (paper.available_margin_usdt - 950.0).abs() < 1e-6,
                "same-day Paper -> Testnet -> Paper toggle must NOT wipe realized paper loss (got {})",
                paper.available_margin_usdt
            );
        }

        // Cross-day expired breaker (yesterday's day_bucket) must NOT be promoted to today
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.last_day_bucket = now_day - 1;
            paper.circuit_breaker_reason = Some("昨日已过期熔断".into());
        }
        state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::BinanceTestnet,
                ..Default::default()
            })
            .await
            .expect("overnight paper -> testnet");
        state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::Paper,
                ..Default::default()
            })
            .await
            .expect("overnight testnet -> paper");
        {
            let paper = state.paper_portfolio.read().await;
            assert!(
                paper.circuit_breaker_reason.is_none(),
                "yesterday's expired breaker must NOT be promoted to today on overnight mode toggle"
            );
            assert_eq!(paper.last_day_bucket, now_day);
        }
    }

    #[tokio::test]
    async fn test_issue506_blocks_testnet_to_paper_switch_when_pending_testnet_closes_non_empty() {
        let state = AppCoreState::new_in_memory().expect("in-memory");
        state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::BinanceTestnet,
                ..Default::default()
            })
            .await
            .expect("enter testnet mode");

        {
            let mut paper = state.paper_portfolio.write().await;
            assert!(paper.open_positions.is_empty());
            paper.queue_pending_testnet_closes(["ETHUSDT"]);
        }

        let err = state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::Paper,
                ..Default::default()
            })
            .await
            .expect_err("must reject Testnet -> Paper switch while pending_testnet_closes is non-empty");
        assert!(
            err.contains("待补平") && err.contains("ETHUSDT"),
            "error message should mention pending closes and ETHUSDT, got: {err}"
        );

        // Triggering Testnet Kill Switch with a working Testnet endpoint must also close & clear pending_testnet_closes
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let close_paths = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let close_paths_srv = close_paths.clone();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            while let Ok((mut s, _)) = listener.accept().await {
                let paths = close_paths_srv.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let first = req.lines().next().unwrap_or("").to_string();
                    let is_pos_risk = first.contains("/fapi/v2/positionRisk");
                    paths.lock().unwrap().push(first);
                    let body = if is_pos_risk {
                        r#"[{"symbol":"ETHUSDT","positionAmt":"0.5"}]"#.to_string()
                    } else {
                        r#"{"orderId":101,"status":"FILLED","executedQty":"0.5","avgPrice":"3000.0"}"#.to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });
        state
            .save_secret_sync("binance_testnet_api_key", "tn-key")
            .expect("save tn key");
        state
            .save_secret_sync("binance_testnet_api_secret", "tn-sec")
            .expect("save tn sec");

        let tn_url = format!("http://{addr}");
        let ks_state = state
            .trigger_strategy_kill_switch_with_testnet_url(Some(&tn_url))
            .await
            .expect("kill switch must clear pending_testnet_closes");
        assert!(ks_state.portfolio.kill_switch_triggered);
        assert!(
            state.paper_portfolio.read().await.pending_testnet_closes.is_empty(),
            "Testnet Kill Switch success must clear pending_testnet_closes"
        );
        state
            .reset_paper_portfolio_sync(1_000.0)
            .await
            .expect("reset after kill switch");
        state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::Paper,
                ..Default::default()
            })
            .await
            .expect("switching back to Paper must succeed once pending_testnet_closes is cleared");
    }

    #[tokio::test]
    async fn test_issue635_reset_paper_portfolio_blocks_testnet_active_and_open_positions_or_pending_closes() {
        let state = AppCoreState::new_in_memory().expect("in-memory");

        // 1) Paper mode with open_positions must reject reset without wiping open_positions or unlocking breaker
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.open_positions.push(bcm_strategy::AutoPosition {
                symbol: "BTCUSDT".into(),
                side: bcm_core::PositionSideLabel::Long,
                qty: 0.02,
                entry_price: 50_000.0,
                mark_price: 50_100.0,
                initial_stop: 49_000.0,
                stop_price: 49_000.0,
                take_profit_price: Some(54_000.0),
                liquidation_price: 40_000.0,
                leverage: 5,
                margin_used_usdt: 200.0,
                unrealized_pnl_usdt: 2.0,
                pyramid_count: 0,
                partial_taken: false,
                opened_at_ms: 1_000,
                entry_fee_usdt: 0.5,
                opened_bar_open_time_ms: None,
                ..Default::default()
            });
            paper.trigger_persistent_circuit_breaker("测试持续熔断锁".into());
        }
        state.strategy_persistence_locked.store(true, Ordering::SeqCst);

        let err_paper_open = state
            .reset_paper_portfolio_sync(5_000.0)
            .await
            .expect_err("must reject reset when Paper open_positions is non-empty");
        assert!(err_paper_open.contains("BTCUSDT"), "got: {err_paper_open}");
        assert_eq!(state.paper_portfolio.read().await.open_positions.len(), 1);
        assert!(state.strategy_persistence_locked.load(Ordering::SeqCst));
        assert!(state.paper_portfolio.read().await.has_persistent_breaker_lock());

        // Clear Paper position and reset back to clean state
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.open_positions.clear();
        }
        state.strategy_persistence_locked.store(false, Ordering::SeqCst);
        state
            .reset_paper_portfolio_sync(2_000.0)
            .await
            .expect("Paper reset must succeed once positions are empty");

        // 2) Testnet mode with auto_enabled=true (even with 0 positions) must reject reset
        state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::BinanceTestnet,
                auto_enabled: true,
                ..Default::default()
            })
            .await
            .expect("enter active testnet mode");
        let err_testnet_active = state
            .reset_paper_portfolio_sync(3_000.0)
            .await
            .expect_err("must reject reset while BinanceTestnet auto_enabled is true");
        assert!(
            err_testnet_active.contains("Testnet") && err_testnet_active.contains("托管"),
            "got: {err_testnet_active}"
        );
        assert!(state.strategy_config.read().await.auto_enabled);
        assert!((state.strategy_config.read().await.risk.initial_capital_usdt - 1_000.0).abs() < 1e-6);

        // 3) Testnet mode paused (auto_enabled=false) but open_positions non-empty must reject reset
        state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::BinanceTestnet,
                auto_enabled: false,
                ..Default::default()
            })
            .await
            .expect("pause testnet mode");
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.open_positions.push(bcm_strategy::AutoPosition {
                symbol: "SOLUSDT".into(),
                side: bcm_core::PositionSideLabel::Short,
                qty: 2.0,
                entry_price: 150.0,
                mark_price: 148.0,
                initial_stop: 155.0,
                stop_price: 155.0,
                take_profit_price: None,
                liquidation_price: 180.0,
                leverage: 5,
                margin_used_usdt: 60.0,
                unrealized_pnl_usdt: 4.0,
                pyramid_count: 0,
                partial_taken: false,
                opened_at_ms: 2_000,
                entry_fee_usdt: 0.1,
                opened_bar_open_time_ms: None,
                ..Default::default()
            });
        }
        let err_testnet_open = state
            .reset_paper_portfolio_sync(3_000.0)
            .await
            .expect_err("must reject reset while Testnet open_positions is non-empty");
        assert!(err_testnet_open.contains("SOLUSDT"), "got: {err_testnet_open}");
        assert_eq!(state.paper_portfolio.read().await.open_positions.len(), 1);

        // 4) Testnet mode paused with pending_testnet_closes non-empty must reject reset
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.open_positions.clear();
            paper.queue_pending_testnet_closes(["ETHUSDT"]);
        }
        let err_testnet_pending = state
            .reset_paper_portfolio_sync(3_000.0)
            .await
            .expect_err("must reject reset while pending_testnet_closes is non-empty");
        assert!(err_testnet_pending.contains("ETHUSDT"), "got: {err_testnet_pending}");
        assert_eq!(
            state.paper_portfolio.read().await.pending_testnet_closes,
            vec!["ETHUSDT".to_string()]
        );

        // 5) Once Testnet is paused AND both open_positions & pending_testnet_closes are empty, reset succeeds
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.pending_testnet_closes.clear();
        }
        let ok_reset = state
            .reset_paper_portfolio_sync(3_000.0)
            .await
            .expect("reset must succeed once Testnet is paused and positions/pending closes are empty");
        assert!((ok_reset.config.risk.initial_capital_usdt - 3_000.0).abs() < 1e-6);
    }

    #[tokio::test]
    async fn test_save_strategy_config_preset_switch_clears_bar_cache_and_stale_take_profit() {
        let state = AppCoreState::new_in_memory().expect("in-memory");
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.last_bar_open_time_ms.insert("BTCUSDT".into(), 900_000);
            paper.open_positions.push(bcm_strategy::AutoPosition {
                symbol: "BTCUSDT".into(),
                side: bcm_core::PositionSideLabel::Long,
                qty: 0.02,
                entry_price: 50_000.0,
                mark_price: 50_100.0,
                initial_stop: 49_000.0,
                stop_price: 49_000.0,
                take_profit_price: Some(54_000.0),
                liquidation_price: 40_000.0,
                leverage: 5,
                margin_used_usdt: 200.0,
                unrealized_pnl_usdt: 2.0,
                pyramid_count: 0,
                partial_taken: false,
                opened_at_ms: 1_000,
                entry_fee_usdt: 0.5,
                opened_bar_open_time_ms: None,
                ..Default::default()
            });
        }
        state
            .save_strategy_config_sync(StrategyConfig {
                preset: StrategyPreset::MeanReversion,
                ..Default::default()
            })
            .await
            .expect("preset switch");
        let paper = state.paper_portfolio.read().await;
        assert!(
            paper.last_bar_open_time_ms.is_empty(),
            "preset switch must clear last_bar_open_time_ms"
        );
        assert!(
            paper.open_positions[0].take_profit_price.is_none(),
            "preset switch must clear stale take_profit_price from previous preset"
        );
        assert!(
            (paper.open_positions[0].stop_price - 49_000.0).abs() < 1e-6,
            "preset switch must preserve protective stop_price"
        );
    }

    #[tokio::test]
    async fn test_run_strategy_backtest_excludes_unclosed_bar_and_uses_supplied_risk_draft() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");

        let mut klines = Vec::new();
        for i in 0..81_i64 {
            let open_ms = if i == 80 {
                9_999_000_000_000_i64
            } else {
                i * 900_000
            };
            let close_ms = open_ms + 899_999;
            let base = 100.0 + (i as f64) * 0.4;
            let close_px = if i == 80 { 999.0 } else { base + 0.2 };
            klines.push(serde_json::json!([
                open_ms,
                format!("{base:.2}"),
                format!("{:.2}", close_px + 0.5),
                format!("{:.2}", base - 0.5),
                format!("{close_px:.2}"),
                "1000.0",
                close_ms,
                "100000.0"
            ]));
        }
        let klines_body = serde_json::to_string(&klines).unwrap();
        let ex_body = serde_json::json!({
            "symbols": [{
                "symbol": "BTCUSDT",
                "baseAsset": "BTC",
                "quoteAsset": "USDT",
                "filters": [
                    {"filterType":"PRICE_FILTER","tickSize":"0.1"},
                    {"filterType":"LOT_SIZE","stepSize":"0.001","minQty":"0.001"},
                    {"filterType":"MIN_NOTIONAL","notional":"5.0"}
                ],
                "pricePrecision": 1,
                "quantityPrecision": 3
            }]
        })
        .to_string();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let kb = klines_body.clone();
                let eb = ex_body.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let line = req.lines().next().unwrap_or("");
                    let body = if line.contains("/fapi/v1/exchangeInfo") {
                        eb
                    } else {
                        kb
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = AppCoreState::new_in_memory().expect("in-memory");
        let mock_pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(5),
            )
            .expect("pool"),
        );
        *state.endpoint_pool.write().await = mock_pool;

        let draft_risk = StrategyRiskConfig {
            initial_capital_usdt: 5_000.0,
            max_leverage: 12,
            risk_per_trade_pct: 2.0,
            daily_max_drawdown_pct: 5.0,
            max_open_positions: 2,
            ..Default::default()
        };
        let report = state
            .run_strategy_backtest_sync(
                "BTCUSDT",
                "15m",
                StrategyPreset::TrendBreakout,
                Some(80),
                Some(draft_risk),
                None,
            )
            .await
            .expect("backtest");

        assert_eq!(report.bar_count, 80);
        assert!((report.initial_capital_usdt - 5_000.0).abs() < 1e-6);
        assert!(
            report.trades.iter().all(|t| t.exit_price < 500.0 && t.leverage == 12),
            "backtest must exclude unclosed 999.0 candle and apply draft leverage=12: {:?}",
            report.trades
        );

        // Draft event_catalyst (Bullish vs saved Neutral) must be honored by EventDrivenAoying backtest & compare
        let mut bull_klines = Vec::new();
        for i in 0..55_i64 {
            let open_ms = i * 900_000;
            let close_ms = open_ms + 899_999;
            let p = if i < 25 {
                104.0
            } else {
                101.0 + ((i % 3) as f64) * 0.15
            };
            bull_klines.push(serde_json::json!([
                open_ms,
                format!("{p:.2}"),
                format!("{:.2}", p + 0.2),
                format!("{:.2}", p - 0.2),
                format!("{p:.2}"),
                "1000.0",
                close_ms,
                "100000.0"
            ]));
        }
        bull_klines.push(serde_json::json!([
            55 * 900_000,
            "101.00",
            "101.10",
            "100.10",
            "100.20",
            "1000.0",
            55 * 900_000 + 899_999,
            "100000.0"
        ]));
        bull_klines.push(serde_json::json!([
            56 * 900_000,
            "100.20",
            "101.40",
            "100.10",
            "101.30",
            "1000.0",
            56 * 900_000 + 899_999,
            "100000.0"
        ]));
        bull_klines.push(serde_json::json!([
            57 * 900_000,
            "101.30",
            "104.50",
            "101.20",
            "104.20",
            "1000.0",
            57 * 900_000 + 899_999,
            "100000.0"
        ]));
        let bull_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind bull");
        let bull_addr = bull_listener.local_addr().expect("bull addr");
        let bull_klines_body = serde_json::to_string(&bull_klines).unwrap();
        let bull_ex_body = serde_json::json!({
            "symbols": [{
                "symbol": "BTCUSDT",
                "baseAsset": "BTC",
                "quoteAsset": "USDT",
                "filters": [
                    {"filterType":"PRICE_FILTER","tickSize":"0.1"},
                    {"filterType":"LOT_SIZE","stepSize":"0.001","minQty":"0.001"},
                    {"filterType":"MIN_NOTIONAL","notional":"5.0"}
                ],
                "pricePrecision": 1,
                "quantityPrecision": 3
            }]
        })
        .to_string();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = bull_listener.accept().await {
                let kb = bull_klines_body.clone();
                let eb = bull_ex_body.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let line = req.lines().next().unwrap_or("");
                    let body = if line.contains("/fapi/v1/exchangeInfo") {
                        eb
                    } else {
                        kb
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });
        let bull_pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{bull_addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(5),
            )
            .expect("bull pool"),
        );
        *state.endpoint_pool.write().await = bull_pool;

        let neutral_reports = state
            .compare_strategy_presets_sync("BTCUSDT", "15m", Some(80), None, None)
            .await
            .expect("neutral compare");
        let bull_reports = state
            .compare_strategy_presets_sync(
                "BTCUSDT",
                "15m",
                Some(80),
                None,
                Some(bcm_strategy::EventCatalystConfig {
                    bias: bcm_strategy::EventCatalystBias::Bullish,
                    catalyst_note: "FOMC 降息预期".into(),
                    pause_before_macro_event: true,
                }),
            )
            .await
            .expect("bullish compare");
        let neutral_event = neutral_reports
            .iter()
            .find(|r| r.preset == StrategyPreset::EventDrivenAoying)
            .expect("neutral event report");
        let bull_event = bull_reports
            .iter()
            .find(|r| r.preset == StrategyPreset::EventDrivenAoying)
            .expect("bullish event report");
        assert!(
            bull_event.total_trades > neutral_event.total_trades,
            "draft Bullish event_catalyst must be passed into EventDrivenAoying backtest (bull={:?}, neutral={:?})",
            bull_event.total_trades,
            neutral_event.total_trades
        );
    }

    fn collect_rs_files_recursive(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect_rs_files_recursive(&path, out);
                } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                    out.push(path);
                }
            }
        }
    }

    #[test]
    fn test_temp_dir_raii_auto_cleans_sqlite_wal_files_on_drop_and_unwind() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dir_path = dir.path().to_path_buf();
        let db_path = dir_path.join("bcm_raii_cleanup_test.sqlite3");

        let panic_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = dir;
            let state = AppCoreState::open_at(&db_path).expect("open disk state");
            state
                .save_secret_sync("pushplus_token", "pp_raii_token_1234")
                .expect("write secret to generate WAL/SHM files");
            assert!(db_path.exists(), "sqlite db should exist before panic");
            drop(state);
            panic!("simulated early assertion failure");
        }));

        assert!(panic_res.is_err(), "simulated panic should be caught");
        assert!(
            !dir_path.exists(),
            "TempDir must automatically clean up {} and SQLite WAL files after panic unwind",
            dir_path.display()
        );
    }

    #[test]
    fn test_no_rust_unit_tests_write_raw_std_env_temp_dir() {
        let crates_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("crates dir");
        let mut rs_files = Vec::new();
        if let Ok(entries) = std::fs::read_dir(crates_dir) {
            for entry in entries.flatten() {
                let src_dir = entry.path().join("src");
                if src_dir.is_dir() {
                    collect_rs_files_recursive(&src_dir, &mut rs_files);
                }
            }
        }

        let forbidden_call = concat!("std::env::", "temp_dir()");
        let mut offenders = Vec::new();
        for file in rs_files {
            let content = std::fs::read_to_string(&file).expect("read rust source");
            let mut in_test_section = false;
            for (idx, line) in content.lines().enumerate() {
                if line.contains("#[cfg(test)]") {
                    in_test_section = true;
                }
                if in_test_section
                    && line.contains(forbidden_call)
                    && !line.trim_start().starts_with("//")
                {
                    offenders.push(format!("{}:{}", file.display(), idx + 1));
                }
            }
        }

        assert!(
            offenders.is_empty(),
            "Rust unit tests must use tempfile::TempDir instead of raw {forbidden_call}: {offenders:?}"
        );
    }

    #[tokio::test]
    async fn test_extreme_validation_seq_guard_mark_prices_and_zh_labels() {
        let state = AppCoreState::new_in_memory().expect("in-memory");

        // #264: validate_anomaly_rule_config rejects non-finite and out-of-range values
        assert!(validate_anomaly_rule_config(&AnomalyRuleConfig {
            rapid_move_1m_pct: f64::INFINITY,
            ..Default::default()
        })
        .is_err());
        assert!(validate_anomaly_rule_config(&AnomalyRuleConfig {
            single_liq_usdt: 1e20,
            ..Default::default()
        })
        .is_err());
        assert!(validate_anomaly_rule_config(&AnomalyRuleConfig {
            symbol_cooldown_secs: 90_000,
            ..Default::default()
        })
        .is_err());

        // #264 / #265: IPC validation for watched traders & price alert rules
        assert!(state
            .upsert_watched_trader_sync(&WatchedTraderRecord {
                portfolio_id: "bad/id!".into(),
                nickname: "n".into(),
                avatar_url: None,
                tier: bcm_core::WatchTier::VipSubSecond,
                alerts_enabled: true,
                phone_call_enabled: false,
                added_at_ms: 0,
            })
            .is_err());
        assert!(state
            .upsert_price_alert_rule_sync(&PriceAlertRule {
                id: "r1".into(),
                symbol: "BTCUSDT".into(),
                condition: bcm_anomaly::PriceCondition::CrossAbove,
                target_price: f64::INFINITY,
                note: String::new(),
                phone_call_enabled: false,
                one_shot: true,
                enabled: true,
                triggered_at_ms: None,
                created_at_ms: 1,
            })
            .is_err());

        // #265: Stale subscribe_futures_stream_with_seq must be ignored
        let curr_seq = state.futures_sub_seq.fetch_add(1, Ordering::SeqCst) + 1;
        state
            .subscribe_futures_stream_with_seq_async("ETHUSDT", "15m", curr_seq)
            .await
            .expect("latest seq accepted");
        // Now advance seq and invoke stale seq -> active subscription must remain ETHUSDT
        let _newer = state.futures_sub_seq.fetch_add(1, Ordering::SeqCst) + 1;
        state
            .subscribe_futures_stream_with_seq_async("SOLUSDT", "1m", curr_seq)
            .await
            .expect("stale seq ignored cleanly");
        assert_eq!(
            state
                .active_futures_sub
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .0,
            "ETHUSDT"
        );

        // #290: snapshot_mark_prices normalizes keys uppercase and prefers fresh mark price over last_price
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        {
            let mut ticks = state.latest_ticks.write().await;
            ticks.insert(
                "btcusdt".into(),
                TickerTick {
                    symbol: "btcusdt".into(),
                    last_price: 90_000.0,
                    open_price: 89_000.0,
                    high_price: 91_000.0,
                    low_price: 88_000.0,
                    quote_volume: 1_000_000.0,
                    event_time_ms: now_ms,
                },
            );
            let mut marks = state.latest_mark_prices.write().await;
            marks.insert("BTCUSDT".into(), (90_250.0, now_ms));
        }
        let marks_snap = state.snapshot_mark_prices().await;
        assert_eq!(marks_snap.get("BTCUSDT"), Some(&90_250.0));

        // #300: Chinese mode labels never leak raw Rust enum formatting
        assert_eq!(bcm_strategy::ExecutionMode::Paper.label_zh(), "本地模拟盘 (Paper)");
        assert_eq!(bcm_strategy::ExecutionMode::BinanceTestnet.label_zh(), "币安测试网 (Testnet)");
    }

    #[tokio::test]
    async fn test_event_driven_config_and_meme_sniper_sandbox_flow() {
        let state = AppCoreState::new_in_memory().expect("in-memory state");
        let mut strat_cfg = state.strategy_config.read().await.clone();
        strat_cfg.preset = StrategyPreset::EventDrivenAoying;
        strat_cfg.event_catalyst.bias = bcm_strategy::EventCatalystBias::Bullish;
        strat_cfg.event_catalyst.pause_before_macro_event = false;
        strat_cfg.event_catalyst.catalyst_note = "ETF 审批预期提前发酵".into();
        let saved = state
            .save_strategy_config_sync(strat_cfg)
            .await
            .expect("save strategy config");
        assert_eq!(saved.config.preset, StrategyPreset::EventDrivenAoying);
        assert_eq!(
            saved.config.event_catalyst.bias,
            bcm_strategy::EventCatalystBias::Bullish
        );
        assert_eq!(
            saved.config.event_catalyst.catalyst_note,
            "ETF 审批预期提前发酵"
        );

        let now_ms = 1_750_000_000_000;
        let meme_cfg = MemeSniperConfig {
            initial_capital_usdt: 600.0,
            budget_per_snipe_usdt: 60.0,
            ..Default::default()
        };
        let updated = state
            .save_meme_sniper_config_sync(meme_cfg.clone())
            .await
            .expect("save meme config");
        assert!((updated.portfolio.cash_usdt - 600.0).abs() < 1e-6);

        let cands = sample_sandbox_candidates(now_ms);
        state
            .apply_meme_scan_outcome(&meme_cfg, Ok(cands.clone()), HashMap::new(), now_ms, None)
            .await
            .expect("apply sandbox candidates");

        let safe_cand = cands
            .iter()
            .find(|c| c.audit.passed)
            .expect("sandbox safe candidate");
        let rug_cand = cands
            .iter()
            .find(|c| !c.audit.passed)
            .expect("sandbox rug candidate");

        // Rug/honeypot must be rejected
        assert!(state
            .paper_snipe_golden_dog_sync(&rug_cand.token_address)
            .await
            .is_err());

        // Snipe safe golden dog
        let after_buy = state
            .paper_snipe_golden_dog_sync(&safe_cand.token_address)
            .await
            .expect("snipe safe golden dog");
        assert_eq!(after_buy.portfolio.open_positions.len(), 1);
        let pos_id = after_buy.portfolio.open_positions[0].id.clone();

        // Mark 2.1x price -> triggers auto double-take-half principal out
        let mut price_map = HashMap::new();
        price_map.insert(
            chain_address_key(&safe_cand.chain, &safe_cand.token_address),
            safe_cand.price_usd * 2.1,
        );
        state
            .apply_meme_scan_outcome(&meme_cfg, Ok(cands), price_map, now_ms + 30_000, None)
            .await
            .expect("mark 2.1x price");
        let after_2x = state.get_meme_radar_dashboard_state().await;
        assert!(after_2x.portfolio.open_positions[0].doubled_principal_out);

        // Close position and reset portfolio
        let after_close = state
            .close_paper_meme_position_sync(&pos_id)
            .await
            .expect("close meme position");
        assert!(after_close.portfolio.open_positions.is_empty());
        assert_eq!(after_close.portfolio.closed_trades.len(), 1);

        let after_reset = state
            .reset_paper_meme_portfolio_sync(500.0)
            .await
            .expect("reset meme portfolio");
        assert!((after_reset.portfolio.cash_usdt - 500.0).abs() < 1e-6);
        assert!(after_reset.portfolio.closed_trades.is_empty());

        // Non-finite reset capital sanitizes safely to 500.0 and meme_op_lock serializes concurrent reset
        let op_guard = state.meme_op_lock.try_lock().expect("meme_op_lock free");
        drop(op_guard);
        let after_inf_reset = state
            .reset_paper_meme_portfolio_sync(f64::INFINITY)
            .await
            .expect("sanitize non-finite meme reset");
        assert!((after_inf_reset.portfolio.cash_usdt - 500.0).abs() < 1e-6);
    }

    #[tokio::test]
    async fn test_from_storage_guards_corrupt_strategy_state_from_default_overwrite() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("corrupt_strategy.sqlite3");
        let state = AppCoreState::open_at(&db_path).expect("init db");
        state.active_storage()
            .save_strategy_state("{bad-json", "{bad-port")
            .expect("seed corrupt strategy_state");
        drop(state);

        let reopened = AppCoreState::open_at(&db_path).expect("reopen must not panic");
        let err = reopened
            .persist_strategy_state()
            .await
            .expect_err("persist_strategy_state must refuse to overwrite corrupt strategy_state with defaults");
        assert!(err.contains("覆盖") || err.contains("保护"), "got: {err}");

        let (stored_cfg, stored_port) = reopened.active_storage()
            .load_strategy_state()
            .expect("load raw")
            .expect("row still exists");
        assert_eq!(stored_cfg, "{bad-json");
        assert_eq!(stored_port, "{bad-port");
    }

    #[tokio::test]
    async fn test_run_test_channel_surfaces_decrypt_error_instead_of_missing() {
        use bcm_storage::{SecretCipher, StorageError};

        struct FeishuFailCipher;
        impl SecretCipher for FeishuFailCipher {
            fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, StorageError> {
                Ok(plaintext.to_vec())
            }
            fn open(&self, ciphertext: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>, StorageError> {
                if ciphertext.windows(b"feishu".len()).any(|w| w == b"feishu") {
                    return Err(StorageError::SecretDecryptFailed);
                }
                Ok(zeroize::Zeroizing::new(ciphertext.to_vec()))
            }
        }

        let storage = Arc::new(
            Storage::open_in_memory(Arc::new(FeishuFailCipher)).expect("in-memory storage"),
        );
        storage
            .set_secret("feishu_webhook", "https://open.feishu.cn/open-apis/bot/v2/hook/abc123")
            .expect("seed feishu");

        let state = AppCoreState::from_storage(storage).expect("from_storage");
        let status = state.get_secret_status_sync().expect("status");
        assert!(!status.has_feishu_webhook);
        assert_eq!(status.feishu_webhook_masked, "<decrypt_failed>");

        let res = state
            .run_test_channel(ChannelKind::FeishuWebhook)
            .await
            .expect("run_test_channel");
        assert!(!res.ok);
        assert!(
            res.message.contains("无法解密"),
            "test_channel must report decryption failure instead of '未配置', got: {}",
            res.message
        );
        assert!(
            !res.message.contains("feishu_webhook")
                && !res.message.contains("failed to decrypt"),
            "test_channel must not expose internal key names or raw English errors: {}",
            res.message
        );
    }

    #[test]
    fn test_command_input_validations_for_trader_bookmark_rules_and_settings() {
        let state = AppCoreState::new_in_memory().expect("in-memory state");

        let bad_pid_err = state
            .upsert_watched_trader_sync(&WatchedTraderRecord {
                portfolio_id: "bad/id!".into(),
                nickname: "异常带单员".into(),
                avatar_url: None,
                tier: bcm_core::WatchTier::StandardSilent,
                alerts_enabled: true,
                phone_call_enabled: false,
                added_at_ms: 1_000,
            })
            .expect_err("invalid portfolio_id must be rejected");
        assert!(bad_pid_err.contains("1–64 位字母、数字、下划线或连字符"));

        let bad_trader_url = state.upsert_watched_trader_sync(&WatchedTraderRecord {
            portfolio_id: "5108371059752839168".into(),
            nickname: "正常昵称".into(),
            avatar_url: Some("javascript:alert(1)".into()),
            tier: bcm_core::WatchTier::VipSubSecond,
            alerts_enabled: true,
            phone_call_enabled: false,
            added_at_ms: 1_000,
        });
        assert!(bad_trader_url.is_err(), "javascript: avatar_url must be rejected");

        let bad_bookmark = state.toggle_square_bookmark_sync(&SquarePost {
            id: "post-1".into(),
            author_name: "作者".into(),
            author_avatar: Some("javascript:alert(1)".into()),
            body: "内容".into(),
            ..SquarePost::default()
        });
        assert!(bad_bookmark.is_err(), "javascript: author_avatar must be rejected");

        let bad_settings = state.save_settings_sync(AppSettings {
            phone_cooldown_secs: 0,
            ..AppSettings::default()
        });
        assert!(bad_settings.is_err(), "save_settings_sync must reject phone_cooldown_secs = 0");

        // validate_lobby_query whitelist & bounds
        assert!(validate_lobby_query(&LobbyQuery {
            page_number: 0,
            page_size: 20,
            time_range: "30D".into(),
            data_type: "PNL".into(),
            nickname: "".into(),
            hide_full: false,
        })
        .is_err());
        assert!(validate_lobby_query(&LobbyQuery {
            page_number: 1,
            page_size: 20,
            time_range: "1D".into(),
            data_type: "PNL".into(),
            nickname: "".into(),
            hide_full: false,
        })
        .is_err());
        assert!(validate_lobby_query(&LobbyQuery {
            page_number: 1,
            page_size: 20,
            time_range: "30D".into(),
            data_type: "INVALID".into(),
            nickname: "".into(),
            hide_full: false,
        })
        .is_err());
        assert!(validate_lobby_query(&LobbyQuery {
            page_number: 1,
            page_size: 20,
            time_range: "30D".into(),
            data_type: "PNL".into(),
            nickname: "a".repeat(65),
            hide_full: false,
        })
        .is_err());

        // upsert_watched_square_creator_sync validation & collection cap
        assert!(state
            .upsert_watched_square_creator_sync(&WatchedSquareCreatorRecord {
                author_id: "bad id".into(),
                username: "u".into(),
                author_name: "作者".into(),
                avatar_url: None,
                alerts_enabled: true,
                phone_call_enabled: false,
                last_seen_post_id: None,
                last_seen_post_ts: None,
                added_at_ms: 1_000,
            })
            .is_err());
        assert!(state
            .upsert_watched_square_creator_sync(&WatchedSquareCreatorRecord {
                author_id: "uid_1".into(),
                username: "u".into(),
                author_name: "作者".into(),
                avatar_url: Some("ftp://bad.example/a.png".into()),
                alerts_enabled: true,
                phone_call_enabled: false,
                last_seen_post_id: None,
                last_seen_post_ts: None,
                added_at_ms: 1_000,
            })
            .is_err());
        for i in 0..MAX_WATCHED_SQUARE_CREATORS {
            state
                .upsert_watched_square_creator_sync(&WatchedSquareCreatorRecord {
                    author_id: format!("uid_{i}"),
                    username: format!("u_{i}"),
                    author_name: format!("作者{i}"),
                    avatar_url: None,
                    alerts_enabled: true,
                    phone_call_enabled: false,
                    last_seen_post_id: None,
                    last_seen_post_ts: None,
                    added_at_ms: 1_000 + i as i64,
                })
                .expect("within creator limit");
        }
        assert!(state
            .upsert_watched_square_creator_sync(&WatchedSquareCreatorRecord {
                author_id: "uid_overflow".into(),
                username: "u_over".into(),
                author_name: "超限作者".into(),
                avatar_url: None,
                alerts_enabled: true,
                phone_call_enabled: false,
                last_seen_post_id: None,
                last_seen_post_ts: None,
                added_at_ms: 9_999,
            })
            .is_err());
    }

    #[test]
    fn test_from_storage_backs_up_corrupt_settings_and_surfaces_startup_warnings() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("corrupt_settings.sqlite3");
        let store = Storage::open(
            &db_path,
            platform_cipher_for_db(&db_path).expect("cipher"),
        )
        .expect("open storage");
        drop(store);

        let raw_conn = rusqlite::Connection::open(&db_path).expect("raw sqlite");
        raw_conn
            .execute(
                "INSERT INTO kv_settings (id, json) VALUES (1, '{corrupt-settings-json')",
                [],
            )
            .expect("seed corrupt kv_settings");
        drop(raw_conn);

        let state = AppCoreState::open_at(&db_path).expect("reopen must survive corrupt kv_settings");
        let info = state.get_runtime_profile_info();
        let warnings = info.startup_warnings.expect("startup_warnings must be populated");
        assert!(warnings.iter().any(|w| w.contains("基础配置")));
        let backup = state.active_storage()
            .load_corrupt_backup("kv_settings")
            .expect("load backup")
            .expect("backup exists");
        assert_eq!(backup, "{corrupt-settings-json");
    }

    #[tokio::test]
    async fn test_meme_persistence_lock_blocks_manual_snipe_and_close_before_mutating_memory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("corrupt_meme.sqlite3");
        let state = AppCoreState::open_at(&db_path).expect("init db");
        state.active_storage()
            .save_meme_sniper_state("{bad-meme-cfg", "{bad-meme-port")
            .expect("seed corrupt meme state");
        drop(state);

        let reopened = AppCoreState::open_at(&db_path).expect("reopen must survive");
        assert!(reopened.meme_persistence_locked.load(Ordering::SeqCst));
        let err_snipe = reopened
            .paper_snipe_golden_dog_sync("0x1234")
            .await
            .expect_err("locked meme state must block snipe");
        assert!(err_snipe.contains("锁定"), "got: {err_snipe}");

        let err_close = reopened
            .close_paper_meme_position_sync("pos-1")
            .await
            .expect_err("locked meme state must block close");
        assert!(err_close.contains("锁定"), "got: {err_close}");

        let logs = reopened.strategy_logs.read().await;
        assert!(
            !logs.iter().any(|l| l.level == "INFO"),
            "must not emit INFO trade logs before lock check"
        );
    }

    #[cfg(desktop)]
    #[test]
    fn test_updater_errors_and_proxy_validation_never_leak_credentials_or_local_paths() {
        let bad_url_err = plan_updater_passes(
            &ProxyMode::CustomProxy {
                url: "https://alice:s3cr3t_pass@bad host:8443".into(),
            },
            false,
        )
        .expect_err("malformed updater proxy url must fail");
        assert!(
            !bad_url_err.contains("alice") && !bad_url_err.contains("s3cr3t_pass"),
            "plan_updater_passes must not echo proxy credentials: {bad_url_err}"
        );

        let remote_http_err = plan_updater_passes(
            &ProxyMode::CustomProxy {
                url: "http://alice:s3cr3t_pass@proxy.example.com:8080".into(),
            },
            false,
        );
        assert!(
            remote_http_err.is_err(),
            "remote http:// proxy with credentials must be rejected by updater"
        );

        #[cfg(any(target_os = "windows", target_os = "macos"))]
        {
            let win_dir = "Users";
            let raw_leak_err = tauri_plugin_updater::Error::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    r"cannot write C:\{win_dir}\secretuser\AppData\Local\bcm\tmp via https://alice:s3cr3t_pass@proxy.example.com:8443"
                ),
            ));
            let formatted = format_updater_error_zh("下载并安装更新失败", &raw_leak_err);
            assert!(
                !formatted.contains("secretuser")
                    && !formatted.contains(win_dir)
                    && !formatted.contains("alice")
                    && !formatted.contains("s3cr3t_pass"),
                "format_updater_error_zh must sanitize local paths and credentials, got: {formatted}"
            );
        }
    }

    #[test]
    fn test_toggle_square_bookmark_allows_protocol_relative_urls_and_unbookmark() {
        let state = AppCoreState::new_in_memory().expect("in-memory");
        let list = state
            .toggle_square_bookmark_sync(&SquarePost {
                id: "post-rel-1".into(),
                author_name: "作者".into(),
                author_avatar: Some("//public.bnbstatic.com/avatar.png".into()),
                web_link: Some("/en/square/post/12345".into()),
                images: vec!["//public.bnbstatic.com/pic.jpg".into()],
                body: "内容".into(),
                ..SquarePost::default()
            })
            .expect("protocol-relative and binance path links must normalize and succeed");
        assert_eq!(list.len(), 1);
        assert_eq!(
            list[0].author_avatar.as_deref(),
            Some("https://public.bnbstatic.com/avatar.png")
        );
        assert_eq!(
            list[0].web_link.as_deref(),
            Some("https://www.binance.com/en/square/post/12345")
        );
        assert_eq!(list[0].images, vec!["https://public.bnbstatic.com/pic.jpg"]);

        // Unbookmarking must succeed even if caller passes minimal post
        let after_remove = state
            .toggle_square_bookmark_sync(&SquarePost {
                id: "post-rel-1".into(),
                ..SquarePost::default()
            })
            .expect("unbookmark must always succeed");
        assert!(after_remove.is_empty());
    }

    #[test]
    fn test_frontend_settings_redaction_and_roundtrip_credential_preservation() {
        let full = AppSettings {
            proxy_mode: ProxyMode::CustomProxy {
                url: "https://alice:s3cr3t_pass@proxy.example.com:8443".into(),
            },
            ..AppSettings::default()
        };
        let redacted = AppCoreState::redact_settings_for_frontend(&full);
        assert_eq!(
            redacted.proxy_mode,
            ProxyMode::CustomProxy {
                url: "https://***@proxy.example.com:8443".into(),
            }
        );

        let toggled_tts = AppSettings {
            tts_enabled: false,
            ..redacted
        };
        let preserved =
            AppCoreState::preserve_redacted_custom_proxy(toggled_tts, Some(&full.proxy_mode));
        assert_eq!(preserved.proxy_mode, full.proxy_mode);
        assert!(!preserved.tts_enabled);
    }

    #[tokio::test]
    async fn test_legacy_sqlite_cache_reads_sanitize_untrusted_and_http_media_urls() {
        let state = AppCoreState::new_in_memory().expect("in-memory");

        let legacy_lobby = serde_json::json!({
            "total": 2,
            "items": [
                {
                    "portfolio_id": "1001",
                    "nickname": "合法PGC头像",
                    "avatar_url": "https://public-1306379396.file.myqcloud.com/image/pgc/202508/ok.png",
                    "current_copy_count": 10,
                    "max_copy_count": 100,
                    "roi": 12.0,
                    "pnl": 500.0,
                    "aum": 10000.0,
                    "mdd": 4.0,
                    "win_rate": 60.0,
                    "sharp_ratio": null,
                    "tags": [],
                    "sparkline": []
                },
                {
                    "portfolio_id": "1002",
                    "nickname": "历史不安全头像",
                    "avatar_url": "http://public.bnbstatic.com/plain.png",
                    "current_copy_count": 10,
                    "max_copy_count": 100,
                    "roi": 12.0,
                    "pnl": 500.0,
                    "aum": 10000.0,
                    "mdd": 4.0,
                    "win_rate": 60.0,
                    "sharp_ratio": null,
                    "tags": [],
                    "sparkline": []
                }
            ]
        });
        state
            .active_storage()
            .save_copy_lobby_cache_json("default", &legacy_lobby.to_string(), 1)
            .expect("save legacy lobby");
        let cached_lobby = state
            .load_cached_copy_lobby_sync()
            .expect("load lobby")
            .expect("some lobby");
        assert_eq!(
            cached_lobby.items[0].avatar_url.as_deref(),
            Some("https://public-1306379396.file.myqcloud.com/image/pgc/202508/ok.png")
        );
        assert_eq!(cached_lobby.items[1].avatar_url, None);

        let legacy_post = serde_json::json!({
            "id": "legacy-sq-1",
            "card_type": "BUZZ_SHORT",
            "is_long_article": false,
            "title": null,
            "body": "历史缓存帖子",
            "author_id": "u1",
            "username": "u1",
            "author_name": "测试作者",
            "author_avatar": "https://public.nftstatic.com/static/nft/res/nft-cex/S3/ok.png",
            "author_verified": false,
            "author_verification_type": 0,
            "published_at_sec": 1700000000,
            "images": [
                "https://public.bnbstatic.com/ok.png",
                "https://evil-999.file.myqcloud.com/bad.png",
                "http://public.bnbstatic.com/plain.png"
            ],
            "coin_tags": [],
            "hashtags": [],
            "futures_share": null,
            "quote_post": {
                "id": "q1",
                "author_name": "引用者",
                "author_avatar": "https://evil.tracker.example/pixel.png",
                "title": null,
                "body": "quoted"
            },
            "like_count": 0,
            "comment_count": 0,
            "quote_count": 0,
            "share_count": 0,
            "view_count": 0,
            "web_link": null
        });
        state
            .active_storage()
            .upsert_square_cached_posts(&[(
                "legacy-sq-1".into(),
                "u1".into(),
                1700000000,
                legacy_post.to_string(),
            )])
            .expect("save legacy post");
        let rows = state
            .active_storage()
            .list_square_cached_post_jsons(10)
            .expect("list cached");
        let sanitized: Vec<SquarePost> = rows
            .into_iter()
            .filter_map(|raw| parse_sanitized_square_post(&raw))
            .collect();
        assert_eq!(sanitized.len(), 1);
        assert_eq!(
            sanitized[0].author_avatar.as_deref(),
            Some("https://public.nftstatic.com/static/nft/res/nft-cex/S3/ok.png")
        );
        assert_eq!(sanitized[0].images, vec!["https://public.bnbstatic.com/ok.png"]);
        assert_eq!(
            sanitized[0].quote_post.as_ref().and_then(|q| q.author_avatar.as_deref()),
            None
        );
    }

    #[tokio::test]
    async fn test_save_strategy_config_prunes_removed_symbols_from_last_bar_open_time_ms() {
        let state = AppCoreState::new_in_memory().expect("in-memory");
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.mark_bar_processed("BTCUSDT", 1_000_000);
            paper.mark_bar_processed("DOGEUSDT", 1_000_000);
        }
        let mut cfg = state.strategy_config.read().await.clone();
        cfg.symbols = vec!["BTCUSDT".into()];
        state
            .save_strategy_config_sync(cfg)
            .await
            .expect("save strategy config");

        let paper = state.paper_portfolio.read().await;
        assert!(paper.last_bar_open_time_ms.contains_key("BTCUSDT"));
        assert!(
            !paper.last_bar_open_time_ms.contains_key("DOGEUSDT"),
            "removed symbol DOGEUSDT without open position must be pruned from last_bar_open_time_ms"
        );
    }

    #[tokio::test]
    async fn test_db_degraded_blocks_writes_sanitizes_summary_and_recovers_on_retry() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("degraded_recover.sqlite3");
        {
            let seed = AppCoreState::open_at(&db_path).expect("seed disk db");
            let s = AppSettings {
                phone_cooldown_secs: 420,
                ..Default::default()
            };
            seed.save_settings_sync(s).expect("save seed settings");
            let strat_cfg = StrategyConfig {
                risk: StrategyRiskConfig {
                    max_open_positions: 2,
                    ..Default::default()
                },
                ..Default::default()
            };
            seed.save_strategy_config_sync(strat_cfg)
                .await
                .expect("save seed strategy");
            let meme_cfg = MemeSniperConfig {
                min_score: 88,
                ..Default::default()
            };
            seed.save_meme_sniper_config_sync(meme_cfg)
                .await
                .expect("save seed meme");
        }

        let state = AppCoreState::new_in_memory().expect("in-memory fallback");
        state.mark_db_degraded(
            &db_path,
            &format!("sqlite operation failed: database is locked at {}", db_path.display()),
        );
        let prof = state.get_runtime_profile_info();
        assert!(prof.db_degraded);
        let summary = prof.db_error_summary.expect("db_error_summary");
        assert!(
            !summary.contains(&db_path.to_string_lossy().to_string()),
            "db_error_summary must not leak local paths: {summary}"
        );
        assert!(
            state.save_settings_sync(AppSettings::default()).is_err(),
            "degraded mode must block settings write"
        );
        assert!(
            state
                .save_secret_sync(
                    "feishu_webhook",
                    "https://open.feishu.cn/open-apis/bot/v2/hook/abc",
                )
                .is_err(),
            "degraded mode must block secret write"
        );
        assert!(
            state.reset_paper_portfolio_sync(5_000.0).await.is_err(),
            "degraded mode must block strategy reset before mutating memory"
        );
        assert!(
            state.reset_paper_meme_portfolio_sync(500.0).await.is_err(),
            "degraded mode must block meme reset before mutating memory"
        );

        let recovered = state
            .retry_open_persistent_db_with_version("0.5.16")
            .await
            .expect("retry_open_persistent_db must recover disk storage");
        assert!(!recovered.db_degraded);
        assert!(recovered.db_error_summary.is_none());
        assert_eq!(
            state
                .get_settings_sync()
                .expect("reloaded settings")
                .phone_cooldown_secs,
            420
        );
        assert_eq!(state.strategy_config.read().await.risk.max_open_positions, 2);
        assert_eq!(state.meme_sniper_config.read().await.min_score, 88);
        state
            .save_settings_sync(AppSettings::default())
            .expect("writes must unlock after recovery");
    }

    #[tokio::test]
    async fn test_retry_open_persistent_db_survives_corrupt_settings_and_locks_persistence() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("retry_corrupt_json.sqlite3");
        {
            let seed = AppCoreState::open_at(&db_path).expect("seed open");
            drop(seed);
            let raw_conn = rusqlite::Connection::open(&db_path).expect("raw sqlite");
            raw_conn
                .execute(
                    "INSERT INTO kv_settings (id, json) VALUES (1, '{corrupt-retry-settings')",
                    [],
                )
                .expect("seed corrupt settings");
            raw_conn
                .execute(
                    "INSERT INTO kv_anomaly_config (id, json) VALUES (1, '{corrupt-retry-anomaly')",
                    [],
                )
                .expect("seed corrupt anomaly");
        }

        let state = AppCoreState::new_in_memory().expect("in-memory fallback");
        state.mark_db_degraded(&db_path, "database is locked");
        let recovered = state
            .retry_open_persistent_db_with_version("0.5.30")
            .await
            .expect("retry_open_persistent_db must survive corrupt kv_settings/kv_anomaly_config");
        assert!(!recovered.db_degraded);
        let warnings = recovered.startup_warnings.expect("warnings populated");
        assert!(warnings.iter().any(|w| w.contains("基础配置")));
        assert!(warnings.iter().any(|w| w.contains("异动规则")));
        assert!(
            state.settings_persistence_locked.load(Ordering::SeqCst),
            "corrupt kv_settings must keep settings_persistence_locked = true even after backup"
        );
        assert!(
            state.anomaly_cfg_persistence_locked.load(Ordering::SeqCst),
            "corrupt kv_anomaly_config must keep anomaly_cfg_persistence_locked = true even after backup"
        );
        assert!(
            state.save_settings_sync(AppSettings::default()).is_err(),
            "locked settings must refuse default overwrite"
        );
        assert_eq!(
            state
                .active_storage()
                .load_corrupt_backup("kv_settings")
                .expect("load backup")
                .as_deref(),
            Some("{corrupt-retry-settings")
        );
    }

    #[test]
    fn test_merge_ticker_blocks_zero_timestamp_overwrite_when_newer_exists() {
        let mut map = HashMap::new();
        merge_ticker_into_map(
            &mut map,
            TickerTick {
                symbol: "ETHUSDT".into(),
                last_price: 3200.0,
                open_price: 3100.0,
                high_price: 3250.0,
                low_price: 3050.0,
                quote_volume: 100_000.0,
                event_time_ms: 1_796_554_000_000,
            },
        );
        merge_ticker_into_map(
            &mut map,
            TickerTick {
                symbol: "ETHUSDT".into(),
                last_price: 2999.0,
                open_price: 0.0,
                high_price: 0.0,
                low_price: 0.0,
                quote_volume: 0.0,
                event_time_ms: 0,
            },
        );
        assert!(
            (map.get("ETHUSDT").unwrap().last_price - 3200.0).abs() < 1e-6,
            "event_time_ms == 0 tick must not overwrite newer priced tick"
        );
    }

    #[tokio::test]
    async fn test_save_anomaly_rule_config_restarts_only_anomaly_ws_and_epoch_clears_caches() {
        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory"));
        let ws_tok = CancellationToken::new();
        let fut_tok = CancellationToken::new();
        let anom_tok = CancellationToken::new();
        *state.ws_worker_cancel.lock().unwrap() = Some(ws_tok.clone());
        *state.futures_ws_cancel.lock().unwrap() = Some(fut_tok.clone());
        *state.anomaly_ws_cancel.lock().unwrap() = Some(anom_tok.clone());

        state
            .restart_anomaly_ws_stream_async(ProxyMode::DirectFirstAuto)
            .await;
        assert!(anom_tok.is_cancelled(), "anomaly WS token must restart");
        assert!(
            !ws_tok.is_cancelled() && !fut_tok.is_cancelled(),
            "restarting anomaly WS must NOT tear down miniTicker or futures chart WS"
        );

        {
            let mut fc = state.funding_cache.write().await;
            *fc = vec![FundingRateRankItem {
                symbol: "BTCUSDT".into(),
                mark_price: 96000.0,
                index_price: 95990.0,
                funding_rate_pct: 0.01,
                annualized_pct: 10.95,
                funding_interval_hours: 8,
                next_funding_time_ms: 1_700_003_600_000,
            }];
            state
                .funding_cache_updated_at_ms
                .store(12345, Ordering::Relaxed);
        }
        let prev_epoch = state.network_epoch.load(Ordering::SeqCst);
        state.bump_network_epoch_and_clear_caches().await;
        assert_eq!(state.network_epoch.load(Ordering::SeqCst), prev_epoch + 1);
        assert!(state.funding_cache.read().await.is_empty());
        assert_eq!(
            state.funding_cache_updated_at_ms.load(Ordering::Relaxed),
            0
        );
    }

    #[tokio::test]
    async fn test_external_url_whitelist_and_meme_mtm_persistence_and_error_clear() {
        assert!(validate_allowed_external_url("https://dexscreener.com/solana/pair1").is_ok());
        assert!(validate_allowed_external_url("https://sub.binance.com/zh-CN").is_ok());
        assert!(validate_allowed_external_url("http://dexscreener.com/solana/pair1").is_err());
        assert!(validate_allowed_external_url("javascript:alert(1)").is_err());
        assert!(validate_allowed_external_url("https://evil.example.com/phish").is_err());
        assert!(validate_allowed_external_url("https://user:pass@dexscreener.com/a").is_err());

        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("meme_mtm_persist.sqlite3");
        let state = AppCoreState::open_at(&db_path).expect("init db");
        let cands = sample_sandbox_candidates(1_750_000_000_000);
        let safe_cand = cands[0].clone();
        let cfg = MemeSniperConfig::default();
        state
            .apply_meme_scan_outcome(&cfg, Err("临时扫链超时".into()), HashMap::new(), 1_750_000_000_000, None)
            .await
            .ok();
        assert!(state.get_meme_radar_dashboard_state().await.last_error.is_some());

        // Successful scan populates candidates, and snipe clears stale last_error
        state
            .apply_meme_scan_outcome(&cfg, Ok(vec![safe_cand.clone()]), HashMap::new(), 1_750_000_001_000, None)
            .await
            .expect("scan ok");
        *state.meme_last_error.write().await = Some("旧报错".into());
        let after_snipe = state
            .paper_snipe_golden_dog_on_chain_sync(&safe_cand.token_address, Some(&safe_cand.chain))
            .await
            .expect("snipe");
        assert_eq!(after_snipe.last_error, None);

        // MTM-only price movement (+30%) must persist updated price to SQLite even without 2x/SL event
        let mut pm = HashMap::new();
        pm.insert(
            chain_address_key(&safe_cand.chain, &safe_cand.token_address),
            safe_cand.price_usd * 1.30,
        );
        let dirty = state
            .apply_meme_mtm_only_outcome(pm, 1_750_000_031_000, None)
            .await
            .expect("mtm only");
        assert!(dirty);
        drop(state);

        let reopened = AppCoreState::open_at(&db_path).expect("reopen");
        let reopened_state = reopened.get_meme_radar_dashboard_state().await;
        assert_eq!(reopened_state.portfolio.open_positions.len(), 1);
        assert!(
            (reopened_state.portfolio.open_positions[0].current_price_usd - safe_cand.price_usd * 1.30).abs() < 1e-9,
            "MTM price must survive restart"
        );
    }

    #[cfg(windows)]
    struct DummyTestResource;
    #[cfg(windows)]
    impl tauri::Resource for DummyTestResource {}

    #[cfg(windows)]
    #[test]
    fn test_windows_update_before_exit_runs_native_cleanup_cancels_shutdown_and_truncates_wal() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("updater_wal_exit.sqlite3");
        let state = Arc::new(AppCoreState::open_at(&db_path).expect("open db"));
        state
            .active_storage()
            .save_settings(&AppSettings {
                tts_enabled: false,
                ..AppSettings::default()
            })
            .expect("write wal");
        let wal_path = std::path::PathBuf::from(format!("{}-wal", db_path.display()));
        assert!(
            wal_path.exists() && std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0) > 0,
            "expected non-empty SQLite WAL before exit cleanup"
        );

        let app = build_mock_updater_app();
        app.manage(state.clone());
        let rid = app.resources_table().add(DummyTestResource);
        assert!(app.resources_table().has(rid));

        let shutdown = state.shutdown.clone();
        assert!(!shutdown.is_cancelled());
        perform_windows_update_before_exit(app.handle(), &shutdown);

        assert!(
            !shutdown.is_cancelled(),
            "perform_windows_update_before_exit must NOT cancel shutdown before ShellExecuteW succeeds"
        );
        assert!(
            app.resources_table().has(rid),
            "perform_windows_update_before_exit must NOT destroy tray/window resources before ShellExecuteW succeeds"
        );
        let wal_len_after = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
        assert_eq!(
            wal_len_after, 0,
            "on_before_exit must checkpoint and truncate SQLite WAL before NSIS exit"
        );
    }

    #[test]
    fn test_update_install_mutex_and_sandbox_and_retryable_download_errors() {
        let lock_flag = AtomicBool::new(false);
        {
            let _guard = try_begin_update_install(&lock_flag).expect("first acquire must succeed");
            let dup_err = try_begin_update_install(&lock_flag)
                .err()
                .expect("concurrent second acquire must fail");
            assert!(dup_err.contains("正在进行中"));
        }
        // Dropping guard must release the lock automatically
        let _guard2 =
            try_begin_update_install(&lock_flag).expect("re-acquire after drop must succeed");

        // Sandbox runtime profile check uses injected runtime version cleanly
        let state = AppCoreState::new_in_memory().expect("in-memory");
        state.set_runtime_profile(Some("dogfood".to_string()));
        assert!(state.is_sandbox());
        assert_eq!(
            state.get_runtime_profile_info_with_version("9.9.9").app_version,
            "9.9.9"
        );
        assert_eq!(
            current_updater_capability(true),
            AppUpdaterCapability::ReadOnlyReleaseNotify
        );

        #[cfg(any(target_os = "windows", target_os = "macos"))]
        {
            let io_err = tauri_plugin_updater::Error::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "stream closed mid-download",
            ));
            assert!(is_retryable_download_error(&io_err, false));
            assert!(!is_retryable_download_error(&io_err, true));

            let sig_err = tauri_plugin_updater::Error::SignatureUtf8("bad sig".into());
            assert!(!is_retryable_download_error(&sig_err, false));
        }
    }

    #[tokio::test]
    async fn test_updater_capability_matrix_and_readonly_manifest_for_portable_linux_android() {
        use tauri::utils::config::BundleType;

        // Capability matrix across Windows NSIS, Windows Portable (None), macOS, Linux, Android, Sandbox
        assert_eq!(
            resolve_updater_capability(true, TargetPlatformKind::Windows, Some(BundleType::Nsis), false),
            AppUpdaterCapability::InAppInstall
        );
        assert_eq!(
            resolve_updater_capability(true, TargetPlatformKind::Windows, None, false),
            AppUpdaterCapability::ReadOnlyReleaseNotify
        );
        assert_eq!(
            resolve_updater_capability(true, TargetPlatformKind::MacOs, Some(BundleType::App), false),
            AppUpdaterCapability::InAppInstall
        );
        assert_eq!(
            resolve_updater_capability(true, TargetPlatformKind::Linux, Some(BundleType::Deb), false),
            AppUpdaterCapability::ReadOnlyReleaseNotify
        );
        assert_eq!(
            resolve_updater_capability(false, TargetPlatformKind::Other, None, false),
            AppUpdaterCapability::ReadOnlyReleaseNotify
        );
        assert_eq!(
            resolve_updater_capability(true, TargetPlatformKind::Windows, Some(BundleType::Nsis), true),
            AppUpdaterCapability::ReadOnlyReleaseNotify
        );

        // Semver comparison
        assert!(is_newer_semver("0.5.23", "0.5.24").unwrap());
        assert!(is_newer_semver("0.5.24-rc.1", "0.5.24").unwrap());
        assert!(!is_newer_semver("0.5.24", "0.5.24").unwrap());
        assert!(!is_newer_semver("0.5.25", "0.5.24").unwrap());
        assert!(
            is_newer_semver("0.6.0-rc.2", "0.6.0-rc.10").unwrap(),
            "rc.10 must be newer than rc.2 numerically"
        );
        assert!(
            !is_newer_semver("0.6.0-rc.10", "0.6.0-rc.2").unwrap(),
            "rc.2 must NOT be newer than rc.10"
        );
        assert!(is_newer_semver("0.6.0-alpha", "0.6.0-alpha.1").unwrap());
        assert!(is_newer_semver("0.6.0-1", "0.6.0-alpha").unwrap());

        // Mock HTTP server returning latest.json (no `linux`/`android` platform keys -> must still detect version!)
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf).await;
                let body = serde_json::json!({
                    "version": "0.6.0",
                    "notes": "BCM Terminal v0.6.0 跨平台更新",
                    "pub_date": "2026-12-10T00:00:00.000Z",
                    "platforms": {
                        "windows-x86_64": { "signature": "sig", "url": "https://example.com/setup.exe" }
                    }
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        });

        let url = format!("http://{addr}/latest.json");
        let clients = ProxyHttpClients::build_for(&ProxyMode::DirectFirstAuto, Duration::from_secs(5), None)
            .expect("clients");
        let newer_info = check_readonly_release_manifest_with_clients("0.5.23", &url, &clients)
            .await
            .expect("manifest check");
        assert!(!newer_info.supported);
        assert!(newer_info.update_available);
        assert_eq!(newer_info.latest_version.as_deref(), Some("0.6.0"));
        assert_eq!(
            newer_info.release_url,
            "https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.6.0"
        );

        let same_info = check_readonly_release_manifest_with_clients("0.6.0", &url, &clients)
            .await
            .expect("up-to-date check");
        assert!(!same_info.supported);
        assert!(!same_info.update_available);
        assert_eq!(same_info.latest_version, None);
    }

    #[tokio::test]
    async fn test_check_readonly_release_manifest_follows_302_redirect() {
        use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

        let target_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind target");
        let target_addr = target_listener.local_addr().expect("target addr");
        let target_hit = Arc::new(AtomicBool::new(false));
        let target_hit_srv = Arc::clone(&target_hit);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = target_listener.accept().await {
                target_hit_srv.store(true, AtomicOrdering::SeqCst);
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf).await;
                let body = serde_json::json!({
                    "version": "0.6.1",
                    "notes": "302 重定向版本",
                    "pub_date": "2026-12-11T00:00:00.000Z",
                    "platforms": {}
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        });

        let redir_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind redir");
        let redir_addr = redir_listener.local_addr().expect("redir addr");
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = redir_listener.accept().await {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{target_addr}/releases/download/v0.6.1/latest.json\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        });

        let url = format!("http://{redir_addr}/releases/latest/download/latest.json");

        // 1) Production check_readonly_release_manifest must block redirects to non-HTTPS / non-GitHub hosts
        let blocked_err = check_readonly_release_manifest("0.5.31", &ProxyMode::DirectFirstAuto, Some(&url))
            .await
            .expect_err("production manifest check must reject redirect to non-HTTPS local address");
        assert!(blocked_err.contains("检查版本更新失败"), "got: {blocked_err}");
        assert!(
            !target_hit.load(AtomicOrdering::SeqCst),
            "untrusted redirect target must never be contacted"
        );

        // 2) Trusted redirect policy (simulated with loopback allow for local HTTP mock) follows 302 -> 200
        let clients = ProxyHttpClients::build_for_release_manifest_loopback_test(
            Duration::from_secs(5),
        )
        .expect("build redirect test client");
        let info = check_readonly_release_manifest_with_clients("0.5.31", &url, &clients)
            .await
            .expect("readonly manifest check must follow trusted 302 redirect");
        assert!(info.update_available);
        assert_eq!(info.latest_version.as_deref(), Some("0.6.1"));
        assert!(target_hit.load(AtomicOrdering::SeqCst));
    }

    #[tokio::test]
    async fn test_from_storage_custom_proxy_failures_fail_closed_with_warnings_and_lock() {
        use bcm_storage::{SecretCipher, StorageError};
        use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
        use tokio::io::AsyncWriteExt;

        struct ToggleFailCipher {
            fail_open: AtomicBool,
        }
        impl SecretCipher for ToggleFailCipher {
            fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, StorageError> {
                Ok(plaintext.to_vec())
            }
            fn open(&self, ciphertext: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>, StorageError> {
                if self.fail_open.load(AtomicOrdering::SeqCst) {
                    return Err(StorageError::SecretDecryptFailed);
                }
                Ok(zeroize::Zeroizing::new(ciphertext.to_vec()))
            }
        }

        // Start a local mock Binance server that records if any direct request ever leaks through.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local server");
        let addr = listener.local_addr().expect("local addr");
        let leaked_direct = Arc::new(AtomicBool::new(false));
        let leaked_flag = leaked_direct.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                leaked_flag.store(true, AtomicOrdering::SeqCst);
                let _ = sock
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                    .await;
            }
        });

        // Case 1: CustomProxy secret decryption fails on startup -> must NOT downgrade to DirectFirstAuto.
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("custom_proxy_fail_closed.sqlite3");
        let cipher = Arc::new(ToggleFailCipher {
            fail_open: AtomicBool::new(false),
        });
        {
            let store = Storage::open(&db_path, cipher.clone()).expect("open");
            store
                .save_settings(&AppSettings {
                    proxy_mode: ProxyMode::CustomProxy {
                        url: "socks5h://alice:s3cr3t@127.0.0.1:1080".into(),
                    },
                    ..AppSettings::default()
                })
                .expect("save custom proxy");
        }

        cipher.fail_open.store(true, AtomicOrdering::SeqCst);
        let reopened_store = Arc::new(Storage::open(&db_path, cipher.clone()).expect("reopen"));
        let state = AppCoreState::from_storage(reopened_store).expect("from_storage");

        let loaded_settings = state.get_settings_sync().expect("get_settings_sync");
        assert_eq!(
            loaded_settings.proxy_mode,
            ProxyMode::CustomProxy {
                url: "socks5h://***@127.0.0.1:1080".into(),
            },
            "startup must keep redacted CustomProxy instead of downgrading to DirectFirstAuto"
        );

        let warnings = state
            .get_runtime_profile_info()
            .startup_warnings
            .expect("startup_warnings must include custom proxy decryption warning");
        assert!(
            warnings.iter().any(|w| w.contains("自定义代理")),
            "expected custom proxy warning in startup_warnings, got: {warnings:?}"
        );

        let fapi_pool = state.endpoint_pool.read().await.clone();
        let bapi_pool = state.bapi_pool.read().await.clone();
        assert!(
            matches!(fapi_pool.proxy_mode(), ProxyMode::CustomProxy { .. }),
            "fapi_pool must remain in CustomProxy fail-closed mode, got {:?}",
            fapi_pool.proxy_mode()
        );
        assert!(
            matches!(bapi_pool.proxy_mode(), ProxyMode::CustomProxy { .. }),
            "bapi_pool must remain in CustomProxy fail-closed mode, got {:?}",
            bapi_pool.proxy_mode()
        );
        assert!(
            !leaked_direct.load(AtomicOrdering::SeqCst),
            "fail-closed CustomProxy pool must never make direct requests"
        );

        let secret_status = state
            .get_secret_status_sync()
            .expect("get_secret_status_sync");
        assert!(
            secret_status
                .undecryptable_keys
                .as_deref()
                .unwrap_or(&[])
                .contains(&"custom_proxy_url".to_string()),
            "secret status must expose custom_proxy_url in undecryptable_keys: {secret_status:?}"
        );

        // Saving settings while proxy still carries redacted placeholder must be blocked to protect sealed secret.
        let lock_err = state
            .apply_and_save_settings(AppSettings {
                theme: bcm_core::ThemeMode::Light,
                ..loaded_settings.clone()
            })
            .await
            .expect_err("locked custom proxy secret must block saving redacted proxy");
        assert!(
            lock_err.contains("锁定保护"),
            "expected lock protection error, got: {lock_err}"
        );

        // Explicitly re-entering a valid proxy clears lock and removes custom-proxy startup warning.
        state
            .apply_and_save_settings(AppSettings {
                proxy_mode: ProxyMode::CustomProxy {
                    url: "socks5h://bob:newpass@127.0.0.1:1080".into(),
                },
                ..loaded_settings
            })
            .await
            .expect("explicit new proxy must save and unlock");
        assert!(!state.custom_proxy_secret_locked.load(AtomicOrdering::SeqCst));
        let warnings_after = state
            .get_runtime_profile_info()
            .startup_warnings
            .unwrap_or_default();
        assert!(
            !warnings_after.iter().any(|w| w.contains("自定义代理")),
            "custom proxy warning must clear after explicit reconfiguration: {warnings_after:?}"
        );

        // Case 2: Malformed CustomProxy URL on disk (remote http with credentials) -> must fail closed, never DirectFirstAuto.
        let malformed_store = Arc::new(
            Storage::open_in_memory(bcm_storage::platform_cipher_in_memory().expect("cipher"))
                .expect("mem storage"),
        );
        malformed_store
            .save_settings(&AppSettings {
                proxy_mode: ProxyMode::CustomProxy {
                    url: "http://bob:pw@proxy.example.com:8080".into(),
                },
                ..AppSettings::default()
            })
            .expect("save raw settings");
        let malformed_state = AppCoreState::from_storage(malformed_store).expect("from_storage");
        let malformed_fapi = malformed_state.endpoint_pool.read().await.clone();
        assert!(
            matches!(malformed_fapi.proxy_mode(), ProxyMode::CustomProxy { .. }),
            "malformed CustomProxy must stay in CustomProxy fail-closed mode"
        );
        let malformed_warnings = malformed_state
            .get_runtime_profile_info()
            .startup_warnings
            .expect("startup_warnings must surface malformed custom proxy warning");
        assert!(
            malformed_warnings.iter().any(|w| w.contains("自定义代理")),
            "expected malformed custom proxy warning, got: {malformed_warnings:?}"
        );

        #[cfg(desktop)]
        {
            assert!(
                plan_updater_passes(
                    &ProxyMode::CustomProxy {
                        url: "SOCKS5H://127.0.0.1:1080".into(),
                    },
                    true,
                )
                .is_ok(),
                "updater must accept case-insensitive socks5h://"
            );
            assert!(
                plan_updater_passes(
                    &ProxyMode::CustomProxy {
                        url: "socks://127.0.0.1:1080".into(),
                    },
                    true,
                )
                .is_err(),
                "updater must reject bare socks://"
            );
        }
        let _ = addr;

        srv.abort();
    }

    #[test]
    fn test_explicit_write_url_validation_rejects_http_untrusted_and_malformed_urls_with_errors() {
        let state = AppCoreState::new_in_memory().expect("in-memory");

        for bad_url in [
            "http://public.bnbstatic.com/plain.png",
            "///public.bnbstatic.com/malformed.png",
            "https://user:pass@public.bnbstatic.com/cred.png",
            "https://localhost/local.png",
            "https://127.0.0.1/ip.png",
            "https://evil.tracker.example/pixel.png",
            "https://evil-999999.file.myqcloud.com/other.png",
        ] {
            let err_trader = state
                .upsert_watched_trader_sync(&WatchedTraderRecord {
                    portfolio_id: "5108371059752839168".into(),
                    nickname: "正常昵称".into(),
                    avatar_url: Some(bad_url.into()),
                    tier: bcm_core::WatchTier::VipSubSecond,
                    alerts_enabled: true,
                    phone_call_enabled: false,
                    added_at_ms: 1_000,
                })
                .expect_err("explicit bad trader avatar must error rather than silently drop");
            assert!(!err_trader.is_empty(), "bad_url={bad_url}");

            let err_creator = state
                .upsert_watched_square_creator_sync(&WatchedSquareCreatorRecord {
                    author_id: "uid_bad_url".into(),
                    username: "u".into(),
                    author_name: "作者".into(),
                    avatar_url: Some(bad_url.into()),
                    alerts_enabled: true,
                    phone_call_enabled: false,
                    last_seen_post_id: None,
                    last_seen_post_ts: None,
                    added_at_ms: 1_000,
                })
                .expect_err("explicit bad creator avatar must error rather than silently drop");
            assert!(!err_creator.is_empty(), "bad_url={bad_url}");

            let err_bm_avatar = state
                .toggle_square_bookmark_sync(&SquarePost {
                    id: "post-bad-avatar".into(),
                    author_name: "作者".into(),
                    author_avatar: Some(bad_url.into()),
                    body: "内容".into(),
                    ..SquarePost::default()
                })
                .expect_err("explicit bad bookmark author_avatar must error");
            assert!(!err_bm_avatar.is_empty(), "bad_url={bad_url}");

            let err_bm_img = state
                .toggle_square_bookmark_sync(&SquarePost {
                    id: "post-bad-img".into(),
                    author_name: "作者".into(),
                    images: vec![bad_url.into()],
                    body: "内容".into(),
                    ..SquarePost::default()
                })
                .expect_err("explicit bad bookmark image must error");
            assert!(!err_bm_img.is_empty(), "bad_url={bad_url}");
        }

        // Untrusted web_link must also be rejected
        assert!(state
            .toggle_square_bookmark_sync(&SquarePost {
                id: "post-bad-link".into(),
                author_name: "作者".into(),
                web_link: Some("https://evil.example/post/1".into()),
                body: "内容".into(),
                ..SquarePost::default()
            })
            .is_err());

        // Trusted CDN placeholder icon still filters cleanly to None without failing
        let ok_placeholder = state
            .upsert_watched_square_creator_sync(&WatchedSquareCreatorRecord {
                author_id: "uid_placeholder".into(),
                username: "u".into(),
                author_name: "作者".into(),
                avatar_url: Some(
                    "https://bin.bnbstatic.com/static/content/static-sources/square-default-avatar.png"
                        .into(),
                ),
                alerts_enabled: true,
                phone_call_enabled: false,
                last_seen_post_id: None,
                last_seen_post_ts: None,
                added_at_ms: 1_000,
            })
            .expect("trusted placeholder avatar should normalize to None");
        assert_eq!(ok_placeholder[0].avatar_url, None);

        // sanitize_ui_result strips local paths and proxy credentials before surfacing errors
        let win_dir = "Users";
        let leaked = Err::<(), String>(format!(
            r#"sqlite failed at C:\{win_dir}\alice\db.sqlite3 via https://bob:secret@proxy.example.com:8443"#
        ));
        let sanitized = sanitize_ui_result(leaked).expect_err("must stay Err");
        assert!(!sanitized.contains("alice"));
        assert!(!sanitized.contains("bob"));
        assert!(!sanitized.contains("secret"));
        assert!(!sanitized.contains(win_dir));
        assert!(sanitized.contains("https://***@proxy.example.com:8443"));
    }

    #[tokio::test]
    async fn test_issue412_ai_filter_secrets_and_square_bookmark_validation() {
        let state = AppCoreState::new_in_memory().expect("in-memory state");

        // 1. save_strategy_config_sync must reject empty endpoint_url or empty/control model when ai_filter.enabled = true
        let empty_endpoint_cfg = StrategyConfig {
            ai_filter: bcm_strategy::AiFilterConfig {
                enabled: true,
                endpoint_url: "   ".into(),
                model: "gpt-4o-mini".into(),
                timeout_secs: 6,
            },
            ..Default::default()
        };
        assert!(
            state.save_strategy_config_sync(empty_endpoint_cfg).await.is_err(),
            "enabled ai_filter with empty endpoint_url must be rejected instead of falling back to api.openai.com"
        );

        let empty_model_cfg = StrategyConfig {
            ai_filter: bcm_strategy::AiFilterConfig {
                enabled: true,
                endpoint_url: "https://custom-llm.example.com/v1/chat/completions".into(),
                model: "  ".into(),
                timeout_secs: 6,
            },
            ..Default::default()
        };
        assert!(
            state.save_strategy_config_sync(empty_model_cfg).await.is_err(),
            "enabled ai_filter with empty model must be rejected"
        );

        // 2. save_secret_sync must reject control chars (\r/\n/\0) and whitespace/oversized values on all secret keys
        assert!(
            state
                .save_secret_sync("feishu_webhook", "https://open.feishu.cn/hook/abc\r\nX: 1")
                .is_err(),
            "feishu_webhook must reject control chars"
        );
        assert!(
            state
                .save_secret_sync("feishu_webhook", &format!("https://open.feishu.cn/hook/{}", "a".repeat(2050)))
                .is_err(),
            "feishu_webhook must reject oversized > 2048 chars"
        );
        assert!(
            state
                .save_secret_sync("ntfy_topic_url", "bcm-secret\0null")
                .is_err(),
            "ntfy_topic_url must reject control chars"
        );
        for key in [
            "pushplus_token",
            "wxpusher_app_token",
            "wxpusher_uid",
            "miaotixing_id",
            "coinglass_api_key",
            "binance_readonly_api_key",
            "binance_readonly_api_secret",
            "binance_testnet_api_key",
            "binance_testnet_api_secret",
            "ai_filter_api_key",
        ] {
            assert!(
                state.save_secret_sync(key, "tok\r\nX-Injected: 1").is_err(),
                "{key} must reject CRLF control chars"
            );
            assert!(
                state.save_secret_sync(key, "tok\0null").is_err(),
                "{key} must reject NUL control chars"
            );
            let long_val = "a".repeat(600);
            assert!(
                state.save_secret_sync(key, &long_val).is_err(),
                "{key} must reject oversized secret > 512 chars"
            );
        }

        // 3. toggle_square_bookmark_sync must enforce https:// + official Binance domain on web_link
        //    and scrub legacy untrusted web_link rows on SQLite read
        for bad_link in [
            "https://evil.example.com/phish",
            "http://www.binance.com/zh-CN/square/post/123",
            "//evil.example.com/post/1",
            "/zh-CN/square/../../other",
        ] {
            let res = state.toggle_square_bookmark_sync(&SquarePost {
                id: "post-bad-link".into(),
                author_name: "作者".into(),
                web_link: Some(bad_link.into()),
                body: "内容".into(),
                ..SquarePost::default()
            });
            assert!(
                res.is_err(),
                "untrusted/insecure square bookmark web_link '{bad_link}' must be rejected"
            );
        }

        let ok_res = state.toggle_square_bookmark_sync(&SquarePost {
            id: "post-good-link".into(),
            author_name: "作者".into(),
            web_link: Some("https://www.binance.com/zh-CN/square/post/123456".into()),
            body: "内容".into(),
            ..SquarePost::default()
        });
        assert!(ok_res.is_ok(), "official https binance.com web_link must be accepted: {ok_res:?}");

        let legacy_raw = serde_json::to_string(&SquarePost {
            id: "legacy-evil-link".into(),
            author_name: "作者".into(),
            web_link: Some("https://evil.example.com/phish".into()),
            body: "旧缓存".into(),
            ..SquarePost::default()
        })
        .expect("serialize legacy post");
        state
            .active_storage()
            .toggle_square_bookmark("legacy-evil-link", &legacy_raw)
            .expect("seed legacy bookmark");
        let loaded_bookmarks: Vec<SquarePost> = state
            .active_storage()
            .list_square_bookmark_jsons()
            .expect("list bookmark jsons")
            .into_iter()
            .filter_map(|raw| parse_sanitized_square_post(&raw))
            .collect();
        let legacy_loaded = loaded_bookmarks
            .iter()
            .find(|p| p.id == "legacy-evil-link")
            .expect("legacy bookmark loaded");
        assert_eq!(
            legacy_loaded.web_link, None,
            "stale SQLite bookmark with untrusted web_link must be scrubbed to None on read"
        );
    }

    #[tokio::test]
    async fn test_invalid_inputs_rejected_upfront_without_polluting_cache_or_locks() {
        let state = AppCoreState::new_in_memory().expect("state");
        let pool = Arc::new(
            EndpointPool::new(
                vec!["http://127.0.0.1:1".into()],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(1),
            )
            .expect("pool"),
        );
        let copy_client = CopyTradeClient::new(pool.clone());
        let deriv_client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);

        // 1. Invalid portfolio_id must fail upfront without polluting latest_trader_snapshots or inflight
        let bad_pid = "bad pid!\n";
        let err = state
            .get_or_fetch_trader_snapshot_with_client(&copy_client, bad_pid, "30D", 15_000)
            .await
            .expect_err("invalid portfolio_id must fail");
        assert!(err.to_string().contains("invalid portfolio_id"));
        assert!(state.latest_trader_snapshots.read().await.is_empty());
        assert!(state.trader_snapshot_inflight.lock().await.is_empty());

        // 2. Invalid symbol must fail upfront without creating derivatives_inflight entry
        let bad_sym = "BAD SYMBOL!\r\n";
        let derr = state
            .get_or_fetch_derivatives_overview_with_client(&deriv_client, bad_sym, "5m", 12_000)
            .await
            .expect_err("invalid symbol must fail");
        assert!(derr.to_string().contains("invalid contract symbol"));
        assert!(state.derivatives_inflight.lock().await.is_empty());

        // 3. Price alert rule id with internal whitespace/control char must be rejected
        assert!(state
            .upsert_price_alert_rule_sync(&PriceAlertRule {
                id: "rule\n1".into(),
                symbol: "BTCUSDT".into(),
                condition: bcm_anomaly::PriceCondition::CrossAbove,
                target_price: 90_000.0,
                note: String::new(),
                enabled: true,
                one_shot: true,
                created_at_ms: 1_000,
                triggered_at_ms: None,
                phone_call_enabled: false,
            })
            .is_err());

        // 4. Oversized secret must be rejected
        assert!(state
            .save_secret_sync("pushplus_token", &"a".repeat(8192))
            .is_err());
    }

    #[test]
    fn test_hydrate_meme_state_locks_corrupt_non_sane_portfolio() {
        let storage = Storage::open_in_memory(
            bcm_storage::platform_cipher_in_memory().expect("cipher"),
        )
        .expect("mem storage");
        let bad_port = serde_json::json!({
            "initial_capital_usdt": 500.0,
            "cash_usdt": -100.0,
            "equity_usdt": 0.0,
            "realized_pnl_usdt": 0.0,
            "open_positions": [{
                "id": "bad-1",
                "chain": "solana",
                "token_address": "So11111111111111111111111111111111111111112",
                "symbol": "BAD",
                "name": "Bad",
                "entry_price_usd": -1.0,
                "current_price_usd": 1.0,
                "qty": 0.0,
                "cost_usdt": -5.0,
                "realized_usdt": 0.0,
                "doubled_principal_out": false,
                "stop_loss_price_usd": 0.5,
                "buy_tax_pct": 0.0,
                "sell_tax_pct": 0.0,
                "unrealized_pnl_usdt": 0.0,
                "unrealized_pnl_pct": 0.0,
                "dex_url": "",
                "opened_at_ms": 1000
            }],
            "closed_trades": []
        });
        storage
            .save_meme_sniper_state("{}", &bad_port.to_string())
            .expect("save bad meme state");
        let (_cfg, _port, locked, warn) = AppCoreState::hydrate_meme_state(&storage);
        assert!(locked, "corrupt/non-sane meme portfolio must lock persistence");
        assert!(warn.is_some());
    }

    #[tokio::test]
    async fn test_derivatives_overview_reuses_funding_cache_past_12s_within_batch_ttl() {
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let single_prem_hits = Arc::new(AtomicUsize::new(0));
        let single_prem_hits_srv = single_prem_hits.clone();

        tokio::spawn(async move {
            let fut_next = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0)
                + 3_600_000;
            while let Ok((mut s, _)) = listener.accept().await {
                let prem_hits = single_prem_hits_srv.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let first = req.lines().next().unwrap_or("");
                    let body = if first.contains("/fapi/v1/premiumIndex?symbol=") {
                        prem_hits.fetch_add(1, Ordering::SeqCst);
                        format!(
                            r#"{{"symbol":"SOLUSDT","markPrice":"200.0","indexPrice":"200.0","lastFundingRate":"0.0001","nextFundingTime":{fut_next}}}"#
                        )
                    } else if first.contains("/fapi/v1/fundingInfo") {
                        "[]".to_string()
                    } else if first.contains("/fapi/v1/openInterest") {
                        r#"{"symbol":"SOLUSDT","openInterest":"10000"}"#.to_string()
                    } else if first.contains("/futures/data/openInterestHist") {
                        r#"[{"symbol":"SOLUSDT","sumOpenInterest":"10000","sumOpenInterestValue":"2000000","timestamp":1796453400000}]"#.to_string()
                    } else if first.contains("/futures/data/topLongShortPositionRatio") {
                        r#"[{"symbol":"SOLUSDT","longAccount":"0.55","shortAccount":"0.45","longShortRatio":"1.22","timestamp":1796453400000}]"#.to_string()
                    } else if first.contains("/futures/data/takerlongshortRatio") {
                        r#"[{"buySellRatio":"1.05","buyVol":"525","sellVol":"500","timestamp":1796453400000}]"#.to_string()
                    } else {
                        "[]".to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = DerivativesClient::with_proxy(pool, &ProxyMode::DirectFirstAuto);
        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        {
            let mut fc = state.funding_cache.write().await;
            *fc = vec![bcm_anomaly::FundingRateRankItem {
                symbol: "SOLUSDT".into(),
                mark_price: 200.0,
                index_price: 200.0,
                funding_rate_pct: 0.01,
                funding_interval_hours: 8,
                annualized_pct: 10.95,
                next_funding_time_ms: now_ms + 3_600_000,
            }];
        }
        // Simulate 15 seconds elapsed since anomaly_worker populated funding_cache
        state
            .funding_cache_updated_at_ms
            .store(now_ms - 15_000, Ordering::Relaxed);

        let ov = state
            .get_or_fetch_derivatives_overview_with_client(
                &client,
                "SOLUSDT",
                "5m",
                AppCoreState::DERIVATIVES_CACHE_TTL_MS,
            )
            .await
            .expect("overview");
        assert!((ov.mark_price - 200.0).abs() < 1e-6);
        assert_eq!(
            single_prem_hits.load(Ordering::SeqCst),
            0,
            "fresh funding_cache within batch TTL must avoid extra /fapi/v1/premiumIndex?symbol= request"
        );

        // force=false hits cache without extra /fapi/v1/premiumIndex?symbol= request;
        // force=true bypasses both derivatives_cache and funding_cache to fetch fresh live data
        let cached_ov = state
            .get_or_fetch_derivatives_overview_with_client(
                &client,
                "SOLUSDT",
                "5m",
                AppCoreState::DERIVATIVES_CACHE_TTL_MS,
            )
            .await
            .expect("cached overview");
        assert_eq!(cached_ov.fetched_at_ms, ov.fetched_at_ms);
        assert_eq!(single_prem_hits.load(Ordering::SeqCst), 0);

        let forced_ov = state
            .get_or_fetch_derivatives_overview_with_client(&client, "SOLUSDT", "5m", 0)
            .await
            .expect("forced overview");
        assert!(forced_ov.fetched_at_ms >= ov.fetched_at_ms);
        assert_eq!(
            single_prem_hits.load(Ordering::SeqCst),
            1,
            "force=true (ttl=0) must bypass derivatives_cache and funding_cache snapshot"
        );
    }

    #[tokio::test]
    async fn test_async_nonblocking_alert_dispatch_derivatives_client_and_ws_restart() {
        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory state"));

        // 1) derivatives_client rebuilds cleanly when proxy changes without holding write lock during build
        let mut s = state.get_settings_sync().expect("settings");
        s.proxy_mode = ProxyMode::CustomProxy {
            url: "http://127.0.0.1:18080".into(),
        };
        state.save_settings_sync(s).expect("save settings");
        let _dc = state.derivatives_client().await;
        {
            let guard = state.derivatives_http_pool.read().await;
            assert!(guard.matches_proxy(&ProxyMode::CustomProxy {
                url: "http://127.0.0.1:18080".into(),
            }));
        }

        // 2) async WS restart variants run cleanly inside Tokio without blocking std::sync::Mutex
        state.restart_ws_stream_async(ProxyMode::DirectFirstAuto).await;
        state
            .restart_anomaly_ws_stream_async(ProxyMode::DirectFirstAuto)
            .await;

        // 3) dispatch_and_record_alert offloads sync_proxy/secrets/append_alert to spawn_blocking
        let ev = AlertEvent {
            id: "async-ev-424".into(),
            category: AlertCategory::SystemTest,
            severity: AlertSeverity::Info,
            cooldown_key: "SYS:424".into(),
            title: "异步派发测试".into(),
            summary: "验证阻塞操作已卸载至 spawn_blocking".into(),
            symbol: Some("BTCUSDT".into()),
            timestamp_ms: 1_796_500_000_000,
        };
        let outcome = state
            .dispatch_and_record_alert(&ev)
            .await
            .expect("dispatch_and_record_alert");
        assert!(outcome.errors.is_empty());
        let recorded = state.list_alerts_sync(5).expect("list alerts");
        assert!(recorded.iter().any(|r| r.event.id == "async-ev-424"));

        state.shutdown.cancel();
    }

    #[tokio::test]
    async fn test_system_proxy_startup_pool_failure_fails_closed_without_direct_fallback() {
        let cooldowns = EgressCooldownRegistry::new();
        let (fapi, bapi, warn) = AppCoreState::build_startup_pools_with_builders(
            &ProxyMode::SystemProxy,
            cooldowns,
            |_mode, _cd| Err("模拟系统代理客户端构建失败".to_string()),
            |_mode, _cd| Err("模拟系统代理 BAPI 构建失败".to_string()),
        )
        .expect("SystemProxy failure must construct fail-closed pools instead of failing boot");

        assert!(
            matches!(fapi.proxy_mode(), ProxyMode::SystemProxy),
            "fail-closed SystemProxy pool must preserve ProxyMode::SystemProxy, got {:?}",
            fapi.proxy_mode()
        );
        assert!(
            matches!(bapi.proxy_mode(), ProxyMode::SystemProxy),
            "fail-closed SystemProxy BAPI pool must preserve ProxyMode::SystemProxy, got {:?}",
            bapi.proxy_mode()
        );
        let warn_msg = warn.expect("SystemProxy failure must emit startup warning");
        assert!(
            warn_msg.starts_with("系统代理配置加载失败")
                && AppCoreState::is_custom_proxy_startup_warning(&warn_msg),
            "unexpected warning message: {warn_msg}"
        );
        // Dead loopback proxy (127.0.0.1:0) must fail any request rather than bypassing directly.
        let probe = fapi.probe_all("/fapi/v1/time").await;
        assert!(
            probe.iter().all(|h| !h.healthy && h.via_proxy),
            "fail-closed SystemProxy pool must keep via_proxy=true and fail closed: {probe:?}"
        );
    }

    #[tokio::test]
    async fn test_sleep_until_timeout_or_network_epoch_wakes_immediately_on_bump() {
        let state = Arc::new(AppCoreState::new_in_memory().expect("state"));
        let ep0 = state.network_epoch();
        let st_clone = state.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            st_clone.bump_network_epoch_and_clear_caches().await;
        });

        let start = tokio::time::Instant::now();
        let woken = state
            .sleep_until_timeout_or_network_epoch(Duration::from_secs(30), ep0)
            .await;
        let elapsed = start.elapsed();
        assert!(woken, "sleep must return true when woken by network_epoch bump");
        assert!(
            elapsed < Duration::from_secs(2),
            "network_epoch bump must wake 30s backoff sleep immediately (took {elapsed:?})"
        );
    }

    #[tokio::test]
    async fn test_range_switch_preserves_positions_fetched_at_ms_over_stats_timestamp() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let body = if first.contains("lead-portfolio/detail?") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"p_range_ts","nickname":"周期切换测试","status":"ACTIVE","marginBalance":"50000.0","positionShow":true},"success":true}"#
                    } else if first.contains("lead-data/positions?") {
                        r#"{"code":"000000","data":[],"success":true}"#
                    } else if first.contains("lead-portfolio/performance?") {
                        r#"{"code":"000000","data":{"roi":20.0,"pnl":1000.0,"mdd":3.0,"winRate":60.0,"winOrders":3,"totalOrder":5},"success":true}"#
                    } else if first.contains("lead-portfolio/chart-data?") {
                        r#"{"code":"000000","data":[],"success":true}"#
                    } else if first.contains("lead-portfolio/performance/coin?") {
                        r#"{"code":"000000","data":{"data":[]},"success":true}"#
                    } else {
                        r#"{"code":"000000","data":{"total":0,"list":[]},"success":true}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let state = AppCoreState::new_in_memory().expect("state");

        let s30 = state
            .get_or_fetch_trader_snapshot_with_client(
                &client,
                "p_range_ts",
                "30D",
                AppCoreState::TRADER_SNAPSHOT_CACHE_TTL_MS,
            )
            .await
            .expect("30D fetch");
        let orig_pos_ts = s30.effective_positions_fetched_at_ms();
        tokio::time::sleep(Duration::from_millis(25)).await;

        let s7 = state
            .get_or_fetch_trader_snapshot_with_client(
                &client,
                "p_range_ts",
                "7D",
                AppCoreState::TRADER_SNAPSHOT_CACHE_TTL_MS,
            )
            .await
            .expect("7D switch");
        assert_eq!(s7.time_range, "7D");
        assert_eq!(
            s7.positions_fetched_at_ms,
            Some(orig_pos_ts),
            "time_range switch reusing cached positions must preserve original positions_fetched_at_ms"
        );
        assert!(
            s7.fetched_at_ms >= orig_pos_ts,
            "stats fetched_at_ms should update without clobbering positions_fetched_at_ms"
        );
    }

    #[tokio::test]
    async fn test_proxy_switch_blocks_pre_epoch_sqlite_snapshot_reuse_and_stale_epoch_writes() {
        use std::sync::atomic::{AtomicUsize, Ordering as StdOrdering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let detail_hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = detail_hits.clone();
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let hits = hits_clone.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let body = if first.contains("lead-portfolio/detail?") {
                        let c = hits.fetch_add(1, StdOrdering::SeqCst) + 1;
                        format!(
                            r#"{{"code":"000000","data":{{"leadPortfolioId":"p_epoch_cache","nickname":"代理切换{c}","status":"ACTIVE","marginBalance":"50000.0","positionShow":true}},"success":true}}"#
                        )
                    } else if first.contains("lead-data/positions?") {
                        r#"{"code":"000000","data":[],"success":true}"#.to_string()
                    } else if first.contains("lead-portfolio/performance?") {
                        r#"{"code":"000000","data":{"roi":20.0,"pnl":1000.0,"mdd":3.0,"winRate":60.0,"winOrders":3,"totalOrder":5},"success":true}"#.to_string()
                    } else if first.contains("lead-portfolio/chart-data?") {
                        r#"{"code":"000000","data":[],"success":true}"#.to_string()
                    } else if first.contains("lead-portfolio/performance/coin?") {
                        r#"{"code":"000000","data":{"data":[]},"success":true}"#.to_string()
                    } else {
                        r#"{"code":"000000","data":{"total":0,"list":[]},"success":true}"#.to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let state = AppCoreState::new_in_memory().expect("state");

        // Epoch 0 fetch populates both trader_snapshot_cache & SQLite latest_trader_snapshots
        let s0 = state
            .get_or_fetch_trader_snapshot_with_client(
                &client,
                "p_epoch_cache",
                "30D",
                AppCoreState::TRADER_SNAPSHOT_CACHE_TTL_MS,
            )
            .await
            .expect("epoch 0 fetch");
        assert_eq!(s0.nickname, "代理切换1");
        assert_eq!(detail_hits.load(StdOrdering::SeqCst), 1);

        // Bump network epoch (proxy switch)
        state.bump_network_epoch_and_clear_caches().await;
        assert_eq!(state.latest_trader_snapshot_epoch("p_epoch_cache").await, None);

        // Attempt stale-epoch write into cache -> must be rejected inside write lock
        state
            .record_fresh_trader_snapshot_for_epoch(&s0, s0.effective_positions_fetched_at_ms(), Some(0))
            .await;
        assert!(
            state.trader_snapshot_cache.read().await.is_empty(),
            "stale epoch write must be rejected inside record_fresh_trader_snapshot_for_epoch"
        );

        // Epoch 1 fetch with max_age_ms = 15s must NOT reuse pre-switch SQLite snapshot!
        let s1 = state
            .get_or_fetch_trader_snapshot_with_client(
                &client,
                "p_epoch_cache",
                "30D",
                AppCoreState::TRADER_SNAPSHOT_CACHE_TTL_MS,
            )
            .await
            .expect("epoch 1 fetch");
        assert_eq!(s1.nickname, "代理切换2");
        assert_eq!(detail_hits.load(StdOrdering::SeqCst), 2);
        assert_eq!(
            state.latest_trader_snapshot_epoch("p_epoch_cache").await,
            Some(state.network_epoch())
        );
    }

    #[tokio::test]
    async fn test_issue_428_snapshot_mark_prices_isolates_last_price_from_public_positions() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let body = if first_line.contains("lead-portfolio/detail?") {
                        r#"{"code":"000000","data":{"leadPortfolioId":"p_pub_428","nickname":"权威标记价测试","status":"ACTIVE","marginBalance":"50000.0","positionShow":true},"success":true}"#
                    } else if first_line.contains("lead-data/positions?") {
                        r#"{"code":"000000","data":[{"symbol":"BTCUSDT","positionSide":"LONG","positionAmount":"1.0","entryPrice":"89000.0","markPrice":"90000.0","unrealizedProfit":"1000.0","leverage":10}],"success":true}"#
                    } else if first_line.contains("lead-portfolio/performance?") {
                        r#"{"code":"000000","data":{"roi":10.0,"pnl":1000.0,"mdd":1.0,"winRate":60.0,"winOrders":3,"totalOrder":5},"success":true}"#
                    } else if first_line.contains("lead-portfolio/performance/coin?") {
                        r#"{"code":"000000","data":{"data":[]},"success":true}"#
                    } else if first_line.contains("lead-portfolio/order-history")
                        || first_line.contains("lead-portfolio/position-history")
                    {
                        r#"{"code":"000000","data":{"total":0,"list":[]},"success":true}"#
                    } else {
                        r#"{"code":"000000","data":[],"success":true}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new(
                vec![format!("http://{addr}")],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = CopyTradeClient::new(pool);
        let state = AppCoreState::new_in_memory().expect("state");
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;

        {
            let mut ticks = state.latest_ticks.write().await;
            ticks.insert(
                "BTCUSDT".into(),
                TickerTick {
                    symbol: "BTCUSDT".into(),
                    last_price: 85_000.0,
                    open_price: 84_000.0,
                    high_price: 86_000.0,
                    low_price: 83_000.0,
                    quote_volume: 1_000_000.0,
                    event_time_ms: now_ms,
                },
            );
            ticks.insert(
                "ETHUSDT".into(),
                TickerTick {
                    symbol: "ETHUSDT".into(),
                    last_price: 2_800.0,
                    open_price: 2_700.0,
                    high_price: 2_900.0,
                    low_price: 2_600.0,
                    quote_volume: 500_000.0,
                    event_time_ms: now_ms,
                },
            );
            let mut deriv = state.derivatives_cache.write().await;
            deriv.insert(
                ("BTCUSDT".into(), "1h".into()),
                DerivativesOverview {
                    symbol: "BTCUSDT".into(),
                    period: "1h".into(),
                    mark_price: 89_500.0,
                    index_price: 89_500.0,
                    funding_rate_pct: 0.01,
                    funding_interval_hours: 8,
                    annualized_pct: 10.95,
                    next_funding_time_ms: now_ms + 3_600_000,
                    current_oi_usdt: 1_000_000.0,
                    oi_change_5m_pct: 0.0,
                    oi_change_1h_pct: 0.0,
                    top_trader_long_pct: 50.0,
                    top_trader_short_pct: 50.0,
                    top_trader_ls_ratio: 1.0,
                    taker_buy_pct: 50.0,
                    taker_sell_pct: 50.0,
                    taker_bs_ratio: 1.0,
                    liq_long_1h_usdt: 0.0,
                    liq_short_1h_usdt: 0.0,
                    oi_series: vec![],
                    top_ls_series: vec![],
                    taker_vol_series: vec![],
                    liquidation_bands: vec![],
                    funding_top_positive: vec![],
                    funding_top_negative: vec![],
                    recent_liquidations: vec![],
                    coinglass_api_enhanced: false,
                    coinglass_error: None,
                    funding_info_warning: None,
                    fetched_at_ms: now_ms,
                },
            );
            let mut marks = state.latest_mark_prices.write().await;
            marks.insert("ETHUSDT".into(), (3_100.0, now_ms));
        }

        let live_marks = state.snapshot_mark_prices().await;
        assert_eq!(live_marks.get("ETHUSDT"), Some(&3_100.0));
        assert!(
            !live_marks.contains_key("BTCUSDT"),
            "snapshot_mark_prices must NOT leak !miniTicker@arr last_price or 120s derivatives_cache for BTCUSDT: {live_marks:?}"
        );
        let ref_prices = state.snapshot_reference_prices().await;
        assert_eq!(ref_prices.get("ETHUSDT"), Some(&3_100.0));
        assert_eq!(ref_prices.get("BTCUSDT"), Some(&89_500.0));

        let snap = state
            .get_or_fetch_trader_snapshot_with_client(&client, "p_pub_428", "30D", 15_000)
            .await
            .expect("public trader fetch");
        assert_eq!(snap.positions.len(), 1);
        assert!(
            (snap.positions[0].mark_price - 90_000.0).abs() < 1e-6,
            "public position mark_price must preserve authoritative API 90000.0, got {}",
            snap.positions[0].mark_price
        );
        assert!(
            (snap.positions[0].unrealized_pnl - 1_000.0).abs() < 1e-6,
            "public position unrealized_pnl must preserve authoritative API 1000.0, got {}",
            snap.positions[0].unrealized_pnl
        );
    }

    #[test]
    fn test_prepare_futures_subscription_invalid_input_does_not_advance_seq() {
        let state = AppCoreState::new_in_memory().expect("state");
        let (_, _, seq1) = prepare_futures_subscription(&state, "BTCUSDT", "15m").unwrap();
        assert_eq!(seq1, 1);

        // Invalid symbol or interval must fail BEFORE incrementing futures_sub_seq
        assert!(prepare_futures_subscription(&state, "INVALID SYMBOL!", "15m").is_err());
        assert!(prepare_futures_subscription(&state, "BTCUSDT", "99x").is_err());
        assert_eq!(
            state.futures_sub_seq.load(Ordering::SeqCst),
            1,
            "invalid subscribe_futures_market call must NOT advance futures_sub_seq"
        );
    }

    #[tokio::test]
    async fn test_apply_proxy_pools_updates_last_system_proxy_sig_and_resets_updater_pref() {
        let state = AppCoreState::new_in_memory().expect("state");
        {
            let mut guard = state.last_system_proxy_sig.write().unwrap();
            *guard = Some("stale-old-proxy-sig".to_string());
        }
        state.prefer_system_updater.store(true, Ordering::SeqCst);

        let fapi = Arc::new(
            EndpointPool::new(
                vec!["https://fapi.binance.com".into()],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        let bapi = Arc::new(
            EndpointPool::new(
                vec!["https://www.binance.com".into()],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        state
            .apply_proxy_pools(ProxyMode::DirectFirstAuto, fapi, bapi, |_, _| {})
            .await;

        let expected_sig = bcm_binance::current_system_proxy_signature();
        assert_eq!(
            *state.last_system_proxy_sig.read().unwrap(),
            expected_sig,
            "apply_proxy_pools must synchronize last_system_proxy_sig to avoid duplicate WS restart"
        );
        assert!(
            !state.prefer_system_updater.load(Ordering::SeqCst),
            "apply_proxy_pools must reset prefer_system_updater"
        );
    }

    #[tokio::test]
    async fn test_futures_backfill_trigger_and_retry_plus_anomaly_gen_isolation() {
        assert!(should_trigger_futures_backfill(true, 0, 0, true));
        assert!(!should_trigger_futures_backfill(false, 0, 0, true));
        assert!(should_trigger_futures_backfill(true, 1, 0, false));

        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let attempts_c = Arc::clone(&attempts);
        let cancel = CancellationToken::new();
        let res = fetch_futures_backfill_with_retry(&cancel, move || {
            let n = attempts_c.fetch_add(1, Ordering::SeqCst);
            async move {
                if n == 0 {
                    Err("transient 429")
                } else {
                    Ok(42usize)
                }
            }
        })
        .await;
        assert_eq!(res, Some(42));
        assert_eq!(attempts.load(Ordering::SeqCst), 2);

        // Anomaly WS generation isolation: stale gen 1 must not overwrite gen 2 global status
        let rt = tauri::async_runtime::handle();
        let _rt_guard = rt.inner().enter();
        let gen_arc = Arc::new(AtomicU64::new(1));
        let (global_tx, _global_rx) = watch::channel(AnomalyWsStatus::default());
        let (local1_tx, local1_rx) = watch::channel(AnomalyWsStatus::default());
        let cancel1 = CancellationToken::new();
        spawn_anomaly_status_forwarder(
            local1_rx,
            global_tx.clone(),
            Arc::clone(&gen_arc),
            1,
            cancel1.clone(),
        );

        gen_arc.store(2, Ordering::SeqCst);
        global_tx.send_modify(|st| {
            st.connected = true;
            st.active_endpoint = "wss://new-gen".to_string();
        });
        local1_tx.send_modify(|st| {
            st.connected = false;
            st.last_error = Some("stale gen 1 error".to_string());
        });
        tokio::time::sleep(Duration::from_millis(40)).await;
        let current = global_tx.borrow().clone();
        assert!(current.connected, "stale gen 1 must not clobber gen 2 status");
        assert_eq!(current.active_endpoint, "wss://new-gen");
        cancel1.cancel();
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[tokio::test]
    async fn test_updater_passes_order_and_overall_download_timeout() {
        let passes =
            plan_updater_passes_ordered(&ProxyMode::DirectFirstAuto, true, true).unwrap();
        assert_eq!(
            passes,
            vec![UpdaterProxyStrategy::System, UpdaterProxyStrategy::Direct]
        );

        let finished = std::sync::atomic::AtomicBool::new(false);
        let err = await_download_with_overall_timeout(
            Duration::from_millis(30),
            &finished,
            async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                Ok(())
            },
        )
        .await
        .expect_err("hung download must time out");
        assert!(!err.1);
        assert!(err.0.to_string().contains("timed out"));
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[tokio::test]
    async fn test_issue_580_download_finish_disengages_240s_network_timeout_during_local_auth() {
        let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let finished_bg = Arc::clone(&finished);
        let res = await_download_with_overall_timeout(
            Duration::from_millis(40),
            finished.as_ref(),
            async move {
                tokio::time::sleep(Duration::from_millis(10)).await;
                finished_bg.store(true, Ordering::SeqCst);
                // Simulate macOS interactive admin password prompt waiting longer than download timeout
                tokio::time::sleep(Duration::from_millis(90)).await;
                Ok(())
            },
        )
        .await;
        assert!(
            res.is_ok(),
            "post-download local authorization must NOT be aborted by download timeout: {res:?}"
        );

        // Post-download phase error must distinguish local install/auth from remote GitHub network
        let local_err = format_updater_error_zh_with_phase(
            "下载并安装更新失败",
            &tauri_plugin_updater::Error::Network("authorization canceled by user".to_string()),
            true,
        );
        assert!(
            !local_err.contains("GitHub") && !local_err.contains("免梯网络"),
            "post-download error must not blame GitHub/proxy: {local_err}"
        );

        // macOS symlink binary check gives explicit restart warning instead of silent exit
        let symlink_err = can_auto_restart_from_current_binary::<std::path::PathBuf, _>(Err(
            "cannot resolve symlinked current_binary",
        ))
        .expect_err("symlink check must surface explicit notice");
        assert!(symlink_err.contains("符号链接"));

        // Progress throttle suppresses burst events when Content-Length is missing, while emitting >=64KB or >=100ms
        let mut throttle = UpdateProgressThrottle::new();
        let t0 = Instant::now();
        assert!(throttle.should_emit(1024, None, t0));
        assert!(!throttle.should_emit(2048, None, t0 + Duration::from_millis(10)));
        assert!(throttle.should_emit(1024 + 64 * 1024, None, t0 + Duration::from_millis(10)));
        assert!(!throttle.should_emit(1024 + 65 * 1024, None, t0 + Duration::from_millis(20)));
        assert!(throttle.should_emit(1024 + 65 * 1024, None, t0 + Duration::from_millis(150)));
    }

    #[tokio::test]
    async fn test_issue_581_corrupt_kv_settings_preserves_custom_proxy_fail_closed_isolation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("corrupt_custom_proxy.sqlite3");
        {
            let store = Storage::open(
                &db_path,
                platform_cipher_for_db(&db_path).expect("cipher"),
            )
            .expect("open storage");
            store
                .save_settings(&AppSettings {
                    proxy_mode: ProxyMode::CustomProxy {
                        url: "socks5h://alice:s3cr3t@127.0.0.1:1080".into(),
                    },
                    ..AppSettings::default()
                })
                .expect("seed custom proxy");
            drop(store);

            // Corrupt kv_settings JSON while CustomProxy + secret existed
            let raw_conn = rusqlite::Connection::open(&db_path).expect("raw sqlite");
            raw_conn
                .execute(
                    "UPDATE kv_settings SET json = '{\"theme\":\"Dark\",\"proxy_mode\":{\"kind\":\"custom_proxy\",\"url\":\"socks5h://***@127.0.0.1:1080\"},BROKEN' WHERE id = 1",
                    [],
                )
                .expect("corrupt kv_settings");
            raw_conn
                .execute(
                    "INSERT INTO kv_anomaly_config (id, json) VALUES (1, '{corrupt-anomaly-json')",
                    [],
                )
                .expect("corrupt kv_anomaly_config");
        }

        let state = AppCoreState::open_at(&db_path).expect("reopen must survive");
        assert!(state.settings_persistence_locked.load(Ordering::SeqCst));
        assert!(state.anomaly_cfg_persistence_locked.load(Ordering::SeqCst));
        let pool = state.endpoint_pool.read().await.clone();
        assert!(
            matches!(pool.proxy_mode(), ProxyMode::CustomProxy { .. }),
            "corrupt kv_settings that used CustomProxy must stay fail-closed CustomProxy, got {:?}",
            pool.proxy_mode()
        );

        // Explicit unlock/reset commands persist defaults and clear the persistence locks & warnings
        let unlocked_settings = state
            .reset_corrupt_settings_and_unlock_sync()
            .await
            .expect("explicit unlock settings must succeed");
        assert_eq!(unlocked_settings.proxy_mode, ProxyMode::DirectFirstAuto);
        assert!(!state.settings_persistence_locked.load(Ordering::SeqCst));
        assert!(!state.custom_proxy_secret_locked.load(Ordering::SeqCst));

        let unlocked_anom = state
            .reset_corrupt_anomaly_config_and_unlock_sync()
            .await
            .expect("explicit unlock anomaly config must succeed");
        assert_eq!(unlocked_anom, AnomalyRuleConfig::default());
        assert!(!state.anomaly_cfg_persistence_locked.load(Ordering::SeqCst));

        // Subsequent normal saves succeed and survive reopen
        state
            .save_anomaly_config_sync(&unlocked_anom)
            .expect("normal anomaly save works after unlock");
        drop(state);
        let reopened = AppCoreState::open_at(&db_path).expect("reopen after unlock");
        assert!(!reopened.settings_persistence_locked.load(Ordering::SeqCst));
        assert!(!reopened.anomaly_cfg_persistence_locked.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn test_issue_581_price_rules_concurrency_and_retry_open_db_serialization() {
        use bcm_anomaly::{PriceAlertRule, PriceCondition};

        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("rules_race.sqlite3");
        let state = Arc::new(AppCoreState::open_at(&db_path).expect("open"));

        // Concurrent upserts must never exceed MAX_PRICE_ALERT_RULES
        let mut handles = Vec::new();
        for i in 0..(MAX_PRICE_ALERT_RULES + 10) {
            let st = Arc::clone(&state);
            handles.push(tokio::task::spawn_blocking(move || {
                st.upsert_price_alert_rule_sync(&PriceAlertRule {
                    id: format!("race-rule-{i}"),
                    symbol: "BTCUSDT".into(),
                    condition: PriceCondition::CrossAbove,
                    target_price: 90_000.0 + i as f64,
                    note: "并发".into(),
                    phone_call_enabled: false,
                    one_shot: true,
                    enabled: true,
                    triggered_at_ms: None,
                    created_at_ms: 1000 + i as i64,
                })
            }));
        }
        for h in handles {
            let _ = h.await;
        }
        let count = state.list_price_alert_rules_cached().len();
        assert!(
            count <= MAX_PRICE_ALERT_RULES,
            "concurrent upserts must never exceed MAX_PRICE_ALERT_RULES ({MAX_PRICE_ALERT_RULES}), got {count}"
        );

        // Concurrent retry_open_persistent_db_with_version serializes cleanly
        let state_degraded = Arc::new(AppCoreState::new_in_memory().expect("mem"));
        state_degraded.mark_db_degraded(&db_path, "database is locked");
        let (r1, r2) = tokio::join!(
            state_degraded.retry_open_persistent_db_with_version("0.6.0"),
            state_degraded.retry_open_persistent_db_with_version("0.6.0"),
        );
        assert!(r1.is_ok() && r2.is_ok());
        assert!(!state_degraded.db_degraded.load(Ordering::SeqCst));
    }

    #[test]
    fn secret_status_and_runtime_profile_omit_none_ts_optional_fields() {
        let secret = SecretStatus {
            has_feishu_webhook: false,
            has_pushplus_token: false,
            has_wxpusher_app_token: false,
            has_wxpusher_uid: false,
            has_miaotixing_id: false,
            has_ntfy_topic_url: None,
            has_coinglass_api_key: false,
            has_binance_readonly_api_key: false,
            has_binance_readonly_api_secret: false,
            has_binance_testnet_api_key: false,
            has_binance_testnet_api_secret: false,
            has_ai_filter_api_key: false,
            feishu_webhook_masked: String::new(),
            pushplus_token_masked: String::new(),
            wxpusher_app_token_masked: String::new(),
            wxpusher_uid_masked: String::new(),
            miaotixing_id_masked: String::new(),
            ntfy_topic_url_masked: None,
            coinglass_api_key_masked: String::new(),
            binance_readonly_api_key_masked: String::new(),
            binance_readonly_api_secret_masked: String::new(),
            binance_testnet_api_key_masked: String::new(),
            binance_testnet_api_secret_masked: String::new(),
            ai_filter_api_key_masked: String::new(),
            secret_storage_backend: "dpapi".into(),
            undecryptable_keys: None,
        };
        let sv = serde_json::to_value(&secret).expect("serialize SecretStatus");
        let sobj = sv.as_object().expect("json object");
        assert!(!sobj.contains_key("has_ntfy_topic_url"));
        assert!(!sobj.contains_key("ntfy_topic_url_masked"));
        assert!(!sobj.contains_key("undecryptable_keys"));

        let profile = RuntimeProfileInfo {
            profile: None,
            sandbox: false,
            has_alert_overlay: true,
            app_version: "0.5.30".into(),
            startup_warnings: None,
            db_degraded: false,
            db_error_summary: None,
        };
        let pv = serde_json::to_value(&profile).expect("serialize RuntimeProfileInfo");
        let pobj = pv.as_object().expect("json object");
        assert!(!pobj.contains_key("startup_warnings"));
        assert!(!pobj.contains_key("db_error_summary"));

        let sync = PollerSyncStatus {
            source: PollerSyncSource::Copy,
            ok: false,
            error: Some("timeout".into()),
            timestamp_ms: 1_700_000_000_000,
        };
        let yv = serde_json::to_value(&sync).expect("serialize PollerSyncStatus");
        assert_eq!(yv["source"], "copy");
        assert_eq!(yv["ok"], false);
        assert_eq!(yv["error"], "timeout");
    }

    #[tokio::test]
    async fn test_issue_484_same_day_mode_toggle_preserves_testnet_anchor_and_preset_switch_cancels_tp() {
        let state = AppCoreState::new_in_memory().expect("in-memory");
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let now_day = now_ms / 86_400_000;

        // 1) Testnet -> Paper -> Testnet on same UTC day must preserve Testnet's daily_anchor_equity_usdt (1000)
        //    even after -2.5% intraday drawdown (975).
        state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::BinanceTestnet,
                ..Default::default()
            })
            .await
            .expect("enter testnet");
        {
            let mut paper = state.paper_portfolio.write().await;
            let _ = paper.sync_testnet_account_with_info(
                bcm_strategy::TestnetBalanceInfo {
                    wallet_balance: 1_000.0,
                    available_balance: 1_000.0,
                    cross_un_pnl: Some(0.0),
                },
                &[],
                now_ms,
            );
            assert!((paper.daily_anchor_equity_usdt - 1_000.0).abs() < 1e-6);
            // Simulate -2.5% intraday loss (still below -3% breaker)
            let _ = paper.sync_testnet_account_with_info(
                bcm_strategy::TestnetBalanceInfo {
                    wallet_balance: 975.0,
                    available_balance: 975.0,
                    cross_un_pnl: Some(0.0),
                },
                &[],
                now_ms + 1_000,
            );
            assert_eq!(paper.last_day_bucket, now_day);
        }

        // Toggle BinanceTestnet -> Paper -> BinanceTestnet on same day
        state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::Paper,
                ..Default::default()
            })
            .await
            .expect("testnet -> paper");
        state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::BinanceTestnet,
                ..Default::default()
            })
            .await
            .expect("paper -> testnet");
        {
            let mut paper = state.paper_portfolio.write().await;
            let _ = paper.sync_testnet_account_with_info(
                bcm_strategy::TestnetBalanceInfo {
                    wallet_balance: 975.0,
                    available_balance: 975.0,
                    cross_un_pnl: Some(0.0),
                },
                &[],
                now_ms + 2_000,
            );
            assert!(
                (paper.daily_anchor_equity_usdt - 1_000.0).abs() < 1e-6,
                "same-day Testnet -> Paper -> Testnet must preserve original 1000.0 anchor, got {}",
                paper.daily_anchor_equity_usdt
            );
        }

        // 2) Switching strategy preset while holding a Testnet position must cancel Testnet TAKE_PROFIT_MARKET
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = req_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());
                    let body = if line.contains("GET /fapi/v1/openOrders") {
                        r#"[{"orderId":401,"type":"STOP_MARKET"},{"orderId":402,"type":"TAKE_PROFIT_MARKET"}]"#
                    } else if line.contains("DELETE /fapi/v1/order") {
                        r#"{"orderId":402,"status":"CANCELED"}"#
                    } else {
                        "{}"
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });
        {
            let storage = state.active_storage();
            storage.set_secret("binance_testnet_api_key", "tn_k").expect("k");
            storage.set_secret("binance_testnet_api_secret", "tn_s").expect("s");
            let mut paper = state.paper_portfolio.write().await;
            paper.open_positions.push(bcm_strategy::AutoPosition {
                symbol: "BTCUSDT".into(),
                side: bcm_core::PositionSideLabel::Long,
                qty: 0.02,
                entry_price: 50_000.0,
                mark_price: 50_500.0,
                initial_stop: 49_000.0,
                stop_price: 49_000.0,
                take_profit_price: Some(54_000.0),
                leverage: 5,
                margin_used_usdt: 200.0,
                ..Default::default()
            });
        }
        let base_url = format!("http://{addr}");
        state
            .save_strategy_config_with_testnet_url(
                StrategyConfig {
                    mode: ExecutionMode::BinanceTestnet,
                    preset: StrategyPreset::MeanReversion,
                    ..Default::default()
                },
                Some(&base_url),
            )
            .await
            .expect("preset switch");

        let recorded = requests.lock().unwrap();
        assert!(
            recorded.iter().any(|l| l.contains("DELETE /fapi/v1/order") && l.contains("orderId=402")),
            "preset switch must cancel TAKE_PROFIT_MARKET (402), got {recorded:?}"
        );
        assert!(
            !recorded.iter().any(|l| l.contains("DELETE /fapi/v1/order") && l.contains("orderId=401")),
            "preset switch must preserve STOP_MARKET (401)"
        );
    }

    #[tokio::test]
    async fn test_retry_open_persistent_db_sanitizes_watched_avatar_and_meme_dex_url() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("reconnect_sanitize.sqlite3");
        {
            let seed_state = AppCoreState::open_at(&db_path).expect("seed db");
            seed_state
                .upsert_watched_trader_sync(&WatchedTraderRecord {
                    portfolio_id: "trusted_trader".into(),
                    nickname: "Trusted".into(),
                    avatar_url: Some("https://public.bnbstatic.com/avatar/ok.png".into()),
                    tier: bcm_core::WatchTier::StandardSilent,
                    alerts_enabled: false,
                    phone_call_enabled: false,
                    added_at_ms: 1_000,
                })
                .expect("upsert trusted");

            let seeded_port = serde_json::json!({
                "initial_capital_usdt": 500.0,
                "cash_usdt": 400.0,
                "equity_usdt": 500.0,
                "realized_pnl_usdt": 0.0,
                "open_positions": [
                    {
                        "id": "pos-evil",
                        "chain": "solana",
                        "token_address": "So1Evil111111111111111111111111111111111111",
                        "symbol": "EVIL",
                        "name": "Evil",
                        "entry_price_usd": 1.0,
                        "current_price_usd": 1.0,
                        "qty": 50.0,
                        "cost_usdt": 50.0,
                        "realized_usdt": 0.0,
                        "doubled_principal_out": false,
                        "stop_loss_price_usd": 0.65,
                        "buy_tax_pct": 0.0,
                        "sell_tax_pct": 0.0,
                        "unrealized_pnl_usdt": 0.0,
                        "unrealized_pnl_pct": 0.0,
                        "dex_url": "https://evil.example.com/phish",
                        "opened_at_ms": 1000
                    },
                    {
                        "id": "pos-ok",
                        "chain": "solana",
                        "token_address": "So1Good111111111111111111111111111111111111",
                        "symbol": "GOOD",
                        "name": "Good",
                        "entry_price_usd": 1.0,
                        "current_price_usd": 1.0,
                        "qty": 50.0,
                        "cost_usdt": 50.0,
                        "realized_usdt": 0.0,
                        "doubled_principal_out": false,
                        "stop_loss_price_usd": 0.65,
                        "buy_tax_pct": 0.0,
                        "sell_tax_pct": 0.0,
                        "unrealized_pnl_usdt": 0.0,
                        "unrealized_pnl_pct": 0.0,
                        "dex_url": "https://dexscreener.com/solana/pair1",
                        "opened_at_ms": 2000
                    }
                ],
                "closed_trades": []
            });
            seed_state
                .active_storage()
                .save_meme_sniper_state("{}", &seeded_port.to_string())
                .expect("seed meme state");
        }

        // Inject legacy/untrusted avatar_url rows directly into SQLite (bypassing write sanitizer).
        {
            let raw_conn = rusqlite::Connection::open(&db_path).expect("raw sqlite");
            raw_conn
                .execute(
                    "INSERT INTO watched_traders (
                        portfolio_id, nickname, avatar_url, tier, alerts_enabled, phone_call_enabled, added_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, 0, 0, ?5)",
                    rusqlite::params![
                        "evil_trader",
                        "Evil",
                        "https://evil.example.com/avatar.png",
                        "\"StandardSilent\"",
                        2_000i64
                    ],
                )
                .expect("insert evil avatar row");
            raw_conn
                .execute(
                    "INSERT INTO watched_traders (
                        portfolio_id, nickname, avatar_url, tier, alerts_enabled, phone_call_enabled, added_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, 0, 0, ?5)",
                    rusqlite::params![
                        "http_trader",
                        "HttpOnly",
                        "http://public.bnbstatic.com/plain.png",
                        "\"StandardSilent\"",
                        3_000i64
                    ],
                )
                .expect("insert http avatar row");
        }

        let state = AppCoreState::new_in_memory().expect("in-memory fallback");
        state.mark_db_degraded(&db_path, "database is locked");
        let recovered = state
            .retry_open_persistent_db_with_version("0.5.30")
            .await
            .expect("retry_open_persistent_db must succeed");
        assert!(!recovered.db_degraded);

        let watched = state.list_watched_traders_cached();
        let avatar_of = |pid: &str| {
            watched
                .iter()
                .find(|w| w.portfolio_id == pid)
                .and_then(|w| w.avatar_url.clone())
        };
        assert_eq!(
            avatar_of("trusted_trader").as_deref(),
            Some("https://public.bnbstatic.com/avatar/ok.png")
        );
        assert_eq!(avatar_of("evil_trader"), None);
        assert_eq!(avatar_of("http_trader"), None);

        assert!(!state.meme_persistence_locked.load(Ordering::SeqCst));
        let port = state.meme_sniper_portfolio.read().await;
        let evil_pos = port
            .open_positions
            .iter()
            .find(|p| p.id == "pos-evil")
            .expect("pos-evil kept");
        let ok_pos = port
            .open_positions
            .iter()
            .find(|p| p.id == "pos-ok")
            .expect("pos-ok kept");
        assert_eq!(evil_pos.dex_url, "");
        assert_eq!(ok_pos.dex_url, "https://dexscreener.com/solana/pair1");
    }

    #[tokio::test]
    async fn test_issue_541_strategy_logs_circuit_breaker_and_meme_error_sanitized() {
        let state = AppCoreState::new_in_memory().expect("in-memory state");
        let win_dir = "Users";
        let unix_dir = "home";
        let raw_err = format!(
            r#"io failed at C:\{win_dir}\alice\secret.db via https://bob:pw123@proxy.example.com:8443 and /{unix_dir}/alice/key.bin"#
        );

        state
            .append_strategy_log("ERROR", "TESTNET", format!("Testnet 下单失败: {raw_err}"))
            .await;
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.trigger_persistent_circuit_breaker(format!(
                "Testnet Kill Switch 清仓报错，请立即人工核查测试网持仓: {raw_err}"
            ));
        }
        let _ = state
            .apply_meme_scan_outcome(
                &bcm_strategy::MemeSniperConfig::default(),
                Err(raw_err.clone()),
                HashMap::new(),
                1_700_000_000_000,
                None,
            )
            .await;

        let strat_dash = state.get_strategy_dashboard_state().await;
        let log_msg = &strat_dash.logs[0].message;
        assert!(
            !log_msg.contains("alice") && !log_msg.contains("bob") && !log_msg.contains("pw123") && !log_msg.contains(win_dir) && !log_msg.contains(unix_dir),
            "strategy_logs must sanitize paths and proxy userinfo: {log_msg}"
        );
        assert!(log_msg.contains("https://***@proxy.example.com:8443"), "got: {log_msg}");

        let cb_reason = strat_dash
            .portfolio
            .circuit_breaker_reason
            .as_deref()
            .expect("circuit_breaker_reason set");
        assert!(
            !cb_reason.contains("alice") && !cb_reason.contains("bob") && !cb_reason.contains("pw123") && !cb_reason.contains(win_dir) && !cb_reason.contains(unix_dir),
            "circuit_breaker_reason must sanitize paths and proxy userinfo: {cb_reason}"
        );
        assert!(cb_reason.contains("https://***@proxy.example.com:8443"), "got: {cb_reason}");

        let meme_dash = state.get_meme_radar_dashboard_state().await;
        let meme_err = meme_dash.last_error.as_deref().expect("meme_last_error set");
        assert!(
            !meme_err.contains("alice") && !meme_err.contains("bob") && !meme_err.contains("pw123") && !meme_err.contains(win_dir) && !meme_err.contains(unix_dir),
            "meme_last_error must sanitize paths and proxy userinfo: {meme_err}"
        );
    }

    #[tokio::test]
    async fn test_issue_531_concurrent_unbookmark_never_creates_empty_ghost_post() {
        assert!(
            parse_sanitized_square_post("{}").is_none(),
            "parse_sanitized_square_post must reject empty '{{}}' ghost post"
        );
        let state = Arc::new(AppCoreState::new_in_memory().expect("mem"));
        let post = bcm_binance::SquarePost {
            id: "sq-531".into(),
            author_id: "auth-1".into(),
            username: "u1".into(),
            author_name: "测试作者".into(),
            author_avatar: None,
            title: Some("标题".into()),
            body: "正文".into(),
            images: vec![],
            coin_tags: vec![],
            hashtags: vec![],
            like_count: 1,
            comment_count: 0,
            share_count: 0,
            quote_count: 0,
            published_at_sec: 1_700_000_000,
            web_link: Some("https://www.binance.com/square/post/sq-531".into()),
            quote_post: None,
            ..Default::default()
        };
        let added = state.toggle_square_bookmark_sync(&post).expect("add");
        assert_eq!(added.len(), 1);

        let barrier = Arc::new(std::sync::Barrier::new(2));
        let st1 = state.clone();
        let p1 = post.clone();
        let b1 = barrier.clone();
        let h1 = tokio::task::spawn_blocking(move || {
            b1.wait();
            st1.toggle_square_bookmark_sync(&p1)
        });
        let st2 = state.clone();
        let p2 = post.clone();
        let b2 = barrier.clone();
        let h2 = tokio::task::spawn_blocking(move || {
            b2.wait();
            st2.toggle_square_bookmark_sync(&p2)
        });
        let r1 = h1.await.expect("j1").expect("toggle1");
        let r2 = h2.await.expect("j2").expect("toggle2");
        assert!(r1.len() <= 1 && r2.len() <= 1);

        let raw_rows = state
            .active_storage()
            .list_square_bookmark_jsons()
            .expect("list raw");
        assert!(
            !raw_rows.iter().any(|r| r.trim() == "{}"),
            "concurrent unbookmark must NEVER insert '{{}}' ghost record: {raw_rows:?}"
        );
    }

    #[tokio::test]
    async fn test_issue_542_persist_mobile_background_service_surfaces_write_errors() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("mobile_bg_542.sqlite3");
        let state = AppCoreState::open_at(&db_path).expect("open");

        let saved = state
            .persist_mobile_background_service_setting(true)
            .await
            .expect("initial persist ok");
        assert_eq!(saved.android_bg_keepalive_enabled, Some(true));

        // Simulate SQLite write failure via FAIL trigger on kv_settings update
        {
            let raw_conn = rusqlite::Connection::open(&db_path).expect("raw sqlite");
            raw_conn
                .execute_batch(
                    "CREATE TRIGGER fail_kv_settings_update BEFORE UPDATE ON kv_settings BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
                )
                .expect("create trigger");
        }
        let err = state
            .persist_mobile_background_service_setting(false)
            .await
            .expect_err("write failure must return Err instead of swallowing");
        assert!(
            err.contains("disk full") || err.contains("保存后台保活设置失败"),
            "unexpected error: {err}"
        );
        assert_eq!(
            state
                .get_settings_sync()
                .expect("cached settings")
                .android_bg_keepalive_enabled,
            Some(true),
            "cache must remain at last successfully persisted value on DB write error"
        );
    }

    #[test]
    fn test_upsert_watched_square_creator_rejects_invalid_last_seen_without_internal_field_name() {
        let state = AppCoreState::new_in_memory().expect("in-memory app state");
        let rec = WatchedSquareCreatorRecord {
            author_id: "uid-1".into(),
            username: "tester".into(),
            author_name: "测试博主".into(),
            avatar_url: None,
            alerts_enabled: true,
            phone_call_enabled: false,
            last_seen_post_id: Some("x".repeat(129)),
            last_seen_post_ts: None,
            added_at_ms: 1_000,
        };
        let err = state
            .upsert_watched_square_creator_sync(&rec)
            .expect_err("overlong last_seen_post_id must fail");
        assert!(
            !err.contains("last_seen_post_id"),
            "must not expose internal field name: {err}"
        );
    }

    #[test]
    fn test_issue_515_android_notification_decoupled_from_popup_enabled_and_global_cooldown() {
        let state = AppCoreState::new_in_memory().expect("in-memory state");
        // Desktop popup_enabled defaults to false, yet Android notifications MUST remain enabled!
        assert!(!state.get_settings_sync().expect("settings").popup_enabled);

        let trader_a_ev = AlertEvent {
            id: "copy-traderA-BTCUSDT-Long-open-1".into(),
            category: AlertCategory::TraderAction,
            severity: AlertSeverity::Important,
            cooldown_key: "trader:A:BTCUSDT:Long:entry".into(),
            title: "[A] 开多 BTCUSDT".into(),
            summary: "summary".into(),
            symbol: Some("BTCUSDT".into()),
            timestamp_ms: 100_000,
        };
        let trader_b_ev = AlertEvent {
            id: "copy-traderB-ETHUSDT-Long-open-1".into(),
            category: AlertCategory::TraderAction,
            severity: AlertSeverity::Important,
            cooldown_key: "trader:B:ETHUSDT:Long:entry".into(),
            title: "[B] 开多 ETHUSDT".into(),
            summary: "summary".into(),
            symbol: Some("ETHUSDT".into()),
            timestamp_ms: 101_000,
        };

        assert!(!state.should_wake_popup(&trader_a_ev, 100_000));
        assert!(
            state.should_post_android_notification(&trader_a_ev, 100_000),
            "Android notification must not be suppressed when desktop popup_enabled is false"
        );
        // Same event ID is deduplicated
        assert!(
            !state.should_post_android_notification(&trader_a_ev, 100_500),
            "exact duplicate event id must be deduplicated"
        );
        // Different trader within 1s (< 15s desktop cooldown) MUST NOT be swallowed
        assert!(
            state.should_post_android_notification(&trader_b_ev, 101_000),
            "second trader within 15s must not be swallowed by desktop global popup cooldown"
        );
        // Even when desktop popup_enabled is true, desktop 15s cooldown blocks trader_b while Android allows it
        state
            .save_settings_sync(AppSettings {
                popup_enabled: true,
                ..AppSettings::default()
            })
            .expect("enable popup");
        assert!(state.should_wake_popup(&trader_a_ev, 200_000));
        assert!(!state.should_wake_popup(&trader_b_ev, 201_000));
        let trader_b_ev2 = AlertEvent {
            id: "copy-traderB-ETHUSDT-Long-open-2".into(),
            ..trader_b_ev
        };
        assert!(state.should_post_android_notification(&trader_b_ev2, 201_000));
    }

    #[tokio::test]
    async fn test_issue_515_mobile_keepalive_prechecks_and_native_stop_timeout_sync() {
        let state = AppCoreState::new_in_memory().expect("mem");
        // CustomProxy secret locked must block set_mobile_background_service BEFORE touching Android service
        state
            .save_settings_sync(AppSettings {
                proxy_mode: ProxyMode::CustomProxy {
                    url: "http://***@127.0.0.1:7890".into(),
                },
                ..AppSettings::default()
            })
            .expect_err("raw save of unbacked redacted proxy fails");
        {
            let mut sc = state.settings_cache.write().expect("w");
            sc.proxy_mode = ProxyMode::CustomProxy {
                url: "http://***@127.0.0.1:7890".into(),
            };
        }
        state
            .custom_proxy_secret_locked
            .store(true, Ordering::SeqCst);
        let lock_err = state
            .validate_mobile_background_service_writable()
            .expect_err("custom_proxy_secret_locked must block keepalive precheck");
        assert!(lock_err.contains("自定义代理凭据"));
        state
            .custom_proxy_secret_locked
            .store(false, Ordering::SeqCst);
        state
            .save_settings_sync(AppSettings {
                android_bg_keepalive_enabled: Some(true),
                ..AppSettings::default()
            })
            .expect("enable keepalive");

        // Native ACTION_STOP event must sync android_bg_keepalive_enabled = Some(false)
        state
            .handle_android_native_events(
                None,
                vec![tauri_plugin_bcm_android::AndroidNativeEvent {
                    event_type: "serviceStopped".into(),
                    reason: Some("user_stopped".into()),
                    transport: None,
                    foreground_service_active: Some(false),
                    system_proxy: None,
                }],
            )
            .await;
        assert_eq!(
            state
                .get_settings_sync()
                .expect("settings")
                .android_bg_keepalive_enabled,
            Some(false)
        );

        // Native 6h timeout event must sync false AND record startup_warning
        state
            .persist_mobile_background_service_setting(true)
            .await
            .expect("re-enable");
        state
            .handle_android_native_events(
                None,
                vec![tauri_plugin_bcm_android::AndroidNativeEvent {
                    event_type: "serviceTimeout".into(),
                    reason: Some("timeout_data_sync_6h".into()),
                    transport: None,
                    foreground_service_active: Some(false),
                    system_proxy: None,
                }],
            )
            .await;
        assert_eq!(
            state
                .get_settings_sync()
                .expect("settings")
                .android_bg_keepalive_enabled,
            Some(false)
        );
        let warns = state
            .get_runtime_profile_info()
            .startup_warnings
            .expect("timeout warning recorded");
        assert!(warns.iter().any(|w| w.contains("6 小时")));
    }

    #[test]
    fn test_issue_582_android_resume_ws_staleness_guard() {
        let state = AppCoreState::new_in_memory().expect("in-memory state");
        let now_ms: i64 = 1_700_000_000_000;

        // Within 5s of restart/boot: never trigger redundant reconnect even if no tick yet
        state.last_ws_restart_ms.store(now_ms - 2_000, Ordering::Relaxed);
        state.last_ws_mini_ticker_ms.store(0, Ordering::Relaxed);
        assert!(!state.should_reconnect_ws_on_resume(now_ms));

        // After >5s since restart and >15s since last WS tick: stale -> reconnect
        state.last_ws_restart_ms.store(now_ms - 20_000, Ordering::Relaxed);
        state.last_ws_mini_ticker_ms.store(now_ms - 16_000, Ordering::Relaxed);
        assert!(state.should_reconnect_ws_on_resume(now_ms));

        // Recent WS tick (<15s): healthy -> no reconnect needed
        state.last_ws_mini_ticker_ms.store(now_ms - 3_000, Ordering::Relaxed);
        assert!(!state.should_reconnect_ws_on_resume(now_ms));
    }

    #[tokio::test]
    async fn test_issue_518_strategy_and_meme_mutations_atomic_on_disk_failure() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("atomic_518.sqlite3");
        let state = AppCoreState::open_at(&db_path).expect("open");

        let init_cfg = StrategyConfig {
            auto_enabled: true,
            ..StrategyConfig::default()
        };
        state
            .save_strategy_config_sync(init_cfg.clone())
            .await
            .expect("seed strategy");
        let seeded_epoch = state.strategy_epoch.load(Ordering::SeqCst);

        let meme_cfg = MemeSniperConfig {
            auto_scan_enabled: true,
            ..MemeSniperConfig::default()
        };
        state
            .save_meme_sniper_config_sync(meme_cfg.clone())
            .await
            .expect("seed meme");
        let seeded_meme_epoch = state.meme_epoch.load(Ordering::SeqCst);

        // Lock strategy & meme persistence (e.g. corrupt startup) and block SQLite writes via trigger
        state
            .strategy_persistence_locked
            .store(true, Ordering::SeqCst);
        state.meme_persistence_locked.store(true, Ordering::SeqCst);
        {
            let raw = rusqlite::Connection::open(&db_path).expect("raw");
            raw.execute_batch(
                "
                CREATE TRIGGER fail_strat_ins BEFORE INSERT ON strategy_state BEGIN SELECT RAISE(ABORT, 'disk full'); END;
                CREATE TRIGGER fail_strat_upd BEFORE UPDATE ON strategy_state BEGIN SELECT RAISE(ABORT, 'disk full'); END;
                CREATE TRIGGER fail_meme_ins BEFORE INSERT ON meme_sniper_state BEGIN SELECT RAISE(ABORT, 'disk full'); END;
                CREATE TRIGGER fail_meme_upd BEFORE UPDATE ON meme_sniper_state BEGIN SELECT RAISE(ABORT, 'disk full'); END;
                ",
            )
            .expect("create fail triggers");
        }

        // 1) reset_paper_portfolio_sync must NOT unlock strategy_persistence_locked or wipe memory on disk failure
        let reset_err = state
            .reset_paper_portfolio_sync(5000.0)
            .await
            .expect_err("reset must fail when SQLite write fails");
        assert!(reset_err.contains("disk full"));
        assert!(
            state.strategy_persistence_locked.load(Ordering::SeqCst),
            "strategy_persistence_locked must remain true when reset disk write fails"
        );
        assert!(state.strategy_config.read().await.auto_enabled);
        assert_eq!(state.strategy_epoch.load(Ordering::SeqCst), seeded_epoch);

        // 2) reset_paper_meme_portfolio_sync must NOT unlock meme_persistence_locked or wipe memory
        let meme_reset_err = state
            .reset_paper_meme_portfolio_sync(3000.0)
            .await
            .expect_err("meme reset must fail when SQLite write fails");
        assert!(meme_reset_err.contains("disk full"));
        assert!(state.meme_persistence_locked.load(Ordering::SeqCst));
        assert!(state.meme_sniper_config.read().await.auto_scan_enabled);
        assert_eq!(state.meme_epoch.load(Ordering::SeqCst), seeded_meme_epoch);

        // 3) save_strategy_config_sync & save_meme_sniper_config_sync when unlocked but disk fails
        state
            .strategy_persistence_locked
            .store(false, Ordering::SeqCst);
        state.meme_persistence_locked.store(false, Ordering::SeqCst);

        let mut next_strat = init_cfg.clone();
        next_strat.auto_enabled = false;
        next_strat.risk.initial_capital_usdt = 9999.0;
        let strat_err = state
            .save_strategy_config_sync(next_strat)
            .await
            .expect_err("save_strategy_config must fail on disk error");
        assert!(strat_err.contains("disk full"));
        assert!(
            state.strategy_config.read().await.auto_enabled,
            "in-memory strategy_config must not tear from disk on write failure"
        );

        let mut next_meme = meme_cfg.clone();
        next_meme.auto_scan_enabled = false;
        next_meme.min_score = 95;
        let meme_err = state
            .save_meme_sniper_config_sync(next_meme)
            .await
            .expect_err("save_meme_sniper_config must fail on disk error");
        assert!(meme_err.contains("disk full"));
        assert!(
            state.meme_sniper_config.read().await.auto_scan_enabled,
            "in-memory meme_sniper_config must not tear from disk on write failure"
        );

        // 4) apply_meme_scan_outcome with auto-snipe candidate must NOT mutate portfolio if disk write fails
        let mut snipe_cfg = state.meme_sniper_config.read().await.clone();
        snipe_cfg.auto_paper_snipe = true;
        {
            let mut w = state.meme_sniper_config.write().await;
            w.auto_paper_snipe = true;
        }
        let cand = GoldenDogCandidate {
            chain: "solana".into(),
            token_address: "So1Test51811111111111111111111111111111111".into(),
            pair_address: "Pair518".into(),
            symbol: "DOG518".into(),
            name: "Dog518".into(),
            price_usd: 0.01,
            liquidity_usd: 100_000.0,
            fdv_usd: 500_000.0,
            vol_h1_usd: 120_000.0,
            vol_h24_usd: 250_000.0,
            price_change_m5_pct: 5.0,
            price_change_h1_pct: 25.0,
            buys_m5: 30,
            sells_m5: 10,
            buys_h1: 200,
            sells_h1: 50,
            pair_age_hours: 2.0,
            score: 90,
            grade: "S".into(),
            reasons: vec!["ok".into()],
            audit: bcm_strategy::MemeSecurityAudit {
                provider: "RugCheck".into(),
                passed: true,
                ..Default::default()
            },
            dex_url: "https://dexscreener.com/solana/pair518".into(),
            scanned_at_ms: 1_700_000_000_000,
        };
        let scan_err = state
            .apply_meme_scan_outcome(
                &snipe_cfg,
                Ok(vec![cand]),
                HashMap::new(),
                1_700_000_000_000,
                None,
            )
            .await
            .expect_err("apply_meme_scan_outcome must fail when portfolio write fails");
        assert!(scan_err.contains("disk full"));
        assert!(
            state
                .meme_sniper_portfolio
                .read()
                .await
                .open_positions
                .is_empty(),
            "failed persist must leave meme_sniper_portfolio untouched"
        );

        // 5) Kill switch stops memory IMMEDIATELY even when disk write fails, and returns explicit error
        let ks_err = state
            .trigger_strategy_kill_switch_sync()
            .await
            .expect_err("kill switch reports persistence error");
        assert!(ks_err.contains("立即在内存中停止"));
        assert!(
            !state.strategy_config.read().await.auto_enabled,
            "kill switch MUST stop auto_enabled in memory even when disk write fails"
        );
    }

    #[tokio::test]
    async fn test_issue_518_newer_schema_corrupt_recovery_and_missing_master_key_warnings() {
        let dir = tempfile::tempdir().expect("tempdir");

        // 1) Corrupt DB quarantine emits startup warning
        let corrupt_db = dir.path().join("corrupt_518.sqlite3");
        std::fs::write(&corrupt_db, b"corrupt-bytes").expect("write corrupt");
        let corrupt_state = AppCoreState::open_at(&corrupt_db).expect("recover corrupt");
        let corrupt_warns = corrupt_state
            .get_runtime_profile_info()
            .startup_warnings
            .expect("corrupt recovery must surface startup warning");
        assert!(
            corrupt_warns.iter().any(|w| w.contains(".corrupt.")),
            "expected .corrupt. recovery hint, got: {corrupt_warns:?}"
        );
        drop(corrupt_state);

        // 2) Higher user_version locks writes and emits read-only warning
        let versioned_db = dir.path().join("newer_ver_518.sqlite3");
        {
            let seed = AppCoreState::open_at(&versioned_db).expect("seed");
            seed.save_secrets_batch_sync(&[
                ("wxpusher_app_token".into(), "AT_518".into()),
                ("wxpusher_uid".into(), "UID_518".into()),
            ])
            .expect("save batch secrets");
        }
        {
            let raw = rusqlite::Connection::open(&versioned_db).expect("raw");
            raw.execute_batch("PRAGMA user_version = 99;").expect("bump");
        }
        let newer_state = AppCoreState::open_at(&versioned_db).expect("open newer");
        assert!(newer_state.newer_schema_locked.load(Ordering::SeqCst));
        let write_err = newer_state
            .save_settings_sync(AppSettings::default())
            .expect_err("newer schema must block writes");
        assert!(write_err.contains("安全只读保护态"));
        let newer_warns = newer_state
            .get_runtime_profile_info()
            .startup_warnings
            .expect("newer schema warning");
        assert!(newer_warns.iter().any(|w| w.contains("安全只读保护态")));
        drop(newer_state);

        // 3) Missing .master.key with existing secrets emits migration guidance
        #[cfg(not(windows))]
        {
            {
                let raw = rusqlite::Connection::open(&versioned_db).expect("raw");
                raw.execute_batch(&format!(
                    "PRAGMA user_version = {};",
                    bcm_storage::CURRENT_SCHEMA_VERSION
                ))
                .expect("restore schema version");
            }
            std::fs::remove_file(versioned_db.with_extension("master.key"))
                .expect("delete master key");
            let migrated_state = AppCoreState::open_at(&versioned_db).expect("open missing key");
            let key_warns = migrated_state
                .get_runtime_profile_info()
                .startup_warnings
                .expect("missing master key with secrets must surface startup warning");
            assert!(
                key_warns.iter().any(|w| w.contains("bcm_v2.master.key")),
                "expected master key recovery hint, got: {key_warns:?}"
            );
        }
    }

    #[test]
    fn test_issue_518_save_secrets_batch_sync_validates_all_before_writing() {
        let state = AppCoreState::new_in_memory().expect("mem");
        let err = state
            .save_secrets_batch_sync(&[
                ("wxpusher_app_token".into(), "AT_valid_token".into()),
                ("wxpusher_uid".into(), "invalid uid with space".into()),
            ])
            .expect_err("invalid 2nd entry must reject whole batch");
        assert!(err.contains("空白字符"));
        let status = state.get_secret_status_sync().expect("status");
        assert!(
            !status.has_wxpusher_app_token,
            "1st secret must NOT be written when 2nd entry fails validation"
        );
    }

    #[tokio::test]
    async fn test_issue_518_kill_switch_not_overwritten_by_concurrent_save_config() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("ks_race_518.sqlite3");
        let state = std::sync::Arc::new(AppCoreState::open_at(&db_path).expect("open"));
        state
            .save_strategy_config_sync(StrategyConfig {
                auto_enabled: true,
                ..StrategyConfig::default()
            })
            .await
            .expect("seed");

        // Hold an exclusive SQLite IMMEDIATE transaction so save_strategy_config pauses during disk write
        let lock_conn = rusqlite::Connection::open(&db_path).expect("lock conn");
        lock_conn
            .execute_batch("BEGIN IMMEDIATE;")
            .expect("begin immediate");

        let state_save = state.clone();
        let save_handle = tokio::spawn(async move {
            state_save
                .save_strategy_config_sync(StrategyConfig {
                    auto_enabled: true,
                    ..StrategyConfig::default()
                })
                .await
        });

        // Deterministically wait until save_strategy_config holds strategy_op_lock
        for _ in 0..500 {
            if state.strategy_op_lock.try_lock().is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }

        // Now trigger Kill Switch while save_strategy_config is blocked on SQLite
        let state_ks = state.clone();
        let ks_handle = tokio::spawn(async move {
            state_ks.trigger_strategy_kill_switch_sync().await
        });

        // Wait until Kill Switch mutates memory & bumps strategy_epoch
        for _ in 0..500 {
            if state.paper_portfolio.read().await.kill_switch_triggered {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(state.paper_portfolio.read().await.kill_switch_triggered);

        // Release SQLite lock so save_strategy_config finishes write_strategy_snapshot_to_storage and checks entry_epoch
        lock_conn.execute_batch("COMMIT;").expect("commit lock");
        drop(lock_conn);

        let save_res = save_handle.await.expect("save join");
        let ks_res = ks_handle.await.expect("ks join");
        assert!(
            save_res.is_err(),
            "concurrent save must abort instead of overwriting Kill Switch"
        );
        ks_res.expect("kill switch must succeed");

        assert!(!state.strategy_config.read().await.auto_enabled);
        assert!(state.paper_portfolio.read().await.kill_switch_triggered);

        // Re-open from disk to prove persisted DB also kept Kill Switch state
        drop(state);
        let reopened = AppCoreState::open_at(&db_path).expect("reopen");
        assert!(!reopened.strategy_config.read().await.auto_enabled);
        assert!(reopened.paper_portfolio.read().await.kill_switch_triggered);
    }

    #[test]
    fn test_issue_550_startup_warnings_capped_at_32() {
        let state = AppCoreState::new_in_memory().expect("in-memory app state");
        for idx in 0..45 {
            state.record_startup_warning(format!("测试启动告警 #{idx}"));
        }
        let profile = state.get_runtime_profile_info();
        let warnings = profile.startup_warnings.unwrap_or_default();
        assert!(
            warnings.len() <= 32,
            "startup_warnings must stay capped at <= 32 entries, got {}",
            warnings.len()
        );
        assert!(
            warnings.iter().any(|w| w.contains("#44")),
            "most recent startup warning must be retained"
        );
    }

    #[tokio::test]
    async fn test_issue_550_prune_stale_market_prices_and_failed_bar_guard() {
        let state = AppCoreState::new_in_memory().expect("in-memory app state");
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let stale_inst = Instant::now() - Duration::from_secs(MARKET_CACHE_STALE_EVICT_SECS + 60);
        let fresh_inst = Instant::now();
        {
            let mut ticks = state.latest_ticks.write().await;
            let mut tick_recv = state.latest_tick_received_at.write().await;
            ticks.insert(
                "DELISTEDUSDT".into(),
                TickerTick {
                    symbol: "DELISTEDUSDT".into(),
                    last_price: 1.0,
                    open_price: 1.0,
                    high_price: 1.0,
                    low_price: 1.0,
                    quote_volume: 10.0,
                    event_time_ms: now_ms - 100_000_000,
                },
            );
            tick_recv.insert("DELISTEDUSDT".into(), stale_inst);
            ticks.insert(
                "BTCUSDT".into(),
                TickerTick {
                    symbol: "BTCUSDT".into(),
                    last_price: 95_000.0,
                    open_price: 94_000.0,
                    high_price: 96_000.0,
                    low_price: 93_000.0,
                    quote_volume: 1_000_000.0,
                    event_time_ms: now_ms,
                },
            );
            tick_recv.insert("BTCUSDT".into(), fresh_inst);
        }
        {
            let mut marks = state.latest_mark_prices.write().await;
            let mut mark_recv = state.latest_mark_price_received_at.write().await;
            marks.insert("DELISTEDUSDT".into(), (1.0, now_ms - 100_000_000));
            mark_recv.insert("DELISTEDUSDT".into(), stale_inst);
            marks.insert("BTCUSDT".into(), (95_010.0, now_ms));
            mark_recv.insert("BTCUSDT".into(), fresh_inst);
        }

        state
            .prune_stale_market_prices(Duration::from_secs(MARKET_CACHE_STALE_EVICT_SECS))
            .await;

        assert!(!state.latest_ticks.read().await.contains_key("DELISTEDUSDT"));
        assert!(!state.latest_tick_received_at.read().await.contains_key("DELISTEDUSDT"));
        assert!(state.latest_ticks.read().await.contains_key("BTCUSDT"));
        assert!(!state.latest_mark_prices.read().await.contains_key("DELISTEDUSDT"));
        assert!(!state.latest_mark_price_received_at.read().await.contains_key("DELISTEDUSDT"));
        assert!(state.latest_mark_prices.read().await.contains_key("BTCUSDT"));

        // Verify prune_testnet_failed_bar_guard removes removed symbols while keeping active & open positions
        {
            let mut guard = state.testnet_failed_bar_guard.write().await;
            guard.insert("BTCUSDT:entry".into(), 900_000);
            guard.insert("ETHUSDT:partial2r".into(), 900_000);
            guard.insert("REMOVEDUSDT:entry".into(), 900_000);
        }
        state
            .prune_testnet_failed_bar_guard(&["BTCUSDT".to_string()], &["ETHUSDT".to_string()])
            .await;
        let guard = state.testnet_failed_bar_guard.read().await;
        assert!(guard.contains_key("BTCUSDT:entry"));
        assert!(guard.contains_key("ETHUSDT:partial2r"));
        assert!(!guard.contains_key("REMOVEDUSDT:entry"));
        drop(guard);

        // Verify record_ticker_batch automatically triggers periodic stale eviction
        {
            let mut ticks = state.latest_ticks.write().await;
            let mut recv = state.latest_tick_received_at.write().await;
            ticks.insert(
                "STALEAUTOUSDT".into(),
                TickerTick {
                    symbol: "STALEAUTOUSDT".into(),
                    last_price: 2.0,
                    open_price: 2.0,
                    high_price: 2.0,
                    low_price: 2.0,
                    quote_volume: 10.0,
                    event_time_ms: now_ms - 100_000_000,
                },
            );
            recv.insert("STALEAUTOUSDT".into(), stale_inst);
        }
        state.last_tick_prune_ms.store(0, Ordering::Relaxed);
        state
            .record_ticker_batch(vec![TickerTick {
                symbol: "ETHUSDT".into(),
                last_price: 3_000.0,
                open_price: 2_950.0,
                high_price: 3_050.0,
                low_price: 2_900.0,
                quote_volume: 500_000.0,
                event_time_ms: now_ms,
            }])
            .await;
        assert!(!state.latest_ticks.read().await.contains_key("STALEAUTOUSDT"));
        assert!(state.latest_ticks.read().await.contains_key("ETHUSDT"));
    }

    #[test]
    fn test_issue_574_futures_status_emit_lock_prevents_stale_gen_overwrite() {
        let emit_lock = Mutex::new(());
        let gen_arc = AtomicU64::new(1);
        let (global_tx, _rx) = watch::channel(FuturesWsStatus::default());

        // Switching symbol/interval atomically bumps generation and replaces initial status under emit_lock
        let new_initial = FuturesWsStatus {
            symbol: "ETHUSDT".to_string(),
            interval: "15m".to_string(),
            connected: false,
            reconnecting: true,
            ..Default::default()
        };
        {
            let _guard = emit_lock.lock().expect("lock");
            gen_arc.store(2, Ordering::SeqCst);
            global_tx.send_replace(new_initial);
        }

        // Stale gen 1 status trying to publish after gen bump must be rejected
        let stale_status = FuturesWsStatus {
            symbol: "BTCUSDT".to_string(),
            interval: "1m".to_string(),
            connected: true,
            reconnecting: false,
            last_error: Some("stale error".to_string()),
            ..Default::default()
        };
        assert!(!try_publish_futures_ws_status_with_lock(
            &emit_lock,
            &gen_arc,
            1,
            &global_tx,
            stale_status,
            |_| unreachable!("stale generation must not invoke emit callback"),
        ));

        let current = global_tx.borrow().clone();
        assert_eq!(current.symbol, "ETHUSDT");
        assert_eq!(current.interval, "15m");
        assert!(current.reconnecting);
        assert!(current.last_error.is_none());
    }

    #[tokio::test]
    async fn test_issue_633_snapshot_mark_and_reference_prices_use_monotonic_instant() {
        let state = AppCoreState::new_in_memory().expect("in-memory state");
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;

        {
            let mut marks = state.latest_mark_prices.write().await;
            let mut mark_recv = state.latest_mark_price_received_at.write().await;
            // Fresh monotonic receive Instant, but wall-clock updated_ms shifted -120s (NTP forward jump)
            marks.insert("BTCUSDT".into(), (95_000.0, now_ms - 120_000));
            mark_recv.insert("BTCUSDT".into(), Instant::now());
            // Stale monotonic receive Instant (-120s), but wall-clock updated_ms shifted +300s (clock rollback)
            marks.insert("ETHUSDT".into(), (3_000.0, now_ms + 300_000));
            mark_recv.insert(
                "ETHUSDT".into(),
                Instant::now() - Duration::from_secs(120),
            );
        }
        {
            let mut ticks = state.latest_ticks.write().await;
            let mut tick_recv = state.latest_tick_received_at.write().await;
            ticks.insert(
                "SOLUSDT".into(),
                TickerTick {
                    symbol: "SOLUSDT".into(),
                    last_price: 180.0,
                    open_price: 175.0,
                    high_price: 185.0,
                    low_price: 170.0,
                    quote_volume: 1_000_000.0,
                    event_time_ms: now_ms + 300_000,
                },
            );
            tick_recv.insert(
                "SOLUSDT".into(),
                Instant::now() - Duration::from_secs(120),
            );
            ticks.insert(
                "DOGEUSDT".into(),
                TickerTick {
                    symbol: "DOGEUSDT".into(),
                    last_price: 0.35,
                    open_price: 0.32,
                    high_price: 0.36,
                    low_price: 0.31,
                    quote_volume: 500_000.0,
                    event_time_ms: now_ms - 120_000,
                },
            );
            tick_recv.insert("DOGEUSDT".into(), Instant::now());
        }

        let mark_snap = state.snapshot_mark_prices().await;
        assert_eq!(
            mark_snap.get("BTCUSDT"),
            Some(&95_000.0),
            "fresh monotonic Instant mark price must survive wall-clock forward jump"
        );
        assert!(
            !mark_snap.contains_key("ETHUSDT"),
            "stale monotonic Instant mark price must be excluded even under wall-clock rollback"
        );

        let ref_snap = state.snapshot_reference_prices().await;
        assert_eq!(ref_snap.get("BTCUSDT"), Some(&95_000.0));
        assert!(!ref_snap.contains_key("ETHUSDT"));
        assert_eq!(ref_snap.get("DOGEUSDT"), Some(&0.35));
        assert!(
            !ref_snap.contains_key("SOLUSDT"),
            "stale latest_ticks entry must be excluded from snapshot_reference_prices"
        );
    }

    #[tokio::test]
    async fn test_issue_576_custom_proxy_non_proxy_save_does_not_bump_network_epoch() {
        let state = AppCoreState::new_in_memory().expect("in-memory state");
        let custom_mode = ProxyMode::CustomProxy {
            url: "http://127.0.0.1:7890".into(),
        };
        let mut settings = state.get_settings_sync().expect("settings");
        settings.proxy_mode = custom_mode.clone();
        state
            .apply_and_save_settings_locked(settings.clone())
            .await
            .expect("save custom proxy");

        // Simulate missing last_system_proxy_sig while OS has a proxy signature (or clear sig)
        {
            let mut sig_w = state
                .last_system_proxy_sig
                .write()
                .unwrap_or_else(|p| p.into_inner());
            *sig_w = Some("http=127.0.0.1:9999".to_string());
        }
        let epoch_before = state.network_epoch();
        state.refresh_runtime_system_proxy_pools(custom_mode).await;
        assert_eq!(
            state.network_epoch(),
            epoch_before,
            "refresh_runtime_system_proxy_pools must be a no-op under CustomProxy so saving non-proxy settings never bumps network_epoch"
        );
    }

    #[tokio::test]
    async fn test_issue_600_priority_alerts_bypass_saturated_market_anomaly_queue_and_overflow_coalesces() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind hook");
        let addr = listener.local_addr().expect("addr");
        let delivered_titles = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let delivered_c = delivered_titles.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let d_titles = delivered_c.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let body_part = raw.split_once("\r\n\r\n").map(|x| x.1).unwrap_or("");
                    let is_priority = body_part.contains("PRIORITY_TRADER_600")
                        || body_part.contains("PRIORITY_PRULE_600");
                    if !is_priority {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                    d_titles.lock().unwrap().push(body_part.to_string());
                    let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 19\r\nConnection: close\r\n\r\n{\"code\":0,\"msg\":\"ok\"}";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory state"));
        state
            .save_secret_sync("feishu_webhook", &format!("http://{addr}/hook"))
            .expect("save webhook");
        let mut settings = state.get_settings_sync().expect("settings");
        settings.feishu_enabled = true;
        settings.text_cooldown_secs = Some(0);
        state.save_settings_sync(settings).expect("save settings");

        // Saturate all 64 normal queue slots + 8 execution slots with slow MarketAnomaly alerts
        for i in 0..70 {
            state.spawn_alert_dispatch(AlertEvent {
                id: format!("flood-{i}"),
                category: AlertCategory::MarketAnomaly,
                severity: AlertSeverity::Important,
                cooldown_key: format!("elf:COIN{i}USDT:rapid_move"),
                title: format!("FLOOD_{i}"),
                summary: "flood".into(),
                symbol: Some(format!("COIN{i}USDT")),
                timestamp_ms: 1_700_000_000_000 + i,
            });
        }

        // Dispatch high-priority TraderAction & PriceTargetHit while normal queue is 100% saturated
        let started = Instant::now();
        state.spawn_alert_dispatch(AlertEvent {
            id: "trader-pri-1".into(),
            category: AlertCategory::TraderAction,
            severity: AlertSeverity::Important,
            cooldown_key: "trader:abc:open".into(),
            title: "PRIORITY_TRADER_600".into(),
            summary: "关注带单员开多 BTCUSDT".into(),
            symbol: Some("BTCUSDT".into()),
            timestamp_ms: 1_700_000_001_000,
        });
        state.spawn_alert_dispatch(AlertEvent {
            id: "prule-pri-1".into(),
            category: AlertCategory::MarketAnomaly,
            severity: AlertSeverity::Important,
            cooldown_key: "prule:r600:1000".into(),
            title: "PRIORITY_PRULE_600".into(),
            summary: "到价预警触发".into(),
            symbol: Some("ETHUSDT".into()),
            timestamp_ms: 1_700_000_001_001,
        });

        // Both priority alerts must deliver promptly (< 220ms, before slow MarketAnomaly wave finishes)
        let mut got_both = false;
        while started.elapsed() < Duration::from_millis(220) {
            {
                let titles = delivered_titles.lock().unwrap();
                let has_trader = titles.iter().any(|b| b.contains("PRIORITY_TRADER_600"));
                let has_prule = titles.iter().any(|b| b.contains("PRIORITY_PRULE_600"));
                if has_trader && has_prule {
                    got_both = true;
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            got_both,
            "TraderAction & PriceTargetHit must NOT be dropped or blocked behind saturated MarketAnomaly queue"
        );

        // Overflowed MarketAnomaly events (>64) must emit an aggregated overflow summary instead of silent loss
        let wait_deadline = Instant::now() + Duration::from_secs(6);
        let mut saw_overflow_summary = false;
        while Instant::now() < wait_deadline {
            {
                let titles = delivered_titles.lock().unwrap();
                if titles.iter().any(|b| b.contains("告警队列拥堵聚合")) {
                    saw_overflow_summary = true;
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            saw_overflow_summary,
            "overflowed MarketAnomaly alerts must coalesce into an overflow summary alert instead of silent drop"
        );
        srv.abort();
    }

    #[tokio::test]
    async fn test_issue_600_overflow_summary_delivered_even_with_default_text_cooldown() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind hook");
        let addr = listener.local_addr().expect("addr");
        let delivered_titles = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let delivered_c = delivered_titles.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let d_titles = delivered_c.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let body_part = raw.split_once("\r\n\r\n").map(|x| x.1).unwrap_or("");
                    if !body_part.contains("告警队列拥堵聚合") {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                    d_titles.lock().unwrap().push(body_part.to_string());
                    let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 19\r\nConnection: close\r\n\r\n{\"code\":0,\"msg\":\"ok\"}";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory state"));
        state
            .save_secret_sync("feishu_webhook", &format!("http://{addr}/hook"))
            .expect("save webhook");
        let mut settings = state.get_settings_sync().expect("settings");
        settings.feishu_enabled = true;
        // Keep default text_cooldown_secs = Some(30)!
        assert_eq!(settings.effective_text_cooldown_secs(), 30);
        state.save_settings_sync(settings).expect("save settings");

        for i in 0..70 {
            state.spawn_alert_dispatch(AlertEvent {
                id: format!("def-flood-{i}"),
                category: AlertCategory::MarketAnomaly,
                severity: AlertSeverity::Important,
                cooldown_key: format!("elf:DEF{i}USDT:rapid_move"),
                title: format!("DEF_FLOOD_{i}"),
                summary: "flood".into(),
                symbol: Some(format!("DEF{i}USDT")),
                timestamp_ms: 1_700_000_000_000 + i,
            });
        }

        let wait_deadline = Instant::now() + Duration::from_secs(6);
        let mut saw_overflow_summary = false;
        while Instant::now() < wait_deadline {
            {
                let titles = delivered_titles.lock().unwrap();
                if titles.iter().any(|b| b.contains("告警队列拥堵聚合")) {
                    saw_overflow_summary = true;
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            saw_overflow_summary,
            "overflow summary must NOT be swallowed by TextBurstLimiter under default text_cooldown_secs=30"
        );
        srv.abort();
    }

    #[tokio::test]
    async fn test_issue606_paper_persistent_breaker_across_midnight_mode_switch_and_hydrate_liq_refresh() {
        let state = AppCoreState::new_in_memory().expect("in-memory");
        let day100_ms = 100_i64 * 86_400_000 + 3_600_000;
        let day101_ms = 101_i64 * 86_400_000 + 3_600_000;

        // 1) Paper mode with persistent system breaker on day 100
        {
            let mut paper = state.paper_portfolio.write().await;
            paper.last_day_bucket = 100;
            paper.trigger_persistent_circuit_breaker("系统持久异常锁: 测试恢复".into());
        }
        // Switch Paper -> BinanceTestnet on day 100
        state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::BinanceTestnet,
                ..Default::default()
            })
            .await
            .expect("paper -> testnet");
        // Cross UTC midnight in Testnet mode (rollover runs on Testnet)
        {
            let mut paper = state.paper_portfolio.write().await;
            let _ = paper.sync_testnet_account_with_info(
                bcm_strategy::TestnetBalanceInfo {
                    wallet_balance: 1_000.0,
                    available_balance: 1_000.0,
                    cross_un_pnl: Some(0.0),
                },
                &[],
                day101_ms,
            );
        }
        // Switch BinanceTestnet -> Paper on day 101: Paper's persistent_breaker_lock must survive!
        state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::Paper,
                ..Default::default()
            })
            .await
            .expect("testnet -> paper");
        {
            let paper = state.paper_portfolio.read().await;
            assert!(
                paper.has_persistent_breaker_lock(),
                "Paper persistent_breaker_lock must survive Paper -> Testnet -> Paper across UTC midnight"
            );
            assert!(
                paper.circuit_breaker_reason.is_some(),
                "Paper persistent circuit_breaker_reason must remain active after switching back across midnight"
            );
        }

        // 2) Startup hydrate_strategy_state must refresh stale cross-margin liquidation prices
        let storage = state.active_storage();
        let mut legacy_port = PaperPortfolio::new(1_000.0, day100_ms);
        legacy_port.available_margin_usdt = 500.0;
        legacy_port.open_positions.push(bcm_strategy::AutoPosition {
            symbol: "BTCUSDT".into(),
            side: bcm_core::PositionSideLabel::Long,
            qty: 0.1,
            entry_price: 50_000.0,
            mark_price: 50_000.0,
            initial_stop: 49_000.0,
            stop_price: 49_000.0,
            liquidation_price: 999_999.0, // corrupted/stale legacy liq price
            leverage: 10,
            margin_used_usdt: 500.0,
            ..Default::default()
        });
        let cfg_json = serde_json::to_string(&StrategyConfig::default()).expect("cfg");
        let port_json = serde_json::to_string(&legacy_port).expect("port");
        storage
            .save_strategy_state(&cfg_json, &port_json)
            .expect("save legacy state");
        let (_c, hydrated_p, locked, _warn) = AppCoreState::hydrate_strategy_state(&storage, day100_ms);
        assert!(!locked);
        assert!(
            hydrated_p.open_positions[0].liquidation_price < 50_000.0,
            "hydrate_strategy_state must refresh stale cross-margin liquidation_price, got {}",
            hydrated_p.open_positions[0].liquidation_price
        );
    }

    #[tokio::test]
    async fn test_issue_547_coinglass_key_cache_avoids_repeat_decrypt_and_invalidates_on_save() {
        use bcm_storage::{SecretCipher, Storage, StorageError};
        use std::sync::atomic::AtomicUsize;

        struct CountingCipher(Arc<AtomicUsize>);
        impl SecretCipher for CountingCipher {
            fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, StorageError> {
                Ok(plaintext.to_vec())
            }
            fn open(&self, ciphertext: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>, StorageError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(zeroize::Zeroizing::new(ciphertext.to_vec()))
            }
        }

        let open_calls = Arc::new(AtomicUsize::new(0));
        let storage = Arc::new(
            Storage::open_in_memory(Arc::new(CountingCipher(open_calls.clone())))
                .expect("in-memory"),
        );
        let state = AppCoreState::from_storage(storage).expect("from_storage");
        state
            .save_secret_sync("coinglass_api_key", "cg_initial_123456")
            .expect("save key");
        open_calls.store(0, Ordering::SeqCst);

        // First call loads from storage (1 decrypt); subsequent calls hit cache (0 decrypts)
        let (k1, e1) = state.load_coinglass_api_key_cached().await;
        assert_eq!(k1.as_deref().map(String::as_str), Some("cg_initial_123456"));
        assert!(e1.is_none());
        assert_eq!(open_calls.load(Ordering::SeqCst), 1);

        let (k2, _) = state.load_coinglass_api_key_cached().await;
        let (k3, _) = state.load_coinglass_api_key_cached().await;
        assert_eq!(k2.as_deref().map(String::as_str), Some("cg_initial_123456"));
        assert_eq!(k3.as_deref().map(String::as_str), Some("cg_initial_123456"));
        assert_eq!(open_calls.load(Ordering::SeqCst), 1);

        // Updating via save_secret_sync invalidates cache
        state
            .save_secret_sync("coinglass_api_key", "cg_updated_999999")
            .expect("update key");
        let (k4, _) = state.load_coinglass_api_key_cached().await;
        assert_eq!(k4.as_deref().map(String::as_str), Some("cg_updated_999999"));
        assert_eq!(open_calls.load(Ordering::SeqCst), 2);

        // Clearing via save_secrets_batch_sync invalidates cache and caches Unset
        state
            .save_secrets_batch_sync(&[("coinglass_api_key".into(), "".into())])
            .expect("clear key");
        let (k5, _) = state.load_coinglass_api_key_cached().await;
        assert!(k5.is_none());
    }

    #[tokio::test]
    async fn test_issue_628_trusted_media_cache_singleflight_lru_and_network_epoch_invalidation() {
        use std::sync::atomic::AtomicUsize;

        let storage = Arc::new(
            Storage::open_in_memory(platform_cipher_in_memory().expect("cipher")).expect("mem"),
        );
        let state = Arc::new(AppCoreState::from_storage(storage).expect("from_storage"));

        // 1) Rejects untrusted domain without invoking fetcher
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_untrusted = calls.clone();
        let err = state
            .fetch_trusted_media_image_with_fetcher("https://evil.example/a.png", |_| async move {
                calls_untrusted.fetch_add(1, Ordering::SeqCst);
                Ok(("image/png".to_string(), vec![1, 2, 3]))
            })
            .await
            .expect_err("untrusted host must fail");
        assert!(err.contains("白名单"));
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        // 2) Single-flight deduplicates concurrent fetches for the same URL
        let barrier = Arc::new(tokio::sync::Notify::new());
        let fetch_count = Arc::new(AtomicUsize::new(0));
        let b1 = barrier.clone();
        let fc1 = fetch_count.clone();
        let st1 = state.clone();
        let fut1 = tokio::spawn(async move {
            st1.fetch_trusted_media_image_with_fetcher(
                "https://public.bnbstatic.com/avatar/1.png",
                |_| async move {
                    fc1.fetch_add(1, Ordering::SeqCst);
                    b1.notified().await;
                    Ok(("image/png".to_string(), vec![0x89, b'P', b'N', b'G']))
                },
            )
            .await
        });
        tokio::task::yield_now().await;
        let fc2 = fetch_count.clone();
        let st2 = state.clone();
        let fut2 = tokio::spawn(async move {
            st2.fetch_trusted_media_image_with_fetcher(
                "https://public.bnbstatic.com/avatar/1.png",
                |_| async move {
                    fc2.fetch_add(1, Ordering::SeqCst);
                    Ok(("image/png".to_string(), vec![0x89, b'P', b'N', b'G']))
                },
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        barrier.notify_waiters();
        let r1 = fut1.await.expect("join1").expect("r1");
        let r2 = fut2.await.expect("join2").expect("r2");
        assert_eq!(r1, "data:image/png;base64,iVBORw==");
        assert_eq!(r2, r1);
        assert_eq!(fetch_count.load(Ordering::SeqCst), 1);

        // 3) Switching proxy / bumping network_epoch invalidates cached media
        state.bump_network_epoch_and_clear_caches().await;
        assert_eq!(state.media_image_cache.lock().await.len(), 0);
        let fc3 = fetch_count.clone();
        let r3 = state
            .fetch_trusted_media_image_with_fetcher(
                "https://public.bnbstatic.com/avatar/1.png",
                |_| async move {
                    fc3.fetch_add(1, Ordering::SeqCst);
                    Ok(("image/jpeg".to_string(), vec![0xFF, 0xD8, 0xFF, 0xE0]))
                },
            )
            .await
            .expect("refetch after epoch bump");
        assert!(r3.starts_with("data:image/jpeg;base64,"));
        assert_eq!(fetch_count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn test_issue_607_trailing_stop_micro_tick_persists_and_mtm_error_is_sanitized() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("meme_607.sqlite3");
        let state = AppCoreState::open_at(&db_path).expect("open");

        let mut cand = bcm_strategy::sample_sandbox_candidates(1_750_000_000_000)[0].clone();
        cand.price_usd = 1.0;
        cand.audit.buy_tax_pct = 0.0;
        cand.audit.sell_tax_pct = 0.0;
        {
            let mut port = state.meme_sniper_portfolio.write().await;
            let mut pos = port
                .snipe_buy(&cand, &bcm_strategy::MemeSniperConfig::default(), 1_750_000_000_000)
                .expect("snipe");
            // Simulate already doubled principal out and peak just below 2.5x (`2.49995`),
            // so a tiny <= 0.01% uptick (`2.5001`, within 1e-4 price tolerance) crosses 2.5x trailing stop!
            pos.doubled_principal_out = true;
            pos.entry_price_usd = 1.0;
            pos.current_price_usd = 2.49995;
            pos.peak_price_usd = 2.49995;
            pos.stop_loss_price_usd = 1.05;
            port.open_positions = vec![pos];
            state
                .write_meme_snapshot_to_storage(&bcm_strategy::MemeSniperConfig::default(), &port)
                .await
                .expect("seed");
        }

        let mut pm = HashMap::new();
        pm.insert(
            bcm_strategy::chain_address_key(&cand.chain, &cand.token_address),
            2.5001,
        );
        let dirty = state
            .apply_meme_mtm_only_outcome(pm, 1_750_000_030_000, None)
            .await
            .expect("mtm");
        assert!(
            dirty,
            "crossing 2.5x trailing stop on <=0.01% micro tick must mark dirty=true and persist stop_loss_price_usd"
        );
        drop(state);

        let reopened = AppCoreState::open_at(&db_path).expect("reopen");
        let dash = reopened.get_meme_radar_dashboard_state().await;
        assert!(
            dash.portfolio.open_positions[0].stop_loss_price_usd > 1.70,
            "updated 2.5x trailing stop_loss_price_usd must persist to SQLite, got {}",
            dash.portfolio.open_positions[0].stop_loss_price_usd
        );
    }

    #[tokio::test]
    async fn test_issue_640_commands_reject_invalid_sound_mode_square_bounds_and_delete_ids() {
        let state = AppCoreState::new_in_memory().expect("mem");
        let bad_sound = AppSettings {
            alert_sound_mode: Some("invalid_huge_mode".repeat(50)),
            ..AppSettings::default()
        };
        assert!(
            state.save_settings_sync(bad_sound).is_err(),
            "save_settings_sync must reject non-allowlisted alert_sound_mode"
        );

        let valid_sound = AppSettings {
            alert_sound_mode: Some("urgent_alarm".into()),
            ..AppSettings::default()
        };
        assert!(state.save_settings_sync(valid_sound).is_ok());

        assert!(state.delete_price_alert_rule_sync("").is_err());
        assert!(state.delete_price_alert_rule_sync(&"x".repeat(200)).is_err());
        assert!(state.remove_watched_trader_sync("   ").is_err());
        assert!(state.remove_watched_trader_sync(&"1".repeat(200)).is_err());

        let client = state.square_client().await;
        assert!(
            state
                .get_or_fetch_square_feed_with_client(
                    &client,
                    &SquareFeedQuery {
                        tab: SquareFeedTab::Discover,
                        page_index: 1,
                        page_size: 20,
                        coin: Some("BAD!@#COIN".into()),
                    },
                    60_000,
                )
                .await
                .is_err(),
            "get_or_fetch_square_feed must reject invalid non-empty coin filter"
        );
    }

    #[test]
    fn test_issue_415_degraded_keyring_warning_and_backend_name_propagation() {
        let storage = Arc::new(
            Storage::open_in_memory(bcm_storage::platform_cipher_in_memory().expect("cipher"))
                .expect("mem"),
        );
        let status = bcm_storage::MasterKeyStatus {
            created_new_key: false,
            quarantined_corrupt_key: false,
            migrated_from_keyfile: false,
            degraded_to_keyfile: true,
            backend_name: bcm_storage::DEGRADED_KEYFILE_BACKEND_NAME.to_string(),
        };
        let state = AppCoreState::from_storage_with_recovery(storage, status).expect("state");
        let sec = state.get_secret_status_sync().expect("secret status");
        assert_eq!(
            sec.secret_storage_backend,
            bcm_storage::DEGRADED_KEYFILE_BACKEND_NAME
        );
        let warns = state
            .get_runtime_profile_info()
            .startup_warnings
            .expect("degraded keyring must emit startup warning");
        assert!(
            warns.iter().any(|w| w.contains("系统凭据库") && w.contains("降级")),
            "expected degraded keyring warning, got: {warns:?}"
        );
    }

    #[test]
    fn test_sync_writes_do_not_hold_cache_rwlock_across_sqlite_io() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("rwlock_contend.sqlite3");
        let state = Arc::new(AppCoreState::open_at(&db_path).expect("open"));

        // Hold an EXCLUSIVE SQLite lock so every sync write blocks inside SQLite busy_timeout
        let lock_conn = rusqlite::Connection::open(&db_path).expect("lock conn");
        lock_conn
            .execute_batch("BEGIN EXCLUSIVE;")
            .expect("acquire exclusive lock");

        let st_settings = state.clone();
        let h_settings = std::thread::spawn(move || {
            let _ = st_settings.save_settings_sync(AppSettings::default());
        });

        let st_anom = state.clone();
        let h_anom = std::thread::spawn(move || {
            let _ = st_anom.save_anomaly_config_sync(&AnomalyRuleConfig::default());
        });

        let st_trader = state.clone();
        let h_trader = std::thread::spawn(move || {
            let _ = st_trader.upsert_watched_trader_sync(&WatchedTraderRecord {
                portfolio_id: "123456".into(),
                nickname: "TestTrader".into(),
                avatar_url: None,
                tier: bcm_core::WatchTier::VipSubSecond,
                alerts_enabled: true,
                phone_call_enabled: false,
                added_at_ms: 1_700_000_000_000,
            });
        });

        std::thread::sleep(std::time::Duration::from_millis(120));

        assert!(
            state.settings_cache.try_read().is_ok(),
            "settings_cache write lock must NOT be held across SQLite I/O"
        );
        assert!(
            state.anomaly_config_cache.try_read().is_ok(),
            "anomaly_config_cache write lock must NOT be held across SQLite I/O"
        );
        assert!(
            state.watched_traders_cache.try_read().is_ok(),
            "watched_traders_cache write lock must NOT be held across SQLite I/O"
        );

        let _ = lock_conn.execute_batch("ROLLBACK;");
        let _ = h_settings.join();
        let _ = h_anom.join();
        let _ = h_trader.join();
    }

    #[tokio::test]
    async fn test_issue_358_backup_import_reloads_state_and_diagnostic_report_redacts() {
        let src_dir = tempfile::tempdir().expect("src");
        let dst_dir = tempfile::tempdir().expect("dst");
        let src_storage = Arc::new(
            Storage::open(
                &src_dir.path().join("src.sqlite3"),
                platform_cipher_in_memory().expect("cipher"),
            )
            .expect("open src"),
        );
        let dst_storage = Arc::new(
            Storage::open(
                &dst_dir.path().join("dst.sqlite3"),
                platform_cipher_in_memory().expect("cipher"),
            )
            .expect("open dst"),
        );

        let src_settings = AppSettings {
            proxy_mode: ProxyMode::CustomProxy {
                url: "http://alice:supersecret@127.0.0.1:7890".to_string(),
            },
            tts_enabled: false,
            ..Default::default()
        };
        src_storage
            .save_settings(&src_settings)
            .expect("save src settings");
        src_storage
            .set_secret("coinglass_api_key", "cg_secret_99999")
            .expect("save cg");

        let exported = src_storage
            .export_backup(
                "0.5.37",
                &BackupExportOptions {
                    passphrase: Some("backup-pass-358".to_string()),
                    ..Default::default()
                },
            )
            .expect("export backup");

        let dst_state = AppCoreState::from_storage(dst_storage).expect("dst state");
        let (import_res, emitted, _) = dst_state
            .import_config_backup_and_reload(
                &exported.content,
                Some("backup-pass-358"),
                BackupImportMode::Replace,
            )
            .await
            .expect("import and reload");
        assert_eq!(import_res.imported_secrets_count, 2);
        assert!(!emitted.tts_enabled);
        let loaded_after = dst_state.get_settings_sync().expect("settings");
        assert!(!loaded_after.tts_enabled);
        assert_eq!(
            loaded_after.proxy_mode,
            ProxyMode::CustomProxy {
                url: "http://alice:supersecret@127.0.0.1:7890".to_string()
            }
        );

        let log_dir = dst_dir.path().join("logs");
        let logger = bcm_storage::init_rolling_logger(&log_dir).expect("init logger");
        logger.write(
            LogLevel::Error,
            "test",
            concat!("failed at /", "Users/alice/private.db token=cg_secret_99999"),
        );

        let report = dst_state
            .build_diagnostic_report_for_version("0.5.37")
            .await
            .expect("diagnostic report");
        assert!(report.markdown_text.contains("v0.5.37"));
        assert!(!report.markdown_text.contains("supersecret"));
        assert!(!report.markdown_text.contains("cg_secret_99999"));
        assert!(!report.markdown_text.contains("alice"));
        assert!(report.recent_logs_count >= 1);

        // Reject SSRF/disallowed secret key in backup before touching SQLite
        let bad_dir = tempfile::tempdir().expect("bad");
        let bad_storage = Arc::new(
            Storage::open(
                &bad_dir.path().join("bad.sqlite3"),
                platform_cipher_in_memory().expect("cipher"),
            )
            .expect("open bad"),
        );
        bad_storage
            .set_secret("feishu_webhook", "http://169.254.169.254/latest/meta-data")
            .expect("seed bad webhook");
        let bad_export = bad_storage
            .export_backup(
                "0.5.37",
                &BackupExportOptions {
                    passphrase: Some("bad-pass".to_string()),
                    ..Default::default()
                },
            )
            .expect("export bad");
        let err = dst_state
            .import_config_backup_and_reload(
                &bad_export.content,
                Some("bad-pass"),
                BackupImportMode::Replace,
            )
            .await
            .expect_err("non-HTTPS metadata SSRF webhook in backup must be rejected before commit");
        assert!(err.contains("https://") || err.contains("飞书"));
        // Destination secret must remain intact
        assert_eq!(
            dst_state
                .active_storage()
                .get_secret("coinglass_api_key")
                .expect("get")
                .unwrap()
                .as_str(),
            "cg_secret_99999"
        );
    }

    #[tokio::test]
    async fn test_issue_636_alert_sqlite_persists_before_slow_webhook_and_on_saturation() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind hook");
        let addr = listener.local_addr().expect("addr");
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    let resp = "HTTP/1.1 200 OK\r\nContent-Length: 19\r\nConnection: close\r\n\r\n{\"code\":0,\"msg\":\"ok\"}";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state = Arc::new(AppCoreState::new_in_memory().expect("in-memory state"));
        state
            .save_secret_sync("feishu_webhook", &format!("http://{addr}/hook"))
            .expect("save webhook");
        let mut settings = state.get_settings_sync().expect("settings");
        settings.feishu_enabled = true;
        settings.text_cooldown_secs = Some(0);
        state.save_settings_sync(settings).expect("save settings");

        // Enqueue 72 alerts (> 64 queue cap) while webhooks take 3s each
        for i in 0..72 {
            state.spawn_alert_dispatch(AlertEvent {
                id: format!("slow-hook-{i}"),
                category: AlertCategory::MarketAnomaly,
                severity: AlertSeverity::Important,
                cooldown_key: format!("elf:SLOW{i}USDT:rapid_move"),
                title: format!("SLOW_{i}"),
                summary: "extreme dump".into(),
                symbol: Some(format!("SLOW{i}USDT")),
                timestamp_ms: 1_700_000_000_000 + i,
            });
        }

        // Wait up to 600ms (well before the 3s webhook completes!) and check local SQLite history
        let deadline = Instant::now() + Duration::from_millis(600);
        let mut persisted_count = 0usize;
        while Instant::now() < deadline {
            let alerts = state.list_alerts_sync(200).expect("list alerts");
            persisted_count = alerts
                .iter()
                .filter(|a| a.event.id.starts_with("slow-hook-"))
                .count();
            if persisted_count == 72 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(
            persisted_count, 72,
            "all 72 alerts (including overflowed >64 and those waiting on 3s webhooks) must be persisted to SQLite immediately"
        );
        assert_eq!(
            state.alert_dispatch_dropped_count.load(Ordering::Relaxed),
            8,
            "overflowed 8 outbound alerts (>64) must increment alert_dispatch_dropped_count"
        );
        srv.abort();
    }

    #[test]
    fn test_issue_627_updater_bidirectional_download_fallback_under_direct_first_auto() {
        assert_eq!(
            plan_download_fallback_strategy(
                &ProxyMode::DirectFirstAuto,
                &UpdaterProxyStrategy::Direct,
                true,
                true,
            ),
            Some(UpdaterProxyStrategy::System)
        );
        assert_eq!(
            plan_download_fallback_strategy(
                &ProxyMode::DirectFirstAuto,
                &UpdaterProxyStrategy::System,
                true,
                true,
            ),
            Some(UpdaterProxyStrategy::Direct),
            "DirectFirstAuto must support System -> Direct download fallback when proxy drops mid-download"
        );
        assert_eq!(
            plan_download_fallback_strategy(
                &ProxyMode::SystemProxy,
                &UpdaterProxyStrategy::System,
                true,
                true,
            ),
            None,
            "SystemProxy must NEVER fall back to Direct during download"
        );
        assert_eq!(
            plan_download_fallback_strategy(
                &ProxyMode::DirectFirstAuto,
                &UpdaterProxyStrategy::System,
                true,
                false,
            ),
            None
        );
    }

    #[tokio::test]
    async fn test_issue_639_kill_switch_cross_http_reset_does_not_corrupt_new_portfolio() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("ks_http_race_639.sqlite3");
        let state = std::sync::Arc::new(AppCoreState::open_at(&db_path).expect("open"));
        state
            .active_storage()
            .set_secret("binance_testnet_api_key", "tn_key_639")
            .expect("set key");
        state
            .active_storage()
            .set_secret("binance_testnet_api_secret", "tn_sec_639")
            .expect("set sec");
        state
            .save_strategy_config_sync(StrategyConfig {
                mode: ExecutionMode::BinanceTestnet,
                auto_enabled: false,
                symbols: vec!["BTCUSDT".into()],
                ..StrategyConfig::default()
            })
            .await
            .expect("seed cfg");

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let tn_url = format!("http://{addr}");

        let http_entered = std::sync::Arc::new(tokio::sync::Notify::new());
        let release_http = std::sync::Arc::new(tokio::sync::Notify::new());
        let released = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let entered_srv = http_entered.clone();
        let release_srv = release_http.clone();
        let released_srv = released.clone();

        let srv = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            while let Ok((mut s, _)) = listener.accept().await {
                let entered = entered_srv.clone();
                let release = release_srv.clone();
                let is_released = released_srv.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("").to_string();
                    let (status, body) = if line.contains("/fapi/v1/time") {
                        let now_ms = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_millis() as i64)
                            .unwrap_or(1_796_450_000_000);
                        ("200 OK", format!(r#"{{"serverTime":{now_ms}}}"#))
                    } else {
                        if !is_released.load(std::sync::atomic::Ordering::SeqCst) {
                            entered.notify_one();
                            while !is_released.load(std::sync::atomic::Ordering::SeqCst) {
                                release.notified().await;
                            }
                        }
                        (
                            "500 Internal Server Error",
                            r#"{"code":-1000,"msg":"mock timeout"}"#.to_string(),
                        )
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let state_ks = state.clone();
        let tn_url_ks = tn_url.clone();
        let ks_handle = tokio::spawn(async move {
            state_ks
                .trigger_strategy_kill_switch_with_testnet_url(Some(&tn_url_ks))
                .await
        });

        tokio::time::timeout(Duration::from_secs(3), http_entered.notified())
            .await
            .expect("kill switch must reach Testnet HTTP");

        state
            .reset_paper_portfolio_sync(5_000.0)
            .await
            .expect("concurrent reset_paper_portfolio must succeed during Kill Switch HTTP");

        released.store(true, std::sync::atomic::Ordering::SeqCst);
        release_http.notify_waiters();
        let _ = tokio::time::timeout(Duration::from_secs(3), ks_handle)
            .await
            .expect("kill switch join");
        srv.abort();

        let paper = state.paper_portfolio.read().await;
        assert!(
            (paper.initial_capital_usdt - 5_000.0).abs() < 1e-6,
            "new reset portfolio capital must remain 5000.0, got {}",
            paper.initial_capital_usdt
        );
        assert!(
            !paper.kill_switch_triggered,
            "stale Kill Switch must NOT re-trigger kill_switch_triggered on new portfolio"
        );
        assert!(
            paper.circuit_breaker_reason.is_none(),
            "stale Kill Switch HTTP error must NOT inject circuit_breaker_reason into new portfolio: {:?}",
            paper.circuit_breaker_reason
        );
        drop(paper);

        drop(state);
        let reopened = AppCoreState::open_at(&db_path).expect("reopen");
        let reopened_paper = reopened.paper_portfolio.read().await;
        assert!((reopened_paper.initial_capital_usdt - 5_000.0).abs() < 1e-6);
        assert!(!reopened_paper.kill_switch_triggered);
        assert!(reopened_paper.circuit_breaker_reason.is_none());
    }

    #[tokio::test]
    async fn test_issue_639_remove_watched_trader_and_purge_clears_inflight_snapshot_and_db() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("unwatch_purge_639.sqlite3");
        let state = std::sync::Arc::new(AppCoreState::open_at(&db_path).expect("open"));
        let pid = "p_unwatch_639";
        state
            .upsert_watched_trader_sync(&WatchedTraderRecord {
                portfolio_id: pid.into(),
                nickname: "并发删除测试员".into(),
                avatar_url: None,
                tier: bcm_core::WatchTier::StandardSilent,
                alerts_enabled: false,
                phone_call_enabled: false,
                added_at_ms: 1_796_450_000_000,
            })
            .expect("seed trader");
        let snap = TraderFullSnapshot {
            portfolio_id: pid.into(),
            nickname: "并发删除测试员".into(),
            avatar_url: None,
            status: bcm_core::PortfolioStatus::Active,
            position_show: true,
            time_range: "30D".into(),
            current_copy_count: 1,
            max_copy_count: 100,
            total_copy_count: 1,
            close_lead_count: 0,
            aum_usdt: 10_000.0,
            copy_aum_usdt: 5_000.0,
            margin_balance_usdt: 1_000.0,
            copier_pnl_usdt: 0.0,
            profit_sharing_rate: 10.0,
            min_copy_usdt: 10.0,
            roi_30d: 10.0,
            pnl_30d: 100.0,
            mdd_30d: 2.0,
            win_rate_30d: 55.0,
            sharp_ratio: None,
            win_orders: 1,
            total_orders: 2,
            tags: vec![],
            roi_curve: vec![],
            coin_preferences: vec![],
            leverage_summary: bcm_core::compute_three_tier_leverage(1_000.0, &[]),
            positions: vec![],
            timeline: vec![],
            recent_orders: vec![],
            position_history: vec![],
            fetched_at_ms: 10_000,
            positions_fetched_at_ms: Some(10_000),
        };

        // Hold per-trader inflight lock to simulate an active snapshot fetch/poll in progress.
        let pid_lock = acquire_inflight_lock(&state.trader_snapshot_inflight, pid.to_string()).await;
        let guard = pid_lock.lock().await;
        let state_remove = state.clone();
        let remove_handle =
            tokio::spawn(async move { state_remove.remove_watched_trader_and_purge(pid).await });

        // Simulate in-flight snapshot write completing just before releasing lock
        state.save_trader_snapshot_if_not_stale(&snap).await;
        drop(guard);

        let remaining = remove_handle
            .await
            .expect("join remove")
            .expect("remove succeeds");
        assert!(remaining.is_empty());
        assert!(
            state
                .active_storage()
                .load_trader_snapshot_json(pid)
                .expect("load db")
                .is_none(),
            "removed trader must leave zero rows in trader_snapshots"
        );
        assert!(
            state.latest_trader_snapshots.read().await.get(pid).is_none(),
            "removed trader must leave zero entries in latest_trader_snapshots"
        );
        assert!(
            state
                .trader_snapshot_cache
                .read()
                .await
                .iter()
                .all(|((p, _), _)| p != pid),
            "removed trader must leave zero entries in trader_snapshot_cache"
        );
    }
}
