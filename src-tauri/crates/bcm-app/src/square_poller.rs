use crate::commands::{present_alert_on_host, AppCoreState, PollerSyncSource, PollerSyncStatus};
use bcm_binance::{SquareFeedQuery, SquareFeedTab, SquarePost};
use bcm_core::{AlertCategory, AlertEvent, AlertSeverity};
use bcm_storage::WatchedSquareCreatorRecord;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};

#[derive(Debug, Default)]
pub struct SquarePollDiff {
    pub seen_updates: Vec<(String, String, i64)>,
    pub new_post_alerts: Vec<(AlertEvent, SquarePost)>,
}

pub fn matches_watched_creator(post: &SquarePost, creator: &WatchedSquareCreatorRecord) -> bool {
    let cid = creator.author_id.trim();
    let c_uname = creator.username.trim();
    let c_name = creator.author_name.trim();

    (!cid.is_empty()
        && (post.author_id.eq_ignore_ascii_case(cid)
            || post.username.eq_ignore_ascii_case(cid)
            || post.author_name.eq_ignore_ascii_case(cid)))
        || (!c_uname.is_empty() && post.username.eq_ignore_ascii_case(c_uname))
        || (!c_name.is_empty() && post.author_name.eq_ignore_ascii_case(c_name))
}

fn is_url_like_target(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("//")
        || lower.starts_with('/')
        || lower.starts_with("www.")
        || lower.starts_with("mailto:")
}

fn find_balanced_paren_end(s: &str) -> Option<usize> {
    let mut depth = 0usize;
    let bytes = s.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'\n' && bytes.get(idx + 1) == Some(&b'\n') {
            return None;
        }
        if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(idx);
            }
        }
    }
    None
}

fn is_known_square_widget_kind(kind: &str) -> bool {
    matches!(
        kind,
        "alpha"
            | "spot"
            | "future"
            | "futures"
            | "margin"
            | "convert"
            | "earn"
            | "stock"
            | "web3"
            | "token"
            | "coin"
            | "ct"
            | "perps"
            | "dex"
            | "nft"
            | "pool"
            | "launchpool"
            | "megadrop"
            | "airdrop"
            | "wallet"
            | "defi"
            | "campaign"
    )
}

fn looks_like_square_widget_payload(payload: &str) -> bool {
    let up = payload.to_ascii_uppercase();
    if let Some(hex_start) = up.find("0X") {
        let prefix = &up[..hex_start];
        let hex_part = &up[hex_start + 2..];
        if !prefix.is_empty()
            && prefix.chars().all(|c| c.is_ascii_digit())
            && hex_part.len() >= 12
            && hex_part.chars().all(|c| c.is_ascii_hexdigit())
        {
            return true;
        }
    }
    if up.starts_with("CT_") && up.len() > 4 && up[3..].chars().any(|c| c.is_ascii_digit()) {
        return true;
    }
    for quote in ["USDT", "USDC", "FDUSD", "BUSD"] {
        if let Some(base) = up.strip_suffix(quote) {
            if (2..=15).contains(&base.len()) && base.chars().all(|c| c.is_ascii_alphanumeric()) {
                return true;
            }
        }
    }
    false
}

fn try_parse_square_widget_tag(raw: &str, start_idx: usize) -> Option<(usize, Option<String>)> {
    if !raw[start_idx..].starts_with('{') {
        return None;
    }
    let rel_close_brace = raw[start_idx + 1..].find('}')?;
    let close_brace = start_idx + 1 + rel_close_brace;
    if raw.as_bytes().get(close_brace + 1) != Some(&b'(') {
        return None;
    }
    let kind = &raw[start_idx + 1..close_brace];
    let kind_len = kind.len();
    if !(2..=21).contains(&kind_len)
        || !kind.as_bytes()[0].is_ascii_alphabetic()
        || !kind
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }

    let rel_close_paren = raw[close_brace + 2..].find(')')?;
    let close_paren = close_brace + 2 + rel_close_paren;
    let payload = raw[close_brace + 2..close_paren].trim();
    if payload.is_empty() || payload.chars().any(char::is_whitespace) {
        return None;
    }

    let kind_lower = kind.to_ascii_lowercase();
    if !is_known_square_widget_kind(&kind_lower) && !looks_like_square_widget_payload(payload) {
        return None;
    }

    let line_start = raw[..start_idx].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let before_on_line = &raw[line_start..start_idx];
    let line_end = raw[close_paren + 1..]
        .find('\n')
        .map(|p| close_paren + 1 + p)
        .unwrap_or(raw.len());
    let after_on_line = &raw[close_paren + 1..line_end];

    let standalone_line = before_on_line.chars().all(|c| c == ' ' || c == '\t')
        && after_on_line.chars().all(|c| c == ' ' || c == '\t');
    if standalone_line {
        let next_idx = if line_end < raw.len() {
            line_end + 1
        } else {
            raw.len()
        };
        return Some((next_idx, None));
    }

    let replacement = if matches!(
        kind_lower.as_str(),
        "spot" | "future" | "futures" | "margin" | "convert" | "perps"
    ) {
        let upper = payload.to_ascii_uppercase();
        let base = ["USDT", "USDC", "FDUSD", "BUSD"]
            .iter()
            .find_map(|q| upper.strip_suffix(q).filter(|b| !b.is_empty()))
            .unwrap_or(&upper);
        if (2..=15).contains(&base.len()) && base.chars().all(|c| c.is_ascii_alphanumeric()) {
            Some(format!("${base}"))
        } else {
            None
        }
    } else {
        None
    };

    Some((close_paren + 1, replacement))
}

pub fn strip_markdown_links(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;

    while i < raw.len() {
        let rest = &raw[i..];
        if rest.starts_with('{') {
            if let Some((end_idx, replacement)) = try_parse_square_widget_tag(raw, i) {
                if let Some(text) = replacement {
                    out.push_str(&text);
                } else if !out.is_empty()
                    && !out.ends_with(char::is_whitespace)
                    && end_idx < raw.len()
                    && !raw[end_idx..].starts_with(char::is_whitespace)
                {
                    out.push(' ');
                }
                i = end_idx;
                continue;
            }
        }
        let is_image = rest.starts_with("![");
        let bracket_start = if is_image { i + 1 } else { i };

        if (is_image || rest.starts_with('[')) && raw[bracket_start..].starts_with('[') {
            if let Some(rel_close) = raw[bracket_start + 1..].find(']') {
                let bracket_close = bracket_start + 1 + rel_close;
                let label = &raw[bracket_start + 1..bracket_close];
                if !label.contains('[') && !label.contains("\n\n") {
                    let mut after = &raw[bracket_close + 1..];
                    let mut seen_nl = false;
                    while let Some(first) = after.chars().next() {
                        if first == ' ' || first == '\t' {
                            after = &after[first.len_utf8()..];
                        } else if (first == '\r' || first == '\n') && !seen_nl {
                            after = after
                                .strip_prefix("\r\n")
                                .unwrap_or_else(|| &after[first.len_utf8()..]);
                            seen_nl = true;
                        } else {
                            break;
                        }
                    }
                    if after.starts_with('(') {
                        if let Some(paren_end) = find_balanced_paren_end(after) {
                            let target = after[1..paren_end].trim();
                            if is_url_like_target(target) {
                                let clean_label =
                                    label.split_whitespace().collect::<Vec<_>>().join(" ");
                                if is_image {
                                    if !clean_label.is_empty()
                                        && !clean_label.eq_ignore_ascii_case("image")
                                        && !clean_label.eq_ignore_ascii_case("img")
                                    {
                                        out.push_str(&format!("[图片: {clean_label}]"));
                                    }
                                } else if target.to_ascii_lowercase().contains("/square/profile/") {
                                    if !clean_label.starts_with('@') {
                                        out.push('@');
                                    }
                                    out.push_str(&clean_label);
                                } else {
                                    out.push_str(&clean_label);
                                }
                                i = raw.len() - after[paren_end + 1..].len();
                                continue;
                            }
                        }
                    }
                }
            }
        }

        if let Some(ch) = rest.chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    out
}

fn summarize_post_for_alert(post: &SquarePost) -> String {
    let raw = post
        .title
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&post.body);
    let cleaned = strip_markdown_links(raw);
    let compact: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let clipped: String = compact.chars().take(90).collect();
    if compact.chars().count() > 90 {
        format!("{clipped}…")
    } else if clipped.is_empty() {
        "点击查看广场新动态全文与评论".to_string()
    } else {
        clipped
    }
}

fn compare_post_ids(a: &str, b: &str) -> std::cmp::Ordering {
    let ta = a.trim();
    let tb = b.trim();
    match (ta.parse::<u128>(), tb.parse::<u128>()) {
        (Ok(na), Ok(nb)) => na.cmp(&nb),
        _ => ta.cmp(tb),
    }
}

fn record_seen_at_newest(
    seen_ids_by_author: Option<&mut HashMap<String, (i64, HashSet<String>)>>,
    author_id: &str,
    newest_sec: i64,
    ids: &[&SquarePost],
) {
    if let Some(map) = seen_ids_by_author {
        let entry = map
            .entry(author_id.to_string())
            .or_insert_with(|| (newest_sec, HashSet::new()));
        if newest_sec > entry.0 {
            entry.0 = newest_sec;
            entry.1.clear();
        }
        if newest_sec >= entry.0 {
            for p in ids {
                if p.published_at_sec == newest_sec {
                    entry.1.insert(p.id.clone());
                }
            }
        }
    }
}

pub fn detect_new_square_posts(
    creators: &[WatchedSquareCreatorRecord],
    posts: &[SquarePost],
    now_ms: i64,
) -> SquarePollDiff {
    detect_new_square_posts_with_seen(creators, posts, now_ms, None)
}

pub(crate) fn detect_new_square_posts_with_seen(
    creators: &[WatchedSquareCreatorRecord],
    posts: &[SquarePost],
    now_ms: i64,
    mut seen_ids_by_author: Option<&mut HashMap<String, (i64, HashSet<String>)>>,
) -> SquarePollDiff {
    let mut diff = SquarePollDiff::default();

    for creator in creators {
        let mut matching: Vec<&SquarePost> = posts
            .iter()
            .filter(|p| matches_watched_creator(p, creator))
            .collect();
        if matching.is_empty() {
            continue;
        }
        matching.sort_by(|a, b| {
            b.published_at_sec
                .cmp(&a.published_at_sec)
                .then_with(|| compare_post_ids(&b.id, &a.id))
        });

        let newest = matching[0];

        match creator.last_seen_post_ts {
            None => {
                // Silent baseline hydration on first sight: never fire stale alerts for historical posts.
                record_seen_at_newest(
                    seen_ids_by_author.as_deref_mut(),
                    &creator.author_id,
                    newest.published_at_sec,
                    &matching,
                );
                diff.seen_updates.push((
                    creator.author_id.clone(),
                    newest.id.clone(),
                    newest.published_at_sec,
                ));
            }
            Some(prev_ts) => {
                let mut newer: Vec<&SquarePost> = {
                    let seen_at_prev_ts = seen_ids_by_author
                        .as_deref()
                        .and_then(|m| m.get(&creator.author_id))
                        .filter(|(ts, _)| *ts == prev_ts)
                        .map(|(_, set)| set);
                    matching
                        .iter()
                        .copied()
                        .filter(|p| {
                            if creator.last_seen_post_id.as_deref() == Some(p.id.as_str()) {
                                return false;
                            }
                            if p.published_at_sec > prev_ts {
                                return true;
                            }
                            if p.published_at_sec == prev_ts {
                                if let Some(seen_set) = seen_at_prev_ts {
                                    return !seen_set.contains(&p.id);
                                }
                                return creator
                                    .last_seen_post_id
                                    .as_deref()
                                    .is_some_and(|pid| {
                                        compare_post_ids(&p.id, pid) == std::cmp::Ordering::Greater
                                    });
                            }
                            false
                        })
                        .collect()
                };
                if newer.is_empty() {
                    record_seen_at_newest(
                        seen_ids_by_author.as_deref_mut(),
                        &creator.author_id,
                        newest.published_at_sec,
                        &matching,
                    );
                    continue;
                }
                record_seen_at_newest(
                    seen_ids_by_author.as_deref_mut(),
                    &creator.author_id,
                    newest.published_at_sec,
                    &matching,
                );
                diff.seen_updates.push((
                    creator.author_id.clone(),
                    newest.id.clone(),
                    newest.published_at_sec,
                ));
                if !creator.alerts_enabled {
                    continue;
                }
                newer.truncate(4);
                for post in newer {
                    let severity = if creator.phone_call_enabled {
                        AlertSeverity::CriticalPhone
                    } else {
                        AlertSeverity::Important
                    };
                    let ts_ms = if post.published_at_sec > 0 {
                        match post.published_at_sec.checked_mul(1_000) {
                            Some(ms) => ms,
                            None => {
                                eprintln!(
                                    "[bcm-app] square_poller timestamp overflow for post_id={} author_id={} published_at_sec={}; falling back to now_ms",
                                    post.id, creator.author_id, post.published_at_sec
                                );
                                now_ms
                            }
                        }
                    } else {
                        now_ms
                    };
                    let ev = AlertEvent {
                        id: format!("sq-{}-{}", creator.author_id, post.id),
                        category: AlertCategory::SquarePost,
                        severity,
                        cooldown_key: format!("square:{}:{}", creator.author_id, post.id),
                        title: format!("[币安广场] {} 发布新动态", post.author_name),
                        summary: summarize_post_for_alert(post),
                        symbol: post.coin_tags.first().map(|c| c.futures_symbol.clone()),
                        timestamp_ms: ts_ms,
                    };
                    diff.new_post_alerts.push((ev, post.clone()));
                }
            }
        }
    }

    diff
}

fn current_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub(crate) fn apply_square_seen_fallback(
    creators: &mut [WatchedSquareCreatorRecord],
    seen_fallback: &HashMap<String, (String, i64)>,
) {
    for c in creators.iter_mut() {
        if let Some((fb_id, fb_ts)) = seen_fallback.get(&c.author_id) {
            if fb_ts >= &c.last_seen_post_ts.unwrap_or(0) {
                c.last_seen_post_id = Some(fb_id.clone());
                c.last_seen_post_ts = Some(*fb_ts);
            }
        }
    }
}

pub(crate) fn persist_square_seen_updates_with_fallback(
    storage: &bcm_storage::Storage,
    seen_fallback: &mut HashMap<String, (String, i64)>,
    updates: &[(String, String, i64)],
) -> Vec<String> {
    if updates.is_empty() {
        return Vec::new();
    }
    match storage.update_watched_square_creators_seen_batch(updates) {
        Ok(_) => {
            for (author_id, _, _) in updates {
                seen_fallback.remove(author_id);
            }
            Vec::new()
        }
        Err(err) => {
            eprintln!(
                "[bcm-app] square_poller failed to batch-persist {} seen state(s): {err}",
                updates.len()
            );
            bcm_storage::log_event(
                bcm_storage::LogLevel::Error,
                "square_poller",
                &format!("failed to batch-persist {} seen state(s): {err}", updates.len()),
            );
            for (author_id, post_id, post_ts) in updates {
                seen_fallback.insert(author_id.clone(), (post_id.clone(), *post_ts));
            }
            vec![format!("batch({} creators): {err}", updates.len())]
        }
    }
}

pub fn square_poller_throttle_backoff(ip_banned: bool, rate_limited: bool) -> Option<Duration> {
    if ip_banned {
        Some(Duration::from_secs(90))
    } else if rate_limited {
        Some(Duration::from_secs(45))
    } else {
        None
    }
}

pub(crate) fn build_square_poller_queries() -> [SquareFeedQuery; 3] {
    [
        SquareFeedQuery {
            tab: SquareFeedTab::Discover,
            page_index: 1,
            page_size: 12,
            coin: None,
        },
        SquareFeedQuery {
            tab: SquareFeedTab::Discover,
            page_index: 2,
            page_size: 12,
            coin: None,
        },
        SquareFeedQuery {
            tab: SquareFeedTab::News,
            page_index: 1,
            page_size: 12,
            coin: None,
        },
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SquarePollHealth {
    pub live_ok_count: usize,
    pub all_live_failed: bool,
}

pub(crate) fn evaluate_square_poll_health(
    p1: (bool, bool),
    p2: (bool, bool),
    news: (bool, bool),
) -> SquarePollHealth {
    let live_ok_count = [p1, p2, news]
        .into_iter()
        .filter(|&(ok, from_cache)| ok && !from_cache)
        .count();
    SquarePollHealth {
        live_ok_count,
        all_live_failed: live_ok_count == 0,
    }
}

pub(crate) struct SquarePollOutcome {
    pub run_detection: bool,
    pub mark_poll_failed: bool,
}

pub(crate) fn evaluate_square_poll_outcome(
    dedup_is_empty: bool,
    health: &SquarePollHealth,
    has_any_err: bool,
) -> SquarePollOutcome {
    // Only treat the round as failed when at least one request errored AND no live page succeeded;
    // when all pages returned Ok from the 15s cache (has_any_err == false), detection must still run.
    let mark_poll_failed = dedup_is_empty || (health.all_live_failed && has_any_err);
    let run_detection = !dedup_is_empty;
    SquarePollOutcome {
        run_detection,
        mark_poll_failed,
    }
}

pub fn spawn_square_monitor_poller(app: AppHandle, state: Arc<AppCoreState>) {
    let app_worker = app.clone();
    let state_worker = state.clone();
    crate::spawn_supervised_worker("square-poller", Some(app), state, move || {
        let app = app_worker.clone();
        let state = state_worker.clone();
        async move {
            let startup_epoch = state.network_epoch();
            let _ = state
                .sleep_until_timeout_or_network_epoch(Duration::from_secs(5), startup_epoch)
                .await;
            let mut seen_fallback: HashMap<String, (String, i64)> = HashMap::new();
            let mut seen_ids_by_author: HashMap<String, (i64, HashSet<String>)> = HashMap::new();
            let mut last_poll_failed = false;

            loop {
                if state.shutdown.is_cancelled() {
                    break;
                }

            let poll_epoch = state.network_epoch();
            let storage_for_list = state.active_storage();
            let creators_res = tokio::task::spawn_blocking(move || {
                storage_for_list.list_watched_square_creators()
            })
            .await;
            let mut creators = match creators_res {
                Ok(Ok(c)) => c,
                Ok(Err(err)) => {
                    eprintln!("[bcm-app] square_poller failed to list watched creators: {err}");
                    let _ = state
                        .sleep_until_timeout_or_network_epoch(Duration::from_secs(30), poll_epoch)
                        .await;
                    continue;
                }
                Err(err) => {
                    eprintln!("[bcm-app] square_poller list creators task panicked: {err}");
                    let _ = state
                        .sleep_until_timeout_or_network_epoch(Duration::from_secs(30), poll_epoch)
                        .await;
                    continue;
                }
            };
            if creators.is_empty() {
                seen_fallback.clear();
                seen_ids_by_author.clear();
                if last_poll_failed {
                    last_poll_failed = false;
                    let _ = app.emit(
                        "poller-sync-status",
                        PollerSyncStatus::ok(PollerSyncSource::Square, current_epoch_ms()),
                    );
                }
                let _ = state
                    .sleep_until_timeout_or_network_epoch(Duration::from_secs(30), poll_epoch)
                    .await;
                continue;
            }
            let watched_author_ids: HashSet<&str> =
                creators.iter().map(|c| c.author_id.as_str()).collect();
            seen_ids_by_author.retain(|aid, _| watched_author_ids.contains(aid.as_str()));
            apply_square_seen_fallback(&mut creators, &seen_fallback);

            let poll_epoch = state.network_epoch();
            let client = state.square_client().await;
            let [p1_query, p2_query, news_query] = build_square_poller_queries();
            let feed_max_age_ms = if last_poll_failed { 0 } else { 15_000 };
            let net_notified = state.network_epoch_notify.notified();
            tokio::pin!(net_notified);
            net_notified.as_mut().enable();
            if state.network_epoch() != poll_epoch {
                continue;
            }
            let (p1_res, p2_res, news_res) = tokio::select! {
                _ = state.shutdown.cancelled() => break,
                _ = &mut net_notified => continue,
                joined = async {
                    tokio::join!(
                        state.get_or_fetch_square_feed_with_client_and_source(
                            &client,
                            &p1_query,
                            feed_max_age_ms
                        ),
                        state.get_or_fetch_square_feed_with_client_and_source(
                            &client,
                            &p2_query,
                            feed_max_age_ms
                        ),
                        state.get_or_fetch_square_feed_with_client_and_source(
                            &client,
                            &news_query,
                            feed_max_age_ms
                        ),
                    )
                } => joined,
            };

            if state.network_epoch() != poll_epoch {
                continue;
            }

            let unpack = |res: Result<(bcm_binance::SquareFeedPage, bool), bcm_binance::BinanceNetError>| match res {
                Ok((page, from_cache)) => (from_cache, Ok(page)),
                Err(err) => (false, Err(err)),
            };
            let (p1_from_cache, p1) = unpack(p1_res);
            let (p2_from_cache, p2) = unpack(p2_res);
            let (news_from_cache, news) = unpack(news_res);

            let mut ip_banned = false;
            let mut rate_limited = false;
            let mut first_err: Option<String> = None;
            for res in [&p1, &p2, &news] {
                if let Err(err) = res {
                    if first_err.is_none() {
                        first_err = Some(err.to_string());
                    }
                    if err.is_ip_banned() {
                        ip_banned = true;
                    } else if err.is_rate_limited() {
                        rate_limited = true;
                    }
                }
            }

            let health = evaluate_square_poll_health(
                (p1.is_ok(), p1_from_cache),
                (p2.is_ok(), p2_from_cache),
                (news.is_ok(), news_from_cache),
            );

            let mut dedup: HashMap<String, SquarePost> = HashMap::new();
            let p2_needs_p3 = !ip_banned
                && !rate_limited
                && !p2_from_cache
                && p2.as_ref().is_ok_and(|page| page.has_more);
            for page in [p1, p2, news].into_iter().flatten() {
                for post in page.posts {
                    dedup.entry(post.id.clone()).or_insert(post);
                }
            }
            if p2_needs_p3 {
                let p3_query = SquareFeedQuery {
                    tab: SquareFeedTab::Discover,
                    page_index: 3,
                    page_size: p2_query.page_size,
                    coin: None,
                };
                if let Ok((p3_page, _)) = state
                    .get_or_fetch_square_feed_with_client_and_source(
                        &client,
                        &p3_query,
                        feed_max_age_ms,
                    )
                    .await
                {
                    for post in p3_page.posts {
                        dedup.entry(post.id.clone()).or_insert(post);
                    }
                }
            }
            let outcome = evaluate_square_poll_outcome(
                dedup.is_empty(),
                &health,
                first_err.is_some(),
            );
            if outcome.run_detection {
                let combined: Vec<SquarePost> = dedup.into_values().collect();

                if state.network_epoch() != poll_epoch {
                    continue;
                }

                let diff = detect_new_square_posts_with_seen(
                    &creators,
                    &combined,
                    current_epoch_ms(),
                    Some(&mut seen_ids_by_author),
                );
                if !diff.seen_updates.is_empty() {
                    let storage_for_seen = state.active_storage();
                    let updates = diff.seen_updates.clone();
                    let mut fb_moved = std::mem::take(&mut seen_fallback);
                    if let Ok(fb_back) = tokio::task::spawn_blocking(move || {
                        let _ = persist_square_seen_updates_with_fallback(
                            &storage_for_seen,
                            &mut fb_moved,
                            &updates,
                        );
                        fb_moved
                    })
                    .await
                    {
                        seen_fallback = fb_back;
                    }
                }

                for (ev, post) in diff.new_post_alerts {
                    let _ = app.emit("square-new-post", &post);
                    present_alert_on_host(&app, &state, &ev, true);
                    state.spawn_alert_dispatch(ev);
                }
            }
            if outcome.mark_poll_failed {
                if let Some(err_msg) = first_err {
                    let status_payload = PollerSyncStatus::failure(
                        PollerSyncSource::Square,
                        &err_msg,
                        current_epoch_ms(),
                    );
                    let safe_err_msg = status_payload.error.as_deref().unwrap_or("");
                    if !last_poll_failed {
                        eprintln!("[bcm-app] square_poller feed fetch failed: {safe_err_msg}");
                        bcm_storage::log_event(
                            bcm_storage::LogLevel::Warn,
                            "square_poller",
                            &format!("feed fetch failed: {safe_err_msg}"),
                        );
                    }
                    last_poll_failed = true;
                    let _ = app.emit("poller-sync-status", status_payload);
                }
                let wait = square_poller_throttle_backoff(ip_banned, rate_limited)
                    .unwrap_or(Duration::from_secs(30));
                let _ = state
                    .sleep_until_timeout_or_network_epoch(wait, poll_epoch)
                    .await;
                continue;
            }
            if last_poll_failed {
                last_poll_failed = false;
                let _ = app.emit(
                    "poller-sync-status",
                    PollerSyncStatus::ok(PollerSyncSource::Square, current_epoch_ms()),
                );
            }

            let wait = square_poller_throttle_backoff(ip_banned, rate_limited)
                .unwrap_or(Duration::from_secs(30));
            let _ = state
                .sleep_until_timeout_or_network_epoch(wait, poll_epoch)
                .await;
        }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use bcm_binance::SquareCoinTag;

    fn sample_post(id: &str, author_id: &str, ts: i64) -> SquarePost {
        SquarePost {
            id: id.into(),
            card_type: "BUZZ_SHORT".into(),
            is_long_article: false,
            title: None,
            body: format!("突破 $BTCUSDT 关键阻力位 {id}"),
            author_id: author_id.into(),
            username: "ChiefTrader".into(),
            author_name: "首席操盘手".into(),
            author_avatar: None,
            author_verified: true,
            author_verification_type: 2,
            published_at_sec: ts,
            images: vec![],
            coin_tags: vec![SquareCoinTag {
                code: "BTC".into(),
                futures_symbol: "BTCUSDT".into(),
                price: Some("96420.5".into()),
                price_change_pct: Some(3.41),
                logo_url: None,
            }],
            hashtags: vec![],
            futures_share: None,
            quote_post: None,
            like_count: 10,
            comment_count: 2,
            quote_count: 0,
            share_count: 0,
            view_count: 500,
            web_link: None,
        }
    }

    #[test]
    fn test_square_poller_hydrates_silently_then_alerts_only_strictly_newer_posts() {
        let mut creator = WatchedSquareCreatorRecord {
            author_id: "UID_CHIEF".into(),
            username: "ChiefTrader".into(),
            author_name: "首席操盘手".into(),
            avatar_url: None,
            alerts_enabled: true,
            phone_call_enabled: false,
            last_seen_post_id: None,
            last_seen_post_ts: None,
            added_at_ms: 1000,
        };

        let old_post = sample_post("post-100", "UID_CHIEF", 1_796_000_100);
        let first_diff = detect_new_square_posts(
            std::slice::from_ref(&creator),
            std::slice::from_ref(&old_post),
            1_796_000_200_000,
        );
        assert!(
            first_diff.new_post_alerts.is_empty(),
            "Initial hydration must record baseline silently without firing stale alerts"
        );
        assert_eq!(
            first_diff.seen_updates,
            vec![("UID_CHIEF".into(), "post-100".into(), 1_796_000_100)]
        );

        // Apply baseline
        creator.last_seen_post_id = Some("post-100".into());
        creator.last_seen_post_ts = Some(1_796_000_100);

        // Re-seeing old_post emits 0 alerts
        let same_diff = detect_new_square_posts(&[creator.clone()], &[old_post], 1_796_000_300_000);
        assert!(same_diff.new_post_alerts.is_empty());

        // New post strictly newer than baseline triggers SquarePost alert with BTCUSDT symbol
        let new_post = sample_post("post-200", "UID_CHIEF", 1_796_000_500);
        let next_diff = detect_new_square_posts(&[creator], &[new_post], 1_796_000_600_000);
        assert_eq!(next_diff.new_post_alerts.len(), 1);
        let (ev, _) = &next_diff.new_post_alerts[0];
        assert_eq!(ev.category, AlertCategory::SquarePost);
        assert_eq!(ev.severity, AlertSeverity::Important);
        assert_eq!(ev.symbol.as_deref(), Some("BTCUSDT"));
        assert!(ev.title.contains("首席操盘手"));
    }

    #[test]
    fn test_summarize_post_for_alert_strips_markdown_links() {
        let mut post = sample_post("post-md", "UID_CHIEF", 1_796_000_500);
        post.body = "Watch [Ivan Labrie](https://www.binance.com/en/square/profile/ivan_labrie) and [FOMC Note](https://www.binance.com/en/square/post/999) now.".into();
        let summary = summarize_post_for_alert(&post);
        assert!(
            summary.contains("@Ivan Labrie") && summary.contains("FOMC Note"),
            "unexpected summary: {summary}"
        );
        assert!(
            !summary.contains("https://") && !summary.contains("]("),
            "raw markdown link leaked into alert summary: {summary}"
        );
    }

    #[test]
    fn test_summarize_post_for_alert_strips_widget_tags() {
        let mut post = sample_post("post-widget", "UID_CHIEF", 1_796_000_500);
        post.body = "Watch {alpha}(560xaa036928c9c0df07d525b55ea8ee690bb5a628c1) and long {future}(EDENUSDT) now.\n\n{spot}(XRPUSDT)".into();
        let summary = summarize_post_for_alert(&post);
        assert_eq!(summary, "Watch and long $EDEN now.");
    }

    #[test]
    fn test_square_poller_seen_write_failure_prevents_duplicate_alerts_on_next_tick() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("square_seen_err.sqlite3");
        let storage = bcm_storage::Storage::open(
            &db_path,
            bcm_storage::platform_cipher_for_db(&db_path).expect("cipher"),
        )
        .expect("open storage");

        let creator = WatchedSquareCreatorRecord {
            author_id: "UID_CHIEF".into(),
            username: "ChiefTrader".into(),
            author_name: "首席操盘手".into(),
            avatar_url: None,
            alerts_enabled: true,
            phone_call_enabled: true,
            last_seen_post_id: Some("post-100".into()),
            last_seen_post_ts: Some(1_796_000_100),
            added_at_ms: 1_000,
        };
        storage
            .upsert_watched_square_creator(&creator)
            .expect("seed creator");

        let raw_conn = rusqlite::Connection::open(&db_path).expect("raw sqlite");
        raw_conn
            .execute_batch(
                "CREATE TRIGGER fail_square_seen BEFORE UPDATE ON watched_square_creators BEGIN SELECT RAISE(ABORT, 'disk write simulated error'); END;",
            )
            .expect("create trigger");

        let new_post = sample_post("post-200", "UID_CHIEF", 1_796_000_500);
        let mut seen_fallback: HashMap<String, (String, i64)> = HashMap::new();

        // Tick 1: emits 1 alert and attempts DB update, which fails -> recorded in seen_fallback
        let mut creators_tick1 = storage.list_watched_square_creators().expect("list tick 1");
        apply_square_seen_fallback(&mut creators_tick1, &seen_fallback);
        let diff1 = detect_new_square_posts(
            &creators_tick1,
            std::slice::from_ref(&new_post),
            1_796_000_600_000,
        );
        assert_eq!(diff1.new_post_alerts.len(), 1);
        let errs = persist_square_seen_updates_with_fallback(
            &storage,
            &mut seen_fallback,
            &diff1.seen_updates,
        );
        assert_eq!(errs.len(), 1, "DB write failure must be surfaced and logged");
        assert!(seen_fallback.contains_key("UID_CHIEF"));

        // Tick 2: DB still has stale post-100, but apply_square_seen_fallback prevents duplicate alert
        let mut creators_tick2 = storage.list_watched_square_creators().expect("list tick 2");
        apply_square_seen_fallback(&mut creators_tick2, &seen_fallback);
        let diff2 = detect_new_square_posts(&creators_tick2, &[new_post], 1_796_000_630_000);
        assert!(
            diff2.new_post_alerts.is_empty(),
            "in-memory seen fallback must block duplicate alerts when DB update failed"
        );
    }

    #[test]
    fn test_square_poller_throttle_backoff_prioritizes_ip_ban_over_rate_limit() {
        assert_eq!(
            square_poller_throttle_backoff(true, true),
            Some(Duration::from_secs(90))
        );
        assert_eq!(
            square_poller_throttle_backoff(false, true),
            Some(Duration::from_secs(45))
        );
        assert_eq!(square_poller_throttle_backoff(false, false), None);
    }

    #[test]
    fn test_square_poller_queries_use_consistent_page_size_for_discover_p1_and_p2() {
        let [p1, p2, news] = build_square_poller_queries();
        assert_eq!(p1.tab, SquareFeedTab::Discover);
        assert_eq!(p1.page_index, 1);
        assert_eq!(p2.tab, SquareFeedTab::Discover);
        assert_eq!(p2.page_index, 2);
        assert_eq!(
            p1.page_size, p2.page_size,
            "Discover p1 and p2 must share identical page_size so posts 13..20 are never skipped"
        );
        assert_eq!(p1.page_size, 12);
        assert_eq!(news.tab, SquareFeedTab::News);
        assert_eq!(news.page_index, 1);
        assert_eq!(news.page_size, 12);
    }

    #[test]
    fn test_evaluate_square_poll_health_does_not_mask_outage_when_p1_hits_cache() {
        let cached_only = evaluate_square_poll_health((true, true), (false, false), (false, false));
        assert_eq!(cached_only.live_ok_count, 0);
        assert!(cached_only.all_live_failed);

        let all_cached = evaluate_square_poll_health((true, true), (true, true), (false, false));
        assert_eq!(all_cached.live_ok_count, 0);
        assert!(all_cached.all_live_failed);

        let partial_live = evaluate_square_poll_health((true, true), (true, false), (false, false));
        assert_eq!(partial_live.live_ok_count, 1);
        assert!(!partial_live.all_live_failed);

        let live_p1_only = evaluate_square_poll_health((true, false), (false, false), (false, false));
        assert_eq!(live_p1_only.live_ok_count, 1);
        assert!(!live_p1_only.all_live_failed);
    }

    #[test]
    fn test_issue_516_same_second_posts_do_not_drop_second_post_or_duplicate() {
        let mut creator = WatchedSquareCreatorRecord {
            author_id: "UID_CHIEF".into(),
            username: "ChiefTrader".into(),
            author_name: "首席操盘手".into(),
            avatar_url: None,
            alerts_enabled: true,
            phone_call_enabled: false,
            last_seen_post_id: Some("396631987394339".into()),
            last_seen_post_ts: Some(1_796_000_100),
            added_at_ms: 1000,
        };

        let first_post = sample_post("396631987394339", "UID_CHIEF", 1_796_000_100);
        let second_post_same_sec = sample_post("396631987394340", "UID_CHIEF", 1_796_000_100);
        let diff = detect_new_square_posts(
            std::slice::from_ref(&creator),
            &[second_post_same_sec.clone(), first_post.clone()],
            1_796_000_105_000,
        );
        assert_eq!(
            diff.new_post_alerts.len(),
            1,
            "second post published within the same second must trigger alert"
        );
        assert_eq!(diff.new_post_alerts[0].1.id, "396631987394340");

        // Next tick after persisting seen state must not re-fire either post
        creator.last_seen_post_id = Some("396631987394340".into());
        creator.last_seen_post_ts = Some(1_796_000_100);
        let diff_next = detect_new_square_posts(
            &[creator],
            &[second_post_same_sec, first_post],
            1_796_000_135_000,
        );
        assert!(
            diff_next.new_post_alerts.is_empty(),
            "already seen same-second posts must not re-alert on subsequent polls"
        );
    }

    #[test]
    fn test_issue_532_square_poller_checked_mul_guards_published_at_sec_overflow() {
        let creator = WatchedSquareCreatorRecord {
            author_id: "UID_CHIEF".into(),
            username: "ChiefTrader".into(),
            author_name: "首席操盘手".into(),
            avatar_url: None,
            alerts_enabled: true,
            phone_call_enabled: false,
            last_seen_post_id: Some("post-100".into()),
            last_seen_post_ts: Some(1_796_000_100),
            added_at_ms: 1000,
        };
        let overflow_post = sample_post("post-overflow", "UID_CHIEF", i64::MAX);
        let now_ms = 1_796_000_500_000_i64;
        let diff = detect_new_square_posts(&[creator], &[overflow_post], now_ms);
        assert_eq!(diff.new_post_alerts.len(), 1);
        assert_eq!(
            diff.new_post_alerts[0].0.timestamp_ms, now_ms,
            "overflowing published_at_sec * 1_000 must fall back to now_ms without panicking or wrapping"
        );
    }

    #[test]
    fn test_issue_541_square_poller_sync_status_sanitizes_error_payload() {
        let win_dir = "Users";
        let unix_dir = "home";
        let raw_err = format!(
            r#"square feed error via socks5h://bob:secret@127.0.0.1:1080 at C:\{win_dir}\bob\cache.db and /{unix_dir}/bob/sq.log"#
        );
        let st = PollerSyncStatus::failure(PollerSyncSource::Square, &raw_err, 1_700_000_000_000);
        assert!(!st.ok);
        let err_text = st.error.as_deref().expect("error payload must be present");
        assert!(
            !err_text.contains("bob")
                && !err_text.contains("secret")
                && !err_text.contains(win_dir)
                && !err_text.contains(unix_dir),
            "square_poller PollerSyncStatus error must redact paths and credentials: {err_text}"
        );
        assert!(err_text.contains("socks5h://***@127.0.0.1:1080"), "got: {err_text}");
    }

    #[test]
    fn test_issue_576_square_poller_15s_cache_hit_without_errors_runs_detection() {
        let all_cached_health =
            evaluate_square_poll_health((true, true), (true, true), (true, true));
        assert!(all_cached_health.all_live_failed);
        let outcome = evaluate_square_poll_outcome(false, &all_cached_health, false);
        assert!(
            outcome.run_detection,
            "15s cache hit with zero errors must still run new-post detection"
        );
        assert!(
            !outcome.mark_poll_failed,
            "15s cache hit with zero errors must not mark square poller as failed"
        );

        let partial_cached_health =
            evaluate_square_poll_health((true, true), (false, false), (false, false));
        let partial_outcome = evaluate_square_poll_outcome(false, &partial_cached_health, true);
        assert!(partial_outcome.run_detection);
        assert!(partial_outcome.mark_poll_failed);

        let empty_outcome = evaluate_square_poll_outcome(true, &partial_cached_health, true);
        assert!(!empty_outcome.run_detection);
        assert!(empty_outcome.mark_poll_failed);
    }
}
