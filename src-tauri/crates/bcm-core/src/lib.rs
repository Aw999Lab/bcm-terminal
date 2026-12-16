pub mod copy;
pub mod futures;
pub mod personal;
pub use copy::*;
pub use futures::*;
pub use personal::*;

/// Returns `val` when finite (`!NaN && !Infinity`), otherwise `fallback`.
#[inline]
pub fn finite_or(val: f64, fallback: f64) -> f64 {
    if val.is_finite() {
        val
    } else {
        fallback
    }
}

/// Returns `val` when finite (`!NaN && !Infinity`), otherwise `0.0`.
#[inline]
pub fn finite_or_zero(val: f64) -> f64 {
    finite_or(val, 0.0)
}

use serde::{Deserialize, Serialize};
#[cfg(feature = "ts-export")]
use ts_rs::TS;

/// Deserializes a unit enum string variant, falling back to `fallback` on unknown variant names
/// while still rejecting malformed JSON or non-string types.
pub fn deserialize_unit_enum_with_fallback<'de, D, T>(
    deserializer: D,
    variants: &[(&str, T)],
    fallback: T,
    type_name: &str,
) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Copy,
{
    let raw = String::deserialize(deserializer)?;
    for &(name, val) in variants {
        if raw == name {
            return Ok(val);
        }
    }
    eprintln!("[bcm-core] unknown {type_name} variant '{raw}'; falling back to default");
    Ok(fallback)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl<'de> Deserialize<'de> for ThemeMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_unit_enum_with_fallback(
            deserializer,
            &[("Dark", Self::Dark), ("Light", Self::Light)],
            Self::Dark,
            "ThemeMode",
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProxyMode {
    #[default]
    DirectFirstAuto,
    SystemProxy,
    CustomProxy { url: String },
}

impl<'de> Deserialize<'de> for ProxyMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum ProxyModeWire {
            DirectFirstAuto,
            SystemProxy,
            CustomProxy { url: String },
        }

        let val = serde_json::Value::deserialize(deserializer)?;
        let Some(obj) = val.as_object() else {
            return Err(serde::de::Error::custom("expected ProxyMode JSON object"));
        };
        let Some(kind) = obj.get("kind").and_then(|v| v.as_str()) else {
            return Err(serde::de::Error::custom("missing ProxyMode kind string"));
        };
        match kind {
            "direct_first_auto" | "system_proxy" | "custom_proxy" => {
                match serde_json::from_value::<ProxyModeWire>(val) {
                    Ok(ProxyModeWire::DirectFirstAuto) => Ok(Self::DirectFirstAuto),
                    Ok(ProxyModeWire::SystemProxy) => Ok(Self::SystemProxy),
                    Ok(ProxyModeWire::CustomProxy { url }) => Ok(Self::CustomProxy { url }),
                    Err(e) => Err(serde::de::Error::custom(e)),
                }
            }
            other => {
                eprintln!("[bcm-core] unknown ProxyMode kind '{other}'; falling back to DirectFirstAuto");
                Ok(Self::DirectFirstAuto)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum AlertSeverity {
    Info,
    Important,
    CriticalPhone,
}

impl<'de> Deserialize<'de> for AlertSeverity {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_unit_enum_with_fallback(
            deserializer,
            &[
                ("Info", Self::Info),
                ("Important", Self::Important),
                ("CriticalPhone", Self::CriticalPhone),
            ],
            Self::Info,
            "AlertSeverity",
        )
    }
}

impl AlertSeverity {
    pub fn label_zh(&self) -> &'static str {
        match self {
            Self::Info => "普通提醒",
            Self::Important => "重要异动",
            Self::CriticalPhone => "紧急强提醒（电话）",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum AlertCategory {
    TraderAction,
    MarketAnomaly,
    SquarePost,
    SystemTest,
}

impl<'de> Deserialize<'de> for AlertCategory {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_unit_enum_with_fallback(
            deserializer,
            &[
                ("TraderAction", Self::TraderAction),
                ("MarketAnomaly", Self::MarketAnomaly),
                ("SquarePost", Self::SquarePost),
                ("SystemTest", Self::SystemTest),
            ],
            Self::MarketAnomaly,
            "AlertCategory",
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct AlertEvent {
    pub id: String,
    pub category: AlertCategory,
    pub severity: AlertSeverity,
    pub cooldown_key: String,
    pub title: String,
    pub summary: String,
    pub symbol: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub timestamp_ms: i64,
}

impl AlertEvent {
    /// Returns true for user-configured priority alerts (`TraderAction`, `PriceTargetHit`, `SystemTest`)
    /// that must bypass market-wide anomaly storm queues and rate limits.
    pub fn is_high_priority_user_alert(&self) -> bool {
        matches!(
            self.category,
            AlertCategory::TraderAction | AlertCategory::SystemTest
        ) || self.cooldown_key.starts_with("prule:")
            || self.cooldown_key.starts_with("trader-pos:")
    }
}

impl Default for AlertEvent {
    fn default() -> Self {
        Self {
            id: String::new(),
            category: AlertCategory::MarketAnomaly,
            severity: AlertSeverity::Info,
            cooldown_key: String::new(),
            title: String::new(),
            summary: String::new(),
            symbol: None,
            timestamp_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct TickerTick {
    pub symbol: String,
    pub last_price: f64,
    pub open_price: f64,
    pub high_price: f64,
    pub low_price: f64,
    pub quote_volume: f64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub event_time_ms: i64,
}

impl TickerTick {
    pub fn price_change_pct(&self) -> f64 {
        if self.open_price <= 0.0 || !self.open_price.is_finite() || !self.last_price.is_finite() {
            return 0.0;
        }
        finite_or_zero((self.last_price - self.open_price) / self.open_price * 100.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct EndpointHealth {
    pub base_url: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub latency_ms: Option<u64>,
    pub healthy: bool,
    #[serde(default)]
    pub via_proxy: bool,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum VoicePhoneProvider {
    #[default]
    PushPlusVoice,
    Miaotixing,
}

impl<'de> Deserialize<'de> for VoicePhoneProvider {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_unit_enum_with_fallback(
            deserializer,
            &[
                ("PushPlusVoice", Self::PushPlusVoice),
                ("Miaotixing", Self::Miaotixing),
            ],
            Self::PushPlusVoice,
            "VoicePhoneProvider",
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct AppSettings {
    pub theme: ThemeMode,
    pub proxy_mode: ProxyMode,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub phone_cooldown_secs: u64,
    pub tts_enabled: bool,
    pub popup_enabled: bool,
    pub feishu_enabled: bool,
    pub wechat_pushplus_enabled: bool,
    pub wxpusher_enabled: bool,
    pub voice_phone_provider: VoicePhoneProvider,
    pub voice_phone_enabled: bool,
    pub personal_readonly_api_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub ntfy_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub alert_sound_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub android_bg_keepalive_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub global_phone_cooldown_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub text_cooldown_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub dnd_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub dnd_start_minute: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub dnd_end_minute: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub dnd_allow_priority: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub feishu_continuous_alarm_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number"))]
    pub feishu_alarm_interval_secs: Option<u64>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            proxy_mode: ProxyMode::DirectFirstAuto,
            phone_cooldown_secs: 300,
            tts_enabled: true,
            popup_enabled: false,
            feishu_enabled: false,
            wechat_pushplus_enabled: false,
            wxpusher_enabled: false,
            voice_phone_provider: VoicePhoneProvider::PushPlusVoice,
            voice_phone_enabled: false,
            personal_readonly_api_enabled: false,
            ntfy_enabled: Some(false),
            alert_sound_mode: Some("chime_and_voice".into()),
            android_bg_keepalive_enabled: Some(false),
            global_phone_cooldown_secs: Some(60),
            text_cooldown_secs: Some(30),
            dnd_enabled: Some(false),
            dnd_start_minute: Some(23 * 60),
            dnd_end_minute: Some(7 * 60),
            dnd_allow_priority: Some(false),
            feishu_continuous_alarm_enabled: Some(false),
            feishu_alarm_interval_secs: Some(15),
        }
    }
}

impl AppSettings {
    pub fn effective_global_phone_cooldown_secs(&self) -> u64 {
        self.global_phone_cooldown_secs.unwrap_or(60).min(3_600)
    }

    pub fn effective_text_cooldown_secs(&self) -> u64 {
        self.text_cooldown_secs.unwrap_or(30).min(3_600)
    }

    pub fn is_dnd_enabled(&self) -> bool {
        self.dnd_enabled.unwrap_or(false)
    }

    pub fn effective_dnd_start_minute(&self) -> u16 {
        self.dnd_start_minute.unwrap_or(23 * 60).min(1_439)
    }

    pub fn effective_dnd_end_minute(&self) -> u16 {
        self.dnd_end_minute.unwrap_or(7 * 60).min(1_439)
    }

    pub fn is_dnd_allow_priority(&self) -> bool {
        self.dnd_allow_priority.unwrap_or(false)
    }

    pub fn is_feishu_continuous_alarm_enabled(&self) -> bool {
        self.feishu_continuous_alarm_enabled.unwrap_or(false)
    }

    pub fn effective_feishu_alarm_interval_secs(&self) -> u64 {
        self.feishu_alarm_interval_secs.unwrap_or(15).clamp(5, 300)
    }

    pub fn is_in_dnd_at(&self, minute_of_day: u16) -> bool {
        if !self.is_dnd_enabled() {
            return false;
        }
        let start = self.effective_dnd_start_minute();
        let end = self.effective_dnd_end_minute();
        if start == end {
            return false;
        }
        let m = minute_of_day % 1_440;
        if start < end {
            m >= start && m < end
        } else {
            m >= start || m < end
        }
    }
}

pub fn redact_secret(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "<empty>".to_string();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return "****".to_string();
    }
    let prefix: String = chars[..4].iter().collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}****{suffix}")
}

/// Returns true only for `localhost`, `127.0.0.0/8`, or `::1` loopback hosts.
pub fn is_loopback_host(host: &str) -> bool {
    let normalized = host.trim().trim_start_matches('[').trim_end_matches(']');
    if normalized.eq_ignore_ascii_case("localhost") {
        return true;
    }
    normalized
        .parse::<std::net::IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

/// Enforces `https://` for remote custom endpoints while allowing `http://` only on loopback hosts.
pub fn validate_https_or_loopback_parts(
    scheme: &str,
    host: Option<&str>,
    has_userinfo: bool,
    field_label: &str,
) -> Result<(), String> {
    if has_userinfo {
        return Err(format!("{field_label} 不允许在 URL 中包含用户名或密码"));
    }
    let Some(host_str) = host.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err(format!("{field_label} 缺少有效主机名"));
    };
    match scheme.to_ascii_lowercase().as_str() {
        "https" => Ok(()),
        "http" if is_loopback_host(host_str) => Ok(()),
        "http" => Err(format!(
            "{field_label} 非本地回环地址仅允许使用 https:// 协议"
        )),
        _ => Err(format!(
            "{field_label} 仅支持 https://（或本地回环 http://）协议"
        )),
    }
}

/// Redacts embedded `user:pass@` credentials in a URL while preserving scheme, host, port, and path.
pub fn redact_url_userinfo(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some(scheme_idx) = trimmed.find("://") else {
        return trimmed.to_string();
    };
    let after_scheme = &trimmed[scheme_idx + 3..];
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    let Some(at_idx) = authority.rfind('@') else {
        return trimmed.to_string();
    };
    let prefix = &trimmed[..scheme_idx + 3];
    let rest_of_authority = &authority[at_idx + 1..];
    let suffix = &after_scheme[authority_end..];
    format!("{prefix}***@{rest_of_authority}{suffix}")
}

/// Returns true when the URL authority carries the redacted `***@` userinfo placeholder.
pub fn url_has_redacted_userinfo(raw: &str) -> bool {
    let trimmed = raw.trim();
    let Some(scheme_idx) = trimmed.find("://") else {
        return false;
    };
    let after_scheme = &trimmed[scheme_idx + 3..];
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    let Some(at_idx) = authority.rfind('@') else {
        return false;
    };
    let userinfo = &authority[..at_idx];
    userinfo == "***" || userinfo == "***:***"
}

/// Validates custom proxy URL scheme, host, and prohibits plaintext credentials over remote `http://`.
pub fn validate_proxy_url_security(
    scheme: &str,
    host: Option<&str>,
    has_userinfo: bool,
) -> Result<(), String> {
    let lower_scheme = scheme.to_ascii_lowercase();
    if !matches!(
        lower_scheme.as_str(),
        "http" | "https" | "socks5" | "socks5h"
    ) {
        return Err("自定义代理地址必须以 http://、https://、socks5:// 或 socks5h:// 开头".into());
    }
    let Some(host_str) = host.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err("自定义代理地址缺少有效主机名".into());
    };
    if lower_scheme == "http" && has_userinfo && !is_loopback_host(host_str) {
        return Err(
            "远程明文 http:// 代理不允许携带用户名或密码凭据，请改用 https:// 代理或移除凭据".into(),
        );
    }
    Ok(())
}

/// Official Binance CDN domains aligned with `tauri.conf.json` `img-src` CSP.
pub const TRUSTED_BINANCE_MEDIA_DOMAINS: &[&str] = &[
    "bnbstatic.com",
    "binance.com",
    "binance.info",
    "binance.vision",
    "binance.org",
    "binancecnt.com",
    "bsimg.net",
    "nftstatic.com",
];

/// Exact CDN hostnames allowed in `tauri.conf.json` `img-src` CSP without subdomain wildcards.
pub const TRUSTED_BINANCE_MEDIA_EXACT_HOSTS: &[&str] = &[
    "public-1306379396.file.myqcloud.com",
];

/// Official Binance link domains permitted for Square permalinks.
pub const TRUSTED_BINANCE_LINK_DOMAINS: &[&str] = &[
    "binance.com",
    "binance.info",
    "binance.org",
    "binance.vision",
];

/// Domains permitted for external browser launch (`open_external_url`) and on-chain DEX links.
pub const ALLOWED_EXTERNAL_DOMAINS: &[&str] = &[
    "dexscreener.com",
    "rugcheck.xyz",
    "gopluslabs.io",
    "gmgn.ai",
    "birdeye.so",
    "binance.com",
    "binance.info",
    "binance.org",
    "binance.vision",
    "github.com",
];

/// Validates a user/external navigation URL against `https://`, no credentials, no whitespace/control chars, and `ALLOWED_EXTERNAL_DOMAINS`.
pub fn validate_allowed_external_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("外部链接格式无效".to_string());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("外部链接不得包含空格或控制字符".to_string());
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| "外部链接格式无效".to_string())?;
    if parsed.scheme() != "https" {
        return Err("仅允许打开 https:// 安全外部链接".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("禁止打开携带账号凭据的外部链接".into());
    }
    let host = parsed
        .host_str()
        .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "外部链接缺少域名".to_string())?;
    if host == "localhost"
        || host.ends_with(".localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok()
    {
        return Err(format!("外部域名不在安全白名单中: {host}"));
    }
    if !is_trusted_domain_or_exact_host(&host, ALLOWED_EXTERNAL_DOMAINS, &[]) {
        return Err(format!("外部域名不在安全白名单中: {host}"));
    }
    Ok(parsed.to_string())
}

/// Sanitizes an external/DEX URL against `validate_allowed_external_url`, returning empty string when rejected.
pub fn sanitize_allowed_external_url(raw: &str) -> String {
    validate_allowed_external_url(raw).unwrap_or_default()
}

/// Returns true when `host` equals or is a subdomain of any `allowed_domains`, or matches `allowed_exact_hosts`.
pub fn is_trusted_domain_or_exact_host(
    host: &str,
    allowed_domains: &[&str],
    allowed_exact_hosts: &[&str],
) -> bool {
    let matches_domain = allowed_domains.iter().any(|domain| {
        host == *domain
            || host
                .strip_suffix(domain)
                .is_some_and(|prefix| prefix.ends_with('.'))
    });
    let matches_exact = allowed_exact_hosts.contains(&host);
    matches_domain || matches_exact
}

fn validate_trusted_https_url_inner(
    raw_str: &str,
    field_label: &str,
    max_len: Option<usize>,
    allowed_domains: &[&str],
    allowed_exact_hosts: &[&str],
) -> Result<Option<String>, String> {
    let raw = raw_str.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    if let Some(limit) = max_len {
        if raw.chars().count() > limit {
            return Err(format!("{field_label} 长度不得超过 {limit} 个字符"));
        }
    }
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(format!("{field_label} 不得包含空格或控制字符"));
    }
    let normalized = if raw.starts_with("//") && !raw.starts_with("///") {
        format!("https:{raw}")
    } else {
        raw.to_string()
    };
    let parsed = url::Url::parse(&normalized)
        .map_err(|_| format!("{field_label} 仅支持合法的 https:// 链接"))?;
    if parsed.scheme() != "https" {
        return Err(format!("{field_label} 仅支持 https:// 协议"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(format!("{field_label} 不得包含用户名或密码凭据"));
    }
    let Some(host) = parsed
        .host_str()
        .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
        .filter(|h| !h.is_empty())
    else {
        return Err(format!("{field_label} 缺少有效主机名"));
    };
    if host == "localhost"
        || host.ends_with(".localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok()
    {
        return Err(format!("{field_label} 不允许使用 localhost 或 IP 地址"));
    }
    if !is_trusted_domain_or_exact_host(&host, allowed_domains, allowed_exact_hosts) {
        return Err(format!("{field_label} 仅支持受信任的币安官方域名"));
    }
    Ok(Some(parsed.as_str().to_string()))
}

/// Validates and normalizes an optional `https://` URL against an explicit domain/exact-host allowlist.
pub fn validate_optional_trusted_https_url(
    raw: Option<&str>,
    field_label: &str,
    max_len: usize,
    allowed_domains: &[&str],
    allowed_exact_hosts: &[&str],
) -> Result<Option<String>, String> {
    let Some(raw_str) = raw else {
        return Ok(None);
    };
    validate_trusted_https_url_inner(
        raw_str,
        field_label,
        Some(max_len),
        allowed_domains,
        allowed_exact_hosts,
    )
}

/// Validates and normalizes an optional Binance Square permalink (`https://` or `/zh-CN/...` relative path).
pub fn validate_optional_square_web_link(
    raw: Option<&str>,
    field_label: &str,
    max_len: usize,
) -> Result<Option<String>, String> {
    let Some(raw_str) = raw else {
        return Ok(None);
    };
    let trimmed = raw_str.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > max_len {
        return Err(format!("{field_label} 长度不得超过 {max_len} 个字符"));
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(format!("{field_label} 不得包含空格或控制字符"));
    }
    if trimmed.starts_with('/') && !trimmed.starts_with("//") {
        if trimmed.contains('\\')
            || trimmed.split('/').any(|seg| {
                let lower = seg.to_ascii_lowercase();
                lower == "." || lower == ".." || lower.contains("%2e")
            })
        {
            return Err(format!("{field_label} 包含非法路径段"));
        }
        let joined = format!("https://www.binance.com{trimmed}");
        return validate_optional_trusted_https_url(
            Some(&joined),
            field_label,
            max_len.saturating_add("https://www.binance.com".len()),
            TRUSTED_BINANCE_LINK_DOMAINS,
            &[],
        );
    }
    validate_optional_trusted_https_url(
        Some(trimmed),
        field_label,
        max_len,
        TRUSTED_BINANCE_LINK_DOMAINS,
        &[],
    )
}

/// Validates and normalizes remote Binance media / avatar URLs (`https://` + CSP-aligned CDN allowlist).
pub fn sanitize_trusted_media_url(raw: &str) -> Option<String> {
    let url = validate_trusted_https_url_inner(
        raw,
        "媒体链接",
        None,
        TRUSTED_BINANCE_MEDIA_DOMAINS,
        TRUSTED_BINANCE_MEDIA_EXACT_HOSTS,
    )
    .ok()??;
    if url.to_ascii_lowercase().contains("/square-default-avatar.") {
        return None;
    }
    Some(url)
}

/// Sanitizes an optional remote Binance media / avatar URL against `TRUSTED_BINANCE_MEDIA_DOMAINS`.
pub fn sanitize_trusted_media_url_opt(raw: Option<&str>) -> Option<String> {
    raw.and_then(sanitize_trusted_media_url)
}

fn is_raw_local_path(s: &str) -> bool {
    let stripped_unc = s
        .strip_prefix(r"\\?\")
        .or_else(|| s.strip_prefix(r"\\.\"))
        .unwrap_or(s);
    let lower = stripped_unc.to_ascii_lowercase();
    let is_win_path = stripped_unc.len() >= 3
        && stripped_unc.as_bytes()[0].is_ascii_alphabetic()
        && stripped_unc.as_bytes()[1] == b':'
        && (stripped_unc.as_bytes()[2] == b'\\' || stripped_unc.as_bytes()[2] == b'/');
    let is_unix_path = lower.starts_with("/users/")
        || lower.starts_with("/home/")
        || lower.starts_with("/data/")
        || lower.starts_with("/tmp/")
        || lower.starts_with("/var/")
        || lower.starts_with("/private/");
    is_win_path || is_unix_path
}

fn contains_local_filesystem_path(candidate: &str) -> bool {
    if let Some(after_file) = candidate
        .strip_prefix("file://")
        .or_else(|| candidate.strip_prefix("FILE://"))
    {
        let trimmed_file = after_file.strip_prefix('/').filter(|s| is_raw_local_path(s)).unwrap_or(after_file);
        if is_raw_local_path(trimmed_file) || after_file.starts_with('/') {
            return true;
        }
    }
    if candidate.to_ascii_lowercase().starts_with("file://") {
        return true;
    }
    if is_raw_local_path(candidate) {
        return true;
    }
    for sep in ['=', ':'] {
        if let Some((_, rhs)) = candidate.split_once(sep) {
            if is_raw_local_path(rhs) {
                return true;
            }
        }
    }
    false
}

fn redact_token_for_ui(token: &str) -> String {
    if let Some((lhs, rhs)) = token.split_once('：') {
        let lhs_clean = if lhs.is_empty() {
            String::new()
        } else {
            redact_token_for_ui(lhs)
        };
        let rhs_clean = if rhs.is_empty() {
            String::new()
        } else {
            redact_token_for_ui(rhs)
        };
        return format!("{lhs_clean}：{rhs_clean}");
    }
    let trimmed_token = token
        .trim_start_matches(['"', '\'', '(', '[', '{', '（', '【', '、'])
        .trim_end_matches(['"', '\'', ')', ']', '}', ',', ';', '）', '】', '，', '。']);
    let cleaned = if trimmed_token.contains("://") {
        redact_url_userinfo(trimmed_token)
    } else {
        trimmed_token.to_string()
    };
    if contains_local_filesystem_path(&cleaned) {
        "[本地路径已脱敏]".to_string()
    } else if token.contains("://") {
        redact_url_userinfo(token)
    } else {
        token.to_string()
    }
}

/// Truncates arbitrary input strings safely on UTF-8 char boundaries for error reporting.
pub fn truncate_for_error(raw: &str, max_chars: usize) -> String {
    let mut chars = raw.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// Sanitizes error strings before returning them to the UI so proxy credentials and local file paths never leak.
pub fn sanitize_error_for_ui(raw: &str) -> String {
    let tokens: Vec<String> = raw
        .split_whitespace()
        .map(redact_token_for_ui)
        .collect();
    let joined = tokens.join(" ");
    if joined.trim().is_empty() {
        "请稍后重试或检查网络配置".to_string()
    } else {
        joined
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ticker_price_change_pct_handles_normal_and_zero_open() {
        let tick = TickerTick {
            symbol: "BTCUSDT".into(),
            last_price: 96420.0,
            open_price: 93000.0,
            high_price: 96880.0,
            low_price: 92900.0,
            quote_volume: 1_500_000_000.0,
            event_time_ms: 1_700_000_000_000,
        };
        assert!((tick.price_change_pct() - 3.677419).abs() < 1e-4);

        let zero = TickerTick {
            open_price: 0.0,
            ..tick
        };
        assert_eq!(zero.price_change_pct(), 0.0);

        let overflow_tick = TickerTick {
            symbol: "BTCUSDT".into(),
            last_price: 1e308,
            open_price: 1e-10,
            high_price: 1e308,
            low_price: 1e-10,
            quote_volume: 1.0,
            event_time_ms: 1_700_000_000_000,
        };
        assert!(
            overflow_tick.price_change_pct().is_finite(),
            "overflowing price_change_pct must stay finite, got {}",
            overflow_tick.price_change_pct()
        );
    }

    #[test]
    fn test_redact_secret_never_exposes_short_or_long_tokens() {
        assert_eq!(redact_secret(""), "<empty>");
        assert_eq!(redact_secret("abcd1234"), "****");
        assert_eq!(redact_secret("pp_live_9876543210abcdef"), "pp_l****cdef");
    }

    #[test]
    fn test_default_settings_match_spec_defaults() {
        let s = AppSettings::default();
        assert_eq!(s.theme, ThemeMode::Dark);
        assert_eq!(s.proxy_mode, ProxyMode::DirectFirstAuto);
        assert_eq!(s.phone_cooldown_secs, 300);
        assert_eq!(s.effective_global_phone_cooldown_secs(), 60);
        assert_eq!(s.effective_text_cooldown_secs(), 30);
        assert!(!s.is_dnd_enabled());
        assert!(!s.is_in_dnd_at(2 * 60));
        assert!(!s.popup_enabled);
        assert!(!s.is_feishu_continuous_alarm_enabled());
        assert_eq!(s.effective_feishu_alarm_interval_secs(), 15);
        let clamped_low = AppSettings {
            feishu_alarm_interval_secs: Some(1),
            ..AppSettings::default()
        };
        assert_eq!(clamped_low.effective_feishu_alarm_interval_secs(), 5);
        let clamped_high = AppSettings {
            feishu_alarm_interval_secs: Some(999),
            ..AppSettings::default()
        };
        assert_eq!(clamped_high.effective_feishu_alarm_interval_secs(), 300);

        let dnd_overnight = AppSettings {
            dnd_enabled: Some(true),
            dnd_start_minute: Some(23 * 60),
            dnd_end_minute: Some(7 * 60),
            ..AppSettings::default()
        };
        assert!(dnd_overnight.is_in_dnd_at(23 * 60));
        assert!(dnd_overnight.is_in_dnd_at(2 * 60));
        assert!(!dnd_overnight.is_in_dnd_at(7 * 60));
        assert!(!dnd_overnight.is_in_dnd_at(14 * 60));

        let dnd_daytime = AppSettings {
            dnd_enabled: Some(true),
            dnd_start_minute: Some(13 * 60),
            dnd_end_minute: Some(14 * 60),
            ..AppSettings::default()
        };
        assert!(dnd_daytime.is_in_dnd_at(13 * 60 + 30));
        assert!(!dnd_daytime.is_in_dnd_at(12 * 60));
        assert!(!dnd_daytime.is_in_dnd_at(14 * 60));
    }

    #[test]
    fn test_app_settings_deserializes_partial_json_with_serde_default() {
        let partial = r#"{"theme":"Light"}"#;
        let parsed: AppSettings =
            serde_json::from_str(partial).expect("partial AppSettings JSON must deserialize");
        assert_eq!(parsed.theme, ThemeMode::Light);
        assert_eq!(parsed.phone_cooldown_secs, 300);
        assert!(!parsed.personal_readonly_api_enabled);
    }

    #[test]
    fn test_validate_https_or_loopback_parts_enforces_https_for_remote_hosts() {
        assert!(validate_https_or_loopback_parts("https", Some("open.feishu.cn"), false, "url").is_ok());
        assert!(validate_https_or_loopback_parts("http", Some("localhost"), false, "url").is_ok());
        assert!(validate_https_or_loopback_parts("http", Some("127.0.0.1"), false, "url").is_ok());
        assert!(validate_https_or_loopback_parts("http", Some("[::1]"), false, "url").is_ok());

        assert!(validate_https_or_loopback_parts("http", Some("open.feishu.cn"), false, "url").is_err());
        assert!(validate_https_or_loopback_parts("http", Some("localhost.evil.com"), false, "url").is_err());
        assert!(validate_https_or_loopback_parts("http", Some("169.254.169.254"), false, "url").is_err());
        assert!(validate_https_or_loopback_parts("ftp", Some("127.0.0.1"), false, "url").is_err());
        assert!(validate_https_or_loopback_parts("https", None, false, "url").is_err());
        assert!(validate_https_or_loopback_parts("https", Some("open.feishu.cn"), true, "url").is_err());
    }

    #[test]
    fn test_redact_url_userinfo_and_proxy_security_and_error_sanitization() {
        assert_eq!(
            redact_url_userinfo("https://alice:s3cr3t@proxy.example.com:8443/path?x=1"),
            "https://***@proxy.example.com:8443/path?x=1"
        );
        assert_eq!(
            redact_url_userinfo("http://127.0.0.1:7890"),
            "http://127.0.0.1:7890"
        );
        assert_eq!(
            redact_url_userinfo("socks5://user%40name:p@ss@127.0.0.1:1080"),
            "socks5://***@127.0.0.1:1080"
        );

        assert!(validate_proxy_url_security("http", Some("proxy.example.com"), true).is_err());
        assert!(validate_proxy_url_security("http", Some("127.0.0.1"), true).is_ok());
        assert!(validate_proxy_url_security("http", Some("proxy.example.com"), false).is_ok());
        assert!(validate_proxy_url_security("https", Some("proxy.example.com"), true).is_ok());
        assert!(validate_proxy_url_security("socks5", Some("proxy.example.com"), true).is_ok());
        assert!(validate_proxy_url_security("socks5h", Some("proxy.example.com"), true).is_ok());
        assert!(validate_proxy_url_security("socks", Some("proxy.example.com"), true).is_err());

        assert!(url_has_redacted_userinfo("https://***@proxy.example.com:8443"));
        assert!(!url_has_redacted_userinfo("https://alice:pw@proxy.example.com:8443"));

        let win_dir = "Users";
        let unix_dir = "home";
        let raw_msg = format!(
            r#"io error at "C:\{win_dir}\alice\AppData\Local\bcm\file.tmp" via https://bob:pw@proxy.example.com:8443 and ('/{unix_dir}/alice/secret')"#
        );
        let sanitized = sanitize_error_for_ui(&raw_msg);
        assert!(!sanitized.contains("alice"));
        assert!(!sanitized.contains("bob"));
        assert!(!sanitized.contains("pw"));
        assert!(!sanitized.contains(win_dir));
        assert!(!sanitized.contains(unix_dir));
        assert!(sanitized.contains("https://***@proxy.example.com:8443"));

        let prefixed = format!(
            r#"path=\\?\C:\{win_dir}\alice\db.sqlite3 file:///{unix_dir}/alice/x.json 测试未通过：C:\{win_dir}\alice\db.sqlite3 读取失败：/{unix_dir}/alice/x.json file://C:/{win_dir}/alice/y.json"#
        );
        let sanitized_prefixed = sanitize_error_for_ui(&prefixed);
        assert!(!sanitized_prefixed.contains("alice"), "got: {sanitized_prefixed}");
        assert!(!sanitized_prefixed.contains(win_dir), "got: {sanitized_prefixed}");
        assert!(!sanitized_prefixed.contains(unix_dir), "got: {sanitized_prefixed}");
        assert!(sanitized_prefixed.contains("测试未通过：[本地路径已脱敏]"), "got: {sanitized_prefixed}");
    }

    #[test]
    fn test_validate_optional_trusted_https_url_and_sanitize_media() {
        assert_eq!(
            validate_optional_trusted_https_url(
                Some(" //public.bnbstatic.com/a.png "),
                "头像链接",
                512,
                TRUSTED_BINANCE_MEDIA_DOMAINS,
                TRUSTED_BINANCE_MEDIA_EXACT_HOSTS,
            )
            .expect("valid protocol-relative trusted CDN"),
            Some("https://public.bnbstatic.com/a.png".to_string())
        );
        assert_eq!(
            validate_optional_trusted_https_url(
                Some("https://public-1306379396.file.myqcloud.com/image/pgc/a.png"),
                "头像链接",
                512,
                TRUSTED_BINANCE_MEDIA_DOMAINS,
                TRUSTED_BINANCE_MEDIA_EXACT_HOSTS,
            )
            .expect("exact myqcloud host allowed"),
            Some("https://public-1306379396.file.myqcloud.com/image/pgc/a.png".to_string())
        );
        for bad in [
            "http://public.bnbstatic.com/a.png",
            "///public.bnbstatic.com/a.png",
            "https://user:pass@public.bnbstatic.com/a.png",
            "https://localhost/a.png",
            "https://127.0.0.1/a.png",
            "https://evil.example/a.png",
            "https://evil-999999.file.myqcloud.com/a.png",
            "https://sub.public-1306379396.file.myqcloud.com/a.png",
        ] {
            assert!(
                validate_optional_trusted_https_url(
                    Some(bad),
                    "头像链接",
                    512,
                    TRUSTED_BINANCE_MEDIA_DOMAINS,
                    TRUSTED_BINANCE_MEDIA_EXACT_HOSTS,
                )
                .is_err(),
                "must reject {bad}"
            );
        }
    }

    #[test]
    fn app_settings_ts_optional_fields_omit_none_on_serialize() {
        let s = AppSettings {
            ntfy_enabled: None,
            alert_sound_mode: None,
            android_bg_keepalive_enabled: None,
            ..AppSettings::default()
        };
        let v = serde_json::to_value(&s).expect("serialize AppSettings");
        let obj = v.as_object().expect("json object");
        assert!(!obj.contains_key("ntfy_enabled"));
        assert!(!obj.contains_key("alert_sound_mode"));
        assert!(!obj.contains_key("android_bg_keepalive_enabled"));

        let rt: AppSettings = serde_json::from_value(v).expect("deserialize AppSettings");
        assert_eq!(rt.ntfy_enabled, None);
        assert_eq!(rt.alert_sound_mode, None);
        assert_eq!(rt.android_bg_keepalive_enabled, None);
    }

    #[test]
    fn test_core_enums_fallback_gracefully_on_unknown_future_variants_while_rejecting_bad_json() {
        let future_settings = r#"{
            "theme": "OledHighContrast",
            "proxy_mode": { "kind": "future_mesh_tunnel", "endpoint": "x" },
            "voice_phone_provider": "AliyunVoiceV2",
            "tts_enabled": false
        }"#;
        let parsed: AppSettings =
            serde_json::from_str(future_settings).expect("unknown enum variants must fall back");
        assert_eq!(parsed.theme, ThemeMode::Dark);
        assert_eq!(parsed.proxy_mode, ProxyMode::DirectFirstAuto);
        assert_eq!(parsed.voice_phone_provider, VoicePhoneProvider::PushPlusVoice);
        assert!(!parsed.tts_enabled);

        let future_event = r#"{
            "id": "ev-future",
            "category": "FutureCategory",
            "severity": "FutureUrgent",
            "title": "t",
            "summary": "s",
            "timestamp_ms": 100
        }"#;
        let ev: AlertEvent =
            serde_json::from_str(future_event).expect("unknown alert enums must fall back");
        assert_eq!(ev.category, AlertCategory::MarketAnomaly);
        assert_eq!(ev.severity, AlertSeverity::Info);

        assert!(serde_json::from_str::<AppSettings>(r#"{"theme": 123}"#).is_err());
        assert!(serde_json::from_str::<AppSettings>("{corrupt-json").is_err());
        assert!(serde_json::from_str::<ProxyMode>(r#"{"kind":"custom_proxy"}"#).is_err());
    }

    #[test]
    fn test_validate_and_sanitize_allowed_external_url() {
        for ok in [
            "https://dexscreener.com/solana/pair1",
            "https://sub.binance.com/zh-CN",
            "https://rugcheck.xyz/tokens/So111",
            "https://gopluslabs.io/token-security/56/0x1",
            "https://gmgn.ai/sol/token/1",
            "https://birdeye.so/token/1",
            "https://binance.info/en",
            "https://www.binance.org/en",
            "https://academy.binance.vision/zh-CN",
            "https://github.com/Aw999Lab/bcm-terminal/releases",
        ] {
            assert!(validate_allowed_external_url(ok).is_ok(), "expected ok for {ok}");
            assert!(!sanitize_allowed_external_url(ok).is_empty(), "expected non-empty for {ok}");
        }
        for bad in [
            "",
            "   ",
            "http://dexscreener.com/solana/pair1",
            "//dexscreener.com/solana/pair1",
            "javascript:alert(1)",
            "https://evil.example.com/phish",
            "https://evil-dexscreener.com/phish",
            "https://user:pass@dexscreener.com/a",
            "https://dexscreener.com/\nsolana/pair1",
            "https://dexscreener.com/solana/pair 1",
            "https://localhost/a",
            "https://127.0.0.1/a",
        ] {
            assert!(validate_allowed_external_url(bad).is_err(), "expected err for {bad}");
            assert_eq!(sanitize_allowed_external_url(bad), "", "expected empty for {bad}");
        }
    }

    #[test]
    fn test_validate_optional_square_web_link_normalizes_relative_paths() {
        assert_eq!(
            validate_optional_square_web_link(Some("/zh-CN/square/post/12345"), "链接", 512)
                .unwrap()
                .as_deref(),
            Some("https://www.binance.com/zh-CN/square/post/12345")
        );
        assert_eq!(
            validate_optional_square_web_link(Some("https://www.binance.vision/post/1"), "链接", 512)
                .unwrap()
                .as_deref(),
            Some("https://www.binance.vision/post/1")
        );
        assert!(validate_optional_square_web_link(Some("//evil.example/a"), "链接", 512).is_err());
        assert!(validate_optional_square_web_link(Some("/zh-CN/../admin"), "链接", 512).is_err());
        assert!(validate_optional_square_web_link(Some("/zh-CN/%2e%2e/admin"), "链接", 512).is_err());
    }
}
