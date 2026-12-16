use crate::{Storage, StorageError, WatchedSquareCreatorRecord, WatchedTraderRecord};
use bcm_anomaly::{AnomalyRuleConfig, PriceAlertRule};
use bcm_core::{redact_url_userinfo, url_has_redacted_userinfo, AppSettings, ProxyMode};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305};
use ring::pbkdf2;
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;
use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};
#[cfg(feature = "ts-export")]
use ts_rs::TS;
use zeroize::Zeroizing;

pub const BACKUP_MAGIC: &str = "BCM-BACKUP-V1";
pub const BACKUP_FORMAT_VERSION: u32 = 1;
pub const MAX_BACKUP_BYTES: usize = 16 * 1024 * 1024;
const PBKDF2_ITERATIONS: u32 = 210_000;
const MIN_PBKDF2_ITERATIONS: u32 = 100_000;
const MAX_PBKDF2_ITERATIONS: u32 = 2_000_000;
const SALT_LEN: usize = 16;
const MIN_SALT_LEN: usize = 16;
const MAX_SALT_LEN: usize = 64;
const NONCE_LEN: usize = 12;
const DERIVED_KEY_LEN: usize = 32;

const BASE64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn encode_base64(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = if chunk.len() > 1 { chunk[1] as usize } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as usize } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(BASE64_TABLE[(triple >> 18) & 0x3f] as char);
        out.push(BASE64_TABLE[(triple >> 12) & 0x3f] as char);
        out.push(if chunk.len() > 1 {
            BASE64_TABLE[(triple >> 6) & 0x3f] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            BASE64_TABLE[triple & 0x3f] as char
        } else {
            '='
        });
    }
    out
}

fn decode_base64(raw: &str) -> Result<Vec<u8>, StorageError> {
    let clean: Vec<u8> = raw
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if clean.is_empty() || !clean.len().is_multiple_of(4) {
        return Err(StorageError::Json("备份编码格式无效（Base64 长度异常）".to_string()));
    }
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let chunks = clean.as_chunks::<4>().0;
    let total_chunks = chunks.len();
    let mut out = Vec::with_capacity(total_chunks * 3);
    for (idx, chunk) in chunks.iter().enumerate() {
        let a = val(chunk[0]).ok_or_else(|| StorageError::Json("备份包含非法 Base64 字符".to_string()))?;
        let b = val(chunk[1]).ok_or_else(|| StorageError::Json("备份包含非法 Base64 字符".to_string()))?;
        let c_pad = chunk[2] == b'=';
        let d_pad = chunk[3] == b'=';
        if (c_pad || d_pad) && idx + 1 != total_chunks {
            return Err(StorageError::Json("备份 Base64 非末尾块包含填充字符".to_string()));
        }
        if c_pad && !d_pad {
            return Err(StorageError::Json("备份 Base64 填充无效".to_string()));
        }
        let c = if c_pad {
            0
        } else {
            val(chunk[2]).ok_or_else(|| StorageError::Json("备份包含非法 Base64 字符".to_string()))?
        };
        let d = if d_pad {
            0
        } else {
            val(chunk[3]).ok_or_else(|| StorageError::Json("备份包含非法 Base64 字符".to_string()))?
        };
        let triple = ((a as u32) << 18) | ((b as u32) << 12) | ((c as u32) << 6) | (d as u32);
        out.push(((triple >> 16) & 0xff) as u8);
        if !c_pad {
            out.push(((triple >> 8) & 0xff) as u8);
        }
        if !d_pad {
            out.push((triple & 0xff) as u8);
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
#[serde(default)]
pub struct BackupLocalPrefs {
    pub academy_completed_json: Option<String>,
    pub futures_copy_sizer_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
#[serde(default)]
pub struct BackupExportOptions {
    pub include_settings: bool,
    pub include_anomaly: bool,
    pub include_traders: bool,
    pub include_square: bool,
    pub include_strategy: bool,
    pub include_secrets: bool,
    pub include_local_prefs: bool,
    pub passphrase: Option<String>,
    pub local_prefs: BackupLocalPrefs,
}

impl Default for BackupExportOptions {
    fn default() -> Self {
        Self {
            include_settings: true,
            include_anomaly: true,
            include_traders: true,
            include_square: true,
            include_strategy: true,
            include_secrets: true,
            include_local_prefs: true,
            passphrase: None,
            local_prefs: BackupLocalPrefs::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
#[serde(rename_all = "snake_case")]
pub enum BackupImportMode {
    Merge,
    Replace,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
#[serde(default)]
pub struct BackupSummary {
    pub has_settings: bool,
    pub has_anomaly_config: bool,
    pub watched_traders_count: u32,
    pub price_alert_rules_count: u32,
    pub watched_square_creators_count: u32,
    pub square_bookmarks_count: u32,
    pub has_strategy_state: bool,
    pub has_meme_sniper_state: bool,
    pub secrets_count: u32,
    pub has_academy_progress: bool,
    pub has_copy_sizer_prefs: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct BackupKdfParams {
    algorithm: String,
    iterations: u32,
    salt_b64: String,
}

impl Default for BackupKdfParams {
    fn default() -> Self {
        Self {
            algorithm: "PBKDF2-HMAC-SHA256".to_string(),
            iterations: PBKDF2_ITERATIONS,
            salt_b64: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
struct BackupEnvelope {
    magic: String,
    format_version: u32,
    app_version: String,
    exported_at_ms: i64,
    encrypted: bool,
    kdf: Option<BackupKdfParams>,
    cipher: Option<String>,
    nonce_b64: Option<String>,
    summary: BackupSummary,
    payload_b64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupStrategyPair {
    pub config_json: String,
    pub portfolio_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupSquareBookmark {
    pub post_id: String,
    pub created_at_ms: i64,
    pub post_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupSecretEntry {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct BackupPayload {
    includes_settings: bool,
    includes_anomaly: bool,
    includes_traders: bool,
    includes_square: bool,
    includes_strategy: bool,
    includes_secrets: bool,
    includes_local_prefs: bool,
    settings: Option<AppSettings>,
    anomaly_config: Option<AnomalyRuleConfig>,
    watched_traders: Vec<WatchedTraderRecord>,
    price_alert_rules: Vec<PriceAlertRule>,
    watched_square_creators: Vec<WatchedSquareCreatorRecord>,
    square_bookmarks: Vec<BackupSquareBookmark>,
    strategy_state: Option<BackupStrategyPair>,
    meme_sniper_state: Option<BackupStrategyPair>,
    secrets: Vec<BackupSecretEntry>,
    local_prefs: BackupLocalPrefs,
}

#[derive(Debug, Clone)]
pub struct PreparedBackupImport {
    pub app_version: String,
    pub summary: BackupSummary,
    pub includes_settings: bool,
    pub includes_anomaly: bool,
    pub includes_traders: bool,
    pub includes_square: bool,
    pub includes_strategy: bool,
    pub includes_secrets: bool,
    pub settings: Option<AppSettings>,
    pub anomaly_config: Option<AnomalyRuleConfig>,
    pub watched_traders: Vec<WatchedTraderRecord>,
    pub price_alert_rules: Vec<PriceAlertRule>,
    pub watched_square_creators: Vec<WatchedSquareCreatorRecord>,
    pub square_bookmarks: Vec<BackupSquareBookmark>,
    pub strategy_state: Option<BackupStrategyPair>,
    pub meme_sniper_state: Option<BackupStrategyPair>,
    pub secrets: Vec<BackupSecretEntry>,
    pub local_prefs: BackupLocalPrefs,
    pub proxy_reset_to_direct: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
#[serde(default)]
pub struct BackupPreviewResult {
    pub format_version: u32,
    pub app_version: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub exported_at_ms: i64,
    pub encrypted: bool,
    pub locked: bool,
    pub summary: BackupSummary,
    pub secret_keys: Vec<String>,
}

impl Default for BackupPreviewResult {
    fn default() -> Self {
        Self {
            format_version: BACKUP_FORMAT_VERSION,
            app_version: String::new(),
            exported_at_ms: 0,
            encrypted: false,
            locked: false,
            summary: BackupSummary::default(),
            secret_keys: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
#[serde(default)]
pub struct BackupExportResult {
    pub filename: String,
    pub content: String,
    pub encrypted: bool,
    pub summary: BackupSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
#[serde(default)]
pub struct BackupImportResult {
    pub mode: BackupImportMode,
    pub app_version: String,
    pub summary: BackupSummary,
    pub imported_secrets_count: u32,
    pub local_prefs: BackupLocalPrefs,
    pub proxy_reset_to_direct: bool,
}

impl Default for BackupImportResult {
    fn default() -> Self {
        Self {
            mode: BackupImportMode::Merge,
            app_version: String::new(),
            summary: BackupSummary::default(),
            imported_secrets_count: 0,
            local_prefs: BackupLocalPrefs::default(),
            proxy_reset_to_direct: false,
        }
    }
}

fn compute_summary(payload: &BackupPayload) -> BackupSummary {
    BackupSummary {
        has_settings: payload.settings.is_some(),
        has_anomaly_config: payload.anomaly_config.is_some(),
        watched_traders_count: payload.watched_traders.len() as u32,
        price_alert_rules_count: payload.price_alert_rules.len() as u32,
        watched_square_creators_count: payload.watched_square_creators.len() as u32,
        square_bookmarks_count: payload.square_bookmarks.len() as u32,
        has_strategy_state: payload.strategy_state.is_some(),
        has_meme_sniper_state: payload.meme_sniper_state.is_some(),
        secrets_count: payload.secrets.len() as u32,
        has_academy_progress: payload.local_prefs.academy_completed_json.is_some(),
        has_copy_sizer_prefs: payload.local_prefs.futures_copy_sizer_json.is_some(),
    }
}

fn build_envelope_aad(envelope: &BackupEnvelope) -> Result<Vec<u8>, StorageError> {
    #[derive(Serialize)]
    struct AuthenticatedHeader<'a> {
        magic: &'a str,
        format_version: u32,
        app_version: &'a str,
        exported_at_ms: i64,
        encrypted: bool,
        kdf: &'a Option<BackupKdfParams>,
        cipher: &'a Option<String>,
        summary: &'a BackupSummary,
    }
    serde_json::to_vec(&AuthenticatedHeader {
        magic: &envelope.magic,
        format_version: envelope.format_version,
        app_version: &envelope.app_version,
        exported_at_ms: envelope.exported_at_ms,
        encrypted: envelope.encrypted,
        kdf: &envelope.kdf,
        cipher: &envelope.cipher,
        summary: &envelope.summary,
    })
    .map_err(|e| StorageError::Json(e.to_string()))
}

fn derive_backup_key(passphrase: &str, salt: &[u8], iterations: u32) -> Zeroizing<[u8; DERIVED_KEY_LEN]> {
    let mut key = Zeroizing::new([0u8; DERIVED_KEY_LEN]);
    let iter = NonZeroU32::new(iterations).expect("validated non-zero pbkdf2 iterations");
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        iter,
        salt,
        passphrase.as_bytes(),
        key.as_mut(),
    );
    key
}

fn encrypt_payload(
    plaintext: &[u8],
    passphrase: &str,
    meta: &BackupEnvelope,
) -> Result<(BackupKdfParams, String, String), StorageError> {
    let rng = SystemRandom::new();
    let mut salt = [0u8; SALT_LEN];
    let mut nonce_bytes = [0u8; NONCE_LEN];
    rng.fill(&mut salt).map_err(|_| StorageError::SecretEncryptFailed)?;
    rng.fill(&mut nonce_bytes)
        .map_err(|_| StorageError::SecretEncryptFailed)?;

    let kdf = BackupKdfParams {
        algorithm: "PBKDF2-HMAC-SHA256".to_string(),
        iterations: PBKDF2_ITERATIONS,
        salt_b64: encode_base64(&salt),
    };
    let mut aad_env = meta.clone();
    aad_env.kdf = Some(kdf.clone());
    aad_env.cipher = Some("CHACHA20-POLY1305".to_string());
    let aad_bytes = build_envelope_aad(&aad_env)?;

    let key = derive_backup_key(passphrase, &salt, PBKDF2_ITERATIONS);
    let unbound = UnboundKey::new(&CHACHA20_POLY1305, key.as_ref())
        .map_err(|_| StorageError::SecretEncryptFailed)?;
    let aead_key = LessSafeKey::new(unbound);
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let mut in_out = plaintext.to_vec();
    aead_key
        .seal_in_place_append_tag(nonce, Aad::from(&aad_bytes), &mut in_out)
        .map_err(|_| StorageError::SecretEncryptFailed)?;

    Ok((kdf, encode_base64(&nonce_bytes), encode_base64(&in_out)))
}

fn decrypt_payload(envelope: &BackupEnvelope, passphrase: &str) -> Result<Zeroizing<Vec<u8>>, StorageError> {
    let kdf = envelope
        .kdf
        .as_ref()
        .ok_or_else(|| StorageError::Json("加密备份缺少 KDF 参数".to_string()))?;
    if kdf.algorithm != "PBKDF2-HMAC-SHA256" {
        return Err(StorageError::Json(format!(
            "不支持的备份密钥派生算法：{}",
            kdf.algorithm
        )));
    }
    if !(MIN_PBKDF2_ITERATIONS..=MAX_PBKDF2_ITERATIONS).contains(&kdf.iterations) {
        return Err(StorageError::Json(format!(
            "备份 PBKDF2 迭代次数超出安全范围（需在 {MIN_PBKDF2_ITERATIONS}..={MAX_PBKDF2_ITERATIONS} 之间）"
        )));
    }
    if envelope.cipher.as_deref() != Some("CHACHA20-POLY1305") {
        return Err(StorageError::Json("不支持的备份加密算法".to_string()));
    }
    let salt = decode_base64(&kdf.salt_b64)?;
    if !(MIN_SALT_LEN..=MAX_SALT_LEN).contains(&salt.len()) {
        return Err(StorageError::Json("加密备份 salt 长度无效".to_string()));
    }
    let nonce_raw = decode_base64(
        envelope
            .nonce_b64
            .as_deref()
            .ok_or_else(|| StorageError::Json("加密备份缺少 nonce".to_string()))?,
    )?;
    if nonce_raw.len() != NONCE_LEN {
        return Err(StorageError::Json("加密备份 nonce 长度无效".to_string()));
    }
    let mut nonce_bytes = [0u8; NONCE_LEN];
    nonce_bytes.copy_from_slice(&nonce_raw);

    let aad_bytes = build_envelope_aad(envelope)?;
    let mut ciphertext = decode_base64(&envelope.payload_b64)?;
    let key = derive_backup_key(passphrase, &salt, kdf.iterations);
    let unbound = UnboundKey::new(&CHACHA20_POLY1305, key.as_ref())
        .map_err(|_| StorageError::SecretDecryptFailed)?;
    let aead_key = LessSafeKey::new(unbound);
    let plain_len = aead_key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(&aad_bytes),
            &mut ciphertext,
        )
        .map_err(|_| StorageError::SecretDecryptFailed)?
        .len();
    ciphertext.truncate(plain_len);
    Ok(Zeroizing::new(ciphertext))
}

fn parse_envelope(raw_content: &str) -> Result<BackupEnvelope, StorageError> {
    if raw_content.len() > MAX_BACKUP_BYTES {
        return Err(StorageError::Json(format!(
            "备份文件体积超出上限（最大 {} MiB）",
            MAX_BACKUP_BYTES / (1024 * 1024)
        )));
    }
    let envelope: BackupEnvelope = serde_json::from_str(raw_content.trim())
        .map_err(|e| StorageError::Json(format!("无法解析备份文件格式：{e}")))?;
    if envelope.magic != BACKUP_MAGIC {
        return Err(StorageError::Json("不是有效的 BCM Terminal 备份文件（魔数不匹配）".to_string()));
    }
    if envelope.format_version == 0 || envelope.format_version > BACKUP_FORMAT_VERSION {
        return Err(StorageError::Json(format!(
            "备份文件版本 v{} 高于当前客户端支持版本 v{}",
            envelope.format_version, BACKUP_FORMAT_VERSION
        )));
    }
    Ok(envelope)
}

fn redact_settings_for_backup(mut settings: AppSettings) -> AppSettings {
    if let ProxyMode::CustomProxy { url } = settings.proxy_mode {
        settings.proxy_mode = ProxyMode::CustomProxy {
            url: redact_url_userinfo(&url),
        };
    }
    settings
}

impl Storage {
    pub fn export_backup(
        &self,
        app_version: &str,
        options: &BackupExportOptions,
    ) -> Result<BackupExportResult, StorageError> {
        let passphrase_clean = options
            .passphrase
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        if options.include_secrets && passphrase_clean.is_none() {
            return Err(StorageError::Json(
                "导出包含 API 或通知密钥时，必须设置非空备份加密口令".to_string(),
            ));
        }

        let mut payload = BackupPayload {
            includes_settings: options.include_settings,
            includes_anomaly: options.include_anomaly,
            includes_traders: options.include_traders,
            includes_square: options.include_square,
            includes_strategy: options.include_strategy,
            includes_secrets: options.include_secrets,
            includes_local_prefs: options.include_local_prefs,
            ..Default::default()
        };

        let mut loaded_custom_proxy_unredacted: Option<String> = None;
        if options.include_settings {
            let loaded = self.load_settings_with_status()?;
            if let ProxyMode::CustomProxy { ref url } = loaded.settings.proxy_mode {
                let redacted = redact_url_userinfo(url);
                if redacted != url.trim() && !url_has_redacted_userinfo(url) {
                    loaded_custom_proxy_unredacted = Some(url.trim().to_string());
                }
            }
            payload.settings = Some(redact_settings_for_backup(loaded.settings));
        }
        if options.include_anomaly {
            payload.anomaly_config = Some(self.get_anomaly_config()?);
        }
        if options.include_traders {
            payload.watched_traders = self.list_watched_traders()?;
            payload.price_alert_rules = self.list_price_alert_rules()?;
        }
        if options.include_square {
            payload.watched_square_creators = self.list_watched_square_creators()?;
            let conn = self.lock_conn()?;
            let mut stmt = conn
                .prepare("SELECT post_id, created_at_ms, post_json FROM square_bookmarks ORDER BY created_at_ms DESC")
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(BackupSquareBookmark {
                        post_id: r.get(0)?,
                        created_at_ms: r.get(1)?,
                        post_json: r.get(2)?,
                    })
                })
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            for r in rows {
                payload
                    .square_bookmarks
                    .push(r.map_err(|e| StorageError::Sqlite(e.to_string()))?);
            }
        }
        if options.include_strategy {
            payload.strategy_state = self
                .load_strategy_state()?
                .map(|(config_json, portfolio_json)| BackupStrategyPair {
                    config_json,
                    portfolio_json,
                });
            payload.meme_sniper_state = self
                .load_meme_sniper_state()?
                .map(|(config_json, portfolio_json)| BackupStrategyPair {
                    config_json,
                    portfolio_json,
                });
        }
        if options.include_secrets {
            let rows: Vec<(String, Vec<u8>)> = {
                let conn = self.lock_conn()?;
                let mut stmt = conn
                    .prepare("SELECT key, ciphertext FROM secrets ORDER BY key ASC")
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
                let iter = stmt
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)))
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
                let mut out = Vec::new();
                for r in iter {
                    out.push(r.map_err(|e| StorageError::Sqlite(e.to_string()))?);
                }
                out
            };
            for (key, cipher_bytes) in rows {
                if let Ok(plain) = self.cipher.open(&cipher_bytes) {
                    if let Ok(text) = std::str::from_utf8(&plain) {
                        if !text.trim().is_empty() {
                            payload.secrets.push(BackupSecretEntry {
                                key,
                                value: text.to_string(),
                            });
                        }
                    }
                }
            }
            if let Some(full_proxy) = loaded_custom_proxy_unredacted {
                if !payload.secrets.iter().any(|s| s.key == "custom_proxy_url") {
                    payload.secrets.push(BackupSecretEntry {
                        key: "custom_proxy_url".to_string(),
                        value: full_proxy,
                    });
                }
            }
        }
        if options.include_local_prefs {
            payload.local_prefs = BackupLocalPrefs {
                academy_completed_json: options
                    .local_prefs
                    .academy_completed_json
                    .as_ref()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
                futures_copy_sizer_json: options
                    .local_prefs
                    .futures_copy_sizer_json
                    .as_ref()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
            };
        }

        let summary = compute_summary(&payload);
        let payload_json = Zeroizing::new(
            serde_json::to_vec(&payload).map_err(|e| StorageError::Json(e.to_string()))?,
        );
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);

        let envelope = if let Some(pass) = passphrase_clean {
            let meta = BackupEnvelope {
                magic: BACKUP_MAGIC.to_string(),
                format_version: BACKUP_FORMAT_VERSION,
                app_version: app_version.to_string(),
                exported_at_ms: now_ms,
                encrypted: true,
                kdf: None,
                cipher: Some("CHACHA20-POLY1305".to_string()),
                nonce_b64: None,
                summary: summary.clone(),
                payload_b64: String::new(),
            };
            let (kdf, nonce_b64, payload_b64) = encrypt_payload(&payload_json, &pass, &meta)?;
            BackupEnvelope {
                kdf: Some(kdf),
                nonce_b64: Some(nonce_b64),
                payload_b64,
                ..meta
            }
        } else {
            BackupEnvelope {
                magic: BACKUP_MAGIC.to_string(),
                format_version: BACKUP_FORMAT_VERSION,
                app_version: app_version.to_string(),
                exported_at_ms: now_ms,
                encrypted: false,
                kdf: None,
                cipher: None,
                nonce_b64: None,
                summary: summary.clone(),
                payload_b64: encode_base64(&payload_json),
            }
        };

        let content = serde_json::to_string_pretty(&envelope)
            .map_err(|e| StorageError::Json(e.to_string()))?;
        let filename = format!("bcm-terminal-backup-v{app_version}-{now_ms}.bcmbackup");
        Ok(BackupExportResult {
            filename,
            content,
            encrypted: envelope.encrypted,
            summary,
        })
    }

    pub fn preview_backup(
        &self,
        raw_content: &str,
        passphrase: Option<&str>,
    ) -> Result<BackupPreviewResult, StorageError> {
        let envelope = parse_envelope(raw_content)?;
        let pass = passphrase.map(str::trim).filter(|s| !s.is_empty());
        if envelope.encrypted && pass.is_none() {
            return Ok(BackupPreviewResult {
                format_version: envelope.format_version,
                app_version: envelope.app_version,
                exported_at_ms: envelope.exported_at_ms,
                encrypted: true,
                locked: true,
                summary: envelope.summary,
                secret_keys: Vec::new(),
            });
        }

        let payload_bytes = if envelope.encrypted {
            decrypt_payload(&envelope, pass.expect("checked above"))?
        } else {
            Zeroizing::new(decode_base64(&envelope.payload_b64)?)
        };
        let payload: BackupPayload = serde_json::from_slice(&payload_bytes)
            .map_err(|e| StorageError::Json(format!("备份负载反序列化失败：{e}")))?;

        let summary = compute_summary(&payload);
        let secret_keys = payload.secrets.into_iter().map(|s| s.key).collect();
        Ok(BackupPreviewResult {
            format_version: envelope.format_version,
            app_version: envelope.app_version,
            exported_at_ms: envelope.exported_at_ms,
            encrypted: envelope.encrypted,
            locked: false,
            summary,
            secret_keys,
        })
    }

    pub fn inspect_backup_for_import(
        &self,
        raw_content: &str,
        passphrase: Option<&str>,
        mode: BackupImportMode,
    ) -> Result<PreparedBackupImport, StorageError> {
        let envelope = parse_envelope(raw_content)?;
        let pass = passphrase.map(str::trim).filter(|s| !s.is_empty());
        let payload_bytes = if envelope.encrypted {
            let p = pass.ok_or_else(|| {
                StorageError::Json("该备份文件已加密，请输入备份口令后再导入".to_string())
            })?;
            decrypt_payload(&envelope, p)?
        } else {
            Zeroizing::new(decode_base64(&envelope.payload_b64)?)
        };

        let mut payload: BackupPayload = serde_json::from_slice(&payload_bytes)
            .map_err(|e| StorageError::Json(format!("备份负载反序列化失败：{e}")))?;

        // Infer section flags for forward/backward compatibility if older payload omitted explicit booleans.
        let includes_settings = payload.includes_settings || payload.settings.is_some();
        let includes_anomaly = payload.includes_anomaly || payload.anomaly_config.is_some();
        let includes_traders = payload.includes_traders
            || !payload.watched_traders.is_empty()
            || !payload.price_alert_rules.is_empty();
        let includes_square = payload.includes_square
            || !payload.watched_square_creators.is_empty()
            || !payload.square_bookmarks.is_empty();
        let includes_strategy = payload.includes_strategy
            || payload.strategy_state.is_some()
            || payload.meme_sniper_state.is_some();
        let includes_secrets = payload.includes_secrets || !payload.secrets.is_empty();

        // Normalize CustomProxy userinfo and prevent writing an unresolvable `***@` placeholder.
        let mut proxy_reset_to_direct = false;
        if let Some(ref mut settings) = payload.settings {
            if let ProxyMode::CustomProxy { ref mut url } = settings.proxy_mode {
                let trimmed = url.trim().to_string();
                let redacted = redact_url_userinfo(&trimmed);
                if url_has_redacted_userinfo(&trimmed) {
                    let backup_has_proxy_secret = payload
                        .secrets
                        .iter()
                        .any(|s| s.key == "custom_proxy_url" && !s.value.trim().is_empty());
                    let target_keeps_existing_proxy_secret = !(mode == BackupImportMode::Replace
                        && includes_secrets)
                        && self.has_secret("custom_proxy_url").unwrap_or(false);
                    if !backup_has_proxy_secret && !target_keeps_existing_proxy_secret {
                        settings.proxy_mode = ProxyMode::DirectFirstAuto;
                        proxy_reset_to_direct = true;
                    } else {
                        *url = redacted;
                    }
                } else if redacted != trimmed {
                    // External/handcrafted backup carried plaintext proxy credentials in settings.proxy_mode:
                    // move full URL into secrets["custom_proxy_url"] and store redacted URL in kv_settings.
                    if !payload.secrets.iter().any(|s| s.key == "custom_proxy_url") {
                        payload.secrets.push(BackupSecretEntry {
                            key: "custom_proxy_url".to_string(),
                            value: trimmed,
                        });
                    }
                    *url = redacted;
                }
            }
        }

        let summary = compute_summary(&payload);
        Ok(PreparedBackupImport {
            app_version: envelope.app_version,
            summary,
            includes_settings,
            includes_anomaly,
            includes_traders,
            includes_square,
            includes_strategy,
            includes_secrets,
            settings: payload.settings,
            anomaly_config: payload.anomaly_config,
            watched_traders: payload.watched_traders,
            price_alert_rules: payload.price_alert_rules,
            watched_square_creators: payload.watched_square_creators,
            square_bookmarks: payload.square_bookmarks,
            strategy_state: payload.strategy_state,
            meme_sniper_state: payload.meme_sniper_state,
            secrets: payload.secrets,
            local_prefs: payload.local_prefs,
            proxy_reset_to_direct,
        })
    }

    pub fn commit_prepared_backup(
        &self,
        prepared: &PreparedBackupImport,
        mode: BackupImportMode,
    ) -> Result<BackupImportResult, StorageError> {
        self.ensure_writable_schema()?;

        let mut sealed_secrets: Vec<(String, Vec<u8>)> = Vec::with_capacity(prepared.secrets.len());
        for entry in &prepared.secrets {
            let key = entry.key.trim();
            let val = entry.value.trim();
            if key.is_empty() || val.is_empty() {
                continue;
            }
            let sealed = self.cipher.seal(val.as_bytes())?;
            sealed_secrets.push((key.to_string(), sealed));
        }

        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);

        self.db_write_ops.fetch_add(1, Ordering::Relaxed);
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;

        if let Some(ref settings) = prepared.settings {
            let safe_settings = redact_settings_for_backup(settings.clone());
            let raw = serde_json::to_string(&safe_settings)
                .map_err(|e| StorageError::Json(e.to_string()))?;
            match mode {
                BackupImportMode::Replace => {
                    tx.execute(
                        "INSERT INTO kv_settings (id, json) VALUES (1, ?1)
                         ON CONFLICT(id) DO UPDATE SET json = excluded.json",
                        params![raw],
                    )
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
                }
                BackupImportMode::Merge => {
                    tx.execute(
                        "INSERT OR IGNORE INTO kv_settings (id, json) VALUES (1, ?1)",
                        params![raw],
                    )
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
                }
            }
        }

        if let Some(ref anomaly_cfg) = prepared.anomaly_config {
            let raw = serde_json::to_string(anomaly_cfg)
                .map_err(|e| StorageError::Json(e.to_string()))?;
            match mode {
                BackupImportMode::Replace => {
                    tx.execute(
                        "INSERT INTO kv_anomaly_config (id, json) VALUES (1, ?1)
                         ON CONFLICT(id) DO UPDATE SET json = excluded.json",
                        params![raw],
                    )
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
                }
                BackupImportMode::Merge => {
                    tx.execute(
                        "INSERT OR IGNORE INTO kv_anomaly_config (id, json) VALUES (1, ?1)",
                        params![raw],
                    )
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
                }
            }
        }

        if mode == BackupImportMode::Replace && prepared.includes_traders {
            tx.execute("DELETE FROM watched_traders", [])
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            tx.execute("DELETE FROM price_alert_rules", [])
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        }
        for trader in &prepared.watched_traders {
            let tier_json = serde_json::to_string(&trader.tier)
                .map_err(|e| StorageError::Json(e.to_string()))?;
            let sql = match mode {
                BackupImportMode::Replace => {
                    "INSERT INTO watched_traders (portfolio_id, nickname, avatar_url, tier, alerts_enabled, phone_call_enabled, added_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(portfolio_id) DO UPDATE SET
                       nickname = excluded.nickname,
                       avatar_url = excluded.avatar_url,
                       tier = excluded.tier,
                       alerts_enabled = excluded.alerts_enabled,
                       phone_call_enabled = excluded.phone_call_enabled"
                }
                BackupImportMode::Merge => {
                    "INSERT OR IGNORE INTO watched_traders (portfolio_id, nickname, avatar_url, tier, alerts_enabled, phone_call_enabled, added_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"
                }
            };
            tx.execute(
                sql,
                params![
                    trader.portfolio_id,
                    trader.nickname,
                    trader.avatar_url,
                    tier_json,
                    if trader.alerts_enabled { 1 } else { 0 },
                    if trader.phone_call_enabled { 1 } else { 0 },
                    trader.added_at_ms,
                ],
            )
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        }

        for rule in &prepared.price_alert_rules {
            let rule_json =
                serde_json::to_string(rule).map_err(|e| StorageError::Json(e.to_string()))?;
            let sql = match mode {
                BackupImportMode::Replace => {
                    "INSERT INTO price_alert_rules (id, created_at_ms, rule_json) VALUES (?1, ?2, ?3)
                     ON CONFLICT(id) DO UPDATE SET rule_json = excluded.rule_json"
                }
                BackupImportMode::Merge => {
                    "INSERT OR IGNORE INTO price_alert_rules (id, created_at_ms, rule_json) VALUES (?1, ?2, ?3)"
                }
            };
            tx.execute(sql, params![rule.id, rule.created_at_ms, rule_json])
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        }

        if mode == BackupImportMode::Replace && prepared.includes_square {
            tx.execute("DELETE FROM watched_square_creators", [])
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            tx.execute("DELETE FROM square_bookmarks", [])
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        }
        for creator in &prepared.watched_square_creators {
            let sql = match mode {
                BackupImportMode::Replace => {
                    "INSERT INTO watched_square_creators (author_id, username, author_name, avatar_url, alerts_enabled, phone_call_enabled, last_seen_post_id, last_seen_post_ts, added_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                     ON CONFLICT(author_id) DO UPDATE SET
                       username = excluded.username,
                       author_name = excluded.author_name,
                       avatar_url = excluded.avatar_url,
                       alerts_enabled = excluded.alerts_enabled,
                       phone_call_enabled = excluded.phone_call_enabled,
                       last_seen_post_id = excluded.last_seen_post_id,
                       last_seen_post_ts = excluded.last_seen_post_ts"
                }
                BackupImportMode::Merge => {
                    "INSERT OR IGNORE INTO watched_square_creators (author_id, username, author_name, avatar_url, alerts_enabled, phone_call_enabled, last_seen_post_id, last_seen_post_ts, added_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"
                }
            };
            tx.execute(
                sql,
                params![
                    creator.author_id,
                    creator.username,
                    creator.author_name,
                    creator.avatar_url,
                    if creator.alerts_enabled { 1 } else { 0 },
                    if creator.phone_call_enabled { 1 } else { 0 },
                    creator.last_seen_post_id,
                    creator.last_seen_post_ts,
                    creator.added_at_ms,
                ],
            )
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        }

        for bm in &prepared.square_bookmarks {
            if bm.post_id.trim().is_empty() {
                continue;
            }
            let sql = match mode {
                BackupImportMode::Replace => {
                    "INSERT INTO square_bookmarks (post_id, created_at_ms, post_json) VALUES (?1, ?2, ?3)
                     ON CONFLICT(post_id) DO UPDATE SET created_at_ms = excluded.created_at_ms, post_json = excluded.post_json"
                }
                BackupImportMode::Merge => {
                    "INSERT OR IGNORE INTO square_bookmarks (post_id, created_at_ms, post_json) VALUES (?1, ?2, ?3)"
                }
            };
            tx.execute(sql, params![bm.post_id, bm.created_at_ms, bm.post_json])
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        }

        if let Some(ref strat) = prepared.strategy_state {
            match mode {
                BackupImportMode::Replace => {
                    tx.execute(
                        "INSERT INTO strategy_state (id, config_json, portfolio_json, updated_at_ms)
                         VALUES (1, ?1, ?2, ?3)
                         ON CONFLICT(id) DO UPDATE SET
                           config_json = excluded.config_json,
                           portfolio_json = excluded.portfolio_json,
                           updated_at_ms = excluded.updated_at_ms",
                        params![strat.config_json, strat.portfolio_json, now_ms],
                    )
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
                }
                BackupImportMode::Merge => {
                    tx.execute(
                        "INSERT OR IGNORE INTO strategy_state (id, config_json, portfolio_json, updated_at_ms)
                         VALUES (1, ?1, ?2, ?3)",
                        params![strat.config_json, strat.portfolio_json, now_ms],
                    )
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
                }
            }
        }

        if let Some(ref meme) = prepared.meme_sniper_state {
            match mode {
                BackupImportMode::Replace => {
                    tx.execute(
                        "INSERT INTO meme_sniper_state (id, config_json, portfolio_json, updated_at_ms)
                         VALUES (1, ?1, ?2, ?3)
                         ON CONFLICT(id) DO UPDATE SET
                           config_json = excluded.config_json,
                           portfolio_json = excluded.portfolio_json,
                           updated_at_ms = excluded.updated_at_ms",
                        params![meme.config_json, meme.portfolio_json, now_ms],
                    )
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
                }
                BackupImportMode::Merge => {
                    tx.execute(
                        "INSERT OR IGNORE INTO meme_sniper_state (id, config_json, portfolio_json, updated_at_ms)
                         VALUES (1, ?1, ?2, ?3)",
                        params![meme.config_json, meme.portfolio_json, now_ms],
                    )
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
                }
            }
        }

        let mut imported_secrets_count = 0u32;
        if prepared.includes_secrets && mode == BackupImportMode::Replace {
            if prepared.includes_settings {
                tx.execute("DELETE FROM secrets", [])
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            } else {
                // Preserve target custom_proxy_url when settings were not part of this Replace import.
                tx.execute("DELETE FROM secrets WHERE key != 'custom_proxy_url'", [])
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            }
        }
        for (key, sealed) in &sealed_secrets {
            match mode {
                BackupImportMode::Replace => {
                    tx.execute(
                        "INSERT INTO secrets (key, ciphertext, updated_at) VALUES (?1, ?2, ?3)
                         ON CONFLICT(key) DO UPDATE SET ciphertext = excluded.ciphertext, updated_at = excluded.updated_at",
                        params![key, sealed, now_ms],
                    )
                    .map_err(|e| StorageError::Sqlite(e.to_string()))?;
                    imported_secrets_count += 1;
                }
                BackupImportMode::Merge => {
                    let exists: Option<String> = tx
                        .query_row("SELECT key FROM secrets WHERE key = ?1", params![key], |r| r.get(0))
                        .optional()
                        .map_err(|e| StorageError::Sqlite(e.to_string()))?;
                    if exists.is_none() {
                        tx.execute(
                            "INSERT INTO secrets (key, ciphertext, updated_at) VALUES (?1, ?2, ?3)",
                            params![key, sealed, now_ms],
                        )
                        .map_err(|e| StorageError::Sqlite(e.to_string()))?;
                        imported_secrets_count += 1;
                    }
                }
            }
        }

        tx.commit().map_err(|e| StorageError::Sqlite(e.to_string()))?;

        Ok(BackupImportResult {
            mode,
            app_version: prepared.app_version.clone(),
            summary: prepared.summary.clone(),
            imported_secrets_count,
            local_prefs: prepared.local_prefs.clone(),
            proxy_reset_to_direct: prepared.proxy_reset_to_direct,
        })
    }

    pub fn import_backup(
        &self,
        raw_content: &str,
        passphrase: Option<&str>,
        mode: BackupImportMode,
    ) -> Result<BackupImportResult, StorageError> {
        let prepared = self.inspect_backup_for_import(raw_content, passphrase, mode)?;
        self.commit_prepared_backup(&prepared, mode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform_cipher_in_memory;
    use bcm_core::WatchTier;

    #[test]
    fn test_encrypted_backup_roundtrip_preview_and_cross_machine_reencrypt() {
        let dir_src = tempfile::tempdir().expect("src dir");
        let dir_dst = tempfile::tempdir().expect("dst dir");
        let src_store = Storage::open(
            &dir_src.path().join("src.sqlite3"),
            platform_cipher_in_memory().expect("src cipher"),
        )
        .expect("open src");
        let dst_store = Storage::open(
            &dir_dst.path().join("dst.sqlite3"),
            platform_cipher_in_memory().expect("dst cipher"),
        )
        .expect("open dst");

        let settings = AppSettings {
            proxy_mode: ProxyMode::CustomProxy {
                url: "http://proxyuser:proxypass@127.0.0.1:7890".to_string(),
            },
            feishu_enabled: true,
            ..Default::default()
        };
        src_store.save_settings(&settings).expect("save settings");
        src_store
            .set_secret("feishu_webhook", "https://open.feishu.cn/open-apis/bot/v2/hook/secret123")
            .expect("save secret");
        src_store
            .upsert_watched_trader(&WatchedTraderRecord {
                portfolio_id: "trader-1".to_string(),
                nickname: "Alpha".to_string(),
                avatar_url: None,
                tier: WatchTier::VipSubSecond,
                alerts_enabled: true,
                phone_call_enabled: false,
                added_at_ms: 1000,
            })
            .expect("upsert trader");

        // Secret export requires passphrase
        let no_pass = src_store.export_backup(
            "0.5.37",
            &BackupExportOptions {
                include_secrets: true,
                passphrase: None,
                ..Default::default()
            },
        );
        assert!(no_pass.is_err());

        let exported = src_store
            .export_backup(
                "0.5.37",
                &BackupExportOptions {
                    passphrase: Some("my-strong-passphrase".to_string()),
                    local_prefs: BackupLocalPrefs {
                        academy_completed_json: Some("[\"lesson-01\"]".to_string()),
                        futures_copy_sizer_json: Some("{\"capitalInput\":\"5000\"}".to_string()),
                    },
                    ..Default::default()
                },
            )
            .expect("export backup");
        assert!(exported.encrypted);
        assert!(!exported.content.contains("secret123"));
        assert!(!exported.content.contains("proxypass"));

        // Tampering with authenticated header/summary/KDF must fail AEAD authentication
        let mut tampered: serde_json::Value =
            serde_json::from_str(&exported.content).expect("parse envelope");
        tampered["summary"]["watched_traders_count"] = serde_json::json!(999);
        assert!(dst_store
            .preview_backup(&tampered.to_string(), Some("my-strong-passphrase"))
            .is_err());

        let mut extreme_kdf: serde_json::Value =
            serde_json::from_str(&exported.content).expect("parse envelope");
        extreme_kdf["kdf"]["iterations"] = serde_json::json!(u32::MAX);
        assert!(dst_store
            .preview_backup(&extreme_kdf.to_string(), Some("my-strong-passphrase"))
            .is_err());

        // Locked preview without passphrase shows summary without revealing secret keys
        let locked_preview = dst_store
            .preview_backup(&exported.content, None)
            .expect("locked preview");
        assert!(locked_preview.locked);
        assert_eq!(locked_preview.summary.watched_traders_count, 1);
        assert!(locked_preview.secret_keys.is_empty());

        // Wrong passphrase must fail AEAD authentication
        assert!(dst_store
            .preview_backup(&exported.content, Some("wrong-pass"))
            .is_err());

        // Unlocked preview with correct passphrase
        let unlocked = dst_store
            .preview_backup(&exported.content, Some("my-strong-passphrase"))
            .expect("unlocked preview");
        assert!(!unlocked.locked);
        assert!(unlocked.secret_keys.contains(&"feishu_webhook".to_string()));

        // Import into destination DB with its own cipher
        let imported = dst_store
            .import_backup(
                &exported.content,
                Some("my-strong-passphrase"),
                BackupImportMode::Replace,
            )
            .expect("import backup");
        assert!(!imported.proxy_reset_to_direct);
        assert_eq!(imported.imported_secrets_count, 2); // custom_proxy_url + feishu_webhook
        assert_eq!(
            imported.local_prefs.academy_completed_json.as_deref(),
            Some("[\"lesson-01\"]")
        );

        let dst_settings = dst_store.load_settings().expect("dst settings");
        assert!(dst_settings.feishu_enabled);
        assert_eq!(
            dst_settings.proxy_mode,
            ProxyMode::CustomProxy {
                url: "http://proxyuser:proxypass@127.0.0.1:7890".to_string()
            }
        );
        let dst_feishu = dst_store
            .get_secret("feishu_webhook")
            .expect("get feishu")
            .expect("feishu present");
        assert_eq!(
            dst_feishu.as_str(),
            "https://open.feishu.cn/open-apis/bot/v2/hook/secret123"
        );
    }

    #[test]
    fn test_backup_import_merge_replace_empty_lists_and_custom_proxy_without_secrets() {
        let dir_src = tempfile::tempdir().expect("src");
        let dir_dst = tempfile::tempdir().expect("dst");
        let src_store = Storage::open(
            &dir_src.path().join("src.sqlite3"),
            platform_cipher_in_memory().expect("src cipher"),
        )
        .expect("src");
        let dst_store = Storage::open(
            &dir_dst.path().join("dst.sqlite3"),
            platform_cipher_in_memory().expect("dst cipher"),
        )
        .expect("dst");

        // Destination initially has a watched trader and a secret
        dst_store
            .upsert_watched_trader(&WatchedTraderRecord {
                portfolio_id: "t-existing".to_string(),
                nickname: "ExistingTrader".to_string(),
                avatar_url: None,
                tier: WatchTier::VipSubSecond,
                alerts_enabled: true,
                phone_call_enabled: true,
                added_at_ms: 1000,
            })
            .expect("dst trader");
        dst_store
            .set_secret("feishu_webhook", "existing_hook")
            .expect("dst secret");

        // Source has CustomProxy with password, but exports WITHOUT secrets and with 0 watched traders
        let src_settings = AppSettings {
            proxy_mode: ProxyMode::CustomProxy {
                url: "http://alice:pw@127.0.0.1:7890".to_string(),
            },
            ..Default::default()
        };
        src_store.save_settings(&src_settings).expect("src settings");

        let no_secret_export = src_store
            .export_backup(
                "0.5.37",
                &BackupExportOptions {
                    include_secrets: false,
                    ..Default::default()
                },
            )
            .expect("export without secrets");
        assert!(!no_secret_export.encrypted);

        // Replace import with 0 traders must clear dst's watched_traders and reset unresolvable ***@ proxy
        let replace_res = dst_store
            .import_backup(&no_secret_export.content, None, BackupImportMode::Replace)
            .expect("replace import");
        assert!(replace_res.proxy_reset_to_direct);
        assert!(dst_store.list_watched_traders().expect("list").is_empty());
        let loaded = dst_store.load_settings_with_status().expect("load");
        assert_eq!(loaded.settings.proxy_mode, ProxyMode::DirectFirstAuto);
        assert!(loaded.custom_proxy_secret_issue.is_none());

        // Non-final base64 padding must be rejected
        assert!(decode_base64("AA==AAAA").is_err());
    }
}
