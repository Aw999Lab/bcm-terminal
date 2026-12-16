use crate::risk::{AiFilterConfig, EventCatalystBias, EventCatalystConfig, StrategyPreset};
use crate::strategies::{SignalAction, StrategySignal};
use bcm_binance::SharedProxyHttpClient;
use bcm_core::ProxyMode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
#[cfg(feature = "ts-export")]
use ts_rs::TS;

static AI_HTTP_POOL: SharedProxyHttpClient = SharedProxyHttpClient::new();
static OKX_HTTP_POOL: SharedProxyHttpClient = SharedProxyHttpClient::new();

const OKX_COOLDOWN_FAILURE_MS: i64 = 60_000;
const OKX_COOLDOWN_RATE_LIMIT_MS: i64 = 30_000;

#[derive(Debug, Default)]
struct OkxCooldownState {
    until_ms: AtomicI64,
}

static OKX_HOST_COOLDOWN: OkxCooldownState = OkxCooldownState {
    until_ms: AtomicI64::new(0),
};

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl OkxCooldownState {
    fn is_cooling_down(&self, now_ms: i64) -> bool {
        now_ms > 0 && now_ms < self.until_ms.load(Ordering::Acquire)
    }

    fn record_cooldown(&self, now_ms: i64, duration_ms: i64) {
        if now_ms <= 0 || duration_ms <= 0 {
            return;
        }
        let target = now_ms.saturating_add(duration_ms);
        let mut prev = self.until_ms.load(Ordering::Acquire);
        while prev < target {
            match self.until_ms.compare_exchange_weak(
                prev,
                target,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(cur) => prev = cur,
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum AiDecision {
    Allow,
    ReduceHalf,
    Reject,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct AiVerdict {
    pub decision: AiDecision,
    pub confidence: f64,
    pub reason: String,
    pub used_fallback: bool,
}

/// Real-time derivatives microstructure snapshot (funding, basis, OI deltas, top-trader L/S, taker flow).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MarketMicrostructureContext {
    pub funding_rate_pct: f64,
    pub basis_pct: f64,
    pub current_oi_usdt: f64,
    pub oi_change_1h_pct: f64,
    pub oi_change_4h_pct: f64,
    pub top_trader_long_pct: f64,
    pub top_trader_ls_ratio: f64,
    pub taker_bs_ratio: f64,
    #[serde(default)]
    pub okx_funding_rate_pct: Option<f64>,
}

impl MarketMicrostructureContext {
    pub fn format_prompt_line(&self) -> String {
        let fmt_opt = |label: &str, v: f64, suffix: &str, prec: usize, signed: bool| -> Option<String> {
            if !v.is_finite() {
                return None;
            }
            if signed {
                Some(format!("{label}={v:+.prec$}{suffix}"))
            } else {
                Some(format!("{label}={v:.prec$}{suffix}"))
            }
        };
        let mut parts: Vec<String> = Vec::new();
        if let Some(p) = fmt_opt("FR", self.funding_rate_pct, "%", 4, true) {
            parts.push(p);
        }
        if let Some(v) = self.okx_funding_rate_pct.filter(|v| v.is_finite()) {
            parts.push(format!("OKX_FR={v:+.4}%"));
        }
        if let Some(p) = fmt_opt("Basis", self.basis_pct, "%", 3, true) {
            parts.push(p);
        }
        if self.current_oi_usdt.is_finite() && self.current_oi_usdt > 0.0 {
            parts.push(format!("OI=${:.1}M", self.current_oi_usdt / 1_000_000.0));
        }
        if let Some(p) = fmt_opt("OI_1h", self.oi_change_1h_pct, "%", 2, true) {
            parts.push(p);
        }
        if let Some(p) = fmt_opt("OI_4h", self.oi_change_4h_pct, "%", 2, true) {
            parts.push(p);
        }
        if self.top_trader_long_pct.is_finite() && self.top_trader_ls_ratio.is_finite() {
            parts.push(format!(
                "TopLong={:.1}%(L/S={:.2})",
                self.top_trader_long_pct, self.top_trader_ls_ratio
            ));
        }
        if self.taker_bs_ratio.is_finite() && self.taker_bs_ratio > 0.0 {
            parts.push(format!("TakerBS={:.2}", self.taker_bs_ratio));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!(" Microstructure({})", parts.join(", "))
        }
    }
}

/// Maps a Binance USDT-M futures symbol to its OKX perpetual swap `instId`.
/// Translates `1000*` multipliers (e.g. `1000PEPEUSDT` -> `PEPE-USDT-SWAP`) and filters out
/// unsupported `1M*` multipliers (e.g. `1MBABYDOGEUSDT`) to avoid guaranteed HTTP 400 requests.
pub fn map_binance_symbol_to_okx_swap(binance_symbol: &str) -> Option<String> {
    let sym = binance_symbol.trim().to_ascii_uppercase();
    let base = sym.strip_suffix("USDT")?;
    if base.is_empty() || !base.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    if base.starts_with("1M") {
        return None;
    }
    let okx_base = if let Some(rest) = base.strip_prefix("1000") {
        if rest.is_empty() || rest.starts_with('0') {
            return None;
        }
        rest
    } else {
        base
    };
    Some(format!("{okx_base}-USDT-SWAP"))
}

async fn fetch_okx_swap_funding_rate_pct_with_clients(
    base_url: &str,
    binance_symbol: &str,
    clients: &bcm_binance::ProxyHttpClients,
    cooldown: &OkxCooldownState,
) -> Option<f64> {
    let now_ms = now_epoch_ms();
    if cooldown.is_cooling_down(now_ms) {
        return None;
    }
    let inst_id = map_binance_symbol_to_okx_swap(binance_symbol)?;
    let url = format!(
        "{}/api/v5/public/funding-rate?instId={inst_id}",
        base_url.trim_end_matches('/')
    );
    let resp = match clients
        .get_with_status_fallback(&url, &[403, 451, 429, 502, 503, 504])
        .await
    {
        Ok(r) => r,
        Err(_) => {
            cooldown.record_cooldown(now_epoch_ms(), OKX_COOLDOWN_FAILURE_MS);
            return None;
        }
    };
    let status = resp.status().as_u16();
    if status == 429 {
        let retry_ms = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<i64>().ok())
            .map(|secs| secs.clamp(5, 120) * 1_000)
            .unwrap_or(OKX_COOLDOWN_RATE_LIMIT_MS);
        cooldown.record_cooldown(now_epoch_ms(), retry_ms);
        return None;
    }
    if matches!(status, 403 | 451 | 500..=599) {
        cooldown.record_cooldown(now_epoch_ms(), OKX_COOLDOWN_FAILURE_MS);
        return None;
    }
    if !resp.status().is_success() {
        return None;
    }
    let root: Value = bcm_binance::read_response_json_limited(
        resp,
        bcm_binance::MAX_ONCHAIN_RESPONSE_BYTES,
    )
    .await
    .ok()?;
    let rate_str = root
        .get("data")?
        .get(0)?
        .get("fundingRate")?
        .as_str()?;
    let rate_pct = rate_str.parse::<f64>().ok()? * 100.0;
    rate_pct.is_finite().then_some(rate_pct)
}

async fn fetch_okx_swap_funding_rate_pct_with_state(
    base_url: &str,
    binance_symbol: &str,
    proxy_mode: &ProxyMode,
    pool: &SharedProxyHttpClient,
    cooldown: &OkxCooldownState,
) -> Option<f64> {
    if cooldown.is_cooling_down(now_epoch_ms()) {
        return None;
    }
    map_binance_symbol_to_okx_swap(binance_symbol)?;
    let clients = pool
        .get_or_build_async(proxy_mode, Duration::from_secs(3), None)
        .await
        .ok()?;
    fetch_okx_swap_funding_rate_pct_with_clients(base_url, binance_symbol, &clients, cooldown).await
}

/// Fetches live OKX perpetual funding rate (%) for cross-exchange resonance checks.
/// Uses an isolated `OKX_HTTP_POOL`, falls back to proxy on `403`/`451`/`429`/transport errors,
/// and applies independent host cooldown on failures.
pub async fn fetch_okx_swap_funding_rate_pct(
    binance_symbol: &str,
    proxy_mode: &ProxyMode,
) -> Option<f64> {
    fetch_okx_swap_funding_rate_pct_with_state(
        "https://www.okx.com",
        binance_symbol,
        proxy_mode,
        &OKX_HTTP_POOL,
        &OKX_HOST_COOLDOWN,
    )
    .await
}

/// Deterministic 0-token crowding & squeeze guard evaluated before LLM calls.
/// Never loosens risk: only returns `Reject` or `ReduceHalf` when derivatives positioning is extreme.
/// Degrades gracefully when non-core fields (e.g. `taker_bs_ratio` or `oi_change_4h_pct`) are `NaN`.
pub fn evaluate_crowding_guard(
    action: SignalAction,
    micro: &MarketMicrostructureContext,
) -> Option<AiVerdict> {
    if !micro.funding_rate_pct.is_finite() {
        return None;
    }
    let has_oi_4h = micro.oi_change_4h_pct.is_finite();
    let has_taker = micro.taker_bs_ratio.is_finite() && micro.taker_bs_ratio > 0.0;
    let has_top_long = micro.top_trader_long_pct.is_finite();

    match action {
        SignalAction::OpenLong => {
            if micro.funding_rate_pct >= 0.025
                && micro
                    .okx_funding_rate_pct
                    .is_some_and(|okx| okx.is_finite() && okx >= 0.025)
                && has_oi_4h
                && micro.oi_change_4h_pct >= 3.0
                && has_taker
                && micro.taker_bs_ratio < 0.98
            {
                let okx_fr = micro.okx_funding_rate_pct.unwrap_or(0.0);
                return Some(AiVerdict {
                    decision: AiDecision::Reject,
                    confidence: 0.94,
                    reason: format!(
                        "0-Token跨所筹码熔断：Binance({:+.4}%)+OKX({:+.4}%)双所高正费率共振+4h OI({:+.1}%)+卖盘占优，拦截拥挤多单",
                        micro.funding_rate_pct, okx_fr, micro.oi_change_4h_pct
                    ),
                    used_fallback: false,
                });
            }
            if micro.funding_rate_pct >= 0.03
                && has_oi_4h
                && micro.oi_change_4h_pct >= 5.0
                && has_taker
                && micro.taker_bs_ratio < 0.98
            {
                return Some(AiVerdict {
                    decision: AiDecision::Reject,
                    confidence: 0.9,
                    reason: format!(
                        "0-Token筹码熔断：高正费率({:+.4}%)+4h OI暴增({:+.1}%)+主动卖盘占优(Taker {:.2})，拦截拥挤抄底多单",
                        micro.funding_rate_pct, micro.oi_change_4h_pct, micro.taker_bs_ratio
                    ),
                    used_fallback: false,
                });
            }
            if has_top_long
                && micro.top_trader_long_pct >= 70.0
                && has_oi_4h
                && micro.oi_change_4h_pct >= 3.0
                && has_taker
                && micro.taker_bs_ratio < 0.95
            {
                return Some(AiVerdict {
                    decision: AiDecision::ReduceHalf,
                    confidence: 0.78,
                    reason: format!(
                        "0-Token筹码预警：大户多头高度拥挤({:.1}%)+4h OI({:+.1}%)+卖盘偏强(Taker {:.2})，多单仓位减半",
                        micro.top_trader_long_pct, micro.oi_change_4h_pct, micro.taker_bs_ratio
                    ),
                    used_fallback: false,
                });
            }
            None
        }
        SignalAction::OpenShort => {
            if micro.funding_rate_pct <= -0.08
                && micro
                    .okx_funding_rate_pct
                    .is_some_and(|okx| okx.is_finite() && okx <= -0.08)
            {
                let okx_fr = micro.okx_funding_rate_pct.unwrap_or(0.0);
                return Some(AiVerdict {
                    decision: AiDecision::Reject,
                    confidence: 0.95,
                    reason: format!(
                        "0-Token跨所逼空熔断：Binance({:+.4}%)+OKX({:+.4}%)双所深度负费率共振，严禁逆势做空",
                        micro.funding_rate_pct, okx_fr
                    ),
                    used_fallback: false,
                });
            }
            if micro.funding_rate_pct <= -0.15 {
                return Some(AiVerdict {
                    decision: AiDecision::Reject,
                    confidence: 0.92,
                    reason: format!(
                        "0-Token筹码熔断：极端负费率({:+.4}%)处于逼空结构，严禁逆势做空被抽费率",
                        micro.funding_rate_pct
                    ),
                    used_fallback: false,
                });
            }
            if micro.funding_rate_pct <= -0.05 && has_taker && micro.taker_bs_ratio >= 1.05 {
                return Some(AiVerdict {
                    decision: AiDecision::ReduceHalf,
                    confidence: 0.78,
                    reason: format!(
                        "0-Token筹码预警：负费率({:+.4}%)叠加主动买盘占优(Taker {:.2})，空单仓位减半防逼空",
                        micro.funding_rate_pct, micro.taker_bs_ratio
                    ),
                    used_fallback: false,
                });
            }
            None
        }
        _ => None,
    }
}

/// Optional OpenAI-compatible AI signal filter. Never increases risk or bypasses RiskGuard.
pub async fn evaluate_with_ai(
    cfg: &AiFilterConfig,
    api_key: Option<&str>,
    symbol: &str,
    preset: StrategyPreset,
    signal: &StrategySignal,
    last_close: f64,
) -> AiVerdict {
    evaluate_with_ai_context(cfg, api_key, symbol, preset, signal, last_close, None).await
}

/// Optional AI signal filter with Aoying event-catalyst context.
pub async fn evaluate_with_ai_context(
    cfg: &AiFilterConfig,
    api_key: Option<&str>,
    symbol: &str,
    preset: StrategyPreset,
    signal: &StrategySignal,
    last_close: f64,
    event_cfg: Option<&EventCatalystConfig>,
) -> AiVerdict {
    evaluate_with_ai_context_with_proxy(
        cfg,
        api_key,
        symbol,
        preset,
        signal,
        last_close,
        event_cfg,
        &ProxyMode::DirectFirstAuto,
    )
    .await
}

/// Optional AI signal filter respecting the active `ProxyMode` and reusing the shared connection pool.
#[allow(clippy::too_many_arguments)]
pub async fn evaluate_with_ai_context_with_proxy(
    cfg: &AiFilterConfig,
    api_key: Option<&str>,
    symbol: &str,
    preset: StrategyPreset,
    signal: &StrategySignal,
    last_close: f64,
    event_cfg: Option<&EventCatalystConfig>,
    proxy_mode: &ProxyMode,
) -> AiVerdict {
    evaluate_with_ai_full_context_with_proxy(
        cfg,
        api_key,
        symbol,
        preset,
        signal,
        last_close,
        event_cfg,
        None,
        proxy_mode,
    )
    .await
}

fn merge_crowding_guard(mut verdict: AiVerdict, crowding_guard: Option<&AiVerdict>) -> AiVerdict {
    if let Some(guard) = crowding_guard {
        if guard.decision == AiDecision::Reject {
            return guard.clone();
        }
        if guard.decision == AiDecision::ReduceHalf && verdict.decision == AiDecision::Allow {
            verdict.decision = AiDecision::ReduceHalf;
            verdict.reason = format!("{}（{}）", verdict.reason, guard.reason);
        }
    }
    verdict
}

/// Full-context AI signal filter with live derivatives microstructure (OI, funding, basis, top L/S, taker flow)
/// plus deterministic 0-token crowding pre-veto.
#[allow(clippy::too_many_arguments)]
pub async fn evaluate_with_ai_full_context_with_proxy(
    cfg: &AiFilterConfig,
    api_key: Option<&str>,
    symbol: &str,
    preset: StrategyPreset,
    signal: &StrategySignal,
    last_close: f64,
    event_cfg: Option<&EventCatalystConfig>,
    micro: Option<&MarketMicrostructureContext>,
    proxy_mode: &ProxyMode,
) -> AiVerdict {
    let crowding_guard = micro.and_then(|m| evaluate_crowding_guard(signal.action, m));
    if let Some(ref guard) = crowding_guard {
        if guard.decision == AiDecision::Reject {
            return guard.clone();
        }
    }

    if !cfg.enabled {
        if let Some(guard) = crowding_guard {
            return guard;
        }
        return AiVerdict {
            decision: AiDecision::Allow,
            confidence: 1.0,
            reason: "AI 过滤未开启，按量化规则执行".into(),
            used_fallback: false,
        };
    }

    let Some(key) = api_key.map(str::trim).filter(|s| !s.is_empty()) else {
        return merge_crowding_guard(
            AiVerdict {
                decision: AiDecision::Allow,
                confidence: 0.0,
                reason: "未配置 AI API Key，安全降级为量化规则放行".into(),
                used_fallback: true,
            },
            crowding_guard.as_ref(),
        );
    };

    let endpoint_url = match crate::risk::validate_ai_endpoint_url(&cfg.endpoint_url) {
        Ok(u) => u,
        Err(err) => {
            return merge_crowding_guard(
                AiVerdict {
                    decision: AiDecision::Allow,
                    confidence: 0.0,
                    reason: format!("AI 接口地址未通过 HTTPS 安全校验，已拦截请求并降级放行: {err}"),
                    used_fallback: true,
                },
                crowding_guard.as_ref(),
            );
        }
    };

    let clients = match AI_HTTP_POOL
        .get_or_build_async(
            proxy_mode,
            Duration::from_secs(cfg.timeout_secs.clamp(2, 15)),
            None,
        )
        .await
    {
        Ok(c) => c,
        Err(reason) => {
            return merge_crowding_guard(
                AiVerdict {
                    decision: AiDecision::Allow,
                    confidence: 0.0,
                    reason: format!("{reason}，降级放行"),
                    used_fallback: true,
                },
                crowding_guard.as_ref(),
            );
        }
    };

    let event_note = event_cfg
        .filter(|e| !e.catalyst_note.trim().is_empty())
        .map(|e| {
            let bias_tag = match e.bias {
                EventCatalystBias::Bullish => "Bullish",
                EventCatalystBias::Bearish => "Bearish",
                EventCatalystBias::Neutral => "Neutral",
            };
            format!(" EventCatalyst({bias_tag}): {}", e.catalyst_note.trim())
        })
        .unwrap_or_default();

    let micro_note = micro
        .map(MarketMicrostructureContext::format_prompt_line)
        .unwrap_or_default();

    let prompt = format!(
        "You are a conservative crypto futures risk filter. Audit price structure AND derivatives microstructure (reject crowded knife-catching longs when funding/OI spike with weak taker buying, and reject shorts into deep negative funding squeezes). Respond ONLY with strict JSON {{\"decision\":\"Allow|ReduceHalf|Reject\",\"confidence\":0.0-1.0,\"reason\":\"short Chinese reason\"}}. \
        Symbol={symbol}, Preset={}, Regime={:?}, Action={:?}, Price={last_close}, Stop={:?}, Target={:?}, Trigger={}{event_note}{micro_note}",
        preset.label_zh(),
        signal.regime,
        signal.action,
        signal.stop_price,
        signal.take_profit_price,
        signal.reason
    );

    let payload = json!({
        "model": cfg.model,
        "temperature": 0.1,
        "max_tokens": 120,
        "messages": [
            { "role": "system", "content": "Return strict JSON only." },
            { "role": "user", "content": prompt }
        ]
    });

    let resp = match clients
        .send_non_idempotent_with_connect_fallback(&endpoint_url, |c| {
            c.post(&endpoint_url).bearer_auth(key).json(&payload)
        })
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return merge_crowding_guard(
                AiVerdict {
                    decision: AiDecision::Allow,
                    confidence: 0.0,
                    reason: format!(
                        "AI 接口超时或网络失败，降级按风控放行: {}",
                        e.without_url()
                    ),
                    used_fallback: true,
                },
                crowding_guard.as_ref(),
            );
        }
    };

    if !resp.status().is_success() {
        let code = resp.status();
        return merge_crowding_guard(
            AiVerdict {
                decision: AiDecision::Allow,
                confidence: 0.0,
                reason: format!("AI 接口返回 HTTP {code}，降级放行"),
                used_fallback: true,
            },
            crowding_guard.as_ref(),
        );
    }

    let Ok(root) = bcm_binance::read_response_json_limited::<Value>(
        resp,
        bcm_binance::MAX_ONCHAIN_RESPONSE_BYTES,
    )
    .await
    else {
        return merge_crowding_guard(
            AiVerdict {
                decision: AiDecision::Allow,
                confidence: 0.0,
                reason: "AI 返回非 JSON，降级放行".into(),
                used_fallback: true,
            },
            crowding_guard.as_ref(),
        );
    };

    let verdict = parse_ai_completion_json(&root);
    merge_crowding_guard(verdict, crowding_guard.as_ref())
}

fn extract_ai_json_value(content: &str) -> Option<Value> {
    let trimmed = content.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Some(v);
    }

    // Extract from Markdown fenced code block (` ```json ... ``` ` or ` ``` ... ``` `, any case)
    if let Some(fence_start) = trimmed.find("```") {
        let after_fence = &trimmed[fence_start + 3..];
        let body_start = after_fence
            .find('\n')
            .map(|nl| nl + 1)
            .unwrap_or(0);
        let rest = &after_fence[body_start..];
        if let Some(fence_end) = rest.find("```") {
            let block = rest[..fence_end].trim();
            if let Ok(v) = serde_json::from_str::<Value>(block) {
                return Some(v);
            }
        }
    }

    // Fallback: extract outermost JSON object `{ ... }` when wrapped in prose
    if let (Some(open_idx), Some(close_idx)) = (trimmed.find('{'), trimmed.rfind('}')) {
        if close_idx > open_idx {
            if let Ok(v) = serde_json::from_str::<Value>(&trimmed[open_idx..=close_idx]) {
                return Some(v);
            }
        }
    }
    None
}

pub fn parse_ai_completion_json(root: &Value) -> AiVerdict {
    let content = root
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    if let Some(parsed) = extract_ai_json_value(content) {
        let raw_decision = parsed
            .get("decision")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        let (decision, used_fallback, fallback_note) = match raw_decision.to_ascii_lowercase().as_str() {
            "reject" | "block" | "deny" | "refuse" => (AiDecision::Reject, false, None),
            "reducehalf" | "reduce_half" | "reduce-half" | "reduce half" => {
                (AiDecision::ReduceHalf, false, None)
            }
            "allow" | "approve" | "pass" => (AiDecision::Allow, false, None),
            other => (
                AiDecision::ReduceHalf,
                true,
                Some(if other.is_empty() {
                    "AI 响应缺少 decision 字段，保守降级减半仓位".to_string()
                } else {
                    format!("AI 判决无法识别 ({raw_decision})，保守降级减半仓位")
                }),
            ),
        };
        let confidence = parsed
            .get("confidence")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.5)
            .clamp(0.0, 1.0);
        let base_reason = parsed
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or("AI 过滤评估完成")
            .trim()
            .to_string();
        let reason = match fallback_note {
            Some(note) if base_reason.is_empty() || base_reason == "AI 过滤评估完成" => note,
            Some(note) => format!("{note}：{base_reason}"),
            None => base_reason,
        };
        return AiVerdict {
            decision,
            confidence,
            reason,
            used_fallback,
        };
    }

    AiVerdict {
        decision: AiDecision::Allow,
        confidence: 0.0,
        reason: "AI 输出无法解析，降级放行".into(),
        used_fallback: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strategies::{MarketRegime, SignalAction};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn test_ai_filter_parses_verdict_and_falls_back_safely() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let body = r#"{"choices":[{"message":{"content":"{\"decision\":\"ReduceHalf\",\"confidence\":0.72,\"reason\":\"波动偏大建议减半\"}"}}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let cfg = AiFilterConfig {
            enabled: true,
            endpoint_url: format!("http://{addr}/v1/chat/completions"),
            model: "test-model".into(),
            timeout_secs: 3,
        };
        let sig = StrategySignal {
            action: SignalAction::OpenLong,
            stop_price: Some(95.0),
            take_profit_price: Some(110.0),
            regime: MarketRegime::Trending,
            reason: "breakout".into(),
            sub_mode: Some(StrategyPreset::TrendBreakout),
        };
        let verdict = evaluate_with_ai(&cfg, Some("sk-test"), "BTCUSDT", StrategyPreset::RegimeAdaptive, &sig, 100.0).await;
        assert_eq!(verdict.decision, AiDecision::ReduceHalf);
        assert!(!verdict.used_fallback);

        // Missing API key degrades safely instead of failing
        let fallback = evaluate_with_ai(&cfg, None, "BTCUSDT", StrategyPreset::RegimeAdaptive, &sig, 100.0).await;
        assert_eq!(fallback.decision, AiDecision::Allow);
        assert!(fallback.used_fallback);
    }

    #[tokio::test]
    async fn test_ai_filter_strips_url_on_http_error_and_blocks_insecure_remote_endpoint() {
        let sig = StrategySignal {
            action: SignalAction::OpenLong,
            stop_price: Some(95.0),
            take_profit_price: Some(110.0),
            regime: MarketRegime::Trending,
            reason: "breakout".into(),
            sub_mode: Some(StrategyPreset::TrendBreakout),
        };

        // 1. Non-loopback plaintext HTTP endpoint must be blocked before sending bearer token
        let remote_http_cfg = AiFilterConfig {
            enabled: true,
            endpoint_url: "http://remote-llm.example.com/v1/chat/completions?token=leak".into(),
            model: "test-model".into(),
            timeout_secs: 2,
        };
        let blocked = evaluate_with_ai(
            &remote_http_cfg,
            Some("sk-live-secret"),
            "BTCUSDT",
            StrategyPreset::RegimeAdaptive,
            &sig,
            100.0,
        )
        .await;
        assert!(blocked.used_fallback);
        assert!(
            blocked.reason.contains("HTTPS") || blocked.reason.contains("安全校验"),
            "expected insecure remote URL to be rejected by validation, got: {}",
            blocked.reason
        );

        // 2. Transport failure on valid loopback endpoint must strip query/URL
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                drop(socket);
            }
        });
        let local_cfg = AiFilterConfig {
            enabled: true,
            endpoint_url: format!("http://{addr}/v1/chat/completions?api_key=ai_secret_query_777"),
            model: "test-model".into(),
            timeout_secs: 2,
        };
        let failed = evaluate_with_ai(
            &local_cfg,
            Some("sk-test"),
            "BTCUSDT",
            StrategyPreset::RegimeAdaptive,
            &sig,
            100.0,
        )
        .await;
        assert!(failed.used_fallback);
        assert!(
            !failed.reason.contains("ai_secret_query_777") && !failed.reason.contains(&addr.to_string()),
            "AI filter error must strip URL & query params, got: {}",
            failed.reason
        );

        // 3. CustomProxy routes AI filter HTTP call through configured proxy
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            if let Ok((mut s, _)) = proxy_listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let body = r#"{"choices":[{"message":{"content":"{\"decision\":\"Reject\",\"confidence\":0.92,\"reason\":\"代理链路验证拦截\"}"}}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        let dead_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind dead");
        let dead_addr = dead_listener.local_addr().expect("dead addr");
        drop(dead_listener);

        let proxied_cfg = AiFilterConfig {
            enabled: true,
            endpoint_url: format!("http://{dead_addr}/v1/chat/completions"),
            model: "gpt-4o-mini".into(),
            timeout_secs: 3,
        };
        let verdict = evaluate_with_ai_context_with_proxy(
            &proxied_cfg,
            Some("sk-test"),
            "BTCUSDT",
            StrategyPreset::RegimeAdaptive,
            &sig,
            100.0,
            None,
            &ProxyMode::CustomProxy {
                url: format!("http://{proxy_addr}"),
            },
        )
        .await;
        assert_eq!(verdict.decision, AiDecision::Reject);
        assert!(!verdict.used_fallback);
        assert_eq!(verdict.reason, "代理链路验证拦截");
    }

    #[test]
    fn test_parse_ai_completion_json_fenced_markdown_case_variants_and_unknown_fallback() {
        let fenced_reject = serde_json::json!({
            "choices": [{
                "message": {
                    "content": "分析如下：\n```JSON\n{\"decision\":\"REJECT\",\"confidence\":0.88,\"reason\":\"反向假突破\"}\n```\n请谨慎。"
                }
            }]
        });
        let v1 = parse_ai_completion_json(&fenced_reject);
        assert_eq!(v1.decision, AiDecision::Reject);
        assert!(!v1.used_fallback);

        let block_variant = serde_json::json!({
            "choices": [{
                "message": {
                    "content": "{\"decision\":\"Block\",\"confidence\":0.8,\"reason\":\"波动剧烈\"}"
                }
            }]
        });
        let v2 = parse_ai_completion_json(&block_variant);
        assert_eq!(v2.decision, AiDecision::Reject);
        assert!(!v2.used_fallback);

        let half_variant = serde_json::json!({
            "choices": [{
                "message": {
                    "content": "{\"decision\":\"reduce_half\",\"confidence\":0.6,\"reason\":\"减半\"}"
                }
            }]
        });
        let v3 = parse_ai_completion_json(&half_variant);
        assert_eq!(v3.decision, AiDecision::ReduceHalf);
        assert!(!v3.used_fallback);

        let unknown_verdict = serde_json::json!({
            "choices": [{
                "message": {
                    "content": "{\"decision\":\"Maybe\",\"confidence\":0.4,\"reason\":\"观望\"}"
                }
            }]
        });
        let v4 = parse_ai_completion_json(&unknown_verdict);
        assert!(v4.used_fallback, "unrecognized decision must flag used_fallback=true");
        assert_ne!(v4.decision, AiDecision::Allow, "unrecognized decision must not fail-open as Allow");
    }

    #[test]
    fn test_crowding_guard_blocks_crowded_long_trap_and_extreme_short_squeeze() {
        let crowded_long = MarketMicrostructureContext {
            funding_rate_pct: 0.0349,
            basis_pct: 0.207,
            current_oi_usdt: 85_000_000.0,
            oi_change_1h_pct: 1.8,
            oi_change_4h_pct: 6.38,
            top_trader_long_pct: 54.7,
            top_trader_ls_ratio: 1.21,
            taker_bs_ratio: 0.93,
            okx_funding_rate_pct: None,
        };
        let v_long = evaluate_crowding_guard(SignalAction::OpenLong, &crowded_long)
            .expect("should reject crowded long trap");
        assert_eq!(v_long.decision, AiDecision::Reject);
        assert!(evaluate_crowding_guard(SignalAction::OpenShort, &crowded_long).is_none());

        let crowded_top = MarketMicrostructureContext {
            funding_rate_pct: 0.0011,
            basis_pct: 0.028,
            current_oi_usdt: 40_000_000.0,
            oi_change_1h_pct: 0.9,
            oi_change_4h_pct: 3.49,
            top_trader_long_pct: 71.2,
            top_trader_ls_ratio: 2.47,
            taker_bs_ratio: 0.92,
            okx_funding_rate_pct: None,
        };
        let v_half = evaluate_crowding_guard(SignalAction::OpenLong, &crowded_top)
            .expect("should reduce half when top traders >70% long");
        assert_eq!(v_half.decision, AiDecision::ReduceHalf);

        let neg_squeeze = MarketMicrostructureContext {
            funding_rate_pct: -0.3001,
            basis_pct: -0.956,
            current_oi_usdt: 30_000_000.0,
            oi_change_1h_pct: -0.4,
            oi_change_4h_pct: -1.5,
            top_trader_long_pct: 69.5,
            top_trader_ls_ratio: 2.28,
            taker_bs_ratio: 1.02,
            okx_funding_rate_pct: None,
        };
        let v_short = evaluate_crowding_guard(SignalAction::OpenShort, &neg_squeeze)
            .expect("should reject short into -0.30% funding squeeze");
        assert_eq!(v_short.decision, AiDecision::Reject);

        let clean = MarketMicrostructureContext {
            funding_rate_pct: 0.0006,
            basis_pct: -0.022,
            current_oi_usdt: 500_000_000.0,
            oi_change_1h_pct: 0.1,
            oi_change_4h_pct: 0.16,
            top_trader_long_pct: 65.3,
            top_trader_ls_ratio: 1.88,
            taker_bs_ratio: 1.08,
            okx_funding_rate_pct: Some(0.0005),
        };
        assert!(evaluate_crowding_guard(SignalAction::OpenLong, &clean).is_none());
        assert!(evaluate_crowding_guard(SignalAction::OpenShort, &clean).is_none());
        assert!(clean.format_prompt_line().contains("FR=+0.0006%"));
    }

    #[test]
    fn test_dual_exchange_binance_okx_funding_resonance_veto() {
        let dual_long_trap = MarketMicrostructureContext {
            funding_rate_pct: 0.028,
            basis_pct: 0.12,
            current_oi_usdt: 60_000_000.0,
            oi_change_1h_pct: 1.2,
            oi_change_4h_pct: 3.5,
            top_trader_long_pct: 62.0,
            top_trader_ls_ratio: 1.63,
            taker_bs_ratio: 0.94,
            okx_funding_rate_pct: Some(0.031),
        };
        let v_long = evaluate_crowding_guard(SignalAction::OpenLong, &dual_long_trap)
            .expect("dual-exchange long trap must reject");
        assert_eq!(v_long.decision, AiDecision::Reject);
        assert!(v_long.reason.contains("跨所"));

        let dual_short_squeeze = MarketMicrostructureContext {
            funding_rate_pct: -0.09,
            basis_pct: -0.35,
            current_oi_usdt: 40_000_000.0,
            oi_change_1h_pct: 0.5,
            oi_change_4h_pct: 1.0,
            top_trader_long_pct: 55.0,
            top_trader_ls_ratio: 1.22,
            taker_bs_ratio: 1.0,
            okx_funding_rate_pct: Some(-0.11),
        };
        let v_short = evaluate_crowding_guard(SignalAction::OpenShort, &dual_short_squeeze)
            .expect("dual-exchange short squeeze must reject");
        assert_eq!(v_short.decision, AiDecision::Reject);
        assert!(dual_short_squeeze.format_prompt_line().contains("OKX_FR=-0.1100%"));
    }

    #[test]
    fn test_okx_symbol_mapping_and_degraded_crowding_guard() {
        assert_eq!(
            map_binance_symbol_to_okx_swap("btcusdt").as_deref(),
            Some("BTC-USDT-SWAP")
        );
        assert_eq!(
            map_binance_symbol_to_okx_swap("1000PEPEUSDT").as_deref(),
            Some("PEPE-USDT-SWAP")
        );
        assert_eq!(
            map_binance_symbol_to_okx_swap("1000SHIBUSDT").as_deref(),
            Some("SHIB-USDT-SWAP")
        );
        assert_eq!(map_binance_symbol_to_okx_swap("1MBABYDOGEUSDT"), None);
        assert_eq!(map_binance_symbol_to_okx_swap("10000SATSUSDT"), None);

        // Even when taker_bs_ratio / oi_change_4h_pct / top_trader_long_pct are NaN,
        // extreme negative funding and Binance+OKX resonance must still trigger Reject
        let degraded_short = MarketMicrostructureContext {
            funding_rate_pct: -0.095,
            basis_pct: f64::NAN,
            current_oi_usdt: f64::NAN,
            oi_change_1h_pct: f64::NAN,
            oi_change_4h_pct: f64::NAN,
            top_trader_long_pct: f64::NAN,
            top_trader_ls_ratio: f64::NAN,
            taker_bs_ratio: f64::NAN,
            okx_funding_rate_pct: Some(-0.10),
        };
        let v = evaluate_crowding_guard(SignalAction::OpenShort, &degraded_short)
            .expect("degraded Binance+OKX negative funding resonance must still veto OpenShort");
        assert_eq!(v.decision, AiDecision::Reject);
        let line = degraded_short.format_prompt_line();
        assert!(line.contains("FR=-0.0950%"));
        assert!(line.contains("OKX_FR=-0.1000%"));
        assert!(!line.contains("NaN"));
    }

    #[tokio::test]
    async fn test_okx_funding_fallback_on_403_451_429_and_host_cooldown() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Arc;

        let direct_hits = Arc::new(AtomicUsize::new(0));
        let direct_hits_srv = direct_hits.clone();
        let direct_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind direct");
        let direct_addr = direct_listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = direct_listener.accept().await {
                let n = direct_hits_srv.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let status = match n {
                    0 => "403 Forbidden",
                    1 => "451 Unavailable For Legal Reasons",
                    _ => "429 Too Many Requests",
                };
                let resp = format!("HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}");
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let proxy_hits_srv = proxy_hits.clone();
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                proxy_hits_srv.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let body = r#"{"code":"0","data":[{"fundingRate":"0.00025"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        for expected_idx in 0..3 {
            let clients = bcm_binance::ProxyHttpClients::build_with_sys_sig(
                &ProxyMode::DirectFirstAuto,
                Some(format!("http://{proxy_addr}")),
                Duration::from_secs(3),
                None,
                true,
            )
            .expect("build test proxy clients");
            let cooldown = OkxCooldownState::default();
            let fr = fetch_okx_swap_funding_rate_pct_with_clients(
                &format!("http://{direct_addr}"),
                "1000PEPEUSDT",
                &clients,
                &cooldown,
            )
            .await;
            assert_eq!(fr, Some(0.025), "status case {expected_idx} must fall back to proxy");
            assert!(!cooldown.is_cooling_down(now_epoch_ms()));
        }
        assert_eq!(direct_hits.load(Ordering::SeqCst), 3);
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 3);

        // Persistent 429 without fallback puts OKX host into cooldown so subsequent call does zero I/O
        let rl_hits = Arc::new(AtomicUsize::new(0));
        let rl_hits_srv = rl_hits.clone();
        let rl_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind rl");
        let rl_addr = rl_listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = rl_listener.accept().await {
                rl_hits_srv.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let resp = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 10\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        let pool_rl = SharedProxyHttpClient::new();
        let cd_rl = OkxCooldownState::default();
        let r1 = fetch_okx_swap_funding_rate_pct_with_state(
            &format!("http://{rl_addr}"),
            "BTCUSDT",
            &ProxyMode::CustomProxy { url: format!("http://{rl_addr}") },
            &pool_rl,
            &cd_rl,
        )
        .await;
        assert_eq!(r1, None);
        assert!(cd_rl.is_cooling_down(now_epoch_ms()));
        let hits_before = rl_hits.load(Ordering::SeqCst);
        let r2 = fetch_okx_swap_funding_rate_pct_with_state(
            &format!("http://{rl_addr}"),
            "ETHUSDT",
            &ProxyMode::CustomProxy { url: format!("http://{rl_addr}") },
            &pool_rl,
            &cd_rl,
        )
        .await;
        assert_eq!(r2, None);
        assert_eq!(
            rl_hits.load(Ordering::SeqCst),
            hits_before,
            "cooled-down OKX host must skip HTTP requests immediately"
        );
    }

    #[tokio::test]
    async fn test_issue_632_ai_fallback_paths_preserve_crowding_reduce_half() {
        let crowded_top = MarketMicrostructureContext {
            funding_rate_pct: 0.0011,
            basis_pct: 0.028,
            current_oi_usdt: 40_000_000.0,
            oi_change_1h_pct: 0.9,
            oi_change_4h_pct: 3.49,
            top_trader_long_pct: 71.2,
            top_trader_ls_ratio: 2.47,
            taker_bs_ratio: 0.92,
            okx_funding_rate_pct: None,
        };
        let sig = StrategySignal {
            regime: MarketRegime::Trending,
            action: SignalAction::OpenLong,
            stop_price: Some(90_000.0),
            take_profit_price: Some(96_000.0),
            reason: "突破多".into(),
            sub_mode: None,
        };

        // 1) Missing API key with enabled=true must still preserve ReduceHalf
        let cfg_missing_key = AiFilterConfig {
            enabled: true,
            endpoint_url: "https://api.openai.com/v1/chat/completions".into(),
            model: "gpt-4o-mini".into(),
            timeout_secs: 2,
        };
        let v1 = evaluate_with_ai_full_context_with_proxy(
            &cfg_missing_key,
            None,
            "BTCUSDT",
            StrategyPreset::TrendBreakout,
            &sig,
            92_000.0,
            None,
            Some(&crowded_top),
            &ProxyMode::DirectFirstAuto,
        )
        .await;
        assert_eq!(v1.decision, AiDecision::ReduceHalf);
        assert!(v1.used_fallback);

        // 2) Invalid URL with enabled=true must still preserve ReduceHalf
        let cfg_bad_url = AiFilterConfig {
            enabled: true,
            endpoint_url: "http://not-local.example.com/v1/chat/completions".into(),
            model: "gpt-4o-mini".into(),
            timeout_secs: 2,
        };
        let v2 = evaluate_with_ai_full_context_with_proxy(
            &cfg_bad_url,
            Some("sk-test"),
            "BTCUSDT",
            StrategyPreset::TrendBreakout,
            &sig,
            92_000.0,
            None,
            Some(&crowded_top),
            &ProxyMode::DirectFirstAuto,
        )
        .await;
        assert_eq!(v2.decision, AiDecision::ReduceHalf);
        assert!(v2.used_fallback);

        // 3) HTTP 500 and non-JSON from mock AI endpoint must still preserve ReduceHalf
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let idx = hits_srv.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let resp = if idx == 0 {
                    "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 8\r\nConnection: close\r\n\r\nnot-json"
                };
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        let cfg_srv = AiFilterConfig {
            enabled: true,
            endpoint_url: format!("http://{addr}/v1/chat/completions"),
            model: "gpt-4o-mini".into(),
            timeout_secs: 2,
        };
        let v3 = evaluate_with_ai_full_context_with_proxy(
            &cfg_srv,
            Some("sk-test"),
            "BTCUSDT",
            StrategyPreset::TrendBreakout,
            &sig,
            92_000.0,
            None,
            Some(&crowded_top),
            &ProxyMode::DirectFirstAuto,
        )
        .await;
        assert_eq!(v3.decision, AiDecision::ReduceHalf);
        assert!(v3.used_fallback);

        let v4 = evaluate_with_ai_full_context_with_proxy(
            &cfg_srv,
            Some("sk-test"),
            "BTCUSDT",
            StrategyPreset::TrendBreakout,
            &sig,
            92_000.0,
            None,
            Some(&crowded_top),
            &ProxyMode::DirectFirstAuto,
        )
        .await;
        assert_eq!(v4.decision, AiDecision::ReduceHalf);
        assert!(v4.used_fallback);
        srv.abort();
    }
}
