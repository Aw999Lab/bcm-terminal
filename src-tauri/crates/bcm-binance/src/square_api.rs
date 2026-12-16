use crate::{BinanceNetError, EndpointPool};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
#[cfg(feature = "ts-export")]
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum SquareFeedTab {
    #[default]
    Discover,
    News,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct SquareFeedQuery {
    pub tab: SquareFeedTab,
    pub page_index: u32,
    pub page_size: u32,
    pub coin: Option<String>,
}

impl Default for SquareFeedQuery {
    fn default() -> Self {
        Self {
            tab: SquareFeedTab::Discover,
            page_index: 1,
            page_size: 20,
            coin: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct SquareCoinTag {
    pub code: String,
    pub futures_symbol: String,
    pub price: Option<String>,
    pub price_change_pct: Option<f64>,
    pub logo_url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct SquareFuturesShare {
    pub symbol: String,
    pub position_side: String,
    pub leverage: Option<u32>,
    pub entry_price: Option<String>,
    pub mark_price: Option<String>,
    pub pnl: Option<String>,
    pub return_rate_pct: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct SquareQuotedPost {
    pub id: String,
    pub author_name: String,
    pub author_avatar: Option<String>,
    pub title: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct SquarePost {
    pub id: String,
    pub card_type: String,
    pub is_long_article: bool,
    pub title: Option<String>,
    pub body: String,
    pub author_id: String,
    pub username: String,
    pub author_name: String,
    pub author_avatar: Option<String>,
    pub author_verified: bool,
    pub author_verification_type: i32,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub published_at_sec: i64,
    pub images: Vec<String>,
    pub coin_tags: Vec<SquareCoinTag>,
    pub hashtags: Vec<String>,
    pub futures_share: Option<SquareFuturesShare>,
    pub quote_post: Option<SquareQuotedPost>,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub like_count: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub comment_count: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub quote_count: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub share_count: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub view_count: u64,
    pub web_link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct SquareFeedPage {
    pub posts: Vec<SquarePost>,
    pub has_more: bool,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub fetched_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub resolved_page_index: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct SquareComment {
    pub comment_id: String,
    pub post_id: String,
    pub square_uid: String,
    pub nickname: String,
    pub username: String,
    pub avatar_url: Option<String>,
    pub verified_type: i32,
    pub comment: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub like_count: u64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub reply_count: u64,
    pub is_author: bool,
    pub is_pinned: bool,
    pub is_ai_reply: bool,
    pub comment_time_label: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub comment_timestamp_ms: i64,
    pub parent_comment_id: Option<String>,
    pub parent_display_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct SquareCommentsPage {
    pub post_id: String,
    pub comments: Vec<SquareComment>,
    pub has_more: bool,
    pub page_index: u32,
}

fn current_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn non_empty_str(v: Option<&Value>) -> Option<String> {
    v.and_then(|x| x.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn val_to_id_string(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

fn num_u64(v: Option<&Value>) -> u64 {
    crate::futures_api::parse_u64_val(v).unwrap_or(0)
}

const MAX_REASONABLE_SQUARE_TS_SEC: i64 = 4_102_444_800; // 2100-01-01T00:00:00Z

/// Normalizes Binance Square post timestamps (seconds / ms / us / ns) into bounded epoch seconds.
pub fn normalize_square_timestamp_sec(raw: i64) -> i64 {
    if raw <= 0 {
        return 0;
    }
    let sec = if raw >= 100_000_000_000_000_000 {
        raw / 1_000_000_000
    } else if raw >= 100_000_000_000_000 {
        raw / 1_000_000
    } else if raw >= 100_000_000_000 {
        raw / 1_000
    } else {
        raw
    };
    sec.clamp(0, MAX_REASONABLE_SQUARE_TS_SEC)
}

fn num_i64(v: Option<&Value>) -> i64 {
    crate::futures_api::parse_i64_val(v).unwrap_or(0)
}

fn num_f64_opt(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64().filter(|x| x.is_finite()),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        _ => None,
    }
}

fn ensure_pgc_ok(root: &Value, ctx: &str) -> Result<(), BinanceNetError> {
    if let Some(code_val) = root.get("code") {
        if let Some(code) = code_val.as_str() {
            if code != "000000" {
                let msg = root
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("non-zero business code");
                return Err(BinanceNetError::InvalidPayload(format!(
                    "{ctx} failed ({code}): {msg}"
                )));
            }
        } else if let Some(code_num) = code_val.as_i64() {
            if code_num != 0 {
                let msg = root
                    .get("message")
                    .or_else(|| root.get("msg"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("non-zero business code");
                return Err(BinanceNetError::InvalidPayload(format!(
                    "{ctx} failed ({code_num}): {msg}"
                )));
            }
        }
    }
    if root.get("success").and_then(|v| v.as_bool()) == Some(false) {
        return Err(BinanceNetError::InvalidPayload(format!(
            "{ctx} returned success=false"
        )));
    }
    Ok(())
}

pub fn validate_post_id(raw: &str) -> Result<String, BinanceNetError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return Err(BinanceNetError::InvalidPayload(format!(
            "invalid square post_id: {}",
            bcm_core::truncate_for_error(raw, 48)
        )));
    }
    Ok(trimmed.to_string())
}

const QUOTE_SUFFIXES: [&str; 5] = ["USDT", "USDC", "BUSD", "FDUSD", "TUSD"];

fn strip_quote_suffix_str(up: &str) -> &str {
    for quote in QUOTE_SUFFIXES {
        if let Some(base) = up.strip_suffix(quote) {
            if !base.is_empty() {
                return base;
            }
        }
    }
    up
}

pub fn normalize_coin_filter(raw: Option<&str>) -> Option<String> {
    let cleaned = raw?
        .trim()
        .trim_start_matches(['$', '#'])
        .replace('/', "")
        .to_ascii_uppercase();
    if cleaned.is_empty()
        || cleaned.len() > 16
        || !cleaned.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return None;
    }
    Some(strip_quote_suffix_str(&cleaned).to_string())
}

/// Validates user-supplied coin filter input: empty/`None` returns `Ok(None)`, while non-empty
/// invalid tokens return `Err` instead of silently falling back to an unfiltered feed.
pub fn validate_coin_filter(raw: Option<&str>) -> Result<Option<String>, BinanceNetError> {
    let Some(s) = raw else {
        return Ok(None);
    };
    if s.trim().is_empty() {
        return Ok(None);
    }
    normalize_coin_filter(Some(s)).map(Some).ok_or_else(|| {
        BinanceNetError::InvalidPayload(format!(
            "非法币种筛选参数: {}",
            bcm_core::truncate_for_error(s.trim(), 32)
        ))
    })
}

/// Validates and normalizes `SquareFeedQuery` bounds (`page_index`, `page_size`, `coin`).
pub fn validate_square_feed_query(
    query: &SquareFeedQuery,
) -> Result<(u32, u32, Option<String>), BinanceNetError> {
    if !(1..=1_000).contains(&query.page_index) {
        return Err(BinanceNetError::InvalidPayload(
            "广场分页页码须在 1 至 1000 之间".into(),
        ));
    }
    if !(1..=50).contains(&query.page_size) {
        return Err(BinanceNetError::InvalidPayload(
            "广场每页条数须在 1 至 50 之间".into(),
        ));
    }
    let coin = validate_coin_filter(query.coin.as_deref())?;
    Ok((query.page_index, query.page_size.clamp(5, 40), coin))
}

fn normalize_coin_code_key(raw: &str) -> Option<String> {
    let cleaned = raw
        .trim()
        .trim_start_matches(['$', '#'])
        .replace('/', "")
        .to_ascii_uppercase();
    if cleaned.is_empty() {
        return None;
    }
    Some(strip_quote_suffix_str(&cleaned).to_string())
}

fn strip_symbol_quote_suffix(raw: &str) -> String {
    let up = raw
        .trim()
        .trim_start_matches(['$', '#'])
        .replace('/', "")
        .to_ascii_uppercase();
    strip_quote_suffix_str(&up).to_string()
}

fn symbol_matches_coin(symbol: &str, target: &str) -> bool {
    let base = strip_symbol_quote_suffix(symbol);
    !base.is_empty()
        && (base == target
            || base.strip_prefix("1000") == Some(target)
            || target.strip_prefix("1000") == Some(base.as_str()))
}

fn text_contains_coin_token(text: &str, target: &str) -> bool {
    let bytes = text.as_bytes();
    let tbytes = target.as_bytes();
    if tbytes.is_empty() || bytes.len() < tbytes.len() {
        return false;
    }
    for i in 0..=bytes.len() - tbytes.len() {
        if !bytes[i..i + tbytes.len()].eq_ignore_ascii_case(tbytes) {
            continue;
        }
        let left_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if !left_ok {
            continue;
        }
        let j = i + tbytes.len();
        if j == bytes.len() || !bytes[j].is_ascii_alphanumeric() {
            return true;
        }
        for quote in QUOTE_SUFFIXES {
            let qb = quote.as_bytes();
            let end = j + qb.len();
            if bytes.len() >= end
                && bytes[j..end].eq_ignore_ascii_case(qb)
                && (end == bytes.len() || !bytes[end].is_ascii_alphanumeric())
            {
                return true;
            }
        }
    }
    false
}

/// Returns true if a Square post explicitly references `coin` via coin tags, shared futures position,
/// hashtags, or ticker tokens in title/body.
pub fn post_matches_coin(post: &SquarePost, coin: &str) -> bool {
    let trimmed = coin.trim();
    if trimmed.is_empty() || trimmed == "全部" {
        return true;
    }
    let Some(target) = normalize_coin_filter(Some(trimmed)) else {
        return false;
    };
    if post.coin_tags.iter().any(|t| {
        normalize_coin_filter(Some(&t.code)).as_deref() == Some(target.as_str())
            || symbol_matches_coin(&t.futures_symbol, &target)
    }) {
        return true;
    }
    if post
        .futures_share
        .as_ref()
        .is_some_and(|fs| symbol_matches_coin(&fs.symbol, &target))
    {
        return true;
    }
    if post
        .hashtags
        .iter()
        .any(|h| text_contains_coin_token(h, &target))
    {
        return true;
    }
    post.title
        .as_deref()
        .is_some_and(|t| text_contains_coin_token(t, &target))
        || text_contains_coin_token(&post.body, &target)
}

pub fn to_futures_symbol(code_or_symbol: &str) -> String {
    let up = code_or_symbol
        .trim()
        .trim_start_matches('$')
        .to_ascii_uppercase();
    if up.ends_with("USDT") || up.ends_with("USDC") {
        up
    } else {
        format!("{up}USDT")
    }
}

/// Returns true when a digit-prefixed cashtag (e.g. `$1000PEPE`, `$1INCH`, `$1MBABYDOGE`)
/// is a real Binance ticker rather than a dollar amount abbreviation (`$60K`, `$30M`, `$1.24B`, `$100USD`).
fn is_valid_digit_prefixed_code(upper_code: &str) -> bool {
    if matches!(
        upper_code,
        "1INCH" | "1INCHUSDT" | "1MBABYDOGE" | "1MBABYDOGEUSDT"
    ) {
        return true;
    }
    let suffix = upper_code
        .strip_prefix("1000000")
        .or_else(|| upper_code.strip_prefix("1000"));
    let Some(rest) = suffix else {
        return false;
    };
    rest.len() >= 3
        && rest.chars().all(|c| c.is_ascii_alphabetic())
        && !matches!(
            rest,
            "USD"
                | "USDC"
                | "FDUSD"
                | "BUSD"
                | "TUSD"
                | "MIL"
                | "MILLION"
                | "BILLION"
                | "TRILLION"
                | "DOLLAR"
                | "DOLLARS"
                | "THOUSAND"
        )
}

/// Extracts uppercase cashtags written as `$BTC` when not already listed in `tradingPairsV2`.
pub fn extract_coin_tags_from_text(text: &str) -> Vec<SquareCoinTag> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() && (end - start) < 16)
            {
                end += 1;
            }
            if end > start {
                let raw_code = &text[start..end];
                if raw_code.chars().any(|c| c.is_ascii_alphabetic())
                    && !raw_code.chars().all(|c| c.is_ascii_digit())
                {
                    let up = raw_code.to_ascii_uppercase();
                    let code = strip_quote_suffix_str(&up).to_string();
                    let is_quote_only = matches!(
                        code.as_str(),
                        "USDT" | "USDC" | "FDUSD" | "BUSD" | "TUSD" | "USD"
                    );
                    let starts_with_digit = code.as_bytes()[0].is_ascii_digit();
                    let valid_ticker = !starts_with_digit || is_valid_digit_prefixed_code(&code);
                    if !is_quote_only && valid_ticker && seen.insert(code.clone()) {
                        out.push(SquareCoinTag {
                            futures_symbol: to_futures_symbol(&code),
                            code,
                            price: None,
                            price_change_pct: None,
                            logo_url: None,
                        });
                    }
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

fn coin_tag_priority(tag: &SquareCoinTag) -> u8 {
    let market_bonus = u8::from(tag.price.is_some() || tag.price_change_pct.is_some()) * 4;
    let usdt_bonus = u8::from(tag.futures_symbol.ends_with("USDT")) * 2;
    let multiplier_bonus = u8::from(
        tag.futures_symbol != format!("{}USDT", tag.code) && tag.futures_symbol.ends_with("USDT"),
    );
    market_bonus + usdt_bonus + multiplier_bonus
}

fn parse_coin_tags(item: &Value, fallback_text: &str) -> Vec<SquareCoinTag> {
    let mut seen_symbols = HashSet::new();
    let mut seen_codes: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut tags: Vec<SquareCoinTag> = Vec::new();

    let push_pair = |pair: &Value,
                     seen_symbols: &mut HashSet<String>,
                     seen_codes: &mut std::collections::HashMap<String, usize>,
                     tags: &mut Vec<SquareCoinTag>| {
        let raw_code = non_empty_str(pair.get("displayCode")).or_else(|| non_empty_str(pair.get("code")));
        let Some(code) = raw_code.and_then(|c| normalize_coin_code_key(&c)) else {
            return;
        };
        let futures_symbol = non_empty_str(pair.get("futuresSymbol"))
            .or_else(|| non_empty_str(pair.get("symbol")))
            .map(|s| to_futures_symbol(&s))
            .unwrap_or_else(|| to_futures_symbol(&code));

        let candidate = SquareCoinTag {
            code: code.clone(),
            futures_symbol: futures_symbol.clone(),
            price: non_empty_str(pair.get("price")),
            price_change_pct: num_f64_opt(pair.get("priceChange")),
            logo_url: crate::parse_square_media_url(pair.get("logoUrl")),
        };

        if let Some(&idx) = seen_codes.get(&code) {
            if coin_tag_priority(&candidate) > coin_tag_priority(&tags[idx])
                && (futures_symbol == tags[idx].futures_symbol
                    || !seen_symbols.contains(&futures_symbol))
            {
                seen_symbols.remove(&tags[idx].futures_symbol);
                seen_symbols.insert(futures_symbol);
                tags[idx] = candidate;
            }
            return;
        }

        if seen_symbols.insert(futures_symbol) {
            seen_codes.insert(code, tags.len());
            tags.push(candidate);
        }
    };

    if let Some(arr) = item.get("tradingPairsV2").and_then(|v| v.as_array()) {
        for pair in arr {
            push_pair(pair, &mut seen_symbols, &mut seen_codes, &mut tags);
        }
    }
    if tags.is_empty() {
        if let Some(arr) = item.get("tradingPairs").and_then(|v| v.as_array()) {
            for pair in arr {
                push_pair(pair, &mut seen_symbols, &mut seen_codes, &mut tags);
            }
        }
    }

    for text_tag in extract_coin_tags_from_text(fallback_text) {
        if !seen_codes.contains_key(&text_tag.code)
            && seen_symbols.insert(text_tag.futures_symbol.clone())
        {
            seen_codes.insert(text_tag.code.clone(), tags.len());
            tags.push(text_tag);
        }
    }

    tags
}

fn parse_futures_share(item: &Value) -> Option<SquareFuturesShare> {
    let ft = item
        .get("shareTrading")
        .and_then(|st| st.get("futuresTrading"))?;
    if ft.is_null() {
        return None;
    }
    let symbol = non_empty_str(ft.get("symbol"))?;
    let side = non_empty_str(ft.get("positionSide")).unwrap_or_else(|| "LONG".to_string());
    let lev = crate::futures_api::parse_u64_val(ft.get("leverage"))
        .map(|v| v.min(u32::MAX as u64) as u32);
    let return_rate_pct = num_f64_opt(ft.get("returnRate"))
        .map(|r| r * 100.0)
        .filter(|v| v.is_finite());

    Some(SquareFuturesShare {
        symbol: symbol.to_ascii_uppercase(),
        position_side: side.to_ascii_uppercase(),
        leverage: lev,
        entry_price: non_empty_str(ft.get("entryPrice")),
        mark_price: non_empty_str(ft.get("markPrice")),
        pnl: non_empty_str(ft.get("pnl")),
        return_rate_pct,
    })
}

fn parse_quote_post(item: &Value) -> Option<SquareQuotedPost> {
    let q = item.get("quoteContent")?;
    if q.is_null() {
        return None;
    }
    let id = val_to_id_string(q.get("id"))?;
    let author_name = non_empty_str(q.get("authorName")).unwrap_or_else(|| "创作者".to_string());
    let title = non_empty_str(q.get("title"));
    let body = non_empty_str(q.get("content"))
        .or_else(|| non_empty_str(q.get("subTitle")))
        .or_else(|| title.clone())
        .unwrap_or_default();

    Some(SquareQuotedPost {
        id,
        author_name,
        author_avatar: crate::parse_square_media_url(q.get("authorAvatar")),
        title,
        body,
    })
}

fn parse_square_post(item: &Value) -> Option<SquarePost> {
    let id = val_to_id_string(item.get("id"))?;
    let card_type =
        non_empty_str(item.get("cardType")).unwrap_or_else(|| "BUZZ_SHORT".to_string());
    let content_type = crate::futures_api::parse_i64_val(item.get("contentType")).unwrap_or(1);
    let title = non_empty_str(item.get("title"));
    let is_long_article = card_type == "BUZZ_LONG" || content_type == 2 || title.is_some();

    let content = non_empty_str(item.get("content"));
    let sub_title = non_empty_str(item.get("subTitle"));
    let body = match (content, sub_title) {
        (Some(c), Some(s)) if c.len() >= s.len() => c,
        (Some(_), Some(s)) => s,
        (Some(c), None) => c,
        (None, Some(s)) => s,
        (None, None) => title.clone().unwrap_or_default(),
    };

    let username = non_empty_str(item.get("username")).unwrap_or_default();
    let author_id = non_empty_str(item.get("squareAuthorId"))
        .or_else(|| (!username.is_empty()).then(|| username.clone()))
        .unwrap_or_else(|| format!("author-{id}"));
    let author_name = non_empty_str(item.get("authorName"))
        .or_else(|| (!username.is_empty()).then(|| username.clone()))
        .unwrap_or_else(|| "Binance Square".to_string());

    let verification_type = num_i64(item.get("authorVerificationType"))
        .clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    let author_verified = item
        .get("authorIsVerified")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || verification_type > 0;

    let images: Vec<String> = item
        .get("images")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| crate::parse_square_media_url(Some(v)))
                .collect()
        })
        .unwrap_or_default();

    let hashtags: Vec<String> = item
        .get("hashtagList")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    v.as_str()
                        .or_else(|| v.get("name").and_then(|n| n.as_str()))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned)
                })
                .collect()
        })
        .unwrap_or_default();

    let combined_text = format!("{} {}", title.as_deref().unwrap_or(""), body);
    let coin_tags = parse_coin_tags(item, &combined_text);

    Some(SquarePost {
        id,
        card_type,
        is_long_article,
        title,
        body,
        author_id,
        username,
        author_name,
        author_avatar: crate::parse_square_media_url(item.get("authorAvatar")),
        author_verified,
        author_verification_type: verification_type,
        published_at_sec: normalize_square_timestamp_sec(num_i64(item.get("date"))),
        images,
        coin_tags,
        hashtags,
        futures_share: parse_futures_share(item),
        quote_post: parse_quote_post(item),
        like_count: num_u64(item.get("likeCount")),
        comment_count: num_u64(item.get("commentCount")),
        quote_count: num_u64(item.get("quoteCount")),
        share_count: num_u64(item.get("shareCount")),
        view_count: num_u64(item.get("viewCount")),
        web_link: crate::parse_square_web_link(item.get("webLink")),
    })
}

fn extract_pgc_rows<'a>(
    root: &'a Value,
    field: &str,
    ctx: &str,
) -> Result<&'a [Value], BinanceNetError> {
    let data = root
        .get("data")
        .and_then(|d| d.as_object())
        .ok_or_else(|| BinanceNetError::InvalidPayload(format!("{ctx} missing data.{field}")))?;
    match data.get(field) {
        Some(Value::Array(arr)) => Ok(arr.as_slice()),
        // Binance Square returns `"data": null` (with `total: -1`, `code: "000000"`, `success: true`)
        // when a post has 0 comments or a feed page is empty. Only treat explicit null as empty
        // when the outer PGC envelope explicitly confirms success.
        Some(Value::Null)
            if root.get("code").and_then(|v| v.as_str()) == Some("000000")
                || root.get("success").and_then(|v| v.as_bool()) == Some(true) =>
        {
            Ok(&[])
        }
        _ => Err(BinanceNetError::InvalidPayload(format!(
            "{ctx} missing data.{field}"
        ))),
    }
}

pub fn parse_community_feed_response(
    root: &Value,
    requested_size: u32,
) -> Result<SquareFeedPage, BinanceNetError> {
    ensure_pgc_ok(root, "square community feed")?;
    let contents = extract_pgc_rows(root, "contents", "square community feed")?;

    let posts: Vec<SquarePost> = contents.iter().filter_map(parse_square_post).collect();
    let explicit_has_more = root
        .get("data")
        .and_then(|d| d.get("hasMore"))
        .and_then(|v| v.as_bool());
    let has_more = match explicit_has_more {
        Some(flag) => !posts.is_empty() && flag,
        None => !posts.is_empty() && contents.len() >= (requested_size.max(1) as usize / 4).max(1),
    };
    Ok(SquareFeedPage {
        posts,
        has_more,
        fetched_at_ms: current_epoch_ms(),
        resolved_page_index: None,
    })
}

pub fn parse_news_feed_response(
    root: &Value,
    requested_size: u32,
) -> Result<SquareFeedPage, BinanceNetError> {
    ensure_pgc_ok(root, "square news feed")?;
    let vos = extract_pgc_rows(root, "vos", "square news feed")?;

    let posts: Vec<SquarePost> = vos.iter().filter_map(parse_square_post).collect();
    let has_more = !posts.is_empty() && vos.len() >= requested_size.max(1) as usize;
    Ok(SquareFeedPage {
        posts,
        has_more,
        fetched_at_ms: current_epoch_ms(),
        resolved_page_index: None,
    })
}

pub fn parse_comments_response(
    root: &Value,
    post_id: &str,
    page_index: u32,
    requested_size: u32,
) -> Result<SquareCommentsPage, BinanceNetError> {
    ensure_pgc_ok(root, "square comment list")?;
    let rows = extract_pgc_rows(root, "data", "square comment list")?;

    let comments: Vec<SquareComment> = rows
        .iter()
        .filter_map(|row| {
            let comment_id = val_to_id_string(row.get("commentId"))?;
            let comment = non_empty_str(row.get("comment"))?;
            let username = non_empty_str(row.get("username")).unwrap_or_default();
            let nickname = non_empty_str(row.get("nickName"))
                .or_else(|| (!username.is_empty()).then(|| username.clone()))
                .unwrap_or_else(|| "广场用户".to_string());
            let square_uid = non_empty_str(row.get("squareUid"))
                .or_else(|| (!username.is_empty()).then(|| username.clone()))
                .unwrap_or_default();

            Some(SquareComment {
                comment_id,
                post_id: post_id.to_string(),
                square_uid,
                nickname,
                username,
                avatar_url: crate::parse_square_media_url(row.get("userIcon")),
                verified_type: num_i64(row.get("userVerificationType"))
                    .clamp(i32::MIN as i64, i32::MAX as i64) as i32,
                comment,
                like_count: num_u64(row.get("likeCount")),
                reply_count: num_u64(row.get("replyCount")),
                is_author: row.get("isAuthor").and_then(|v| v.as_bool()).unwrap_or(false),
                is_pinned: row.get("isPinned").and_then(|v| v.as_bool()).unwrap_or(false),
                is_ai_reply: row
                    .get("isAIReply")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                comment_time_label: non_empty_str(row.get("commentTime"))
                    .unwrap_or_else(|| "--".to_string()),
                comment_timestamp_ms: num_i64(row.get("commentTimestamp")),
                parent_comment_id: val_to_id_string(row.get("parentCommentId")),
                parent_display_name: non_empty_str(row.get("parentCommentDisplayName")),
            })
        })
        .collect();

    let has_more = !comments.is_empty() && rows.len() >= requested_size.max(1) as usize;
    Ok(SquareCommentsPage {
        post_id: post_id.to_string(),
        comments,
        has_more,
        page_index: page_index.max(1),
    })
}

#[derive(Debug, Clone)]
pub struct SquareClient {
    pool: Arc<EndpointPool>,
}

impl SquareClient {
    pub fn new(pool: Arc<EndpointPool>) -> Self {
        Self { pool }
    }

    pub async fn fetch_feed(&self, query: &SquareFeedQuery) -> Result<SquareFeedPage, BinanceNetError> {
        let (page_index, page_size, coin_filter) = validate_square_feed_query(query)?;
        match query.tab {
            SquareFeedTab::Discover => {
                // Binance's /community/list ignores `coin` server-side; request a full page window
                // when filtering by coin so local strict filtering keeps as many matching posts as possible.
                let request_size = if coin_filter.is_some() { 40 } else { page_size };
                let mut body = json!({
                    "pageIndex": page_index,
                    "pageSize": request_size,
                });
                if let Some(ref coin) = coin_filter {
                    body["coin"] = Value::String(coin.clone());
                }
                let json = self
                    .pool
                    .post_json("/bapi/composite/v2/friendly/pgc/feed/community/list", &body)
                    .await?;
                let mut page = parse_community_feed_response(&json, request_size)?;
                if let Some(ref coin) = coin_filter {
                    page.posts.retain(|p| post_matches_coin(p, coin));
                    // Probe at most 2 subsequent pages if the filtered page returned 0 matches
                    // while the server still indicates more pages exist, and never force
                    // `has_more = false` solely because local coin filtering matched 0 items.
                    let mut probe_page = page_index;
                    let mut resolved_page = page_index;
                    let mut probes_remaining = 2_u32;
                    while page.posts.is_empty() && page.has_more && probes_remaining > 0 {
                        probe_page = probe_page.saturating_add(1);
                        probes_remaining -= 1;
                        let probe_body = json!({
                            "pageIndex": probe_page,
                            "pageSize": request_size,
                            "coin": coin,
                        });
                        let Ok(next_json) = self
                            .pool
                            .post_json("/bapi/composite/v2/friendly/pgc/feed/community/list", &probe_body)
                            .await
                        else {
                            break;
                        };
                        let Ok(mut next_page) = parse_community_feed_response(&next_json, request_size) else {
                            break;
                        };
                        next_page.posts.retain(|p| post_matches_coin(p, coin));
                        resolved_page = probe_page;
                        page.posts = next_page.posts;
                        page.has_more = next_page.has_more;
                    }
                    page.resolved_page_index = Some(resolved_page);
                }
                Ok(page)
            }
            SquareFeedTab::News => {
                let path = format!(
                    "/bapi/composite/v4/friendly/pgc/feed/news/list?pageIndex={page_index}&pageSize={page_size}&strategy=6&tagId=0&featured=false"
                );
                let json = self.pool.get_json(&path).await?;
                parse_news_feed_response(&json, page_size)
            }
        }
    }

    pub async fn fetch_comments(
        &self,
        post_id: &str,
        page_index: u32,
        page_size: u32,
    ) -> Result<SquareCommentsPage, BinanceNetError> {
        let valid_id = validate_post_id(post_id)?;
        if !(1..=1_000).contains(&page_index) {
            return Err(BinanceNetError::InvalidPayload(
                "评论分页页码须在 1 至 1000 之间".into(),
            ));
        }
        if !(1..=50).contains(&page_size) {
            return Err(BinanceNetError::InvalidPayload(
                "评论每页条数须在 1 至 50 之间".into(),
            ));
        }
        let safe_page = page_index;
        let safe_size = page_size.clamp(5, 40);
        let body = json!({
            "contentId": valid_id,
            "pageIndex": safe_page,
            "pageSize": safe_size,
            "offset": 0,
        });
        let json = self
            .pool
            .post_json("/bapi/composite/v4/friendly/pgc/comment/list", &body)
            .await?;
        parse_comments_response(&json, &valid_id, safe_page, safe_size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bcm_core::ProxyMode;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_square_stub(status: &'static str, body: String) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let body_clone = body.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body_clone.len(),
                        body_clone
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn test_extract_coin_tags_and_futures_symbol_mapping() {
        let tags = extract_coin_tags_from_text(
            "重点关注 $btc 和 $ETHUSDT 以及 $sol 突破，忽略 $1234 和纯稳定币 $USDT $USDC",
        );
        assert_eq!(tags.len(), 3);
        assert_eq!(tags[0].code, "BTC");
        assert_eq!(tags[0].futures_symbol, "BTCUSDT");
        assert_eq!(tags[1].code, "ETH");
        assert_eq!(tags[1].futures_symbol, "ETHUSDT");
        assert_eq!(tags[2].code, "SOL");
        assert_eq!(tags[2].futures_symbol, "SOLUSDT");

        assert_eq!(normalize_coin_filter(Some(" $btcUsdt ")), Some("BTC".into()));
        assert_eq!(normalize_coin_filter(Some("")), None);
    }

    #[test]
    fn test_extract_coin_tags_excludes_dollar_amounts_and_preserves_digit_tickers() {
        let tags = extract_coin_tags_from_text(
            "Bought $60K of $EVAA. Next targets: $47K -> $38K -> $35K -> $32K, volume $30M / $1.24B / $500k / $2b / $1t / $10bn / $50mm / $100usd / $10x / $1million / $1000billion / $1000dollars. Keep $1000PEPE and $1INCH.",
        );
        let codes: Vec<&str> = tags.iter().map(|t| t.code.as_str()).collect();
        assert_eq!(codes, vec!["EVAA", "1000PEPE", "1INCH"]);

        let sample = json!({
            "code": "000000",
            "data": {
                "contents": [
                    {
                        "id": "395669361847411",
                        "authorName": "专吃小孩",
                        "username": "Childeater",
                        "date": 1796539000,
                        "content": "Bought $60K of EVAA.",
                        "tradingPairsV2": [
                            {
                                "code": "EVAA",
                                "symbol": "EVAAUSDT",
                                "futuresSymbol": "EVAAUSDT",
                                "price": "0.4541",
                                "priceChange": "6.13"
                            }
                        ]
                    }
                ]
            },
            "success": true
        });
        let page = parse_community_feed_response(&sample, 20).expect("parse community");
        assert_eq!(page.posts.len(), 1);
        let post_codes: Vec<&str> = page.posts[0]
            .coin_tags
            .iter()
            .map(|t| t.code.as_str())
            .collect();
        assert_eq!(post_codes, vec!["EVAA"]);
    }

    #[test]
    fn test_parse_community_feed_and_comments_extracts_rich_fields_and_errors_on_failure() {
        let sample = json!({
            "code": "000000",
            "data": {
                "contents": [
                    {
                        "id": "394922678479415",
                        "cardType": "BUZZ_SHORT",
                        "contentType": 1,
                        "authorName": "首席操盘手",
                        "authorAvatar": "https://img.example/a.png",
                        "authorIsVerified": true,
                        "authorVerificationType": 2,
                        "squareAuthorId": "UID123",
                        "username": "ChiefTrader",
                        "date": 1796307869,
                        "content": "93800 接多 $SOL 目标直指上方强平磁吸带",
                        "images": ["https://img.example/1.png"],
                        "tradingPairsV2": [
                            {
                                "code": "BTC",
                                "symbol": "BTCUSDT",
                                "futuresSymbol": "BTCUSDT",
                                "price": "96420.5",
                                "priceChange": "3.41"
                            }
                        ],
                        "shareTrading": {
                            "futuresTrading": {
                                "symbol": "BTCUSDT",
                                "positionSide": "LONG",
                                "leverage": 20,
                                "entryPrice": "93800",
                                "markPrice": "96420.5",
                                "pnl": "36687.00",
                                "returnRate": "1.396"
                            }
                        },
                        "likeCount": 111,
                        "commentCount": 27,
                        "quoteCount": 8,
                        "shareCount": 5,
                        "viewCount": 15300,
                        "webLink": "https://www.binance.com/zh-CN/square/post/394922678479415"
                    }
                ]
            },
            "success": true
        });

        let page = parse_community_feed_response(&sample, 20).expect("parse community");
        assert_eq!(page.posts.len(), 1);
        let p = &page.posts[0];
        assert_eq!(p.id, "394922678479415");
        assert!(!p.is_long_article);
        assert!(p.author_verified);
        assert_eq!(p.coin_tags.len(), 2);
        assert_eq!(p.coin_tags[0].futures_symbol, "BTCUSDT");
        assert_eq!(p.coin_tags[1].futures_symbol, "SOLUSDT");
        let fs = p.futures_share.as_ref().expect("futures share");
        assert_eq!(fs.leverage, Some(20));
        assert!((fs.return_rate_pct.unwrap() - 139.6).abs() < 0.01);

        let cmt_json = json!({
            "code": "000000",
            "data": {
                "data": [
                    {
                        "commentId": 543668961,
                        "squareUid": "U1",
                        "nickName": "Rebirth_",
                        "username": "rebirth",
                        "comment": "93800 接多稳如泰山",
                        "likeCount": 12,
                        "replyCount": 1,
                        "isAuthor": false,
                        "isPinned": true,
                        "isAIReply": false,
                        "commentTime": "15分钟前",
                        "commentTimestamp": 1796532927000_i64,
                        "parentCommentId": null,
                        "parentCommentDisplayName": null
                    }
                ]
            },
            "success": true
        });
        let cmts = parse_comments_response(&cmt_json, "394922678479415", 1, 20).expect("cmts");
        assert_eq!(cmts.comments.len(), 1);
        assert!(cmts.comments[0].is_pinned);
        assert_eq!(cmts.comments[0].comment_id, "543668961");

        // Error response must return Err, never empty Ok
        let err_json = json!({ "code": "000002", "message": "参数非法", "success": false });
        assert!(parse_community_feed_response(&err_json, 20).is_err());
        assert!(parse_comments_response(&err_json, "394922678479415", 1, 20).is_err());
    }

    #[tokio::test]
    async fn test_square_client_failover_and_comment_fetch() {
        let blocked = spawn_square_stub("451 Unavailable", "{}".to_string()).await;
        let feed_body = json!({
            "code": "000000",
            "data": {
                "contents": [
                    {
                        "id": "394922678479415",
                        "cardType": "BUZZ_LONG",
                        "contentType": 2,
                        "title": "长文复盘",
                        "subTitle": "完整长文正文内容",
                        "tradingPairsV2": [
                            {
                                "displayCode": "BTC",
                                "code": "BTC",
                                "symbol": "BTCUSDT",
                                "futuresSymbol": "BTCUSDT"
                            }
                        ],
                        "authorName": "鎏渊",
                        "squareAuthorId": "UID_LY",
                        "username": "liuyuan",
                        "date": 1796539000,
                        "likeCount": 5,
                        "commentCount": 1
                    }
                ]
            },
            "success": true
        })
        .to_string();
        let healthy = spawn_square_stub("200 OK", feed_body).await;

        let pool = Arc::new(
            EndpointPool::new(
                vec![blocked, healthy],
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(2),
            )
            .expect("pool"),
        );
        let client = SquareClient::new(pool);
        let page = client
            .fetch_feed(&SquareFeedQuery {
                tab: SquareFeedTab::Discover,
                page_index: 1,
                page_size: 20,
                coin: Some("BTC".into()),
            })
            .await
            .expect("failover feed");
        assert_eq!(page.posts.len(), 1);
        assert!(page.posts[0].is_long_article);
        assert_eq!(page.posts[0].body, "完整长文正文内容");
    }

    #[test]
    fn test_square_post_and_comment_normalize_placeholder_and_relative_avatars() {
        let feed_root = serde_json::json!({
            "code": "000000",
            "data": {
                "contents": [
                    {
                        "id": "p-1",
                        "content": "测试帖子",
                        "authorName": "广场作者",
                        "authorAvatar": "https://bin.bnbstatic.com/static/content/static-sources/square-default-avatar.png",
                        "quoteContent": {
                            "id": "q-1",
                            "authorName": "引用作者",
                            "authorAvatar": " //public.bnbstatic.com/q.png ",
                            "content": "引用内容"
                        }
                    }
                ]
            },
            "success": true
        });
        let page = parse_community_feed_response(&feed_root, 10).expect("feed");
        assert_eq!(page.posts[0].author_avatar, None);
        assert_eq!(
            page.posts[0].quote_post.as_ref().and_then(|q| q.author_avatar.as_deref()),
            Some("https://public.bnbstatic.com/q.png")
        );

        let cmt_root = serde_json::json!({
            "code": "000000",
            "data": {
                "data": [
                    {
                        "commentId": "c-1",
                        "comment": "好帖",
                        "nickName": "评论者",
                        "userIcon": "javascript:alert(1)"
                    }
                ]
            },
            "success": true
        });
        let cmts = parse_comments_response(&cmt_root, "p-1", 1, 10).expect("comments");
        assert_eq!(cmts.comments[0].avatar_url, None);
    }

    #[test]
    fn test_parse_square_responses_allow_null_list_inside_ok_envelope_and_reject_missing_envelope() {
        let zero_comments_live = serde_json::json!({
            "code": "000000",
            "message": null,
            "messageDetail": null,
            "data": {
                "pageIndex": 1,
                "pageSize": 20,
                "data": null,
                "total": -1,
                "isBlock": false,
                "offset": 0
            },
            "success": true
        });
        let cmts = parse_comments_response(&zero_comments_live, "396631987394339", 1, 20)
            .expect("0-comment response with data.data=null must parse as empty list");
        assert!(cmts.comments.is_empty());
        assert!(!cmts.has_more);
        assert_eq!(cmts.page_index, 1);

        let empty_community = serde_json::json!({
            "code": "000000",
            "data": { "contents": null },
            "success": true
        });
        let comm = parse_community_feed_response(&empty_community, 12)
            .expect("community feed with data.contents=null must parse as empty list");
        assert!(comm.posts.is_empty());
        assert!(!comm.has_more);

        let empty_news = serde_json::json!({
            "code": "000000",
            "data": { "vos": null },
            "success": true
        });
        let news = parse_news_feed_response(&empty_news, 12)
            .expect("news feed with data.vos=null must parse as empty list");
        assert!(news.posts.is_empty());
        assert!(!news.has_more);

        // Missing/null top-level data object or missing list key must still fail ("unknown", never empty)
        let null_root_data = serde_json::json!({ "code": "000000", "data": null, "success": true });
        assert!(parse_comments_response(&null_root_data, "p-1", 1, 20).is_err());
        assert!(parse_community_feed_response(&null_root_data, 12).is_err());
        assert!(parse_news_feed_response(&null_root_data, 12).is_err());

        let missing_key = serde_json::json!({ "code": "000000", "data": {}, "success": true });
        assert!(parse_comments_response(&missing_key, "p-1", 1, 20).is_err());
        assert!(parse_community_feed_response(&missing_key, 12).is_err());
        assert!(parse_news_feed_response(&missing_key, 12).is_err());

        let bad_type = serde_json::json!({ "code": "000000", "data": { "data": "bad" }, "success": true });
        assert!(parse_comments_response(&bad_type, "p-1", 1, 20).is_err());

        let unconfirmed_null = serde_json::json!({ "data": { "data": null } });
        assert!(parse_comments_response(&unconfirmed_null, "p-1", 1, 20).is_err());

        let numeric_err = serde_json::json!({ "code": 429, "data": { "data": null } });
        assert!(parse_comments_response(&numeric_err, "p-1", 1, 20).is_err());
    }

    #[tokio::test]
    #[ignore = "hits live Binance Square endpoints; run manually for real surface verification"]
    async fn test_live_binance_square_feed_and_comments() {
        let pool = Arc::new(
            EndpointPool::new(
                crate::DEFAULT_BAPI_ENDPOINTS
                    .iter()
                    .map(|s| (*s).to_string())
                    .collect(),
                ProxyMode::DirectFirstAuto,
                Duration::from_secs(8),
            )
            .expect("pool"),
        );
        let client = SquareClient::new(pool);

        let discover = client
            .fetch_feed(&SquareFeedQuery {
                tab: SquareFeedTab::Discover,
                page_index: 1,
                page_size: 10,
                coin: None,
            })
            .await
            .expect("live Square Discover feed");
        assert!(!discover.posts.is_empty(), "Discover feed must return posts");

        let news = client
            .fetch_feed(&SquareFeedQuery {
                tab: SquareFeedTab::News,
                page_index: 1,
                page_size: 5,
                coin: None,
            })
            .await
            .expect("live Square News feed");
        assert!(!news.posts.is_empty(), "News feed must return articles");

        if let Some(post_with_cmts) = discover.posts.iter().find(|p| p.comment_count > 0) {
            let cmts = client
                .fetch_comments(&post_with_cmts.id, 1, 10)
                .await
                .expect("live Square comments");
            assert!(
                !cmts.comments.is_empty(),
                "Post {} with comment_count={} must return comments",
                post_with_cmts.id,
                post_with_cmts.comment_count
            );
        }

        if let Some(post_zero_cmts) = discover.posts.iter().find(|p| p.comment_count == 0) {
            let cmts = client
                .fetch_comments(&post_zero_cmts.id, 1, 20)
                .await
                .expect("live Square 0-comment post must succeed without missing data.data error");
            assert!(cmts.comments.is_empty());
        }
    }

    #[test]
    fn test_parse_coin_tags_deduplicates_by_code_across_trading_pairs_and_cashtags() {
        let sample = json!({
            "code": "000000",
            "data": {
                "contents": [
                    {
                        "id": "p-lunc-1",
                        "content": "$LUNC 放量异动，同时关注 $lunc 合约情绪",
                        "authorName": "观测员",
                        "tradingPairsV2": [
                            {
                                "displayCode": "LUNC",
                                "code": "LUNC",
                                "symbol": "LUNCUSDT",
                                "futuresSymbol": "1000LUNCUSDT",
                                "price": "0.00012",
                                "priceChange": "4.5"
                            },
                            {
                                "displayCode": "LUNC",
                                "code": "LUNC",
                                "symbol": "LUNCUSDC",
                                "futuresSymbol": "LUNCUSDC"
                            }
                        ]
                    }
                ]
            },
            "success": true
        });
        let page = parse_community_feed_response(&sample, 20).expect("parse");
        assert_eq!(page.posts.len(), 1);
        assert_eq!(
            page.posts[0].coin_tags.len(),
            1,
            "same coin code must be deduplicated across tradingPairsV2 variants and $cashtags"
        );
        assert_eq!(page.posts[0].coin_tags[0].code, "LUNC");
        assert_eq!(page.posts[0].coin_tags[0].futures_symbol, "1000LUNCUSDT");

        // Parity checks: USDC, BTC/USDT, #$BTC, malformed input, and 1000-multiplier priority
        assert_eq!(normalize_coin_filter(Some("LUNCUSDC")), Some("LUNC".into()));
        assert_eq!(normalize_coin_filter(Some("BTC/USDT")), Some("BTC".into()));
        assert_eq!(normalize_coin_filter(Some("#$btc")), Some("BTC".into()));
        assert!(post_matches_coin(&page.posts[0], "LUNCUSDC"));
        assert!(post_matches_coin(&page.posts[0], "#$lunc"));
        assert!(!post_matches_coin(&page.posts[0], "BTC/USDT"));
        assert!(!post_matches_coin(&page.posts[0], "invalid!!"));
    }

    #[tokio::test]
    async fn test_square_client_filters_discover_feed_strictly_by_coin() {
        // Simulates Binance /community/list ignoring the `coin` parameter and returning mixed altcoins.
        let body = json!({
            "code": "000000",
            "data": {
                "contents": [
                    {
                        "id": "p-zeta",
                        "content": "#ZETA/USDT breakout setup",
                        "authorName": "AlphaA",
                        "tradingPairsV2": [{ "displayCode": "ZETA", "symbol": "ZETAUSDT", "futuresSymbol": "ZETAUSDT" }]
                    },
                    {
                        "id": "p-ant",
                        "content": "1 ant",
                        "authorName": "AlphaB",
                        "tradingPairsV2": [{ "displayCode": "ANT", "symbol": "ANTUSDT", "futuresSymbol": "ANTUSDT" }]
                    },
                    {
                        "id": "p-evaa",
                        "content": "Bought 100 of EVAA.",
                        "authorName": "AlphaC",
                        "tradingPairsV2": [{ "displayCode": "EVAA", "symbol": "EVAAUSDT", "futuresSymbol": "EVAAUSDT" }]
                    },
                    {
                        "id": "p-btc",
                        "content": "$BTC 关键位突破",
                        "authorName": "AlphaBTC",
                        "tradingPairsV2": [{ "displayCode": "BTC", "symbol": "BTCUSDT", "futuresSymbol": "BTCUSDT" }]
                    }
                ]
            },
            "success": true
        })
        .to_string();
        let stub = spawn_square_stub("200 OK", body).await;
        let pool = Arc::new(
            EndpointPool::new(vec![stub], ProxyMode::DirectFirstAuto, Duration::from_secs(2))
                .expect("pool"),
        );
        let client = SquareClient::new(pool);

        let page = client
            .fetch_feed(&SquareFeedQuery {
                tab: SquareFeedTab::Discover,
                page_index: 1,
                page_size: 12,
                coin: Some("BTC".into()),
            })
            .await
            .expect("filtered feed");
        let ids: Vec<&str> = page.posts.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["p-btc"]);
    }

    #[test]
    fn test_square_post_sanitizes_images_logo_url_and_web_link() {
        let root = json!({
            "code": "000000",
            "data": {
                "contents": [
                    {
                        "id": "p-sec-1",
                        "content": "安全测试帖子 $BTC",
                        "authorName": "安全测试",
                        "authorAvatar": "//public.bnbstatic.com/avatar/ok.png",
                        "images": [
                            "https://public.bnbstatic.com/image/kline.png",
                            " //bin.bnbstatic.com/image/chart2.webp ",
                            "http://public.bnbstatic.com/insecure.png",
                            "javascript:alert(1)",
                            "data:image/svg+xml;base64,PHN2Zz4=",
                            "https://evil.tracker.example/pixel.png",
                            "https://user:pass@public.bnbstatic.com/cred.png",
                            "https://127.0.0.1/local.png"
                        ],
                        "tradingPairsV2": [
                            {
                                "displayCode": "BTC",
                                "futuresSymbol": "BTCUSDT",
                                "logoUrl": "https://bin.bnbstatic.com/image/btc.png"
                            },
                            {
                                "displayCode": "ETH",
                                "futuresSymbol": "ETHUSDT",
                                "logoUrl": "http://evil.example/eth.png"
                            }
                        ],
                        "webLink": "https://www.binance.com/zh-CN/square/post/123"
                    },
                    {
                        "id": "p-sec-2",
                        "content": "恶意链接过滤",
                        "authorName": "测试2",
                        "webLink": "javascript:alert(document.cookie)"
                    },
                    {
                        "id": "p-sec-3",
                        "content": "相对路径链接归一化",
                        "authorName": "测试3",
                        "webLink": "/zh-CN/square/post/998877"
                    },
                    {
                        "id": "p-sec-4",
                        "content": "非法相对路径过滤",
                        "authorName": "测试4",
                        "webLink": "/zh-CN/../secret"
                    }
                ]
            },
            "success": true
        });
        let page = parse_community_feed_response(&root, 20).expect("parse");
        assert_eq!(page.posts.len(), 4);

        let p1 = &page.posts[0];
        assert_eq!(
            p1.author_avatar.as_deref(),
            Some("https://public.bnbstatic.com/avatar/ok.png")
        );
        assert_eq!(
            p1.images,
            vec![
                "https://public.bnbstatic.com/image/kline.png".to_string(),
                "https://bin.bnbstatic.com/image/chart2.webp".to_string(),
            ]
        );
        assert_eq!(
            p1.coin_tags[0].logo_url.as_deref(),
            Some("https://bin.bnbstatic.com/image/btc.png")
        );
        assert_eq!(p1.coin_tags[1].logo_url, None);
        assert_eq!(
            p1.web_link.as_deref(),
            Some("https://www.binance.com/zh-CN/square/post/123")
        );

        let p2 = &page.posts[1];
        assert_eq!(p2.web_link, None);

        let p3 = &page.posts[2];
        assert_eq!(
            p3.web_link.as_deref(),
            Some("https://www.binance.com/zh-CN/square/post/998877")
        );

        let p4 = &page.posts[3];
        assert_eq!(p4.web_link, None);
    }

    #[tokio::test]
    async fn test_fetch_feed_coin_filter_preserves_has_more_and_probes_empty_pages() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 4096];
                    let header_end = loop {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break None;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break Some(pos + 4);
                        }
                    };
                    let Some(hdr_end) = header_end else {
                        return;
                    };
                    let hdr_str = String::from_utf8_lossy(&raw[..hdr_end]).to_string();
                    let content_len = hdr_str
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    while raw.len() < hdr_end + content_len {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&buf[..n]);
                    }
                    let req_body = String::from_utf8_lossy(&raw[hdr_end..]).to_string();
                    let page_idx = serde_json::from_str::<Value>(&req_body)
                        .ok()
                        .and_then(|v| v.get("pageIndex").and_then(|p| p.as_u64()))
                        .unwrap_or(1);

                    // Pages 1, 3, 4, 5 have 40 BTC posts each; Page 2 has 39 BTC + 1 XRP post.
                    let contents: Vec<Value> = (0..40)
                        .map(|i| {
                            let is_xrp = page_idx == 2 && i == 0;
                            json!({
                                "id": format!("p-{page_idx}-{i}"),
                                "content": if is_xrp { "XRP 突破走势分析" } else { "BTC 行情跟踪" },
                                "authorName": "作者",
                                "coinPairList": [{ "displayCode": if is_xrp { "XRP" } else { "BTC" }, "futuresSymbol": if is_xrp { "XRPUSDT" } else { "BTCUSDT" } }]
                            })
                        })
                        .collect();
                    let body = json!({
                        "code": "000000",
                        "data": { "contents": contents },
                        "success": true
                    })
                    .to_string();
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
        let client = SquareClient::new(pool);

        // Starting at page 1 where 0 XRP posts appear, probe must reach page 2 and preserve has_more
        let page1 = client
            .fetch_feed(&SquareFeedQuery {
                tab: SquareFeedTab::Discover,
                page_index: 1,
                page_size: 12,
                coin: Some("XRP".into()),
            })
            .await
            .expect("fetch page 1");
        assert!(
            page1.has_more,
            "has_more must stay true when server still has pages even if coin_filter matched 0 on page 1"
        );
        assert_eq!(page1.posts.len(), 1);
        assert_eq!(page1.posts[0].id, "p-2-0");
        assert_eq!(page1.resolved_page_index, Some(2));

        // Starting at page 3 where pages 3, 4, 5 all have 40 non-XRP posts, has_more MUST remain true
        let page3 = client
            .fetch_feed(&SquareFeedQuery {
                tab: SquareFeedTab::Discover,
                page_index: 3,
                page_size: 12,
                coin: Some("XRP".into()),
            })
            .await
            .expect("fetch page 3");
        assert!(page3.posts.is_empty());
        assert_eq!(page3.resolved_page_index, Some(5));
        assert!(
            page3.has_more,
            "empty coin_filter result on non-terminal server page must keep has_more=true"
        );
    }

    #[test]
    fn test_issue_516_community_has_more_respects_has_more_field_and_filtered_short_pages() {
        let short_filtered = json!({
            "code": "000000",
            "data": {
                "contents": (0..15).map(|i| json!({
                    "id": format!("p-{i}"),
                    "content": "BTC 测试帖",
                    "authorName": "作者"
                })).collect::<Vec<_>>()
            },
            "success": true
        });
        let page_short = parse_community_feed_response(&short_filtered, 40).expect("parse short");
        assert!(
            page_short.has_more,
            "server returning 15/40 items after server-side filtering must not prematurely truncate has_more"
        );

        let explicit_end = json!({
            "code": "000000",
            "data": {
                "hasMore": false,
                "contents": (0..25).map(|i| json!({
                    "id": format!("e-{i}"),
                    "content": "BTC 末页",
                    "authorName": "作者"
                })).collect::<Vec<_>>()
            },
            "success": true
        });
        let page_end = parse_community_feed_response(&explicit_end, 40).expect("parse explicit end");
        assert!(!page_end.has_more, "explicit data.hasMore=false must be respected");
    }

    #[test]
    fn square_feed_page_omits_none_resolved_page_index_on_serialize() {
        let page = SquareFeedPage {
            posts: vec![],
            has_more: false,
            fetched_at_ms: 0,
            resolved_page_index: None,
        };
        let v = serde_json::to_value(&page).expect("serialize SquareFeedPage");
        let obj = v.as_object().expect("json object");
        assert!(!obj.contains_key("resolved_page_index"));
    }

    #[test]
    fn test_issue_532_square_post_normalizes_ms_us_ns_and_clamps_extreme_dates() {
        let cases = [
            ("sec", 1_796_539_000_i64, 1_796_539_000_i64),
            ("ms", 1_796_539_000_000_i64, 1_796_539_000_i64),
            ("us", 1_796_539_000_000_000_i64, 1_796_539_000_i64),
            ("ns", 1_796_539_000_000_000_000_i64, 1_796_539_000_i64),
            ("neg", -100_i64, 0_i64),
        ];
        for (label, raw_date, expected_sec) in cases {
            let item = json!({
                "id": format!("post-{label}"),
                "content": "测试时间戳归一化",
                "authorName": "测试",
                "date": raw_date,
            });
            let post = parse_square_post(&item).expect("parse square post");
            assert_eq!(
                post.published_at_sec, expected_sec,
                "case {label} failed: got {}",
                post.published_at_sec
            );
        }

        let extreme_item = json!({
            "id": "post-max",
            "content": "极端超大时间戳",
            "authorName": "测试",
            "date": i64::MAX,
        });
        let extreme_post = parse_square_post(&extreme_item).expect("parse extreme post");
        assert!(
            extreme_post.published_at_sec > 0
                && extreme_post.published_at_sec.checked_mul(1_000).is_some()
                && extreme_post.published_at_sec <= 4_102_444_800,
            "extreme timestamp must be bounded to reasonable seconds, got {}",
            extreme_post.published_at_sec
        );
    }

    #[tokio::test]
    async fn test_issue_640_square_boundary_validation_and_safe_verification_cast() {
        let base = spawn_square_stub(
            "200 OK",
            r#"{"code":"000000","data":{"vos":[],"hasMore":false}}"#.into(),
        )
        .await;
        let pool = Arc::new(
            EndpointPool::new(vec![base], ProxyMode::DirectFirstAuto, Duration::from_secs(2))
                .expect("pool"),
        );
        let client = SquareClient::new(pool);

        // Non-empty invalid coin must fail instead of falling back to unfiltered full feed
        let bad_coin = client
            .fetch_feed(&SquareFeedQuery {
                tab: SquareFeedTab::Discover,
                page_index: 1,
                page_size: 20,
                coin: Some("INVALID!!@@##".repeat(100)),
            })
            .await
            .expect_err("invalid non-empty coin must be rejected");
        assert!(bad_coin.to_string().len() < 300, "error must truncate oversized input");

        // Out-of-bounds pagination must fail explicitly
        assert!(client
            .fetch_feed(&SquareFeedQuery {
                tab: SquareFeedTab::Discover,
                page_index: 0,
                page_size: 20,
                coin: None,
            })
            .await
            .is_err());
        assert!(client
            .fetch_feed(&SquareFeedQuery {
                tab: SquareFeedTab::Discover,
                page_index: u32::MAX,
                page_size: 20,
                coin: None,
            })
            .await
            .is_err());
        assert!(client
            .fetch_feed(&SquareFeedQuery {
                tab: SquareFeedTab::Discover,
                page_index: 1,
                page_size: 0,
                coin: None,
            })
            .await
            .is_err());
        assert!(client
            .fetch_feed(&SquareFeedQuery {
                tab: SquareFeedTab::Discover,
                page_index: 1,
                page_size: u32::MAX,
                coin: None,
            })
            .await
            .is_err());

        // Oversized invalid post_id must truncate echoed input
        let huge_id = "bad!".repeat(3000);
        let pid_err = validate_post_id(&huge_id).expect_err("invalid post id");
        assert!(
            pid_err.to_string().len() < 256,
            "validate_post_id error must be bounded, got len {}",
            pid_err.to_string().len()
        );

        // Large verification type must not wrap to negative via `as i32`
        let item = json!({
            "id": "post-ver",
            "content": "test",
            "authorName": "test",
            "date": 1_750_000_000,
            "authorVerificationType": 5_000_000_000_i64,
        });
        let post = parse_square_post(&item).expect("parse post");
        assert!(post.author_verified);
    }
}
