use bcm_core::{
    deserialize_unit_enum_with_fallback, effective_precision, estimate_position_liquidation_price,
    quantize_to_step, PositionSideLabel, SymbolTradeSpec, TraderPosition,
};
use serde::{Deserialize, Serialize};
#[cfg(feature = "ts-export")]
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum StrategyPreset {
    #[default]
    RegimeAdaptive,
    TrendBreakout,
    MeanReversion,
    CompoundRollingExp,
    EventDrivenAoying,
    LiquiditySweepStructure,
}

impl<'de> Deserialize<'de> for StrategyPreset {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_unit_enum_with_fallback(
            deserializer,
            &[
                ("RegimeAdaptive", Self::RegimeAdaptive),
                ("TrendBreakout", Self::TrendBreakout),
                ("MeanReversion", Self::MeanReversion),
                ("CompoundRollingExp", Self::CompoundRollingExp),
                ("EventDrivenAoying", Self::EventDrivenAoying),
                ("LiquiditySweepStructure", Self::LiquiditySweepStructure),
            ],
            Self::RegimeAdaptive,
            "StrategyPreset",
        )
    }
}

impl StrategyPreset {
    pub fn label_zh(&self) -> &'static str {
        match self {
            Self::RegimeAdaptive => "AI 市场状态自适应 (推荐)",
            Self::TrendBreakout => "趋势突破跟踪 (低回撤)",
            Self::MeanReversion => "均值回归反打 (高胜率)",
            Self::CompoundRollingExp => "小资金浮盈滚仓实验 (高风险)",
            Self::EventDrivenAoying => "事件驱动 · 熬鹰预期差 (情绪反打)",
            Self::LiquiditySweepStructure => "裸K结构 · 流动性扫损 (窄止损高盈亏比)",
        }
    }

    pub fn is_high_risk(&self) -> bool {
        matches!(self, Self::CompoundRollingExp)
    }

    pub fn all() -> [StrategyPreset; 6] {
        [
            StrategyPreset::RegimeAdaptive,
            StrategyPreset::TrendBreakout,
            StrategyPreset::MeanReversion,
            StrategyPreset::CompoundRollingExp,
            StrategyPreset::EventDrivenAoying,
            StrategyPreset::LiquiditySweepStructure,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum EventCatalystBias {
    #[default]
    Neutral,
    Bullish,
    Bearish,
}

impl<'de> Deserialize<'de> for EventCatalystBias {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_unit_enum_with_fallback(
            deserializer,
            &[
                ("Neutral", Self::Neutral),
                ("Bullish", Self::Bullish),
                ("Bearish", Self::Bearish),
            ],
            Self::Neutral,
            "EventCatalystBias",
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct EventCatalystConfig {
    pub catalyst_note: String,
    pub bias: EventCatalystBias,
    pub pause_before_macro_event: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum ExecutionMode {
    #[default]
    Paper,
    BinanceTestnet,
}

impl<'de> Deserialize<'de> for ExecutionMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_unit_enum_with_fallback(
            deserializer,
            &[
                ("Paper", Self::Paper),
                ("BinanceTestnet", Self::BinanceTestnet),
            ],
            Self::Paper,
            "ExecutionMode",
        )
    }
}

impl ExecutionMode {
    pub fn label_zh(&self) -> &'static str {
        match self {
            Self::Paper => "本地模拟盘 (Paper)",
            Self::BinanceTestnet => "币安测试网 (Testnet)",
        }
    }
}

fn default_max_portfolio_exposure_pct() -> f64 {
    500.0
}

fn default_max_same_side_positions() -> u32 {
    2
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct StrategyRiskConfig {
    pub risk_per_trade_pct: f64,
    pub max_leverage: u32,
    pub daily_max_drawdown_pct: f64,
    pub max_open_positions: u32,
    pub initial_capital_usdt: f64,
    #[serde(default = "default_max_portfolio_exposure_pct")]
    pub max_portfolio_exposure_pct: f64,
    #[serde(default = "default_max_same_side_positions")]
    pub max_same_side_positions: u32,
}

impl Default for StrategyRiskConfig {
    fn default() -> Self {
        Self {
            risk_per_trade_pct: 1.0,
            max_leverage: 5,
            daily_max_drawdown_pct: 3.0,
            max_open_positions: 2,
            initial_capital_usdt: 1_000.0,
            max_portfolio_exposure_pct: default_max_portfolio_exposure_pct(),
            max_same_side_positions: default_max_same_side_positions(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct AiFilterConfig {
    pub enabled: bool,
    pub endpoint_url: String,
    pub model: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub timeout_secs: u64,
}

impl Default for AiFilterConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint_url: "https://api.openai.com/v1/chat/completions".into(),
            model: "gpt-4o-mini".into(),
            timeout_secs: 6,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct StrategyConfig {
    pub auto_enabled: bool,
    pub mode: ExecutionMode,
    pub preset: StrategyPreset,
    pub symbols: Vec<String>,
    pub interval: String,
    pub risk: StrategyRiskConfig,
    pub ai_filter: AiFilterConfig,
    pub event_catalyst: EventCatalystConfig,
    #[serde(default = "default_true")]
    pub dynamic_radar_enabled: bool,
}

impl Default for StrategyConfig {
    fn default() -> Self {
        Self {
            auto_enabled: false,
            mode: ExecutionMode::Paper,
            preset: StrategyPreset::RegimeAdaptive,
            symbols: vec![
                "BTCUSDT".into(),
                "ETHUSDT".into(),
                "SOLUSDT".into(),
                "BNBUSDT".into(),
                "DOGEUSDT".into(),
            ],
            interval: "15m".into(),
            risk: StrategyRiskConfig::default(),
            ai_filter: AiFilterConfig::default(),
            event_catalyst: EventCatalystConfig::default(),
            dynamic_radar_enabled: true,
        }
    }
}

/// Inputs for risk-budgeted order sizing.
pub struct OrderSizingInput<'a> {
    pub equity_usdt: f64,
    pub available_margin_usdt: f64,
    pub entry_price: f64,
    pub stop_price: f64,
    pub side: PositionSideLabel,
    pub risk: &'a StrategyRiskConfig,
    pub spec: &'a SymbolTradeSpec,
    pub risk_multiplier: f64,
}

pub const MIN_INITIAL_CAPITAL_USDT: f64 = 10.0;
pub const MAX_INITIAL_CAPITAL_USDT: f64 = 10_000_000.0;
pub const DEFAULT_INITIAL_CAPITAL_USDT: f64 = 1_000.0;

/// Clamps initial capital to safe operational bounds `[10, 10_000_000]`, falling back on non-finite input.
pub fn sanitize_initial_capital(capital_usdt: f64) -> f64 {
    if capital_usdt.is_finite() {
        capital_usdt.clamp(MIN_INITIAL_CAPITAL_USDT, MAX_INITIAL_CAPITAL_USDT)
    } else {
        DEFAULT_INITIAL_CAPITAL_USDT
    }
}

/// Validates an AI filter endpoint URL, enforcing `https://` for non-loopback hosts.
pub fn validate_ai_endpoint_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("AI 接口地址不能为空".into());
    }
    if trimmed.chars().count() > 512 {
        return Err("AI 接口地址长度不得超过 512 个字符".into());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("AI 接口地址不得包含空格或控制字符".into());
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|e| format!("AI 接口地址格式无效: {e}"))?;
    bcm_core::validate_https_or_loopback_parts(
        parsed.scheme(),
        parsed.host_str(),
        !parsed.username().is_empty() || parsed.password().is_some(),
        "AI 接口地址",
    )?;
    Ok(trimmed.to_string())
}

/// Snapshot of an open position used for portfolio-level exposure & correlation checks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OpenExposureSnapshot {
    pub side: PositionSideLabel,
    pub notional_usdt: f64,
}

/// Decision returned by `RiskGuard::evaluate_portfolio_concentration`.
#[derive(Debug, Clone, PartialEq)]
pub struct PortfolioConcentrationDecision {
    pub allowed: bool,
    pub risk_multiplier: f64,
    pub max_remaining_notional_usdt: f64,
    pub same_side_count: usize,
    pub block_reason: Option<String>,
}

/// Hard-enforces risk boundaries so no strategy preset or AI verdict can bypass account limits.
pub struct RiskGuard;

impl RiskGuard {
    pub fn sanitize_config(mut cfg: StrategyConfig) -> StrategyConfig {
        cfg.risk.risk_per_trade_pct = if cfg.risk.risk_per_trade_pct.is_finite() {
            cfg.risk.risk_per_trade_pct.clamp(0.25, 5.0)
        } else {
            1.0
        };
        cfg.risk.max_leverage = cfg.risk.max_leverage.clamp(1, 20);
        cfg.risk.daily_max_drawdown_pct = if cfg.risk.daily_max_drawdown_pct.is_finite() {
            cfg.risk.daily_max_drawdown_pct.clamp(1.0, 25.0)
        } else {
            3.0
        };
        cfg.risk.max_open_positions = cfg.risk.max_open_positions.clamp(1, 5);
        cfg.risk.initial_capital_usdt = sanitize_initial_capital(cfg.risk.initial_capital_usdt);
        cfg.risk.max_portfolio_exposure_pct = if cfg.risk.max_portfolio_exposure_pct.is_finite() {
            cfg.risk.max_portfolio_exposure_pct.clamp(50.0, 1500.0)
        } else {
            default_max_portfolio_exposure_pct()
        };
        cfg.risk.max_same_side_positions = cfg.risk.max_same_side_positions.clamp(1, 5);

        let mut seen_syms = std::collections::HashSet::new();
        let mut cleaned_syms: Vec<String> = cfg
            .symbols
            .into_iter()
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 24
                    && s.chars().all(|c| c.is_ascii_alphanumeric())
                    && seen_syms.insert(s.clone())
            })
            .collect();
        if cleaned_syms.is_empty() {
            cleaned_syms.push("BTCUSDT".into());
        }
        cfg.symbols = cleaned_syms.into_iter().take(10).collect();

        cfg.interval = match cfg.interval.trim() {
            "1m" | "5m" | "15m" | "1h" | "4h" | "1d" => cfg.interval.trim().to_string(),
            _ => "15m".to_string(),
        };
        cfg.ai_filter.timeout_secs = cfg.ai_filter.timeout_secs.clamp(2, 15);
        let trimmed_endpoint = cfg.ai_filter.endpoint_url.trim();
        cfg.ai_filter.endpoint_url = if trimmed_endpoint.is_empty() {
            // Never silently keep ai_filter enabled when falling back to api.openai.com,
            // or the user's Bearer key could be sent to OpenAI unexpectedly.
            cfg.ai_filter.enabled = false;
            AiFilterConfig::default().endpoint_url
        } else {
            match validate_ai_endpoint_url(trimmed_endpoint) {
                Ok(valid) => valid,
                Err(_) => {
                    cfg.ai_filter.enabled = false;
                    AiFilterConfig::default().endpoint_url
                }
            }
        };
        let trimmed_model = cfg.ai_filter.model.trim();
        if trimmed_model.is_empty()
            || trimmed_model.chars().count() > 128
            || cfg.ai_filter.model.chars().any(char::is_control)
        {
            cfg.ai_filter.model = AiFilterConfig::default().model;
        } else {
            cfg.ai_filter.model = trimmed_model.to_string();
        }
        cfg.event_catalyst.catalyst_note = cfg
            .event_catalyst
            .catalyst_note
            .trim()
            .chars()
            .take(400)
            .collect();
        cfg
    }

    pub fn check_daily_breaker(
        equity_usdt: f64,
        daily_anchor_equity_usdt: f64,
        risk: &StrategyRiskConfig,
    ) -> Option<String> {
        if !daily_anchor_equity_usdt.is_finite()
            || daily_anchor_equity_usdt <= 0.0
            || !equity_usdt.is_finite()
            || !risk.daily_max_drawdown_pct.is_finite()
            || risk.daily_max_drawdown_pct <= 0.0
        {
            return None;
        }
        let dd_pct = ((daily_anchor_equity_usdt - equity_usdt) / daily_anchor_equity_usdt) * 100.0;
        if dd_pct >= risk.daily_max_drawdown_pct {
            Some(format!(
                "触发日内最大回撤熔断 (-{dd_pct:.2}% >= 阈值 -{:.2}%)",
                risk.daily_max_drawdown_pct
            ))
        } else {
            None
        }
    }

    pub fn validate_stop_loss(
        side: PositionSideLabel,
        entry_price: f64,
        stop_price: f64,
    ) -> Result<(), String> {
        if !entry_price.is_finite() || entry_price <= 0.0 || !stop_price.is_finite() || stop_price <= 0.0 {
            return Err("开仓必须附带有效入场价与止损价".into());
        }
        match side {
            PositionSideLabel::Long if stop_price >= entry_price => {
                Err("做多止损价必须严格低于入场价".into())
            }
            PositionSideLabel::Short if stop_price <= entry_price => {
                Err("做空止损价必须严格高于入场价".into())
            }
            _ => Ok(()),
        }
    }

    pub fn validate_take_profit(
        side: PositionSideLabel,
        entry_price: f64,
        take_profit_price: f64,
    ) -> Result<(), String> {
        if !entry_price.is_finite()
            || entry_price <= 0.0
            || !take_profit_price.is_finite()
            || take_profit_price <= 0.0
        {
            return Err("止盈价必须为大于 0 的有限正数".into());
        }
        match side {
            PositionSideLabel::Long if take_profit_price <= entry_price => {
                Err("做多止盈价必须严格高于入场价".into())
            }
            PositionSideLabel::Short if take_profit_price >= entry_price => {
                Err("做空止盈价必须严格低于入场价".into())
            }
            _ => Ok(()),
        }
    }

    pub fn compute_order_qty(input: &OrderSizingInput<'_>) -> Result<(f64, f64), String> {
        Self::compute_order_qty_capped(input, None)
    }

    pub fn compute_order_qty_capped(
        input: &OrderSizingInput<'_>,
        max_notional_cap_usdt: Option<f64>,
    ) -> Result<(f64, f64), String> {
        Self::validate_stop_loss(input.side, input.entry_price, input.stop_price)?;
        if !input.equity_usdt.is_finite()
            || input.equity_usdt <= 0.0
            || !input.available_margin_usdt.is_finite()
        {
            return Err("账户可用保证金不足".into());
        }
        if !input.risk_multiplier.is_finite()
            || input.risk_multiplier <= 0.0
            || !input.risk.risk_per_trade_pct.is_finite()
            || input.risk.risk_per_trade_pct <= 0.0
            || input.risk.max_leverage == 0
        {
            return Err("风控参数或风险乘数无效".into());
        }
        let stop_dist_pct =
            ((input.entry_price - input.stop_price).abs() / input.entry_price).max(0.002);
        let mult = input.risk_multiplier.clamp(0.1, 1.0);
        let base_max_loss_usdt = input.equity_usdt * (input.risk.risk_per_trade_pct / 100.0);
        let base_risk_notional = base_max_loss_usdt / stop_dist_pct;
        let leverage_cap_notional =
            input.available_margin_usdt.max(0.0) * (input.risk.max_leverage as f64) * 0.92;
        if !base_max_loss_usdt.is_finite()
            || !base_risk_notional.is_finite()
            || !leverage_cap_notional.is_finite()
        {
            return Err("仓位名义价值计算超出数值安全上限".into());
        }
        let mut target_notional = base_risk_notional.min(leverage_cap_notional) * mult;
        if let Some(cap) = max_notional_cap_usdt {
            if cap.is_finite() {
                target_notional = target_notional.min(cap.max(0.0));
            }
        }
        if !target_notional.is_finite() {
            return Err("仓位名义价值计算超出数值安全上限".into());
        }
        if target_notional < input.spec.min_notional {
            return Err(format!(
                "计算仓位名义价值 ({target_notional:.2}U) 低于 {} 最小门槛 ({:.2}U)",
                input.spec.symbol, input.spec.min_notional
            ));
        }
        let eff_step = input.spec.effective_market_step_size();
        let eff_min_qty = input.spec.effective_market_min_qty();
        let eff_max_qty = input.spec.effective_market_max_qty();

        let raw_qty = target_notional / input.entry_price;
        if !raw_qty.is_finite() {
            return Err("下单数量计算超出数值安全上限".into());
        }
        let qty_prec = effective_precision(eff_step, input.spec.quantity_precision);
        let mut qty = quantize_to_step(raw_qty, eff_step, qty_prec);
        if let Some(max_q) = eff_max_qty {
            if qty > max_q {
                qty = quantize_to_step(max_q, eff_step, qty_prec);
            }
        }
        let actual_notional = qty * input.entry_price;
        let margin_used = actual_notional / (input.risk.max_leverage as f64);
        if !qty.is_finite()
            || qty <= 0.0
            || !actual_notional.is_finite()
            || actual_notional <= 0.0
            || !margin_used.is_finite()
        {
            return Err("取整后仓位或保证金超出数值安全上限或为零".into());
        }
        if qty < eff_min_qty || actual_notional < input.spec.min_notional {
            return Err(format!(
                "取整后下单量 ({qty}) 低于 {} 最小限制",
                input.spec.symbol
            ));
        }
        Ok((qty, margin_used))
    }

    pub fn estimate_liq_price(
        symbol: &str,
        side: PositionSideLabel,
        qty: f64,
        entry_price: f64,
        leverage: u32,
    ) -> Option<f64> {
        let pos = TraderPosition {
            symbol: symbol.into(),
            side,
            qty,
            entry_price,
            mark_price: entry_price,
            unrealized_pnl: 0.0,
            roe_pct: 0.0,
            leverage: Some(leverage),
            leverage_inferred: false,
            is_hidden_penetrated: false,
        };
        estimate_position_liquidation_price(&pos, Some(leverage as f64))
    }

    /// Computes cross-margin liquidation price based on actual account collateral backing this position
    /// (excluding phantom isolated-leverage liquidations inside a wide stop on well-funded accounts).
    fn portfolio_notional_budget(
        open_positions: &[OpenExposureSnapshot],
        equity_usdt: f64,
        risk: &StrategyRiskConfig,
    ) -> (f64, f64, f64, f64) {
        let max_exposure_pct = if risk.max_portfolio_exposure_pct.is_finite() {
            risk.max_portfolio_exposure_pct.clamp(50.0, 1500.0)
        } else {
            default_max_portfolio_exposure_pct()
        };
        let used_notional: f64 = open_positions
            .iter()
            .map(|p| {
                if p.notional_usdt.is_finite() && p.notional_usdt > 0.0 {
                    p.notional_usdt
                } else {
                    0.0
                }
            })
            .sum();
        let max_total_notional = if equity_usdt.is_finite() && equity_usdt > 0.0 {
            equity_usdt * (max_exposure_pct / 100.0)
        } else {
            0.0
        };
        let remaining_notional = (max_total_notional - used_notional).max(0.0);
        (used_notional, max_total_notional, max_exposure_pct, remaining_notional)
    }

    /// Returns remaining portfolio notional budget (USDT) under `max_portfolio_exposure_pct`.
    pub fn remaining_portfolio_notional_budget(
        open_positions: &[OpenExposureSnapshot],
        equity_usdt: f64,
        risk: &StrategyRiskConfig,
    ) -> f64 {
        Self::portfolio_notional_budget(open_positions, equity_usdt, risk).3
    }

    pub fn evaluate_portfolio_concentration(
        open_positions: &[OpenExposureSnapshot],
        candidate_side: PositionSideLabel,
        equity_usdt: f64,
        risk: &StrategyRiskConfig,
    ) -> PortfolioConcentrationDecision {
        let max_same = risk.max_same_side_positions.clamp(1, 5) as usize;
        let same_side_count = open_positions
            .iter()
            .filter(|p| p.side == candidate_side)
            .count();
        let side_label = match candidate_side {
            PositionSideLabel::Long => "做多",
            PositionSideLabel::Short => "做空",
        };
        if same_side_count >= max_same {
            return PortfolioConcentrationDecision {
                allowed: false,
                risk_multiplier: 0.0,
                max_remaining_notional_usdt: 0.0,
                same_side_count,
                block_reason: Some(format!(
                    "同向({side_label})持仓已达集中度上限 ({same_side_count}/{max_same})，拦截同向共振重仓"
                )),
            };
        }

        let (used_notional, max_total_notional, max_exposure_pct, remaining_notional) =
            Self::portfolio_notional_budget(open_positions, equity_usdt, risk);
        if remaining_notional < 10.0 {
            return PortfolioConcentrationDecision {
                allowed: false,
                risk_multiplier: 0.0,
                max_remaining_notional_usdt: 0.0,
                same_side_count,
                block_reason: Some(format!(
                    "组合总名义敞口已达上限 ({used_notional:.0}U / {max_total_notional:.0}U, {max_exposure_pct:.0}%)"
                )),
            };
        }

        let same_side_haircut = 1.0 / (1.0 + 0.35 * (same_side_count as f64));
        PortfolioConcentrationDecision {
            allowed: true,
            risk_multiplier: same_side_haircut,
            max_remaining_notional_usdt: remaining_notional,
            same_side_count,
            block_reason: None,
        }
    }

    pub fn estimate_cross_liq_price(
        side: PositionSideLabel,
        qty: f64,
        entry_price: f64,
        cross_collateral_usdt: f64,
    ) -> Option<f64> {
        if !qty.is_finite()
            || qty <= 0.0
            || !entry_price.is_finite()
            || entry_price <= 0.0
            || !cross_collateral_usdt.is_finite()
            || cross_collateral_usdt <= 0.0
        {
            return None;
        }
        let mmr = 0.004_f64;
        let collateral_per_unit = cross_collateral_usdt / qty;
        match side {
            PositionSideLabel::Long => {
                Some(((entry_price - collateral_per_unit) / (1.0 - mmr)).max(0.0))
            }
            PositionSideLabel::Short => {
                Some(((entry_price + collateral_per_unit) / (1.0 + mmr)).max(0.0))
            }
        }
    }
}


/// Ranks Binance Futures contracts across the entire market (300+ perpetuals) to discover top
/// actionable opportunities (near 24h extremes for liquidity sweeps, extreme funding rates, and
/// high-volume movers) while preserving the user's core watchlist.
pub fn rank_futures_opportunities(
    tickers: &[bcm_core::TickerTick],
    funding_by_symbol: &std::collections::HashMap<String, f64>,
    base_symbols: &[String],
    max_dynamic: usize,
) -> Vec<String> {
    let mut result = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for raw in base_symbols {
        let s = raw.trim().to_ascii_uppercase();
        if !s.is_empty() && seen.insert(s.clone()) {
            result.push(s);
        }
    }
    if max_dynamic == 0 || tickers.is_empty() {
        return result;
    }

    let mut scored: Vec<(String, f64)> = Vec::new();
    for tk in tickers {
        let sym = tk.symbol.trim().to_ascii_uppercase();
        if !sym.ends_with("USDT") || seen.contains(&sym) {
            continue;
        }
        if !tk.last_price.is_finite()
            || tk.last_price <= 0.0
            || !tk.quote_volume.is_finite()
            || tk.quote_volume < 30_000_000.0
        {
            continue;
        }
        let mut score = 0.0;
        // 1. Near 24h high/low boundary (prime liquidity sweep zone)
        if tk.high_price.is_finite() && tk.high_price > 0.0 {
            let dist_hi = ((tk.high_price - tk.last_price) / tk.high_price).abs() * 100.0;
            if dist_hi <= 1.5 {
                score += 35.0;
            }
        }
        if tk.low_price.is_finite() && tk.low_price > 0.0 {
            let dist_lo = ((tk.last_price - tk.low_price) / tk.low_price).abs() * 100.0;
            if dist_lo <= 1.5 {
                score += 35.0;
            }
        }
        // 2. Extreme funding rate (squeeze or crowded trap)
        if let Some(&fr_pct) = funding_by_symbol.get(&sym) {
            let afr = fr_pct.abs();
            if afr >= 0.10 {
                score += 45.0;
            } else if afr >= 0.03 {
                score += 30.0;
            } else if afr >= 0.015 {
                score += 12.0;
            }
        }
        // 3. Volatility & volume momentum
        let abs_chg = tk.price_change_pct().abs().min(25.0);
        let vol_bonus = (tk.quote_volume / 100_000_000.0).min(15.0);
        score += abs_chg * 1.5 + vol_bonus;

        if score >= 25.0 {
            scored.push((sym, score));
        }
    }

    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (sym, _) in scored.into_iter().take(max_dynamic) {
        if seen.insert(sym.clone()) {
            result.push(sym);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use bcm_core::default_symbol_trade_spec;

    #[test]
    fn test_risk_guard_clamps_bounds_and_rejects_missing_stop_loss() {
        let dirty = StrategyConfig {
            symbols: vec![" btc usdt ".into(), "bad!".into(), "ETHUSDT".into()],
            interval: "99m".into(),
            risk: StrategyRiskConfig {
                risk_per_trade_pct: 99.0,
                max_leverage: 125,
                daily_max_drawdown_pct: 90.0,
                max_open_positions: 99,
                initial_capital_usdt: 1.0,
                max_portfolio_exposure_pct: 9999.0,
                max_same_side_positions: 99,
            },
            ..Default::default()
        };
        let clean = RiskGuard::sanitize_config(dirty);
        assert!((clean.risk.risk_per_trade_pct - 5.0).abs() < 1e-6);
        assert_eq!(clean.risk.max_leverage, 20);
        assert!((clean.risk.daily_max_drawdown_pct - 25.0).abs() < 1e-6);
        assert_eq!(clean.risk.max_open_positions, 5);
        assert!((clean.risk.initial_capital_usdt - 10.0).abs() < 1e-6);
        assert!((clean.risk.max_portfolio_exposure_pct - 1500.0).abs() < 1e-6);
        assert_eq!(clean.risk.max_same_side_positions, 5);
        assert_eq!(clean.symbols, vec!["ETHUSDT".to_string()]);
        assert_eq!(clean.interval, "15m");

        // Wrong stop direction is hard rejected
        assert!(RiskGuard::validate_stop_loss(PositionSideLabel::Long, 100.0, 101.0).is_err());
        assert!(RiskGuard::validate_stop_loss(PositionSideLabel::Short, 100.0, 99.0).is_err());

        // Risk-based sizing stays within max loss and leverage margin
        let spec = default_symbol_trade_spec("ETHUSDT");
        let risk_cfg = StrategyRiskConfig::default();
        let (qty, margin) = RiskGuard::compute_order_qty(&OrderSizingInput {
            equity_usdt: 1_000.0,
            available_margin_usdt: 1_000.0,
            entry_price: 2_000.0,
            stop_price: 1_960.0,
            side: PositionSideLabel::Long,
            risk: &risk_cfg,
            spec: &spec,
            risk_multiplier: 1.0,
        })
        .expect("qty");
        // 1% of 1000 = 10U risk, 2% SL -> 500U notional -> 0.25 ETH, 5x -> 100U margin
        assert!((qty - 0.25).abs() < 1e-6);
        assert!((margin - 100.0).abs() < 1e-3);
        assert!(RiskGuard::check_daily_breaker(965.0, 1_000.0, &StrategyRiskConfig::default()).is_some());
    }

    #[test]
    fn test_risk_guard_clamps_extreme_capital_and_guards_compute_order_qty_overflow() {
        let extreme = StrategyConfig {
            risk: StrategyRiskConfig {
                initial_capital_usdt: 1e308,
                ..Default::default()
            },
            ..Default::default()
        };
        let sanitized = RiskGuard::sanitize_config(extreme);
        assert!(
            (sanitized.risk.initial_capital_usdt - 10_000_000.0).abs() < 1e-6,
            "initial_capital_usdt 1e308 should clamp to 10_000_000.0, got {}",
            sanitized.risk.initial_capital_usdt
        );

        let inf_cfg = RiskGuard::sanitize_config(StrategyConfig {
            risk: StrategyRiskConfig {
                initial_capital_usdt: f64::INFINITY,
                ..Default::default()
            },
            ..Default::default()
        });
        assert!((inf_cfg.risk.initial_capital_usdt - 1_000.0).abs() < 1e-6);

        let spec = default_symbol_trade_spec("BTCUSDT");
        let risk_cfg = StrategyRiskConfig::default();
        let overflow_res = RiskGuard::compute_order_qty(&OrderSizingInput {
            equity_usdt: 1e308,
            available_margin_usdt: 1e308,
            entry_price: 50_000.0,
            stop_price: 49_000.0,
            side: PositionSideLabel::Long,
            risk: &risk_cfg,
            spec: &spec,
            risk_multiplier: 1.0,
        });
        let err = overflow_res.expect_err("1e308 equity must fail with overflow guard rather than returning 0/inf qty");
        assert!(
            !err.contains("取整后下单量 (0)"),
            "should reject overflow explicitly before quantize_to_step, got: {err}"
        );

        let nan_mult_res = RiskGuard::compute_order_qty(&OrderSizingInput {
            equity_usdt: 1_000.0,
            available_margin_usdt: 1_000.0,
            entry_price: 50_000.0,
            stop_price: 49_000.0,
            side: PositionSideLabel::Long,
            risk: &risk_cfg,
            spec: &spec,
            risk_multiplier: f64::NAN,
        });
        assert!(nan_mult_res.is_err(), "NaN risk_multiplier must be rejected");
    }

    #[test]
    fn test_risk_guard_sanitizes_invalid_and_non_https_ai_endpoint_url() {
        let default_url = AiFilterConfig::default().endpoint_url;
        for bad in [
            "http://remote.openai-proxy.com/v1/chat/completions",
            "ftp://127.0.0.1:8080/v1/chat/completions",
            "not-a-valid-url",
            "http://localhost.evil.com/v1/chat/completions",
        ] {
            let clean = RiskGuard::sanitize_config(StrategyConfig {
                ai_filter: AiFilterConfig {
                    enabled: true,
                    endpoint_url: bad.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
            assert_eq!(
                clean.ai_filter.endpoint_url, default_url,
                "invalid/insecure endpoint '{bad}' must not survive sanitize_config"
            );
        }

        for ok in [
            "https://custom-llm.example.com/v1/chat/completions",
            "http://127.0.0.1:11434/v1/chat/completions",
            "http://localhost:11434/v1/chat/completions",
        ] {
            let clean = RiskGuard::sanitize_config(StrategyConfig {
                ai_filter: AiFilterConfig {
                    enabled: true,
                    endpoint_url: ok.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
            assert_eq!(clean.ai_filter.endpoint_url, ok);
        }
    }

    #[test]
    fn test_strategy_config_and_portfolio_legacy_partial_json_deserializes_with_defaults() {
        use crate::backtest::SimulatedTrade;
        use crate::paper::PaperPortfolio;

        let legacy_cfg_json = r#"{
            "auto_enabled": true,
            "preset": "TrendBreakout",
            "risk": { "max_leverage": 3, "initial_capital_usdt": 2500.0 }
        }"#;
        let cfg: StrategyConfig =
            serde_json::from_str(legacy_cfg_json).expect("legacy StrategyConfig must deserialize");
        assert!(cfg.auto_enabled);
        assert_eq!(cfg.preset, StrategyPreset::TrendBreakout);
        assert_eq!(cfg.risk.max_leverage, 3);
        assert!((cfg.risk.daily_max_drawdown_pct - 3.0).abs() < 1e-9);
        assert!(!cfg.ai_filter.enabled);
        assert!(
            cfg.dynamic_radar_enabled,
            "legacy StrategyConfig missing dynamic_radar_enabled must default to true"
        );

        let legacy_portfolio_json = r#"{
            "initial_capital_usdt": 2500.0,
            "available_margin_usdt": 2000.0,
            "equity_usdt": 2650.0,
            "daily_anchor_equity_usdt": 2500.0,
            "open_positions": [{
                "symbol": "BTCUSDT",
                "side": "Long",
                "qty": 0.02,
                "entry_price": 95000.0,
                "mark_price": 96000.0,
                "stop_price": 93000.0,
                "liquidation_price": 75000.0,
                "leverage": 5,
                "margin_used_usdt": 380.0
            }],
            "closed_trades": [{
                "id": "t-1",
                "symbol": "ETHUSDT",
                "side": "Short",
                "entry_price": 3200.0,
                "exit_price": 3100.0,
                "qty": 0.5,
                "pnl_usdt": 50.0
            }]
        }"#;
        let portfolio: PaperPortfolio = serde_json::from_str(legacy_portfolio_json)
            .expect("legacy PaperPortfolio must deserialize with defaults");
        assert_eq!(portfolio.open_positions.len(), 1);
        assert_eq!(portfolio.closed_trades.len(), 1);
        assert!(portfolio.is_sane(), "hydrated legacy portfolio must pass is_sane()");

        let partial_trade: SimulatedTrade =
            serde_json::from_str(r#"{"id":"legacy-2","symbol":"SOLUSDT"}"#)
                .expect("partial SimulatedTrade must deserialize");
        assert_eq!(partial_trade.id, "legacy-2");
        assert_eq!(partial_trade.symbol, "SOLUSDT");
    }

    #[test]
    fn test_risk_guard_non_adjacent_symbol_dedup_zero_multiplier_and_margin_cap_half() {
        let cfg = RiskGuard::sanitize_config(StrategyConfig {
            symbols: vec![
                "BTCUSDT".into(),
                "ethusdt".into(),
                "BTCUSDT".into(),
                "SOLUSDT".into(),
                "ETHUSDT".into(),
            ],
            ..Default::default()
        });
        assert_eq!(
            cfg.symbols,
            vec![
                "BTCUSDT".to_string(),
                "ETHUSDT".to_string(),
                "SOLUSDT".to_string()
            ]
        );

        let spec = default_symbol_trade_spec("BTCUSDT");
        let risk_cfg = StrategyRiskConfig::default();
        let zero_res = RiskGuard::compute_order_qty(&OrderSizingInput {
            equity_usdt: 1_000.0,
            available_margin_usdt: 1_000.0,
            entry_price: 50_000.0,
            stop_price: 49_000.0,
            side: PositionSideLabel::Long,
            risk: &risk_cfg,
            spec: &spec,
            risk_multiplier: 0.0,
        });
        assert!(zero_res.is_err(), "zero risk_multiplier must be rejected");

        // Margin-capped scenario: 100U available * 5x * 0.92 = 460U cap, while 5% risk on 1% SL = 5000U
        let capped_risk = StrategyRiskConfig {
            risk_per_trade_pct: 5.0,
            max_leverage: 5,
            ..Default::default()
        };
        let (full_qty, _) = RiskGuard::compute_order_qty(&OrderSizingInput {
            equity_usdt: 1_000.0,
            available_margin_usdt: 100.0,
            entry_price: 100.0,
            stop_price: 99.0,
            side: PositionSideLabel::Long,
            risk: &capped_risk,
            spec: &default_symbol_trade_spec("SOLUSDT"),
            risk_multiplier: 1.0,
        })
        .expect("full qty");
        let (half_qty, _) = RiskGuard::compute_order_qty(&OrderSizingInput {
            equity_usdt: 1_000.0,
            available_margin_usdt: 100.0,
            entry_price: 100.0,
            stop_price: 99.0,
            side: PositionSideLabel::Long,
            risk: &capped_risk,
            spec: &default_symbol_trade_spec("SOLUSDT"),
            risk_multiplier: 0.5,
        })
        .expect("half qty");
        assert!(
            half_qty <= full_qty * 0.55,
            "ReduceHalf must halve margin-capped qty too: full={full_qty}, half={half_qty}"
        );
    }

    #[test]
    fn test_risk_guard_sanitize_disables_ai_filter_when_endpoint_invalid_or_empty() {
        for bad in [
            "http://192.168.1.50:11434/v1/chat/completions",
            "not-a-url",
            "",
            "   ",
        ] {
            let clean = RiskGuard::sanitize_config(StrategyConfig {
                ai_filter: AiFilterConfig {
                    enabled: true,
                    endpoint_url: bad.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
            assert!(
                !clean.ai_filter.enabled,
                "sanitize_config must disable ai_filter when endpoint '{bad}' falls back to default OpenAI URL so API keys are never exfiltrated"
            );
        }
    }

    #[test]
    fn test_sanitize_config_trims_and_bounds_ai_filter_model() {
        let mut cfg = StrategyConfig::default();
        cfg.ai_filter.model = format!("gpt-4o\n\r\0{}", "x".repeat(300));
        let clean = RiskGuard::sanitize_config(cfg);
        assert!(clean.ai_filter.model.chars().count() <= 128);
        assert!(!clean.ai_filter.model.chars().any(char::is_control));
    }

    #[test]
    fn test_strategy_enums_fallback_on_unknown_future_variants() {
        let json = r#"{
            "preset": "FutureAlphaV9",
            "mode": "LiveMainnetV2",
            "event_catalyst": { "bias": "SuperBullish" }
        }"#;
        let cfg: StrategyConfig =
            serde_json::from_str(json).expect("unknown strategy enums must fall back safely");
        assert_eq!(cfg.preset, StrategyPreset::RegimeAdaptive);
        assert_eq!(cfg.mode, ExecutionMode::Paper);
        assert_eq!(cfg.event_catalyst.bias, EventCatalystBias::Neutral);
        assert!(serde_json::from_str::<StrategyPreset>("42").is_err());
    }

    #[test]
    fn test_rank_futures_opportunities_prioritizes_extreme_funding_and_24h_boundaries() {
        let tickers = vec![
            bcm_core::TickerTick {
                symbol: "NATGASUSDT".into(),
                last_price: 3.54,
                open_price: 3.38,
                high_price: 3.55,
                low_price: 3.28,
                quote_volume: 130_000_000.0,
                event_time_ms: 1,
            },
            bcm_core::TickerTick {
                symbol: "LOWVOLUSDT".into(),
                last_price: 1.0,
                open_price: 0.9,
                high_price: 1.0,
                low_price: 0.8,
                quote_volume: 5_000_000.0, // filtered out (<30M)
                event_time_ms: 1,
            },
            bcm_core::TickerTick {
                symbol: "ZECUSDT".into(),
                last_price: 737.0,
                open_price: 798.0,
                high_price: 811.0,
                low_price: 736.0,
                quote_volume: 1_200_000_000.0,
                event_time_ms: 1,
            },
        ];
        let mut fr = std::collections::HashMap::new();
        fr.insert("NATGASUSDT".into(), -0.30);
        fr.insert("ZECUSDT".into(), -0.007);
        let picked = rank_futures_opportunities(&tickers, &fr, &["BTCUSDT".into()], 2);
        assert_eq!(picked[0], "BTCUSDT");
        assert!(picked.contains(&"NATGASUSDT".to_string()));
        assert!(picked.contains(&"ZECUSDT".to_string()));
        assert!(!picked.contains(&"LOWVOLUSDT".to_string()));
    }

    #[test]
    fn test_issue_556_risk_guard_enforces_market_lot_size() {
        // BTCUSDT has LOT_SIZE.maxQty=1000 but MARKET_LOT_SIZE.maxQty=120
        let btc_spec = default_symbol_trade_spec("BTCUSDT");
        let large_risk = StrategyRiskConfig {
            initial_capital_usdt: 10_000_000.0,
            risk_per_trade_pct: 5.0,
            max_leverage: 10,
            ..Default::default()
        };
        let (qty, margin) = RiskGuard::compute_order_qty(&OrderSizingInput {
            equity_usdt: 10_000_000.0,
            available_margin_usdt: 10_000_000.0,
            entry_price: 50_000.0,
            stop_price: 49_900.0,
            side: PositionSideLabel::Long,
            risk: &large_risk,
            spec: &btc_spec,
            risk_multiplier: 1.0,
        })
        .expect("oversized qty should clamp to MARKET_LOT_SIZE.maxQty");
        assert!(
            (qty - 120.0).abs() < 1e-9,
            "BTCUSDT qty must cap at MARKET_LOT_SIZE.maxQty=120, got {qty}"
        );
        assert!((margin - (120.0 * 50_000.0 / 10.0)).abs() < 1e-6);

        // Coarser MARKET_LOT_SIZE stepSize=0.1 and stricter minQty=0.5 than LOT_SIZE (0.001)
        let strict_mkt_spec = SymbolTradeSpec {
            symbol: "ETHUSDT".into(),
            base_asset: "ETH".into(),
            quote_asset: "USDT".into(),
            tick_size: 0.01,
            step_size: 0.001,
            min_qty: 0.001,
            max_qty: Some(10_000.0),
            market_step_size: Some(0.1),
            market_min_qty: Some(0.5),
            market_max_qty: Some(100.0),
            min_notional: 20.0,
            price_precision: 2,
            quantity_precision: 3,
        };
        // 1% of 1000 = 10U risk, 2% SL -> 500U notional -> 0.25 ETH < market_min_qty=0.5 -> rejected!
        let small_risk = StrategyRiskConfig::default();
        let err = RiskGuard::compute_order_qty(&OrderSizingInput {
            equity_usdt: 1_000.0,
            available_margin_usdt: 1_000.0,
            entry_price: 2_000.0,
            stop_price: 1_960.0,
            side: PositionSideLabel::Long,
            risk: &small_risk,
            spec: &strict_mkt_spec,
            risk_multiplier: 1.0,
        })
        .expect_err("qty below market_min_qty=0.5 must be rejected");
        assert!(err.contains("最小限制"), "unexpected err: {err}");

        // 1.5% of 2000 = 30U risk -> 1500U -> 0.75 ETH -> floors to market_step_size=0.1 -> 0.7 ETH
        let med_risk = StrategyRiskConfig {
            risk_per_trade_pct: 1.5,
            ..Default::default()
        };
        let (step_qty, _) = RiskGuard::compute_order_qty(&OrderSizingInput {
            equity_usdt: 2_000.0,
            available_margin_usdt: 2_000.0,
            entry_price: 2_000.0,
            stop_price: 1_960.0,
            side: PositionSideLabel::Long,
            risk: &med_risk,
            spec: &strict_mkt_spec,
            risk_multiplier: 1.0,
        })
        .expect("0.7 ETH quantized to market_step_size=0.1");
        assert!(
            (step_qty - 0.7).abs() < 1e-9,
            "qty must quantize to market_step_size=0.1 (0.7), got {step_qty}"
        );
    }

    #[test]
    fn test_issue_603_portfolio_exposure_and_same_side_concentration_guard() {
        let risk = StrategyRiskConfig {
            max_portfolio_exposure_pct: 200.0,
            max_same_side_positions: 2,
            ..Default::default()
        };
        let open = vec![OpenExposureSnapshot {
            side: PositionSideLabel::Long,
            notional_usdt: 800.0,
        }];
        // 1 existing Long -> allowed with correlation haircut (<1.0) and remaining 1200U budget
        let d1 = RiskGuard::evaluate_portfolio_concentration(&open, PositionSideLabel::Long, 1_000.0, &risk);
        assert!(d1.allowed);
        assert!(d1.risk_multiplier < 0.8);
        assert!((d1.max_remaining_notional_usdt - 1_200.0).abs() < 1e-6);

        // 2 existing Longs -> same-side concentration limit blocks 3rd Long, while Short is still allowed
        let open_two = vec![
            OpenExposureSnapshot { side: PositionSideLabel::Long, notional_usdt: 600.0 },
            OpenExposureSnapshot { side: PositionSideLabel::Long, notional_usdt: 600.0 },
        ];
        let d_long_block = RiskGuard::evaluate_portfolio_concentration(&open_two, PositionSideLabel::Long, 1_000.0, &risk);
        assert!(!d_long_block.allowed);
        assert!(d_long_block.block_reason.unwrap().contains("同向"));

        let d_short_ok = RiskGuard::evaluate_portfolio_concentration(&open_two, PositionSideLabel::Short, 1_000.0, &risk);
        assert!(d_short_ok.allowed);
        assert!((d_short_ok.risk_multiplier - 1.0).abs() < 1e-6);
        assert!((d_short_ok.max_remaining_notional_usdt - 800.0).abs() < 1e-6);

        // Total exposure exhausted -> blocks even opposite side
        let open_full = vec![OpenExposureSnapshot { side: PositionSideLabel::Long, notional_usdt: 1_995.0 }];
        let d_cap_block = RiskGuard::evaluate_portfolio_concentration(&open_full, PositionSideLabel::Short, 1_000.0, &risk);
        assert!(!d_cap_block.allowed);
        assert!(d_cap_block.block_reason.unwrap().contains("组合总名义敞口"));
    }
}
