//! Trade win-rate attribution & sanitized CSV/JSON review export helpers.

use crate::backtest::SimulatedTrade;
use crate::onchain::ClosedMemeTrade;
use bcm_core::{deserialize_unit_enum_with_fallback, sanitize_error_for_ui, PositionSideLabel};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[cfg(feature = "ts-export")]
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct TradeAttributionBucket {
    pub key: String,
    pub label: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub total_trades: usize,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub wins: usize,
    pub win_rate_pct: f64,
    pub net_pnl_usdt: f64,
    pub avg_pnl_usdt: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct TradeAttributionSummary {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub total_trades: usize,
    pub overall_win_rate_pct: f64,
    pub total_net_pnl_usdt: f64,
    pub by_close_reason: Vec<TradeAttributionBucket>,
    pub by_holding_duration: Vec<TradeAttributionBucket>,
    pub by_session_utc: Vec<TradeAttributionBucket>,
    pub by_side: Vec<TradeAttributionBucket>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum TradeReviewExportKind {
    #[default]
    StrategyClosedTrades,
    MemeClosedTrades,
    BacktestTrades,
    AlertLogs,
}

impl<'de> Deserialize<'de> for TradeReviewExportKind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_unit_enum_with_fallback(
            deserializer,
            &[
                ("StrategyClosedTrades", Self::StrategyClosedTrades),
                ("MemeClosedTrades", Self::MemeClosedTrades),
                ("BacktestTrades", Self::BacktestTrades),
                ("AlertLogs", Self::AlertLogs),
            ],
            Self::StrategyClosedTrades,
            "TradeReviewExportKind",
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum TradeReviewExportFormat {
    #[default]
    Csv,
    Json,
}

impl<'de> Deserialize<'de> for TradeReviewExportFormat {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_unit_enum_with_fallback(
            deserializer,
            &[("Csv", Self::Csv), ("Json", Self::Json)],
            Self::Csv,
            "TradeReviewExportFormat",
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct TradeReviewExportResult {
    pub filename: String,
    pub mime_type: String,
    pub content: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub record_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AlertReviewRecord {
    pub id: String,
    pub category: String,
    pub severity: String,
    pub symbol: String,
    pub title: String,
    pub summary: String,
    pub timestamp_ms: i64,
    pub delivered_channels: Vec<String>,
}

struct BucketAcc {
    label: String,
    total: usize,
    wins: usize,
    net_pnl: f64,
}

fn push_bucket_sample(
    map: &mut BTreeMap<String, BucketAcc>,
    key: &str,
    label: &str,
    pnl_usdt: f64,
) {
    let entry = map.entry(key.to_string()).or_insert_with(|| BucketAcc {
        label: label.to_string(),
        total: 0,
        wins: 0,
        net_pnl: 0.0,
    });
    entry.total += 1;
    if pnl_usdt.is_finite() && pnl_usdt > 0.0 {
        entry.wins += 1;
    }
    if pnl_usdt.is_finite() {
        entry.net_pnl += pnl_usdt;
    }
}

fn finalize_buckets(map: BTreeMap<String, BucketAcc>) -> Vec<TradeAttributionBucket> {
    map.into_iter()
        .map(|(key, acc)| {
            let win_rate = if acc.total > 0 {
                (acc.wins as f64 / acc.total as f64) * 100.0
            } else {
                0.0
            };
            let avg_pnl = if acc.total > 0 {
                acc.net_pnl / acc.total as f64
            } else {
                0.0
            };
            TradeAttributionBucket {
                key,
                label: acc.label,
                total_trades: acc.total,
                wins: acc.wins,
                win_rate_pct: win_rate,
                net_pnl_usdt: acc.net_pnl,
                avg_pnl_usdt: avg_pnl,
            }
        })
        .collect()
}

fn classify_holding_duration(opened_at_ms: i64, closed_at_ms: i64) -> (&'static str, &'static str) {
    let dur_ms = (closed_at_ms - opened_at_ms).max(0);
    let one_hour = 3_600_000;
    if dur_ms < one_hour {
        ("1_under_1h", "< 1小时 (短线)")
    } else if dur_ms < 4 * one_hour {
        ("2_1h_4h", "1–4小时 (波段)")
    } else if dur_ms < 24 * one_hour {
        ("3_4h_24h", "4–24小时 (隔夜)")
    } else {
        ("4_over_24h", ">= 24小时 (趋势)")
    }
}

fn classify_utc_session(opened_at_ms: i64) -> (&'static str, &'static str) {
    let day_ms = opened_at_ms.rem_euclid(86_400_000);
    let hour_utc = (day_ms / 3_600_000) as u32;
    if hour_utc < 8 {
        ("1_asia", "亚盘 00–08 UTC")
    } else if hour_utc < 16 {
        ("2_europe", "欧盘 08–16 UTC")
    } else {
        ("3_us", "美盘 16–24 UTC")
    }
}

fn scrub_embedded_home_paths_in_text(input: &str) -> String {
    let prefixes = ["C:\\Users\\", "c:\\users\\", "C:/Users/", "c:/users/", "/Users/", "/home/"];
    let mut current = input.to_string();
    for prefix in prefixes {
        let mut out = String::with_capacity(current.len());
        let mut rest = current.as_str();
        while let Some(idx) = rest.find(prefix) {
            out.push_str(&rest[..idx]);
            out.push_str("[路径已脱敏]");
            let tail = &rest[idx + prefix.len()..];
            let end_offset = tail
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ',' | ';'))
                .unwrap_or(tail.len());
            rest = &tail[end_offset..];
        }
        out.push_str(rest);
        current = out;
    }
    current
}

fn redact_query_and_header_secrets_in_text(input: &str) -> String {
    let mut current = input.to_string();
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
        let mut out = String::with_capacity(current.len());
        let mut idx = 0;
        let lower = current.to_ascii_lowercase();
        while let Some(rel) = lower[idx..].find(key) {
            let hit = idx + rel;
            let prefix_ok = hit == 0
                || current[..hit]
                    .chars()
                    .next_back()
                    .is_some_and(|c| matches!(c, '?' | '&' | ';' | ' ' | '\t' | '"' | '\''));
            if !prefix_ok {
                out.push_str(&current[idx..hit + key.len()]);
                idx = hit + key.len();
                continue;
            }
            out.push_str(&current[idx..hit + key.len()]);
            out.push_str("[密钥已脱敏]");
            let val_start = hit + key.len();
            let val_end = current[val_start..]
                .find(|c: char| c.is_whitespace() || matches!(c, '&' | '"' | '\'' | ')' | '>' | ';'))
                .map(|o| val_start + o)
                .unwrap_or(current.len());
            idx = val_end;
        }
        out.push_str(&current[idx..]);
        current = out;
    }

    for hdr in ["x-mbx-apikey:", "cg-api-key:", "x-api-key:", "authorization:"] {
        let mut out = String::with_capacity(current.len());
        let mut idx = 0;
        let lower = current.to_ascii_lowercase();
        while let Some(rel) = lower[idx..].find(hdr) {
            let hit = idx + rel;
            out.push_str(&current[idx..hit + hdr.len()]);
            let after = &current[hit + hdr.len()..];
            let ws_len = after.len() - after.trim_start().len();
            out.push_str(&after[..ws_len]);
            out.push_str("[密钥已脱敏]");
            let val_start = hit + hdr.len() + ws_len;
            let val_end = current[val_start..]
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';'))
                .map(|o| val_start + o)
                .unwrap_or(current.len());
            idx = val_end;
        }
        out.push_str(&current[idx..]);
        current = out;
    }
    current
}

fn sanitize_review_text(raw: &str) -> String {
    if raw.trim().is_empty() {
        return String::new();
    }
    let step1 = sanitize_error_for_ui(raw);
    let step2 = scrub_embedded_home_paths_in_text(&step1);
    let base = redact_query_and_header_secrets_in_text(&step2);
    let mut out_tokens = Vec::new();
    let mut redact_next = false;
    for tok in base.split_whitespace() {
        if redact_next {
            out_tokens.push("[密钥已脱敏]".to_string());
            redact_next = false;
            continue;
        }
        let lower = tok.to_ascii_lowercase();
        if lower == "bearer" {
            out_tokens.push(tok.to_string());
            redact_next = true;
            continue;
        }
        let trimmed = tok.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | '(' | ')'));
        if trimmed.to_ascii_lowercase().starts_with("sk-") && trimmed.len() >= 10 {
            out_tokens.push("[密钥已脱敏]".to_string());
            continue;
        }
        if let Some(pos) = lower.find("/hook/") {
            let prefix = &tok[..pos + "/hook/".len()];
            out_tokens.push(format!("{prefix}[webhook已脱敏]"));
            continue;
        }
        out_tokens.push(tok.to_string());
    }
    out_tokens.join(" ")
}

fn normalize_close_reason_bucket(raw: &str) -> (String, String) {
    let s = raw.trim();
    if s.contains("2R") || s.contains("减半") {
        ("2r_partial".into(), "2R 减半保本".into())
    } else if s.contains("止盈") {
        ("take_profit".into(), "止盈目标".into())
    } else if s.contains("止损") {
        ("stop_loss".into(), "止损离场".into())
    } else if s.contains("强平") {
        ("liquidation".into(), "触发强平".into())
    } else if s.contains("熔断") || s.contains("紧急") {
        ("breaker".into(), "风控熔断/全平".into())
    } else if s.is_empty() {
        ("other".into(), "策略信号平仓".into())
    } else {
        ("signal".into(), sanitize_review_text(s))
    }
}

struct AttributionSample<'a> {
    pnl_usdt: f64,
    close_reason: &'a str,
    opened_at_ms: i64,
    closed_at_ms: i64,
    side_key: &'a str,
    side_label: &'a str,
}

fn compute_attribution_from_samples(samples: &[AttributionSample<'_>]) -> TradeAttributionSummary {
    let mut by_reason = BTreeMap::new();
    let mut by_duration = BTreeMap::new();
    let mut by_session = BTreeMap::new();
    let mut by_side = BTreeMap::new();
    let mut total_wins = 0usize;
    let mut total_net_pnl = 0.0_f64;

    for s in samples {
        let pnl = if s.pnl_usdt.is_finite() { s.pnl_usdt } else { 0.0 };
        if pnl > 0.0 {
            total_wins += 1;
        }
        total_net_pnl += pnl;

        let (rk, rl) = normalize_close_reason_bucket(s.close_reason);
        push_bucket_sample(&mut by_reason, &rk, &rl, pnl);

        let (dk, dl) = classify_holding_duration(s.opened_at_ms, s.closed_at_ms);
        push_bucket_sample(&mut by_duration, dk, dl, pnl);

        let (sk, sl) = classify_utc_session(s.opened_at_ms);
        push_bucket_sample(&mut by_session, sk, sl, pnl);

        push_bucket_sample(&mut by_side, s.side_key, s.side_label, pnl);
    }

    let total_trades = samples.len();
    let overall_win_rate_pct = if total_trades > 0 {
        (total_wins as f64 / total_trades as f64) * 100.0
    } else {
        0.0
    };

    TradeAttributionSummary {
        total_trades,
        overall_win_rate_pct,
        total_net_pnl_usdt: total_net_pnl,
        by_close_reason: finalize_buckets(by_reason),
        by_holding_duration: finalize_buckets(by_duration),
        by_session_utc: finalize_buckets(by_session),
        by_side: finalize_buckets(by_side),
    }
}

pub fn compute_trade_attribution(trades: &[SimulatedTrade]) -> TradeAttributionSummary {
    let samples: Vec<AttributionSample<'_>> = trades
        .iter()
        .map(|t| {
            let (side_key, side_label) = match t.side {
                PositionSideLabel::Long => ("long", "做多 (Long)"),
                PositionSideLabel::Short => ("short", "做空 (Short)"),
            };
            AttributionSample {
                pnl_usdt: t.pnl_usdt,
                close_reason: &t.close_reason,
                opened_at_ms: t.opened_at_ms,
                closed_at_ms: t.closed_at_ms,
                side_key,
                side_label,
            }
        })
        .collect();
    compute_attribution_from_samples(&samples)
}

pub fn compute_meme_trade_attribution(trades: &[ClosedMemeTrade]) -> TradeAttributionSummary {
    let samples: Vec<AttributionSample<'_>> = trades
        .iter()
        .map(|t| AttributionSample {
            pnl_usdt: t.pnl_usdt,
            close_reason: &t.close_reason,
            opened_at_ms: t.opened_at_ms,
            closed_at_ms: t.closed_at_ms,
            side_key: "spot_meme",
            side_label: "链上现货模拟",
        })
        .collect();
    compute_attribution_from_samples(&samples)
}

fn escape_csv_cell(raw: &str, neutralize_formula: bool) -> String {
    let sanitized = sanitize_review_text(raw).replace(['\r', '\n'], " ");
    let guarded = if neutralize_formula
        && (matches!(sanitized.chars().next(), Some('=' | '+' | '@' | '\t'))
            || (sanitized.starts_with('-') && sanitized.parse::<f64>().is_err()))
    {
        format!("'{sanitized}")
    } else {
        sanitized
    };
    if guarded.contains(',') || guarded.contains('"') {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

fn format_csv_row(cells: &[String]) -> String {
    cells.join(",")
}

pub fn export_simulated_trades_review(
    trades: &[SimulatedTrade],
    prefix: &str,
    format: TradeReviewExportFormat,
    stamp: &str,
) -> Result<TradeReviewExportResult, String> {
    let safe_trades: Vec<SimulatedTrade> = trades
        .iter()
        .map(|t| SimulatedTrade {
            id: sanitize_review_text(&t.id),
            symbol: sanitize_review_text(&t.symbol),
            close_reason: sanitize_review_text(&t.close_reason),
            ..t.clone()
        })
        .collect();
    let attribution = compute_trade_attribution(&safe_trades);

    match format {
        TradeReviewExportFormat::Csv => {
            let mut lines = vec![
                "\u{FEFF}id,symbol,side,leverage,entry_price,exit_price,qty,pnl_usdt,pnl_pct,fee_usdt,close_reason,opened_at_ms,closed_at_ms".to_string(),
            ];
            for t in &safe_trades {
                lines.push(format_csv_row(&[
                    escape_csv_cell(&t.id, true),
                    escape_csv_cell(&t.symbol, true),
                    escape_csv_cell(
                        match t.side {
                            PositionSideLabel::Long => "LONG",
                            PositionSideLabel::Short => "SHORT",
                        },
                        false,
                    ),
                    t.leverage.to_string(),
                    format!("{:.8}", t.entry_price),
                    format!("{:.8}", t.exit_price),
                    format!("{:.8}", t.qty),
                    format!("{:.4}", t.pnl_usdt),
                    format!("{:.2}", t.pnl_pct),
                    format!("{:.4}", t.fee_usdt),
                    escape_csv_cell(&t.close_reason, true),
                    t.opened_at_ms.to_string(),
                    t.closed_at_ms.to_string(),
                ]));
            }
            Ok(TradeReviewExportResult {
                filename: format!("bcm-{prefix}-{stamp}.csv"),
                mime_type: "text/csv;charset=utf-8".into(),
                content: lines.join("\n"),
                record_count: safe_trades.len(),
            })
        }
        TradeReviewExportFormat::Json => {
            let payload = serde_json::json!({
                "kind": prefix,
                "record_count": safe_trades.len(),
                "attribution": attribution,
                "trades": safe_trades,
            });
            let content = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
            Ok(TradeReviewExportResult {
                filename: format!("bcm-{prefix}-{stamp}.json"),
                mime_type: "application/json;charset=utf-8".into(),
                content,
                record_count: safe_trades.len(),
            })
        }
    }
}

pub fn export_meme_trades_review(
    trades: &[ClosedMemeTrade],
    format: TradeReviewExportFormat,
    stamp: &str,
) -> Result<TradeReviewExportResult, String> {
    let safe_trades: Vec<ClosedMemeTrade> = trades
        .iter()
        .map(|t| ClosedMemeTrade {
            id: sanitize_review_text(&t.id),
            chain: sanitize_review_text(&t.chain),
            symbol: sanitize_review_text(&t.symbol),
            close_reason: sanitize_review_text(&t.close_reason),
            ..t.clone()
        })
        .collect();
    let attribution = compute_meme_trade_attribution(&safe_trades);

    match format {
        TradeReviewExportFormat::Csv => {
            let mut lines = vec![
                "\u{FEFF}id,chain,symbol,entry_price_usd,exit_price_usd,cost_usdt,pnl_usdt,pnl_pct,close_reason,opened_at_ms,closed_at_ms".to_string(),
            ];
            for t in &safe_trades {
                lines.push(format_csv_row(&[
                    escape_csv_cell(&t.id, true),
                    escape_csv_cell(&t.chain, true),
                    escape_csv_cell(&t.symbol, true),
                    format!("{:.10}", t.entry_price_usd),
                    format!("{:.10}", t.exit_price_usd),
                    format!("{:.4}", t.cost_usdt),
                    format!("{:.4}", t.pnl_usdt),
                    format!("{:.2}", t.pnl_pct),
                    escape_csv_cell(&t.close_reason, true),
                    t.opened_at_ms.to_string(),
                    t.closed_at_ms.to_string(),
                ]));
            }
            Ok(TradeReviewExportResult {
                filename: format!("bcm-meme-trades-{stamp}.csv"),
                mime_type: "text/csv;charset=utf-8".into(),
                content: lines.join("\n"),
                record_count: safe_trades.len(),
            })
        }
        TradeReviewExportFormat::Json => {
            let payload = serde_json::json!({
                "kind": "meme_closed_trades",
                "record_count": safe_trades.len(),
                "attribution": attribution,
                "trades": safe_trades,
            });
            let content = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
            Ok(TradeReviewExportResult {
                filename: format!("bcm-meme-trades-{stamp}.json"),
                mime_type: "application/json;charset=utf-8".into(),
                content,
                record_count: safe_trades.len(),
            })
        }
    }
}

pub fn export_alert_logs_review(
    alerts: &[AlertReviewRecord],
    format: TradeReviewExportFormat,
    stamp: &str,
) -> Result<TradeReviewExportResult, String> {
    let safe_alerts: Vec<AlertReviewRecord> = alerts
        .iter()
        .map(|a| AlertReviewRecord {
            id: sanitize_review_text(&a.id),
            category: sanitize_review_text(&a.category),
            severity: sanitize_review_text(&a.severity),
            symbol: sanitize_review_text(&a.symbol),
            title: sanitize_review_text(&a.title),
            summary: sanitize_review_text(&a.summary),
            timestamp_ms: a.timestamp_ms,
            delivered_channels: a
                .delivered_channels
                .iter()
                .map(|c| sanitize_review_text(c))
                .collect(),
        })
        .collect();

    match format {
        TradeReviewExportFormat::Csv => {
            let mut lines = vec![
                "\u{FEFF}id,timestamp_ms,category,severity,symbol,title,summary,delivered_channels"
                    .to_string(),
            ];
            for a in &safe_alerts {
                lines.push(format_csv_row(&[
                    escape_csv_cell(&a.id, true),
                    a.timestamp_ms.to_string(),
                    escape_csv_cell(&a.category, true),
                    escape_csv_cell(&a.severity, true),
                    escape_csv_cell(&a.symbol, true),
                    escape_csv_cell(&a.title, true),
                    escape_csv_cell(&a.summary, true),
                    escape_csv_cell(&a.delivered_channels.join("|"), true),
                ]));
            }
            Ok(TradeReviewExportResult {
                filename: format!("bcm-alert-logs-{stamp}.csv"),
                mime_type: "text/csv;charset=utf-8".into(),
                content: lines.join("\n"),
                record_count: safe_alerts.len(),
            })
        }
        TradeReviewExportFormat::Json => {
            let payload = serde_json::json!({
                "kind": "alert_logs",
                "record_count": safe_alerts.len(),
                "alerts": safe_alerts,
            });
            let content = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
            Ok(TradeReviewExportResult {
                filename: format!("bcm-alert-logs-{stamp}.json"),
                mime_type: "application/json;charset=utf-8".into(),
                content,
                record_count: safe_alerts.len(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attribution_groups_by_reason_duration_session_and_side() {
        let trades = vec![
            SimulatedTrade {
                id: "t1".into(),
                symbol: "BTCUSDT".into(),
                side: PositionSideLabel::Long,
                entry_price: 100.0,
                exit_price: 104.0,
                qty: 1.0,
                leverage: 5,
                pnl_usdt: 40.0,
                pnl_pct: 4.0,
                fee_usdt: 0.2,
                close_reason: "2R 减半保本".into(),
                opened_at_ms: 2 * 3_600_000, // 02:00 UTC (Asia)
                closed_at_ms: 2 * 3_600_000 + 1_800_000, // 30m (< 1h)
            },
            SimulatedTrade {
                id: "t2".into(),
                symbol: "ETHUSDT".into(),
                side: PositionSideLabel::Short,
                entry_price: 200.0,
                exit_price: 204.0,
                qty: 1.0,
                leverage: 5,
                pnl_usdt: -20.0,
                pnl_pct: -2.0,
                fee_usdt: 0.2,
                close_reason: "止损离场".into(),
                opened_at_ms: 10 * 3_600_000, // 10:00 UTC (Europe)
                closed_at_ms: 13 * 3_600_000, // 3h (1-4h)
            },
        ];

        let summary = compute_trade_attribution(&trades);
        assert_eq!(summary.total_trades, 2);
        assert!((summary.overall_win_rate_pct - 50.0).abs() < 1e-6);
        assert!((summary.total_net_pnl_usdt - 20.0).abs() < 1e-6);
        assert_eq!(summary.by_close_reason.len(), 2);
        assert_eq!(summary.by_holding_duration.len(), 2);
        assert_eq!(summary.by_session_utc.len(), 2);
        assert_eq!(summary.by_side.len(), 2);
    }

    #[test]
    fn csv_export_neutralizes_formula_injection_and_redacts_secrets() {
        let alerts = vec![AlertReviewRecord {
            id: "=CMD()".into(),
            category: "SystemTest".into(),
            severity: "Info".into(),
            symbol: "BTCUSDT".into(),
            title: "Bearer sk-secret1234567890".into(),
            summary: "https://open.feishu.cn/open-apis/bot/v2/hook/secret-hook-token".into(),
            timestamp_ms: 1_700_000_000_000,
            delivered_channels: vec!["Feishu".into()],
        }];
        let res = export_alert_logs_review(&alerts, TradeReviewExportFormat::Csv, "20261216")
            .expect("csv export");
        assert_eq!(res.record_count, 1);
        assert!(res.content.contains("'=CMD()"));
        assert!(!res.content.contains("sk-secret1234567890"));
        assert!(!res.content.contains("secret-hook-token"));

        let redacted_path_fixture = ["file:", "/", "Users/", "alice/private/key.json"].concat();
        let extra_alerts = vec![AlertReviewRecord {
            id: "+SUM(A1)".into(),
            category: "Security".into(),
            severity: "Warn".into(),
            symbol: "ETHUSDT".into(),
            title: "token=secretTokenXYZ x-mbx-apikey:abcd9999efgh \"sk-quoted1234567\"".into(),
            summary: redacted_path_fixture,
            timestamp_ms: 1_700_000_000_123,
            delivered_channels: vec![],
        }];
        let res2 = export_alert_logs_review(&extra_alerts, TradeReviewExportFormat::Csv, "20261216")
            .expect("csv export extra");
        assert!(res2.content.contains("'+SUM(A1)"));
        assert!(!res2.content.contains("secretTokenXYZ"));
        assert!(!res2.content.contains("abcd9999efgh"));
        assert!(!res2.content.contains("sk-quoted1234567"));
        assert!(!res2.content.contains("alice"));
    }
}
