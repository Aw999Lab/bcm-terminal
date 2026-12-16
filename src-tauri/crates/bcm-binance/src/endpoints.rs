use crate::{ensure_rustls_provider, BinanceNetError};
use bcm_core::{EndpointHealth, ProxyMode};
use futures_util::future::join_all;
use reqwest::header::{HeaderMap, HeaderValue};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::sync::RwLock as StdRwLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;

pub const MAX_HTTP_TEXT_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_HTTP_ERROR_BODY_BYTES: usize = 256 * 1024;
pub const MAX_NOTIFY_RESPONSE_BYTES: usize = 1024 * 1024;
pub const MAX_ONCHAIN_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Reads an HTTP response body with a strict `Content-Length` + streaming byte cap to prevent OOM
/// from malicious proxies or runaway upstream payloads.
pub async fn read_response_bytes_limited(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    if let Some(content_len) = resp.content_length() {
        if content_len > max_bytes as u64 {
            return Err(format!(
                "HTTP 响应体体积超出上限 ({content_len} > {max_bytes} 字节)"
            ));
        }
    }
    let initial_cap = resp
        .content_length()
        .map(|l| (l as usize).min(64 * 1024))
        .unwrap_or(0);
    let mut buf = Vec::with_capacity(initial_cap);
    while let Some(chunk) = resp.chunk().await.map_err(summarize_reqwest_error)? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!(
                "HTTP 响应体流式读取超出上限 ({max_bytes} 字节)"
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// Reads a UTF-8 HTTP text response body with a strict byte cap.
pub async fn read_response_text_limited(
    resp: reqwest::Response,
    max_bytes: usize,
) -> Result<String, String> {
    let bytes = read_response_bytes_limited(resp, max_bytes).await?;
    String::from_utf8(bytes).map_err(|_| "HTTP 响应体不是合法 UTF-8 文本".to_string())
}

/// Reads and deserializes a JSON HTTP response body with a strict byte cap.
pub async fn read_response_json_limited<T: serde::de::DeserializeOwned>(
    resp: reqwest::Response,
    max_bytes: usize,
) -> Result<T, String> {
    let bytes = read_response_bytes_limited(resp, max_bytes).await?;
    serde_json::from_slice(&bytes).map_err(|e| format!("JSON 响应解析失败: {e}"))
}

pub const DEFAULT_FAPI_ENDPOINTS: &[&str] = &[
    "https://fapi.binance.com",
    "https://www.binance.com",
    "https://www.binance.info",
];

pub const DEFAULT_BAPI_ENDPOINTS: &[&str] = &[
    "https://www.binance.com",
    "https://www.binance.info",
];

pub const CLIENT_USER_AGENT: &str = if cfg!(target_os = "windows") {
    concat!("BCM-Terminal/", env!("CARGO_PKG_VERSION"), " (Windows)")
} else if cfg!(target_os = "macos") {
    concat!("BCM-Terminal/", env!("CARGO_PKG_VERSION"), " (macOS)")
} else if cfg!(target_os = "android") {
    concat!("BCM-Terminal/", env!("CARGO_PKG_VERSION"), " (Android)")
} else {
    concat!("BCM-Terminal/", env!("CARGO_PKG_VERSION"), " (Linux)")
};

pub const HTTP_BROWSER_USER_AGENT: &str = if cfg!(target_os = "windows") {
    concat!("Mozilla/5.0 (Windows NT 10.0; Win64; x64) BCM-Terminal/", env!("CARGO_PKG_VERSION"))
} else if cfg!(target_os = "macos") {
    concat!("Mozilla/5.0 (Macintosh; Intel Mac OS X) BCM-Terminal/", env!("CARGO_PKG_VERSION"))
} else if cfg!(target_os = "android") {
    concat!("Mozilla/5.0 (Linux; Android) BCM-Terminal/", env!("CARGO_PKG_VERSION"))
} else {
    concat!("Mozilla/5.0 (X11; Linux x86_64) BCM-Terminal/", env!("CARGO_PKG_VERSION"))
};

enum ClientPassFailure {
    NonRetriable(BinanceNetError),
    Endpoints {
        errors: Vec<String>,
        any_non_transport: bool,
        any_throttle: bool,
        retry_after_hint: Option<Duration>,
    },
}

enum RequestPath<'a> {
    Static(&'a str),
    Dynamic(&'a (dyn Fn() -> String + Send + Sync)),
}

impl<'a> RequestPath<'a> {
    fn resolve(&self) -> std::borrow::Cow<'a, str> {
        match self {
            Self::Static(s) => std::borrow::Cow::Borrowed(s),
            Self::Dynamic(f) => std::borrow::Cow::Owned(f()),
        }
    }

    fn is_dynamic(&self) -> bool {
        matches!(self, Self::Dynamic(_))
    }
}

struct RequestSpec<'a> {
    path_source: RequestPath<'a>,
    post_body: Option<&'a serde_json::Value>,
    extra_headers: Option<&'a [(&'a str, &'a str)]>,
}

struct ClientTarget<'a> {
    client: &'a reqwest::Client,
    via_proxy: bool,
    skip_loopback: bool,
    record_failures: bool,
    abort_if_proxy_preferred: bool,
}

const THROTTLE_RETRY_BACKOFF_MS: &[u64] = &[750, 1600, 3200];
const PROBE_REQUEST_TIMEOUT: Duration = Duration::from_millis(2500);
const DEFAULT_ENDPOINT_DEMOTION_TTL: Duration = Duration::from_secs(300);
const DEFAULT_IP_BAN_COOLDOWN_SECS: u64 = 60;
const MIN_IP_BAN_COOLDOWN_SECS: u64 = 5;
const MAX_IP_BAN_COOLDOWN_SECS: u64 = 300;
const MIN_429_RETRY_AFTER_SECS: u64 = 1;
const MAX_429_GATE_SECS: u64 = 60;
const MAX_429_INLINE_RETRY_SECS: u64 = 10;
const MAX_429_TOTAL_INLINE_WAIT_SECS: u64 = 12;
const RATE_LIMIT_WAKEUP_JITTER_MIN_MS: u64 = 120;
const RATE_LIMIT_WAKEUP_JITTER_MAX_MS: u64 = 1200;

static JITTER_STATE: AtomicU64 = AtomicU64::new(0);

fn next_jitter_u64() -> u64 {
    let seed = JITTER_STATE.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x517c_c1b7_2722_0a95);
    let mut z = seed ^ nanos.rotate_left(17);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

pub fn jitter_duration_ms(min_ms: u64, max_ms: u64) -> Duration {
    if max_ms <= min_ms {
        return Duration::from_millis(min_ms);
    }
    let span = max_ms - min_ms + 1;
    Duration::from_millis(min_ms + (next_jitter_u64() % span))
}

pub fn apply_backoff_jitter(base: Duration) -> Duration {
    let base_ms = base.as_millis().min(u128::from(u64::MAX)) as u64;
    if base_ms == 0 {
        return Duration::ZERO;
    }
    let max_extra = (base_ms / 4).max(40);
    let extra = next_jitter_u64() % (max_extra + 1);
    Duration::from_millis(base_ms.saturating_add(extra))
}

#[derive(Debug, Default)]
pub struct EgressCooldownRegistry {
    entries: StdRwLock<HashMap<String, Instant>>,
}

impl EgressCooldownRegistry {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn active_until(&self, egress_key: &str) -> Option<Instant> {
        let now = Instant::now();
        let guard = self.entries.read().unwrap_or_else(|p| p.into_inner());
        guard.get(egress_key).copied().filter(|until| *until > now)
    }

    pub fn set_cooldown(&self, egress_key: &str, secs: u64) {
        let mut guard = self.entries.write().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        guard.retain(|_, until| *until > now);
        let candidate = now + Duration::from_secs(secs);
        match guard.get_mut(egress_key) {
            Some(existing) if *existing >= candidate => {}
            Some(existing) => *existing = candidate,
            None => {
                guard.insert(egress_key.to_string(), candidate);
            }
        }
    }

    pub fn clear(&self, egress_key: &str) {
        let mut guard = self.entries.write().unwrap_or_else(|p| p.into_inner());
        guard.remove(egress_key);
    }

    pub fn clear_proxy_entries(&self) {
        let mut guard = self.entries.write().unwrap_or_else(|p| p.into_inner());
        guard.retain(|k, _| !k.starts_with("proxy:"));
    }
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn month_from_abbrev(raw: &str) -> Option<i64> {
    match raw.to_ascii_lowercase().as_str() {
        "jan" => Some(1),
        "feb" => Some(2),
        "mar" => Some(3),
        "apr" => Some(4),
        "may" => Some(5),
        "jun" => Some(6),
        "jul" => Some(7),
        "aug" => Some(8),
        "sep" => Some(9),
        "oct" => Some(10),
        "nov" => Some(11),
        "dec" => Some(12),
        _ => None,
    }
}

fn parse_hms(raw: &str) -> Option<(i64, i64, i64)> {
    let mut parts = raw.split(':');
    let h: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let s: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some()
        || !(0..=23).contains(&h)
        || !(0..=59).contains(&m)
        || !(0..=60).contains(&s)
    {
        return None;
    }
    Some((h, m, s))
}

fn parse_http_date_unix_secs(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let after_comma = if let Some((_, rest)) = trimmed.split_once(',') {
        rest.trim()
    } else {
        trimmed
    };
    let tokens: Vec<&str> = after_comma.split_whitespace().collect();
    let (year, month, day, h, m, s) = if tokens.len() == 5 && tokens[4].eq_ignore_ascii_case("GMT") {
        // IMF-fixdate: 21 Oct 2015 07:28:00 GMT
        let day: i64 = tokens[0].parse().ok()?;
        let month = month_from_abbrev(tokens[1])?;
        let year: i64 = tokens[2].parse().ok()?;
        let (h, m, s) = parse_hms(tokens[3])?;
        (year, month, day, h, m, s)
    } else if tokens.len() == 3 && tokens[2].eq_ignore_ascii_case("GMT") && tokens[0].contains('-') {
        // RFC 850: 21-Oct-15 07:28:00 GMT
        let mut dp = tokens[0].split('-');
        let day: i64 = dp.next()?.parse().ok()?;
        let month = month_from_abbrev(dp.next()?)?;
        let yy: i64 = dp.next()?.parse().ok()?;
        if dp.next().is_some() {
            return None;
        }
        let year = if yy >= 70 { 1900 + yy } else { 2000 + yy };
        let (h, m, s) = parse_hms(tokens[1])?;
        (year, month, day, h, m, s)
    } else if tokens.len() == 5 {
        // asctime: Wed Oct 21 07:28:00 2015
        let month = month_from_abbrev(tokens[1])?;
        let day: i64 = tokens[2].parse().ok()?;
        let (h, m, s) = parse_hms(tokens[3])?;
        let year: i64 = tokens[4].parse().ok()?;
        (year, month, day, h, m, s)
    } else {
        return None;
    };

    if !(1970..=9999).contains(&year) || !(1..=31).contains(&day) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + h * 3_600 + m * 60 + s)
}

pub fn parse_retry_after_header_secs(headers: &HeaderMap, now_unix_secs: i64) -> Option<u64> {
    let raw = headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())?
        .trim();
    if let Ok(secs) = raw.parse::<u64>() {
        return Some(secs);
    }
    let target_unix = parse_http_date_unix_secs(raw)?;
    Some(target_unix.saturating_sub(now_unix_secs).max(0) as u64)
}

pub fn parse_binance_ban_until_secs(msg: &str, now_unix_ms: i64) -> Option<u64> {
    let lower = msg.to_ascii_lowercase();
    let idx = lower.find("until")?;
    let rest = &msg[idx + "until".len()..];
    let after_sep = rest.trim_start_matches(|c: char| !c.is_ascii_digit());
    let digits: String = after_sep
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits.len() >= 13 {
        let ts_ms = digits.parse::<i64>().ok()?;
        let diff_ms = ts_ms.saturating_sub(now_unix_ms);
        if diff_ms <= 0 {
            return Some(1);
        }
        return Some((diff_ms as u64).div_ceil(1000).max(1));
    }
    if digits.len() == 10 {
        let ts_secs = digits.parse::<i64>().ok()?;
        let now_secs = now_unix_ms / 1000;
        let diff_secs = ts_secs.saturating_sub(now_secs);
        return Some(if diff_secs <= 0 { 1 } else { diff_secs as u64 });
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResolvedSystemProxy {
    pub https_proxy: Option<String>,
    pub http_proxy: Option<String>,
    pub all_proxy: Option<String>,
    pub pac_url: Option<String>,
    pub bypass_rules: Vec<String>,
    pub signature: Option<String>,
    pub invalid_error: Option<String>,
}

impl ResolvedSystemProxy {
    pub fn has_static_proxy(&self) -> bool {
        self.invalid_error.is_none()
            && (self.https_proxy.is_some()
                || self.http_proxy.is_some()
                || self.all_proxy.is_some())
    }

    /// Returns `true` when an `https://` / `wss://` proxy (`HTTPS_PROXY` or `ALL_PROXY`) is configured.
    /// Plain `HTTP_PROXY` only proxies `http://` traffic in `reqwest` and must not be treated as
    /// proxying `https://` or `wss://` Binance endpoints.
    pub fn has_https_or_all_proxy(&self) -> bool {
        self.invalid_error.is_none() && (self.https_proxy.is_some() || self.all_proxy.is_some())
    }

    /// Returns `true` when ONLY `http_proxy` is set without `https_proxy` or `all_proxy`.
    pub fn has_http_only_proxy(&self) -> bool {
        self.invalid_error.is_none()
            && self.http_proxy.is_some()
            && self.https_proxy.is_none()
            && self.all_proxy.is_none()
    }

    pub fn is_pac_only(&self) -> bool {
        self.invalid_error.is_none() && !self.has_static_proxy() && self.pac_url.is_some()
    }

    pub fn normalized_no_proxy_csv(&self) -> Option<String> {
        normalize_no_proxy_rules_for_reqwest(&self.bypass_rules)
    }

    pub fn should_bypass_url(&self, target_url: &str) -> bool {
        should_bypass_proxy_url(target_url, &self.bypass_rules)
    }

    fn finalize_signature(&mut self) {
        let mut parts = Vec::new();
        if let Some(ref err) = self.invalid_error {
            parts.push(format!("invalid={err}"));
        } else {
            if let Some(ref u) = self.https_proxy {
                parts.push(format!("https={u}"));
            }
            if let Some(ref u) = self.http_proxy {
                parts.push(format!("http={u}"));
            }
            if let Some(ref u) = self.all_proxy {
                parts.push(format!("all={u}"));
            }
            if let Some(ref pac) = self.pac_url {
                parts.push(format!("pac={pac}"));
            }
        }
        if parts.is_empty() {
            self.signature = None;
        } else {
            if !self.bypass_rules.is_empty() {
                parts.push(format!("bypass={}", self.bypass_rules.join(",")));
            }
            self.signature = Some(parts.join("|"));
        }
    }
}

#[derive(Clone)]
pub(crate) enum SystemProxyDetector {
    Os,
    #[cfg(test)]
    StaticFallback(String),
    #[cfg(test)]
    Mock(Arc<dyn Fn() -> Option<String> + Send + Sync>),
    #[cfg(test)]
    MockResolved(Arc<dyn Fn() -> ResolvedSystemProxy + Send + Sync>),
}

impl std::fmt::Debug for SystemProxyDetector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Os => f.write_str("Os"),
            #[cfg(test)]
            Self::StaticFallback(u) => f.debug_tuple("StaticFallback").field(u).finish(),
            #[cfg(test)]
            Self::Mock(_) => f.write_str("Mock(<fn>)"),
            #[cfg(test)]
            Self::MockResolved(_) => f.write_str("MockResolved(<fn>)"),
        }
    }
}

impl SystemProxyDetector {
    pub(crate) fn current_signature(&self) -> Option<String> {
        match self {
            Self::Os => current_system_proxy_signature(),
            #[cfg(test)]
            Self::StaticFallback(u) => Some(u.clone()),
            #[cfg(test)]
            Self::Mock(func) => func(),
            #[cfg(test)]
            Self::MockResolved(func) => func().signature,
        }
    }

    pub(crate) fn resolve_for_os_mode(&self) -> ResolvedSystemProxy {
        match self {
            Self::Os => resolve_system_proxy(),
            #[cfg(test)]
            Self::MockResolved(func) => func(),
            #[cfg(test)]
            Self::StaticFallback(u) => ResolvedSystemProxy {
                all_proxy: Some(u.clone()),
                signature: Some(u.clone()),
                ..ResolvedSystemProxy::default()
            },
            #[cfg(test)]
            Self::Mock(func) => match func() {
                Some(u) => ResolvedSystemProxy {
                    all_proxy: Some(u.clone()),
                    signature: Some(u),
                    ..ResolvedSystemProxy::default()
                },
                None => ResolvedSystemProxy::default(),
            },
        }
    }

    pub(crate) fn uses_explicit_proxy_url(&self) -> bool {
        match self {
            Self::Os => false,
            #[cfg(test)]
            Self::StaticFallback(_) | Self::Mock(_) => true,
            #[cfg(test)]
            Self::MockResolved(_) => false,
        }
    }
}

#[derive(Debug, Clone)]
struct PoolClients {
    proxy_mode: ProxyMode,
    system_proxy_sig: Option<String>,
    primary_client: reqwest::Client,
    primary_uses_proxy: bool,
    pac_only: bool,
    http_only_proxy_without_https: bool,
    proxy_fault_reason: Option<String>,
    fallback_fault_reason: Option<String>,
    fallback_proxy_client: Option<reqwest::Client>,
}

#[derive(Debug)]
pub struct EndpointPool {
    clients: StdRwLock<PoolClients>,
    uses_https_endpoints: bool,
    system_proxy_detector: SystemProxyDetector,
    prefer_proxy_tx: tokio::sync::watch::Sender<bool>,
    request_timeout: Duration,
    last_proxy_check: std::sync::Mutex<Option<Instant>>,
    proxy_check_interval: Duration,
    #[cfg(test)]
    skip_loopback_fallback: bool,
    state: RwLock<Vec<EndpointHealth>>,
    demoted_at: StdRwLock<HashMap<String, Instant>>,
    demotion_ttl: Duration,
    cooldowns: Arc<EgressCooldownRegistry>,
    outcome_seq: AtomicU64,
    last_outcome_seqs: StdRwLock<HashMap<String, u64>>,
    // Separate direct (`false`) and proxy (`true`) rate-limit gates so direct 429 never stalls proxy fallback.
    rate_limit_until: StdRwLock<(Option<Instant>, Option<Instant>)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct WindowsRegistryProxy {
    pub enabled: bool,
    pub server: Option<String>,
    pub proxy_override: Option<String>,
    pub auto_config_url: Option<String>,
}

#[cfg(windows)]
fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn read_windows_registry_dword(subkey: &[u16], value_name: &str) -> Option<u32> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

    let name = wide_null(value_name);
    let mut val: u32 = 0;
    let mut len = std::mem::size_of::<u32>() as u32;
    // SAFETY: Valid null-terminated UTF-16 strings and properly sized stack output buffer.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut val as *mut u32).cast(),
            &mut len,
        )
    };
    (status == 0).then_some(val)
}

#[cfg(windows)]
fn read_windows_registry_sz(subkey: &[u16], value_name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};

    let name = wide_null(value_name);
    let mut buf = [0u16; 1024];
    let mut buf_bytes = (buf.len() * std::mem::size_of::<u16>()) as u32;
    // SAFETY: `buf` is valid writable memory and `buf_bytes` tracks exact byte length.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut buf_bytes,
        )
    };
    if status != 0 {
        return None;
    }
    let u16_len = (buf_bytes as usize / 2).min(buf.len());
    let nul_pos = buf[..u16_len]
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(u16_len);
    let s = String::from_utf16_lossy(&buf[..nul_pos]).trim().to_string();
    (!s.is_empty()).then_some(s)
}

#[cfg(windows)]
pub(crate) fn read_windows_registry_proxy_settings() -> Option<WindowsRegistryProxy> {
    let subkey = wide_null("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings");
    let enabled = read_windows_registry_dword(&subkey, "ProxyEnable").unwrap_or(0) != 0;
    let server = if enabled {
        read_windows_registry_sz(&subkey, "ProxyServer")
    } else {
        None
    };
    let proxy_override = read_windows_registry_sz(&subkey, "ProxyOverride");
    let auto_config_url = read_windows_registry_sz(&subkey, "AutoConfigURL")
        .filter(|u| !u.chars().any(char::is_control));
    if server.is_some() || auto_config_url.is_some() {
        Some(WindowsRegistryProxy {
            enabled,
            server,
            proxy_override,
            auto_config_url,
        })
    } else {
        None
    }
}

#[cfg(not(windows))]
pub(crate) fn read_windows_registry_proxy_settings() -> Option<WindowsRegistryProxy> {
    None
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct MacosScutilProxy {
    pub https: Option<(String, u16)>,
    pub http: Option<(String, u16)>,
    pub socks: Option<(String, u16)>,
    pub pac_url: Option<String>,
    pub exceptions: Vec<String>,
}

impl MacosScutilProxy {
    #[cfg(test)]
    pub(crate) fn signature(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some((ref h, p)) = self.https {
            parts.push(format!("https={h}:{p}"));
        }
        if let Some((ref h, p)) = self.http {
            parts.push(format!("http={h}:{p}"));
        }
        if let Some((ref h, p)) = self.socks {
            parts.push(format!("socks={h}:{p}"));
        }
        if let Some(ref pac) = self.pac_url {
            parts.push(format!("pac={pac}"));
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("|"))
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn valid_macos_proxy_host_port(
    enabled: bool,
    host: Option<&str>,
    port: Option<u16>,
) -> Option<(String, u16)> {
    if !enabled {
        return None;
    }
    let h = host?.trim();
    let p = port?;
    if h.is_empty()
        || p == 0
        || h.chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '?' | '#' | '@'))
    {
        return None;
    }
    Some((h.to_string(), p))
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn parse_macos_scutil_proxy_output(raw: &str) -> Option<MacosScutilProxy> {
    let mut depth: i32 = 0;
    let mut in_exceptions = false;
    let mut exceptions: Vec<String> = Vec::new();
    let mut http_enable = false;
    let mut http_host: Option<String> = None;
    let mut http_port: Option<u16> = None;
    let mut https_enable = false;
    let mut https_host: Option<String> = None;
    let mut https_port: Option<u16> = None;
    let mut socks_enable = false;
    let mut socks_host: Option<String> = None;
    let mut socks_port: Option<u16> = None;
    let mut pac_enable = false;
    let mut pac_url: Option<String> = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if depth == 1 && trimmed.starts_with("ExceptionsList") && trimmed.ends_with('{') {
            in_exceptions = true;
        } else if depth == 2 && in_exceptions && trimmed != "}" {
            if let Some((_, v)) = trimmed.split_once(':') {
                let entry = v.trim();
                if !entry.is_empty() && !entry.chars().any(char::is_control) {
                    exceptions.push(entry.to_string());
                }
            }
        } else if depth == 1 && !trimmed.ends_with('{') && trimmed != "}" {
            if let Some((k, v)) = trimmed.split_once(':') {
                let key = k.trim();
                let val = v.trim();
                match key {
                    "HTTPEnable" => http_enable = val == "1" || val.eq_ignore_ascii_case("true"),
                    "HTTPProxy" => http_host = Some(val.to_string()),
                    "HTTPPort" => http_port = val.parse::<u16>().ok(),
                    "HTTPSEnable" => https_enable = val == "1" || val.eq_ignore_ascii_case("true"),
                    "HTTPSProxy" => https_host = Some(val.to_string()),
                    "HTTPSPort" => https_port = val.parse::<u16>().ok(),
                    "SOCKSEnable" => socks_enable = val == "1" || val.eq_ignore_ascii_case("true"),
                    "SOCKSProxy" => socks_host = Some(val.to_string()),
                    "SOCKSPort" => socks_port = val.parse::<u16>().ok(),
                    "ProxyAutoConfigEnable" => {
                        pac_enable = val == "1" || val.eq_ignore_ascii_case("true")
                    }
                    "ProxyAutoConfigURLString" => pac_url = Some(val.to_string()),
                    _ => {}
                }
            }
        }
        for ch in trimmed.chars() {
            if ch == '{' {
                depth += 1;
            } else if ch == '}' {
                depth = (depth - 1).max(0);
                if depth < 2 {
                    in_exceptions = false;
                }
            }
        }
    }

    let parsed = MacosScutilProxy {
        https: valid_macos_proxy_host_port(https_enable, https_host.as_deref(), https_port),
        http: valid_macos_proxy_host_port(http_enable, http_host.as_deref(), http_port),
        socks: valid_macos_proxy_host_port(socks_enable, socks_host.as_deref(), socks_port),
        pac_url: if pac_enable {
            pac_url
                .map(|u| u.trim().to_string())
                .filter(|u| !u.is_empty() && !u.chars().any(char::is_control))
        } else {
            None
        },
        exceptions,
    };
    if parsed.https.is_some()
        || parsed.http.is_some()
        || parsed.socks.is_some()
        || parsed.pac_url.is_some()
    {
        Some(parsed)
    } else {
        None
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", all(unix, test)))]
fn run_command_with_timeout_err(
    mut cmd: std::process::Command,
    timeout: Duration,
) -> Result<Option<Vec<u8>>, std::io::ErrorKind> {
    use std::io::Read;
    use std::process::Stdio;

    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| e.kind())?;
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(None);
    };
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.by_ref().take(256 * 1024).read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let bytes = reader.join().unwrap_or_default();
                return Ok(status.success().then_some(bytes));
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(None);
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn read_macos_scutil_proxy() -> Option<MacosScutilProxy> {
    use std::sync::{Mutex, OnceLock};

    type MacosProxyCache = Mutex<Option<(Instant, Option<MacosScutilProxy>)>>;
    const CACHE_TTL: Duration = Duration::from_millis(1_500);
    const SCUTIL_TIMEOUT: Duration = Duration::from_secs(2);
    static CACHE: OnceLock<MacosProxyCache> = OnceLock::new();

    let lock = CACHE.get_or_init(|| Mutex::new(None));
    {
        let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((checked_at, ref cached)) = *guard {
            if checked_at.elapsed() < CACHE_TTL {
                return cached.clone();
            }
        }
    }

    let mut primary = std::process::Command::new("/usr/sbin/scutil");
    primary.arg("--proxy");
    let stdout_bytes = match run_command_with_timeout_err(primary, SCUTIL_TIMEOUT) {
        Ok(out) => out,
        Err(std::io::ErrorKind::NotFound) => {
            let mut fallback = std::process::Command::new("scutil");
            fallback.arg("--proxy");
            run_command_with_timeout_err(fallback, SCUTIL_TIMEOUT)
                .ok()
                .flatten()
        }
        Err(_) => None,
    };

    let parsed = stdout_bytes
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|text| parse_macos_scutil_proxy_output(&text));

    let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
    *guard = Some((Instant::now(), parsed.clone()));
    parsed
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn read_macos_scutil_proxy() -> Option<MacosScutilProxy> {
    None
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct LinuxGsettingsProxy {
    pub https: Option<(String, u16)>,
    pub http: Option<(String, u16)>,
    pub socks: Option<(String, u16)>,
    pub pac_url: Option<String>,
    pub ignore_hosts: Vec<String>,
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_gsettings_quoted_string(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with("@as") {
        return None;
    }
    let unquoted = trimmed
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .or_else(|| trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')))
        .unwrap_or(trimmed)
        .trim();
    (!unquoted.is_empty() && !unquoted.chars().any(char::is_control))
        .then(|| unquoted.to_string())
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_gsettings_ignore_hosts(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with("@as") {
        return Vec::new();
    }
    let inner = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    inner
        .split(',')
        .filter_map(parse_gsettings_quoted_string)
        .collect()
}

#[cfg(any(target_os = "linux", test))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn parse_linux_gsettings_proxy_values(
    mode_raw: &str,
    https_host: Option<&str>,
    https_port: Option<u16>,
    http_host: Option<&str>,
    http_port: Option<u16>,
    socks_host: Option<&str>,
    socks_port: Option<u16>,
    autoconfig_raw: Option<&str>,
    ignore_hosts_raw: Option<&str>,
) -> Option<LinuxGsettingsProxy> {
    let mode = parse_gsettings_quoted_string(mode_raw)?;
    match mode.as_str() {
        "manual" => {
            let parsed = LinuxGsettingsProxy {
                https: valid_macos_proxy_host_port(
                    true,
                    https_host.and_then(parse_gsettings_quoted_string).as_deref(),
                    https_port,
                ),
                http: valid_macos_proxy_host_port(
                    true,
                    http_host.and_then(parse_gsettings_quoted_string).as_deref(),
                    http_port,
                ),
                socks: valid_macos_proxy_host_port(
                    true,
                    socks_host.and_then(parse_gsettings_quoted_string).as_deref(),
                    socks_port,
                ),
                pac_url: None,
                ignore_hosts: ignore_hosts_raw
                    .map(parse_gsettings_ignore_hosts)
                    .unwrap_or_default(),
            };
            (parsed.https.is_some() || parsed.http.is_some() || parsed.socks.is_some())
                .then_some(parsed)
        }
        "auto" => {
            let pac_url = autoconfig_raw.and_then(parse_gsettings_quoted_string)?;
            Some(LinuxGsettingsProxy {
                pac_url: Some(pac_url),
                ignore_hosts: ignore_hosts_raw
                    .map(parse_gsettings_ignore_hosts)
                    .unwrap_or_default(),
                ..LinuxGsettingsProxy::default()
            })
        }
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn run_gsettings_get(schema: &str, key: &str) -> Option<String> {
    const GSETTINGS_TIMEOUT: Duration = Duration::from_millis(800);
    let mut cmd = std::process::Command::new("gsettings");
    cmd.args(["get", schema, key]);
    let bytes = run_command_with_timeout_err(cmd, GSETTINGS_TIMEOUT)
        .ok()
        .flatten()?;
    String::from_utf8(bytes).ok()
}

#[cfg(any(target_os = "linux", test))]
fn parse_kde_proxy_host_port_value(raw: &str, default_scheme: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return None;
    }
    // KDE `kioslaverc` often stores `http://127.0.0.1 7890` or `[::1] 7890` with a space before the port.
    let normalized_space = if let Some((left, right)) = trimmed.rsplit_once(char::is_whitespace) {
        let right = right.trim();
        let left = left.trim();
        if !left.is_empty() && right.parse::<u16>().is_ok_and(|p| p >= 1) {
            if let Some(after_scheme) = left.split_once("://").map(|(_, a)| a) {
                if after_scheme.ends_with(']') || !after_scheme.contains(':') {
                    format!("{left}:{right}")
                } else {
                    trimmed.to_string()
                }
            } else if left.ends_with(']') || !left.contains(':') {
                format!("{left}:{right}")
            } else {
                trimmed.to_string()
            }
        } else {
            trimmed.to_string()
        }
    } else {
        trimmed.to_string()
    };
    normalize_proxy_endpoint(&normalized_space, default_scheme).ok()
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_linux_kde_kioslaverc(raw: &str) -> Option<LinuxGsettingsProxy> {
    let mut in_proxy_section = false;
    let mut proxy_type: Option<u8> = None;
    let mut https_val: Option<String> = None;
    let mut http_val: Option<String> = None;
    let mut socks_val: Option<String> = None;
    let mut pac_val: Option<String> = None;
    let mut no_proxy_rules: Vec<String> = Vec::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_proxy_section = trimmed.eq_ignore_ascii_case("[Proxy Settings]");
            continue;
        }
        if !in_proxy_section {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "ProxyType" => proxy_type = val.parse::<u8>().ok(),
            "httpsProxy" => https_val = parse_kde_proxy_host_port_value(val, "http"),
            "httpProxy" => http_val = parse_kde_proxy_host_port_value(val, "http"),
            "socksProxy" => socks_val = parse_kde_proxy_host_port_value(val, "socks5h"),
            "Proxy Config Script" => {
                if !val.is_empty() && !val.chars().any(char::is_control) {
                    pac_val = Some(val.to_string());
                }
            }
            "NoProxyFor" => {
                no_proxy_rules.extend(split_bypass_entries(val));
            }
            _ => {}
        }
    }

    let extract_hp = |url_opt: Option<String>| -> Option<(String, u16)> {
        let u = url::Url::parse(&url_opt?).ok()?;
        let host = u.host_str()?.trim_matches(['[', ']']).to_string();
        let port = u.port_or_known_default()?;
        Some((host, port))
    };

    match proxy_type {
        Some(1) => {
            let parsed = LinuxGsettingsProxy {
                https: extract_hp(https_val),
                http: extract_hp(http_val),
                socks: extract_hp(socks_val),
                pac_url: None,
                ignore_hosts: no_proxy_rules,
            };
            (parsed.https.is_some() || parsed.http.is_some() || parsed.socks.is_some())
                .then_some(parsed)
        }
        Some(2) => pac_val.map(|pac| LinuxGsettingsProxy {
            pac_url: Some(pac),
            ignore_hosts: no_proxy_rules,
            ..LinuxGsettingsProxy::default()
        }),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn read_linux_kde_kioslaverc_proxy() -> Option<LinuxGsettingsProxy> {
    let mut candidates = Vec::new();
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        let t = xdg.trim();
        if !t.is_empty() {
            candidates.push(std::path::PathBuf::from(t).join("kioslaverc"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let t = home.trim();
        if !t.is_empty() {
            let base = std::path::PathBuf::from(t);
            candidates.push(base.join(".config").join("kioslaverc"));
            candidates.push(base.join(".kde").join("share").join("config").join("kioslaverc"));
            candidates.push(base.join(".kde4").join("share").join("config").join("kioslaverc"));
        }
    }
    for path in candidates {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Some(parsed) = parse_linux_kde_kioslaverc(&raw) {
                return Some(parsed);
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
pub(crate) fn read_linux_gsettings_proxy() -> Option<LinuxGsettingsProxy> {
    use std::sync::{Mutex, OnceLock};

    type LinuxProxyCache = Mutex<Option<(Instant, Option<LinuxGsettingsProxy>)>>;
    const CACHE_TTL: Duration = Duration::from_millis(1_500);
    static CACHE: OnceLock<LinuxProxyCache> = OnceLock::new();

    let lock = CACHE.get_or_init(|| Mutex::new(None));
    {
        let guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((checked_at, ref cached)) = *guard {
            if checked_at.elapsed() < CACHE_TTL {
                return cached.clone();
            }
        }
    }

    let parsed = (|| {
        let mode_raw = run_gsettings_get("org.gnome.system.proxy", "mode")?;
        let mode = parse_gsettings_quoted_string(&mode_raw)?;
        let ignore_raw = run_gsettings_get("org.gnome.system.proxy", "ignore-hosts");
        match mode.as_str() {
            "manual" => {
                let https_h = run_gsettings_get("org.gnome.system.proxy.https", "host");
                let https_p = run_gsettings_get("org.gnome.system.proxy.https", "port")
                    .and_then(|s| s.trim().parse::<u16>().ok());
                let http_h = run_gsettings_get("org.gnome.system.proxy.http", "host");
                let http_p = run_gsettings_get("org.gnome.system.proxy.http", "port")
                    .and_then(|s| s.trim().parse::<u16>().ok());
                let socks_h = run_gsettings_get("org.gnome.system.proxy.socks", "host");
                let socks_p = run_gsettings_get("org.gnome.system.proxy.socks", "port")
                    .and_then(|s| s.trim().parse::<u16>().ok());
                parse_linux_gsettings_proxy_values(
                    &mode_raw,
                    https_h.as_deref(),
                    https_p,
                    http_h.as_deref(),
                    http_p,
                    socks_h.as_deref(),
                    socks_p,
                    None,
                    ignore_raw.as_deref(),
                )
            }
            "auto" => {
                let pac = run_gsettings_get("org.gnome.system.proxy", "autoconfig-url");
                parse_linux_gsettings_proxy_values(
                    &mode_raw,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    pac.as_deref(),
                    ignore_raw.as_deref(),
                )
            }
            _ => None,
        }
    })()
    .or_else(read_linux_kde_kioslaverc_proxy);

    let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
    *guard = Some((Instant::now(), parsed.clone()));
    parsed
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn read_linux_gsettings_proxy() -> Option<LinuxGsettingsProxy> {
    None
}

fn format_proxy_host_port(host: &str, port: u16) -> String {
    let clean = host.trim().trim_start_matches('[').trim_end_matches(']');
    if clean.contains(':') {
        format!("[{clean}]:{port}")
    } else {
        format!("{clean}:{port}")
    }
}

pub(crate) fn normalize_proxy_endpoint(raw: &str, default_scheme: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("代理地址为空或包含非法空白/控制字符".into());
    }
    let candidate = if trimmed.contains("://") {
        let lower = trimmed.to_ascii_lowercase();
        if !(lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("socks5://")
            || lower.starts_with("socks5h://"))
        {
            return Err("不支持的系统代理协议，仅支持 http/https/socks5/socks5h".into());
        }
        trimmed.to_string()
    } else {
        format!("{default_scheme}://{trimmed}")
    };

    let parsed = url::Url::parse(&candidate).map_err(|_| "系统代理地址格式无效".to_string())?;
    if parsed
        .host_str()
        .map(|h| h.trim_matches(['[', ']']))
        .filter(|h| !h.is_empty())
        .is_none()
    {
        return Err("系统代理地址缺少主机名".into());
    }
    if !has_explicit_valid_proxy_port(&candidate) {
        return Err("系统代理地址缺少有效端口".into());
    }
    Ok(candidate)
}

pub(crate) type ProxyProtocolRoutes = (Option<String>, Option<String>, Option<String>);

pub(crate) fn parse_windows_registry_proxy_routes(
    raw: &str,
) -> Result<ProxyProtocolRoutes, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Windows 注册表 ProxyServer 为空".into());
    }
    if trimmed.contains("://") {
        let u = normalize_proxy_endpoint(trimmed, "http")?;
        return Ok((None, None, Some(u)));
    }
    if trimmed.contains('=') {
        let mut https_proxy: Option<String> = None;
        let mut http_proxy: Option<String> = None;
        let mut all_proxy: Option<String> = None;
        for part in trimmed.split(';') {
            let part = part.trim();
            let Some((key, val)) = part.split_once('=') else {
                continue;
            };
            let val = val.trim();
            if val.is_empty() {
                continue;
            }
            match key.trim().to_ascii_lowercase().as_str() {
                "https" => https_proxy = https_proxy.or_else(|| normalize_proxy_endpoint(val, "http").ok()),
                "http" => http_proxy = http_proxy.or_else(|| normalize_proxy_endpoint(val, "http").ok()),
                "socks" | "socks5" | "socks5h" => {
                    all_proxy = all_proxy.or_else(|| normalize_proxy_endpoint(val, "socks5h").ok())
                }
                _ => {}
            }
        }
        if https_proxy.is_none() && http_proxy.is_none() && all_proxy.is_none() {
            return Err("Windows 注册表 ProxyServer 缺少可识别的代理协议".into());
        }
        Ok((https_proxy, http_proxy, all_proxy))
    } else {
        let u = normalize_proxy_endpoint(trimmed, "http")?;
        Ok((None, None, Some(u)))
    }
}

fn split_bypass_entries(raw: &str) -> Vec<String> {
    raw.split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        .map(str::to_string)
        .collect()
}

fn expand_short_ipv4_cidr_or_glob(rule: &str) -> Option<String> {
    if let Some(prefix) = rule.strip_suffix(".*") {
        let octets: Vec<&str> = prefix.split('.').collect();
        if (1..=3).contains(&octets.len())
            && octets.iter().all(|o| o.parse::<u8>().is_ok())
        {
            let mut full = Vec::with_capacity(4);
            for o in &octets {
                full.push((*o).to_string());
            }
            while full.len() < 4 {
                full.push("0".to_string());
            }
            return Some(format!("{}/{}", full.join("."), octets.len() * 8));
        }
    }
    if let Some((ip_part, bits_part)) = rule.split_once('/') {
        if let Ok(bits) = bits_part.parse::<u8>() {
            let octets: Vec<&str> = ip_part.split('.').collect();
            if (1..=3).contains(&octets.len())
                && bits <= 32
                && octets.iter().all(|o| o.parse::<u8>().is_ok())
            {
                let mut full = Vec::with_capacity(4);
                for o in &octets {
                    full.push((*o).to_string());
                }
                while full.len() < 4 {
                    full.push("0".to_string());
                }
                return Some(format!("{}/{}", full.join("."), bits));
            }
        }
    }
    None
}

fn normalize_single_no_proxy_entry(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.eq_ignore_ascii_case("<local>") {
        return vec![
            "localhost".to_string(),
            "127.0.0.1".to_string(),
            "::1".to_string(),
        ];
    }
    if trimmed == "*" {
        return vec!["*".to_string()];
    }
    if let Some(expanded) = expand_short_ipv4_cidr_or_glob(trimmed) {
        return vec![expanded];
    }
    let stripped_brackets = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    if let Some(rest) = stripped_brackets.strip_prefix("*.") {
        if !rest.is_empty() {
            return vec![format!(".{rest}")];
        }
    }
    vec![stripped_brackets.to_string()]
}

fn normalize_no_proxy_rules_for_reqwest(rules: &[String]) -> Option<String> {
    let mut out = Vec::new();
    for raw in rules {
        for item in normalize_single_no_proxy_entry(raw) {
            if !out.iter().any(|existing: &String| existing.eq_ignore_ascii_case(&item)) {
                out.push(item);
            }
        }
    }
    (!out.is_empty()).then(|| out.join(","))
}

fn ip_matches_cidr(ip: std::net::IpAddr, cidr: &str) -> bool {
    let Some((net_str, prefix_str)) = cidr.split_once('/') else {
        return false;
    };
    let Ok(prefix) = prefix_str.parse::<u32>() else {
        return false;
    };
    let Ok(net_ip) = net_str.trim_matches(['[', ']']).parse::<std::net::IpAddr>() else {
        return false;
    };
    match (ip, net_ip) {
        (std::net::IpAddr::V4(a), std::net::IpAddr::V4(b)) if prefix <= 32 => {
            let mask = if prefix == 0 {
                0u32
            } else {
                !0u32 << (32 - prefix)
            };
            (u32::from(a) & mask) == (u32::from(b) & mask)
        }
        (std::net::IpAddr::V6(a), std::net::IpAddr::V6(b)) if prefix <= 128 => {
            let mask = if prefix == 0 {
                0u128
            } else {
                !0u128 << (128 - prefix)
            };
            (u128::from(a) & mask) == (u128::from(b) & mask)
        }
        _ => false,
    }
}

pub fn should_bypass_proxy_url(target_url: &str, bypass_rules: &[String]) -> bool {
    if bypass_rules.is_empty() {
        return false;
    }
    let Ok(parsed) = url::Url::parse(target_url.trim()) else {
        return false;
    };
    let Some(raw_host) = parsed.host_str() else {
        return false;
    };
    let host = raw_host.trim_matches(['[', ']']);
    if host.is_empty() {
        return false;
    }
    let host_ip = host.parse::<std::net::IpAddr>().ok();
    let target_port = parsed.port_or_known_default();

    for raw_rule in bypass_rules {
        let rule = raw_rule.trim();
        if rule.is_empty() {
            continue;
        }
        if rule == "*" {
            return true;
        }
        if rule.eq_ignore_ascii_case("<local>") {
            if host.eq_ignore_ascii_case("localhost")
                || host_ip.is_some_and(|ip| ip.is_loopback())
                || (host_ip.is_none() && !host.contains('.'))
            {
                return true;
            }
            continue;
        }
        for normalized in normalize_single_no_proxy_entry(rule) {
            if let Some(ip) = host_ip {
                if normalized.contains('/') && ip_matches_cidr(ip, &normalized) {
                    return true;
                }
                if let Ok(rule_ip) = normalized.parse::<std::net::IpAddr>() {
                    if ip == rule_ip {
                        return true;
                    }
                }
                continue;
            }
            // Domain match (strip optional :port suffix from non-IPv6 rule)
            let (dom_part, rule_port) = if let Some((h_part, p_part)) = normalized.rsplit_once(':')
            {
                if let Ok(p) = p_part.parse::<u16>() {
                    (h_part, Some(p))
                } else {
                    (normalized.as_str(), None)
                }
            } else {
                (normalized.as_str(), None)
            };
            if let Some(rp) = rule_port {
                if target_port != Some(rp) {
                    continue;
                }
            }
            let dom = dom_part.trim_start_matches('.');
            if dom.is_empty() {
                continue;
            }
            if host.eq_ignore_ascii_case(dom)
                || (host.len() > dom.len()
                    && host.as_bytes()[host.len() - dom.len() - 1] == b'.'
                    && host[host.len() - dom.len()..].eq_ignore_ascii_case(dom))
            {
                return true;
            }
        }
    }
    false
}

fn push_unique_bypass_rules(dest: &mut Vec<String>, items: impl IntoIterator<Item = String>) {
    for item in items {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !dest
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(trimmed))
        {
            dest.push(trimmed.to_string());
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AndroidSystemProxySnapshot {
    pub https_proxy: Option<String>,
    pub http_proxy: Option<String>,
    pub all_proxy: Option<String>,
    pub pac_url: Option<String>,
    pub bypass_rules: Vec<String>,
}

static ANDROID_SYSTEM_PROXY: std::sync::OnceLock<StdRwLock<Option<AndroidSystemProxySnapshot>>> =
    std::sync::OnceLock::new();

pub fn set_android_system_proxy(snapshot: Option<AndroidSystemProxySnapshot>) {
    let normalized = snapshot.filter(|s| {
        s.https_proxy.is_some()
            || s.http_proxy.is_some()
            || s.all_proxy.is_some()
            || s.pac_url.is_some()
    });
    let lock = ANDROID_SYSTEM_PROXY.get_or_init(|| StdRwLock::new(None));
    if let Ok(mut guard) = lock.write() {
        *guard = normalized;
    }
    crate::ws_ticker::reset_ws_resolved_proxy_cache();
}

pub(crate) fn read_android_system_proxy() -> Option<AndroidSystemProxySnapshot> {
    ANDROID_SYSTEM_PROXY
        .get()
        .and_then(|lock| lock.read().ok())
        .and_then(|guard| guard.clone())
}

#[cfg(test)]
pub(crate) fn resolve_system_proxy_with_sources<FEnv, FWin, FMac, FLin>(
    get_env: FEnv,
    get_win: FWin,
    get_mac: FMac,
    get_lin: FLin,
) -> ResolvedSystemProxy
where
    FEnv: Fn(&str) -> Option<String>,
    FWin: Fn() -> Option<WindowsRegistryProxy>,
    FMac: Fn() -> Option<MacosScutilProxy>,
    FLin: Fn() -> Option<LinuxGsettingsProxy>,
{
    resolve_system_proxy_with_all_sources(get_env, get_win, get_mac, get_lin, || None)
}

pub(crate) fn resolve_system_proxy_with_all_sources<FEnv, FWin, FMac, FLin, FAnd>(
    get_env: FEnv,
    get_win: FWin,
    get_mac: FMac,
    get_lin: FLin,
    get_android: FAnd,
) -> ResolvedSystemProxy
where
    FEnv: Fn(&str) -> Option<String>,
    FWin: Fn() -> Option<WindowsRegistryProxy>,
    FMac: Fn() -> Option<MacosScutilProxy>,
    FLin: Fn() -> Option<LinuxGsettingsProxy>,
    FAnd: Fn() -> Option<AndroidSystemProxySnapshot>,
{
    let mut resolved = ResolvedSystemProxy::default();

    let first_env = |keys: &[&str]| -> Option<(&'static str, String)> {
        for &k in keys {
            if let Some(v) = get_env(k) {
                let t = v.trim();
                if !t.is_empty() {
                    return Some((
                        match k {
                            "HTTPS_PROXY" => "HTTPS_PROXY",
                            "https_proxy" => "https_proxy",
                            "HTTP_PROXY" => "HTTP_PROXY",
                            "http_proxy" => "http_proxy",
                            "ALL_PROXY" => "ALL_PROXY",
                            _ => "all_proxy",
                        },
                        t.to_string(),
                    ));
                }
            }
        }
        None
    };

    let env_https = first_env(&["HTTPS_PROXY", "https_proxy"]);
    let env_http = first_env(&["HTTP_PROXY", "http_proxy"]);
    let env_all = first_env(&["ALL_PROXY", "all_proxy"]);

    if env_https.is_some() || env_http.is_some() || env_all.is_some() {
        if let Some((k, v)) = env_https {
            match normalize_proxy_endpoint(&v, "http") {
                Ok(u) => resolved.https_proxy = Some(u),
                Err(_) => resolved.invalid_error = Some(format!("invalid system proxy env {k}")),
            }
        }
        if resolved.invalid_error.is_none() {
            if let Some((k, v)) = env_http {
                match normalize_proxy_endpoint(&v, "http") {
                    Ok(u) => resolved.http_proxy = Some(u),
                    Err(_) => resolved.invalid_error = Some(format!("invalid system proxy env {k}")),
                }
            }
        }
        if resolved.invalid_error.is_none() {
            if let Some((k, v)) = env_all {
                match normalize_proxy_endpoint(&v, "http") {
                    Ok(u) => resolved.all_proxy = Some(u),
                    Err(_) => resolved.invalid_error = Some(format!("invalid system proxy env {k}")),
                }
            }
        }
    } else if let Some(win) = get_win() {
        if win.enabled {
            if let Some(ref raw_server) = win.server {
                match parse_windows_registry_proxy_routes(raw_server) {
                    Ok((https_p, http_p, all_p)) => {
                        resolved.https_proxy = https_p;
                        resolved.http_proxy = http_p;
                        resolved.all_proxy = all_p;
                    }
                    Err(_) => {
                        resolved.invalid_error =
                            Some("invalid windows registry proxy setting".to_string());
                    }
                }
            }
        }
        if resolved.invalid_error.is_none() && !resolved.has_static_proxy() {
            resolved.pac_url = win.auto_config_url;
        }
        if let Some(ref ovr) = win.proxy_override {
            push_unique_bypass_rules(&mut resolved.bypass_rules, split_bypass_entries(ovr));
        }
    } else if let Some(mac) = get_mac() {
        resolved.https_proxy = mac
            .https
            .map(|(h, p)| format!("http://{}", format_proxy_host_port(&h, p)));
        resolved.http_proxy = mac
            .http
            .map(|(h, p)| format!("http://{}", format_proxy_host_port(&h, p)));
        resolved.all_proxy = mac
            .socks
            .map(|(h, p)| format!("socks5h://{}", format_proxy_host_port(&h, p)));
        resolved.pac_url = mac.pac_url;
        push_unique_bypass_rules(&mut resolved.bypass_rules, mac.exceptions);
    } else if let Some(lin) = get_lin() {
        resolved.https_proxy = lin
            .https
            .map(|(h, p)| format!("http://{}", format_proxy_host_port(&h, p)));
        resolved.http_proxy = lin
            .http
            .map(|(h, p)| format!("http://{}", format_proxy_host_port(&h, p)));
        resolved.all_proxy = lin
            .socks
            .map(|(h, p)| format!("socks5h://{}", format_proxy_host_port(&h, p)));
        resolved.pac_url = lin.pac_url;
        push_unique_bypass_rules(&mut resolved.bypass_rules, lin.ignore_hosts);
    } else if let Some(and) = get_android() {
        if let Some(ref raw_https) = and.https_proxy {
            match normalize_proxy_endpoint(raw_https, "http") {
                Ok(u) => resolved.https_proxy = Some(u),
                Err(_) => {
                    resolved.invalid_error =
                        Some("invalid android system https proxy".to_string());
                }
            }
        }
        if resolved.invalid_error.is_none() {
            if let Some(ref raw_http) = and.http_proxy {
                match normalize_proxy_endpoint(raw_http, "http") {
                    Ok(u) => resolved.http_proxy = Some(u),
                    Err(_) => {
                        resolved.invalid_error =
                            Some("invalid android system http proxy".to_string());
                    }
                }
            }
        }
        if resolved.invalid_error.is_none() {
            if let Some(ref raw_all) = and.all_proxy {
                match normalize_proxy_endpoint(raw_all, "socks5h") {
                    Ok(u) => resolved.all_proxy = Some(u),
                    Err(_) => {
                        resolved.invalid_error =
                            Some("invalid android system socks proxy".to_string());
                    }
                }
            }
        }
        if resolved.invalid_error.is_none() && !resolved.has_static_proxy() {
            resolved.pac_url = and
                .pac_url
                .filter(|u| !u.trim().is_empty() && !u.chars().any(char::is_control));
        }
        push_unique_bypass_rules(&mut resolved.bypass_rules, and.bypass_rules);
    }

    for key in ["NO_PROXY", "no_proxy"] {
        if let Some(raw_np) = get_env(key) {
            push_unique_bypass_rules(&mut resolved.bypass_rules, split_bypass_entries(&raw_np));
        }
    }

    resolved.finalize_signature();
    resolved
}

pub fn resolve_system_proxy() -> ResolvedSystemProxy {
    resolve_system_proxy_with_all_sources(
        |key| std::env::var(key).ok(),
        read_windows_registry_proxy_settings,
        read_macos_scutil_proxy,
        read_linux_gsettings_proxy,
        read_android_system_proxy,
    )
}

pub async fn resolve_system_proxy_async() -> ResolvedSystemProxy {
    tokio::task::spawn_blocking(resolve_system_proxy)
        .await
        .unwrap_or_default()
}

pub fn has_usable_static_system_proxy() -> bool {
    resolve_system_proxy().has_static_proxy()
}

pub fn has_usable_https_system_proxy() -> bool {
    resolve_system_proxy().has_https_or_all_proxy()
}

/// Applies explicit OS/env system proxy routes + bypass list to a `reqwest::ClientBuilder`.
/// Preserves native `reqwest` lookup when no static OS proxy is configured.
pub fn configure_system_proxy_on_reqwest_builder(
    mut builder: reqwest::ClientBuilder,
    resolved: &ResolvedSystemProxy,
) -> Result<reqwest::ClientBuilder, BinanceNetError> {
    if let Some(ref err) = resolved.invalid_error {
        return Err(BinanceNetError::Transport(format!("系统代理配置无效：{err}")));
    }
    if !resolved.has_static_proxy() {
        return Ok(builder);
    }
    let no_proxy = resolved
        .normalized_no_proxy_csv()
        .and_then(|csv| reqwest::NoProxy::from_string(&csv));

    let map_proxy_err = |e: reqwest::Error| {
        let redacted = bcm_core::redact_url_userinfo(&e.to_string());
        BinanceNetError::Transport(format!("系统代理地址格式无效（{redacted}）"))
    };

    if let Some(ref https_url) = resolved.https_proxy {
        let proxy = reqwest::Proxy::https(https_url)
            .map_err(map_proxy_err)?
            .no_proxy(no_proxy.clone());
        builder = builder.proxy(proxy);
    }
    if let Some(ref http_url) = resolved.http_proxy {
        let proxy = reqwest::Proxy::http(http_url)
            .map_err(map_proxy_err)?
            .no_proxy(no_proxy.clone());
        builder = builder.proxy(proxy);
    }
    if let Some(ref all_url) = resolved.all_proxy {
        let proxy = reqwest::Proxy::all(all_url)
            .map_err(map_proxy_err)?
            .no_proxy(no_proxy);
        builder = builder.proxy(proxy);
    }
    Ok(builder)
}

/// Builds a deterministic `rustls::ClientConfig` backed by `webpki_roots` + OS native CA
/// certificates (with `h2` + `http/1.1` ALPN), bypassing `rustls-platform-verifier` so Android
/// targets never panic on uninitialized JNI verifier state.
pub fn shared_http_tls_config() -> rustls::ClientConfig {
    static ROOT_STORE: std::sync::OnceLock<Arc<rustls::RootCertStore>> = std::sync::OnceLock::new();
    let root_store = ROOT_STORE
        .get_or_init(|| {
            let mut store = rustls::RootCertStore::empty();
            store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let native = rustls_native_certs::load_native_certs();
            let _ = store.add_parsable_certificates(native.certs);
            Arc::new(store)
        })
        .clone();
    build_http_tls_config_with_root_store(root_store)
}

fn build_http_tls_config_with_root_store(
    root_store: Arc<rustls::RootCertStore>,
) -> rustls::ClientConfig {
    ensure_rustls_provider();
    // `ring` compiles purely with MSVC/NDK without requiring external CMake/NASM on Windows/Android.
    #[allow(deprecated)]
    let provider = rustls::crypto::CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| Arc::new(rustls::crypto::ring::default_provider()));
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("ring provider supports safe default TLS protocol versions")
        .with_root_certificates(root_store)
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    tls
}

/// Returns a `reqwest::ClientBuilder` preconfigured with [`shared_http_tls_config`].
pub fn new_reqwest_client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder().tls_backend_preconfigured(shared_http_tls_config())
}

/// Applies explicit OS/env system proxy routes + bypass list to a `reqwest::ClientBuilder`,
/// returning a fail-closed builder routed to an unreachable loopback proxy if configuration fails.
pub fn configure_system_proxy_on_reqwest_builder_or_fail_closed(
    builder: reqwest::ClientBuilder,
    resolved: &ResolvedSystemProxy,
    connect_timeout: Duration,
    read_timeout: Duration,
) -> reqwest::ClientBuilder {
    match configure_system_proxy_on_reqwest_builder(builder, resolved) {
        Ok(configured) => configured,
        Err(_) => {
            let mut fail_closed = new_reqwest_client_builder()
                .connect_timeout(connect_timeout)
                .read_timeout(read_timeout);
            if let Ok(dead_proxy) = reqwest::Proxy::all("http://127.0.0.1:0") {
                fail_closed = fail_closed.proxy(dead_proxy);
            }
            fail_closed
        }
    }
}

/// Returns a canonical signature of the active OS/env system proxy, or `None` when no
/// system proxy is enabled. Changes whenever the user turns Clash/v2rayN on/off or swaps ports.
pub fn current_system_proxy_signature() -> Option<String> {
    resolve_system_proxy().signature
}

/// Non-blocking async wrapper around [`current_system_proxy_signature`] for Tokio worker threads.
pub async fn current_system_proxy_signature_async() -> Option<String> {
    tokio::task::spawn_blocking(current_system_proxy_signature)
        .await
        .ok()
        .flatten()
}

fn extract_symbol_from_path(path_and_query: &str) -> Option<String> {
    let query = path_and_query.split_once('?')?.1;
    for pair in query.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        if k.eq_ignore_ascii_case("symbol") {
            let trimmed = v.trim().to_ascii_uppercase();
            if !trimmed.is_empty()
                && trimmed
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return Some(trimmed);
            }
        }
    }
    None
}

fn default_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert("clienttype", HeaderValue::from_static("web"));
    headers.insert("Accept", HeaderValue::from_static("application/json"));
    headers
}

pub(crate) fn has_explicit_valid_proxy_port(raw: &str) -> bool {
    let Some(scheme_idx) = raw.find("://") else {
        return false;
    };
    let after_scheme = &raw[scheme_idx + 3..];
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, hp)| hp)
        .unwrap_or(authority);
    let port_str = if host_port.starts_with('[') {
        host_port
            .find(']')
            .and_then(|end_bracket| host_port[end_bracket + 1..].strip_prefix(':'))
    } else {
        host_port.rsplit_once(':').map(|(_, p)| p)
    };
    port_str
        .and_then(|p| p.parse::<u16>().ok())
        .is_some_and(|port| port >= 1)
}

fn validate_custom_proxy_url(raw: &str) -> Result<String, BinanceNetError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(BinanceNetError::Transport(
            "自定义代理地址不能为空，请填写 http://、https://、socks5:// 或 socks5h:// 开头的代理地址"
                .into(),
        ));
    }
    if trimmed.chars().count() > 512 {
        return Err(BinanceNetError::Transport(
            "自定义代理地址长度不得超过 512 个字符".into(),
        ));
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(BinanceNetError::Transport(
            "自定义代理地址不得包含空格或控制字符".into(),
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    let has_scheme = lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("socks5://")
        || lower.starts_with("socks5h://");
    if !has_scheme {
        return Err(BinanceNetError::Transport(
            "自定义代理地址必须以 http://、https://、socks5:// 或 socks5h:// 开头".into(),
        ));
    }
    if bcm_core::url_has_redacted_userinfo(trimmed) {
        return Err(BinanceNetError::Transport(
            "自定义代理凭据已脱敏，如需修改代理地址请重新填写完整的用户名与密码".into(),
        ));
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| {
        BinanceNetError::Transport(
            "自定义代理地址格式无效，请核对协议、主机与端口格式".into(),
        )
    })?;
    bcm_core::validate_proxy_url_security(
        parsed.scheme(),
        parsed.host_str(),
        !parsed.username().is_empty() || parsed.password().is_some(),
    )
    .map_err(BinanceNetError::Transport)?;
    if !matches!(parsed.path(), "" | "/") || parsed.query().is_some() || parsed.fragment().is_some()
    {
        return Err(BinanceNetError::Transport(
            "自定义代理地址不得包含多余路径、查询参数或片段（例如 http://127.0.0.1:7890）".into(),
        ));
    }
    if !has_explicit_valid_proxy_port(trimmed) {
        return Err(BinanceNetError::Transport(
            "自定义代理地址必须明确指定端口号（1–65535，例如 http://127.0.0.1:7890）".into(),
        ));
    }
    Ok(trimmed.to_string())
}

pub(crate) fn parse_custom_proxy(raw: &str) -> Result<reqwest::Proxy, BinanceNetError> {
    let valid = validate_custom_proxy_url(raw)?;
    reqwest::Proxy::all(&valid).map_err(|e| {
        let sanitized = bcm_core::redact_url_userinfo(&e.to_string());
        BinanceNetError::Transport(format!(
            "自定义代理地址格式无效（{sanitized}），请核对端口与协议格式"
        ))
    })
}

fn summarize_reqwest_error(e: reqwest::Error) -> String {
    if e.is_timeout() {
        "连接超时，请检查本机网络或开启代理".to_string()
    } else if e.is_connect() {
        "无法建立网络连接，可能被防火墙拦截或代理未启动".to_string()
    } else if e.is_decode() || e.is_body() {
        "响应数据读取中断，请稍后重试".to_string()
    } else if e.is_request() {
        "网络请求发送失败，请检查代理配置".to_string()
    } else {
        bcm_core::sanitize_error_for_ui(&e.without_url().to_string())
    }
}

/// Validates proxy configuration without allocating full TLS/HTTP client pools.
pub fn validate_proxy_mode(mode: &ProxyMode) -> Result<(), BinanceNetError> {
    match mode {
        ProxyMode::DirectFirstAuto | ProxyMode::SystemProxy => Ok(()),
        ProxyMode::CustomProxy { url } => {
            let _ = parse_custom_proxy(url)?;
            Ok(())
        }
    }
}

fn is_loopback_url(raw_url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(raw_url.trim()) else {
        return false;
    };
    matches!(
        parsed.host_str().map(str::to_ascii_lowercase).as_deref(),
        Some("127.0.0.1" | "localhost" | "::1")
    )
}

pub fn is_trusted_github_release_redirect_url(url: &reqwest::Url) -> bool {
    if url.scheme() != "https" {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host_lc = host.to_ascii_lowercase();
    host_lc == "github.com"
        || host_lc.ends_with(".github.com")
        || host_lc.ends_with(".githubusercontent.com")
}

pub fn github_release_redirect_policy() -> reqwest::redirect::Policy {
    build_release_redirect_policy(false)
}

fn build_release_redirect_policy(allow_loopback_http_for_test: bool) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.stop();
        }
        let url = attempt.url();
        if is_trusted_github_release_redirect_url(url) {
            return attempt.follow();
        }
        if allow_loopback_http_for_test
            && url.scheme() == "http"
            && matches!(
                url.host_str().map(str::to_ascii_lowercase).as_deref(),
                Some("127.0.0.1" | "localhost" | "::1")
            )
        {
            return attempt.follow();
        }
        attempt.error("不允许重定向到非受信任的 GitHub HTTPS 地址")
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RedirectMode {
    None,
    TrustedGithubRelease,
    TrustedGithubOrLoopbackTest,
}

impl RedirectMode {
    fn into_policy(self) -> reqwest::redirect::Policy {
        match self {
            Self::None => reqwest::redirect::Policy::none(),
            Self::TrustedGithubRelease => github_release_redirect_policy(),
            Self::TrustedGithubOrLoopbackTest => build_release_redirect_policy(true),
        }
    }
}

/// Fallback retry policy for `ProxyHttpClients`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FallbackPolicy {
    /// Idempotent GET/HEAD requests: retry via fallback on any transport error.
    AnyTransportError,
    /// Non-idempotent POST/DELETE requests: retry via fallback ONLY when establishing the connection
    /// failed before any request bytes were sent (`err.is_connect()`), never on read/body timeouts.
    ConnectErrorOnly,
}

/// Shared proxy-aware HTTP client pair (`primary` + optional `SystemProxy` fallback for `DirectFirstAuto`).
#[derive(Debug, Clone)]
pub struct ProxyHttpClients {
    proxy_mode: ProxyMode,
    system_proxy_sig: Option<String>,
    pub primary: reqwest::Client,
    pub fallback: Option<reqwest::Client>,
    fallback_is_http_only: bool,
    prefer_fallback: Arc<AtomicBool>,
    skip_loopback_fallback: bool,
}

impl ProxyHttpClients {
    pub fn build_for(
        proxy_mode: &ProxyMode,
        timeout: Duration,
        user_agent: Option<&str>,
    ) -> Result<Self, BinanceNetError> {
        let resolved = if matches!(proxy_mode, ProxyMode::CustomProxy { .. }) {
            ResolvedSystemProxy::default()
        } else {
            resolve_system_proxy()
        };
        Self::build_with_resolved(
            proxy_mode,
            resolved.signature.clone(),
            Some(&resolved),
            timeout,
            user_agent,
            false,
            RedirectMode::None,
        )
    }

    /// Builds `ProxyHttpClients` for read-only GitHub Release manifest checks, allowing up to 5
    /// HTTPS redirects strictly within `github.com` / `*.github.com` / `*.githubusercontent.com`.
    pub fn build_for_release_manifest(
        proxy_mode: &ProxyMode,
        timeout: Duration,
        user_agent: Option<&str>,
    ) -> Result<Self, BinanceNetError> {
        let resolved = if matches!(proxy_mode, ProxyMode::CustomProxy { .. }) {
            ResolvedSystemProxy::default()
        } else {
            resolve_system_proxy()
        };
        Self::build_with_resolved(
            proxy_mode,
            resolved.signature.clone(),
            Some(&resolved),
            timeout,
            user_agent,
            false,
            RedirectMode::TrustedGithubRelease,
        )
    }

    #[doc(hidden)]
    pub fn build_for_release_manifest_loopback_test(
        timeout: Duration,
    ) -> Result<Self, BinanceNetError> {
        Self::build_with_resolved(
            &ProxyMode::DirectFirstAuto,
            None,
            None,
            timeout,
            None,
            false,
            RedirectMode::TrustedGithubOrLoopbackTest,
        )
    }

    pub fn build_with_sys_sig(
        proxy_mode: &ProxyMode,
        sys_sig: Option<String>,
        timeout: Duration,
        user_agent: Option<&str>,
        explicit_proxy_url: bool,
    ) -> Result<Self, BinanceNetError> {
        Self::build_with_resolved(
            proxy_mode,
            sys_sig,
            None,
            timeout,
            user_agent,
            explicit_proxy_url,
            RedirectMode::None,
        )
    }

    fn build_with_resolved(
        proxy_mode: &ProxyMode,
        sys_sig: Option<String>,
        pre_resolved: Option<&ResolvedSystemProxy>,
        timeout: Duration,
        user_agent: Option<&str>,
        explicit_proxy_url: bool,
        redirect_mode: RedirectMode,
    ) -> Result<Self, BinanceNetError> {
        let build_plain = |mode: &ProxyMode,
                           no_proxy: bool,
                           resolved_sys: Option<&ResolvedSystemProxy>|
         -> Result<reqwest::Client, BinanceNetError> {
            ensure_rustls_provider();
            let connect_timeout = timeout.min(Duration::from_secs(2));
            let mut builder = new_reqwest_client_builder()
                .redirect(redirect_mode.into_policy())
                .timeout(timeout)
                .connect_timeout(connect_timeout)
                .read_timeout(timeout)
                .tcp_keepalive(Duration::from_secs(30))
                .http2_keep_alive_interval(Duration::from_secs(15))
                .http2_keep_alive_timeout(Duration::from_secs(5))
                .http2_keep_alive_while_idle(true)
                .http2_adaptive_window(true)
                .pool_max_idle_per_host(4)
                .pool_idle_timeout(Duration::from_secs(45));
            if let Some(ua) = user_agent {
                builder = builder.user_agent(ua);
            }
            if no_proxy {
                builder = builder.no_proxy();
            } else if let ProxyMode::CustomProxy { url } = mode {
                builder = builder.proxy(parse_custom_proxy(url)?);
            } else if let Some(resolved) = resolved_sys {
                builder = configure_system_proxy_on_reqwest_builder(builder, resolved)?;
            }
            builder.build().map_err(|e| {
                let redacted = bcm_core::redact_url_userinfo(&e.to_string());
                BinanceNetError::Transport(format!("初始化网络客户端失败（{redacted}），请检查代理配置"))
            })
        };

        let owned_resolved;
        let resolved_for_os = if !explicit_proxy_url && sys_sig.is_some() {
            Some(match pre_resolved {
                Some(r) => r,
                None => {
                    owned_resolved = resolve_system_proxy();
                    &owned_resolved
                }
            })
        } else {
            None
        };

        let (primary, fallback) = match proxy_mode {
            ProxyMode::DirectFirstAuto => {
                let direct = build_plain(proxy_mode, true, None)?;
                let fb = match sys_sig.as_deref() {
                    Some(sig) if explicit_proxy_url => build_plain(
                        &ProxyMode::CustomProxy {
                            url: sig.to_string(),
                        },
                        false,
                        None,
                    )
                    .ok(),
                    Some(_) => match resolved_for_os {
                        Some(r) if r.has_static_proxy() => {
                            build_plain(&ProxyMode::SystemProxy, false, Some(r)).ok()
                        }
                        _ => None,
                    },
                    None => None,
                };
                (direct, fb)
            }
            ProxyMode::SystemProxy => {
                let client = match sys_sig.as_deref() {
                    Some(sig) if explicit_proxy_url => build_plain(
                        &ProxyMode::CustomProxy {
                            url: sig.to_string(),
                        },
                        false,
                        None,
                    )?,
                    Some(_) => build_plain(proxy_mode, false, resolved_for_os)?,
                    // Never force `.no_proxy()` in OS `SystemProxy` mode; preserve reqwest native OS proxy lookup.
                    None if explicit_proxy_url => build_plain(&ProxyMode::DirectFirstAuto, true, None)?,
                    None => build_plain(proxy_mode, false, None)?,
                };
                (client, None)
            }
            ProxyMode::CustomProxy { .. } => {
                let client = build_plain(proxy_mode, false, None)?;
                (client, None)
            }
        };

        let fallback_is_http_only = !explicit_proxy_url
            && matches!(proxy_mode, ProxyMode::DirectFirstAuto)
            && resolved_for_os.is_some_and(ResolvedSystemProxy::has_http_only_proxy);

        Ok(Self {
            proxy_mode: proxy_mode.clone(),
            system_proxy_sig: sys_sig,
            primary,
            fallback,
            fallback_is_http_only,
            prefer_fallback: Arc::new(AtomicBool::new(false)),
            skip_loopback_fallback: !explicit_proxy_url,
        })
    }

    pub fn from_fixed_client(client: reqwest::Client) -> Self {
        Self {
            proxy_mode: ProxyMode::DirectFirstAuto,
            system_proxy_sig: None,
            primary: client,
            fallback: None,
            fallback_is_http_only: false,
            prefer_fallback: Arc::new(AtomicBool::new(false)),
            skip_loopback_fallback: true,
        }
    }

    pub fn matches(&self, proxy_mode: &ProxyMode, current_sig: Option<&str>) -> bool {
        if &self.proxy_mode != proxy_mode {
            return false;
        }
        if matches!(proxy_mode, ProxyMode::CustomProxy { .. }) {
            return true;
        }
        self.system_proxy_sig.as_deref() == current_sig
    }

    pub fn proxy_mode(&self) -> &ProxyMode {
        &self.proxy_mode
    }

    pub fn prefer_fallback_active(&self) -> bool {
        self.prefer_fallback.load(Ordering::Acquire)
    }

    fn active_fallback_client(&self, url: &str) -> Option<&reqwest::Client> {
        self.fallback.as_ref().filter(|_| {
            (!self.skip_loopback_fallback || !is_loopback_url(url))
                && (!self.fallback_is_http_only
                    || url.trim().to_ascii_lowercase().starts_with("http://"))
        })
    }

    fn can_retry_error(policy: FallbackPolicy, err: &reqwest::Error) -> bool {
        match policy {
            FallbackPolicy::AnyTransportError => true,
            FallbackPolicy::ConnectErrorOnly => err.is_connect() && !err.is_body() && !err.is_decode(),
        }
    }

    async fn send_with_policy<F>(
        &self,
        url: &str,
        policy: FallbackPolicy,
        mut build_req: F,
    ) -> Result<reqwest::Response, reqwest::Error>
    where
        F: FnMut(&reqwest::Client) -> reqwest::RequestBuilder,
    {
        let fb_opt = self.active_fallback_client(url);
        let (first_client, second_client, next_prefer) = if self.prefer_fallback.load(Ordering::Acquire) {
            if let Some(fb) = fb_opt {
                (fb, Some(&self.primary), false)
            } else {
                (&self.primary, None, true)
            }
        } else {
            (&self.primary, fb_opt, true)
        };

        let first_req = build_req(first_client).build()?;
        let is_idempotent = matches!(
            first_req.method(),
            &reqwest::Method::GET | &reqwest::Method::HEAD
        );

        match first_client.execute(first_req).await {
            Ok(resp) => {
                if matches!(policy, FallbackPolicy::AnyTransportError)
                    && is_idempotent
                    && matches!(resp.status().as_u16(), 451 | 403 | 502 | 503 | 504)
                {
                    if let Some(second) = second_client {
                        return match build_req(second).send().await {
                            Ok(r2) => {
                                if !matches!(r2.status().as_u16(), 451 | 403 | 502 | 503 | 504) {
                                    self.prefer_fallback.store(next_prefer, Ordering::Release);
                                }
                                Ok(r2)
                            }
                            Err(e) => Err(e),
                        };
                    }
                }
                Ok(resp)
            }
            Err(first_err) => {
                if Self::can_retry_error(policy, &first_err) {
                    if let Some(second) = second_client {
                        return match build_req(second).send().await {
                            Ok(resp) => {
                                if !matches!(resp.status().as_u16(), 451 | 403 | 502 | 503 | 504) {
                                    self.prefer_fallback.store(next_prefer, Ordering::Release);
                                }
                                Ok(resp)
                            }
                            Err(second_err) => Err(second_err),
                        };
                    }
                }
                Err(first_err)
            }
        }
    }

    pub async fn send_request_with_fallback<F>(
        &self,
        url: &str,
        build_req: F,
    ) -> Result<reqwest::Response, reqwest::Error>
    where
        F: FnMut(&reqwest::Client) -> reqwest::RequestBuilder,
    {
        self.send_with_policy(url, FallbackPolicy::AnyTransportError, build_req)
            .await
    }

    /// Sends a non-idempotent request (`POST`/`DELETE`) with `DirectFirstAuto` fallback strictly
    /// limited to pre-send connection errors (`err.is_connect()`), preventing duplicate orders/alerts
    /// after a read timeout when the server already accepted the request.
    pub async fn send_non_idempotent_with_connect_fallback<F>(
        &self,
        url: &str,
        build_req: F,
    ) -> Result<reqwest::Response, reqwest::Error>
    where
        F: FnMut(&reqwest::Client) -> reqwest::RequestBuilder,
    {
        self.send_with_policy(url, FallbackPolicy::ConnectErrorOnly, build_req)
            .await
    }

    /// Sends an idempotent `GET` request with `DirectFirstAuto` fallback on transport error
    /// or any status code in `retry_statuses` (e.g., `403`, `451`, `429`), updating `prefer_fallback`
    /// when the alternate route succeeds with a non-retryable status.
    pub async fn get_with_status_fallback(
        &self,
        url: &str,
        retry_statuses: &[u16],
    ) -> Result<reqwest::Response, reqwest::Error> {
        let fb_opt = self.active_fallback_client(url);
        let (first_client, second_client, next_prefer) =
            if self.prefer_fallback.load(Ordering::Acquire) {
                if let Some(fb) = fb_opt {
                    (fb, Some(&self.primary), false)
                } else {
                    (&self.primary, None, true)
                }
            } else {
                (&self.primary, fb_opt, true)
            };

        match first_client.get(url).send().await {
            Ok(resp) => {
                if retry_statuses.contains(&resp.status().as_u16()) {
                    if let Some(second) = second_client {
                        match second.get(url).send().await {
                            Ok(r2) => {
                                if !retry_statuses.contains(&r2.status().as_u16()) {
                                    self.prefer_fallback.store(next_prefer, Ordering::Release);
                                }
                                return Ok(r2);
                            }
                            Err(_) => return Ok(resp),
                        }
                    }
                }
                Ok(resp)
            }
            Err(first_err) => {
                if let Some(second) = second_client {
                    return match second.get(url).send().await {
                        Ok(r2) => {
                            if !retry_statuses.contains(&r2.status().as_u16()) {
                                self.prefer_fallback.store(next_prefer, Ordering::Release);
                            }
                            Ok(r2)
                        }
                        Err(second_err) => Err(second_err),
                    };
                }
                Err(first_err)
            }
        }
    }

    /// Fetches plain text (e.g. GitHub release manifest JSON) with optional `DirectFirstAuto`
    /// fallback on transport error or non-success HTTP status, never bypassing `CustomProxy`.
    pub async fn get_text_with_fallback(&self, url: &str) -> Result<String, BinanceNetError> {
        let fb_opt = self.active_fallback_client(url);
        let (first_client, second_client, next_prefer) =
            if self.prefer_fallback.load(Ordering::Acquire) {
                if let Some(fb) = fb_opt {
                    (fb, Some(&self.primary), false)
                } else {
                    (&self.primary, None, true)
                }
            } else {
                (&self.primary, fb_opt, true)
            };

        let first_resp = match first_client.get(url).send().await {
            Ok(resp) if resp.status().is_success() => Some(resp),
            Ok(resp) => {
                if second_client.is_some() {
                    None
                } else {
                    return Err(BinanceNetError::Transport(format!(
                        "HTTP {} 状态异常",
                        resp.status().as_u16()
                    )));
                }
            }
            Err(err) => {
                if second_client.is_some() {
                    None
                } else {
                    return Err(BinanceNetError::Transport(summarize_reqwest_error(err)));
                }
            }
        };

        let resp = match first_resp {
            Some(r) => r,
            None => {
                let Some(second) = second_client else {
                    return Err(BinanceNetError::Transport("系统代理回退客户端不可用".into()));
                };
                let r = second
                    .get(url)
                    .send()
                    .await
                    .map_err(|e| BinanceNetError::Transport(summarize_reqwest_error(e)))?;
                if !r.status().is_success() {
                    return Err(BinanceNetError::Transport(format!(
                        "HTTP {} 状态异常",
                        r.status().as_u16()
                    )));
                }
                self.prefer_fallback.store(next_prefer, Ordering::Release);
                r
            }
        };

        read_response_text_limited(resp, MAX_HTTP_TEXT_RESPONSE_BYTES)
            .await
            .map_err(BinanceNetError::Transport)
    }
}

/// Thread-safe cached `ProxyHttpClients` pool that reuses HTTP connection pools across calls
/// (preserving up to 4 distinct timeout buckets per `(ProxyMode, system_proxy_sig)` so callers
/// with different timeouts do not evict each other) and rebuilds only when `ProxyMode`, OS/env
/// system proxy signature, or an uncached timeout is requested.
#[derive(Debug)]
pub struct SharedProxyHttpClient {
    slots: StdRwLock<Vec<(u64, ProxyHttpClients)>>,
    last_sys_sig_probe: std::sync::Mutex<Option<(Instant, Option<String>)>>,
    proxy_check_interval: Duration,
    #[cfg(test)]
    os_probe_count: AtomicU64,
    #[cfg(test)]
    build_count: AtomicU64,
}

impl Default for SharedProxyHttpClient {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedProxyHttpClient {
    const MAX_TIMEOUT_BUCKETS: usize = 4;

    pub const fn new() -> Self {
        Self {
            slots: StdRwLock::new(Vec::new()),
            last_sys_sig_probe: std::sync::Mutex::new(None),
            proxy_check_interval: Duration::from_secs(3),
            #[cfg(test)]
            os_probe_count: AtomicU64::new(0),
            #[cfg(test)]
            build_count: AtomicU64::new(0),
        }
    }

    pub fn get_or_build(
        &self,
        proxy_mode: &ProxyMode,
        timeout: Duration,
        user_agent: Option<&str>,
    ) -> Result<ProxyHttpClients, BinanceNetError> {
        let current_sig = if matches!(proxy_mode, ProxyMode::CustomProxy { .. }) {
            None
        } else {
            current_system_proxy_signature()
        };
        self.get_or_build_with_sig(proxy_mode, current_sig, timeout, user_agent)
    }

    pub async fn get_or_build_async(
        &self,
        proxy_mode: &ProxyMode,
        timeout: Duration,
        user_agent: Option<&str>,
    ) -> Result<ProxyHttpClients, BinanceNetError> {
        let timeout_ms = timeout.as_millis() as u64;
        let current_sig = if matches!(proxy_mode, ProxyMode::CustomProxy { .. }) {
            None
        } else {
            let cached_fresh = if !self.proxy_check_interval.is_zero() {
                let probe_guard = self
                    .last_sys_sig_probe
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                let has_slot = self
                    .slots
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .iter()
                    .any(|(ms, c)| *ms == timeout_ms && c.proxy_mode() == proxy_mode);
                if has_slot {
                    probe_guard.as_ref().and_then(|(at, sig)| {
                        (at.elapsed() < self.proxy_check_interval).then(|| sig.clone())
                    })
                } else {
                    None
                }
            } else {
                None
            };
            match cached_fresh {
                Some(sig) => sig,
                None => {
                    #[cfg(test)]
                    self.os_probe_count.fetch_add(1, Ordering::SeqCst);
                    let sig = current_system_proxy_signature_async().await;
                    let mut probe_guard = self
                        .last_sys_sig_probe
                        .lock()
                        .unwrap_or_else(|p| p.into_inner());
                    *probe_guard = Some((Instant::now(), sig.clone()));
                    sig
                }
            }
        };
        {
            let guard = self.slots.read().unwrap_or_else(|p| p.into_inner());
            if let Some((_, clients)) = guard
                .iter()
                .find(|(ms, c)| *ms == timeout_ms && c.matches(proxy_mode, current_sig.as_deref()))
            {
                return Ok(clients.clone());
            }
        }
        let mode_owned = proxy_mode.clone();
        let sig_owned = current_sig.clone();
        let ua_owned = user_agent.map(str::to_string);
        let next = tokio::task::spawn_blocking(move || {
            ProxyHttpClients::build_with_sys_sig(
                &mode_owned,
                sig_owned,
                timeout,
                ua_owned.as_deref(),
                false,
            )
        })
        .await
        .map_err(|e| BinanceNetError::Transport(format!("初始化网络客户端任务异常: {e}")))??;
        let mut guard = self.slots.write().unwrap_or_else(|p| p.into_inner());
        guard.retain(|(_, c)| c.matches(proxy_mode, current_sig.as_deref()));
        if let Some((_, clients)) = guard.iter().find(|(ms, _)| *ms == timeout_ms) {
            return Ok(clients.clone());
        }
        #[cfg(test)]
        self.build_count.fetch_add(1, Ordering::SeqCst);
        if guard.len() >= Self::MAX_TIMEOUT_BUCKETS {
            guard.remove(0);
        }
        guard.push((timeout_ms, next.clone()));
        Ok(next)
    }

    fn get_or_build_with_sig(
        &self,
        proxy_mode: &ProxyMode,
        current_sig: Option<String>,
        timeout: Duration,
        user_agent: Option<&str>,
    ) -> Result<ProxyHttpClients, BinanceNetError> {
        let timeout_ms = timeout.as_millis() as u64;
        {
            let guard = self.slots.read().unwrap_or_else(|p| p.into_inner());
            if let Some((_, clients)) = guard
                .iter()
                .find(|(ms, c)| *ms == timeout_ms && c.matches(proxy_mode, current_sig.as_deref()))
            {
                return Ok(clients.clone());
            }
        }
        let next = ProxyHttpClients::build_with_sys_sig(
            proxy_mode,
            current_sig.clone(),
            timeout,
            user_agent,
            false,
        )?;
        let mut guard = self.slots.write().unwrap_or_else(|p| p.into_inner());
        guard.retain(|(_, c)| c.matches(proxy_mode, current_sig.as_deref()));
        if let Some((_, clients)) = guard.iter().find(|(ms, _)| *ms == timeout_ms) {
            return Ok(clients.clone());
        }
        #[cfg(test)]
        self.build_count.fetch_add(1, Ordering::SeqCst);
        if guard.len() >= Self::MAX_TIMEOUT_BUCKETS {
            guard.remove(0);
        }
        guard.push((timeout_ms, next.clone()));
        Ok(next)
    }
}

fn build_client_with_options(
    timeout: Duration,
    mode: &ProxyMode,
    force_no_proxy: bool,
    proxy_override: Option<reqwest::Proxy>,
    resolved_system_proxy: Option<&ResolvedSystemProxy>,
) -> Result<reqwest::Client, BinanceNetError> {
    ensure_rustls_provider();
    let connect_timeout = timeout.min(Duration::from_secs(3));
    let mut builder = new_reqwest_client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .connect_timeout(connect_timeout)
        .read_timeout(timeout)
        .tcp_keepalive(Duration::from_secs(30))
        .http2_keep_alive_interval(Duration::from_secs(15))
        .http2_keep_alive_timeout(Duration::from_secs(5))
        .http2_keep_alive_while_idle(true)
        .pool_max_idle_per_host(8)
        .pool_idle_timeout(Duration::from_secs(45))
        .http2_adaptive_window(true)
        .default_headers(default_headers())
        .user_agent(HTTP_BROWSER_USER_AGENT);

    if let Some(proxy) = proxy_override {
        builder = builder.proxy(proxy);
    } else if force_no_proxy {
        builder = builder.no_proxy();
    } else if let ProxyMode::CustomProxy { url } = mode {
        builder = builder.proxy(parse_custom_proxy(url)?);
    } else if let Some(resolved) = resolved_system_proxy {
        builder = configure_system_proxy_on_reqwest_builder(builder, resolved)?;
    }

    builder
        .build()
        .map_err(|e| {
            let sanitized = bcm_core::redact_url_userinfo(&e.to_string());
            BinanceNetError::Transport(format!(
                "初始化网络客户端失败（{sanitized}），请检查代理配置"
            ))
        })
}

fn build_client_with_proxy(
    timeout: Duration,
    mode: &ProxyMode,
    force_no_proxy: bool,
    proxy_override: Option<reqwest::Proxy>,
) -> Result<reqwest::Client, BinanceNetError> {
    build_client_with_options(timeout, mode, force_no_proxy, proxy_override, None)
}

fn build_client(
    timeout: Duration,
    mode: &ProxyMode,
    force_no_proxy: bool,
) -> Result<reqwest::Client, BinanceNetError> {
    build_client_with_options(timeout, mode, force_no_proxy, None, None)
}

fn sort_health_entries(entries: &mut [EndpointHealth]) {
    entries.sort_by(|a, b| match (a.healthy, b.healthy) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        (true, true) => a
            .latency_ms
            .unwrap_or(u64::MAX)
            .cmp(&b.latency_ms.unwrap_or(u64::MAX)),
        (false, false) => std::cmp::Ordering::Equal,
    });
}

fn build_system_proxy_client(
    timeout: Duration,
    sys_sig: Option<&str>,
    detector: &SystemProxyDetector,
    resolved: &ResolvedSystemProxy,
) -> Result<reqwest::Client, BinanceNetError> {
    if detector.uses_explicit_proxy_url() {
        return match sys_sig {
            Some(url) => build_client(
                timeout,
                &ProxyMode::CustomProxy {
                    url: url.to_string(),
                },
                false,
            ),
            None => build_client(timeout, &ProxyMode::DirectFirstAuto, true),
        };
    }
    build_client_with_options(timeout, &ProxyMode::SystemProxy, false, None, Some(resolved))
}

fn build_pool_clients(
    proxy_mode: &ProxyMode,
    sys_sig: Option<String>,
    detector: &SystemProxyDetector,
    timeout: Duration,
    uses_https_endpoints: bool,
) -> Result<PoolClients, BinanceNetError> {
    let resolved = if matches!(proxy_mode, ProxyMode::CustomProxy { .. }) {
        ResolvedSystemProxy::default()
    } else {
        detector.resolve_for_os_mode()
    };
    let effective_sig = if matches!(proxy_mode, ProxyMode::CustomProxy { .. }) {
        sys_sig
    } else {
        resolved.signature.clone().or(sys_sig)
    };
    let pac_only = resolved.is_pac_only();
    let has_effective_proxy = if uses_https_endpoints {
        resolved.has_https_or_all_proxy()
    } else {
        resolved.has_static_proxy()
    };
    let http_only_proxy_without_https = uses_https_endpoints && resolved.has_http_only_proxy();
    let fallback_fault_reason = if matches!(proxy_mode, ProxyMode::DirectFirstAuto) {
        if let Some(ref err) = resolved.invalid_error {
            Some(format!("系统代理配置无效：{err}"))
        } else if pac_only {
            Some("系统仅配置了 PAC 自动代理（当前暂不支持 PAC 脚本解析）".to_string())
        } else if http_only_proxy_without_https {
            Some("仅检测到 HTTP_PROXY，未配置 HTTPS_PROXY / ALL_PROXY".to_string())
        } else {
            None
        }
    } else {
        None
    };
    let (primary_client, primary_uses_proxy, fallback_proxy_client) = match proxy_mode {
        ProxyMode::DirectFirstAuto => {
            let direct = build_client(timeout, proxy_mode, true)?;
            let sys_fallback = match effective_sig.as_deref() {
                Some(_) if detector.uses_explicit_proxy_url() || has_effective_proxy => {
                    build_system_proxy_client(timeout, effective_sig.as_deref(), detector, &resolved)
                        .ok()
                }
                _ => None,
            };
            (direct, false, sys_fallback)
        }
        ProxyMode::SystemProxy => {
            let client =
                build_system_proxy_client(timeout, effective_sig.as_deref(), detector, &resolved)?;
            let uses_proxy = if detector.uses_explicit_proxy_url() {
                effective_sig.is_some()
            } else {
                has_effective_proxy
            };
            (client, uses_proxy, None)
        }
        ProxyMode::CustomProxy { .. } => {
            let client = build_client(timeout, proxy_mode, false)?;
            (client, true, None)
        }
    };
    Ok(PoolClients {
        proxy_mode: proxy_mode.clone(),
        system_proxy_sig: effective_sig,
        primary_client,
        primary_uses_proxy,
        pac_only,
        http_only_proxy_without_https,
        proxy_fault_reason: None,
        fallback_fault_reason,
        fallback_proxy_client,
    })
}

fn build_fail_closed_pool_clients(
    proxy_mode: ProxyMode,
    system_proxy_sig: Option<String>,
    timeout: Duration,
    fault_reason: Option<String>,
) -> Result<PoolClients, BinanceNetError> {
    let fail_closed_proxy = reqwest::Proxy::all("http://127.0.0.1:0")
        .map_err(|e| BinanceNetError::Transport(format!("初始化隔离代理失败：{e}")))?;
    let dead_client = build_client_with_proxy(
        timeout,
        &ProxyMode::DirectFirstAuto,
        false,
        Some(fail_closed_proxy),
    )?;
    Ok(PoolClients {
        proxy_mode,
        system_proxy_sig,
        primary_client: dead_client,
        primary_uses_proxy: true,
        pac_only: false,
        http_only_proxy_without_https: false,
        proxy_fault_reason: fault_reason,
        fallback_fault_reason: None,
        fallback_proxy_client: None,
    })
}

impl EndpointPool {
    pub fn new(
        endpoints: Vec<String>,
        proxy_mode: ProxyMode,
        timeout: Duration,
    ) -> Result<Self, BinanceNetError> {
        Self::new_with_detector_and_cooldowns(
            endpoints,
            proxy_mode,
            timeout,
            SystemProxyDetector::Os,
            EgressCooldownRegistry::new(),
        )
    }

    pub fn new_with_cooldowns(
        endpoints: Vec<String>,
        proxy_mode: ProxyMode,
        timeout: Duration,
        cooldowns: Arc<EgressCooldownRegistry>,
    ) -> Result<Self, BinanceNetError> {
        Self::new_with_detector_and_cooldowns(
            endpoints,
            proxy_mode,
            timeout,
            SystemProxyDetector::Os,
            cooldowns,
        )
    }

    fn new_with_detector_and_cooldowns(
        endpoints: Vec<String>,
        proxy_mode: ProxyMode,
        timeout: Duration,
        detector: SystemProxyDetector,
        cooldowns: Arc<EgressCooldownRegistry>,
    ) -> Result<Self, BinanceNetError> {
        let uses_https_endpoints = endpoints
            .iter()
            .any(|u| u.trim().to_ascii_lowercase().starts_with("https://"));
        let sys_sig = detector.current_signature();
        let clients = build_pool_clients(
            &proxy_mode,
            sys_sig,
            &detector,
            timeout,
            uses_https_endpoints,
        )?;
        Self::from_clients_with_detector_and_cooldowns(
            endpoints,
            clients,
            detector,
            timeout,
            cooldowns,
        )
    }

    /// Builds a fail-closed `EndpointPool` that preserves the configured `proxy_mode` and routes
    /// all requests through an unreachable loopback proxy so misconfigured/undecryptable proxy
    /// settings never fall back to direct egress.
    pub fn new_fail_closed_with_mode_and_cooldowns(
        endpoints: Vec<String>,
        proxy_mode: ProxyMode,
        system_proxy_sig: Option<String>,
        timeout: Duration,
        cooldowns: Arc<EgressCooldownRegistry>,
    ) -> Result<Self, BinanceNetError> {
        let clients = build_fail_closed_pool_clients(proxy_mode, system_proxy_sig, timeout, None)?;
        Self::from_clients_with_detector_and_cooldowns(
            endpoints,
            clients,
            SystemProxyDetector::Os,
            timeout,
            cooldowns,
        )
    }

    /// Builds a fail-closed `EndpointPool` that keeps `ProxyMode::CustomProxy` and routes all
    /// requests through an unreachable loopback proxy so misconfigured/undecryptable `CustomProxy`
    /// settings never fall back to direct egress.
    pub fn new_fail_closed_custom_proxy_with_cooldowns(
        endpoints: Vec<String>,
        timeout: Duration,
        cooldowns: Arc<EgressCooldownRegistry>,
    ) -> Result<Self, BinanceNetError> {
        Self::new_fail_closed_with_mode_and_cooldowns(
            endpoints,
            ProxyMode::CustomProxy { url: String::new() },
            None,
            timeout,
            cooldowns,
        )
    }

    fn from_clients_with_detector_and_cooldowns(
        endpoints: Vec<String>,
        clients: PoolClients,
        detector: SystemProxyDetector,
        timeout: Duration,
        cooldowns: Arc<EgressCooldownRegistry>,
    ) -> Result<Self, BinanceNetError> {
        if endpoints.is_empty() {
            return Err(BinanceNetError::InvalidPayload(
                "节点域名列表不能为空".into(),
            ));
        }

        let uses_https_endpoints = endpoints
            .iter()
            .any(|u| u.trim().to_ascii_lowercase().starts_with("https://"));
        let initial_via_proxy = clients.primary_uses_proxy;
        let initial_state = endpoints
            .into_iter()
            .map(|url| EndpointHealth {
                base_url: url.trim_end_matches('/').to_string(),
                latency_ms: None,
                healthy: true,
                via_proxy: initial_via_proxy,
                last_error: None,
            })
            .collect();

        let proxy_check_interval = match &detector {
            SystemProxyDetector::Os => Duration::from_secs(3),
            #[cfg(test)]
            SystemProxyDetector::StaticFallback(_)
            | SystemProxyDetector::Mock(_)
            | SystemProxyDetector::MockResolved(_) => Duration::ZERO,
        };
        let (prefer_proxy_tx, _) = tokio::sync::watch::channel(false);
        Ok(Self {
            clients: StdRwLock::new(clients),
            uses_https_endpoints,
            system_proxy_detector: detector,
            prefer_proxy_tx,
            request_timeout: timeout,
            last_proxy_check: std::sync::Mutex::new(Some(Instant::now())),
            proxy_check_interval,
            #[cfg(test)]
            skip_loopback_fallback: true,
            state: RwLock::new(initial_state),
            demoted_at: StdRwLock::new(HashMap::new()),
            demotion_ttl: DEFAULT_ENDPOINT_DEMOTION_TTL,
            cooldowns,
            outcome_seq: AtomicU64::new(0),
            last_outcome_seqs: StdRwLock::new(HashMap::new()),
            rate_limit_until: StdRwLock::new((None, None)),
        })
    }

    #[cfg(test)]
    pub(crate) fn set_demotion_ttl_for_test(&mut self, ttl: Duration) {
        self.demotion_ttl = ttl;
    }

    pub fn proxy_mode(&self) -> ProxyMode {
        self.clients
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .proxy_mode
            .clone()
    }

    #[cfg(test)]
    pub(crate) fn new_with_proxy_detector_for_test(
        endpoints: Vec<String>,
        proxy_mode: ProxyMode,
        timeout: Duration,
        detector_fn: Arc<dyn Fn() -> Option<String> + Send + Sync>,
    ) -> Result<Self, BinanceNetError> {
        Self::new_with_detector_and_cooldowns(
            endpoints,
            proxy_mode,
            timeout,
            SystemProxyDetector::Mock(detector_fn),
            EgressCooldownRegistry::new(),
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_resolved_proxy_detector_for_test(
        endpoints: Vec<String>,
        proxy_mode: ProxyMode,
        timeout: Duration,
        detector_fn: Arc<dyn Fn() -> ResolvedSystemProxy + Send + Sync>,
    ) -> Result<Self, BinanceNetError> {
        Self::new_with_detector_and_cooldowns(
            endpoints,
            proxy_mode,
            timeout,
            SystemProxyDetector::MockResolved(detector_fn),
            EgressCooldownRegistry::new(),
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_fallback_proxy_for_test(
        endpoints: Vec<String>,
        fallback_proxy_url: &str,
        prefer_fallback: bool,
        timeout: Duration,
    ) -> Result<Self, BinanceNetError> {
        let pool = Self::new_with_detector_and_cooldowns(
            endpoints,
            ProxyMode::DirectFirstAuto,
            timeout,
            SystemProxyDetector::StaticFallback(fallback_proxy_url.to_string()),
            EgressCooldownRegistry::new(),
        )?;
        pool.set_prefer_fallback_proxy(prefer_fallback);
        Ok(pool)
    }

    #[cfg(test)]
    pub(crate) fn allow_loopback_fallback_for_test(&mut self) {
        self.skip_loopback_fallback = false;
    }

    fn snapshot_clients(
        &self,
    ) -> (reqwest::Client, bool, Option<reqwest::Client>, Option<String>) {
        let guard = self.clients.read().unwrap_or_else(|p| p.into_inner());
        (
            guard.primary_client.clone(),
            guard.primary_uses_proxy,
            guard.fallback_proxy_client.clone(),
            guard.proxy_fault_reason.clone(),
        )
    }

    fn snapshot_fallback_fault_reason(&self) -> Option<String> {
        self.clients
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .fallback_fault_reason
            .clone()
    }

    fn snapshot_proxy_context(&self) -> (ProxyMode, Option<String>, bool, bool) {
        let guard = self.clients.read().unwrap_or_else(|p| p.into_inner());
        (
            guard.proxy_mode.clone(),
            guard.system_proxy_sig.clone(),
            guard.pac_only,
            guard.http_only_proxy_without_https,
        )
    }

    /// Rebuilds system-proxy-backed `reqwest::Client` instances when the OS/env proxy changes at
    /// runtime (e.g., Clash / v2rayN toggled or port edited after startup).
    pub fn refresh_system_proxy_if_changed(&self) -> bool {
        let (proxy_mode, current_sig) = {
            let guard = self.clients.read().unwrap_or_else(|p| p.into_inner());
            if matches!(guard.proxy_mode, ProxyMode::CustomProxy { .. }) {
                return false;
            }
            (guard.proxy_mode.clone(), guard.system_proxy_sig.clone())
        };

        let latest_sig = self.system_proxy_detector.current_signature();
        if current_sig == latest_sig {
            return false;
        }

        let next_clients = match build_pool_clients(
            &proxy_mode,
            latest_sig.clone(),
            &self.system_proxy_detector,
            self.request_timeout,
            self.uses_https_endpoints,
        ) {
            Ok(clients) => clients,
            Err(err) if matches!(proxy_mode, ProxyMode::SystemProxy) => {
                match build_fail_closed_pool_clients(
                    ProxyMode::SystemProxy,
                    latest_sig.clone(),
                    self.request_timeout,
                    Some(err.to_string()),
                ) {
                    Ok(fc) => fc,
                    Err(_) => return false,
                }
            }
            Err(_) => return false,
        };

        self.apply_refreshed_system_proxy(&latest_sig, next_clients)
    }

    fn apply_refreshed_system_proxy(
        &self,
        latest_sig: &Option<String>,
        next_clients: PoolClients,
    ) -> bool {
        {
            let mut guard = self.clients.write().unwrap_or_else(|p| p.into_inner());
            if matches!(guard.proxy_mode, ProxyMode::CustomProxy { .. })
                || &guard.system_proxy_sig == latest_sig
            {
                return false;
            }
            *guard = next_clients;
        }
        // Clear proxy-scoped 418 cooldowns, 429 gate, and demotion timestamps when system proxy changes.
        self.cooldowns.clear_proxy_entries();
        {
            let mut rl = self.rate_limit_until.write().unwrap_or_else(|p| p.into_inner());
            rl.1 = None;
        }
        {
            let mut dem = self.demoted_at.write().unwrap_or_else(|p| p.into_inner());
            dem.clear();
        }
        self.set_prefer_fallback_proxy(false);
        true
    }

    async fn refresh_system_proxy_if_changed_async(&self, min_interval: Duration) -> bool {
        let (proxy_mode, current_sig) = {
            let guard = self.clients.read().unwrap_or_else(|p| p.into_inner());
            if matches!(guard.proxy_mode, ProxyMode::CustomProxy { .. }) {
                return false;
            }
            (guard.proxy_mode.clone(), guard.system_proxy_sig.clone())
        };

        if !min_interval.is_zero() {
            let mut last_guard = self.last_proxy_check.lock().unwrap_or_else(|p| p.into_inner());
            let now = Instant::now();
            if last_guard.is_some_and(|prev| now.saturating_duration_since(prev) < min_interval) {
                return false;
            }
            *last_guard = Some(now);
        }

        let detector = self.system_proxy_detector.clone();
        let timeout = self.request_timeout;
        let uses_https_endpoints = self.uses_https_endpoints;
        let prepared = tokio::task::spawn_blocking(move || {
            let latest_sig = detector.current_signature();
            if current_sig == latest_sig {
                return None;
            }
            let next_clients = match build_pool_clients(
                &proxy_mode,
                latest_sig.clone(),
                &detector,
                timeout,
                uses_https_endpoints,
            ) {
                Ok(clients) => clients,
                Err(err) if matches!(proxy_mode, ProxyMode::SystemProxy) => {
                    build_fail_closed_pool_clients(
                        ProxyMode::SystemProxy,
                        latest_sig.clone(),
                        timeout,
                        Some(err.to_string()),
                    )
                    .ok()?
                }
                Err(_) => return None,
            };
            Some((latest_sig, next_clients))
        })
        .await
        .ok()
        .flatten();

        let Some((latest_sig, next_clients)) = prepared else {
            return false;
        };

        self.apply_refreshed_system_proxy(&latest_sig, next_clients)
    }

    fn current_unix_secs() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    fn parse_retry_after_secs(headers: &HeaderMap) -> u64 {
        parse_retry_after_header_secs(headers, Self::current_unix_secs())
            .map(|secs| secs.clamp(MIN_IP_BAN_COOLDOWN_SECS, MAX_IP_BAN_COOLDOWN_SECS))
            .unwrap_or(DEFAULT_IP_BAN_COOLDOWN_SECS)
    }

    fn parse_429_retry_after_secs(headers: &HeaderMap) -> Option<u64> {
        parse_retry_after_header_secs(headers, Self::current_unix_secs())
            .map(|secs| secs.clamp(MIN_429_RETRY_AFTER_SECS, MAX_429_GATE_SECS))
    }

    fn prefer_fallback_proxy(&self) -> bool {
        *self.prefer_proxy_tx.borrow()
    }

    fn set_prefer_fallback_proxy(&self, val: bool) {
        let _ = self.prefer_proxy_tx.send_replace(val);
    }

    async fn wait_for_proxy_preferred(&self) {
        let mut rx = self.prefer_proxy_tx.subscribe();
        let _ = rx.wait_for(|&preferred| preferred).await;
    }

    #[cfg(test)]
    pub(crate) fn prefers_fallback_proxy(&self) -> bool {
        self.prefer_fallback_proxy()
    }

    #[cfg(test)]
    pub(crate) fn set_prefer_fallback_proxy_for_test(&self, val: bool) {
        self.set_prefer_fallback_proxy(val);
    }

    async fn fetch_checked_with_headers(
        client: &reqwest::Client,
        base_url: &str,
        path_and_query: &str,
        post_body: Option<&serde_json::Value>,
        extra_headers: Option<&[(&str, &str)]>,
    ) -> Result<(serde_json::Value, u64), (BinanceNetError, Option<Duration>)> {
        Self::fetch_checked_inner(client, base_url, path_and_query, post_body, extra_headers, None)
            .await
    }

    async fn fetch_checked_inner(
        client: &reqwest::Client,
        base_url: &str,
        path_and_query: &str,
        post_body: Option<&serde_json::Value>,
        extra_headers: Option<&[(&str, &str)]>,
        request_timeout: Option<Duration>,
    ) -> Result<(serde_json::Value, u64), (BinanceNetError, Option<Duration>)> {
        let sep = if path_and_query.starts_with('/') { "" } else { "/" };
        let url = format!("{}{}{}", base_url.trim_end_matches('/'), sep, path_and_query);
        let started = Instant::now();

        let mut req = match post_body {
            Some(body) => client.post(&url).json(body),
            None => client.get(&url),
        };
        if let Some(t) = request_timeout {
            req = req.timeout(t);
        }
        if let Some(headers) = extra_headers {
            for (k, v) in headers {
                req = req.header(*k, *v);
            }
        }

        let resp = req
            .send()
            .await
            .map_err(|e| (BinanceNetError::Transport(summarize_reqwest_error(e)), None))?;

        let status = resp.status();
        let code_u16 = status.as_u16();
        if code_u16 == 418 {
            let cooldown_secs = Self::parse_retry_after_secs(resp.headers());
            return Err((
                BinanceNetError::IpBanned {
                    message: format!("HTTP 418（冷却 {cooldown_secs} 秒）"),
                    cooldown_secs,
                },
                Some(Duration::from_secs(cooldown_secs)),
            ));
        }
        if code_u16 == 429 {
            if let Some(secs) = Self::parse_429_retry_after_secs(resp.headers()) {
                return Err((
                    BinanceNetError::RateLimited(format!("HTTP 429（建议等待 {secs} 秒）")),
                    Some(Duration::from_secs(secs)),
                ));
            }
            return Err((BinanceNetError::RateLimited(format!("HTTP {code_u16}")), None));
        }
        if code_u16 == 451 {
            return Err((BinanceNetError::RegionBlocked(code_u16), None));
        }
        if code_u16 == 400 || code_u16 == 401 || code_u16 == 403 {
            let header_retry_after = Self::parse_429_retry_after_secs(resp.headers());
            let text = read_response_text_limited(resp, MAX_HTTP_ERROR_BODY_BYTES)
                .await
                .map_err(|msg| (BinanceNetError::Transport(msg), None))?;
            if let Ok(err_json) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(api_code) = err_json.get("code").and_then(|v| v.as_i64()) {
                    let msg = err_json
                        .get("msg")
                        .and_then(|v| v.as_str())
                        .unwrap_or("接口返回异常");
                    if api_code == -1021 {
                        return Err((
                            BinanceNetError::TimestampSkew(format!(
                                "错误码 {api_code}: {msg}"
                            )),
                            None,
                        ));
                    }
                    if api_code == -1003 {
                        let now_ms = Self::current_unix_secs().saturating_mul(1000);
                        let parsed_ban_secs = parse_binance_ban_until_secs(msg, now_ms)
                            .or(header_retry_after);
                        if msg.to_ascii_lowercase().contains("banned") {
                            let cooldown_secs = parsed_ban_secs
                                .unwrap_or(DEFAULT_IP_BAN_COOLDOWN_SECS)
                                .clamp(MIN_IP_BAN_COOLDOWN_SECS, MAX_IP_BAN_COOLDOWN_SECS);
                            return Err((
                                BinanceNetError::IpBanned {
                                    message: format!(
                                        "错误码 {api_code}（冷却封禁 {cooldown_secs} 秒）: {msg}"
                                    ),
                                    cooldown_secs,
                                },
                                Some(Duration::from_secs(cooldown_secs)),
                            ));
                        }
                        let wait_secs = parsed_ban_secs
                            .unwrap_or(2)
                            .clamp(MIN_429_RETRY_AFTER_SECS, MAX_429_GATE_SECS);
                        return Err((
                            BinanceNetError::RateLimited(format!("错误码 {api_code}: {msg}")),
                            Some(Duration::from_secs(wait_secs)),
                        ));
                    }
                    if api_code == -1121 {
                        let sym_label = extract_symbol_from_path(path_and_query)
                            .map(|s| format!("合约 {s}"))
                            .unwrap_or_else(|| "该合约".to_string());
                        return Err((
                            BinanceNetError::InvalidSymbol(format!(
                                "未找到{sym_label}（合约交易对无效 -1121），请检查合约代码（如补全 USDT 或 1000 前缀）"
                            )),
                            None,
                        ));
                    }
                    if matches!(api_code, -2014 | -2015 | -1022 | -1002)
                        || code_u16 == 401
                    {
                        return Err((
                            BinanceNetError::AuthOrPermission(format!(
                                "错误码 {api_code}: {msg}"
                            )),
                            None,
                        ));
                    }
                    if api_code < 0 {
                        return Err((
                            BinanceNetError::InvalidPayload(format!(
                                "HTTP {code_u16}（错误码 {api_code}）：{msg}"
                            )),
                            None,
                        ));
                    }
                }
            }
            if code_u16 == 401 {
                return Err((
                    BinanceNetError::AuthOrPermission("HTTP 401 未授权".into()),
                    None,
                ));
            }
            if code_u16 == 403 {
                return Err((BinanceNetError::RegionBlocked(code_u16), None));
            }
            return Err((
                BinanceNetError::Transport(format!("HTTP {code_u16} 响应异常")),
                None,
            ));
        }
        if !status.is_success() {
            return Err((
                BinanceNetError::Transport(format!("HTTP {code_u16} 响应异常")),
                None,
            ));
        }

        let text = read_response_text_limited(resp, MAX_HTTP_TEXT_RESPONSE_BYTES)
            .await
            .map_err(|msg| (BinanceNetError::Transport(msg), None))?;
        let json: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
            (
                BinanceNetError::InvalidPayload(format!("响应格式不是合法 JSON：{e}")),
                None,
            )
        })?;

        if let Some(code) = json.get("code").and_then(|v| v.as_str()) {
            let msg = json
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("系统繁忙");
            if code == "11012005" {
                return Err((
                    BinanceNetError::BusinessBusy(format!("11012005: {msg}")),
                    None,
                ));
            }
            if code == "90801003" {
                return Err((
                    BinanceNetError::RateLimited(format!("90801003: {msg}")),
                    None,
                ));
            }
        }

        let latency_ms = started.elapsed().as_millis() as u64;
        Ok((json, latency_ms))
    }

    fn egress_key(&self, via_proxy: bool) -> String {
        if !via_proxy {
            return "direct".to_string();
        }
        let guard = self.clients.read().unwrap_or_else(|p| p.into_inner());
        match &guard.proxy_mode {
            ProxyMode::CustomProxy { url } => format!("proxy:custom:{url}"),
            _ => match guard.system_proxy_sig.as_deref() {
                Some(sig) => format!("proxy:sys:{sig}"),
                None => "proxy:default".to_string(),
            },
        }
    }

    fn active_cooldown_until(&self, via_proxy: bool) -> Option<Instant> {
        let key = self.egress_key(via_proxy);
        self.cooldowns.active_until(&key)
    }

    fn set_cooldown_from_error(&self, via_proxy: bool, err: &BinanceNetError) {
        if let BinanceNetError::IpBanned { cooldown_secs, .. } = err {
            let secs = (*cooldown_secs).clamp(MIN_IP_BAN_COOLDOWN_SECS, MAX_IP_BAN_COOLDOWN_SECS);
            let key = self.egress_key(via_proxy);
            self.cooldowns.set_cooldown(&key, secs);
        }
    }

    fn clear_cooldown(&self, via_proxy: bool) {
        let key = self.egress_key(via_proxy);
        self.cooldowns.clear(&key);
    }

    async fn wait_rate_limit_gate(
        &self,
        via_proxy: bool,
        max_wait: Duration,
    ) -> Result<Duration, BinanceNetError> {
        let mut slept = Duration::ZERO;
        loop {
            let until = {
                let guard = self.rate_limit_until.read().unwrap_or_else(|p| p.into_inner());
                if via_proxy { guard.1 } else { guard.0 }
            };
            let Some(deadline) = until else {
                return Ok(slept);
            };
            let now = Instant::now();
            if deadline <= now {
                return Ok(slept);
            }
            let remaining = deadline.saturating_duration_since(now);
            let remaining_budget = max_wait.saturating_sub(slept);
            let min_jitter = Duration::from_millis(RATE_LIMIT_WAKEUP_JITTER_MIN_MS);
            if remaining > Duration::from_secs(MAX_429_INLINE_RETRY_SECS)
                || remaining.saturating_add(min_jitter) > remaining_budget
            {
                let rem_secs = remaining.as_secs().max(1);
                return Err(BinanceNetError::RateLimited(format!(
                    "HTTP 429（限流冷却剩余 {rem_secs} 秒）"
                )));
            }
            let max_jitter_ms = remaining_budget
                .saturating_sub(remaining)
                .as_millis()
                .min(u128::from(RATE_LIMIT_WAKEUP_JITTER_MAX_MS)) as u64;
            let jitter = jitter_duration_ms(
                RATE_LIMIT_WAKEUP_JITTER_MIN_MS.min(max_jitter_ms),
                max_jitter_ms.max(RATE_LIMIT_WAKEUP_JITTER_MIN_MS),
            );
            let wait = remaining.saturating_add(jitter);
            tokio::time::sleep(wait).await;
            slept = slept.saturating_add(wait);
        }
    }

    fn set_rate_limit_gate(&self, via_proxy: bool, duration: Duration) {
        let candidate = Instant::now() + duration;
        let mut guard = self.rate_limit_until.write().unwrap_or_else(|p| p.into_inner());
        let slot = if via_proxy { &mut guard.1 } else { &mut guard.0 };
        match *slot {
            Some(existing) if existing >= candidate => {}
            _ => *slot = Some(candidate),
        }
    }

    fn active_rate_limit_until(&self, via_proxy: bool) -> Option<Instant> {
        let now = Instant::now();
        let guard = self.rate_limit_until.read().unwrap_or_else(|p| p.into_inner());
        let slot = if via_proxy { guard.1 } else { guard.0 };
        slot.filter(|until| *until > now)
    }

    pub async fn probe_all(&self, health_path: &str) -> Vec<EndpointHealth> {
        self.refresh_system_proxy_if_changed_async(Duration::ZERO).await;
        let (primary_client, primary_proxy, fallback_client, proxy_fault_reason) =
            self.snapshot_clients();
        if let Some(reason) = proxy_fault_reason {
            let mut guard = self.state.write().await;
            for entry in guard.iter_mut() {
                entry.healthy = false;
                entry.latency_ms = None;
                entry.via_proxy = true;
                entry.last_error = Some(reason.clone());
            }
            return guard.clone();
        }
        let probe_start_seq = self.outcome_seq.load(Ordering::SeqCst);
        let primary_cooldown_until = self.active_cooldown_until(primary_proxy);
        let fallback_cooldown_until = fallback_client
            .as_ref()
            .and_then(|_| self.active_cooldown_until(true));
        let primary_rate_limit_until = self.active_rate_limit_until(primary_proxy);
        let fallback_rate_limit_until = fallback_client
            .as_ref()
            .and_then(|_| self.active_rate_limit_until(true));
        let (active_proxy_mode, active_sys_sig, pac_only, http_only_without_https) =
            self.snapshot_proxy_context();
        let pac_only_sys_proxy =
            matches!(active_proxy_mode, ProxyMode::SystemProxy) && pac_only;
        let http_only_sys_proxy =
            matches!(active_proxy_mode, ProxyMode::SystemProxy) && http_only_without_https;
        let non_win_missing_sys_proxy = cfg!(not(windows))
            && matches!(active_proxy_mode, ProxyMode::SystemProxy)
            && active_sys_sig.is_none();

        let urls: Vec<String> = {
            let guard = self.state.read().await;
            guard.iter().map(|e| e.base_url.clone()).collect()
        };

        let probe_timeout = self.request_timeout.min(PROBE_REQUEST_TIMEOUT);
        #[cfg(test)]
        let skip_loopback = self.skip_loopback_fallback;
        #[cfg(not(test))]
        let skip_loopback = true;
        let futures = urls.into_iter().map(|base_url| {
            let client = primary_client.clone();
            let fallback = fallback_client
                .clone()
                .filter(|_| !skip_loopback || !base_url.starts_with("http://127.0.0.1"));
            let path = health_path.to_string();
            async move {
                let primary_fut = async {
                    if let Some(until) = primary_cooldown_until {
                        let rem_secs = until
                            .saturating_duration_since(Instant::now())
                            .as_secs()
                            .max(1);
                        Err((
                            BinanceNetError::IpBanned {
                                message: format!("HTTP 418（出口冷却剩余 {rem_secs} 秒）"),
                                cooldown_secs: rem_secs,
                            },
                            None,
                        ))
                    } else if let Some(until) = primary_rate_limit_until {
                        let rem_secs = until
                            .saturating_duration_since(Instant::now())
                            .as_secs()
                            .max(1);
                        Err((
                            BinanceNetError::RateLimited(format!(
                                "HTTP 429（限流冷却剩余 {rem_secs} 秒）"
                            )),
                            None,
                        ))
                    } else {
                        Self::fetch_checked_inner(
                            &client,
                            &base_url,
                            &path,
                            None,
                            None,
                            Some(probe_timeout),
                        )
                        .await
                    }
                };
                let fallback_fut = async {
                    match fallback {
                        Some(sys_client) => {
                            if let Some(until) = fallback_cooldown_until {
                                let rem_secs = until
                                    .saturating_duration_since(Instant::now())
                                    .as_secs()
                                    .max(1);
                                Some(Err((
                                    BinanceNetError::IpBanned {
                                        message: format!(
                                            "HTTP 418（代理出口冷却剩余 {rem_secs} 秒）"
                                        ),
                                        cooldown_secs: rem_secs,
                                    },
                                    None,
                                )))
                            } else if let Some(until) = fallback_rate_limit_until {
                                let rem_secs = until
                                    .saturating_duration_since(Instant::now())
                                    .as_secs()
                                    .max(1);
                                Some(Err((
                                    BinanceNetError::RateLimited(format!(
                                        "HTTP 429（代理限流冷却剩余 {rem_secs} 秒）"
                                    )),
                                    None,
                                )))
                            } else {
                                Some(
                                    Self::fetch_checked_inner(
                                        &sys_client,
                                        &base_url,
                                        &path,
                                        None,
                                        None,
                                        Some(probe_timeout),
                                    )
                                    .await,
                                )
                            }
                        }
                        None => None,
                    }
                };
                let (primary_res, fallback_res) = tokio::join!(primary_fut, fallback_fut);

                let mut cooldown_updates = Vec::new();
                let mut rate_limit_updates: Vec<(bool, Duration)> = Vec::new();
                let mut proxy_transient_throttle = fallback_rate_limit_until.is_some();
                let record_rl = |via_proxy: bool,
                                 err: &BinanceNetError,
                                 hint: Option<Duration>,
                                 gate_skipped: bool,
                                 out: &mut Vec<(bool, Duration)>| {
                    if gate_skipped {
                        return;
                    }
                    if matches!(err, BinanceNetError::RateLimited(_)) {
                        out.push((via_proxy, hint.unwrap_or_else(|| Duration::from_millis(600))));
                    } else if matches!(err, BinanceNetError::BusinessBusy(_)) {
                        out.push((via_proxy, Duration::from_millis(600)));
                    }
                };
                let health = match primary_res {
                    Ok((_, latency_ms)) => {
                        cooldown_updates.push((primary_proxy, None));
                        if let Some(fb) = fallback_res {
                            match fb {
                                Ok(_) => cooldown_updates.push((true, None)),
                                Err((fb_err, fb_hint)) => {
                                    if matches!(
                                        fb_err,
                                        BinanceNetError::RateLimited(_)
                                            | BinanceNetError::BusinessBusy(_)
                                    ) {
                                        proxy_transient_throttle = true;
                                    }
                                    record_rl(
                                        true,
                                        &fb_err,
                                        fb_hint,
                                        fallback_rate_limit_until.is_some(),
                                        &mut rate_limit_updates,
                                    );
                                    cooldown_updates.push((true, Some(fb_err)));
                                }
                            }
                        }
                        EndpointHealth {
                            base_url,
                            latency_ms: Some(latency_ms),
                            healthy: true,
                            via_proxy: primary_proxy,
                            last_error: None,
                        }
                    }
                    Err((primary_err, primary_hint)) => {
                        if primary_cooldown_until.is_none() {
                            cooldown_updates.push((primary_proxy, Some(primary_err.clone())));
                        }
                        record_rl(
                            primary_proxy,
                            &primary_err,
                            primary_hint,
                            primary_rate_limit_until.is_some(),
                            &mut rate_limit_updates,
                        );
                        match fallback_res {
                            Some(Ok((_, latency_ms))) => {
                                cooldown_updates.push((true, None));
                                EndpointHealth {
                                    base_url,
                                    latency_ms: Some(latency_ms),
                                    healthy: true,
                                    via_proxy: true,
                                    last_error: None,
                                }
                            }
                            Some(Err((fb_err, fb_hint))) => {
                                if matches!(
                                    fb_err,
                                    BinanceNetError::RateLimited(_)
                                        | BinanceNetError::BusinessBusy(_)
                                ) {
                                    proxy_transient_throttle = true;
                                }
                                if fallback_cooldown_until.is_none() {
                                    cooldown_updates.push((true, Some(fb_err.clone())));
                                }
                                record_rl(
                                    true,
                                    &fb_err,
                                    fb_hint,
                                    fallback_rate_limit_until.is_some(),
                                    &mut rate_limit_updates,
                                );
                                let msg = if matches!(primary_err, BinanceNetError::Transport(_))
                                    && !matches!(fb_err, BinanceNetError::Transport(_))
                                {
                                    fb_err.to_string()
                                } else {
                                    primary_err.to_string()
                                };
                                EndpointHealth {
                                    base_url,
                                    latency_ms: None,
                                    healthy: false,
                                    via_proxy: primary_proxy,
                                    last_error: Some(msg),
                                }
                            }
                            None => {
                                let err_msg = if pac_only_sys_proxy {
                                    format!(
                                        "系统仅配置了 PAC 自动代理（当前暂不支持 PAC 脚本解析，已按直连运行；请在系统代理中开启静态端口或改用「固定自定义代理地址」）：{}",
                                        primary_err
                                    )
                                } else if http_only_sys_proxy {
                                    format!(
                                        "仅检测到 HTTP_PROXY，未配置 HTTPS_PROXY / ALL_PROXY，当前 HTTPS 节点按直连运行（请在系统代理或环境变量补全 HTTPS_PROXY / ALL_PROXY，或改用「固定自定义代理地址」）：{}",
                                        primary_err
                                    )
                                } else if non_win_missing_sys_proxy {
                                    format!(
                                        "未检测到系统代理（HTTP_PROXY/HTTPS_PROXY 或系统网络代理），当前按直连运行：{}",
                                        primary_err
                                    )
                                } else {
                                    primary_err.to_string()
                                };
                                EndpointHealth {
                                    base_url,
                                    latency_ms: None,
                                    healthy: false,
                                    via_proxy: primary_proxy,
                                    last_error: Some(err_msg),
                                }
                            }
                        }
                    }
                };
                (
                    health,
                    cooldown_updates,
                    rate_limit_updates,
                    proxy_transient_throttle,
                )
            }
        });

        let probed = join_all(futures).await;
        let mut results = Vec::with_capacity(probed.len());
        let mut any_proxy_transient_throttle = false;
        for (health, cooldown_updates, rate_limit_updates, proxy_transient_throttle) in probed {
            if proxy_transient_throttle {
                any_proxy_transient_throttle = true;
            }
            for (via_proxy, err_opt) in cooldown_updates {
                match err_opt {
                    None => self.clear_cooldown(via_proxy),
                    Some(err) => {
                        self.set_cooldown_from_error(via_proxy, &err);
                    }
                }
            }
            for (via_proxy, dur) in rate_limit_updates {
                self.set_rate_limit_gate(via_proxy, dur);
            }
            results.push(health);
        }

        let mut guard = self.state.write().await;
        let seq_snapshot = self
            .last_outcome_seqs
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        for res in &mut results {
            let had_newer_failure = seq_snapshot
                .get(&res.base_url)
                .is_some_and(|&seq| seq > probe_start_seq);
            if had_newer_failure {
                if let Some(live) = guard.iter().find(|e| e.base_url == res.base_url && !e.healthy)
                {
                    *res = live.clone();
                }
            }
        }
        sort_health_entries(&mut results);

        let any_direct_healthy = results.iter().any(|r| r.healthy && !r.via_proxy);
        let any_proxy_healthy = results.iter().any(|r| r.healthy && r.via_proxy);
        let next_prefer_proxy = if primary_proxy || fallback_client.is_none() || any_direct_healthy
        {
            false
        } else if any_proxy_healthy {
            true
        } else if any_proxy_transient_throttle {
            self.prefer_fallback_proxy()
        } else {
            false
        };
        self.set_prefer_fallback_proxy(next_prefer_proxy);

        {
            let mut dem = self.demoted_at.write().unwrap_or_else(|p| p.into_inner());
            let now = Instant::now();
            for res in &results {
                if res.healthy {
                    dem.remove(&res.base_url);
                } else {
                    dem.insert(res.base_url.clone(), now);
                }
            }
        }

        *guard = results.clone();
        results
    }

    pub async fn get_json(&self, path_and_query: &str) -> Result<serde_json::Value, BinanceNetError> {
        self.request_json_with_spec(
            RequestSpec {
                path_source: RequestPath::Static(path_and_query),
                post_body: None,
                extra_headers: None,
            },
        )
        .await
    }

    pub async fn get_json_with_headers(
        &self,
        path_and_query: &str,
        extra_headers: &[(&str, &str)],
    ) -> Result<serde_json::Value, BinanceNetError> {
        self.request_json_with_spec(
            RequestSpec {
                path_source: RequestPath::Static(path_and_query),
                post_body: None,
                extra_headers: Some(extra_headers),
            },
        )
        .await
    }

    /// Executes a signed/time-sensitive GET request where `build_path` is re-invoked before every
    /// mirror failover or 429 retry attempt so `timestamp` & HMAC signatures stay fresh.
    pub async fn get_json_with_signer<F>(
        &self,
        extra_headers: &[(&str, &str)],
        build_path: F,
    ) -> Result<serde_json::Value, BinanceNetError>
    where
        F: Fn() -> String + Send + Sync,
    {
        self.request_json_with_spec(RequestSpec {
            path_source: RequestPath::Dynamic(&build_path),
            post_body: None,
            extra_headers: Some(extra_headers),
        })
        .await
    }

    pub async fn post_json(
        &self,
        path_and_query: &str,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, BinanceNetError> {
        self.request_json_with_spec(
            RequestSpec {
                path_source: RequestPath::Static(path_and_query),
                post_body: Some(body),
                extra_headers: None,
            },
        )
        .await
    }

    async fn try_client_pass(
        &self,
        target: &ClientTarget<'_>,
        urls: &[String],
        req: &RequestSpec<'_>,
    ) -> Result<serde_json::Value, ClientPassFailure> {
        let mut errors = Vec::new();
        let mut any_non_transport = false;
        let mut any_throttle = false;
        let mut retry_after_hint: Option<Duration> = None;

        if let Some(until) = self.active_cooldown_until(target.via_proxy) {
            let rem_secs = until
                .saturating_duration_since(Instant::now())
                .as_secs()
                .max(1);
            return Err(ClientPassFailure::Endpoints {
                errors: vec![format!(
                    "当前出口 IP 冷却中（HTTP 418，剩余 {rem_secs} 秒），已跳过全部镜像"
                )],
                any_non_transport: true,
                any_throttle: false,
                retry_after_hint: None,
            });
        }

        let mut consecutive_5xx: u32 = 0;
        for (idx, base_url) in urls.iter().enumerate() {
            if target.abort_if_proxy_preferred && self.prefer_fallback_proxy() {
                break;
            }
            if target.skip_loopback && base_url.starts_with("http://127.0.0.1") {
                continue;
            }
            if let Some(until) = self.active_cooldown_until(target.via_proxy) {
                let rem_secs = until
                    .saturating_duration_since(Instant::now())
                    .as_secs()
                    .max(1);
                any_non_transport = true;
                errors.push(format!(
                    "{base_url} -> 当前出口 IP 冷却中（HTTP 418，剩余 {rem_secs} 秒）"
                ));
                break;
            }
            let resolved_path = req.path_source.resolve();
            let fetch_res = if target.abort_if_proxy_preferred {
                tokio::select! {
                    _ = async {
                        self.wait_for_proxy_preferred().await;
                        // Allow an already-responding socket (e.g. concurrent 90801003/451) a brief
                        // window to flush its status before cancelling a stalled direct request.
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    } => {
                        errors.push(format!("{base_url} -> 直连通道响应过慢，已切换至代理通道"));
                        break;
                    }
                    res = Self::fetch_checked_with_headers(
                        target.client,
                        base_url,
                        resolved_path.as_ref(),
                        req.post_body,
                        req.extra_headers,
                    ) => res,
                }
            } else {
                Self::fetch_checked_with_headers(
                    target.client,
                    base_url,
                    resolved_path.as_ref(),
                    req.post_body,
                    req.extra_headers,
                )
                .await
            };
            let fetch_res = if req.path_source.is_dynamic()
                && matches!(fetch_res, Err((BinanceNetError::TimestampSkew(_), _)))
            {
                // Re-sign once immediately in case socket stall aged timestamp past recvWindow.
                let fresh_path = req.path_source.resolve();
                Self::fetch_checked_with_headers(
                    target.client,
                    base_url,
                    fresh_path.as_ref(),
                    req.post_body,
                    req.extra_headers,
                )
                .await
            } else {
                fetch_res
            };
            match fetch_res {
                Ok((json, latency_ms)) => {
                    self.clear_cooldown(target.via_proxy);
                    self.record_outcome(base_url, Some(latency_ms), true, target.via_proxy, None)
                        .await;
                    return Ok(json);
                }
                Err((
                    e @ (BinanceNetError::AuthOrPermission(_)
                    | BinanceNetError::TimestampSkew(_)
                    | BinanceNetError::MissingCredentials(_)
                    | BinanceNetError::InvalidSymbol(_)),
                    _,
                )) => {
                    return Err(ClientPassFailure::NonRetriable(e));
                }
                Err((BinanceNetError::InvalidPayload(msg), _))
                    if msg.starts_with("HTTP 400（错误码 -") =>
                {
                    return Err(ClientPassFailure::NonRetriable(
                        BinanceNetError::InvalidPayload(msg),
                    ));
                }
                Err((err, retry_after)) => {
                    let msg = err.to_string();
                    if !matches!(err, BinanceNetError::Transport(_)) {
                        any_non_transport = true;
                    }
                    if matches!(err, BinanceNetError::RateLimited(_)) {
                        any_throttle = true;
                        if let Some(wait) = retry_after {
                            retry_after_hint = Some(
                                retry_after_hint
                                    .map(|cur| cur.max(wait))
                                    .unwrap_or(wait),
                            );
                        }
                        self.set_rate_limit_gate(
                            target.via_proxy,
                            retry_after.unwrap_or_else(|| Duration::from_millis(600)),
                        );
                    } else if matches!(err, BinanceNetError::BusinessBusy(_)) {
                        any_throttle = true;
                        self.set_rate_limit_gate(target.via_proxy, Duration::from_millis(600));
                    }
                    let should_stop_pass = matches!(
                        err,
                        BinanceNetError::RateLimited(_) | BinanceNetError::IpBanned { .. }
                    );
                    self.set_cooldown_from_error(target.via_proxy, &err);
                    if target.record_failures {
                        self.record_outcome(
                            base_url,
                            None,
                            false,
                            target.via_proxy,
                            Some(msg.clone()),
                        )
                        .await;
                    }
                    errors.push(format!("{base_url} -> {msg}"));
                    // 429 / 90801003 rate limits and HTTP 418 IP bans share the same exit IP bucket
                    // across .com/.info mirrors; stop immediately instead of hammering sibling mirrors.
                    if should_stop_pass {
                        break;
                    }
                    let is_5xx_transport = matches!(
                        err,
                        BinanceNetError::Transport(ref m) if m.starts_with("HTTP 5")
                    );
                    if is_5xx_transport {
                        consecutive_5xx = consecutive_5xx.saturating_add(1);
                        let has_next_mirror = urls[idx + 1..]
                            .iter()
                            .any(|next| !(target.skip_loopback && next.starts_with("http://127.0.0.1")));
                        if has_next_mirror
                            && !(target.abort_if_proxy_preferred && self.prefer_fallback_proxy())
                        {
                            let base_ms = (180_u64.saturating_mul(u64::from(consecutive_5xx))).min(700);
                            let wait = Duration::from_millis(base_ms)
                                .saturating_add(jitter_duration_ms(40, 180));
                            let aborted = if target.abort_if_proxy_preferred {
                                tokio::select! {
                                    biased;
                                    _ = self.wait_for_proxy_preferred() => true,
                                    _ = tokio::time::sleep(wait) => false,
                                }
                            } else {
                                tokio::time::sleep(wait).await;
                                false
                            };
                            if aborted {
                                errors.push("直连通道响应过慢，已切换至代理通道".into());
                                break;
                            }
                            if target.record_failures {
                                // Keep the demotion TTL anchored after the failover sleep finishes
                                // so internal 5xx backoff never consumes a short demotion window.
                                let mut dem =
                                    self.demoted_at.write().unwrap_or_else(|p| p.into_inner());
                                if let Some(ts) = dem.get_mut(base_url) {
                                    *ts = Instant::now();
                                }
                            }
                        }
                    } else {
                        consecutive_5xx = 0;
                    }
                }
            }
        }

        Err(ClientPassFailure::Endpoints {
            errors,
            any_non_transport,
            any_throttle,
            retry_after_hint,
        })
    }

    async fn try_client_with_throttle_retries(
        &self,
        target: &ClientTarget<'_>,
        urls: &[String],
        req: &RequestSpec<'_>,
    ) -> Result<serde_json::Value, ClientPassFailure> {
        let mut attempt = 0usize;
        let mut total_inline_wait = Duration::ZERO;
        let max_total_wait = Duration::from_secs(MAX_429_TOTAL_INLINE_WAIT_SECS);
        loop {
            let gate_budget = max_total_wait.saturating_sub(total_inline_wait);
            let gate_res = if target.abort_if_proxy_preferred {
                tokio::select! {
                    biased;
                    _ = self.wait_for_proxy_preferred() => {
                        return Err(ClientPassFailure::Endpoints {
                            errors: vec!["直连通道响应过慢，已切换至代理通道".into()],
                            any_non_transport: false,
                            any_throttle: false,
                            retry_after_hint: None,
                        });
                    }
                    res = self.wait_rate_limit_gate(target.via_proxy, gate_budget) => res,
                }
            } else {
                self.wait_rate_limit_gate(target.via_proxy, gate_budget).await
            };
            match gate_res {
                Ok(slept) => {
                    total_inline_wait = total_inline_wait.saturating_add(slept);
                }
                Err(gate_err) => {
                    return Err(ClientPassFailure::Endpoints {
                        errors: vec![gate_err.to_string()],
                        any_non_transport: true,
                        any_throttle: false,
                        retry_after_hint: None,
                    });
                }
            }
            match self.try_client_pass(target, urls, req).await {
                Ok(json) => return Ok(json),
                Err(ClientPassFailure::NonRetriable(e)) => {
                    return Err(ClientPassFailure::NonRetriable(e))
                }
                Err(ClientPassFailure::Endpoints {
                    mut errors,
                    any_non_transport,
                    any_throttle,
                    retry_after_hint,
                }) => {
                    let retry_after_exceeds_inline = retry_after_hint
                        .is_some_and(|d| d > Duration::from_secs(MAX_429_INLINE_RETRY_SECS));
                    let remaining_budget = max_total_wait.saturating_sub(total_inline_wait);
                    let base_delay = Duration::from_millis(
                        THROTTLE_RETRY_BACKOFF_MS
                            .get(attempt)
                            .copied()
                            .unwrap_or(3200),
                    );
                    let delay = apply_backoff_jitter(
                        retry_after_hint.map(|h| base_delay.max(h)).unwrap_or(base_delay),
                    );
                    let fits_total_budget = delay <= remaining_budget;
                    if any_throttle
                        && !retry_after_exceeds_inline
                        && fits_total_budget
                        && attempt < THROTTLE_RETRY_BACKOFF_MS.len()
                        && !(target.abort_if_proxy_preferred && self.prefer_fallback_proxy())
                    {
                        attempt += 1;
                        if target.abort_if_proxy_preferred {
                            let aborted = tokio::select! {
                                biased;
                                _ = self.wait_for_proxy_preferred() => true,
                                _ = tokio::time::sleep(delay) => false,
                            };
                            if aborted {
                                return Err(ClientPassFailure::Endpoints {
                                    errors,
                                    any_non_transport,
                                    any_throttle,
                                    retry_after_hint,
                                });
                            }
                        } else {
                            tokio::time::sleep(delay).await;
                        }
                        total_inline_wait = total_inline_wait.saturating_add(delay);
                        continue;
                    }
                    if any_throttle && (!fits_total_budget || retry_after_exceeds_inline) {
                        if let Some(until) = self.active_rate_limit_until(target.via_proxy) {
                            let rem_secs = until
                                .saturating_duration_since(Instant::now())
                                .as_secs()
                                .max(1);
                            errors.push(format!("HTTP 429（限流冷却剩余 {rem_secs} 秒）"));
                        }
                    }
                    return Err(ClientPassFailure::Endpoints {
                        errors,
                        any_non_transport,
                        any_throttle,
                        retry_after_hint,
                    });
                }
            }
        }
    }

    async fn snapshot_urls_with_demotion_recovery(&self) -> Vec<String> {
        let guard = self.state.read().await;
        let now = Instant::now();
        let has_demoted = guard.iter().any(|e| !e.healthy);
        if !has_demoted {
            return guard.iter().map(|e| e.base_url.clone()).collect();
        }
        let mut dem = self.demoted_at.write().unwrap_or_else(|p| p.into_inner());
        let mut due_recovery = Vec::new();
        let mut rest = Vec::with_capacity(guard.len());
        for entry in guard.iter() {
            if !entry.healthy {
                let expired = dem
                    .get(&entry.base_url)
                    .is_none_or(|ts| now.saturating_duration_since(*ts) >= self.demotion_ttl);
                if expired {
                    // Claim single-flight half-open recovery probe by bumping timestamp now.
                    dem.insert(entry.base_url.clone(), now);
                    due_recovery.push(entry.base_url.clone());
                    continue;
                }
            }
            rest.push(entry.base_url.clone());
        }
        due_recovery.extend(rest);
        due_recovery
    }

    async fn request_json_with_spec(
        &self,
        req: RequestSpec<'_>,
    ) -> Result<serde_json::Value, BinanceNetError> {
        self.refresh_system_proxy_if_changed_async(self.proxy_check_interval)
            .await;
        let (primary_client, primary_uses_proxy, fallback_proxy_client, proxy_fault_reason) =
            self.snapshot_clients();
        if let Some(reason) = proxy_fault_reason {
            return Err(BinanceNetError::AllEndpointsFailed(reason));
        }

        let urls = self.snapshot_urls_with_demotion_recovery().await;

        let mut tried_fallback_proxy = false;
        // (errors, any_non_transport, any_throttle)
        let mut preferred_proxy_failure: Option<(Vec<String>, bool, bool)> = None;
        #[cfg(test)]
        let skip_loopback = self.skip_loopback_fallback;
        #[cfg(not(test))]
        let skip_loopback = true;

        if self.prefer_fallback_proxy() {
            if let Some(sys_client) = &fallback_proxy_client {
                tried_fallback_proxy = true;
                let proxy_target = ClientTarget {
                    client: sys_client,
                    via_proxy: true,
                    skip_loopback,
                    record_failures: true,
                    abort_if_proxy_preferred: false,
                };
                match self
                    .try_client_with_throttle_retries(&proxy_target, &urls, &req)
                    .await
                {
                    Ok(json) => return Ok(json),
                    Err(ClientPassFailure::NonRetriable(e)) => return Err(e),
                    Err(ClientPassFailure::Endpoints {
                        errors,
                        any_non_transport,
                        any_throttle,
                        ..
                    }) => {
                        // Do not deadlock in proxy branch on 451/403/418/InvalidPayload or transient errors:
                        // fall back to direct `primary_client` (.info mirrors) while preserving real proxy
                        // upstream errors if direct also fails.
                        preferred_proxy_failure = Some((errors, any_non_transport, any_throttle));
                    }
                }
            }
        }

        let primary_target = ClientTarget {
            client: &primary_client,
            via_proxy: primary_uses_proxy,
            skip_loopback: false,
            record_failures: preferred_proxy_failure.is_none(),
            abort_if_proxy_preferred: !tried_fallback_proxy
                && !primary_uses_proxy
                && fallback_proxy_client.is_some(),
        };
        let (primary_errors, primary_any_non_transport) = match self
            .try_client_with_throttle_retries(&primary_target, &urls, &req)
            .await
        {
            Ok(json) => {
                if preferred_proxy_failure.is_some() {
                    self.set_prefer_fallback_proxy(false);
                }
                return Ok(json);
            }
            Err(ClientPassFailure::NonRetriable(e)) => return Err(e),
            Err(ClientPassFailure::Endpoints {
                errors,
                any_non_transport,
                ..
            }) => (errors, any_non_transport),
        };

        let mut fallback_transport_errors: Option<Vec<String>> = None;
        if !tried_fallback_proxy {
            if let Some(sys_client) = &fallback_proxy_client {
                let proxy_target = ClientTarget {
                    client: sys_client,
                    via_proxy: true,
                    skip_loopback,
                    record_failures: true,
                    abort_if_proxy_preferred: false,
                };
                match self
                    .try_client_with_throttle_retries(&proxy_target, &urls, &req)
                    .await
                {
                    Ok(json) => {
                        self.set_prefer_fallback_proxy(true);
                        return Ok(json);
                    }
                    Err(ClientPassFailure::NonRetriable(e)) => return Err(e),
                    Err(ClientPassFailure::Endpoints {
                        errors: sys_errors,
                        any_non_transport,
                        ..
                    }) => {
                        if any_non_transport {
                            self.set_prefer_fallback_proxy(true);
                            return Err(BinanceNetError::AllEndpointsFailed(
                                sys_errors.join("; "),
                            ));
                        }
                        fallback_transport_errors = Some(sys_errors);
                    }
                }
            }
        }

        if let Some((proxy_errors, proxy_non_transport, proxy_throttle)) = preferred_proxy_failure {
            if proxy_non_transport && !proxy_throttle {
                self.set_prefer_fallback_proxy(false);
            }
            let mut combined = proxy_errors;
            if primary_any_non_transport {
                combined.extend(primary_errors);
            }
            return Err(BinanceNetError::AllEndpointsFailed(combined.join("; ")));
        }

        let mut all_errors = primary_errors;
        if let Some(sys_errors) = fallback_transport_errors {
            all_errors.extend(sys_errors);
        } else if fallback_proxy_client.is_none() {
            if let Some(reason) = self.snapshot_fallback_fault_reason() {
                all_errors.push(reason);
            }
        }
        Err(BinanceNetError::AllEndpointsFailed(all_errors.join("; ")))
    }

    async fn record_outcome(
        &self,
        base_url: &str,
        latency_ms: Option<u64>,
        healthy: bool,
        via_proxy: bool,
        last_error: Option<String>,
    ) {
        let seq = self.outcome_seq.fetch_add(1, Ordering::SeqCst) + 1;
        {
            let mut seq_guard = self
                .last_outcome_seqs
                .write()
                .unwrap_or_else(|p| p.into_inner());
            seq_guard.insert(base_url.to_string(), seq);
        }
        {
            let mut dem = self.demoted_at.write().unwrap_or_else(|p| p.into_inner());
            if healthy {
                dem.remove(base_url);
            } else {
                dem.insert(base_url.to_string(), Instant::now());
            }
        }
        let mut guard = self.state.write().await;
        if let Some(entry) = guard.iter_mut().find(|e| e.base_url == base_url) {
            entry.latency_ms = latency_ms;
            entry.healthy = healthy;
            entry.via_proxy = via_proxy;
            entry.last_error = last_error;
        }
        sort_health_entries(&mut guard);
    }

    pub async fn snapshot_health(&self) -> Vec<EndpointHealth> {
        self.state.read().await.clone()
    }

    fn detect_safe_raster_image_mime(
        content_type_header: Option<&str>,
        bytes: &[u8],
    ) -> Result<&'static str, BinanceNetError> {
        if let Some(ct_raw) = content_type_header {
            let ct = ct_raw
                .split(';')
                .next()
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default();
            if !ct.is_empty()
                && ct != "application/octet-stream"
                && ct != "binary/octet-stream"
                && !matches!(
                    ct.as_str(),
                    "image/png"
                        | "image/jpeg"
                        | "image/jpg"
                        | "image/gif"
                        | "image/webp"
                        | "image/avif"
                )
            {
                return Err(BinanceNetError::InvalidPayload(format!(
                    "拒绝非安全栅格图片 MIME 类型: {ct}"
                )));
            }
        }
        if bytes.len() >= 8 && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
            return Ok("image/png");
        }
        if bytes.len() >= 3 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            return Ok("image/jpeg");
        }
        if bytes.len() >= 6 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
            return Ok("image/gif");
        }
        if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            return Ok("image/webp");
        }
        if bytes.len() >= 12
            && &bytes[4..8] == b"ftyp"
            && (&bytes[8..12] == b"avif" || &bytes[8..12] == b"avis")
        {
            return Ok("image/avif");
        }
        Err(BinanceNetError::InvalidPayload(
            "不支持的图片格式或图片签名校验失败".into(),
        ))
    }

    async fn fetch_media_with_single_client<V>(
        client: &reqwest::Client,
        start_url: &str,
        max_bytes: usize,
        validate_redirect: &V,
    ) -> Result<(String, Vec<u8>), (BinanceNetError, bool)>
    where
        V: Fn(&str) -> Option<String>,
    {
        let mut current_url = start_url.to_string();
        for hop in 0..=2u8 {
            let mut resp = client
                .get(&current_url)
                .header(reqwest::header::ACCEPT, "image/avif,image/webp,image/png,image/jpeg,image/gif,*/*;q=0.8")
                .send()
                .await
                .map_err(|e| (BinanceNetError::Transport(summarize_reqwest_error(e)), true))?;

            let status = resp.status();
            let code = status.as_u16();
            if matches!(code, 301 | 302 | 303 | 307 | 308) {
                if hop == 2 {
                    return Err((
                        BinanceNetError::Transport("图片重定向次数过多".into()),
                        false,
                    ));
                }
                let Some(loc) = resp.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()) else {
                    return Err((
                        BinanceNetError::Transport("图片重定向缺少 Location 头".into()),
                        false,
                    ));
                };
                let resolved_loc = url::Url::parse(&current_url)
                    .and_then(|base| base.join(loc.trim()))
                    .map(|u| u.to_string())
                    .unwrap_or_default();
                let Some(safe_next) = validate_redirect(&resolved_loc) else {
                    return Err((
                        BinanceNetError::InvalidPayload(
                            "图片重定向目标不在受信任媒体域名白名单中".into(),
                        ),
                        false,
                    ));
                };
                current_url = safe_next;
                continue;
            }

            if !status.is_success() {
                let retriable = matches!(code, 403 | 451 | 502 | 503 | 504);
                return Err((
                    BinanceNetError::Transport(format!("图片请求返回 HTTP {code}")),
                    retriable,
                ));
            }

            if let Some(content_len) = resp.content_length() {
                if content_len as usize > max_bytes {
                    return Err((
                        BinanceNetError::InvalidPayload(format!(
                            "图片体积超过上限（最大 {} MB）",
                            max_bytes / (1024 * 1024)
                        )),
                        false,
                    ));
                }
            }

            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);

            let mut bytes = Vec::with_capacity(
                resp.content_length()
                    .map(|n| (n as usize).min(max_bytes))
                    .unwrap_or(16 * 1024),
            );
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| (BinanceNetError::Transport(summarize_reqwest_error(e)), true))?
            {
                if bytes.len().saturating_add(chunk.len()) > max_bytes {
                    return Err((
                        BinanceNetError::InvalidPayload(format!(
                            "图片体积超过上限（最大 {} MB）",
                            max_bytes / (1024 * 1024)
                        )),
                        false,
                    ));
                }
                bytes.extend_from_slice(&chunk);
            }

            let mime = Self::detect_safe_raster_image_mime(content_type.as_deref(), &bytes)
                .map_err(|e| (e, false))?;
            return Ok((mime.to_string(), bytes));
        }
        Err((
            BinanceNetError::Transport("图片请求失败".into()),
            false,
        ))
    }

    async fn fetch_trusted_media_bytes_inner<V>(
        &self,
        raw_url: &str,
        max_bytes: usize,
        validate_url: V,
    ) -> Result<(String, Vec<u8>), BinanceNetError>
    where
        V: Fn(&str) -> Option<String>,
    {
        let normalized_url = validate_url(raw_url).ok_or_else(|| {
            BinanceNetError::InvalidPayload(
                "图片地址不在受信任的币安官方媒体域名白名单中".into(),
            )
        })?;
        self.refresh_system_proxy_if_changed_async(self.proxy_check_interval)
            .await;
        let (primary_client, _primary_uses_proxy, fallback_proxy_client, proxy_fault_reason) =
            self.snapshot_clients();
        if let Some(reason) = proxy_fault_reason {
            return Err(BinanceNetError::Transport(reason));
        }

        #[cfg(test)]
        let skip_loopback = self.skip_loopback_fallback;
        #[cfg(not(test))]
        let skip_loopback = true;

        let active_fallback = fallback_proxy_client
            .as_ref()
            .filter(|_| !skip_loopback || !is_loopback_url(&normalized_url));

        if self.prefer_fallback_proxy() {
            if let Some(fb) = active_fallback {
                match Self::fetch_media_with_single_client(fb, &normalized_url, max_bytes, &validate_url).await {
                    Ok(ok) => return Ok(ok),
                    Err((fb_err, true)) => {
                        match Self::fetch_media_with_single_client(
                            &primary_client,
                            &normalized_url,
                            max_bytes,
                            &validate_url,
                        )
                        .await
                        {
                            Ok(ok) => {
                                self.set_prefer_fallback_proxy(false);
                                return Ok(ok);
                            }
                            Err(_) => return Err(fb_err),
                        }
                    }
                    Err((fb_err, false)) => return Err(fb_err),
                }
            }
        }

        match Self::fetch_media_with_single_client(
            &primary_client,
            &normalized_url,
            max_bytes,
            &validate_url,
        )
        .await
        {
            Ok(ok) => Ok(ok),
            Err((primary_err, true)) => {
                if let Some(fb) = active_fallback {
                    match Self::fetch_media_with_single_client(
                        fb,
                        &normalized_url,
                        max_bytes,
                        &validate_url,
                    )
                    .await
                    {
                        Ok(ok) => {
                            self.set_prefer_fallback_proxy(true);
                            return Ok(ok);
                        }
                        Err((fb_err, _)) => return Err(fb_err),
                    }
                }
                Err(primary_err)
            }
            Err((primary_err, false)) => Err(primary_err),
        }
    }

    /// Fetches a trusted Binance media image strictly through the pool's active proxy policy
    /// (`DirectFirstAuto`, `SystemProxy`, `CustomProxy`, or fail-closed isolation), enforcing
    /// MIME magic-byte validation and `max_bytes` upper bounds.
    pub async fn fetch_trusted_media_bytes(
        &self,
        raw_url: &str,
        max_bytes: usize,
    ) -> Result<(String, Vec<u8>), BinanceNetError> {
        self.fetch_trusted_media_bytes_inner(
            raw_url,
            max_bytes,
            bcm_core::sanitize_trusted_media_url,
        )
        .await
    }

    #[cfg(test)]
    pub(crate) async fn fetch_trusted_media_bytes_for_test<V>(
        &self,
        raw_url: &str,
        max_bytes: usize,
        validate_url: V,
    ) -> Result<(String, Vec<u8>), BinanceNetError>
    where
        V: Fn(&str) -> Option<String>,
    {
        self.fetch_trusted_media_bytes_inner(raw_url, max_bytes, validate_url)
            .await
    }
}

#[cfg(test)]
mod proxy_client_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn test_proxy_http_clients_routes_custom_proxy_and_direct_first_fallback() {
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let hits_bg = proxy_hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                let h = hits_bg.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let body = r#"{"ok":true}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let dead_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind dead");
        let dead_addr = dead_listener.local_addr().expect("dead addr");
        drop(dead_listener);
        let dead_url = format!("http://{dead_addr}/ping");

        // 1) CustomProxy routes HTTP request through proxy_addr
        let custom = ProxyHttpClients::build_with_sys_sig(
            &ProxyMode::CustomProxy {
                url: format!("http://{proxy_addr}"),
            },
            None,
            Duration::from_secs(3),
            None,
            true,
        )
        .expect("custom clients");
        let resp = custom
            .send_request_with_fallback(&dead_url, |c| c.get(&dead_url))
            .await
            .expect("custom proxy request succeeds");
        assert!(resp.status().is_success());
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 1);

        // 2) DirectFirstAuto tries direct (fails on dead_addr) then falls back to system proxy
        let direct_fallback = ProxyHttpClients::build_with_sys_sig(
            &ProxyMode::DirectFirstAuto,
            Some(format!("http://{proxy_addr}")),
            Duration::from_secs(3),
            None,
            true,
        )
        .expect("direct+fallback clients");
        let resp2 = direct_fallback
            .send_request_with_fallback(&dead_url, |c| c.get(&dead_url))
            .await
            .expect("direct_first fallback succeeds");
        assert!(resp2.status().is_success());
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 2);

        let body = direct_fallback
            .get_text_with_fallback(&dead_url)
            .await
            .expect("get_text_with_fallback must fall back on dead direct endpoint");
        assert!(body.contains("ok"));
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn test_send_request_with_fallback_falls_back_on_get_451_403_but_not_post() {
        let primary_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind primary");
        let primary_addr = primary_listener.local_addr().expect("primary addr");
        let primary_hits = Arc::new(AtomicUsize::new(0));
        let p_hits = primary_hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = primary_listener.accept().await {
                let h = p_hits.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let resp = "HTTP/1.1 451 Unavailable For Legal Reasons\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let fb_hits = proxy_hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                let h = fb_hits.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let body = r#"{"ok":true}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let clients = ProxyHttpClients::build_with_sys_sig(
            &ProxyMode::DirectFirstAuto,
            Some(format!("http://{proxy_addr}")),
            Duration::from_secs(3),
            None,
            true,
        )
        .expect("clients");

        let url = format!("http://{primary_addr}/test");
        let post_clients = ProxyHttpClients::build_with_sys_sig(
            &ProxyMode::DirectFirstAuto,
            Some(format!("http://{proxy_addr}")),
            Duration::from_secs(3),
            None,
            true,
        )
        .expect("post clients");
        let post_resp = post_clients
            .send_request_with_fallback(&url, |c| c.post(&url).body("{}"))
            .await
            .expect("POST 451 should not double-send");
        assert_eq!(post_resp.status().as_u16(), 451);
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 0);

        let get_resp = clients
            .send_request_with_fallback(&url, |c| c.get(&url))
            .await
            .expect("GET 451 should fall back to proxy");
        assert_eq!(get_resp.status().as_u16(), 200);
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 1);
        assert!(clients.prefer_fallback_active());
    }

    #[tokio::test]
    async fn test_probe_all_respects_429_gate_and_preserves_prefer_fallback_on_proxy_418_429() {
        let direct_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind direct");
        let direct_addr = direct_listener.local_addr().expect("direct addr");
        let direct_hits = Arc::new(AtomicUsize::new(0));
        let d_hits = direct_hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = direct_listener.accept().await {
                let h = d_hits.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let resp = "HTTP/1.1 451 Unavailable For Legal Reasons\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let p_hits = proxy_hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                let h = p_hits.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let resp = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 5\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let mut pool = EndpointPool::new_with_fallback_proxy_for_test(
            vec![format!("http://{direct_addr}")],
            &format!("http://{proxy_addr}"),
            true,
            Duration::from_secs(2),
        )
        .expect("pool");
        pool.allow_loopback_fallback_for_test();

        let _ = pool.probe_all("/fapi/v1/time").await;
        assert!(
            pool.prefers_fallback_proxy(),
            "transient proxy 429 when direct is blocked must preserve prefer_fallback_proxy"
        );
        let hits_after_first_probe = proxy_hits.load(Ordering::SeqCst);
        assert_eq!(hits_after_first_probe, 1);

        // Second probe while 429 gate is active must NOT hit proxy again
        let _ = pool.probe_all("/fapi/v1/time").await;
        assert_eq!(
            proxy_hits.load(Ordering::SeqCst),
            hits_after_first_probe,
            "probe_all must respect active 429 rate_limit_until gate"
        );
    }

    #[test]
    fn test_shared_proxy_http_client_reuses_pool_until_proxy_mode_changes() {
        let shared = SharedProxyHttpClient::new();
        let a = shared
            .get_or_build(
                &ProxyMode::CustomProxy {
                    url: "http://127.0.0.1:17890".into(),
                },
                Duration::from_secs(5),
                None,
            )
            .expect("build a");
        let b = shared
            .get_or_build(
                &ProxyMode::CustomProxy {
                    url: "http://127.0.0.1:17890".into(),
                },
                Duration::from_secs(5),
                None,
            )
            .expect("reuse a");
        assert_eq!(a.proxy_mode(), b.proxy_mode());

        let c = shared
            .get_or_build(
                &ProxyMode::CustomProxy {
                    url: "http://127.0.0.1:17891".into(),
                },
                Duration::from_secs(5),
                None,
            )
            .expect("rebuild c");
        assert_ne!(a.proxy_mode(), c.proxy_mode());

        // Alternating timeouts (e.g. 3s vs 6s) must stay cached in separate buckets without eviction
        let _ = shared
            .get_or_build(
                &ProxyMode::CustomProxy {
                    url: "http://127.0.0.1:17891".into(),
                },
                Duration::from_secs(3),
                None,
            )
            .expect("build 3s");
        let _ = shared
            .get_or_build(
                &ProxyMode::CustomProxy {
                    url: "http://127.0.0.1:17891".into(),
                },
                Duration::from_secs(6),
                None,
            )
            .expect("build 6s");
        let builds_after_both = shared.build_count.load(Ordering::SeqCst);
        for _ in 0..4 {
            let _ = shared
                .get_or_build(
                    &ProxyMode::CustomProxy {
                        url: "http://127.0.0.1:17891".into(),
                    },
                    Duration::from_secs(3),
                    None,
                )
                .expect("reuse 3s");
            let _ = shared
                .get_or_build(
                    &ProxyMode::CustomProxy {
                        url: "http://127.0.0.1:17891".into(),
                    },
                    Duration::from_secs(6),
                    None,
                )
                .expect("reuse 6s");
        }
        assert_eq!(
            shared.build_count.load(Ordering::SeqCst),
            builds_after_both,
            "alternating 3s and 6s timeouts must not evict each other"
        );
    }

    #[tokio::test]
    async fn test_fail_closed_custom_proxy_pool_blocks_direct_requests_and_validates_schemes() {
        use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
        use tokio::io::AsyncWriteExt;

        assert!(validate_custom_proxy_url("SOCKS5H://alice:pw@127.0.0.1:1080").is_ok());
        assert!(validate_custom_proxy_url("socks://127.0.0.1:1080").is_err());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let direct_hit = Arc::new(AtomicBool::new(false));
        let hit_flag = direct_hit.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                hit_flag.store(true, AtomicOrdering::SeqCst);
                let _ = sock
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                    .await;
            }
        });

        let pool = EndpointPool::new_fail_closed_custom_proxy_with_cooldowns(
            vec![format!("http://{addr}")],
            Duration::from_secs(2),
            EgressCooldownRegistry::new(),
        )
        .expect("fail-closed pool");
        assert!(matches!(pool.proxy_mode(), ProxyMode::CustomProxy { .. }));
        let res = pool.get_json("/fapi/v1/time").await;
        assert!(res.is_err(), "fail-closed pool must fail request: {res:?}");
        assert!(
            !direct_hit.load(AtomicOrdering::SeqCst),
            "fail-closed pool must never bypass directly to target server"
        );
        srv.abort();
    }

    #[tokio::test]
    async fn test_http_clients_disable_redirects_to_prevent_header_and_ssrf_leaks() {
        use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let target_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind target");
        let target_addr = target_listener.local_addr().expect("target addr");
        let target_hit = Arc::new(AtomicBool::new(false));
        let target_hit_flag = target_hit.clone();
        let target_srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = target_listener.accept().await {
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                target_hit_flag.store(true, AtomicOrdering::SeqCst);
                let _ = sock
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                    .await;
                let _ = sock.shutdown().await;
            }
        });

        let redir_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind redirector");
        let redir_addr = redir_listener.local_addr().expect("redir addr");
        let redir_srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = redir_listener.accept().await {
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{target_addr}/leak\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });

        let clients = ProxyHttpClients::build_with_sys_sig(
            &ProxyMode::DirectFirstAuto,
            None,
            Duration::from_secs(2),
            None,
            false,
        )
        .expect("clients");
        let resp = clients
            .primary
            .get(format!("http://{redir_addr}/start"))
            .send()
            .await
            .expect("302 response should return directly without following");
        assert_eq!(resp.status().as_u16(), 302);
        assert!(
            !target_hit.load(AtomicOrdering::SeqCst),
            "ProxyHttpClients must not follow HTTP redirects"
        );

        let pool = EndpointPool::new(
            vec![format!("http://{redir_addr}")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(2),
        )
        .expect("pool");
        let pool_res = pool.get_json("/start").await;
        assert!(pool_res.is_err(), "EndpointPool 302 must fail without following");
        assert!(
            !target_hit.load(AtomicOrdering::SeqCst),
            "EndpointPool must not follow HTTP redirects"
        );

        target_srv.abort();
        redir_srv.abort();
    }

    #[tokio::test]
    async fn test_proxy_http_clients_sticky_fallback_and_connect_only_non_idempotent() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let proxy_hits_c = proxy_hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                proxy_hits_c.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let _ = s
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                    .await;
            }
        });

        let slow_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind slow");
        let slow_addr = slow_listener.local_addr().expect("slow addr");
        let slow_hits = Arc::new(AtomicUsize::new(0));
        let slow_hits_c = slow_hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = slow_listener.accept().await {
                slow_hits_c.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    let _ = s
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                        .await;
                });
            }
        });

        let slow_clients = ProxyHttpClients::build_with_sys_sig(
            &ProxyMode::DirectFirstAuto,
            Some(format!("http://{proxy_addr}")),
            Duration::from_millis(160),
            None,
            true,
        )
        .expect("slow clients");

        // 1) Read timeout on non-idempotent POST must NOT trigger fallback
        let slow_url = format!("http://{slow_addr}/order");
        let err = slow_clients
            .send_non_idempotent_with_connect_fallback(&slow_url, |c| c.post(&slow_url).body("x=1"))
            .await;
        assert!(err.is_err(), "read timeout must error");
        assert_eq!(slow_hits.load(Ordering::SeqCst), 1);
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 0);
        assert!(!slow_clients.prefer_fallback_active());

        // 2) Connect failure on dead port DOES fall back to proxy and flips prefer_fallback sticky.
        // Use a >=3s timeout because Windows loopback RST on unbound ports arrives in ~1-1.5s.
        let connect_clients = ProxyHttpClients::build_with_sys_sig(
            &ProxyMode::DirectFirstAuto,
            Some(format!("http://{proxy_addr}")),
            Duration::from_secs(5),
            None,
            true,
        )
        .expect("connect clients");
        let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind dead");
        let dead_addr = dead_listener.local_addr().expect("dead addr");
        drop(dead_listener);
        let dead_url = format!("http://{dead_addr}/ping");

        let resp1 = connect_clients
            .send_non_idempotent_with_connect_fallback(&dead_url, |c| c.post(&dead_url).body("x=1"))
            .await
            .expect("connect failure must fall back to proxy");
        assert!(resp1.status().is_success());
        assert!(connect_clients.prefer_fallback_active());
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 1);

        // 3) Subsequent request with sticky prefer_fallback skips slow direct server and hits proxy directly
        let resp2 = connect_clients
            .send_request_with_fallback(&slow_url, |c| c.get(&slow_url))
            .await
            .expect("sticky fallback must bypass slow direct server");
        assert!(resp2.status().is_success());
        assert_eq!(slow_hits.load(Ordering::SeqCst), 1);
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 2);
    }
}

#[cfg(test)]
mod ua_tests {
    use super::{CLIENT_USER_AGENT, HTTP_BROWSER_USER_AGENT};

    #[test]
    fn user_agents_use_dynamic_package_version_and_bcm_terminal_brand() {
        let ver = env!("CARGO_PKG_VERSION");
        assert!(CLIENT_USER_AGENT.starts_with(&format!("BCM-Terminal/{ver} (")));
        assert!(HTTP_BROWSER_USER_AGENT.contains(&format!("BCM-Terminal/{ver}")));
        assert!(!HTTP_BROWSER_USER_AGENT.contains("BinanceCopyMonitor"));
        if cfg!(not(target_os = "windows")) {
            assert!(!HTTP_BROWSER_USER_AGENT.contains("Windows NT"));
        }
    }
}

#[cfg(test)]
mod cooldown_tests {
    use super::EgressCooldownRegistry;

    #[test]
    fn test_egress_cooldown_registry_evicts_expired_entries_on_set() {
        let reg = EgressCooldownRegistry::new();
        reg.set_cooldown("proxy:custom:http://127.0.0.1:9001", 0);
        std::thread::sleep(std::time::Duration::from_millis(2));
        reg.set_cooldown("proxy:custom:http://127.0.0.1:9002", 60);
        let guard = reg.entries.read().expect("read lock");
        assert_eq!(
            guard.len(),
            1,
            "expired cooldown entries must be purged when inserting new entries"
        );
        assert!(guard.contains_key("proxy:custom:http://127.0.0.1:9002"));
    }
}

#[cfg(test)]
mod macos_proxy_tests {
    use super::{
        build_client_with_options, is_trusted_github_release_redirect_url,
        parse_linux_gsettings_proxy_values, parse_macos_scutil_proxy_output,
        parse_windows_registry_proxy_routes, resolve_system_proxy_with_sources,
        should_bypass_proxy_url, EndpointPool, MacosScutilProxy, ProxyHttpClients, RedirectMode,
        ResolvedSystemProxy, WindowsRegistryProxy,
    };
    use bcm_core::ProxyMode;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn test_parse_macos_scutil_proxy_output_extracts_enabled_protocols_and_exceptions() {
        let sample = r#"
<dictionary> {
  ExceptionsList : <array> {
    0 : 127.0.0.1
    1 : localhost
    2 : *.local
    3 : 169.254/16
  }
  FTPPassive : 1
  HTTPEnable : 1
  HTTPPort : 7890
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 7891
  HTTPSProxy : 127.0.0.1
  ProxyAutoConfigEnable : 0
  SOCKSEnable : 1
  SOCKSPort : 7892
  SOCKSProxy : 127.0.0.1
}
"#;
        let parsed = parse_macos_scutil_proxy_output(sample).expect("enabled proxy should parse");
        assert_eq!(
            parsed,
            MacosScutilProxy {
                https: Some(("127.0.0.1".into(), 7891)),
                http: Some(("127.0.0.1".into(), 7890)),
                socks: Some(("127.0.0.1".into(), 7892)),
                pac_url: None,
                exceptions: vec![
                    "127.0.0.1".into(),
                    "localhost".into(),
                    "*.local".into(),
                    "169.254/16".into(),
                ],
            }
        );
        assert_eq!(
            parsed.signature().as_deref(),
            Some("https=127.0.0.1:7891|http=127.0.0.1:7890|socks=127.0.0.1:7892")
        );

        let disabled = r#"
<dictionary> {
  ExceptionsList : <array> {
    0 : *.local
  }
  FTPPassive : 1
  HTTPEnable : 0
  HTTPPort : 7890
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 0
  HTTPSPort : 7890
  HTTPSProxy : 127.0.0.1
  ProxyAutoConfigEnable : 0
  SOCKSEnable : 0
}
"#;
        assert!(parse_macos_scutil_proxy_output(disabled).is_none());

        let bad_host = r#"
<dictionary> {
  HTTPEnable : 1
  HTTPPort : 7890
  HTTPProxy : http://127.0.0.1
}
"#;
        assert!(parse_macos_scutil_proxy_output(bad_host).is_none());
    }

    #[test]
    fn test_windows_multiproto_macos_socks_linux_gsettings_and_bypass_normalization() {
        // 1) Windows multi-protocol ProxyServer + ProxyOverride
        let (https_p, http_p, all_p) = parse_windows_registry_proxy_routes(
            "http=127.0.0.1:7890;https=127.0.0.1:7891;socks=127.0.0.1:1080",
        )
        .expect("win multiproto");
        assert_eq!(https_p.as_deref(), Some("http://127.0.0.1:7891"));
        assert_eq!(http_p.as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(all_p.as_deref(), Some("socks5h://127.0.0.1:1080"));

        let win_resolved = resolve_system_proxy_with_sources(
            |_| None,
            || {
                Some(WindowsRegistryProxy {
                    enabled: true,
                    server: Some("http=127.0.0.1:7890;https=127.0.0.1:7891;socks=127.0.0.1:1080".into()),
                    proxy_override: Some("localhost;127.*;*.local;<local>".into()),
                    auto_config_url: None,
                })
            },
            || None,
            || None,
        );
        assert!(win_resolved.has_static_proxy());
        assert!(!win_resolved.is_pac_only());
        assert!(win_resolved.should_bypass_url("https://localhost/fapi/v1/time"));
        assert!(win_resolved.should_bypass_url("http://127.0.0.1:8080/ping"));
        assert!(win_resolved.should_bypass_url("https://dev.local/api"));
        assert!(win_resolved.should_bypass_url("http://intranet/health"));
        assert!(!win_resolved.should_bypass_url("https://fapi.binance.com/fapi/v1/time"));
        let csv = win_resolved.normalized_no_proxy_csv().expect("no_proxy csv");
        assert!(csv.contains("127.0.0.0/8"));
        assert!(csv.contains(".local"));

        // 2) macOS SOCKS-only scutil + ExceptionsList
        let mac_socks = parse_macos_scutil_proxy_output(
            "<dictionary> {\n  ExceptionsList : <array> {\n    0 : 169.254/16\n    1 : *.local\n  }\n  HTTPEnable : 0\n  HTTPSEnable : 0\n  SOCKSEnable : 1\n  SOCKSProxy : 127.0.0.1\n  SOCKSPort : 1080\n}",
        );
        let mac_resolved = resolve_system_proxy_with_sources(
            |k| (k == "NO_PROXY").then(|| "192.168.1.0/24".to_string()),
            || None,
            || mac_socks.clone(),
            || None,
        );
        assert!(mac_resolved.has_static_proxy());
        assert_eq!(mac_resolved.https_proxy, None);
        assert_eq!(mac_resolved.http_proxy, None);
        assert_eq!(mac_resolved.all_proxy.as_deref(), Some("socks5h://127.0.0.1:1080"));
        assert!(mac_resolved.should_bypass_url("http://169.254.169.254/latest"));
        assert!(mac_resolved.should_bypass_url("https://192.168.1.50/test"));
        assert!(!mac_resolved.should_bypass_url("https://fapi.binance.com/fapi/v1/time"));

        // 3) Linux gsettings manual + auto + none
        let lin_manual = parse_linux_gsettings_proxy_values(
            "'manual'",
            Some("'127.0.0.1'"),
            Some(7891),
            Some("'127.0.0.1'"),
            Some(7890),
            Some("'127.0.0.1'"),
            Some(1080),
            None,
            Some("['localhost', '127.0.0.0/8', '::1']"),
        )
        .expect("linux manual");
        assert_eq!(lin_manual.socks, Some(("127.0.0.1".into(), 1080)));
        assert_eq!(lin_manual.ignore_hosts, vec!["localhost", "127.0.0.0/8", "::1"]);

        let lin_pac = parse_linux_gsettings_proxy_values(
            "'auto'",
            None,
            None,
            None,
            None,
            None,
            None,
            Some("'http://127.0.0.1:7890/pac'"),
            None,
        )
        .expect("linux auto pac");
        assert_eq!(lin_pac.pac_url.as_deref(), Some("http://127.0.0.1:7890/pac"));
        assert!(parse_linux_gsettings_proxy_values("'none'", None, None, None, None, None, None, None, None).is_none());

        assert!(!should_bypass_proxy_url("https://notbinance.com/a", &["binance.com".into()]));
        assert!(should_bypass_proxy_url("https://fapi.binance.com/a", &["*.binance.com".into()]));
    }

    #[tokio::test]
    async fn test_macos_socks_only_and_windows_multiproto_reqwest_routing_and_bypass() {
        // 1) Mock SOCKS5 proxy server verifying reqwest routes via macOS SOCKS5-only SystemProxy
        let socks_hits = Arc::new(AtomicUsize::new(0));
        let socks_hits_srv = Arc::clone(&socks_hits);
        let socks_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind socks5");
        let socks_addr = socks_listener.local_addr().expect("socks addr");
        let socks_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = socks_listener.accept().await {
                socks_hits_srv.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 64];
                let _ = s.read(&mut buf).await;
                let _ = s.write_all(&[0x05, 0x00]).await;
                let _ = s.shutdown().await;
            }
        });

        let mac_socks = resolve_system_proxy_with_sources(
            |_| None,
            || None,
            || {
                parse_macos_scutil_proxy_output(&format!(
                    "<dictionary> {{\n  ExceptionsList : <array> {{\n    0 : 127.0.0.1\n  }}\n  SOCKSEnable : 1\n  SOCKSProxy : 127.0.0.1\n  SOCKSPort : {}\n}}",
                    socks_addr.port()
                ))
            },
            || None,
        );
        let client_socks = build_client_with_options(
            Duration::from_secs(2),
            &ProxyMode::SystemProxy,
            false,
            None,
            Some(&mac_socks),
        )
        .expect("socks client");

        // Non-bypassed domain must hit SOCKS5 proxy
        let _ = client_socks.get("http://nonexistent.example.invalid/ping").send().await;
        assert!(
            socks_hits.load(Ordering::SeqCst) >= 1,
            "macOS SOCKS-only SystemProxy must route reqwest through SOCKS5 proxy"
        );

        // Bypassed loopback target (ExceptionsList: 127.0.0.1) must NOT hit SOCKS5 proxy
        let before_bypass = socks_hits.load(Ordering::SeqCst);
        let direct_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind direct");
        let direct_addr = direct_listener.local_addr().expect("direct addr");
        let direct_srv = tokio::spawn(async move {
            if let Ok((mut s, _)) = direct_listener.accept().await {
                let mut buf = [0u8; 512];
                let _ = s.read(&mut buf).await;
                let _ = s
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                    .await;
            }
        });
        let direct_resp = client_socks
            .get(format!("http://{direct_addr}/ok"))
            .send()
            .await
            .expect("bypassed 127.0.0.1 must connect direct");
        assert_eq!(direct_resp.status().as_u16(), 200);
        assert_eq!(
            socks_hits.load(Ordering::SeqCst),
            before_bypass,
            "bypassed host in ExceptionsList must not hit SOCKS5 proxy"
        );

        // 2) Mock HTTP proxy verifying Windows multi-protocol `http=...;https=...;socks=...` routes HTTP
        let http_proxy_hits = Arc::new(AtomicUsize::new(0));
        let http_hits_srv = Arc::clone(&http_proxy_hits);
        let http_proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind http proxy");
        let http_proxy_addr = http_proxy_listener.local_addr().expect("http proxy addr");
        let http_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = http_proxy_listener.accept().await {
                http_hits_srv.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf).await;
                let _ = s
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nproxied")
                    .await;
            }
        });

        let win_multi = resolve_system_proxy_with_sources(
            |_| None,
            || {
                Some(WindowsRegistryProxy {
                    enabled: true,
                    server: Some(format!(
                        "http=127.0.0.1:{};https=127.0.0.1:{};socks=127.0.0.1:{}",
                        http_proxy_addr.port(),
                        http_proxy_addr.port(),
                        socks_addr.port()
                    )),
                    proxy_override: Some("localhost;<local>".into()),
                    auto_config_url: None,
                })
            },
            || None,
            || None,
        );
        let client_win = build_client_with_options(
            Duration::from_secs(2),
            &ProxyMode::SystemProxy,
            false,
            None,
            Some(&win_multi),
        )
        .expect("win client");
        let resp_win = client_win
            .get("http://remote-check.example.invalid/ping")
            .send()
            .await
            .expect("win multiproto proxy should succeed");
        assert_eq!(resp_win.text().await.unwrap(), "proxied");
        assert_eq!(http_proxy_hits.load(Ordering::SeqCst), 1);

        socks_srv.abort();
        direct_srv.abort();
        http_srv.abort();
    }

    #[tokio::test]
    async fn test_pac_only_system_proxy_does_not_claim_via_proxy_and_warns_on_probe_failure() {
        let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind dead");
        let dead_addr = dead_listener.local_addr().expect("dead addr");
        drop(dead_listener);

        let pac_resolved = resolve_system_proxy_with_sources(
            |_| None,
            || None,
            || {
                parse_macos_scutil_proxy_output(
                    "<dictionary> {\n  ProxyAutoConfigEnable : 1\n  ProxyAutoConfigURLString : http://127.0.0.1:7890/pac\n}",
                )
            },
            || None,
        );
        assert!(pac_resolved.is_pac_only());
        assert!(!pac_resolved.has_static_proxy());

        let pool = EndpointPool::new_with_resolved_proxy_detector_for_test(
            vec![format!("http://{dead_addr}")],
            ProxyMode::SystemProxy,
            Duration::from_secs(2),
            Arc::new(move || pac_resolved.clone()),
        )
        .expect("pac-only pool");

        let health = pool.probe_all("/fapi/v1/time").await;
        assert_eq!(health.len(), 1);
        assert!(!health[0].healthy);
        assert!(
            !health[0].via_proxy,
            "PAC-only SystemProxy must never falsely report via_proxy=true"
        );
        let err = health[0].last_error.as_deref().unwrap_or("");
        assert!(
            err.contains("PAC"),
            "PAC-only probe failure must explain PAC limitation, got: {err}"
        );
    }

    #[tokio::test]
    async fn test_release_manifest_redirect_policy_allows_https_github_and_blocks_untrusted() {
        assert!(is_trusted_github_release_redirect_url(
            &"https://github.com/Aw999Lab/bcm-terminal/releases/download/v0.6.0/latest.json"
                .parse()
                .unwrap()
        ));
        assert!(is_trusted_github_release_redirect_url(
            &"https://objects.githubusercontent.com/github-production-release-asset/latest.json"
                .parse()
                .unwrap()
        ));
        assert!(!is_trusted_github_release_redirect_url(
            &"http://github.com/Aw999Lab/bcm-terminal/releases/download/v0.6.0/latest.json"
                .parse()
                .unwrap()
        ));
        assert!(!is_trusted_github_release_redirect_url(
            &"https://notgithub.com/latest.json".parse().unwrap()
        ));
        assert!(!is_trusted_github_release_redirect_url(
            &"https://github.com@evil.com/latest.json".parse().unwrap()
        ));

        let target_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind target");
        let target_addr = target_listener.local_addr().expect("target addr");
        let target_hits = Arc::new(AtomicUsize::new(0));
        let target_hits_srv = Arc::clone(&target_hits);
        let target_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = target_listener.accept().await {
                target_hits_srv.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf).await;
                let body = r#"{"version":"0.6.2"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let redir_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind redir");
        let redir_addr = redir_listener.local_addr().expect("redir addr");
        let redir_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = redir_listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{target_addr}/latest.json\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        // 1) Strict production release manifest client MUST reject non-HTTPS/non-GitHub redirect target
        let strict_clients = ProxyHttpClients::build_for_release_manifest(
            &ProxyMode::DirectFirstAuto,
            Duration::from_secs(3),
            None,
        )
        .expect("strict release clients");
        let strict_err = strict_clients
            .get_text_with_fallback(&format!("http://{redir_addr}/latest.json"))
            .await
            .expect_err("strict release client must reject redirect to http://127.0.0.1");
        assert_eq!(
            target_hits.load(Ordering::SeqCst),
            0,
            "strict release client must never follow redirect to untrusted target: {strict_err}"
        );

        // 2) Loopback-enabled test redirect policy follows 302 -> 200 cleanly
        let test_clients = ProxyHttpClients::build_with_resolved(
            &ProxyMode::DirectFirstAuto,
            None,
            None,
            Duration::from_secs(3),
            None,
            false,
            RedirectMode::TrustedGithubOrLoopbackTest,
        )
        .expect("test redirect clients");
        let body = test_clients
            .get_text_with_fallback(&format!("http://{redir_addr}/latest.json"))
            .await
            .expect("trusted redirect must follow 302 -> 200");
        assert!(body.contains("0.6.2"));
        assert_eq!(target_hits.load(Ordering::SeqCst), 1);

        target_srv.abort();
        redir_srv.abort();
    }

    #[tokio::test]
    async fn test_proxy_http_clients_system_proxy_without_sig_preserves_native_proxy_lookup() {
        // When explicit_proxy_url=false and sys_sig=None (e.g. OS native SCDynamicStore path),
        // ProxyHttpClients must NOT call `.no_proxy()`, so OS/env proxies are still honored.
        let clients = ProxyHttpClients::build_with_sys_sig(
            &ProxyMode::SystemProxy,
            None,
            Duration::from_secs(2),
            None,
            false,
        )
        .expect("SystemProxy clients");
        assert!(clients.fallback.is_none());
    }

    #[tokio::test]
    async fn test_issue_573_direct_first_auto_falls_back_to_direct_when_preferred_proxy_returns_451_418_or_html() {
        let direct_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind direct");
        let direct_addr = direct_listener.local_addr().expect("direct addr");
        let direct_hits = Arc::new(AtomicUsize::new(0));
        let d_hits = direct_hits.clone();
        let direct_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = direct_listener.accept().await {
                let h = d_hits.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let body = r#"{"serverTime":1700000000000}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let proxy_mode_code = Arc::new(AtomicUsize::new(451));
        let mode_c = proxy_mode_code.clone();
        let proxy_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                let code = mode_c.load(Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let resp = match code {
                        451 => "HTTP/1.1 451 Unavailable For Legal Reasons\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                        418 => "HTTP/1.1 418 I'm a teapot\r\nRetry-After: 30\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string(),
                        _ => "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 19\r\nConnection: close\r\n\r\n<html>portal</html>".to_string(),
                    };
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let mut pool = EndpointPool::new_with_fallback_proxy_for_test(
            vec![format!("http://{direct_addr}")],
            &format!("http://{proxy_addr}"),
            true,
            Duration::from_secs(2),
        )
        .expect("pool");
        pool.allow_loopback_fallback_for_test();

        // 1) Proxy returns 451 -> must fall back to direct and reset prefer_fallback_proxy
        let ok1 = pool
            .get_json("/fapi/v1/time")
            .await
            .expect("must fall back to direct when proxy returns 451");
        assert_eq!(ok1["serverTime"], 1700000000000i64);
        assert!(!pool.prefers_fallback_proxy());

        // 2) Proxy returns HTML portal (InvalidPayload) -> must fall back to direct and reset
        pool.set_prefer_fallback_proxy_for_test(true);
        proxy_mode_code.store(200, Ordering::SeqCst);
        let ok2 = pool
            .get_json("/fapi/v1/time")
            .await
            .expect("must fall back to direct when proxy returns portal HTML");
        assert_eq!(ok2["serverTime"], 1700000000000i64);
        assert!(!pool.prefers_fallback_proxy());

        // 3) Proxy returns 418 (and triggers 418 cooldown) -> must fall back to direct both on 418 and cooldown skip
        pool.set_prefer_fallback_proxy_for_test(true);
        proxy_mode_code.store(418, Ordering::SeqCst);
        let ok3 = pool
            .get_json("/fapi/v1/time")
            .await
            .expect("must fall back to direct on proxy 418");
        assert_eq!(ok3["serverTime"], 1700000000000i64);
        assert!(!pool.prefers_fallback_proxy());

        pool.set_prefer_fallback_proxy_for_test(true);
        let ok4 = pool
            .get_json("/fapi/v1/time")
            .await
            .expect("must fall back to direct during proxy 418 cooldown");
        assert_eq!(ok4["serverTime"], 1700000000000i64);
        assert!(!pool.prefers_fallback_proxy());

        direct_srv.abort();
        proxy_srv.abort();
    }

    #[tokio::test]
    async fn test_issue_573_refresh_system_proxy_invalid_os_config_enters_fail_closed() {
        let direct_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind direct");
        let direct_addr = direct_listener.local_addr().expect("direct addr");
        let direct_hits = Arc::new(AtomicUsize::new(0));
        let d_hits = direct_hits.clone();
        let direct_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = direct_listener.accept().await {
                d_hits.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf).await;
                let _ = s
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                    .await;
            }
        });

        let invalid_state = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let inv_flag = invalid_state.clone();
        let pool = EndpointPool::new_with_resolved_proxy_detector_for_test(
            vec![format!("http://{direct_addr}")],
            ProxyMode::SystemProxy,
            Duration::from_secs(2),
            Arc::new(move || {
                if inv_flag.load(Ordering::SeqCst) {
                    ResolvedSystemProxy {
                        invalid_error: Some("无效系统代理端口".into()),
                        signature: Some("invalid=bad_port".into()),
                        ..ResolvedSystemProxy::default()
                    }
                } else {
                    ResolvedSystemProxy::default()
                }
            }),
        )
        .expect("initial SystemProxy pool");

        // Initially no OS proxy configured -> works
        pool.get_json("/fapi/v1/time").await.expect("initial ok");
        assert_eq!(direct_hits.load(Ordering::SeqCst), 1);

        // OS proxy changes to invalid configuration -> refresh must return true AND fail-closed
        invalid_state.store(true, Ordering::SeqCst);
        assert!(
            pool.refresh_system_proxy_if_changed(),
            "transition to invalid OS proxy must refresh pool into fail-closed state"
        );
        let err = pool
            .get_json("/fapi/v1/time")
            .await
            .expect_err("invalid OS proxy in SystemProxy mode must fail closed");
        assert_eq!(
            direct_hits.load(Ordering::SeqCst),
            1,
            "fail-closed SystemProxy must never hit direct endpoint, err={err}"
        );

        // Fix OS proxy -> recovers cleanly
        invalid_state.store(false, Ordering::SeqCst);
        assert!(pool.refresh_system_proxy_if_changed());
        pool.get_json("/fapi/v1/time")
            .await
            .expect("recovered OS proxy must succeed");
        assert_eq!(direct_hits.load(Ordering::SeqCst), 2);

        direct_srv.abort();
    }

    #[tokio::test]
    async fn test_issue_573_proxy_http_clients_get_text_sticky_and_502_503_504_fallback() {
        let primary_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind primary");
        let primary_addr = primary_listener.local_addr().expect("primary addr");
        let primary_hits = Arc::new(AtomicUsize::new(0));
        let p_hits = primary_hits.clone();
        let primary_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = primary_listener.accept().await {
                p_hits.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf).await;
                let _ = s
                    .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
            }
        });

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let fb_hits = proxy_hits.clone();
        let proxy_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                fb_hits.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let body = r#"{"version":"0.9.9"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let clients = ProxyHttpClients::build_with_sys_sig(
            &ProxyMode::DirectFirstAuto,
            Some(format!("http://{proxy_addr}")),
            Duration::from_secs(2),
            None,
            true,
        )
        .expect("clients");

        // 1) send_request_with_fallback falls back on GET 503
        let url = format!("http://{primary_addr}/latest.json");
        let resp = clients
            .send_request_with_fallback(&url, |c| c.get(&url))
            .await
            .expect("GET 503 must fall back to proxy");
        assert_eq!(resp.status().as_u16(), 200);
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 1);

        // 2) get_text_with_fallback falls back AND flips prefer_fallback sticky so 2nd call skips primary
        let text1 = clients
            .get_text_with_fallback(&url)
            .await
            .expect("get_text_with_fallback must fall back");
        assert!(text1.contains("0.9.9"));
        assert!(
            clients.prefer_fallback_active(),
            "get_text_with_fallback fallback success must activate prefer_fallback"
        );
        let p_before = primary_hits.load(Ordering::SeqCst);
        let text2 = clients
            .get_text_with_fallback(&url)
            .await
            .expect("second get_text_with_fallback must use sticky proxy");
        assert!(text2.contains("0.9.9"));
        assert_eq!(
            primary_hits.load(Ordering::SeqCst),
            p_before,
            "second get_text_with_fallback must skip failing primary when prefer_fallback is active"
        );

        primary_srv.abort();
        proxy_srv.abort();
    }

    #[tokio::test]
    async fn test_issue_573_demoted_endpoint_recovers_after_ttl_and_shared_client_throttles_probe() {
        let primary_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind primary");
        let primary_addr = primary_listener.local_addr().expect("primary addr");
        let primary_fail = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let p_fail = primary_fail.clone();
        let primary_hits = Arc::new(AtomicUsize::new(0));
        let p_hits = primary_hits.clone();
        let primary_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = primary_listener.accept().await {
                p_hits.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf).await;
                if p_fail.load(Ordering::SeqCst) {
                    let _ = s
                        .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                } else {
                    let body = r#"{"serverTime":1}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                }
            }
        });

        let backup_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind backup");
        let backup_addr = backup_listener.local_addr().expect("backup addr");
        let backup_hits = Arc::new(AtomicUsize::new(0));
        let b_hits = backup_hits.clone();
        let backup_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = backup_listener.accept().await {
                b_hits.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf).await;
                let body = r#"{"serverTime":2}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let mut pool = EndpointPool::new(
            vec![format!("http://{primary_addr}"), format!("http://{backup_addr}")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(2),
        )
        .expect("pool");
        pool.set_demotion_ttl_for_test(Duration::from_millis(60));

        // 1) Primary fails once -> falls back to backup and demotes primary
        let res1 = pool.get_json("/fapi/v1/time").await.expect("backup succeeds");
        assert_eq!(res1["serverTime"], 2);
        assert_eq!(primary_hits.load(Ordering::SeqCst), 1);
        assert_eq!(backup_hits.load(Ordering::SeqCst), 1);

        // 2) Immediate second call uses healthy backup without hitting demoted primary
        let res2 = pool.get_json("/fapi/v1/time").await.expect("backup used");
        assert_eq!(res2["serverTime"], 2);
        assert_eq!(primary_hits.load(Ordering::SeqCst), 1);
        assert_eq!(backup_hits.load(Ordering::SeqCst), 2);

        // 3) Primary recovers & TTL expires -> next request probes primary and promotes it back healthy
        primary_fail.store(false, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(80)).await;
        let res3 = pool.get_json("/fapi/v1/time").await.expect("primary recovers");
        assert_eq!(res3["serverTime"], 1);
        assert_eq!(primary_hits.load(Ordering::SeqCst), 2);
        let health = pool.snapshot_health().await;
        assert!(health.iter().all(|h| h.healthy));

        // 4) SharedProxyHttpClient::get_or_build_async throttles OS proxy probes within interval
        let shared = super::SharedProxyHttpClient::new();
        let _ = shared
            .get_or_build_async(&ProxyMode::DirectFirstAuto, Duration::from_secs(2), None)
            .await
            .expect("first build");
        let _ = shared
            .get_or_build_async(&ProxyMode::DirectFirstAuto, Duration::from_secs(2), None)
            .await
            .expect("second build");
        assert_eq!(
            shared.os_probe_count.load(Ordering::SeqCst),
            1,
            "SharedProxyHttpClient::get_or_build_async must throttle repeated OS proxy probes"
        );

        primary_srv.abort();
        backup_srv.abort();
    }

    #[tokio::test]
    async fn test_issue_628_fetch_trusted_media_bytes_respects_custom_proxy_fail_closed_and_mime_bounds() {
        use super::{BinanceNetError, EgressCooldownRegistry};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let tiny_png: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R',
        ];
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = proxy_hits.clone();
        let png_clone = tiny_png.clone();
        let proxy_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                hits_clone.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let (status, ct, body): (&str, &str, Vec<u8>) = if req.contains("/svg") {
                    ("200 OK", "image/svg+xml", b"<svg onload='alert(1)'/>".to_vec())
                } else if req.contains("/huge") {
                    ("200 OK", "image/png", vec![0x89; 2048])
                } else if req.contains("/bad-redirect") {
                    (
                        "302 Found\r\nLocation: https://evil.example/a.png",
                        "text/plain",
                        Vec::new(),
                    )
                } else {
                    ("200 OK", "image/png", png_clone.clone())
                };
                let hdr = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(hdr.as_bytes()).await;
                let _ = s.write_all(&body).await;
            }
        });

        let custom_pool = EndpointPool::new(
            vec!["https://bapi.binance.com".to_string()],
            ProxyMode::CustomProxy {
                url: format!("http://{proxy_addr}"),
            },
            Duration::from_secs(2),
        )
        .expect("custom proxy pool");

        // 1) Untrusted URLs are rejected before any network call
        let untrusted_err = custom_pool
            .fetch_trusted_media_bytes("https://evil.example/avatar.png", 1024 * 1024)
            .await
            .expect_err("untrusted host must fail");
        assert!(matches!(untrusted_err, BinanceNetError::InvalidPayload(_)));
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 0);

        // 2) Valid image routes strictly through CustomProxy and validates PNG magic
        let allow_test_http = |raw: &str| -> Option<String> {
            if raw.starts_with("http://public.bnbstatic.com/") {
                Some(raw.to_string())
            } else {
                bcm_core::sanitize_trusted_media_url(raw)
            }
        };
        let (mime, got_bytes) = custom_pool
            .fetch_trusted_media_bytes_for_test(
                "http://public.bnbstatic.com/avatar.png",
                1024,
                allow_test_http,
            )
            .await
            .expect("proxied png must succeed");
        assert_eq!(mime, "image/png");
        assert_eq!(got_bytes, tiny_png);
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 1);

        // 3) Rejects SVG and oversized responses and untrusted redirects
        let svg_err = custom_pool
            .fetch_trusted_media_bytes_for_test(
                "http://public.bnbstatic.com/svg",
                1024,
                allow_test_http,
            )
            .await
            .expect_err("svg must be rejected");
        assert!(matches!(svg_err, BinanceNetError::InvalidPayload(_)));

        let huge_err = custom_pool
            .fetch_trusted_media_bytes_for_test(
                "http://public.bnbstatic.com/huge",
                512,
                allow_test_http,
            )
            .await
            .expect_err("oversized payload must be rejected");
        assert!(matches!(huge_err, BinanceNetError::InvalidPayload(_)));

        let redir_err = custom_pool
            .fetch_trusted_media_bytes_for_test(
                "http://public.bnbstatic.com/bad-redirect",
                1024,
                allow_test_http,
            )
            .await
            .expect_err("untrusted redirect must be rejected");
        assert!(matches!(redir_err, BinanceNetError::InvalidPayload(_)));

        // 4) Fail-Closed pool never falls back to direct egress even for reachable loopback server
        let direct_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind direct");
        let direct_addr = direct_listener.local_addr().expect("direct addr");
        let direct_hits = Arc::new(AtomicUsize::new(0));
        let d_hits = direct_hits.clone();
        let d_png = tiny_png.clone();
        let direct_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = direct_listener.accept().await {
                d_hits.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf).await;
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    d_png.len()
                );
                let _ = s.write_all(hdr.as_bytes()).await;
                let _ = s.write_all(&d_png).await;
            }
        });
        let fail_closed_pool = EndpointPool::new_fail_closed_custom_proxy_with_cooldowns(
            vec!["https://bapi.binance.com".to_string()],
            Duration::from_secs(2),
            EgressCooldownRegistry::new(),
        )
        .expect("fail-closed pool");
        let fc_url = format!("http://{direct_addr}/a.png");
        let fc_err = fail_closed_pool
            .fetch_trusted_media_bytes_for_test(&fc_url, 1024, |u| Some(u.to_string()))
            .await
            .expect_err("fail-closed pool must reject direct egress");
        assert!(matches!(fc_err, BinanceNetError::Transport(_)));
        assert_eq!(
            direct_hits.load(Ordering::SeqCst),
            0,
            "fail-closed pool must never touch direct server"
        );

        proxy_srv.abort();
        direct_srv.abort();
    }
}

#[cfg(test)]
mod response_limit_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn test_issue_640_oversized_http_response_rejected_without_unbounded_alloc() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    if req.contains("/chunked") {
                        let headers = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                        let _ = sock.write_all(headers.as_bytes()).await;
                        let chunk_payload = vec![b' '; 65536];
                        let chunk_hdr = format!("{:x}\r\n", chunk_payload.len());
                        for _ in 0..160 {
                            if sock.write_all(chunk_hdr.as_bytes()).await.is_err()
                                || sock.write_all(&chunk_payload).await.is_err()
                                || sock.write_all(b"\r\n").await.is_err()
                            {
                                break;
                            }
                        }
                        let _ = sock.write_all(b"0\r\n\r\n").await;
                    } else {
                        let headers = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 104857600\r\nConnection: close\r\n\r\n";
                        let _ = sock.write_all(headers.as_bytes()).await;
                    }
                });
            }
        });

        let pool = EndpointPool::new(
            vec![format!("http://{addr}")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(3),
        )
        .expect("pool");

        let err_cl = pool
            .get_json("/fapi/v1/time")
            .await
            .expect_err("100MB Content-Length response must be rejected");
        assert!(
            err_cl.to_string().contains("超出上限"),
            "expected Content-Length limit error, got: {err_cl}"
        );

        let err_chunked = pool
            .get_json("/chunked")
            .await
            .expect_err("chunked >8MB response must be rejected");
        assert!(
            err_chunked.to_string().contains("超出上限"),
            "expected streaming limit error, got: {err_chunked}"
        );
        srv.abort();
    }

    #[test]
    fn test_shared_http_tls_config_and_preconfigured_reqwest_builder() {
        let tls = shared_http_tls_config();
        assert_eq!(
            tls.alpn_protocols,
            vec![b"h2".to_vec(), b"http/1.1".to_vec()],
            "shared_http_tls_config must preserve h2 + http/1.1 ALPN"
        );
        let client = new_reqwest_client_builder()
            .no_proxy()
            .build()
            .expect("preconfigured rustls client must build cleanly");
        drop(client);

        let clients = ProxyHttpClients::build_for(
            &ProxyMode::DirectFirstAuto,
            Duration::from_secs(3),
            None,
        )
        .expect("ProxyHttpClients::build_for must succeed with preconfigured rustls");
        drop(clients);
    }

    #[cfg(unix)]
    #[test]
    fn test_run_command_with_timeout_kills_hanging_child_and_returns_none() {
        let mut fast = std::process::Command::new("sh");
        fast.args(["-c", "printf 'ok-stdout'"]);
        let out = run_command_with_timeout_err(fast, Duration::from_secs(2))
            .expect("sh must spawn")
            .expect("fast command must succeed");
        assert_eq!(out, b"ok-stdout");

        let mut slow = std::process::Command::new("sh");
        slow.args(["-c", "sleep 10"]);
        let started = Instant::now();
        let timed_out = run_command_with_timeout_err(slow, Duration::from_millis(120))
            .expect("sh must spawn");
        let elapsed = started.elapsed();
        assert!(timed_out.is_none(), "hanging subprocess must time out and return None");
        assert!(
            elapsed < Duration::from_secs(2),
            "timed out subprocess must not block for 10s (elapsed={elapsed:?})"
        );
    }

    #[tokio::test]
    async fn test_issue_627_send_request_with_fallback_451_updates_prefer_fallback() {
        use std::sync::atomic::AtomicUsize;
        let primary_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind primary");
        let primary_addr = primary_listener.local_addr().expect("primary addr");
        let primary_hits = Arc::new(AtomicUsize::new(0));
        let p_hits = primary_hits.clone();
        let p_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = primary_listener.accept().await {
                let h = p_hits.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let resp = "HTTP/1.1 451 Unavailable For Legal Reasons\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let fb_hits = proxy_hits.clone();
        let fb_srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                let h = fb_hits.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let body = r#"{"ok":true}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let clients = ProxyHttpClients::build_with_sys_sig(
            &ProxyMode::DirectFirstAuto,
            Some(format!("http://{proxy_addr}")),
            Duration::from_secs(3),
            None,
            true,
        )
        .expect("clients");

        let url = format!("http://{primary_addr}/test");
        let r1 = clients
            .send_request_with_fallback(&url, |c| c.get(&url))
            .await
            .expect("first GET 451 falls back");
        assert_eq!(r1.status().as_u16(), 200);
        assert!(
            clients.prefer_fallback_active(),
            "send_with_policy 451 fallback success must activate prefer_fallback"
        );
        let p_before = primary_hits.load(Ordering::SeqCst);
        let r2 = clients
            .send_request_with_fallback(&url, |c| c.get(&url))
            .await
            .expect("second GET uses sticky fallback");
        assert_eq!(r2.status().as_u16(), 200);
        assert_eq!(
            primary_hits.load(Ordering::SeqCst),
            p_before,
            "second GET must skip 451 primary when prefer_fallback is active"
        );
        p_srv.abort();
        fb_srv.abort();
    }

    #[tokio::test]
    async fn test_issue_627_http_only_proxy_does_not_claim_via_proxy_for_https() {
        let http_only_resolved = ResolvedSystemProxy {
            http_proxy: Some("http://127.0.0.1:7890".to_string()),
            signature: Some("http=http://127.0.0.1:7890".to_string()),
            ..ResolvedSystemProxy::default()
        };
        let pool = EndpointPool::new_with_resolved_proxy_detector_for_test(
            vec!["https://fapi.binance.com".to_string()],
            ProxyMode::SystemProxy,
            Duration::from_secs(2),
            Arc::new(move || http_only_resolved.clone()),
        )
        .expect("pool");
        let snapshot = pool.state.read().await;
        assert!(
            !snapshot[0].via_proxy,
            "HTTP_PROXY-only config must NOT falsely report via_proxy=true for https:// endpoints"
        );
    }

    #[test]
    fn test_issue_627_kde_kioslaverc_and_android_system_proxy_detection() {
        let kde_manual = r#"
[General]
ShowIcons=true

[Proxy Settings]
ProxyType=1
httpProxy=http://127.0.0.1 80
httpsProxy=https://[::1] 443
socksProxy=127.0.0.1 1080
NoProxyFor=localhost,127.0.0.1,*.local
"#;
        let kde_parsed = parse_linux_kde_kioslaverc(kde_manual).expect("kde manual proxy");
        assert_eq!(kde_parsed.http, Some(("127.0.0.1".into(), 80)));
        assert_eq!(kde_parsed.https, Some(("::1".into(), 443)));
        assert_eq!(kde_parsed.socks, Some(("127.0.0.1".into(), 1080)));
        assert_eq!(kde_parsed.ignore_hosts, vec!["localhost", "127.0.0.1", "*.local"]);

        let kde_pac = r#"
[Proxy Settings]
ProxyType=2
Proxy Config Script=http://127.0.0.1:7890/pac.js
"#;
        let kde_pac_parsed = parse_linux_kde_kioslaverc(kde_pac).expect("kde pac");
        assert_eq!(
            kde_pac_parsed.pac_url.as_deref(),
            Some("http://127.0.0.1:7890/pac.js")
        );

        let android_resolved = resolve_system_proxy_with_all_sources(
            |_| None,
            || None,
            || None,
            || None,
            || {
                Some(AndroidSystemProxySnapshot {
                    https_proxy: Some("http://192.168.1.10:7890".into()),
                    http_proxy: Some("http://192.168.1.10:7890".into()),
                    all_proxy: None,
                    pac_url: None,
                    bypass_rules: vec!["localhost".into()],
                })
            },
        );
        assert!(android_resolved.has_https_or_all_proxy());
        assert_eq!(
            android_resolved.https_proxy.as_deref(),
            Some("http://192.168.1.10:7890")
        );
        assert_eq!(android_resolved.bypass_rules, vec!["localhost"]);
    }
}
