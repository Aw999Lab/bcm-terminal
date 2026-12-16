pub mod backup;
pub mod dpapi;
pub mod logger;

pub use backup::{
    BackupExportOptions, BackupExportResult, BackupImportMode, BackupImportResult,
    BackupLocalPrefs, BackupPreviewResult, BackupSummary,
};
pub use dpapi::{
    platform_cipher_for_db, platform_cipher_for_db_with_status, platform_cipher_in_memory,
    register_android_keystore_bridge, secret_storage_backend_name, AndroidKeystoreBridge,
    DpapiCipher, LocalKeyAeadCipher, LocalKeyAeadInit, MasterKeyStatus,
    DEGRADED_KEYFILE_BACKEND_NAME,
};
pub use logger::{
    global_logger, init_rolling_logger, install_panic_hook, log_event, read_recent_app_logs,
    redact_log_message, LogLevel, RollingFileLogger, MAX_LOG_FILES, MAX_LOG_FILE_BYTES,
};

use bcm_anomaly::{AnomalyRuleConfig, ElfAnomalyItem, PriceAlertRule};
use bcm_core::{
    redact_url_userinfo, sanitize_trusted_media_url_opt, url_has_redacted_userinfo, AlertEvent,
    AppSettings, ProxyMode, WatchTier,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock as StdRwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;
#[cfg(feature = "ts-export")]
use ts_rs::TS;
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StorageError {
    #[error("sqlite operation failed: {0}")]
    Sqlite(String),
    #[error("json serialization failed: {0}")]
    Json(String),
    #[error("failed to encrypt secret")]
    SecretEncryptFailed,
    #[error("failed to decrypt stored secret")]
    SecretDecryptFailed,
    #[error("database schema version (v{0}) is newer than current client; write rejected in read-only protection mode")]
    NewerSchemaReadOnly(i64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomProxySecretIssue {
    DecryptFailed(String),
    MissingSecret,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedSettings {
    pub settings: AppSettings,
    pub custom_proxy_secret_issue: Option<CustomProxySecretIssue>,
}

pub trait SecretCipher: Send + Sync {
    fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, StorageError>;
    fn open(&self, ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>, StorageError>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct StoredAlertRecord {
    pub event: AlertEvent,
    pub delivered_channels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct WatchedTraderRecord {
    pub portfolio_id: String,
    pub nickname: String,
    pub avatar_url: Option<String>,
    pub tier: WatchTier,
    pub alerts_enabled: bool,
    pub phone_call_enabled: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub added_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct WatchedSquareCreatorRecord {
    pub author_id: String,
    pub username: String,
    pub author_name: String,
    pub avatar_url: Option<String>,
    pub alerts_enabled: bool,
    pub phone_call_enabled: bool,
    pub last_seen_post_id: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub last_seen_post_ts: Option<i64>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub added_at_ms: i64,
}

pub const CURRENT_SCHEMA_VERSION: i64 = 2;

pub struct Storage {
    checkpoint_gate: StdRwLock<()>,
    conn: Mutex<Connection>,
    cipher: Arc<dyn SecretCipher>,
    db_read_ops: AtomicU64,
    db_write_ops: AtomicU64,
    newer_schema_version: Option<i64>,
    recovered_from_corrupt_db: bool,
}

struct StorageConnGuard<'a> {
    _gate: std::sync::RwLockReadGuard<'a, ()>,
    conn: std::sync::MutexGuard<'a, Connection>,
}

impl std::ops::Deref for StorageConnGuard<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        &self.conn
    }
}

impl std::ops::DerefMut for StorageConnGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.conn
    }
}

fn try_enable_incremental_auto_vacuum(conn: &Connection) {
    let av_mode: i64 = conn
        .query_row("PRAGMA auto_vacuum;", [], |r| r.get(0))
        .unwrap_or(0);
    if av_mode != 2 {
        if let Err(e) = conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL; VACUUM;") {
            eprintln!(
                "[bcm-storage] warning: failed to enable incremental auto_vacuum via VACUUM ({e}); continuing with existing database"
            );
        }
    }
}

const SQLITE_BUSY_TIMEOUT_MS: u64 = 5000;
const OPEN_TOTAL_BUSY_BUDGET_MS: u64 = 5500;
const OPEN_PER_ATTEMPT_BUSY_CAP_MS: u64 = 2500;
pub const SQLITE_WAL_AUTOCHECKPOINT_PAGES: i64 = 1000;
const WAL_CHECKPOINT_MAX_ATTEMPTS: usize = 3;
const WAL_CHECKPOINT_ATTEMPT_BUSY_MS: u64 = 100;
const WAL_CHECKPOINT_RETRY_BASE_DELAY_MS: u64 = 40;

pub(crate) fn sqlite_sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut os: OsString = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

pub(crate) fn current_unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

pub(crate) fn quarantine_file_with_timestamp(path: &Path, ts_ms: u128) -> Option<PathBuf> {
    if std::fs::symlink_metadata(path).is_err() {
        return None;
    }
    for seq in 0_u32..32 {
        let suffix = if seq == 0 {
            format!(".corrupt.{ts_ms}")
        } else {
            format!(".corrupt.{ts_ms}.{seq}")
        };
        let backup = sqlite_sidecar_path(path, &suffix);
        if std::fs::symlink_metadata(&backup).is_err() && std::fs::rename(path, &backup).is_ok() {
            return Some(backup);
        }
    }
    None
}

enum OpenOutcome {
    Ok(Storage),
    Busy(StorageError),
    Corrupt(StorageError),
    Other(StorageError),
}

fn is_corrupt_sqlite_error(err: &rusqlite::Error) -> bool {
    if let rusqlite::Error::SqliteFailure(ffi, _) = err {
        if matches!(
            ffi.code,
            rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase
        ) {
            return true;
        }
    }
    let msg = err.to_string().to_ascii_lowercase();
    msg.contains("file is not a database") || msg.contains("database disk image is malformed")
}

fn is_busy_sqlite_error(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::SqliteFailure(ffi, _)
            if matches!(
                ffi.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            )
    )
}

fn classify_sqlite_error(err: rusqlite::Error) -> OpenOutcome {
    let wrapped = StorageError::Sqlite(err.to_string());
    if is_corrupt_sqlite_error(&err) {
        OpenOutcome::Corrupt(wrapped)
    } else if is_busy_sqlite_error(&err) {
        OpenOutcome::Busy(wrapped)
    } else {
        OpenOutcome::Other(wrapped)
    }
}

const MAX_CORRUPT_STATE_BACKUPS: i64 = 32;

fn prune_table_if_over_cap(
    conn: &Connection,
    count_sql: &str,
    delete_sql: &str,
    cap: i64,
) -> Result<(), StorageError> {
    let count: i64 = {
        let mut stmt = conn
            .prepare_cached(count_sql)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        stmt.query_row([], |r| r.get(0))
            .map_err(|e| StorageError::Sqlite(e.to_string()))?
    };
    if count > cap {
        let mut del_stmt = conn
            .prepare_cached(delete_sql)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        del_stmt
            .execute(params![cap])
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
    }
    Ok(())
}

fn prune_corrupt_state_backups_conn(conn: &Connection) -> Result<(), StorageError> {
    prune_table_if_over_cap(
        conn,
        "SELECT COUNT(*) FROM corrupt_state_backups",
        "DELETE FROM corrupt_state_backups
         WHERE key NOT IN (
            SELECT key FROM corrupt_state_backups ORDER BY backed_up_at_ms DESC, rowid DESC LIMIT ?1
         )",
        MAX_CORRUPT_STATE_BACKUPS,
    )
}

fn save_corrupt_backup_conn(
    conn: &Connection,
    key: &str,
    raw_json: &str,
) -> Result<(), StorageError> {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let inserted = conn
        .execute(
            "INSERT INTO corrupt_state_backups (key, raw_json, backed_up_at_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO NOTHING",
            params![key, raw_json, now_ms],
        )
        .map_err(|e| StorageError::Sqlite(e.to_string()))?;
    if inserted > 0 {
        prune_corrupt_state_backups_conn(conn)?;
        return Ok(());
    }
    let existing_matches = conn
        .query_row(
            "SELECT 1 FROM corrupt_state_backups WHERE (key = ?1 OR substr(key, 1, length(?1) + 1) = (?1 || '#')) AND raw_json = ?2 LIMIT 1",
            params![key, raw_json],
            |_| Ok(()),
        )
        .optional()
        .map_err(|e| StorageError::Sqlite(e.to_string()))?
        .is_some();
    if existing_matches {
        return Ok(());
    }
    for seq in 0_u32..64 {
        let hist_key = if seq == 0 {
            format!("{key}#{now_ms}")
        } else {
            format!("{key}#{now_ms}#{seq}")
        };
        let rows = conn
            .execute(
                "INSERT INTO corrupt_state_backups (key, raw_json, backed_up_at_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO NOTHING",
                params![hist_key, raw_json, now_ms],
            )
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        if rows > 0 {
            prune_corrupt_state_backups_conn(conn)?;
            return Ok(());
        }
    }
    Err(StorageError::Sqlite(
        "failed to allocate historical corrupt backup key".into(),
    ))
}

fn quarantine_corrupt_db_files(db_path: &Path) -> Result<(), StorageError> {
    quarantine_corrupt_db_files_at(db_path, current_unix_ms())
}

fn quarantine_corrupt_db_files_at(db_path: &Path, ts_ms: u128) -> Result<(), StorageError> {
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for target in [
        db_path.to_path_buf(),
        sqlite_sidecar_path(db_path, "-wal"),
        sqlite_sidecar_path(db_path, "-shm"),
    ] {
        if std::fs::symlink_metadata(&target).is_ok() {
            match quarantine_file_with_timestamp(&target, ts_ms) {
                Some(backup) => moved.push((target, backup)),
                None => {
                    for (orig, backup) in moved.into_iter().rev() {
                        if let Err(err) = std::fs::rename(&backup, &orig) {
                            eprintln!(
                                "[bcm-storage] failed to roll back quarantined file '{}': {err}",
                                orig.display()
                            );
                        }
                    }
                    return Err(StorageError::Sqlite(
                        "failed to quarantine corrupt sqlite file".into(),
                    ));
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DbDiagnosticSummary {
    pub read_ops: u64,
    pub write_ops: u64,
    pub newer_schema_version: Option<i64>,
    pub recovered_from_corrupt_db: bool,
    pub watched_traders_count: u32,
    pub price_alert_rules_count: u32,
    pub watched_square_creators_count: u32,
    pub square_bookmarks_count: u32,
    pub secrets_count: u32,
}

impl Storage {
    fn open_once_with_busy_timeout(
        db_path: &Path,
        cipher: Arc<dyn SecretCipher>,
        open_busy_timeout: Duration,
    ) -> OpenOutcome {
        let conn = match Connection::open(db_path) {
            Ok(c) => c,
            Err(e) => return classify_sqlite_error(e),
        };
        Self::init_connection_classified_with_busy_timeout(conn, cipher, open_busy_timeout)
    }

    fn open_with_busy_retries(
        db_path: &Path,
        cipher: Arc<dyn SecretCipher>,
    ) -> OpenOutcome {
        Self::open_with_busy_retries_with_budget(
            db_path,
            cipher,
            Duration::from_millis(OPEN_TOTAL_BUSY_BUDGET_MS),
        )
    }

    fn open_with_busy_retries_with_budget(
        db_path: &Path,
        cipher: Arc<dyn SecretCipher>,
        total_budget: Duration,
    ) -> OpenOutcome {
        let started = std::time::Instant::now();
        let mut last = OpenOutcome::Other(StorageError::Sqlite("unattempted".into()));
        for attempt in 0..3_u64 {
            let remaining = total_budget.saturating_sub(started.elapsed());
            if attempt > 0 && remaining.is_zero() {
                break;
            }
            let per_attempt_busy = remaining
                .min(Duration::from_millis(OPEN_PER_ATTEMPT_BUSY_CAP_MS))
                .max(Duration::from_millis(1));
            match Self::open_once_with_busy_timeout(db_path, cipher.clone(), per_attempt_busy) {
                OpenOutcome::Busy(err) => {
                    last = OpenOutcome::Busy(err);
                    let after_attempt_remaining = total_budget.saturating_sub(started.elapsed());
                    if attempt >= 2 || after_attempt_remaining.is_zero() {
                        break;
                    }
                    let sleep_dur = Duration::from_millis(100 * (attempt + 1)).min(after_attempt_remaining);
                    if !sleep_dur.is_zero() {
                        std::thread::sleep(sleep_dur);
                    }
                }
                other => return other,
            }
        }
        last
    }

    pub fn open(db_path: &Path, cipher: Arc<dyn SecretCipher>) -> Result<Self, StorageError> {
        if let Some(parent) = db_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| StorageError::Sqlite(format!("create db parent dir: {e}")))?;
            }
        }

        match Self::open_with_busy_retries(db_path, cipher.clone()) {
            OpenOutcome::Ok(storage) => Ok(storage),
            OpenOutcome::Corrupt(err) => {
                eprintln!(
                    "[bcm-storage] detected corrupt SQLite database ({err}); quarantining backup and rebuilding clean DB"
                );
                quarantine_corrupt_db_files(db_path)?;
                match Self::open_with_busy_retries(db_path, cipher) {
                    OpenOutcome::Ok(mut storage) => {
                        storage.recovered_from_corrupt_db = true;
                        Ok(storage)
                    }
                    OpenOutcome::Busy(e) | OpenOutcome::Corrupt(e) | OpenOutcome::Other(e) => Err(e),
                }
            }
            OpenOutcome::Busy(err) | OpenOutcome::Other(err) => Err(err),
        }
    }

    pub fn open_in_memory(cipher: Arc<dyn SecretCipher>) -> Result<Self, StorageError> {
        let conn =
            Connection::open_in_memory().map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Self::init_connection(conn, cipher)
    }

    fn init_connection(
        conn: Connection,
        cipher: Arc<dyn SecretCipher>,
    ) -> Result<Self, StorageError> {
        match Self::init_connection_classified_with_busy_timeout(
            conn,
            cipher,
            Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS),
        ) {
            OpenOutcome::Ok(storage) => Ok(storage),
            OpenOutcome::Busy(e) | OpenOutcome::Corrupt(e) | OpenOutcome::Other(e) => Err(e),
        }
    }

    fn init_connection_classified_with_busy_timeout(
        mut conn: Connection,
        cipher: Arc<dyn SecretCipher>,
        open_busy_timeout: Duration,
    ) -> OpenOutcome {
        if let Err(e) = conn.busy_timeout(open_busy_timeout) {
            return classify_sqlite_error(e);
        }

        if let Err(e) = conn.execute_batch(
            "
            PRAGMA auto_vacuum = INCREMENTAL;
            PRAGMA journal_mode = WAL;
            PRAGMA journal_size_limit = 67108864;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;
            ",
        ) {
            return classify_sqlite_error(e);
        }
        if let Err(e) = conn.pragma_update(None, "wal_autocheckpoint", SQLITE_WAL_AUTOCHECKPOINT_PAGES)
        {
            return classify_sqlite_error(e);
        }

        let quick_check: Result<String, rusqlite::Error> =
            conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0));
        match quick_check {
            Ok(ref msg) if msg.eq_ignore_ascii_case("ok") => {}
            Ok(msg) => {
                return OpenOutcome::Corrupt(StorageError::Sqlite(format!(
                    "database quick_check failed: {msg}"
                )));
            }
            Err(e) => return classify_sqlite_error(e),
        }

        let pre_user_version: i64 = match conn.query_row("PRAGMA user_version", [], |r| r.get(0)) {
            Ok(v) => v,
            Err(e) => return classify_sqlite_error(e),
        };
        if pre_user_version > CURRENT_SCHEMA_VERSION {
            let _ = conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS));
            eprintln!(
                "[bcm-storage] warning: database user_version ({pre_user_version}) is newer than current client schema ({CURRENT_SCHEMA_VERSION})"
            );
            return OpenOutcome::Ok(Self {
                checkpoint_gate: StdRwLock::new(()),
                conn: Mutex::new(conn),
                cipher,
                db_read_ops: AtomicU64::new(0),
                db_write_ops: AtomicU64::new(0),
                newer_schema_version: Some(pre_user_version),
                recovered_from_corrupt_db: false,
            });
        }

        let map_sqlite_box = |e: rusqlite::Error| Box::new(classify_sqlite_error(e));
        let mut newer_schema_version: Option<i64> = None;
        let migration_res: Result<(), Box<OpenOutcome>> = (|| {
            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(map_sqlite_box)?;
            let user_version: i64 = tx
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .map_err(map_sqlite_box)?;
            if user_version > CURRENT_SCHEMA_VERSION {
                eprintln!(
                    "[bcm-storage] warning: database user_version ({user_version}) is newer than current client schema ({CURRENT_SCHEMA_VERSION})"
                );
                newer_schema_version = Some(user_version);
                tx.commit().map_err(map_sqlite_box)?;
                return Ok(());
            }
            tx.execute_batch(
                "
                CREATE TABLE IF NOT EXISTS kv_settings (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    json TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS secrets (
                    key TEXT PRIMARY KEY,
                    ciphertext BLOB NOT NULL,
                    updated_at INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS alert_logs (
                    id TEXT PRIMARY KEY,
                    timestamp_ms INTEGER NOT NULL,
                    event_json TEXT NOT NULL,
                    channels_json TEXT NOT NULL
                );

                CREATE INDEX IF NOT EXISTS idx_alert_logs_timestamp_desc
                    ON alert_logs (timestamp_ms DESC);

                CREATE TABLE IF NOT EXISTS watched_traders (
                    portfolio_id TEXT PRIMARY KEY,
                    nickname TEXT NOT NULL,
                    avatar_url TEXT,
                    tier TEXT NOT NULL,
                    alerts_enabled INTEGER NOT NULL,
                    phone_call_enabled INTEGER NOT NULL,
                    added_at_ms INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS trader_snapshots (
                    portfolio_id TEXT PRIMARY KEY,
                    snapshot_json TEXT NOT NULL,
                    updated_at_ms INTEGER NOT NULL
                );

                CREATE INDEX IF NOT EXISTS idx_trader_snapshots_updated_desc
                    ON trader_snapshots (updated_at_ms DESC);

                CREATE TABLE IF NOT EXISTS kv_anomaly_config (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    json TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS price_alert_rules (
                    id TEXT PRIMARY KEY,
                    created_at_ms INTEGER NOT NULL,
                    rule_json TEXT NOT NULL
                );

                CREATE INDEX IF NOT EXISTS idx_price_alert_rules_created_desc
                    ON price_alert_rules (created_at_ms DESC);

                CREATE TABLE IF NOT EXISTS elf_anomalies (
                    id TEXT PRIMARY KEY,
                    timestamp_ms INTEGER NOT NULL,
                    item_json TEXT NOT NULL
                );

                CREATE INDEX IF NOT EXISTS idx_elf_anomalies_timestamp_desc
                    ON elf_anomalies (timestamp_ms DESC);

                CREATE TABLE IF NOT EXISTS watched_square_creators (
                    author_id TEXT PRIMARY KEY,
                    username TEXT NOT NULL,
                    author_name TEXT NOT NULL,
                    avatar_url TEXT,
                    alerts_enabled INTEGER NOT NULL,
                    phone_call_enabled INTEGER NOT NULL,
                    last_seen_post_id TEXT,
                    last_seen_post_ts INTEGER,
                    added_at_ms INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS square_bookmarks (
                    post_id TEXT PRIMARY KEY,
                    created_at_ms INTEGER NOT NULL,
                    post_json TEXT NOT NULL
                );

                CREATE INDEX IF NOT EXISTS idx_square_bookmarks_created_desc
                    ON square_bookmarks (created_at_ms DESC);

                CREATE TABLE IF NOT EXISTS square_cached_posts (
                    post_id TEXT PRIMARY KEY,
                    author_id TEXT NOT NULL,
                    published_at_sec INTEGER NOT NULL,
                    post_json TEXT NOT NULL
                );

                CREATE INDEX IF NOT EXISTS idx_square_cached_posts_pub_desc
                    ON square_cached_posts (published_at_sec DESC);

                CREATE TABLE IF NOT EXISTS strategy_state (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    config_json TEXT NOT NULL,
                    portfolio_json TEXT NOT NULL,
                    updated_at_ms INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS meme_sniper_state (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    config_json TEXT NOT NULL,
                    portfolio_json TEXT NOT NULL,
                    updated_at_ms INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS copy_lobby_cache (
                    cache_key TEXT PRIMARY KEY,
                    page_json TEXT NOT NULL,
                    updated_at_ms INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS corrupt_state_backups (
                    key TEXT PRIMARY KEY,
                    raw_json TEXT NOT NULL,
                    backed_up_at_ms INTEGER NOT NULL
                );
                ",
            )
            .map_err(map_sqlite_box)?;

            let user_version: i64 = tx
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .map_err(map_sqlite_box)?;

            if user_version < CURRENT_SCHEMA_VERSION {
                let mut v0_settings_migration_failed = false;
                if user_version < 1 {
                    let existing_json: Option<String> = tx
                        .query_row("SELECT json FROM kv_settings WHERE id = 1", [], |r| r.get(0))
                        .optional()
                        .map_err(map_sqlite_box)?;
                    if let Some(raw) = existing_json {
                        match serde_json::from_str::<AppSettings>(&raw) {
                            Ok(mut legacy_settings) => {
                                if legacy_settings.popup_enabled {
                                    legacy_settings.popup_enabled = false;
                                    let migrated = serde_json::to_string(&legacy_settings)
                                        .map_err(|e| Box::new(OpenOutcome::Other(StorageError::Json(e.to_string()))))?;
                                    tx.execute(
                                        "UPDATE kv_settings SET json = ?1 WHERE id = 1",
                                        params![migrated],
                                    )
                                    .map_err(map_sqlite_box)?;
                                }
                            }
                            Err(err) => {
                                eprintln!(
                                    "[bcm-storage] v0->v1 kv_settings migration skipped due to malformed JSON ({err}); preserving user_version={user_version}"
                                );
                                let _ = save_corrupt_backup_conn(&tx, "kv_settings_v0_migration", &raw)
                                    .map_err(|be| {
                                        eprintln!("[bcm-storage] failed to backup malformed v0 kv_settings: {be}");
                                    });
                                v0_settings_migration_failed = true;
                            }
                        }
                    }
                }
                if user_version < 2 {
                    let sanitize_table_avatars = |select_sql: &str, update_sql: &str| -> Result<(), Box<OpenOutcome>> {
                        let rows: Vec<(String, Option<String>)> = {
                            let mut stmt = tx.prepare(select_sql).map_err(map_sqlite_box)?;
                            let mapped = stmt
                                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))
                                .map_err(map_sqlite_box)?;
                            let mut out = Vec::new();
                            for item in mapped {
                                out.push(item.map_err(map_sqlite_box)?);
                            }
                            out
                        };
                        for (id, raw_avatar) in rows {
                            let clean = sanitize_trusted_media_url_opt(raw_avatar.as_deref());
                            if clean != raw_avatar {
                                tx.execute(update_sql, params![clean.as_deref(), id])
                                    .map_err(map_sqlite_box)?;
                            }
                        }
                        Ok(())
                    };
                    sanitize_table_avatars(
                        "SELECT author_id, avatar_url FROM watched_square_creators WHERE avatar_url IS NOT NULL",
                        "UPDATE watched_square_creators SET avatar_url = ?1 WHERE author_id = ?2",
                    )?;
                    sanitize_table_avatars(
                        "SELECT portfolio_id, avatar_url FROM watched_traders WHERE avatar_url IS NOT NULL",
                        "UPDATE watched_traders SET avatar_url = ?1 WHERE portfolio_id = ?2",
                    )?;
                }
                if !v0_settings_migration_failed {
                    tx.execute_batch("PRAGMA user_version = 2;")
                        .map_err(map_sqlite_box)?;
                }
            } else if user_version > CURRENT_SCHEMA_VERSION {
                eprintln!(
                    "[bcm-storage] warning: database user_version ({user_version}) is newer than current client schema ({CURRENT_SCHEMA_VERSION})"
                );
                newer_schema_version = Some(user_version);
            }

            if newer_schema_version.is_none() {
                tx.execute(
                    "DELETE FROM square_bookmarks WHERE trim(post_id) = '' OR trim(post_json) = '{}'",
                    [],
                )
                .map_err(map_sqlite_box)?;
            }

            tx.commit().map_err(map_sqlite_box)?;
            Ok(())
        })();
        if let Err(outcome) = migration_res {
            return *outcome;
        }

        if newer_schema_version.is_none() {
            try_enable_incremental_auto_vacuum(&conn);
        }
        let _ = conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS));

        OpenOutcome::Ok(Self {
            checkpoint_gate: StdRwLock::new(()),
            conn: Mutex::new(conn),
            cipher,
            db_read_ops: AtomicU64::new(0),
            db_write_ops: AtomicU64::new(0),
            newer_schema_version,
            recovered_from_corrupt_db: false,
        })
    }

    pub fn newer_schema_version(&self) -> Option<i64> {
        self.newer_schema_version
    }

    pub fn recovered_from_corrupt_db(&self) -> bool {
        self.recovered_from_corrupt_db
    }

    pub fn has_any_secrets(&self) -> Result<bool, StorageError> {
        let conn = self.lock_conn()?;
        let exists: Option<i64> = conn
            .query_row("SELECT 1 FROM secrets LIMIT 1", [], |r| r.get(0))
            .optional()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(exists.is_some())
    }

    pub fn has_secret(&self, key: &str) -> Result<bool, StorageError> {
        let conn = self.lock_conn()?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM secrets WHERE key = ?1 LIMIT 1",
                params![key.trim()],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(exists.is_some())
    }

    fn ensure_writable_schema(&self) -> Result<(), StorageError> {
        if let Some(ver) = self.newer_schema_version {
            return Err(StorageError::NewerSchemaReadOnly(ver));
        }
        Ok(())
    }

    pub fn read_ops_count(&self) -> u64 {
        self.db_read_ops.load(Ordering::Relaxed)
    }

    pub fn write_ops_count(&self) -> u64 {
        self.db_write_ops.load(Ordering::Relaxed)
    }

    pub fn diagnostic_db_summary(&self) -> Result<DbDiagnosticSummary, StorageError> {
        let conn = self.lock_conn()?;
        let count = |sql: &str| -> Result<u32, StorageError> {
            let n: i64 = conn
                .query_row(sql, [], |r| r.get(0))
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            Ok(u32::try_from(n.max(0)).unwrap_or(u32::MAX))
        };
        Ok(DbDiagnosticSummary {
            read_ops: self.db_read_ops.load(Ordering::Relaxed),
            write_ops: self.db_write_ops.load(Ordering::Relaxed),
            newer_schema_version: self.newer_schema_version,
            recovered_from_corrupt_db: self.recovered_from_corrupt_db,
            watched_traders_count: count("SELECT COUNT(*) FROM watched_traders")?,
            price_alert_rules_count: count("SELECT COUNT(*) FROM price_alert_rules")?,
            watched_square_creators_count: count("SELECT COUNT(*) FROM watched_square_creators")?,
            square_bookmarks_count: count("SELECT COUNT(*) FROM square_bookmarks")?,
            secrets_count: count("SELECT COUNT(*) FROM secrets")?,
        })
    }

    fn lock_conn_mutex(&self) -> Result<std::sync::MutexGuard<'_, Connection>, StorageError> {
        match self.conn.lock() {
            Ok(guard) => Ok(guard),
            Err(poisoned) => {
                eprintln!("[bcm-storage] warning: recovering poisoned SQLite connection mutex");
                let guard = poisoned.into_inner();
                if !guard.is_autocommit() {
                    let _ = guard.execute_batch("ROLLBACK;");
                }
                self.conn.clear_poison();
                Ok(guard)
            }
        }
    }

    fn lock_conn(&self) -> Result<StorageConnGuard<'_>, StorageError> {
        let gate = self
            .checkpoint_gate
            .read()
            .unwrap_or_else(|p| p.into_inner());
        let conn = self.lock_conn_mutex()?;
        Ok(StorageConnGuard { _gate: gate, conn })
    }

    pub fn save_corrupt_backup(&self, key: &str, raw_json: &str) -> Result<(), StorageError> {
        self.ensure_writable_schema()?;
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        save_corrupt_backup_conn(&tx, key, raw_json)?;
        tx.commit()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn load_corrupt_backup(&self, key: &str) -> Result<Option<String>, StorageError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT raw_json FROM corrupt_state_backups WHERE key = ?1",
            params![key],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| StorageError::Sqlite(e.to_string()))
    }

    pub fn load_raw_settings_json(&self) -> Result<Option<String>, StorageError> {
        let conn = self.lock_conn()?;
        conn.query_row("SELECT json FROM kv_settings WHERE id = 1", [], |r| r.get(0))
            .optional()
            .map_err(|e| StorageError::Sqlite(e.to_string()))
    }

    pub fn load_raw_anomaly_config_json(&self) -> Result<Option<String>, StorageError> {
        let conn = self.lock_conn()?;
        conn.query_row("SELECT json FROM kv_anomaly_config WHERE id = 1", [], |r| r.get(0))
            .optional()
            .map_err(|e| StorageError::Sqlite(e.to_string()))
    }

    pub fn load_settings_with_status(&self) -> Result<LoadedSettings, StorageError> {
        const CUSTOM_PROXY_URL_SECRET_KEY: &str = "custom_proxy_url";
        self.db_read_ops.fetch_add(1, Ordering::Relaxed);
        let (row, sealed_proxy): (Option<String>, Option<Vec<u8>>) = {
            let conn = self.lock_conn()?;
            let row = conn
                .query_row("SELECT json FROM kv_settings WHERE id = 1", [], |r| r.get(0))
                .optional()
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            let sealed_proxy = conn
                .query_row(
                    "SELECT ciphertext FROM secrets WHERE key = ?1",
                    params![CUSTOM_PROXY_URL_SECRET_KEY],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            (row, sealed_proxy)
        };
        let mut settings = match row {
            Some(raw) => serde_json::from_str(&raw).map_err(|e| StorageError::Json(e.to_string()))?,
            None => AppSettings::default(),
        };
        let mut custom_proxy_secret_issue = None;
        if let ProxyMode::CustomProxy { ref mut url } = settings.proxy_mode {
            if url_has_redacted_userinfo(url) {
                if let Some(cipher_bytes) = sealed_proxy {
                    match self.cipher.open(&cipher_bytes) {
                        Ok(plain) => match std::str::from_utf8(&plain) {
                            Ok(restored) => {
                                *url = restored.to_string();
                            }
                            Err(_) => {
                                custom_proxy_secret_issue = Some(
                                    CustomProxySecretIssue::DecryptFailed(
                                        "自定义代理凭据 UTF-8 解码失败".to_string(),
                                    ),
                                );
                            }
                        },
                        Err(err) => {
                            custom_proxy_secret_issue =
                                Some(CustomProxySecretIssue::DecryptFailed(err.to_string()));
                        }
                    }
                } else {
                    custom_proxy_secret_issue = Some(CustomProxySecretIssue::MissingSecret);
                }
            }
        }
        Ok(LoadedSettings {
            settings,
            custom_proxy_secret_issue,
        })
    }

    pub fn load_settings(&self) -> Result<AppSettings, StorageError> {
        Ok(self.load_settings_with_status()?.settings)
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<(), StorageError> {
        const CUSTOM_PROXY_URL_SECRET_KEY: &str = "custom_proxy_url";
        self.ensure_writable_schema()?;
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);

        let mut preserve_existing_proxy_secret = false;
        let (settings_for_kv, sealed_proxy_url) = match &settings.proxy_mode {
            ProxyMode::CustomProxy { url } => {
                let trimmed = url.trim();
                let redacted = redact_url_userinfo(trimmed);
                if url_has_redacted_userinfo(trimmed) {
                    preserve_existing_proxy_secret = true;
                    let mut sanitized = settings.clone();
                    sanitized.proxy_mode = ProxyMode::CustomProxy {
                        url: trimmed.to_string(),
                    };
                    (std::borrow::Cow::Owned(sanitized), None)
                } else if redacted != trimmed {
                    let sealed = self.cipher.seal(trimmed.as_bytes())?;
                    let mut sanitized = settings.clone();
                    sanitized.proxy_mode = ProxyMode::CustomProxy { url: redacted };
                    (std::borrow::Cow::Owned(sanitized), Some(sealed))
                } else {
                    (std::borrow::Cow::Borrowed(settings), None)
                }
            }
            _ => (std::borrow::Cow::Borrowed(settings), None),
        };

        let raw = serde_json::to_string(settings_for_kv.as_ref())
            .map_err(|e| StorageError::Json(e.to_string()))?;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        if preserve_existing_proxy_secret {
            let has_secret: bool = tx
                .query_row(
                    "SELECT 1 FROM secrets WHERE key = ?1",
                    params![CUSTOM_PROXY_URL_SECRET_KEY],
                    |_| Ok(true),
                )
                .optional()
                .map_err(|e| StorageError::Sqlite(e.to_string()))?
                .unwrap_or(false);
            if !has_secret {
                return Err(StorageError::SecretEncryptFailed);
            }
        }
        tx.execute(
            "INSERT INTO kv_settings (id, json) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET json = excluded.json",
            params![raw],
        )
        .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        if let Some(sealed) = sealed_proxy_url {
            tx.execute(
                "INSERT INTO secrets (key, ciphertext, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET ciphertext = excluded.ciphertext, updated_at = excluded.updated_at",
                params![CUSTOM_PROXY_URL_SECRET_KEY, sealed, now_ms],
            )
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        } else if !preserve_existing_proxy_secret {
            tx.execute(
                "DELETE FROM secrets WHERE key = ?1",
                params![CUSTOM_PROXY_URL_SECRET_KEY],
            )
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        }
        tx.commit().map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn load_strategy_state(&self) -> Result<Option<(String, String)>, StorageError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT config_json, portfolio_json FROM strategy_state WHERE id = 1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(|e| StorageError::Sqlite(e.to_string()))
    }

    pub fn save_strategy_state(
        &self,
        config_json: &str,
        portfolio_json: &str,
    ) -> Result<(), StorageError> {
        self.ensure_writable_schema()?;
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO strategy_state (id, config_json, portfolio_json, updated_at_ms)
             VALUES (1, ?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET
                 config_json = excluded.config_json,
                 portfolio_json = excluded.portfolio_json,
                 updated_at_ms = excluded.updated_at_ms",
            params![config_json, portfolio_json, now_ms],
        )
        .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn load_meme_sniper_state(&self) -> Result<Option<(String, String)>, StorageError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT config_json, portfolio_json FROM meme_sniper_state WHERE id = 1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(|e| StorageError::Sqlite(e.to_string()))
    }

    pub fn save_meme_sniper_state(
        &self,
        config_json: &str,
        portfolio_json: &str,
    ) -> Result<(), StorageError> {
        self.ensure_writable_schema()?;
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO meme_sniper_state (id, config_json, portfolio_json, updated_at_ms)
             VALUES (1, ?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET
                 config_json = excluded.config_json,
                 portfolio_json = excluded.portfolio_json,
                 updated_at_ms = excluded.updated_at_ms",
            params![config_json, portfolio_json, now_ms],
        )
        .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn set_secret(&self, key: &str, plaintext: &str) -> Result<(), StorageError> {
        self.ensure_writable_schema()?;
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let sealed = self.cipher.seal(plaintext.as_bytes())?;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO secrets (key, ciphertext, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET ciphertext = excluded.ciphertext, updated_at = excluded.updated_at",
            params![key, sealed, now_ms],
        )
        .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    /// Atomically sets or deletes multiple secret entries inside a single SQLite `IMMEDIATE`
    /// transaction. Pre-seals all non-empty values before touching SQLite so an encryption error
    /// never leaves partial writes on disk.
    pub fn set_secrets_batch(&self, entries: &[(&str, &str)]) -> Result<(), StorageError> {
        self.ensure_writable_schema()?;
        if entries.is_empty() {
            return Ok(());
        }
        let mut prepared: Vec<(&str, Option<Vec<u8>>)> = Vec::with_capacity(entries.len());
        for (key, value) in entries {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                prepared.push((key, None));
            } else {
                let sealed = self.cipher.seal(trimmed.as_bytes())?;
                prepared.push((key, Some(sealed)));
            }
        }
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        for (key, maybe_sealed) in prepared {
            match maybe_sealed {
                Some(sealed) => {
                    tx.execute(
                        "INSERT INTO secrets (key, ciphertext, updated_at) VALUES (?1, ?2, ?3)
                         ON CONFLICT(key) DO UPDATE SET ciphertext = excluded.ciphertext, updated_at = excluded.updated_at",
                        params![key, sealed, now_ms],
                    )
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
                }
                None => {
                    tx.execute("DELETE FROM secrets WHERE key = ?1", params![key])
                        .map_err(|e| StorageError::Sqlite(e.to_string()))?;
                }
            }
        }
        tx.commit()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn get_secret(&self, key: &str) -> Result<Option<Zeroizing<String>>, StorageError> {
        let conn = self.lock_conn()?;
        let row: Option<Vec<u8>> = conn
            .query_row(
                "SELECT ciphertext FROM secrets WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        drop(conn);

        match row {
            None => Ok(None),
            Some(cipher_bytes) => {
                let plain_bytes = self.cipher.open(&cipher_bytes)?;
                let plain_str = std::str::from_utf8(&plain_bytes)
                    .map_err(|_| StorageError::SecretDecryptFailed)?;
                Ok(Some(Zeroizing::new(plain_str.to_owned())))
            }
        }
    }

    pub fn delete_secret(&self, key: &str) -> Result<(), StorageError> {
        self.ensure_writable_schema()?;
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let conn = self.lock_conn()?;
        conn.execute("DELETE FROM secrets WHERE key = ?1", params![key])
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn append_alert(
        &self,
        event: &AlertEvent,
        delivered_channels: &[String],
    ) -> Result<(), StorageError> {
        const MAX_ALERT_LOGS: usize = 1000;
        self.ensure_writable_schema()?;
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let event_json =
            serde_json::to_string(event).map_err(|e| StorageError::Json(e.to_string()))?;
        let channels_json = serde_json::to_string(delivered_channels)
            .map_err(|e| StorageError::Json(e.to_string()))?;
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        tx.execute(
            "INSERT OR REPLACE INTO alert_logs (id, timestamp_ms, event_json, channels_json)
             VALUES (?1, ?2, ?3, ?4)",
            params![event.id, event.timestamp_ms, event_json, channels_json],
        )
        .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        prune_table_if_over_cap(
            &tx,
            "SELECT COUNT(*) FROM alert_logs",
            "DELETE FROM alert_logs
             WHERE id NOT IN (
                SELECT id FROM alert_logs ORDER BY timestamp_ms DESC, rowid DESC LIMIT ?1
             )",
            MAX_ALERT_LOGS as i64,
        )?;
        tx.commit()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn append_alerts_ignore_batch(&self, events: &[AlertEvent]) -> Result<(), StorageError> {
        const MAX_ALERT_LOGS: usize = 1000;
        self.ensure_writable_schema()?;
        if events.is_empty() {
            return Ok(());
        }
        let mut serialized: Vec<(&str, i64, String)> = Vec::with_capacity(events.len());
        for ev in events {
            let event_json =
                serde_json::to_string(ev).map_err(|e| StorageError::Json(e.to_string()))?;
            serialized.push((ev.id.as_str(), ev.timestamp_ms, event_json));
        }
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT OR IGNORE INTO alert_logs (id, timestamp_ms, event_json, channels_json)
                     VALUES (?1, ?2, ?3, '[]')",
                )
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            for (id, ts_ms, event_json) in &serialized {
                stmt.execute(params![id, ts_ms, event_json])
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            }
        }
        prune_table_if_over_cap(
            &tx,
            "SELECT COUNT(*) FROM alert_logs",
            "DELETE FROM alert_logs
             WHERE id NOT IN (
                SELECT id FROM alert_logs ORDER BY timestamp_ms DESC, rowid DESC LIMIT ?1
             )",
            MAX_ALERT_LOGS as i64,
        )?;
        tx.commit()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn update_alert_delivered_channels(
        &self,
        event: &AlertEvent,
        delivered_channels: &[String],
    ) -> Result<(), StorageError> {
        const MAX_ALERT_LOGS: usize = 1000;
        self.ensure_writable_schema()?;
        let channels_json = serde_json::to_string(delivered_channels)
            .map_err(|e| StorageError::Json(e.to_string()))?;
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        let updated = tx
            .execute(
                "UPDATE alert_logs SET channels_json = ?2 WHERE id = ?1",
                params![event.id, channels_json],
            )
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        if updated == 0 {
            let event_json =
                serde_json::to_string(event).map_err(|e| StorageError::Json(e.to_string()))?;
            tx.execute(
                "INSERT OR REPLACE INTO alert_logs (id, timestamp_ms, event_json, channels_json)
                 VALUES (?1, ?2, ?3, ?4)",
                params![event.id, event.timestamp_ms, event_json, channels_json],
            )
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            prune_table_if_over_cap(
                &tx,
                "SELECT COUNT(*) FROM alert_logs",
                "DELETE FROM alert_logs
                 WHERE id NOT IN (
                    SELECT id FROM alert_logs ORDER BY timestamp_ms DESC, rowid DESC LIMIT ?1
                 )",
                MAX_ALERT_LOGS as i64,
            )?;
        }
        tx.commit()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn list_alerts(&self, limit: usize) -> Result<Vec<StoredAlertRecord>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT event_json, channels_json
                 FROM alert_logs
                 ORDER BY timestamp_ms DESC
                 LIMIT ?1",
            )
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;

        let safe_limit = limit.clamp(1, 1_000) as i64;
        let rows = stmt
            .query_map(params![safe_limit], |row| {
                let ev_raw: String = row.get(0)?;
                let ch_raw: String = row.get(1)?;
                Ok((ev_raw, ch_raw))
            })
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;

        let mut out = Vec::new();
        for row in rows {
            let (ev_raw, ch_raw) = row.map_err(|e| StorageError::Sqlite(e.to_string()))?;
            let Ok(event) = serde_json::from_str::<AlertEvent>(&ev_raw) else {
                eprintln!("[bcm-storage] skipping malformed alert_logs row");
                continue;
            };
            let delivered_channels: Vec<String> = match serde_json::from_str(&ch_raw) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("[bcm-storage] malformed delivered_channels in alert_logs: {err}");
                    Vec::new()
                }
            };
            out.push(StoredAlertRecord {
                event,
                delivered_channels,
            });
        }
        Ok(out)
    }

    pub fn upsert_watched_trader(&self, rec: &WatchedTraderRecord) -> Result<(), StorageError> {
        self.ensure_writable_schema()?;
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let tier_json =
            serde_json::to_string(&rec.tier).map_err(|e| StorageError::Json(e.to_string()))?;
        let clean_avatar = sanitize_trusted_media_url_opt(rec.avatar_url.as_deref());
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO watched_traders (
                portfolio_id, nickname, avatar_url, tier, alerts_enabled, phone_call_enabled, added_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(portfolio_id) DO UPDATE SET
                nickname = excluded.nickname,
                avatar_url = excluded.avatar_url,
                tier = excluded.tier,
                alerts_enabled = excluded.alerts_enabled,
                phone_call_enabled = excluded.phone_call_enabled",
            params![
                rec.portfolio_id.trim(),
                rec.nickname.trim(),
                clean_avatar.as_deref(),
                tier_json,
                i32::from(rec.alerts_enabled),
                i32::from(rec.phone_call_enabled),
                rec.added_at_ms,
            ],
        )
        .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn remove_watched_trader(&self, portfolio_id: &str) -> Result<(), StorageError> {
        self.ensure_writable_schema()?;
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let pid = portfolio_id.trim();
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        tx.execute("DELETE FROM watched_traders WHERE portfolio_id = ?1", params![pid])
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        tx.execute("DELETE FROM trader_snapshots WHERE portfolio_id = ?1", params![pid])
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        tx.commit()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn list_watched_traders(&self) -> Result<Vec<WatchedTraderRecord>, StorageError> {
        self.db_read_ops.fetch_add(1, Ordering::Relaxed);
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT portfolio_id, nickname, avatar_url, tier, alerts_enabled, phone_call_enabled, added_at_ms
                 FROM watched_traders
                 ORDER BY added_at_ms ASC",
            )
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;

        let rows = stmt
            .query_map([], |row| {
                let tier_raw: String = row.get(3)?;
                let tier: WatchTier = match serde_json::from_str(&tier_raw) {
                    Ok(t) => t,
                    Err(err) => {
                        eprintln!(
                            "[bcm-storage] malformed watch tier '{tier_raw}'; falling back to StandardSilent: {err}"
                        );
                        WatchTier::StandardSilent
                    }
                };
                let alerts_int: i32 = row.get(4)?;
                let phone_int: i32 = row.get(5)?;
                let raw_avatar: Option<String> = row.get(2)?;
                Ok(WatchedTraderRecord {
                    portfolio_id: row.get(0)?,
                    nickname: row.get(1)?,
                    avatar_url: sanitize_trusted_media_url_opt(raw_avatar.as_deref()),
                    tier,
                    alerts_enabled: alerts_int != 0,
                    phone_call_enabled: phone_int != 0,
                    added_at_ms: row.get(6)?,
                })
            })
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;

        let mut list = Vec::new();
        for r in rows {
            list.push(r.map_err(|e| StorageError::Sqlite(e.to_string()))?);
        }
        list.sort_by_key(|r| match r.tier {
            WatchTier::VipSubSecond => (0u8, r.added_at_ms),
            WatchTier::StandardSilent => (1u8, r.added_at_ms),
        });
        Ok(list)
    }

    pub fn save_trader_snapshot_json(
        &self,
        portfolio_id: &str,
        snapshot_json: &str,
    ) -> Result<(), StorageError> {
        const MAX_UNWATCHED_TRADER_SNAPSHOTS: i64 = 20;
        const MAX_UNWATCHED_SNAPSHOT_AGE_MS: i64 = 7 * 86_400_000;
        self.ensure_writable_schema()?;
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let cutoff_ms = now_ms.saturating_sub(MAX_UNWATCHED_SNAPSHOT_AGE_MS);
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        tx.execute(
            "INSERT INTO trader_snapshots (portfolio_id, snapshot_json, updated_at_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(portfolio_id) DO UPDATE SET
                snapshot_json = excluded.snapshot_json,
                updated_at_ms = excluded.updated_at_ms",
            params![portfolio_id.trim(), snapshot_json, now_ms],
        )
        .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        let unwatched_prune_needed: bool = {
            let mut stmt = tx
                .prepare_cached(
                    "SELECT EXISTS(
                        SELECT 1 FROM trader_snapshots
                        WHERE portfolio_id NOT IN (SELECT portfolio_id FROM watched_traders)
                          AND updated_at_ms < ?1
                     ) OR (
                        SELECT COUNT(*) FROM trader_snapshots
                        WHERE portfolio_id NOT IN (SELECT portfolio_id FROM watched_traders)
                     ) > ?2",
                )
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            stmt.query_row(
                params![cutoff_ms, MAX_UNWATCHED_TRADER_SNAPSHOTS],
                |r| r.get(0),
            )
            .map_err(|e| StorageError::Sqlite(e.to_string()))?
        };
        if unwatched_prune_needed {
            let mut del_stmt = tx
                .prepare_cached(
                    "DELETE FROM trader_snapshots
                     WHERE portfolio_id NOT IN (SELECT portfolio_id FROM watched_traders)
                       AND (
                           updated_at_ms < ?1
                           OR portfolio_id NOT IN (
                               SELECT portfolio_id FROM trader_snapshots
                               WHERE portfolio_id NOT IN (SELECT portfolio_id FROM watched_traders)
                               ORDER BY updated_at_ms DESC, rowid DESC
                               LIMIT ?2
                           )
                       )",
                )
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            del_stmt
                .execute(params![cutoff_ms, MAX_UNWATCHED_TRADER_SNAPSHOTS])
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        }
        tx.commit()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    /// Saves a polled snapshot only if `portfolio_id` is still present in `watched_traders`
    /// inside the same SQLite transaction, preventing concurrent unwatch races from resurrecting
    /// deleted `trader_snapshots` rows.
    pub fn save_watched_trader_snapshot_json(
        &self,
        portfolio_id: &str,
        snapshot_json: &str,
    ) -> Result<bool, StorageError> {
        self.ensure_writable_schema()?;
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let pid = portfolio_id.trim();
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        let still_watched: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM watched_traders WHERE portfolio_id = ?1",
                params![pid],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        if still_watched.is_none() {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO trader_snapshots (portfolio_id, snapshot_json, updated_at_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(portfolio_id) DO UPDATE SET
                snapshot_json = excluded.snapshot_json,
                updated_at_ms = excluded.updated_at_ms",
            params![pid, snapshot_json, now_ms],
        )
        .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        tx.commit()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(true)
    }

    pub fn wal_checkpoint_truncate(&self) -> Result<(), StorageError> {
        self.wal_checkpoint_truncate_with_retry(
            WAL_CHECKPOINT_MAX_ATTEMPTS,
            Duration::from_millis(WAL_CHECKPOINT_ATTEMPT_BUSY_MS),
            Duration::from_millis(WAL_CHECKPOINT_RETRY_BASE_DELAY_MS),
        )
    }

    fn wal_checkpoint_truncate_with_retry(
        &self,
        max_attempts: usize,
        per_attempt_busy_timeout: Duration,
        retry_base_delay: Duration,
    ) -> Result<(), StorageError> {
        if self.newer_schema_version.is_some() {
            return Ok(());
        }
        let _checkpoint_gate = self
            .checkpoint_gate
            .write()
            .unwrap_or_else(|p| p.into_inner());
        let attempts = max_attempts.max(1);
        let mut attempt = 0;
        loop {
            let outcome = {
                let conn = self.lock_conn_mutex()?;
                let _ = conn.busy_timeout(per_attempt_busy_timeout);
                let res = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                });
                let _ = conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS));
                res
            };

            match outcome {
                Ok((0, _, _)) => return Ok(()),
                Ok((busy, log, checkpointed)) => {
                    if attempt + 1 < attempts {
                        let delay = retry_base_delay.saturating_mul((attempt + 1) as u32);
                        if !delay.is_zero() {
                            std::thread::sleep(delay);
                        }
                        attempt += 1;
                        continue;
                    }
                    return Err(StorageError::Sqlite(format!(
                        "wal_checkpoint(TRUNCATE) busy after {attempts} attempts (busy={busy}, log={log}, checkpointed={checkpointed})"
                    )));
                }
                Err(rusqlite::Error::SqliteFailure(err, _))
                    if matches!(
                        err.code,
                        rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                    ) =>
                {
                    if attempt + 1 < attempts {
                        let delay = retry_base_delay.saturating_mul((attempt + 1) as u32);
                        if !delay.is_zero() {
                            std::thread::sleep(delay);
                        }
                        attempt += 1;
                        continue;
                    }
                    return Err(StorageError::Sqlite(format!(
                        "wal_checkpoint(TRUNCATE) busy after {attempts} attempts: {err}"
                    )));
                }
                Err(e) => return Err(StorageError::Sqlite(e.to_string())),
            }
        }
    }

    pub fn freelist_count(&self) -> Result<usize, StorageError> {
        let conn = self.lock_conn()?;
        let count: i64 = conn
            .query_row("PRAGMA freelist_count;", [], |r| r.get(0))
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(count.max(0) as usize)
    }

    pub fn reclaim_freelist_if_needed(
        &self,
        min_freelist_pages: usize,
        max_pages: usize,
    ) -> Result<usize, StorageError> {
        if self.newer_schema_version.is_some() || max_pages == 0 {
            return Ok(0);
        }
        let conn = self.lock_conn()?;
        let before: i64 = conn
            .query_row("PRAGMA freelist_count;", [], |r| r.get(0))
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        let before_usize = before.max(0) as usize;
        if before_usize < min_freelist_pages {
            return Ok(0);
        }
        conn.execute_batch(&format!("PRAGMA incremental_vacuum({max_pages});"))
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        let after: i64 = conn
            .query_row("PRAGMA freelist_count;", [], |r| r.get(0))
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(before_usize.saturating_sub(after.max(0) as usize))
    }

    pub fn load_trader_snapshot_json(
        &self,
        portfolio_id: &str,
    ) -> Result<Option<String>, StorageError> {
        self.db_read_ops.fetch_add(1, Ordering::Relaxed);
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT snapshot_json FROM trader_snapshots WHERE portfolio_id = ?1",
            params![portfolio_id.trim()],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| StorageError::Sqlite(e.to_string()))
    }

    pub fn get_anomaly_config(&self) -> Result<AnomalyRuleConfig, StorageError> {
        self.db_read_ops.fetch_add(1, Ordering::Relaxed);
        let conn = self.lock_conn()?;
        let row: Option<String> = conn
            .query_row("SELECT json FROM kv_anomaly_config WHERE id = 1", [], |r| r.get(0))
            .optional()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        match row {
            Some(raw) => serde_json::from_str(&raw).map_err(|e| StorageError::Json(e.to_string())),
            None => Ok(AnomalyRuleConfig::default()),
        }
    }

    pub fn save_anomaly_config(&self, cfg: &AnomalyRuleConfig) -> Result<(), StorageError> {
        self.ensure_writable_schema()?;
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let raw = serde_json::to_string(cfg).map_err(|e| StorageError::Json(e.to_string()))?;
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO kv_anomaly_config (id, json) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET json = excluded.json",
            params![raw],
        )
        .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn upsert_price_alert_rule(&self, rule: &PriceAlertRule) -> Result<(), StorageError> {
        self.ensure_writable_schema()?;
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let raw = serde_json::to_string(rule).map_err(|e| StorageError::Json(e.to_string()))?;
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO price_alert_rules (id, created_at_ms, rule_json)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET rule_json = excluded.rule_json",
            params![rule.id.trim(), rule.created_at_ms, raw],
        )
        .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn delete_price_alert_rule(&self, id: &str) -> Result<(), StorageError> {
        self.ensure_writable_schema()?;
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let conn = self.lock_conn()?;
        conn.execute("DELETE FROM price_alert_rules WHERE id = ?1", params![id.trim()])
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn mark_price_alert_rules_triggered_batch(
        &self,
        updates: &[(String, bool, i64)],
    ) -> Result<Vec<String>, StorageError> {
        self.ensure_writable_schema()?;
        if updates.is_empty() {
            return Ok(Vec::new());
        }
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        let mut updated_ids = Vec::with_capacity(updates.len());
        {
            let mut select_stmt = tx
                .prepare_cached("SELECT rule_json FROM price_alert_rules WHERE id = ?1")
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            let mut update_stmt = tx
                .prepare_cached("UPDATE price_alert_rules SET rule_json = ?1 WHERE id = ?2")
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            for (id, disable, triggered_at_ms) in updates {
                let trimmed = id.trim();
                let existing: Option<String> = select_stmt
                    .query_row(params![trimmed], |r| r.get(0))
                    .optional()
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
                let Some(raw) = existing else {
                    continue;
                };
                let Ok(mut parsed) = serde_json::from_str::<PriceAlertRule>(&raw) else {
                    eprintln!("[bcm-storage] skipping malformed price_alert_rules row");
                    continue;
                };
                if *disable {
                    parsed.enabled = false;
                }
                parsed.triggered_at_ms = Some(*triggered_at_ms);
                let next_json = serde_json::to_string(&parsed)
                    .map_err(|e| StorageError::Json(e.to_string()))?;
                let rows = update_stmt
                    .execute(params![next_json, trimmed])
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
                if rows > 0 {
                    updated_ids.push(trimmed.to_string());
                }
            }
        }
        tx.commit()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(updated_ids)
    }

    pub fn mark_price_alert_rule_triggered(
        &self,
        id: &str,
        disable: bool,
        triggered_at_ms: i64,
    ) -> Result<bool, StorageError> {
        let updated =
            self.mark_price_alert_rules_triggered_batch(&[(id.to_string(), disable, triggered_at_ms)])?;
        Ok(!updated.is_empty())
    }

    pub fn list_price_alert_rules(&self) -> Result<Vec<PriceAlertRule>, StorageError> {
        self.db_read_ops.fetch_add(1, Ordering::Relaxed);
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT rule_json FROM price_alert_rules
                 ORDER BY created_at_ms DESC",
            )
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            let raw = r.map_err(|e| StorageError::Sqlite(e.to_string()))?;
            let Ok(parsed) = serde_json::from_str::<PriceAlertRule>(&raw) else {
                eprintln!("[bcm-storage] skipping malformed price_alert_rules row");
                continue;
            };
            out.push(parsed);
        }
        Ok(out)
    }

    pub fn append_elf_anomaly(&self, item: &ElfAnomalyItem) -> Result<(), StorageError> {
        self.append_elf_anomalies_batch(std::slice::from_ref(item))
    }

    pub fn append_elf_anomalies_batch(&self, items: &[ElfAnomalyItem]) -> Result<(), StorageError> {
        self.ensure_writable_schema()?;
        if items.is_empty() {
            return Ok(());
        }
        let mut serialized: Vec<(&str, i64, String)> = Vec::with_capacity(items.len());
        for item in items {
            let raw =
                serde_json::to_string(item).map_err(|e| StorageError::Json(e.to_string()))?;
            serialized.push((item.id.as_str(), item.timestamp_ms, raw));
        }
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT OR REPLACE INTO elf_anomalies (id, timestamp_ms, item_json)
                     VALUES (?1, ?2, ?3)",
                )
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            for (id, ts_ms, raw) in &serialized {
                stmt.execute(params![id, ts_ms, raw])
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            }
        }
        prune_table_if_over_cap(
            &tx,
            "SELECT COUNT(*) FROM elf_anomalies",
            "DELETE FROM elf_anomalies
             WHERE id NOT IN (
                SELECT id FROM elf_anomalies ORDER BY timestamp_ms DESC, rowid DESC LIMIT ?1
             )",
            500,
        )?;
        tx.commit()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn list_elf_anomalies(&self, limit: usize) -> Result<Vec<ElfAnomalyItem>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT item_json FROM elf_anomalies
                 ORDER BY timestamp_ms DESC, rowid DESC
                 LIMIT ?1",
            )
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params![limit.clamp(1, 500) as i64], |r| r.get::<_, String>(0))
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            let raw = r.map_err(|e| StorageError::Sqlite(e.to_string()))?;
            let Ok(parsed) = serde_json::from_str::<ElfAnomalyItem>(&raw) else {
                eprintln!("[bcm-storage] skipping malformed elf_anomalies row");
                continue;
            };
            out.push(parsed);
        }
        Ok(out)
    }

    pub fn upsert_watched_square_creator(
        &self,
        rec: &WatchedSquareCreatorRecord,
    ) -> Result<(), StorageError> {
        self.ensure_writable_schema()?;
        let aid = rec.author_id.trim();
        let clean_new_avatar = sanitize_trusted_media_url_opt(rec.avatar_url.as_deref());
        let conn = self.lock_conn()?;
        let existing_clean_avatar = if clean_new_avatar.is_none() {
            let existing: Option<Option<String>> = conn
                .query_row(
                    "SELECT avatar_url FROM watched_square_creators WHERE author_id = ?1",
                    params![aid],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            existing.flatten().and_then(|u| sanitize_trusted_media_url_opt(Some(u.as_str())))
        } else {
            None
        };
        let effective_avatar = clean_new_avatar.or(existing_clean_avatar);
        conn.execute(
            "INSERT INTO watched_square_creators (
                author_id, username, author_name, avatar_url, alerts_enabled,
                phone_call_enabled, last_seen_post_id, last_seen_post_ts, added_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(author_id) DO UPDATE SET
                username = excluded.username,
                author_name = excluded.author_name,
                avatar_url = excluded.avatar_url,
                alerts_enabled = excluded.alerts_enabled,
                phone_call_enabled = excluded.phone_call_enabled,
                last_seen_post_id = COALESCE(excluded.last_seen_post_id, watched_square_creators.last_seen_post_id),
                last_seen_post_ts = COALESCE(excluded.last_seen_post_ts, watched_square_creators.last_seen_post_ts)",
            params![
                aid,
                rec.username.trim(),
                rec.author_name.trim(),
                effective_avatar.as_deref(),
                i32::from(rec.alerts_enabled),
                i32::from(rec.phone_call_enabled),
                rec.last_seen_post_id.as_deref(),
                rec.last_seen_post_ts,
                rec.added_at_ms,
            ],
        )
        .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn update_watched_square_creators_seen_batch(
        &self,
        updates: &[(String, String, i64)],
    ) -> Result<usize, StorageError> {
        self.ensure_writable_schema()?;
        if updates.is_empty() {
            return Ok(0);
        }
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        let mut total_rows = 0_usize;
        {
            let mut stmt = tx
                .prepare_cached(
                    "UPDATE watched_square_creators
                     SET last_seen_post_id = ?1, last_seen_post_ts = ?2
                     WHERE author_id = ?3",
                )
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            for (author_id, post_id, post_ts) in updates {
                total_rows += stmt
                    .execute(params![post_id.trim(), post_ts, author_id.trim()])
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            }
        }
        tx.commit()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(total_rows)
    }

    pub fn update_watched_square_creator_seen(
        &self,
        author_id: &str,
        post_id: &str,
        post_ts: i64,
    ) -> Result<bool, StorageError> {
        let rows = self.update_watched_square_creators_seen_batch(&[(
            author_id.to_string(),
            post_id.to_string(),
            post_ts,
        )])?;
        Ok(rows > 0)
    }

    pub fn remove_watched_square_creator(&self, author_id: &str) -> Result<(), StorageError> {
        self.ensure_writable_schema()?;
        let conn = self.lock_conn()?;
        conn.execute(
            "DELETE FROM watched_square_creators WHERE author_id = ?1",
            params![author_id.trim()],
        )
        .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn list_watched_square_creators(
        &self,
    ) -> Result<Vec<WatchedSquareCreatorRecord>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT author_id, username, author_name, avatar_url, alerts_enabled,
                        phone_call_enabled, last_seen_post_id, last_seen_post_ts, added_at_ms
                 FROM watched_square_creators
                 ORDER BY added_at_ms ASC",
            )
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;

        let rows = stmt
            .query_map([], |row| {
                let alerts_int: i32 = row.get(4)?;
                let phone_int: i32 = row.get(5)?;
                let raw_avatar: Option<String> = row.get(3)?;
                Ok(WatchedSquareCreatorRecord {
                    author_id: row.get(0)?,
                    username: row.get(1)?,
                    author_name: row.get(2)?,
                    avatar_url: sanitize_trusted_media_url_opt(raw_avatar.as_deref()),
                    alerts_enabled: alerts_int != 0,
                    phone_call_enabled: phone_int != 0,
                    last_seen_post_id: row.get(6)?,
                    last_seen_post_ts: row.get(7)?,
                    added_at_ms: row.get(8)?,
                })
            })
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;

        let mut list = Vec::new();
        for r in rows {
            list.push(r.map_err(|e| StorageError::Sqlite(e.to_string()))?);
        }
        Ok(list)
    }

    pub fn toggle_square_bookmark(
        &self,
        post_id: &str,
        post_json: &str,
    ) -> Result<bool, StorageError> {
        self.ensure_writable_schema()?;
        let pid = post_id.trim();
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        let exists: Option<String> = tx
            .query_row(
                "SELECT post_id FROM square_bookmarks WHERE post_id = ?1",
                params![pid],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;

        let added = if exists.is_some() {
            tx.execute("DELETE FROM square_bookmarks WHERE post_id = ?1", params![pid])
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            false
        } else {
            if pid.is_empty() || post_json.trim() == "{}" {
                return Err(StorageError::Json(
                    "拒绝写入空白广场收藏占位记录".to_string(),
                ));
            }
            tx.execute(
                "INSERT INTO square_bookmarks (post_id, created_at_ms, post_json)
                 VALUES (?1, ?2, ?3)",
                params![pid, now_ms, post_json],
            )
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            prune_table_if_over_cap(
                &tx,
                "SELECT COUNT(*) FROM square_bookmarks",
                "DELETE FROM square_bookmarks
                 WHERE post_id NOT IN (
                    SELECT post_id FROM square_bookmarks ORDER BY created_at_ms DESC, rowid DESC LIMIT ?1
                 )",
                500,
            )?;
            true
        };
        tx.commit()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(added)
    }

    /// Idempotently removes a square bookmark without ever inserting a placeholder row on race.
    pub fn remove_square_bookmark(&self, post_id: &str) -> Result<bool, StorageError> {
        self.ensure_writable_schema()?;
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let pid = post_id.trim();
        let conn = self.lock_conn()?;
        let deleted = conn
            .execute("DELETE FROM square_bookmarks WHERE post_id = ?1", params![pid])
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(deleted > 0)
    }

    pub fn is_square_bookmarked(&self, post_id: &str) -> Result<bool, StorageError> {
        let pid = post_id.trim();
        let conn = self.lock_conn()?;
        let exists: Option<String> = conn
            .query_row(
                "SELECT post_id FROM square_bookmarks WHERE post_id = ?1",
                params![pid],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(exists.is_some())
    }

    pub fn list_square_bookmark_jsons(&self) -> Result<Vec<String>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT post_json FROM square_bookmarks ORDER BY created_at_ms DESC")
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| StorageError::Sqlite(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn upsert_square_cached_posts(
        &self,
        posts: &[(String, String, i64, String)],
    ) -> Result<(), StorageError> {
        self.ensure_writable_schema()?;
        if posts.is_empty() {
            return Ok(());
        }
        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO square_cached_posts (post_id, author_id, published_at_sec, post_json)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(post_id) DO UPDATE SET
                        post_json = excluded.post_json,
                        published_at_sec = excluded.published_at_sec",
                )
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            for (post_id, author_id, published_at_sec, post_json) in posts {
                stmt.execute(params![post_id, author_id, published_at_sec, post_json])
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            }
        }
        prune_table_if_over_cap(
            &tx,
            "SELECT COUNT(*) FROM square_cached_posts",
            "DELETE FROM square_cached_posts
             WHERE post_id NOT IN (
                SELECT post_id FROM square_cached_posts ORDER BY published_at_sec DESC, rowid DESC LIMIT ?1
             )",
            250,
        )?;
        tx.commit()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn list_square_cached_post_jsons(&self, limit: usize) -> Result<Vec<String>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT post_json FROM square_cached_posts
                 ORDER BY published_at_sec DESC
                 LIMIT ?1",
            )
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params![limit.clamp(1, 250) as i64], |r| r.get::<_, String>(0))
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| StorageError::Sqlite(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn save_copy_lobby_cache_json(
        &self,
        cache_key: &str,
        page_json: &str,
        updated_at_ms: i64,
    ) -> Result<(), StorageError> {
        self.ensure_writable_schema()?;
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        tx.execute(
            "INSERT INTO copy_lobby_cache (cache_key, page_json, updated_at_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(cache_key) DO UPDATE SET
                page_json = excluded.page_json,
                updated_at_ms = excluded.updated_at_ms",
            params![cache_key, page_json, updated_at_ms],
        )
        .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        prune_table_if_over_cap(
            &tx,
            "SELECT COUNT(*) FROM copy_lobby_cache",
            "DELETE FROM copy_lobby_cache
             WHERE cache_key NOT IN (
                SELECT cache_key FROM copy_lobby_cache ORDER BY updated_at_ms DESC, rowid DESC LIMIT ?1
             )",
            16,
        )?;
        tx.commit()
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        Ok(())
    }

    pub fn load_copy_lobby_cache_json(
        &self,
        cache_key: &str,
    ) -> Result<Option<String>, StorageError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT page_json FROM copy_lobby_cache WHERE cache_key = ?1",
            params![cache_key],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| StorageError::Sqlite(e.to_string()))
    }
}

impl Drop for Storage {
    fn drop(&mut self) {
        if self.newer_schema_version.is_some() {
            return;
        }
        let conn = match self.conn.get_mut() {
            Ok(c) => c,
            Err(poisoned) => {
                let c = poisoned.into_inner();
                if !c.is_autocommit() {
                    let _ = c.execute_batch("ROLLBACK;");
                }
                c
            }
        };
        let _ = conn.busy_timeout(Duration::from_millis(0));
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bcm_core::{
        AlertCategory, AlertEvent, AlertSeverity, AppSettings, ProxyMode, ThemeMode,
        VoicePhoneProvider,
    };
    use rusqlite::Connection;
    use std::sync::Arc;
    use tempfile::tempdir;

    #[test]
    fn test_settings_roundtrip_and_wal_mode_on_disk() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("bcm.sqlite3");

        let cipher: Arc<dyn SecretCipher> = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher.clone()).expect("open storage");

        let raw_conn = Connection::open(&db_path).expect("inspect sqlite");
        let mode: String = raw_conn
            .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
            .expect("pragma journal_mode");
        assert_eq!(mode.to_lowercase(), "wal");

        let custom = AppSettings {
            theme: ThemeMode::Light,
            proxy_mode: ProxyMode::CustomProxy {
                url: "http://127.0.0.1:7890".into(),
            },
            phone_cooldown_secs: 600,
            tts_enabled: false,
            popup_enabled: true,
            feishu_enabled: true,
            wechat_pushplus_enabled: true,
            wxpusher_enabled: false,
            voice_phone_provider: VoicePhoneProvider::Miaotixing,
            voice_phone_enabled: true,
            personal_readonly_api_enabled: false,
            ..AppSettings::default()
        };
        store.save_settings(&custom).expect("save settings");
        drop(store);

        let reopened = Storage::open(&db_path, cipher).expect("reopen storage");
        assert_eq!(reopened.load_settings().expect("load settings"), custom);
    }

    #[test]
    fn test_dpapi_seals_secret_so_sqlite_never_stores_plaintext() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("secrets.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher).expect("open");

        let secret_val = "https://open.feishu.cn/open-apis/bot/v2/hook/secret-token-123";
        store
            .set_secret("feishu_webhook", secret_val)
            .expect("set secret");

        let raw_conn = Connection::open(&db_path).expect("raw sqlite");
        let raw_bytes: Vec<u8> = raw_conn
            .query_row(
                "SELECT ciphertext FROM secrets WHERE key = 'feishu_webhook'",
                [],
                |r| r.get(0),
            )
            .expect("select raw ciphertext");
        assert!(!raw_bytes.is_empty());
        let needle = b"secret-token-123";
        assert!(
            !raw_bytes.windows(needle.len()).any(|w| w == needle),
            "SQLite ciphertext MUST NOT contain plaintext token bytes"
        );

        assert_eq!(
            store.get_secret("feishu_webhook").expect("get secret").as_deref().map(String::as_str),
            Some(secret_val)
        );

        store.delete_secret("feishu_webhook").expect("delete secret");
        assert_eq!(
            store.get_secret("feishu_webhook").expect("get deleted"),
            None
        );
    }

    #[test]
    fn test_corrupted_ciphertext_returns_clean_error_without_leak() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("corrupt.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher).expect("open");

        store
            .set_secret("pushplus_token", "pp_super_secret_999")
            .expect("set secret");

        let raw_conn = Connection::open(&db_path).expect("raw sqlite");
        raw_conn
            .execute(
                "UPDATE secrets SET ciphertext = X'DEADBEEF0102' WHERE key = 'pushplus_token'",
                [],
            )
            .expect("corrupt row");

        let err = store
            .get_secret("pushplus_token")
            .expect_err("corrupted ciphertext must fail");
        assert_eq!(err, StorageError::SecretDecryptFailed);
        let msg = err.to_string();
        assert!(!msg.contains("DEADBEEF"));
        assert!(!msg.contains("pp_super_secret_999"));
    }

    #[test]
    fn test_alert_log_append_and_newest_first_limit() {
        let store = Storage::open_in_memory(platform_cipher_in_memory().expect("cipher"))
            .expect("in memory");

        for (idx, ts) in [(1, 1000_i64), (2, 3000_i64), (3, 2000_i64)] {
            let ev = AlertEvent {
                id: format!("ev-{idx}"),
                category: AlertCategory::MarketAnomaly,
                severity: AlertSeverity::CriticalPhone,
                cooldown_key: "BTCUSDT:pump".into(),
                title: format!("Alert {idx}"),
                summary: "Rapid pump".into(),
                symbol: Some("BTCUSDT".into()),
                timestamp_ms: ts,
            };
            store
                .append_alert(&ev, &["FeishuWebhook".into(), "VoicePhonePushPlus".into()])
                .expect("append alert");
        }

        let top2 = store.list_alerts(2).expect("list alerts");
        assert_eq!(top2.len(), 2);
        assert_eq!(top2[0].event.id, "ev-2");
        assert_eq!(top2[0].event.timestamp_ms, 3000);
        assert_eq!(top2[1].event.id, "ev-3");
        assert_eq!(top2[1].event.timestamp_ms, 2000);
        assert_eq!(
            top2[0].delivered_channels,
            vec![
                "FeishuWebhook".to_string(),
                "VoicePhonePushPlus".to_string()
            ]
        );
    }

    #[test]
    fn test_watched_traders_crud_and_snapshot_cache_roundtrip() {
        use bcm_core::WatchTier;

        let store = Storage::open_in_memory(platform_cipher_in_memory().expect("cipher"))
            .expect("in memory");

        let t1 = WatchedTraderRecord {
            portfolio_id: "5108371059752839168".into(),
            nickname: "鎏渊".into(),
            avatar_url: Some("https://public.bnbstatic.com/liuyuan.jpg".into()),
            tier: WatchTier::VipSubSecond,
            alerts_enabled: true,
            phone_call_enabled: true,
            added_at_ms: 1000,
        };
        let t2 = WatchedTraderRecord {
            portfolio_id: "5075281354358777856".into(),
            nickname: "熬鹰资本".into(),
            avatar_url: None,
            tier: WatchTier::StandardSilent,
            alerts_enabled: true,
            phone_call_enabled: false,
            added_at_ms: 2000,
        };

        store.upsert_watched_trader(&t1).expect("upsert t1");
        store.upsert_watched_trader(&t2).expect("upsert t2");

        // VIP traders sort ahead of StandardSilent
        let all = store.list_watched_traders().expect("list watched");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].portfolio_id, "5108371059752839168");
        assert_eq!(all[0].tier, WatchTier::VipSubSecond);

        store
            .save_trader_snapshot_json("5108371059752839168", r#"{"portfolio_id":"5108371059752839168"}"#)
            .expect("save snap");
        assert_eq!(
            store
                .load_trader_snapshot_json("5108371059752839168")
                .expect("load snap"),
            Some(r#"{"portfolio_id":"5108371059752839168"}"#.to_string())
        );

        store
            .remove_watched_trader("5108371059752839168")
            .expect("remove t1");
        assert_eq!(store.list_watched_traders().expect("list after remove").len(), 1);
    }

    #[test]
    fn test_price_alert_rules_and_anomaly_config_sqlite_roundtrip() {
        use bcm_anomaly::PriceCondition;

        let store = Storage::open_in_memory(platform_cipher_in_memory().expect("cipher"))
            .expect("in memory");

        let default_cfg = store.get_anomaly_config().expect("default cfg");
        assert!((default_cfg.rapid_move_1m_pct - 2.2).abs() < 1e-6);

        let mut custom_cfg = default_cfg;
        custom_cfg.rapid_move_1m_pct = 3.5;
        custom_cfg.symbol_cooldown_secs = 600;
        store.save_anomaly_config(&custom_cfg).expect("save cfg");
        let loaded_cfg = store.get_anomaly_config().expect("load cfg");
        assert!((loaded_cfg.rapid_move_1m_pct - 3.5).abs() < 1e-6);
        assert_eq!(loaded_cfg.symbol_cooldown_secs, 600);

        let mut rule = PriceAlertRule {
            id: "rule-btc-1".into(),
            symbol: "BTCUSDT".into(),
            condition: PriceCondition::CrossAbove,
            target_price: 46_000.0,
            note: "突破打电话".into(),
            phone_call_enabled: true,
            one_shot: true,
            enabled: true,
            triggered_at_ms: None,
            created_at_ms: 1000,
        };
        store.upsert_price_alert_rule(&rule).expect("insert rule");
        assert_eq!(store.list_price_alert_rules().unwrap().len(), 1);

        // Simulate atomic one-shot disable persistence (Review Focus #5)
        rule.enabled = false;
        rule.triggered_at_ms = Some(5000);
        store.upsert_price_alert_rule(&rule).expect("update rule");
        let updated = store.list_price_alert_rules().unwrap();
        assert!(!updated[0].enabled);
        assert_eq!(updated[0].triggered_at_ms, Some(5000));

        store.delete_price_alert_rule("rule-btc-1").expect("delete");
        assert!(store.list_price_alert_rules().unwrap().is_empty());
    }

    #[test]
    fn test_elf_anomaly_log_newest_first_and_bounded_retention() {
        use bcm_anomaly::AnomalyKind;

        let store = Storage::open_in_memory(platform_cipher_in_memory().expect("cipher"))
            .expect("in memory");
        for i in 0..5 {
            store
                .append_elf_anomaly(&ElfAnomalyItem {
                    id: format!("elf-{i}"),
                    kind: AnomalyKind::RapidPump,
                    symbol: "SOLUSDT".into(),
                    is_bullish: true,
                    headline: format!("SOL pull {i}"),
                    detail: "detail".into(),
                    price: 200.0 + (i as f64),
                    delta_pct: Some(2.5),
                    notional_usdt: None,
                    phone_triggered: false,
                    timestamp_ms: 1000 + i * 100,
                })
                .expect("append elf");
        }
        let latest3 = store.list_elf_anomalies(3).expect("list 3");
        assert_eq!(latest3.len(), 3);
        assert_eq!(latest3[0].id, "elf-4");
        assert_eq!(latest3[2].id, "elf-2");
    }

    #[test]
    fn test_mark_price_rule_triggered_does_not_resurrect_deleted_rule() {
        let store = Storage::open_in_memory(platform_cipher_in_memory().expect("cipher"))
            .expect("in memory");
        let updated = store
            .mark_price_alert_rule_triggered("deleted-rule", true, 9_999)
            .expect("mark deleted");
        assert!(!updated);
        assert!(store.list_price_alert_rules().unwrap().is_empty());
    }

    #[test]
    fn test_local_key_aead_cipher_roundtrip_persistence_and_tamper_rejection() {
        let dir = tempfile::tempdir().expect("tempdir");
        let key_path = dir.path().join(".bcm_v2.master.key");
        let db_path = dir.path().join("cross_platform.sqlite3");

        let cipher1 = Arc::new(LocalKeyAeadCipher::from_or_create_key_file(&key_path).expect("key1"));
        let store1 = Storage::open(&db_path, cipher1).expect("open store1");
        store1
            .set_secret("pushplus_token", "pp-cross-platform-secret-999")
            .expect("seal secret with AEAD");
        drop(store1);

        // Raw SQLite file must never contain plaintext secret
        let raw_db = std::fs::read(&db_path).expect("read db");
        assert!(
            !raw_db
                .windows(b"pp-cross-platform-secret-999".len())
                .any(|w| w == b"pp-cross-platform-secret-999"),
            "sqlite must never contain plaintext secret"
        );

        // Re-opening with persisted key file decrypts cleanly
        let cipher2 = Arc::new(LocalKeyAeadCipher::from_or_create_key_file(&key_path).expect("key2"));
        let store2 = Storage::open(&db_path, cipher2.clone()).expect("open store2");
        assert_eq!(
            store2.get_secret("pushplus_token").expect("unseal secret").as_deref().map(String::as_str),
            Some("pp-cross-platform-secret-999")
        );

        // Tampering any byte of ciphertext must fail closed with SecretDecryptFailed
        let mut sealed = cipher2.seal(b"sensitive-key").expect("seal");
        let last = sealed.len() - 1;
        sealed[last] ^= 0x55;
        assert_eq!(cipher2.open(&sealed).unwrap_err(), StorageError::SecretDecryptFailed);
    }

    #[test]
    fn test_square_creators_bookmarks_and_cached_posts_roundtrip() {
        let store = Storage::open_in_memory(platform_cipher_in_memory().expect("cipher"))
            .expect("in memory");

        let creator = WatchedSquareCreatorRecord {
            author_id: "WEc4e46eVUwRtGZD1djJbw".into(),
            username: "ChiefTrader".into(),
            author_name: "首席操盘手".into(),
            avatar_url: Some("https://public.bnbstatic.com/avatar.png".into()),
            alerts_enabled: true,
            phone_call_enabled: false,
            last_seen_post_id: None,
            last_seen_post_ts: None,
            added_at_ms: 1_000,
        };
        store
            .upsert_watched_square_creator(&creator)
            .expect("upsert creator");
        assert!(store
            .update_watched_square_creator_seen("WEc4e46eVUwRtGZD1djJbw", "394922678479415", 1_796_307_869)
            .expect("update seen"));

        // Re-upserting creator settings with None seen fields must preserve existing seen baseline
        store
            .upsert_watched_square_creator(&WatchedSquareCreatorRecord {
                phone_call_enabled: true,
                ..creator.clone()
            })
            .expect("upsert toggle");
        let creators = store.list_watched_square_creators().expect("list creators");
        assert_eq!(creators.len(), 1);
        assert!(creators[0].phone_call_enabled);
        assert_eq!(creators[0].last_seen_post_id.as_deref(), Some("394922678479415"));
        assert_eq!(creators[0].last_seen_post_ts, Some(1_796_307_869));

        // Bookmark toggle add & remove
        let added = store
            .toggle_square_bookmark("394922678479415", r#"{"id":"394922678479415"}"#)
            .expect("bookmark add");
        assert!(added);
        assert_eq!(store.list_square_bookmark_jsons().unwrap().len(), 1);
        let removed = store
            .toggle_square_bookmark("394922678479415", r#"{"id":"394922678479415"}"#)
            .expect("bookmark remove");
        assert!(!removed);
        assert!(store.list_square_bookmark_jsons().unwrap().is_empty());

        // Cached posts upsert & newest-first query
        store
            .upsert_square_cached_posts(&[
                ("p1".into(), "a1".into(), 100, r#"{"id":"p1"}"#.into()),
                ("p2".into(), "a1".into(), 200, r#"{"id":"p2"}"#.into()),
            ])
            .expect("cache posts");
        let cached = store.list_square_cached_post_jsons(10).expect("list cached");
        assert_eq!(cached.len(), 2);
        assert!(cached[0].contains("p2"));

        store
            .remove_watched_square_creator("WEc4e46eVUwRtGZD1djJbw")
            .expect("remove creator");
        assert!(!store
            .update_watched_square_creator_seen("WEc4e46eVUwRtGZD1djJbw", "p9", 999)
            .expect("no resurrect"));
        assert!(!secret_storage_backend_name().is_empty());
    }

    #[test]
    fn test_reopen_existing_db_preserves_settings_secrets_traders_and_rules_across_upgrades() {
        let dir = tempfile::tempdir().expect("tempdir");
        let key_path = dir.path().join(".bcm_v2.master.key");
        let db_path = dir.path().join("bcm_v2.sqlite3");

        {
            let cipher =
                Arc::new(LocalKeyAeadCipher::from_or_create_key_file(&key_path).expect("key1"));
            let store = Storage::open(&db_path, cipher).expect("open initial store");
            let settings = AppSettings {
                voice_phone_enabled: true,
                phone_cooldown_secs: 420,
                feishu_enabled: true,
                ..AppSettings::default()
            };
            store.save_settings(&settings).expect("save settings");
            store
                .set_secret("pushplus_token", "pp_upgrade_survive_8888")
                .expect("save secret");
            store
                .upsert_watched_trader(&WatchedTraderRecord {
                    portfolio_id: "trader-upgrade-1".into(),
                    nickname: "SteadyAlpha".into(),
                    avatar_url: None,
                    tier: WatchTier::VipSubSecond,
                    alerts_enabled: true,
                    phone_call_enabled: true,
                    added_at_ms: 123_456,
                })
                .expect("save watched trader");
            store
                .upsert_price_alert_rule(&PriceAlertRule {
                    id: "rule-upgrade-1".into(),
                    symbol: "BTCUSDT".into(),
                    condition: bcm_anomaly::PriceCondition::CrossAbove,
                    target_price: 120_000.0,
                    note: "突破均线提醒".into(),
                    one_shot: false,
                    phone_call_enabled: true,
                    enabled: true,
                    triggered_at_ms: None,
                    created_at_ms: 123_456,
                })
                .expect("save price alert rule");
        }

        // Simulate app restart after an in-app online update opening the same %APPDATA% DB
        let cipher_reopened =
            Arc::new(LocalKeyAeadCipher::from_or_create_key_file(&key_path).expect("key2"));
        let reopened = Storage::open(&db_path, cipher_reopened).expect("reopen upgraded store");
        let loaded_settings = reopened.load_settings().expect("load settings");
        assert!(loaded_settings.voice_phone_enabled);
        assert_eq!(loaded_settings.phone_cooldown_secs, 420);
        assert!(loaded_settings.feishu_enabled);
        assert_eq!(
            reopened.get_secret("pushplus_token").expect("load secret").as_deref().map(String::as_str),
            Some("pp_upgrade_survive_8888")
        );
        let traders = reopened.list_watched_traders().expect("list traders");
        assert_eq!(traders.len(), 1);
        assert_eq!(traders[0].portfolio_id, "trader-upgrade-1");
        assert_eq!(traders[0].tier, WatchTier::VipSubSecond);
        let rules = reopened.list_price_alert_rules().expect("list rules");
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].id, "rule-upgrade-1");
        assert_eq!(rules[0].target_price, 120_000.0);
    }

    #[test]
    fn test_legacy_db_migrates_popup_enabled_default_off_once_then_preserves_opt_in() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("legacy_popup.sqlite3");

        // Simulate pre-v0.4.7 database at user_version = 0 with legacy popup_enabled = true
        {
            let conn = Connection::open(&db_path).expect("raw open");
            conn.execute_batch(
                "
                CREATE TABLE kv_settings (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    json TEXT NOT NULL
                );
                ",
            )
            .expect("create legacy table");
            let legacy_json = serde_json::to_string(&AppSettings {
                popup_enabled: true,
                tts_enabled: true,
                ..AppSettings::default()
            })
            .expect("serialize");
            conn.execute("INSERT INTO kv_settings (id, json) VALUES (1, ?1)", params![legacy_json])
                .expect("insert legacy settings");
        }

        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher.clone()).expect("open migrated store");
        let loaded = store.load_settings().expect("load migrated settings");
        assert!(
            !loaded.popup_enabled,
            "One-time migration must reset legacy popup_enabled=true to false"
        );

        // Manually enabling popups afterwards must persist across future restarts
        store
            .save_settings(&AppSettings {
                popup_enabled: true,
                ..loaded
            })
            .expect("save user opt-in");
        drop(store);

        let reopened = Storage::open(&db_path, cipher).expect("reopen after opt-in");
        let loaded_after = reopened.load_settings().expect("load opt-in");
        assert!(
            loaded_after.popup_enabled,
            "Manual popup_enabled=true must persist once user_version >= 1"
        );
    }

    #[test]
    fn test_strategy_state_roundtrip_and_persistence() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("strategy.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher).expect("open");
        assert!(store.load_strategy_state().expect("empty load").is_none());

        store
            .save_strategy_state(r#"{"auto_enabled":true}"#, r#"{"equity_usdt":1050.0}"#)
            .expect("save strategy state");
        let loaded = store.load_strategy_state().expect("load").expect("present");
        assert!(loaded.0.contains("auto_enabled"));
        assert!(loaded.1.contains("1050.0"));

        assert!(store.load_meme_sniper_state().expect("empty meme").is_none());
        store
            .save_meme_sniper_state(r#"{"min_score":70}"#, r#"{"equity_usdt":525.0}"#)
            .expect("save meme state");
        let meme_loaded = store.load_meme_sniper_state().expect("load meme").expect("present");
        assert!(meme_loaded.0.contains("70"));
        assert!(meme_loaded.1.contains("525.0"));
    }

    #[test]
    fn test_copy_lobby_cache_roundtrip_and_pruning() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("copy_lobby.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher).expect("open");
        assert!(store
            .load_copy_lobby_cache_json("default")
            .expect("empty load")
            .is_none());

        for i in 0..20_i64 {
            store
                .save_copy_lobby_cache_json(
                    &format!("key-{i}"),
                    &format!(r#"{{"total":{i},"items":[]}}"#),
                    1_000 + i,
                )
                .expect("save cache entry");
        }
        assert!(store
            .load_copy_lobby_cache_json("key-0")
            .expect("pruned oldest")
            .is_none());
        let newest = store
            .load_copy_lobby_cache_json("key-19")
            .expect("load newest")
            .expect("present");
        assert!(newest.contains(r#""total":19"#));
    }

    #[test]
    fn test_alert_logs_rolling_trim_retains_latest_1000_entries() {
        let store = Storage::open_in_memory(platform_cipher_in_memory().expect("cipher"))
            .expect("in memory");

        for i in 0..1050_i64 {
            let ev = AlertEvent {
                id: format!("ev-{i}"),
                category: AlertCategory::MarketAnomaly,
                severity: AlertSeverity::Important,
                cooldown_key: format!("BTCUSDT:{i}"),
                title: format!("Alert {i}"),
                summary: "test".into(),
                symbol: Some("BTCUSDT".into()),
                timestamp_ms: 10_000 + i,
            };
            store.append_alert(&ev, &[]).expect("append alert");
        }

        let all = store.list_alerts(1200).expect("list alerts");
        assert_eq!(all.len(), 1000, "alert_logs must cap at 1000 entries");
        assert_eq!(all[0].event.id, "ev-1049");
        assert_eq!(all[999].event.id, "ev-50");
    }

    #[test]
    fn test_storage_sets_busy_timeout_and_recovers_corrupt_db_and_wal() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("resilient.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");

        // 1) Healthy DB must configure busy_timeout >= 5000ms and tolerate concurrent write locks
        let store = Storage::open(&db_path, cipher.clone()).expect("open healthy");
        {
            let conn = store.lock_conn().expect("lock");
            let busy_ms: i64 = conn
                .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
                .expect("query busy_timeout");
            assert!(busy_ms >= 5000, "expected busy_timeout >= 5000ms, got {busy_ms}");
        }
        drop(store);

        let db_path_thread = db_path.clone();
        let holder = std::thread::spawn(move || {
            let conn = Connection::open(&db_path_thread).expect("raw lock conn");
            conn.execute_batch("BEGIN IMMEDIATE;").expect("begin immediate");
            std::thread::sleep(std::time::Duration::from_millis(250));
            conn.execute_batch("COMMIT;").expect("commit");
        });
        std::thread::sleep(std::time::Duration::from_millis(40));
        let concurrent_store = Storage::open(&db_path, cipher.clone())
            .expect("Storage::open must wait out brief write lock via busy_timeout");
        concurrent_store
            .save_settings(&AppSettings {
                tts_enabled: false,
                ..AppSettings::default()
            })
            .expect("save under/after brief lock");
        holder.join().expect("holder thread");
        drop(concurrent_store);

        // 2) Corrupt main DB + corrupt -wal must be quarantined with timestamp and rebuilt cleanly
        let wal_path = std::path::PathBuf::from(format!("{}-wal", db_path.display()));
        std::fs::write(&db_path, b"CORRUPTED_NON_SQLITE_HEADER_BYTES").expect("corrupt db");
        std::fs::write(&wal_path, b"CORRUPTED_WAL_FRAME_BYTES").expect("corrupt wal");

        let recovered = Storage::open(&db_path, cipher)
            .expect("Storage::open must quarantine corrupt DB/WAL and rebuild clean DB");
        assert_eq!(recovered.load_settings().expect("load clean"), AppSettings::default());
        recovered
            .save_settings(&AppSettings {
                feishu_enabled: true,
                ..AppSettings::default()
            })
            .expect("write after recovery");

        let all_files: Vec<_> = std::fs::read_dir(dir.path())
            .expect("read dir")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            all_files
                .iter()
                .any(|name| name.starts_with("resilient.sqlite3.corrupt.")),
            "corrupted DB must be preserved as timestamped .corrupt. backup, found {:?}",
            all_files
        );

        // 3) Sidecar helper must also quarantine -wal and -shm when present on disk
        let sidecar_dir = tempdir().expect("sidecar tempdir");
        let sdb = sidecar_dir.path().join("sidecar.sqlite3");
        let swal = sqlite_sidecar_path(&sdb, "-wal");
        let sshm = sqlite_sidecar_path(&sdb, "-shm");
        std::fs::write(&sdb, b"db").expect("write db");
        std::fs::write(&swal, b"wal").expect("write wal");
        std::fs::write(&sshm, b"shm").expect("write shm");
        quarantine_corrupt_db_files(&sdb).expect("quarantine sidecars");
        let sidecar_backups: Vec<_> = std::fs::read_dir(sidecar_dir.path())
            .expect("read sidecar dir")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(sidecar_backups.iter().any(|n| n.starts_with("sidecar.sqlite3.corrupt.")));
        assert!(sidecar_backups.iter().any(|n| n.starts_with("sidecar.sqlite3-wal.corrupt.")));
        assert!(sidecar_backups.iter().any(|n| n.starts_with("sidecar.sqlite3-shm.corrupt.")));
    }

    #[test]
    fn test_local_key_aead_cipher_recovers_from_truncated_or_empty_key_file() {
        let dir = tempdir().expect("tempdir");

        // Case A: 0-byte key file left behind by killed create_new()
        let empty_key = dir.path().join("empty.master.key");
        std::fs::write(&empty_key, []).expect("write 0-byte key");
        let cipher_a = LocalKeyAeadCipher::from_or_create_key_file(&empty_key)
            .expect("0-byte key file must be quarantined and regenerated");
        let sealed_a = cipher_a.seal(b"hello-empty").expect("seal");
        assert_eq!(&*cipher_a.open(&sealed_a).expect("open"), b"hello-empty");
        assert_eq!(std::fs::read(&empty_key).expect("read").len(), 32);

        // Case B: truncated 11-byte key file
        let trunc_key = dir.path().join("trunc.master.key");
        std::fs::write(&trunc_key, b"short-bytes").expect("write 11-byte key");
        let cipher_b = LocalKeyAeadCipher::from_or_create_key_file(&trunc_key)
            .expect("truncated key file must be quarantined and regenerated");
        let sealed_b = cipher_b.seal(b"hello-trunc").expect("seal");
        assert_eq!(&*cipher_b.open(&sealed_b).expect("open"), b"hello-trunc");
        assert_eq!(std::fs::read(&trunc_key).expect("read").len(), 32);

        let backups: Vec<_> = std::fs::read_dir(dir.path())
            .expect("read dir")
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt."))
            .collect();
        assert_eq!(backups.len(), 2, "both corrupt key files must be backed up");
    }

    #[test]
    fn test_single_row_json_corruption_skips_bad_row_without_dropping_valid_rows() {
        use bcm_anomaly::{AnomalyKind, PriceCondition};

        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("row_corrupt.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher).expect("open");

        store
            .append_alert(
                &AlertEvent {
                    id: "alert-ok".into(),
                    category: AlertCategory::MarketAnomaly,
                    severity: AlertSeverity::Important,
                    cooldown_key: "BTCUSDT:ok".into(),
                    title: "Valid Alert".into(),
                    summary: "ok".into(),
                    symbol: Some("BTCUSDT".into()),
                    timestamp_ms: 1_000,
                },
                &["FeishuWebhook".into()],
            )
            .expect("append valid alert");
        store
            .upsert_price_alert_rule(&PriceAlertRule {
                id: "rule-ok".into(),
                symbol: "ETHUSDT".into(),
                condition: PriceCondition::CrossAbove,
                target_price: 4_000.0,
                note: "valid".into(),
                phone_call_enabled: false,
                one_shot: true,
                enabled: true,
                triggered_at_ms: None,
                created_at_ms: 1_000,
            })
            .expect("upsert valid rule");
        store
            .append_elf_anomaly(&ElfAnomalyItem {
                id: "elf-ok".into(),
                kind: AnomalyKind::RapidPump,
                symbol: "SOLUSDT".into(),
                is_bullish: true,
                headline: "SOL ok".into(),
                detail: "ok".into(),
                price: 200.0,
                delta_pct: Some(3.0),
                notional_usdt: None,
                phone_triggered: false,
                timestamp_ms: 1_000,
            })
            .expect("append valid elf");

        {
            let conn = store.lock_conn().expect("lock");
            conn.execute(
                "INSERT INTO alert_logs (id, timestamp_ms, event_json, channels_json) VALUES ('alert-bad', 2000, '{bad_json', '[]')",
                [],
            )
            .expect("insert corrupt alert");
            conn.execute(
                "INSERT INTO price_alert_rules (id, created_at_ms, rule_json) VALUES ('rule-bad', 2000, 'not-json')",
                [],
            )
            .expect("insert corrupt rule");
            conn.execute(
                "INSERT INTO elf_anomalies (id, timestamp_ms, item_json) VALUES ('elf-bad', 2000, '[broken')",
                [],
            )
            .expect("insert corrupt elf");
        }

        let alerts = store.list_alerts(10).expect("list_alerts must skip corrupt row");
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].event.id, "alert-ok");

        let rules = store
            .list_price_alert_rules()
            .expect("list_price_alert_rules must skip corrupt row");
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].id, "rule-ok");

        let marked_corrupt = store
            .mark_price_alert_rule_triggered("rule-bad", true, 3_000)
            .expect("mark_price_alert_rule_triggered must skip corrupt row instead of failing");
        assert!(!marked_corrupt);

        let elfs = store
            .list_elf_anomalies(10)
            .expect("list_elf_anomalies must skip corrupt row");
        assert_eq!(elfs.len(), 1);
        assert_eq!(elfs[0].id, "elf-ok");
    }

    #[test]
    fn test_list_alerts_clamps_extreme_limit_and_prunes_square_bookmarks() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("cap.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open_in_memory(cipher).expect("in-memory");
        let ev = AlertEvent {
            id: "a1".into(),
            category: AlertCategory::TraderAction,
            severity: AlertSeverity::Info,
            cooldown_key: "ck".into(),
            title: "t".into(),
            summary: "s".into(),
            symbol: Some("BTCUSDT".into()),
            timestamp_ms: 1_000,
        };
        store.append_alert(&ev, &[]).expect("append");
        // #265: usize::MAX must clamp to 500 instead of overflowing i64 SQL parameter
        let alerts = store.list_alerts(usize::MAX).expect("clamped list_alerts");
        assert_eq!(alerts.len(), 1);

        for i in 0..505 {
            store
                .toggle_square_bookmark(&format!("post-{i}"), &format!(r#"{{"id":"post-{i}"}}"#))
                .expect("bookmark");
        }
        let rows = store.list_square_bookmark_jsons().expect("list bookmarks");
        assert_eq!(rows.len(), 500, "square bookmarks must prune cleanly to cap 500");
    }

    #[test]
    fn test_toggle_square_bookmark_is_transactional_and_propagates_prune_error() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("bookmark_tx.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher).expect("open");

        for i in 0..500 {
            store
                .toggle_square_bookmark(&format!("post-{i}"), &format!(r#"{{"id":"post-{i}"}}"#))
                .expect("seed bookmark");
        }

        {
            let conn = store.lock_conn().expect("lock");
            conn.execute_batch(
                "CREATE TRIGGER block_bookmark_prune
                 BEFORE DELETE ON square_bookmarks
                 BEGIN
                     SELECT RAISE(ABORT, 'simulated prune failure');
                 END;",
            )
            .expect("create trigger");
        }

        let err = store
            .toggle_square_bookmark("post-500", r#"{"id":"post-500"}"#)
            .expect_err("prune failure must propagate from toggle_square_bookmark");
        assert!(
            err.to_string().contains("simulated prune failure"),
            "unexpected error: {err}"
        );
        assert!(
            !store
                .is_square_bookmarked("post-500")
                .expect("query bookmarked"),
            "failed prune must roll back the inserted bookmark atomically"
        );
    }

    #[test]
    fn test_list_watched_traders_corrupted_tier_defaults_to_standard_silent() {
        use bcm_core::WatchTier;

        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("tier_corrupt.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher).expect("open");

        store
            .upsert_watched_trader(&WatchedTraderRecord {
                portfolio_id: "5108371059752839168".into(),
                nickname: "测试交易员".into(),
                avatar_url: None,
                tier: WatchTier::StandardSilent,
                alerts_enabled: false,
                phone_call_enabled: false,
                added_at_ms: 1_000,
            })
            .expect("insert trader");

        let raw_conn = Connection::open(&db_path).expect("raw sqlite");
        raw_conn
            .execute(
                "UPDATE watched_traders SET tier = '\"CorruptedTier\"' WHERE portfolio_id = '5108371059752839168'",
                [],
            )
            .expect("corrupt tier");

        let traders = store.list_watched_traders().expect("list_watched_traders");
        assert_eq!(traders.len(), 1);
        assert_eq!(
            traders[0].tier,
            WatchTier::StandardSilent,
            "corrupted tier must fail safely to StandardSilent instead of promoting to VipSubSecond"
        );
    }

    #[test]
    fn test_master_key_read_failure_does_not_quarantine_or_overwrite_existing_key() {
        let dir = tempdir().expect("tempdir");
        let key_path = dir.path().join(".master.key");
        let initial_bytes = [0x42u8; 32];
        std::fs::write(&key_path, initial_bytes).expect("write valid key");

        // Hold an exclusive lock (Windows) or remove read perms (Unix) so std::fs::read fails transiently
        #[cfg(windows)]
        let _locked_handle = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(0)
                .open(&key_path)
                .expect("open exclusive lock on key")
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o000))
                .expect("chmod 000");
        }

        let res = LocalKeyAeadCipher::from_or_create_key_file(&key_path);
        assert!(
            matches!(res, Err(StorageError::Sqlite(_))),
            "transient read failure must return StorageError::Sqlite rather than regenerating or failing with decrypt error"
        );

        #[cfg(windows)]
        drop(_locked_handle);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600));
        }

        // Original 32-byte key file must remain intact with zero .corrupt backups
        assert_eq!(std::fs::read(&key_path).expect("read original key"), initial_bytes);
        let backups: Vec<_> = std::fs::read_dir(dir.path())
            .expect("read dir")
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt."))
            .collect();
        assert!(backups.is_empty(), "transient read error must never quarantine key");
    }

    #[test]
    fn test_non_hardlink_fallback_uses_lock_and_preserves_existing_key() {
        let dir = tempdir().expect("tempdir");
        let key_path = dir.path().join("fallback.master.key");

        let c1 = LocalKeyAeadCipher::from_or_create_key_file_with_options_and_status(&key_path, false)
            .expect("create key via lock fallback");
        assert!(c1.created_new_key);
        let sealed = c1.cipher.seal(b"fallback-secret").expect("seal");

        let c2 = LocalKeyAeadCipher::from_or_create_key_file_with_options_and_status(&key_path, false)
            .expect("reopen existing key via lock fallback");
        assert!(!c2.created_new_key);
        assert_eq!(&*c2.cipher.open(&sealed).expect("open"), b"fallback-secret");
        let lock_sentinel = dir.path().join("fallback.master.key.lock");
        if lock_sentinel.exists() {
            let f = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&lock_sentinel)
                .expect("open sentinel lock");
            f.try_lock().expect("lock sentinel must be released after creation");
        }

        // Reject saving an unbacked redacted `***@` placeholder when no secret exists
        let db_path = dir.path().join("unbacked_proxy.sqlite3");
        let store = Storage::open(&db_path, platform_cipher_in_memory().expect("cipher"))
            .expect("open store");
        let err = store.save_settings(&AppSettings {
            proxy_mode: ProxyMode::CustomProxy {
                url: "https://***@proxy.example.com:8443".into(),
            },
            ..AppSettings::default()
        });
        assert!(
            matches!(err, Err(StorageError::SecretEncryptFailed)),
            "unbacked redacted proxy placeholder must be rejected: {err:?}"
        );
    }

    #[test]
    fn test_custom_proxy_credentials_are_sealed_out_of_kv_settings() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("proxy_secret.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher.clone()).expect("open");

        let proxy_url = "https://alice:s3cr3t_pass@proxy.example.com:8443";
        let settings = AppSettings {
            proxy_mode: ProxyMode::CustomProxy {
                url: proxy_url.to_string(),
            },
            ..AppSettings::default()
        };
        store.save_settings(&settings).expect("save settings");

        // Raw kv_settings JSON on disk MUST NOT contain plaintext proxy username or password
        let raw_conn = Connection::open(&db_path).expect("raw conn");
        let raw_json: String = raw_conn
            .query_row("SELECT json FROM kv_settings WHERE id = 1", [], |r| r.get(0))
            .expect("read raw kv_settings");
        assert!(
            !raw_json.contains("alice") && !raw_json.contains("s3cr3t_pass"),
            "kv_settings must not store plaintext proxy credentials: {raw_json}"
        );
        drop(store);

        // Re-opening must restore full proxy URL cleanly via encrypted secrets table
        let reopened = Storage::open(&db_path, cipher).expect("reopen");
        let loaded = reopened.load_settings().expect("load settings");
        assert_eq!(
            loaded.proxy_mode,
            ProxyMode::CustomProxy {
                url: proxy_url.to_string(),
            }
        );
    }

    #[test]
    fn test_trader_snapshots_prune_on_unwatch_and_cap_unwatched_entries() {
        use bcm_core::WatchTier;

        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("snapshots_prune.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher).expect("open");

        store
            .upsert_watched_trader(&WatchedTraderRecord {
                portfolio_id: "watched-1".into(),
                nickname: "监控甲".into(),
                avatar_url: None,
                tier: WatchTier::VipSubSecond,
                alerts_enabled: true,
                phone_call_enabled: false,
                added_at_ms: 1_000,
            })
            .expect("upsert watched-1");
        store
            .save_trader_snapshot_json("watched-1", r#"{"portfolio_id":"watched-1"}"#)
            .expect("save watched-1 snap");

        store
            .upsert_watched_trader(&WatchedTraderRecord {
                portfolio_id: "watched-2".into(),
                nickname: "监控乙".into(),
                avatar_url: None,
                tier: WatchTier::StandardSilent,
                alerts_enabled: false,
                phone_call_enabled: false,
                added_at_ms: 2_000,
            })
            .expect("upsert watched-2");
        store
            .save_trader_snapshot_json("watched-2", r#"{"portfolio_id":"watched-2"}"#)
            .expect("save watched-2 snap");

        // Unwatching watched-2 must remove its snapshot row too
        store
            .remove_watched_trader("watched-2")
            .expect("remove watched-2");
        assert_eq!(
            store
                .load_trader_snapshot_json("watched-2")
                .expect("load watched-2"),
            None,
            "unwatching a trader must remove its trader_snapshots row"
        );

        // Saving 28 unwatched snapshots must cap unwatched rows while preserving watched-1
        for i in 0..28 {
            let pid = format!("unwatched-{i}");
            store
                .save_trader_snapshot_json(&pid, &format!(r#"{{"portfolio_id":"{pid}"}}"#))
                .expect("save unwatched snap");
        }
        assert!(
            store
                .load_trader_snapshot_json("watched-1")
                .expect("load watched-1")
                .is_some(),
            "watched trader snapshot must never be evicted by unwatched LRU cap"
        );
        let raw_conn = Connection::open(&db_path).expect("raw sqlite");
        let total_rows: i64 = raw_conn
            .query_row("SELECT COUNT(*) FROM trader_snapshots", [], |r| r.get(0))
            .expect("count snapshots");
        assert!(
            total_rows <= 21,
            "unwatched trader_snapshots must be bounded (1 watched + <=20 unwatched), got {total_rows}"
        );
        let idx_count: i64 = raw_conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_price_alert_rules_created_desc'",
                [],
                |r| r.get(0),
            )
            .expect("check index");
        assert_eq!(idx_count, 1, "idx_price_alert_rules_created_desc must exist");
        let wal_limit: i64 = store
            .lock_conn()
            .expect("lock")
            .query_row("PRAGMA journal_size_limit", [], |r| r.get(0))
            .expect("query journal_size_limit");
        assert_eq!(wal_limit, 67_108_864);
        store
            .wal_checkpoint_truncate()
            .expect("wal_checkpoint_truncate must succeed");
    }

    #[test]
    fn test_schema_migration_transaction_and_higher_version_detection() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("schema_migration.sqlite3");
        {
            let raw = Connection::open(&db_path).expect("raw sqlite");
            raw.execute_batch(
                "
                CREATE TABLE kv_settings (id INTEGER PRIMARY KEY CHECK (id = 1), json TEXT NOT NULL);
                INSERT INTO kv_settings (id, json) VALUES (1, '{\"popup_enabled\":true}');
                PRAGMA user_version = 0;
                ",
            )
            .expect("seed legacy v0 db");
        }
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher.clone()).expect("open migrated");
        assert!(store.newer_schema_version().is_none());
        let settings = store.load_settings().expect("load migrated settings");
        assert!(!settings.popup_enabled);
        drop(store);

        {
            let raw = Connection::open(&db_path).expect("raw sqlite");
            let ver: i64 = raw
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .expect("read user_version");
            assert_eq!(ver, CURRENT_SCHEMA_VERSION);
            raw.execute_batch("PRAGMA user_version = 99;")
                .expect("bump user_version");
        }
        let newer = Storage::open(&db_path, cipher).expect("open newer schema db");
        assert_eq!(newer.newer_schema_version(), Some(99));
        assert_eq!(
            newer
                .reclaim_freelist_if_needed(0, 64)
                .expect("reclaim skips newer schema"),
            0
        );
    }

    #[test]
    fn test_load_settings_retains_custom_proxy_on_decrypt_failure_and_missing_secret() {
        struct ToggleFailCipher {
            fail_open: std::sync::atomic::AtomicBool,
        }
        impl SecretCipher for ToggleFailCipher {
            fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, StorageError> {
                Ok(plaintext.to_vec())
            }
            fn open(&self, ciphertext: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>, StorageError> {
                if self.fail_open.load(Ordering::SeqCst) {
                    return Err(StorageError::SecretDecryptFailed);
                }
                Ok(zeroize::Zeroizing::new(ciphertext.to_vec()))
            }
        }

        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("custom_proxy_decrypt_fail.sqlite3");
        let cipher = Arc::new(ToggleFailCipher {
            fail_open: std::sync::atomic::AtomicBool::new(false),
        });
        let store = Storage::open(&db_path, cipher.clone()).expect("open");
        let custom = AppSettings {
            proxy_mode: ProxyMode::CustomProxy {
                url: "socks5h://alice:s3cr3t@proxy.example.com:1080".into(),
            },
            ..AppSettings::default()
        };
        store.save_settings(&custom).expect("save custom proxy");

        // 1. Decrypt failure must NOT silently downgrade proxy_mode to DirectFirstAuto
        cipher.fail_open.store(true, Ordering::SeqCst);
        let after_decrypt_fail = store.load_settings().expect("load_settings must not fail hard");
        assert_eq!(
            after_decrypt_fail.proxy_mode,
            ProxyMode::CustomProxy {
                url: "socks5h://***@proxy.example.com:1080".into(),
            },
            "decrypt failure must retain redacted CustomProxy instead of downgrading to DirectFirstAuto"
        );
        drop(store);

        // 2. Missing secret row in secrets table must also retain redacted CustomProxy
        let raw = Connection::open(&db_path).expect("raw conn");
        raw.execute("DELETE FROM secrets WHERE key = 'custom_proxy_url'", [])
            .expect("delete custom_proxy_url");
        drop(raw);

        cipher.fail_open.store(false, Ordering::SeqCst);
        let reopened = Storage::open(&db_path, cipher).expect("reopen");
        let after_missing = reopened.load_settings().expect("load_settings with missing secret");
        assert_eq!(
            after_missing.proxy_mode,
            ProxyMode::CustomProxy {
                url: "socks5h://***@proxy.example.com:1080".into(),
            },
            "missing custom_proxy_url secret must retain redacted CustomProxy instead of downgrading to DirectFirstAuto"
        );
    }

    #[test]
    fn test_save_settings_rolls_back_kv_settings_when_secrets_write_fails() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("tx_rollback.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher).expect("open");

        // Seed initial clean settings
        let initial = AppSettings {
            proxy_mode: ProxyMode::DirectFirstAuto,
            ..Default::default()
        };
        store.save_settings(&initial).expect("initial save");

        // Force failure on secrets write to simulate mid-save disk/IO error
        {
            let conn = store.lock_conn().expect("lock");
            conn.execute_batch(
                "CREATE TRIGGER fail_secrets_insert BEFORE INSERT ON secrets
                 BEGIN SELECT RAISE(ABORT, 'simulated disk full'); END;",
            )
            .expect("create trigger");
        }

        let next = AppSettings {
            proxy_mode: ProxyMode::CustomProxy {
                url: "http://user:pass@127.0.0.1:7890".into(),
            },
            ..Default::default()
        };
        let err = store
            .save_settings(&next)
            .expect_err("secrets write failure must abort save_settings");
        assert!(err.to_string().contains("simulated disk full") || matches!(err, StorageError::Sqlite(_)));

        // kv_settings row itself must be rolled back to initial DirectFirstAuto, NOT half-written with ***@
        let raw_kv: String = {
            let conn = store.lock_conn().expect("lock");
            conn.query_row("SELECT json FROM kv_settings WHERE id = 1", [], |r| r.get(0))
                .expect("read kv_settings")
        };
        assert!(
            !raw_kv.contains("***@") && !raw_kv.contains("custom_proxy"),
            "kv_settings must be rolled back atomically when secrets write fails, got: {raw_kv}"
        );
        let loaded = store.load_settings().expect("load after rollback");
        assert_eq!(loaded.proxy_mode, ProxyMode::DirectFirstAuto);
    }

    #[test]
    fn test_schema_v2_migration_and_upsert_scrub_untrusted_avatar_urls() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("dirty_avatars_v1.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher.clone()).expect("init db");

        // Seed dirty legacy rows directly via SQLite and revert user_version to 1 to simulate upgrade
        {
            let conn = store.lock_conn().expect("lock");
            conn.execute_batch(
                "
                INSERT INTO watched_square_creators (
                    author_id, username, author_name, avatar_url, alerts_enabled,
                    phone_call_enabled, last_seen_post_id, last_seen_post_ts, added_at_ms
                ) VALUES
                    ('dirty_http', 'u1', 'DirtyHttp', 'http://public.bnbstatic.com/plain.png', 1, 0, NULL, NULL, 100),
                    ('dirty_default', 'u2', 'DirtyDefault', 'https://bin.bnbstatic.com/static/content/static-sources/square-default-avatar.png', 1, 0, NULL, NULL, 200),
                    ('dirty_host', 'u3', 'DirtyHost', 'https://evil.tracker.example/pixel.png', 1, 0, NULL, NULL, 300),
                    ('good_cdn', 'u4', 'GoodCdn', '//public.bnbstatic.com/good.png', 1, 0, NULL, NULL, 400);
                INSERT INTO watched_traders (
                    portfolio_id, nickname, avatar_url, tier, alerts_enabled, phone_call_enabled, added_at_ms
                ) VALUES
                    ('p_dirty', 'TraderDirty', 'http://evil.example/a.png', '\"StandardSilent\"', 1, 0, 100),
                    ('p_good', 'TraderGood', 'https://public-1306379396.file.myqcloud.com/image/pgc/ok.png', '\"VipSubSecond\"', 1, 0, 200);
                PRAGMA user_version = 1;
                ",
            )
            .expect("seed v1 dirty avatars");
        }
        drop(store);

        let migrated = Storage::open(&db_path, cipher).expect("reopen with v2 migration");
        let creators = migrated.list_watched_square_creators().expect("list creators");
        assert_eq!(creators.len(), 4);
        assert_eq!(creators[0].avatar_url, None);
        assert_eq!(creators[1].avatar_url, None);
        assert_eq!(creators[2].avatar_url, None);
        assert_eq!(
            creators[3].avatar_url.as_deref(),
            Some("https://public.bnbstatic.com/good.png")
        );

        let traders = migrated.list_watched_traders().expect("list traders");
        assert_eq!(traders.len(), 2);
        let p_dirty = traders.iter().find(|t| t.portfolio_id == "p_dirty").unwrap();
        let p_good = traders.iter().find(|t| t.portfolio_id == "p_good").unwrap();
        assert_eq!(p_dirty.avatar_url, None);
        assert_eq!(
            p_good.avatar_url.as_deref(),
            Some("https://public-1306379396.file.myqcloud.com/image/pgc/ok.png")
        );

        // Even if a dirty avatar_url were present in DB without migration, upsert with None must NOT retain it
        {
            let conn = migrated.lock_conn().expect("lock");
            conn.execute(
                "UPDATE watched_square_creators SET avatar_url = 'http://evil.example/legacy.png' WHERE author_id = 'dirty_http'",
                [],
            )
            .expect("inject dirty url");
        }
        migrated
            .upsert_watched_square_creator(&WatchedSquareCreatorRecord {
                author_id: "dirty_http".into(),
                username: "u1".into(),
                author_name: "DirtyHttp".into(),
                avatar_url: None,
                alerts_enabled: false,
                phone_call_enabled: false,
                last_seen_post_id: None,
                last_seen_post_ts: None,
                added_at_ms: 100,
            })
            .expect("upsert clears dirty avatar");
        let after_upsert = migrated.list_watched_square_creators().expect("list after upsert");
        let dirty_row = after_upsert.iter().find(|c| c.author_id == "dirty_http").unwrap();
        assert_eq!(
            dirty_row.avatar_url, None,
            "upsert with None must never coalesce-preserve dirty legacy avatar_url"
        );
        // Valid avatar_url IS preserved on upsert with None (e.g. manual re-add)
        migrated
            .upsert_watched_square_creator(&WatchedSquareCreatorRecord {
                author_id: "good_cdn".into(),
                username: "u4".into(),
                author_name: "GoodCdn".into(),
                avatar_url: None,
                alerts_enabled: true,
                phone_call_enabled: true,
                last_seen_post_id: None,
                last_seen_post_ts: None,
                added_at_ms: 400,
            })
            .expect("upsert preserves valid avatar");
        let after_good = migrated.list_watched_square_creators().expect("list after good");
        let good_row = after_good.iter().find(|c| c.author_id == "good_cdn").unwrap();
        assert_eq!(
            good_row.avatar_url.as_deref(),
            Some("https://public.bnbstatic.com/good.png")
        );

        // Even if raw untrusted URLs are injected directly into SQLite after migration,
        // list_watched_* read paths must sanitize them out instead of leaking dirty URLs.
        {
            let conn = migrated.lock_conn().expect("lock");
            conn.execute_batch(
                "
                UPDATE watched_square_creators SET avatar_url = 'https://evil.read-bypass.example/a.png' WHERE author_id = 'dirty_host';
                UPDATE watched_traders SET avatar_url = 'http://evil.read-bypass.example/t.png' WHERE portfolio_id = 'p_dirty';
                ",
            )
            .expect("inject raw dirty rows");
        }
        let read_creators = migrated.list_watched_square_creators().expect("list creators");
        assert_eq!(
            read_creators.iter().find(|c| c.author_id == "dirty_host").unwrap().avatar_url,
            None,
            "Storage::list_watched_square_creators must sanitize dirty avatar_url on read"
        );
        let read_traders = migrated.list_watched_traders().expect("list traders");
        assert_eq!(
            read_traders.iter().find(|t| t.portfolio_id == "p_dirty").unwrap().avatar_url,
            None,
            "Storage::list_watched_traders must sanitize dirty avatar_url on read"
        );
    }

    #[test]
    fn test_incremental_auto_vacuum_and_freelist_reclamation() {
        let dir = tempdir().expect("tempdir");
        let fresh_path = dir.path().join("fresh_vacuum.sqlite3");
        let cipher = platform_cipher_for_db(&fresh_path).expect("cipher");
        let fresh_store = Storage::open(&fresh_path, cipher.clone()).expect("open fresh");
        let fresh_mode: i64 = fresh_store
            .lock_conn()
            .expect("lock")
            .query_row("PRAGMA auto_vacuum;", [], |r| r.get(0))
            .expect("query auto_vacuum");
        assert_eq!(fresh_mode, 2, "fresh DB must enable auto_vacuum = INCREMENTAL (2)");

        // Legacy DB created with auto_vacuum = NONE (0) should migrate to INCREMENTAL (2)
        let legacy_path = dir.path().join("legacy_vacuum.sqlite3");
        {
            let raw = Connection::open(&legacy_path).expect("raw sqlite");
            raw.execute_batch(
                "
                PRAGMA auto_vacuum = NONE;
                CREATE TABLE kv_settings (id INTEGER PRIMARY KEY CHECK (id = 1), json TEXT NOT NULL);
                INSERT INTO kv_settings (id, json) VALUES (1, '{}');
                ",
            )
            .expect("seed legacy db");
        }
        let legacy_store = Storage::open(&legacy_path, cipher).expect("open legacy");
        let migrated_mode: i64 = legacy_store
            .lock_conn()
            .expect("lock")
            .query_row("PRAGMA auto_vacuum;", [], |r| r.get(0))
            .expect("query migrated auto_vacuum");
        assert_eq!(
            migrated_mode, 2,
            "existing legacy DB must migrate to auto_vacuum = INCREMENTAL (2)"
        );

        // Generate significant freelist pages by inserting and deleting bulky cached snapshots
        let big_payload = "x".repeat(8192);
        for i in 0..80 {
            let pid = format!("temp-snap-{i}");
            legacy_store
                .save_trader_snapshot_json(&pid, &format!(r#"{{"portfolio_id":"{pid}","pad":"{big_payload}"}}"#))
                .expect("insert snapshot");
        }
        {
            let conn = legacy_store.lock_conn().expect("lock");
            conn.execute("DELETE FROM trader_snapshots;", [])
                .expect("delete all snapshots");
        }
        let freelist_before = legacy_store.freelist_count().expect("freelist before");
        assert!(
            freelist_before > 10,
            "expected >10 freelist pages after bulk delete, got {freelist_before}"
        );
        let reclaimed = legacy_store
            .reclaim_freelist_if_needed(1, 512)
            .expect("reclaim freelist");
        assert!(reclaimed > 0, "expected reclaimed pages > 0, got {reclaimed}");
        let freelist_after = legacy_store.freelist_count().expect("freelist after");
        assert!(
            freelist_after < freelist_before,
            "freelist_after ({freelist_after}) must be < freelist_before ({freelist_before})"
        );
    }

    #[test]
    fn test_wal_autocheckpoint_and_busy_checkpoint_handling() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("wal_checkpoint_busy.sqlite3");
        let wal_path = dir.path().join("wal_checkpoint_busy.sqlite3-wal");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher.clone()).expect("open storage");

        let autocheckpoint: i64 = store
            .lock_conn()
            .expect("lock")
            .query_row("PRAGMA wal_autocheckpoint;", [], |r| r.get(0))
            .expect("query wal_autocheckpoint");
        assert_eq!(
            autocheckpoint, SQLITE_WAL_AUTOCHECKPOINT_PAGES,
            "init_connection_classified must explicitly configure PRAGMA wal_autocheckpoint"
        );

        // Seed initial data so WAL exists and has committed frames.
        store
            .save_trader_snapshot_json("snap-1", r#"{"portfolio_id":"snap-1"}"#)
            .expect("save initial snapshot");

        // Hold an open read snapshot on a separate connection so TRUNCATE cannot reset the WAL.
        let reader = Connection::open(&db_path).expect("open reader");
        reader
            .execute_batch("BEGIN; SELECT COUNT(*) FROM trader_snapshots;")
            .expect("begin reader snapshot");

        // Write additional data after the reader snapshot started so WAL advances past reader mark.
        let pad = "w".repeat(4096);
        for i in 0..8 {
            store
                .save_trader_snapshot_json(
                    &format!("snap-after-{i}"),
                    &format!(r#"{{"portfolio_id":"snap-after-{i}","pad":"{pad}"}}"#),
                )
                .expect("write post-snapshot row");
        }
        assert!(
            wal_path.exists() && std::fs::metadata(&wal_path).expect("wal meta").len() > 0,
            "WAL file must be non-empty before checkpoint"
        );

        let busy_err = store
            .wal_checkpoint_truncate()
            .expect_err("wal_checkpoint_truncate must return Err when WAL reader blocks truncation");
        assert!(
            busy_err.to_string().contains("busy"),
            "error should explain busy WAL lock contention, got: {busy_err}"
        );

        // Transient contention: release the reader snapshot after attempt 1's busy_timeout (100ms)
        // expires so recovery specifically exercises the multi-attempt retry loop.
        let (tx, rx) = std::sync::mpsc::channel();
        let reader_handle = std::thread::spawn(move || {
            let _ = rx.recv();
            std::thread::sleep(Duration::from_millis(140));
            let _ = reader.execute_batch("COMMIT;");
        });
        tx.send(()).expect("signal reader release");
        store
            .wal_checkpoint_truncate()
            .expect("wal_checkpoint_truncate must succeed once transient reader releases");
        reader_handle.join().expect("reader thread joined");
        let wal_len_after = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
        assert_eq!(
            wal_len_after, 0,
            "WAL file must be truncated to 0 bytes after successful checkpoint"
        );

        // Dropping Storage must perform a best-effort fallback WAL truncate checkpoint.
        store
            .save_trader_snapshot_json("snap-drop", &format!(r#"{{"pad":"{pad}"}}"#))
            .expect("write before drop");
        assert!(
            std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0) > 0,
            "WAL should be non-empty before Storage drop"
        );
        drop(store);
        let wal_len_after_drop = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
        assert_eq!(
            wal_len_after_drop, 0,
            "Drop for Storage must truncate WAL when uncontended"
        );
    }

    #[test]
    fn test_save_corrupt_backup_preserves_prior_backup_without_overwriting() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("backups.sqlite3");
        let store = Storage::open(&db_path, platform_cipher_for_db(&db_path).expect("cipher"))
            .expect("open");

        store
            .save_corrupt_backup("kv_settings", r#"{"first":"keep-me"}"#)
            .expect("first backup");
        store
            .save_corrupt_backup("kv_settings", r#"{"second":"preserve-history"}"#)
            .expect("second backup");

        assert_eq!(
            store.load_corrupt_backup("kv_settings").expect("load first"),
            Some(r#"{"first":"keep-me"}"#.to_string()),
            "second corruption must NEVER overwrite initial backup under key 'kv_settings'"
        );
        let conn = store.lock_conn().expect("lock");
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM corrupt_state_backups WHERE key LIKE 'kv_settings%'",
                [],
                |r| r.get(0),
            )
            .expect("count backups");
        assert_eq!(count, 2, "both corrupt backups must be retained");
    }

    #[test]
    fn test_v0_migration_malformed_kv_settings_backs_up_and_does_not_bump_user_version() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("v0_bad_settings.sqlite3");
        {
            let conn = Connection::open(&db_path).expect("raw open");
            conn.execute_batch(
                "
                CREATE TABLE kv_settings (id INTEGER PRIMARY KEY CHECK (id = 1), json TEXT NOT NULL);
                INSERT INTO kv_settings (id, json) VALUES (1, '{corrupt-v0-settings');
                PRAGMA user_version = 0;
                ",
            )
            .expect("seed v0 bad settings");
        }

        let store = Storage::open(&db_path, platform_cipher_for_db(&db_path).expect("cipher"))
            .expect("open must survive malformed v0 kv_settings");
        let ver: i64 = {
            let conn = store.lock_conn().expect("lock");
            conn.query_row("PRAGMA user_version", [], |r| r.get(0))
                .expect("read user_version")
        };
        assert_eq!(
            ver, 0,
            "failed v0->v1 kv_settings migration must NOT falsely mark user_version >= 1"
        );
        let backup = store
            .load_corrupt_backup("kv_settings_v0_migration")
            .expect("load migration backup");
        assert_eq!(backup, Some("{corrupt-v0-settings".to_string()));
    }

    #[test]
    fn test_quarantine_corrupt_db_files_rolls_back_when_sidecar_quarantine_fails() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("torn.sqlite3");
        let wal_path = sqlite_sidecar_path(&db_path, "-wal");
        std::fs::write(&db_path, b"corrupt-main").expect("write db");
        std::fs::write(&wal_path, b"corrupt-wal").expect("write wal");

        let fixed_ts: u128 = 1_700_000_000_000;
        for seq in 0_u32..32 {
            let suffix = if seq == 0 {
                format!(".corrupt.{fixed_ts}")
            } else {
                format!(".corrupt.{fixed_ts}.{seq}")
            };
            let blocker = sqlite_sidecar_path(&wal_path, &suffix);
            std::fs::write(&blocker, b"busy").expect("write blocker");
        }

        let err = quarantine_corrupt_db_files_at(&db_path, fixed_ts)
            .expect_err("must fail when -wal cannot be quarantined");
        assert!(err.to_string().contains("quarantine"));
        assert!(
            db_path.exists() && wal_path.exists(),
            "failed sidecar quarantine must roll back main db_path instead of leaving orphaned -wal"
        );
        let main_backup = sqlite_sidecar_path(&db_path, &format!(".corrupt.{fixed_ts}"));
        assert!(
            !main_backup.exists(),
            "rolled-back main backup file must not remain behind"
        );
    }

    #[test]
    fn test_storage_recovers_from_poisoned_mutex_and_rolls_back_uncommitted_tx() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("poison_recover.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = std::sync::Arc::new(Storage::open(&db_path, cipher).expect("open"));

        store
            .save_corrupt_backup("test_key", r#"{"marker":"clean"}"#)
            .expect("seed initial backup");

        let store_panic = store.clone();
        let handle = std::thread::spawn(move || {
            let conn = store_panic.lock_conn().expect("lock before panic");
            conn.execute_batch(
                "BEGIN; INSERT OR REPLACE INTO corrupt_state_backups (key, raw_json, backed_up_at_ms) VALUES ('test_key', '{\"marker\":\"dirty\"}', 999);",
            )
            .expect("begin uncommitted tx");
            panic!("simulated panic while holding Storage::conn mutex");
        });
        assert!(handle.join().is_err(), "worker thread must panic");

        let recovered_json = store
            .load_corrupt_backup("test_key")
            .expect("lock_conn must recover from poisoned mutex instead of returning Err")
            .expect("backup row must still exist");
        assert!(
            !store.conn.is_poisoned(),
            "lock_conn must clear mutex poison flag after recovery"
        );
        assert!(
            recovered_json.contains("\"clean\""),
            "uncommitted write from panicking thread must be rolled back, got: {recovered_json}"
        );

        store
            .save_corrupt_backup("test_key_after_recover", r#"{"marker":"after_recover"}"#)
            .expect("subsequent writes must succeed after poison recovery");
        let after = store
            .load_corrupt_backup("test_key_after_recover")
            .expect("read after recovery")
            .expect("saved json");
        assert!(after.contains("after_recover"));
    }

    #[test]
    fn test_issue_548_lazy_pruning_skips_delete_under_cap_and_caps_corrupt_backups() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("lazy_prune.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher).expect("open");

        // Install a BEFORE DELETE trigger on square_cached_posts and copy_lobby_cache:
        // under-cap writes MUST NOT trigger any DELETE full-table scan.
        {
            let conn = store.lock_conn().expect("lock");
            conn.execute_batch(
                "CREATE TRIGGER fail_cached_posts_delete
                 BEFORE DELETE ON square_cached_posts
                 BEGIN
                     SELECT RAISE(ABORT, 'unexpected delete on square_cached_posts under cap');
                 END;
                 CREATE TRIGGER fail_lobby_delete
                 BEFORE DELETE ON copy_lobby_cache
                 BEGIN
                     SELECT RAISE(ABORT, 'unexpected delete on copy_lobby_cache under cap');
                 END;",
            )
            .expect("create triggers");
        }

        store
            .upsert_square_cached_posts(&[("p1".into(), "a1".into(), 1_796_000_000, "{}".into())])
            .expect("under-cap square_cached_posts write must not execute DELETE");
        store
            .save_copy_lobby_cache_json("k1", "{}", 1_000)
            .expect("under-cap copy_lobby_cache write must not execute DELETE");

        // corrupt_state_backups must cap at 32 entries.
        for i in 0..40_usize {
            store
                .save_corrupt_backup(&format!("corrupt-{i}"), &format!(r#"{{"i":{i}}}"#))
                .expect("save corrupt backup");
        }
        let backup_count: i64 = store
            .lock_conn()
            .expect("lock")
            .query_row("SELECT COUNT(*) FROM corrupt_state_backups", [], |r| r.get(0))
            .expect("count backups");
        assert!(
            backup_count <= 32,
            "corrupt_state_backups must be capped at 32 entries, got {backup_count}"
        );
    }

    #[test]
    fn test_issue_548_batch_updates_commit_in_single_transaction_and_lazy_prune_all_tables() {
        use bcm_anomaly::{AnomalyKind, PriceAlertRule, PriceCondition};

        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("batch_ops.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher).expect("open");

        // 1) Batch price alert rule updates use 1 write op & skip deleted/missing IDs
        for i in 0..3 {
            store
                .upsert_price_alert_rule(&PriceAlertRule {
                    id: format!("r-{i}"),
                    symbol: "BTCUSDT".into(),
                    condition: PriceCondition::CrossAbove,
                    target_price: 90_000.0 + (i as f64),
                    note: "批量测试".into(),
                    phone_call_enabled: false,
                    one_shot: true,
                    enabled: true,
                    triggered_at_ms: None,
                    created_at_ms: 1_000 + i,
                })
                .expect("seed rule");
        }
        let before_ops = store.db_write_ops.load(Ordering::Relaxed);
        let updated_ids = store
            .mark_price_alert_rules_triggered_batch(&[
                ("r-0".into(), true, 10_000),
                ("r-missing".into(), true, 10_001),
                ("r-2".into(), false, 10_002),
            ])
            .expect("batch mark rules");
        assert_eq!(updated_ids, vec!["r-0".to_string(), "r-2".to_string()]);
        assert_eq!(
            store.db_write_ops.load(Ordering::Relaxed) - before_ops,
            1,
            "batch rule trigger must execute in a single db write op"
        );
        let rules = store.list_price_alert_rules().expect("list rules");
        let r0 = rules.iter().find(|r| r.id == "r-0").expect("r-0");
        let r1 = rules.iter().find(|r| r.id == "r-1").expect("r-1");
        let r2 = rules.iter().find(|r| r.id == "r-2").expect("r-2");
        assert!(!r0.enabled && r0.triggered_at_ms == Some(10_000));
        assert!(r1.enabled && r1.triggered_at_ms.is_none());
        assert!(r2.enabled && r2.triggered_at_ms == Some(10_002));

        // 2) Batch square creator seen updates use 1 write op
        for cid in ["c-1", "c-2"] {
            store
                .upsert_watched_square_creator(&WatchedSquareCreatorRecord {
                    author_id: cid.into(),
                    username: cid.into(),
                    author_name: cid.into(),
                    avatar_url: None,
                    alerts_enabled: true,
                    phone_call_enabled: false,
                    last_seen_post_id: None,
                    last_seen_post_ts: None,
                    added_at_ms: 1_000,
                })
                .expect("seed creator");
        }
        let before_sq_ops = store.db_write_ops.load(Ordering::Relaxed);
        let sq_rows = store
            .update_watched_square_creators_seen_batch(&[
                ("c-1".into(), "p-10".into(), 1_796_000_010),
                ("c-2".into(), "p-20".into(), 1_796_000_020),
                ("c-missing".into(), "p-30".into(), 1_796_000_030),
            ])
            .expect("batch update seen");
        assert_eq!(sq_rows, 2);
        assert_eq!(
            store.db_write_ops.load(Ordering::Relaxed) - before_sq_ops,
            1
        );

        // 3) Under-cap writes on alert_logs, elf_anomalies, square_bookmarks, trader_snapshots
        //    must not execute DELETE full-table scans.
        {
            let conn = store.lock_conn().expect("lock");
            conn.execute_batch(
                "CREATE TRIGGER fail_alert_del BEFORE DELETE ON alert_logs BEGIN SELECT RAISE(ABORT, 'unexpected delete on alert_logs'); END;
                 CREATE TRIGGER fail_elf_del BEFORE DELETE ON elf_anomalies BEGIN SELECT RAISE(ABORT, 'unexpected delete on elf_anomalies'); END;
                 CREATE TRIGGER fail_bm_del BEFORE DELETE ON square_bookmarks BEGIN SELECT RAISE(ABORT, 'unexpected delete on square_bookmarks'); END;
                 CREATE TRIGGER fail_snap_del BEFORE DELETE ON trader_snapshots BEGIN SELECT RAISE(ABORT, 'unexpected delete on trader_snapshots'); END;",
            )
            .expect("install triggers");
        }
        store
            .append_alert(
                &AlertEvent {
                    id: "al-1".into(),
                    category: AlertCategory::MarketAnomaly,
                    severity: AlertSeverity::Info,
                    cooldown_key: "k".into(),
                    title: "t".into(),
                    summary: "s".into(),
                    symbol: None,
                    timestamp_ms: 1_000,
                },
                &[],
            )
            .expect("under-cap append_alert");
        store
            .append_elf_anomaly(&ElfAnomalyItem {
                id: "elf-1".into(),
                symbol: "BTCUSDT".into(),
                kind: AnomalyKind::RapidPump,
                is_bullish: true,
                headline: "h".into(),
                detail: "d".into(),
                price: 90_000.0,
                delta_pct: Some(1.0),
                notional_usdt: None,
                timestamp_ms: 1_000,
                phone_triggered: false,
            })
            .expect("under-cap append_elf_anomaly");
        store
            .toggle_square_bookmark("bm-1", r#"{"id":"bm-1"}"#)
            .expect("under-cap toggle_square_bookmark");
        store
            .save_trader_snapshot_json("tr-1", "{}")
            .expect("under-cap save_trader_snapshot_json");
    }

    #[test]
    fn test_issue_531_bookmark_cleanup_remove_idempotent_and_reject_empty_placeholder() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("bookmark_531.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let store = Storage::open(&db_path, cipher.clone()).expect("open");

        store
            .toggle_square_bookmark("post-1", r#"{"id":"post-1","body":"hello"}"#)
            .expect("add bookmark");
        assert!(store.remove_square_bookmark("post-1").expect("first delete"));
        assert!(
            !store.remove_square_bookmark("post-1").expect("idempotent second delete"),
            "second concurrent delete must return false and not insert anything"
        );
        assert!(store.list_square_bookmark_jsons().expect("list").is_empty());

        assert!(
            store.toggle_square_bookmark("post-2", "{}").is_err(),
            "toggle_square_bookmark must refuse inserting '{{}}' ghost placeholder"
        );

        // Simulate historical '{}' ghost row and empty post_id row, verify open cleans them up.
        {
            let conn = store.lock_conn().expect("lock");
            conn.execute(
                "INSERT INTO square_bookmarks (post_id, created_at_ms, post_json) VALUES ('ghost-1', 1000, '{}')",
                [],
            )
            .expect("seed ghost");
            conn.execute(
                "INSERT INTO square_bookmarks (post_id, created_at_ms, post_json) VALUES ('', 1001, '{\"id\":\"\"}')",
                [],
            )
            .expect("seed empty pid");
        }
        drop(store);

        let reopened = Storage::open(&db_path, cipher).expect("reopen cleans ghost rows");
        assert!(
            reopened.list_square_bookmark_jsons().expect("list after reopen").is_empty(),
            "reopening storage must clean legacy '{{}}' and empty-id square bookmarks"
        );
    }

    #[test]
    fn test_issue_531_save_watched_trader_snapshot_skips_unwatched() {
        let store = Storage::open_in_memory(platform_cipher_in_memory().expect("cipher"))
            .expect("mem");
        let saved_unwatched = store
            .save_watched_trader_snapshot_json("gone-1", r#"{"portfolio_id":"gone-1"}"#)
            .expect("save unwatched");
        assert!(!saved_unwatched, "unwatched trader snapshot must not be persisted");
        assert!(
            store
                .load_trader_snapshot_json("gone-1")
                .expect("load")
                .is_none()
        );

        store
            .upsert_watched_trader(&WatchedTraderRecord {
                portfolio_id: "active-1".into(),
                nickname: "活跃".into(),
                avatar_url: None,
                tier: WatchTier::VipSubSecond,
                alerts_enabled: true,
                phone_call_enabled: false,
                added_at_ms: 1_000,
            })
            .expect("upsert");
        assert!(store
            .save_watched_trader_snapshot_json("active-1", r#"{"portfolio_id":"active-1"}"#)
            .expect("save watched"));
        assert!(
            store
                .load_trader_snapshot_json("active-1")
                .expect("load watched")
                .is_some()
        );
    }

    #[test]
    fn test_issue_518_set_secrets_batch_is_atomic_and_rolls_back_on_seal_failure() {
        struct FailSecondSealCipher {
            fail_on_value: &'static str,
        }
        impl SecretCipher for FailSecondSealCipher {
            fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, StorageError> {
                if plaintext == self.fail_on_value.as_bytes() {
                    return Err(StorageError::SecretEncryptFailed);
                }
                Ok(plaintext.to_vec())
            }
            fn open(&self, ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>, StorageError> {
                Ok(Zeroizing::new(ciphertext.to_vec()))
            }
        }

        let store = Storage::open_in_memory(Arc::new(FailSecondSealCipher {
            fail_on_value: "bad-second-secret",
        }))
        .expect("open mem");

        store
            .set_secrets_batch(&[
                ("wxpusher_app_token", "AT_old_1"),
                ("wxpusher_uid", "UID_old_1"),
            ])
            .expect("initial atomic batch write");
        assert_eq!(
            store.get_secret("wxpusher_app_token").expect("get").as_deref().map(|s| s.as_str()),
            Some("AT_old_1")
        );
        assert_eq!(
            store.get_secret("wxpusher_uid").expect("get").as_deref().map(|s| s.as_str()),
            Some("UID_old_1")
        );

        let err = store
            .set_secrets_batch(&[
                ("wxpusher_app_token", "AT_new_should_rollback"),
                ("wxpusher_uid", "bad-second-secret"),
            ])
            .expect_err("second entry seal failure must abort entire batch");
        assert_eq!(err, StorageError::SecretEncryptFailed);
        assert_eq!(
            store.get_secret("wxpusher_app_token").expect("get").as_deref().map(|s| s.as_str()),
            Some("AT_old_1"),
            "first secret must remain untouched when second secret fails"
        );
        assert_eq!(
            store.get_secret("wxpusher_uid").expect("get").as_deref().map(|s| s.as_str()),
            Some("UID_old_1")
        );

        // Batch clearing works atomically as well
        store
            .set_secrets_batch(&[("wxpusher_app_token", ""), ("wxpusher_uid", "")])
            .expect("atomic batch delete");
        assert!(store.get_secret("wxpusher_app_token").expect("get").is_none());
        assert!(store.get_secret("wxpusher_uid").expect("get").is_none());
    }

    #[test]
    fn test_issue_518_newer_schema_blocks_writes_and_corrupt_recovery_sets_flag() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("newer_and_corrupt.sqlite3");
        {
            let cipher = platform_cipher_for_db(&db_path).expect("cipher");
            let store = Storage::open(&db_path, cipher).expect("init db");
            assert!(!store.recovered_from_corrupt_db());
            store
                .save_settings(&AppSettings {
                    popup_enabled: true,
                    ..AppSettings::default()
                })
                .expect("seed settings");
            store
                .save_strategy_state(r#"{"auto_enabled":true}"#, r#"{}"#)
                .expect("seed strategy");
            store
                .set_secret("pushplus_token", "pp_keep_me")
                .expect("seed secret");
        }
        {
            let raw = Connection::open(&db_path).expect("raw sqlite");
            raw.execute_batch("PRAGMA user_version = 99;")
                .expect("bump user_version");
        }
        let (cipher, key_status) = platform_cipher_for_db_with_status(&db_path).expect("cipher");
        assert!(!key_status.created_new_key);
        let newer = Storage::open(&db_path, cipher.clone()).expect("open newer schema");
        assert_eq!(newer.newer_schema_version(), Some(99));
        assert!(newer.has_any_secrets().expect("has_any_secrets"));
        assert!(matches!(
            newer.save_settings(&AppSettings::default()),
            Err(StorageError::NewerSchemaReadOnly(99))
        ));
        assert!(matches!(
            newer.set_secret("pushplus_token", "overwrite"),
            Err(StorageError::NewerSchemaReadOnly(99))
        ));
        assert!(matches!(
            newer.set_secrets_batch(&[("pushplus_token", "overwrite")]),
            Err(StorageError::NewerSchemaReadOnly(99))
        ));
        assert!(matches!(
            newer.save_strategy_state("{}", "{}"),
            Err(StorageError::NewerSchemaReadOnly(99))
        ));
        assert!(matches!(
            newer.save_meme_sniper_state("{}", "{}"),
            Err(StorageError::NewerSchemaReadOnly(99))
        ));
        assert_eq!(
            newer.get_secret("pushplus_token").expect("read secret").as_deref().map(|s| s.as_str()),
            Some("pp_keep_me")
        );
        drop(newer);

        // Now corrupt the DB file and confirm Storage::open flags recovered_from_corrupt_db
        let corrupt_path = dir.path().join("corrupt_flag.sqlite3");
        std::fs::write(&corrupt_path, b"not-a-valid-sqlite-database-at-all").expect("write corrupt");
        let (corrupt_cipher, _) = platform_cipher_for_db_with_status(&corrupt_path).expect("cipher");
        let recovered = Storage::open(&corrupt_path, corrupt_cipher).expect("recover corrupt");
        assert!(recovered.recovered_from_corrupt_db());

        // Missing master key detection when secrets exist
        #[cfg(not(windows))]
        {
            let key_path = db_path.with_extension("master.key");
            std::fs::remove_file(&key_path).expect("remove master key");
            let (_new_cipher, missing_status) =
                platform_cipher_for_db_with_status(&db_path).expect("recreate key");
            assert!(missing_status.created_new_key);
        }
    }

    #[test]
    fn test_newer_schema_version_skips_ddl_recreation_and_vacuum_failure_is_nonfatal() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("future_schema_dropped_table.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        {
            let store = Storage::open(&db_path, cipher.clone()).expect("init db");
            drop(store);
        }
        {
            let raw = Connection::open(&db_path).expect("raw sqlite");
            raw.execute_batch(
                "
                DROP TABLE copy_lobby_cache;
                PRAGMA user_version = 99;
                ",
            )
            .expect("drop copy_lobby_cache in future schema");
        }
        let newer = Storage::open(&db_path, cipher).expect("open future schema");
        assert_eq!(newer.newer_schema_version(), Some(99));
        drop(newer);
        {
            let raw = Connection::open(&db_path).expect("raw sqlite verify");
            let recreated: Option<String> = raw
                .query_row(
                    "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'copy_lobby_cache'",
                    [],
                    |r| r.get(0),
                )
                .optional()
                .expect("query sqlite_master");
            assert!(
                recreated.is_none(),
                "opening newer schema DB must NOT recreate dropped tables via CREATE TABLE IF NOT EXISTS"
            );
        }

        // Verify incremental auto_vacuum VACUUM failure is non-fatal and preserves DB usability
        let vac_conn = Connection::open_in_memory().expect("in-memory conn");
        vac_conn
            .execute_batch("CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (1); BEGIN IMMEDIATE;")
            .expect("begin tx to force VACUUM failure");
        try_enable_incremental_auto_vacuum(&vac_conn);
        vac_conn.execute_batch("COMMIT;").expect("commit tx");
        let count: i64 = vac_conn
            .query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0))
            .expect("table still readable after VACUUM failure");
        assert_eq!(count, 1);

        // Verify PriceAlertRule with unknown future PriceCondition variant still loads & updates
        let rule_db_path = dir.path().join("future_price_cond.sqlite3");
        let rule_cipher = platform_cipher_for_db(&rule_db_path).expect("cipher");
        {
            let store = Storage::open(&rule_db_path, rule_cipher.clone()).expect("open");
            drop(store);
            let raw = Connection::open(&rule_db_path).expect("raw sqlite");
            raw.execute(
                "INSERT INTO price_alert_rules (id, created_at_ms, rule_json) VALUES (?1, ?2, ?3)",
                params![
                    "future-cond-1",
                    1000i64,
                    r#"{"id":"future-cond-1","symbol":"BTCUSDT","condition":"FutureTouchBand","target_price":90000.0,"note":"future","phone_call_enabled":false,"one_shot":true,"enabled":true,"triggered_at_ms":null,"created_at_ms":1000}"#,
                ],
            )
            .expect("seed future condition rule");
        }
        let store = Storage::open(&rule_db_path, rule_cipher).expect("reopen");
        let rules = store.list_price_alert_rules().expect("list rules");
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].id, "future-cond-1");
        let updated = store
            .mark_price_alert_rules_triggered_batch(&[("future-cond-1".into(), true, 2000)])
            .expect("update triggered");
        assert_eq!(updated, vec!["future-cond-1".to_string()]);
    }

    #[cfg(not(windows))]
    #[test]
    fn test_issue_415_os_keyring_migration_sandbox_isolation_and_degraded_fallback() {
        use std::collections::HashMap;
        use std::sync::Mutex as StdMutex;

        struct MockKeyring {
            store: StdMutex<HashMap<String, [u8; 32]>>,
            fail_all: bool,
        }

        impl dpapi::OsKeyringBackend for MockKeyring {
            fn backend_label(&self) -> &'static str {
                "Mock OS Keychain (硬件凭据库)"
            }

            fn load_key(
                &self,
                account_id: &str,
                _db_path: &Path,
            ) -> Result<Option<Zeroizing<[u8; 32]>>, String> {
                if self.fail_all {
                    return Err("keyring locked".into());
                }
                let g = self.store.lock().unwrap();
                Ok(g.get(account_id).copied().map(Zeroizing::new))
            }

            fn store_key(
                &self,
                account_id: &str,
                _db_path: &Path,
                key: &[u8; 32],
            ) -> Result<(), String> {
                if self.fail_all {
                    return Err("keyring locked".into());
                }
                let mut g = self.store.lock().unwrap();
                g.insert(account_id.to_string(), *key);
                Ok(())
            }
        }

        let dir = tempdir().expect("tempdir");
        let keyring = MockKeyring {
            store: StdMutex::new(HashMap::new()),
            fail_all: false,
        };

        // 1) Fresh DB creates master key directly in OS keyring without writing `.master.key`
        let fresh_db = dir.path().join("fresh.sqlite3");
        let (cipher1, st1) =
            dpapi::platform_cipher_for_db_with_keyring(&fresh_db, Some(&keyring))
                .expect("fresh keyring cipher");
        assert!(st1.created_new_key);
        assert!(!st1.degraded_to_keyfile);
        assert_eq!(st1.backend_name, "Mock OS Keychain (硬件凭据库)");
        assert!(
            !fresh_db.with_extension("master.key").exists(),
            "fresh DB must NOT write plaintext .master.key when OS keyring succeeds"
        );
        {
            let store = Storage::open(&fresh_db, cipher1).expect("open fresh");
            store.set_secret("feishu_webhook", "https://open.feishu.cn/hook/abc").expect("set");
        }
        let (cipher1_reopen, st1_reopen) =
            dpapi::platform_cipher_for_db_with_keyring(&fresh_db, Some(&keyring))
                .expect("reopen keyring cipher");
        assert!(!st1_reopen.created_new_key);
        let reopened = Storage::open(&fresh_db, cipher1_reopen).expect("reopen");
        assert_eq!(
            reopened.get_secret("feishu_webhook").unwrap().as_deref().map(|s| s.as_str()),
            Some("https://open.feishu.cn/hook/abc")
        );

        // 2) Legacy DB with `.master.key` migrates losslessly to OS keyring & wipes old file
        let legacy_db = dir.path().join("legacy.sqlite3");
        let legacy_key_path = legacy_db.with_extension("master.key");
        let legacy_cipher = Arc::new(
            LocalKeyAeadCipher::from_or_create_key_file(&legacy_key_path).expect("legacy key"),
        );
        assert!(legacy_key_path.exists());
        {
            let store = Storage::open(&legacy_db, legacy_cipher).expect("seed legacy");
            store.set_secret("pushplus_token", "pp_legacy_123").expect("set legacy secret");
        }
        let (migrated_cipher, mig_st) =
            dpapi::platform_cipher_for_db_with_keyring(&legacy_db, Some(&keyring))
                .expect("migrate legacy");
        assert!(mig_st.migrated_from_keyfile);
        assert!(!mig_st.degraded_to_keyfile);
        assert!(
            !legacy_key_path.exists(),
            "legacy .master.key must be securely deleted after migration"
        );
        let migrated_store = Storage::open(&legacy_db, migrated_cipher).expect("open migrated");
        assert_eq!(
            migrated_store.get_secret("pushplus_token").unwrap().as_deref().map(|s| s.as_str()),
            Some("pp_legacy_123")
        );

        // 3) Sandbox profile isolation (`profiles/dogfood/bcm_v2.sqlite3` gets distinct keyring account)
        let dogfood_db = dir.path().join("profiles").join("dogfood").join("bcm_v2.sqlite3");
        let (_dog_cipher, dog_st) =
            dpapi::platform_cipher_for_db_with_keyring(&dogfood_db, Some(&keyring))
                .expect("dogfood cipher");
        assert!(dog_st.created_new_key);
        assert_ne!(
            dpapi::keyring_account_id(&fresh_db),
            dpapi::keyring_account_id(&dogfood_db),
            "dogfood profile DB must have distinct keyring account id"
        );

        // 4) Unavailable/locked OS keyring degrades cleanly to `.master.key` with explicit degraded flag
        let degraded_db = dir.path().join("degraded.sqlite3");
        let broken_keyring = MockKeyring {
            store: StdMutex::new(HashMap::new()),
            fail_all: true,
        };
        let (deg_cipher, deg_st) =
            dpapi::platform_cipher_for_db_with_keyring(&degraded_db, Some(&broken_keyring))
                .expect("degraded fallback");
        assert!(deg_st.degraded_to_keyfile);
        assert_eq!(deg_st.backend_name, DEGRADED_KEYFILE_BACKEND_NAME);
        assert!(degraded_db.with_extension("master.key").exists());
        let deg_store = Storage::open(&degraded_db, deg_cipher).expect("open degraded");
        deg_store.set_secret("ntfy_topic_url", "https://ntfy.sh/test-topic").expect("set");

        // 5) Migrated DB with existing secrets must fail-closed when OS keyring later errors/locks,
        //    never silently minting a divergent `.master.key`
        let split_err =
            dpapi::platform_cipher_for_db_with_keyring(&legacy_db, Some(&broken_keyring))
                .err()
                .expect("locked keyring with existing secrets must fail closed");
        assert!(
            !legacy_db.with_extension("master.key").exists(),
            "must NOT mint a divergent .master.key on keyring error: {split_err}"
        );

        // 6) Sealed blob on disk (Android) failing unwrap must fail closed without minting `.master.key`
        let sealed_db = dir.path().join("sealed.sqlite3");
        std::fs::write(sealed_db.with_extension("master.key.sealed"), b"wrapped-blob")
            .expect("write sealed");
        assert!(
            dpapi::platform_cipher_for_db_with_keyring(&sealed_db, Some(&broken_keyring)).is_err()
        );
        assert!(!sealed_db.with_extension("master.key").exists());

        // 7) If store_key succeeds but immediate read-back verification fails, fail closed instead of
        //    falling back to minting a different `.master.key`
        struct FlakyReadbackKeyring;
        impl dpapi::OsKeyringBackend for FlakyReadbackKeyring {
            fn backend_label(&self) -> &'static str {
                "FlakyReadback"
            }
            fn load_key(
                &self,
                _account_id: &str,
                _db_path: &Path,
            ) -> Result<Option<Zeroizing<[u8; 32]>>, String> {
                Ok(None)
            }
            fn store_key(
                &self,
                _account_id: &str,
                _db_path: &Path,
                _key: &[u8; 32],
            ) -> Result<(), String> {
                Ok(())
            }
        }
        let rb_db = dir.path().join("readback_fail.sqlite3");
        assert!(
            dpapi::platform_cipher_for_db_with_keyring(&rb_db, Some(&FlakyReadbackKeyring))
                .is_err()
        );
        assert!(!rb_db.with_extension("master.key").exists());
    }

    #[test]
    fn test_dpapi_startup_cleans_stale_tmp_files_and_avoids_lock_toctou() {
        let dir = tempdir().expect("tempdir");
        let key_path = dir.path().join("bcm_v2.sqlite3.master.key");
        let stale_tmp = crate::sqlite_sidecar_path(&key_path, ".tmp.1000.0");
        let fresh_tmp = crate::sqlite_sidecar_path(&key_path, ".tmp.9999.1");
        std::fs::write(&stale_tmp, b"stale-tmp-bytes").expect("write stale tmp");
        let stale_file = std::fs::OpenOptions::new()
            .write(true)
            .open(&stale_tmp)
            .expect("open stale tmp");
        stale_file
            .set_modified(SystemTime::now() - Duration::from_secs(120))
            .expect("backdate stale tmp");
        drop(stale_file);
        std::fs::write(&fresh_tmp, b"fresh-tmp-bytes").expect("write fresh tmp");

        let init = dpapi::LocalKeyAeadCipher::from_or_create_key_file_with_options_and_status(&key_path, false)
            .expect("create key without hard_link");
        assert!(init.created_new_key);
        assert!(
            !stale_tmp.exists(),
            "stale .tmp.* keyfile left by crashed process must be cleaned up at startup"
        );
        assert!(
            fresh_tmp.exists(),
            "fresh .tmp.* keyfile (<60s) must NOT be deleted in case a concurrent process is writing it"
        );

        // Concurrent initialization with an existing stale `.lock` must serialize via OS flock
        // without unlinking another live holder's lock and converge on the same key.
        let conc_dir = tempdir().expect("conc tempdir");
        let conc_key = conc_dir.path().join("conc.master.key");
        let lock_file_path = crate::sqlite_sidecar_path(&conc_key, ".lock");
        std::fs::write(&lock_file_path, b"").expect("precreate lock");
        let f = std::fs::OpenOptions::new()
            .write(true)
            .open(&lock_file_path)
            .expect("open lock");
        f.set_modified(SystemTime::now() - Duration::from_secs(120))
            .expect("backdate lock");
        drop(f);

        let k1 = conc_key.clone();
        let k2 = conc_key.clone();
        let h1 = std::thread::spawn(move || {
            dpapi::LocalKeyAeadCipher::from_or_create_key_file_with_options_and_status(&k1, false)
        });
        let h2 = std::thread::spawn(move || {
            dpapi::LocalKeyAeadCipher::from_or_create_key_file_with_options_and_status(&k2, false)
        });
        let r1 = h1.join().expect("t1").expect("key1");
        let r2 = h2.join().expect("t2").expect("key2");
        let enc = r1.cipher.seal(b"secret-1").expect("seal");
        assert_eq!(r2.cipher.open(&enc).expect("open").as_slice(), b"secret-1");
    }

    #[test]
    fn test_open_with_busy_retries_respects_total_time_budget() {
        let dir = tempdir().expect("tempdir");
        let db_path = dir.path().join("budget.sqlite3");
        let cipher = platform_cipher_for_db(&db_path).expect("cipher");
        let seeded = Storage::open(&db_path, cipher.clone()).expect("seed db");
        drop(seeded);

        let lock_conn = Connection::open(&db_path).expect("lock conn");
        lock_conn
            .execute_batch("BEGIN EXCLUSIVE;")
            .expect("acquire exclusive lock");

        let started = std::time::Instant::now();
        let outcome =
            Storage::open_with_busy_retries_with_budget(&db_path, cipher, Duration::from_millis(450));
        let elapsed = started.elapsed();

        let _ = lock_conn.execute_batch("ROLLBACK;");
        assert!(
            matches!(outcome, OpenOutcome::Busy(_)),
            "locked DB must return OpenOutcome::Busy"
        );
        assert!(
            elapsed < Duration::from_millis(1200),
            "open_with_busy_retries must stay within total busy budget (elapsed={elapsed:?})"
        );
    }
}
