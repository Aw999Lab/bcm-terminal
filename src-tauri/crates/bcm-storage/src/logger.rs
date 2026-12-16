use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Once, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_LOG_FILE_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_LOG_FILES: usize = 5;
const ACTIVE_LOG_FILENAME: &str = "bcm.log";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

fn format_utc_timestamp_ms(unix_ms: u128) -> String {
    let total_secs = (unix_ms / 1000) as i64;
    let millis = (unix_ms % 1000) as u32;
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    // Howard Hinnant civil-from-days algorithm (UTC proleptic Gregorian calendar).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if month <= 2 { 1 } else { 0 };

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

fn redact_marker_values(input: &str, markers: &[&str], stop_chars: &[u8]) -> String {
    let mut out = input.to_string();
    for marker in markers {
        let marker_lower = marker.to_ascii_lowercase();
        let mut search_from = 0usize;
        while let Some(rel) = out[search_from..].to_ascii_lowercase().find(&marker_lower) {
            let idx = search_from + rel;
            let mut val_start = idx + marker.len();
            let bytes = out.as_bytes();
            while val_start < bytes.len() && bytes[val_start] == b' ' {
                val_start += 1;
            }
            let mut val_end = val_start;
            while val_end < bytes.len() && !stop_chars.contains(&bytes[val_end]) {
                val_end += 1;
            }
            if val_end > val_start {
                let mut next = String::with_capacity(out.len());
                next.push_str(&out[..val_start]);
                next.push_str("<redacted>");
                next.push_str(&out[val_end..]);
                out = next;
                search_from = val_start + "<redacted>".len();
            } else {
                search_from = val_start;
            }
        }
    }
    out
}

fn redact_query_and_header_secrets(input: &str) -> String {
    let mut out = input.to_string();
    for key in [
        "token=",
        "api_key=",
        "apikey=",
        "secret=",
        "password=",
        "passphrase=",
        "webhook=",
        "uid=",
    ] {
        let lower = out.to_ascii_lowercase();
        let mut rebuilt = String::with_capacity(out.len());
        let mut cursor = 0usize;
        while let Some(rel) = lower[cursor..].find(key) {
            let start = cursor + rel;
            let val_start = start + key.len();
            let mut val_end = val_start;
            let bytes = out.as_bytes();
            while val_end < bytes.len()
                && !matches!(bytes[val_end], b'&' | b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\'' | b')' | b',')
            {
                val_end += 1;
            }
            rebuilt.push_str(&out[cursor..val_start]);
            rebuilt.push_str("<redacted>");
            cursor = val_end;
        }
        rebuilt.push_str(&out[cursor..]);
        out = rebuilt;
    }

    // Scrub all occurrences of Feishu / Lark bot webhook hook IDs and Bearer / API key headers (case-insensitive).
    out = redact_marker_values(
        &out,
        &[
            "open.feishu.cn/open-apis/bot/v2/hook/",
            "open.larksuite.com/open-apis/bot/v2/hook/",
        ],
        b"?& /\'\"),;",
    );
    redact_marker_values(
        &out,
        &["bearer ", "x-mbx-apikey:", "cg-api-key:", "x-api-key:"],
        b" \t\r\n\"\',;",
    )
}

fn scrub_embedded_home_paths(input: &str) -> String {
    let mut out = input.to_string();
    for needle in ["C:\\Users\\", "C:/Users/", "/Users/", "/home/"] {
        loop {
            let lower = out.to_ascii_lowercase();
            let needle_lower = needle.to_ascii_lowercase();
            let Some(pos) = lower.find(&needle_lower) else {
                break;
            };
            let mut end = pos + needle.len();
            let bytes = out.as_bytes();
            while end < bytes.len()
                && !matches!(bytes[end], b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\'' | b')' | b']' | b',')
            {
                end += 1;
            }
            let mut next = String::with_capacity(out.len());
            next.push_str(&out[..pos]);
            next.push_str("[本地路径已脱敏]");
            next.push_str(&out[end..]);
            out = next;
        }
    }
    out
}

/// Redacts local user paths, proxy userinfo, webhooks, and API/channel secrets before logging or exporting.
pub fn redact_log_message(raw: &str) -> String {
    let single_line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let ui_sanitized = bcm_core::sanitize_error_for_ui(&single_line);
    let paths_scrubbed = scrub_embedded_home_paths(&ui_sanitized);
    redact_query_and_header_secrets(&paths_scrubbed)
}

pub struct RollingFileLogger {
    dir: PathBuf,
    max_bytes: u64,
    max_files: usize,
    lock: Mutex<()>,
}

impl RollingFileLogger {
    pub fn new(dir: PathBuf) -> Result<Self, std::io::Error> {
        Self::with_limits(dir, MAX_LOG_FILE_BYTES, MAX_LOG_FILES)
    }

    pub fn with_limits(
        dir: PathBuf,
        max_bytes: u64,
        max_files: usize,
    ) -> Result<Self, std::io::Error> {
        fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            max_bytes: max_bytes.max(128),
            max_files: max_files.max(1),
            lock: Mutex::new(()),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn active_path(&self) -> PathBuf {
        self.dir.join(ACTIVE_LOG_FILENAME)
    }

    fn archive_path(&self, index: usize) -> PathBuf {
        self.dir.join(format!("{ACTIVE_LOG_FILENAME}.{index}"))
    }

    fn rotate_locked(&self) {
        if self.max_files <= 1 {
            let _ = fs::remove_file(self.active_path());
            return;
        }
        let oldest = self.archive_path(self.max_files - 1);
        let _ = fs::remove_file(&oldest);
        for idx in (1..self.max_files - 1).rev() {
            let src = self.archive_path(idx);
            if src.exists() {
                let dst = self.archive_path(idx + 1);
                let _ = fs::rename(&src, &dst);
            }
        }
        let active = self.active_path();
        if active.exists() {
            let _ = fs::rename(&active, self.archive_path(1));
        }
    }

    pub fn write(&self, level: LogLevel, target: &str, msg: &str) {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let ts = format_utc_timestamp_ms(now_ms);
        let safe_target = target.trim();
        let safe_target = if safe_target.is_empty() {
            "app"
        } else {
            safe_target
        };
        let redacted = redact_log_message(msg);
        let line = format!("[{ts}] [{}] [{safe_target}] {redacted}\n", level.as_str());

        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let active = self.active_path();
        let current_len = fs::metadata(&active).map(|m| m.len()).unwrap_or(0);
        if current_len > 0 && current_len.saturating_add(line.len() as u64) > self.max_bytes {
            self.rotate_locked();
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&active) {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
            }
            let _ = file.write_all(line.as_bytes());
            let _ = file.flush();
        }
    }

    pub fn read_recent_lines(&self, max_lines: usize) -> Vec<String> {
        if max_lines == 0 {
            return Vec::new();
        }
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut paths = Vec::new();
        for idx in (1..self.max_files).rev() {
            let p = self.archive_path(idx);
            if p.exists() {
                paths.push(p);
            }
        }
        let active = self.active_path();
        if active.exists() {
            paths.push(active);
        }

        let mut all_lines = Vec::new();
        for p in paths {
            if let Ok(text) = fs::read_to_string(&p) {
                for line in text.lines() {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        all_lines.push(redact_log_message(trimmed));
                    }
                }
            }
        }
        if all_lines.len() > max_lines {
            all_lines.split_off(all_lines.len() - max_lines)
        } else {
            all_lines
        }
    }
}

struct AsyncLogEntry {
    logger: Arc<RollingFileLogger>,
    level: LogLevel,
    target: String,
    msg: String,
}

static GLOBAL_LOGGER: RwLock<Option<Arc<RollingFileLogger>>> = RwLock::new(None);
static PANIC_HOOK_ONCE: Once = Once::new();
static ASYNC_LOG_TX: std::sync::OnceLock<std::sync::mpsc::SyncSender<AsyncLogEntry>> =
    std::sync::OnceLock::new();

fn async_log_sender() -> &'static std::sync::mpsc::SyncSender<AsyncLogEntry> {
    ASYNC_LOG_TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<AsyncLogEntry>(256);
        let _ = std::thread::Builder::new()
            .name("bcm-rolling-logger".to_string())
            .spawn(move || {
                while let Ok(entry) = rx.recv() {
                    entry.logger.write(entry.level, &entry.target, &entry.msg);
                }
            });
        tx
    })
}

pub fn init_rolling_logger(log_dir: &Path) -> Result<Arc<RollingFileLogger>, std::io::Error> {
    let logger = Arc::new(RollingFileLogger::new(log_dir.to_path_buf())?);
    let mut slot = GLOBAL_LOGGER.write().unwrap_or_else(|p| p.into_inner());
    *slot = Some(logger.clone());
    let _ = async_log_sender();
    Ok(logger)
}

pub fn global_logger() -> Option<Arc<RollingFileLogger>> {
    GLOBAL_LOGGER
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
}

/// Non-blocking log dispatch safe to call from async Tokio workers; drops only when queue is saturated.
pub fn log_event(level: LogLevel, target: &str, msg: &str) {
    if let Some(logger) = global_logger() {
        let _ = async_log_sender().try_send(AsyncLogEntry {
            logger,
            level,
            target: target.to_string(),
            msg: msg.to_string(),
        });
    }
}

pub fn read_recent_app_logs(max_lines: usize) -> Vec<String> {
    global_logger()
        .map(|logger| logger.read_recent_lines(max_lines))
        .unwrap_or_default()
}

fn format_panic_info(info: &std::panic::PanicHookInfo<'_>) -> String {
    let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_string()
    };
    let location = info
        .location()
        .map(|loc| {
            let file = Path::new(loc.file())
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("unknown");
            format!("{file}:{}:{}", loc.line(), loc.column())
        })
        .unwrap_or_else(|| "unknown".to_string());
    format!("panic at {location}: {payload}")
}

pub fn install_panic_hook() {
    PANIC_HOOK_ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let summary = format_panic_info(info);
            // Panic hook writes synchronously so crash details flush before process abort.
            if let Some(logger) = global_logger() {
                logger.write(LogLevel::Error, "panic", &summary);
            }
            previous(info);
        }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_redact_log_message_scrubs_paths_userinfo_and_tokens() {
        let raw = concat!(
            "failed opening C:\\",
            "Users\\alice\\AppData\\bcm.db via http://bob:pass123@127.0.0.1:7890 with https://open.feishu.cn/open-apis/bot/v2/hook/secretHook999 and https://open.larksuite.com/open-apis/bot/v2/hook/larkHook888 and ?token=my_secret_tok&api_key=ak_123456 bearer superSecretBearer X-MBX-APIKEY: binKey777"
        );
        let redacted = redact_log_message(raw);
        assert!(!redacted.contains("alice"), "got: {redacted}");
        assert!(!redacted.contains("bob"), "got: {redacted}");
        assert!(!redacted.contains("pass123"), "got: {redacted}");
        assert!(!redacted.contains("secretHook999"), "got: {redacted}");
        assert!(!redacted.contains("larkHook888"), "got: {redacted}");
        assert!(!redacted.contains("my_secret_tok"), "got: {redacted}");
        assert!(!redacted.contains("ak_123456"), "got: {redacted}");
        assert!(!redacted.contains("superSecretBearer"), "got: {redacted}");
        assert!(!redacted.contains("binKey777"), "got: {redacted}");
        assert!(redacted.contains("http://***@127.0.0.1:7890"));
    }

    #[test]
    fn test_rolling_file_logger_rotates_and_caps_file_count() {
        let dir = tempfile::tempdir().expect("tempdir");
        let logger = RollingFileLogger::with_limits(dir.path().to_path_buf(), 220, 5)
            .expect("init logger");

        for i in 0..40 {
            logger.write(
                LogLevel::Error,
                "worker",
                &format!("event #{i:02} failed at {}alice/secret_{i}.db", concat!("/", "Users/")),
            );
        }

        let files: Vec<String> = fs::read_dir(dir.path())
            .expect("readdir")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(files.len() <= 5, "must keep at most 5 files, got {files:?}");
        assert!(files.contains(&"bcm.log".to_string()));
        assert!(files.contains(&"bcm.log.1".to_string()));

        let recent = logger.read_recent_lines(10);
        assert_eq!(recent.len(), 10);
        assert!(recent.last().unwrap().contains("event #39"));
        assert!(recent.iter().all(|l| !l.contains("alice")));
    }

    #[test]
    fn test_panic_hook_records_redacted_panic_into_logger() {
        let dir = tempfile::tempdir().expect("tempdir");
        let logger = init_rolling_logger(dir.path()).expect("init global logger");
        install_panic_hook();

        let res = std::panic::catch_unwind(|| {
            panic!(
                "boom at {}alice/secret.sqlite3 token=leak123",
                concat!("/", "Users/")
            );
        });
        assert!(res.is_err());

        let lines = logger.read_recent_lines(20);
        assert!(
            lines.iter().any(|l| l.contains("[ERROR] [panic]") && l.contains("boom at")),
            "expected panic entry in log lines: {lines:?}"
        );
        assert!(lines.iter().all(|l| !l.contains("alice") && !l.contains("leak123")));
    }
}
