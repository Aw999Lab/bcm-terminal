use bcm_binance::{ProxyHttpClients, SharedProxyHttpClient};
use bcm_core::ProxyMode;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;
#[cfg(feature = "ts-export")]
use ts_rs::TS;

static ONCHAIN_SCAN_HTTP_POOL: SharedProxyHttpClient = SharedProxyHttpClient::new();
static ONCHAIN_PRICE_HTTP_POOL: SharedProxyHttpClient = SharedProxyHttpClient::new();

const DEFAULT_DEXSCREENER_BASE: &str = "https://api.dexscreener.com";
const DEFAULT_RUGCHECK_BASE: &str = "https://api.rugcheck.xyz";
const DEFAULT_GOPLUS_BASE: &str = "https://api.gopluslabs.io";

const PAPER_SWAP_SLIPPAGE: f64 = 0.015;
const PAPER_SWAP_GAS_USDT: f64 = 0.25;
const MAX_CLOSED_MEME_TRADES: usize = 100;
const MIN_VALID_MTM_LIQUIDITY_USD: f64 = 1_000.0;

fn is_base58_byte(b: u8) -> bool {
    matches!(
        b,
        b'1'..=b'9' | b'A'..=b'H' | b'J'..=b'N' | b'P'..=b'Z' | b'a'..=b'k' | b'm'..=b'z'
    )
}

/// Validates a token contract/mint address strictly by chain format to block URL/query injection.
pub fn is_valid_token_address_for_chain(chain: &str, address: &str) -> bool {
    let ch = chain.trim().to_ascii_lowercase();
    let addr = address.trim();
    match ch.as_str() {
        "solana" => (32..=44).contains(&addr.len()) && addr.bytes().all(is_base58_byte),
        "bsc" | "base" => {
            addr.len() == 42
                && (addr.starts_with("0x") || addr.starts_with("0X"))
                && addr[2..].bytes().all(|b| b.is_ascii_hexdigit())
        }
        _ => false,
    }
}

/// Preserves Base58 case sensitivity for Solana and normalizes EVM hex addresses to lowercase.
pub fn normalize_chain_address(chain: &str, address: &str) -> String {
    let ch = chain.trim().to_ascii_lowercase();
    let addr = address.trim();
    if ch == "solana" {
        addr.to_string()
    } else {
        addr.to_ascii_lowercase()
    }
}

/// Composite `(chain, normalized_address)` key preventing cross-chain collision on identical addresses.
pub fn chain_address_key(chain: &str, address: &str) -> String {
    format!(
        "{}:{}",
        chain.trim().to_ascii_lowercase(),
        normalize_chain_address(chain, address)
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum OnchainChain {
    #[default]
    All,
    Solana,
    Bsc,
    Base,
}

impl<'de> Deserialize<'de> for OnchainChain {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        bcm_core::deserialize_unit_enum_with_fallback(
            deserializer,
            &[
                ("All", Self::All),
                ("Solana", Self::Solana),
                ("Bsc", Self::Bsc),
                ("Base", Self::Base),
            ],
            Self::All,
            "OnchainChain",
        )
    }
}

impl OnchainChain {
    pub fn matches_chain_id(&self, chain_id: &str) -> bool {
        let norm = chain_id.trim().to_ascii_lowercase();
        match self {
            Self::All => matches!(norm.as_str(), "solana" | "bsc" | "base"),
            Self::Solana => norm == "solana",
            Self::Bsc => norm == "bsc",
            Self::Base => norm == "base",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct MemeSecurityAudit {
    pub provider: String,
    pub is_honeypot: bool,
    pub mintable: bool,
    pub freezable: bool,
    pub buy_tax_pct: f64,
    pub sell_tax_pct: f64,
    pub risk_flags: Vec<String>,
    pub passed: bool,
}

impl Default for MemeSecurityAudit {
    fn default() -> Self {
        Self {
            provider: "未审计".into(),
            is_honeypot: false,
            mintable: false,
            freezable: false,
            buy_tax_pct: 0.0,
            sell_tax_pct: 0.0,
            risk_flags: Vec::new(),
            passed: false,
        }
    }
}

fn unavailable_audit(provider: &str, reason: &str) -> MemeSecurityAudit {
    MemeSecurityAudit {
        provider: provider.into(),
        is_honeypot: false,
        mintable: false,
        freezable: false,
        buy_tax_pct: 0.0,
        sell_tax_pct: 0.0,
        risk_flags: vec![reason.into()],
        passed: false,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct GoldenDogCandidate {
    pub chain: String,
    pub token_address: String,
    pub pair_address: String,
    pub symbol: String,
    pub name: String,
    pub price_usd: f64,
    pub liquidity_usd: f64,
    pub fdv_usd: f64,
    pub vol_h1_usd: f64,
    pub vol_h24_usd: f64,
    pub price_change_m5_pct: f64,
    pub price_change_h1_pct: f64,
    pub buys_m5: u32,
    pub sells_m5: u32,
    pub buys_h1: u32,
    pub sells_h1: u32,
    pub pair_age_hours: f64,
    pub score: u32,
    pub grade: String,
    pub reasons: Vec<String>,
    pub audit: MemeSecurityAudit,
    pub dex_url: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub scanned_at_ms: i64,
}

impl Default for GoldenDogCandidate {
    fn default() -> Self {
        Self {
            chain: "solana".into(),
            token_address: String::new(),
            pair_address: String::new(),
            symbol: String::new(),
            name: String::new(),
            price_usd: 0.0,
            liquidity_usd: 0.0,
            fdv_usd: 0.0,
            vol_h1_usd: 0.0,
            vol_h24_usd: 0.0,
            price_change_m5_pct: 0.0,
            price_change_h1_pct: 0.0,
            buys_m5: 0,
            sells_m5: 0,
            buys_h1: 0,
            sells_h1: 0,
            pair_age_hours: 0.0,
            score: 0,
            grade: "低分观望".into(),
            reasons: Vec::new(),
            audit: MemeSecurityAudit::default(),
            dex_url: String::new(),
            scanned_at_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct MemeSniperConfig {
    pub auto_scan_enabled: bool,
    pub auto_paper_snipe: bool,
    pub chain: OnchainChain,
    pub min_liquidity_usd: f64,
    pub min_fdv_usd: f64,
    pub max_fdv_usd: f64,
    pub min_score: u32,
    pub budget_per_snipe_usdt: f64,
    pub double_take_half: bool,
    pub stop_loss_pct: f64,
    pub max_open_dogs: u32,
    pub initial_capital_usdt: f64,
}

impl Default for MemeSniperConfig {
    fn default() -> Self {
        Self {
            auto_scan_enabled: false,
            auto_paper_snipe: false,
            chain: OnchainChain::All,
            min_liquidity_usd: 15_000.0,
            min_fdv_usd: 30_000.0,
            max_fdv_usd: 15_000_000.0,
            min_score: 65,
            budget_per_snipe_usdt: 50.0,
            double_take_half: true,
            stop_loss_pct: 35.0,
            max_open_dogs: 5,
            initial_capital_usdt: 500.0,
        }
    }
}

impl MemeSniperConfig {
    pub fn sanitize(mut self) -> Self {
        self.min_liquidity_usd = if self.min_liquidity_usd.is_finite() {
            self.min_liquidity_usd.clamp(3_000.0, 5_000_000.0)
        } else {
            15_000.0
        };
        self.min_fdv_usd = if self.min_fdv_usd.is_finite() {
            self.min_fdv_usd.clamp(5_000.0, 500_000_000.0)
        } else {
            30_000.0
        };
        self.max_fdv_usd = if self.max_fdv_usd.is_finite() {
            self.max_fdv_usd.clamp(self.min_fdv_usd, 500_000_000.0)
        } else {
            15_000_000.0_f64.max(self.min_fdv_usd)
        };
        self.min_score = self.min_score.clamp(30, 95);
        self.budget_per_snipe_usdt = if self.budget_per_snipe_usdt.is_finite() {
            self.budget_per_snipe_usdt.clamp(5.0, 5_000.0)
        } else {
            50.0
        };
        self.stop_loss_pct = if self.stop_loss_pct.is_finite() {
            self.stop_loss_pct.clamp(10.0, 80.0)
        } else {
            35.0
        };
        self.max_open_dogs = self.max_open_dogs.clamp(1, 10);
        self.initial_capital_usdt = if self.initial_capital_usdt.is_finite() {
            self.initial_capital_usdt.clamp(20.0, 1_000_000.0)
        } else {
            500.0
        };
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct PaperMemePosition {
    pub id: String,
    pub chain: String,
    pub token_address: String,
    pub symbol: String,
    pub name: String,
    pub entry_price_usd: f64,
    pub current_price_usd: f64,
    pub qty: f64,
    pub cost_usdt: f64,
    pub realized_usdt: f64,
    pub doubled_principal_out: bool,
    #[serde(default)]
    pub quad_take_profit_done: bool,
    #[serde(default)]
    pub peak_price_usd: f64,
    pub stop_loss_price_usd: f64,
    #[serde(default)]
    pub buy_tax_pct: f64,
    #[serde(default)]
    pub sell_tax_pct: f64,
    pub unrealized_pnl_usdt: f64,
    pub unrealized_pnl_pct: f64,
    pub dex_url: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub opened_at_ms: i64,
}

impl Default for PaperMemePosition {
    fn default() -> Self {
        Self {
            id: String::new(),
            chain: String::new(),
            token_address: String::new(),
            symbol: String::new(),
            name: String::new(),
            entry_price_usd: 0.0,
            current_price_usd: 0.0,
            qty: 0.0,
            cost_usdt: 0.0,
            realized_usdt: 0.0,
            doubled_principal_out: false,
            quad_take_profit_done: false,
            peak_price_usd: 0.0,
            stop_loss_price_usd: 0.0,
            buy_tax_pct: 0.0,
            sell_tax_pct: 0.0,
            unrealized_pnl_usdt: 0.0,
            unrealized_pnl_pct: 0.0,
            dex_url: String::new(),
            opened_at_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ClosedMemeTrade {
    pub id: String,
    pub chain: String,
    pub symbol: String,
    pub entry_price_usd: f64,
    pub exit_price_usd: f64,
    pub cost_usdt: f64,
    pub pnl_usdt: f64,
    pub pnl_pct: f64,
    pub close_reason: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub opened_at_ms: i64,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub closed_at_ms: i64,
}

impl Default for ClosedMemeTrade {
    fn default() -> Self {
        Self {
            id: String::new(),
            chain: String::new(),
            symbol: String::new(),
            entry_price_usd: 0.0,
            exit_price_usd: 0.0,
            cost_usdt: 0.0,
            pnl_usdt: 0.0,
            pnl_pct: 0.0,
            close_reason: String::new(),
            opened_at_ms: 0,
            closed_at_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[serde(default)]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct MemeSniperPortfolio {
    pub initial_capital_usdt: f64,
    pub cash_usdt: f64,
    pub equity_usdt: f64,
    pub realized_pnl_usdt: f64,
    pub open_positions: Vec<PaperMemePosition>,
    pub closed_trades: Vec<ClosedMemeTrade>,
}

impl Default for MemeSniperPortfolio {
    fn default() -> Self {
        Self::new(500.0)
    }
}

impl MemeSniperPortfolio {
    pub fn new(initial_capital_usdt: f64) -> Self {
        let cap = if initial_capital_usdt.is_finite() {
            initial_capital_usdt.clamp(20.0, 1_000_000.0)
        } else {
            500.0
        };
        Self {
            initial_capital_usdt: cap,
            cash_usdt: cap,
            equity_usdt: cap,
            realized_pnl_usdt: 0.0,
            open_positions: Vec::new(),
            closed_trades: Vec::new(),
        }
    }

    /// Returns false if persisted meme portfolio state contains corrupted/out-of-bounds floats.
    pub fn is_sane(&self) -> bool {
        let cap_limit = 100_000_000.0;
        let scalars_ok = self.initial_capital_usdt.is_finite()
            && self.initial_capital_usdt >= 20.0
            && self.initial_capital_usdt <= 1_000_000.0
            && self.cash_usdt.is_finite()
            && self.cash_usdt >= 0.0
            && self.cash_usdt <= cap_limit
            && self.equity_usdt.is_finite()
            && self.equity_usdt >= 0.0
            && self.equity_usdt <= cap_limit
            && self.realized_pnl_usdt.is_finite();
        let positions_ok = self.open_positions.iter().all(|p| {
            p.qty.is_finite()
                && p.qty > 0.0
                && p.entry_price_usd.is_finite()
                && p.entry_price_usd > 0.0
                && p.current_price_usd.is_finite()
                && p.current_price_usd > 0.0
                && p.cost_usdt.is_finite()
                && p.cost_usdt >= 0.0
                && p.realized_usdt.is_finite()
                && p.realized_usdt >= 0.0
                && p.stop_loss_price_usd.is_finite()
                && p.stop_loss_price_usd >= 0.0
                && p.buy_tax_pct.is_finite()
                && p.buy_tax_pct >= 0.0
                && p.sell_tax_pct.is_finite()
                && p.sell_tax_pct >= 0.0
                && p.unrealized_pnl_usdt.is_finite()
                && p.unrealized_pnl_pct.is_finite()
        });
        let closed_ok = self.closed_trades.iter().all(|t| {
            t.entry_price_usd.is_finite()
                && t.entry_price_usd >= 0.0
                && t.exit_price_usd.is_finite()
                && t.exit_price_usd >= 0.0
                && t.cost_usdt.is_finite()
                && t.cost_usdt >= 0.0
                && t.pnl_usdt.is_finite()
                && t.pnl_pct.is_finite()
        });
        scalars_ok && positions_ok && closed_ok
    }

    /// Sanitizes persisted `dex_url` fields on loaded positions against `ALLOWED_EXTERNAL_DOMAINS`.
    pub fn sanitize_persisted_urls(&mut self) {
        for pos in &mut self.open_positions {
            pos.dex_url = bcm_core::sanitize_allowed_external_url(&pos.dex_url);
        }
    }

    pub fn recompute_equity(&mut self) {
        let mut total_pos_val = 0.0;
        for p in &mut self.open_positions {
            let sell_tax = if p.sell_tax_pct.is_finite() {
                p.sell_tax_pct.clamp(0.0, 99.0)
            } else {
                0.0
            };
            let sell_factor = (1.0 - sell_tax / 100.0).max(0.0);
            let raw_val = if p.qty.is_finite() && p.current_price_usd.is_finite() {
                p.qty * p.current_price_usd * sell_factor
            } else {
                0.0
            };
            let val = if raw_val.is_finite() {
                raw_val.max(0.0)
            } else {
                0.0
            };
            let realized = if p.realized_usdt.is_finite() {
                p.realized_usdt
            } else {
                0.0
            };
            let cost = if p.cost_usdt.is_finite() {
                p.cost_usdt
            } else {
                0.0
            };
            let upnl = val + realized - cost;
            p.unrealized_pnl_usdt = if upnl.is_finite() { upnl } else { 0.0 };
            let upnl_pct = if cost > 0.0 {
                (p.unrealized_pnl_usdt / cost) * 100.0
            } else {
                0.0
            };
            p.unrealized_pnl_pct = if upnl_pct.is_finite() { upnl_pct } else { 0.0 };
            if total_pos_val + val < f64::MAX {
                total_pos_val += val;
            }
        }
        let cash = if self.cash_usdt.is_finite() {
            self.cash_usdt.max(0.0)
        } else {
            0.0
        };
        let eq = cash + total_pos_val;
        self.equity_usdt = if eq.is_finite() { eq.max(0.0) } else { cash };
    }

    pub fn snipe_buy(
        &mut self,
        candidate: &GoldenDogCandidate,
        cfg: &MemeSniperConfig,
        now_ms: i64,
    ) -> Result<PaperMemePosition, String> {
        let clean = cfg.clone().sanitize();
        if !candidate.audit.passed {
            return Err(format!(
                "{} 未通过链上安全审计，严禁模拟冲狗",
                candidate.symbol
            ));
        }
        if !candidate.price_usd.is_finite() || candidate.price_usd <= 0.0 {
            return Err("代币价格无效，无法开仓".into());
        }
        if self.open_positions.len() >= clean.max_open_dogs as usize {
            return Err(format!("已达最大同时持仓上限 ({} 只)", clean.max_open_dogs));
        }
        let target_key = chain_address_key(&candidate.chain, &candidate.token_address);
        if candidate.token_address.trim().is_empty() {
            return Err("合约地址为空".into());
        }
        if self
            .open_positions
            .iter()
            .any(|p| chain_address_key(&p.chain, &p.token_address) == target_key)
        {
            return Err(format!("{} 已在持仓中，跳过重复冲狗", candidate.symbol));
        }

        let spend = clean.budget_per_snipe_usdt;
        let total_debit = spend + PAPER_SWAP_GAS_USDT;
        if self.cash_usdt < total_debit {
            return Err(format!(
                "模拟可用资金不足 ({:.2}U < {:.2}U)",
                self.cash_usdt, total_debit
            ));
        }

        let buy_tax = if candidate.audit.buy_tax_pct.is_finite() {
            candidate.audit.buy_tax_pct.clamp(0.0, 99.0)
        } else {
            0.0
        };
        let sell_tax = if candidate.audit.sell_tax_pct.is_finite() {
            candidate.audit.sell_tax_pct.clamp(0.0, 99.0)
        } else {
            0.0
        };
        let fill_price = candidate.price_usd * (1.0 + PAPER_SWAP_SLIPPAGE);
        let net_spend = spend * (1.0 - buy_tax / 100.0);
        let qty = net_spend / fill_price;
        if !qty.is_finite() || qty <= 0.0 {
            return Err("计算买入代币数量无效".into());
        }

        self.cash_usdt -= total_debit;
        let sl_price = fill_price * (1.0 - clean.stop_loss_pct / 100.0);
        let pos = PaperMemePosition {
            id: format!("meme-{}-{}", now_ms, self.open_positions.len() + 1),
            chain: candidate.chain.trim().to_ascii_lowercase(),
            token_address: candidate.token_address.trim().to_string(),
            symbol: candidate.symbol.clone(),
            name: candidate.name.clone(),
            entry_price_usd: fill_price,
            current_price_usd: candidate.price_usd,
            qty,
            cost_usdt: total_debit,
            realized_usdt: 0.0,
            doubled_principal_out: false,
            quad_take_profit_done: false,
            peak_price_usd: fill_price.max(candidate.price_usd),
            stop_loss_price_usd: sl_price.max(0.0),
            buy_tax_pct: buy_tax,
            sell_tax_pct: sell_tax,
            unrealized_pnl_usdt: 0.0,
            unrealized_pnl_pct: 0.0,
            dex_url: bcm_core::sanitize_allowed_external_url(&candidate.dex_url),
            opened_at_ms: now_ms,
        };
        self.open_positions.push(pos.clone());
        self.recompute_equity();
        Ok(pos)
    }

    pub fn mark_to_market(
        &mut self,
        price_map: &HashMap<String, f64>,
        cfg: &MemeSniperConfig,
        now_ms: i64,
    ) -> Vec<String> {
        let clean = cfg.clone().sanitize();
        let mut events = Vec::new();
        let prev = std::mem::take(&mut self.open_positions);
        for mut pos in prev {
            let key = chain_address_key(&pos.chain, &pos.token_address);
            let px = price_map
                .get(&key)
                .copied()
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(pos.current_price_usd);
            pos.current_price_usd = px;
            if px.is_finite() && px > 0.0 {
                let prev_peak = if pos.peak_price_usd.is_finite() && pos.peak_price_usd > 0.0 {
                    pos.peak_price_usd
                } else {
                    pos.entry_price_usd
                };
                pos.peak_price_usd = prev_peak.max(px);
            }

            let buy_tax = if pos.buy_tax_pct.is_finite() {
                pos.buy_tax_pct.clamp(0.0, 99.0)
            } else {
                0.0
            };
            let sell_tax = if pos.sell_tax_pct.is_finite() {
                pos.sell_tax_pct.clamp(0.0, 99.0)
            } else {
                0.0
            };
            let buy_factor = (1.0 - buy_tax / 100.0).max(0.01);
            let sell_factor = (1.0 - sell_tax / 100.0).max(0.0);
            let tax_adj_entry = pos.entry_price_usd / (buy_factor * sell_factor).max(0.01);

            // 1. 翻倍自动出本：税后净值 >= 2.0x 入场成本，卖出一半筹码收回本金，止损抬升至 1.05x 税后保本位
            if clean.double_take_half
                && !pos.doubled_principal_out
                && px >= tax_adj_entry * 2.0
            {
                let sell_qty = pos.qty * 0.5;
                let net_proceeds = (sell_qty * px * (1.0 - PAPER_SWAP_SLIPPAGE) * sell_factor
                    - PAPER_SWAP_GAS_USDT)
                    .max(0.0);
                pos.qty -= sell_qty;
                pos.realized_usdt += net_proceeds;
                self.cash_usdt += net_proceeds;
                pos.doubled_principal_out = true;
                pos.stop_loss_price_usd = pos.stop_loss_price_usd.max(tax_adj_entry * 1.05);
                events.push(format!(
                    "{} 翻倍出本！已自动卖出 50% 收回 {:.2}U，剩余零成本仓位止损上移至保本位",
                    pos.symbol, net_proceeds
                ));
            }

            // 1.5 4x 阶梯止盈：翻倍出本后若继续拉升至 >= 4.0x，再卖出剩余仓位的 50%（原始仓位的 25%）落袋
            if clean.double_take_half
                && pos.doubled_principal_out
                && !pos.quad_take_profit_done
                && px >= tax_adj_entry * 4.0
            {
                let sell_qty = pos.qty * 0.5;
                let net_proceeds = (sell_qty * px * (1.0 - PAPER_SWAP_SLIPPAGE) * sell_factor
                    - PAPER_SWAP_GAS_USDT)
                    .max(0.0);
                pos.qty -= sell_qty;
                pos.realized_usdt += net_proceeds;
                self.cash_usdt += net_proceeds;
                pos.quad_take_profit_done = true;
                pos.stop_loss_price_usd = pos.stop_loss_price_usd.max(tax_adj_entry * 2.0);
                events.push(format!(
                    "{} 4倍阶梯止盈！再锁定 25% 仓位收回 {:.2}U，剩余利润仓开启峰值移动止损",
                    pos.symbol, net_proceeds
                ));
            }

            // 1.8 峰值回撤 30% 移动止损：翻倍出本且最高价 >= 2.5x 后，止损随最高价动态抬升至 0.70 * peak
            if pos.doubled_principal_out
                && pos.peak_price_usd.is_finite()
                && pos.peak_price_usd >= tax_adj_entry * 2.5
            {
                let trail_stop = pos.peak_price_usd * 0.70;
                if trail_stop.is_finite() && trail_stop > pos.stop_loss_price_usd {
                    pos.stop_loss_price_usd = trail_stop;
                }
            }

            // 2. 硬止损触发：跌破止损价或出现非有限数值时无条件安全清仓（扣减卖出税与滑点/Gas）
            let stop_unhealthy = !pos.stop_loss_price_usd.is_finite()
                || !px.is_finite()
                || px <= 0.0
                || !pos.qty.is_finite()
                || !pos.entry_price_usd.is_finite();
            if stop_unhealthy || px <= pos.stop_loss_price_usd {
                let safe_px = if px.is_finite() && px > 0.0 { px } else { 0.0 };
                let safe_qty = if pos.qty.is_finite() && pos.qty > 0.0 {
                    pos.qty
                } else {
                    0.0
                };
                let gross = safe_qty * safe_px * (1.0 - PAPER_SWAP_SLIPPAGE) * sell_factor;
                let net_proceeds = if gross.is_finite() {
                    (gross - PAPER_SWAP_GAS_USDT).max(0.0)
                } else {
                    0.0
                };
                self.cash_usdt += net_proceeds;
                let realized_prev = if pos.realized_usdt.is_finite() {
                    pos.realized_usdt
                } else {
                    0.0
                };
                let cost = if pos.cost_usdt.is_finite() {
                    pos.cost_usdt
                } else {
                    0.0
                };
                let total_out = realized_prev + net_proceeds;
                let raw_pnl = total_out - cost;
                let pnl = if raw_pnl.is_finite() { raw_pnl } else { 0.0 };
                let raw_pnl_pct = if cost > 0.0 { (pnl / cost) * 100.0 } else { 0.0 };
                let pnl_pct = if raw_pnl_pct.is_finite() {
                    raw_pnl_pct
                } else {
                    0.0
                };
                self.realized_pnl_usdt += pnl;
                let reason = if stop_unhealthy {
                    "异常数值保护性平仓"
                } else if pos.doubled_principal_out {
                    "翻倍出本后移动保本离场"
                } else {
                    "触发硬止损无条件出局"
                };
                self.push_closed_trade(ClosedMemeTrade {
                    id: pos.id.clone(),
                    chain: pos.chain.clone(),
                    symbol: pos.symbol.clone(),
                    entry_price_usd: if pos.entry_price_usd.is_finite() {
                        pos.entry_price_usd
                    } else {
                        0.0
                    },
                    exit_price_usd: safe_px,
                    cost_usdt: cost,
                    pnl_usdt: pnl,
                    pnl_pct,
                    close_reason: reason.into(),
                    opened_at_ms: pos.opened_at_ms,
                    closed_at_ms: now_ms,
                });
                events.push(format!(
                    "{} {reason}，净盈亏 {:+.2}U ({:+.1}%)",
                    pos.symbol, pnl, pnl_pct
                ));
                continue;
            }

            self.open_positions.push(pos);
        }
        self.recompute_equity();
        events
    }

    pub fn close_position(&mut self, position_id: &str, now_ms: i64) -> Result<ClosedMemeTrade, String> {
        let Some(idx) = self.open_positions.iter().position(|p| p.id == position_id) else {
            return Err("未找到对应的模拟持仓".into());
        };
        let pos = self.open_positions.remove(idx);
        let px = if pos.current_price_usd.is_finite() && pos.current_price_usd > 0.0 {
            pos.current_price_usd
        } else {
            0.0
        };
        let sell_tax = if pos.sell_tax_pct.is_finite() {
            pos.sell_tax_pct.clamp(0.0, 99.0)
        } else {
            0.0
        };
        let sell_factor = (1.0 - sell_tax / 100.0).max(0.0);
        let qty = if pos.qty.is_finite() && pos.qty > 0.0 {
            pos.qty
        } else {
            0.0
        };
        let gross = qty * px * (1.0 - PAPER_SWAP_SLIPPAGE) * sell_factor;
        let net_proceeds = if gross.is_finite() {
            (gross - PAPER_SWAP_GAS_USDT).max(0.0)
        } else {
            0.0
        };
        self.cash_usdt += net_proceeds;
        let realized_prev = if pos.realized_usdt.is_finite() {
            pos.realized_usdt
        } else {
            0.0
        };
        let cost = if pos.cost_usdt.is_finite() {
            pos.cost_usdt
        } else {
            0.0
        };
        let total_out = realized_prev + net_proceeds;
        let raw_pnl = total_out - cost;
        let pnl = if raw_pnl.is_finite() { raw_pnl } else { 0.0 };
        let raw_pnl_pct = if cost > 0.0 { (pnl / cost) * 100.0 } else { 0.0 };
        let pnl_pct = if raw_pnl_pct.is_finite() {
            raw_pnl_pct
        } else {
            0.0
        };
        self.realized_pnl_usdt += pnl;
        let trade = ClosedMemeTrade {
            id: pos.id,
            chain: pos.chain,
            symbol: pos.symbol,
            entry_price_usd: if pos.entry_price_usd.is_finite() {
                pos.entry_price_usd
            } else {
                0.0
            },
            exit_price_usd: px,
            cost_usdt: cost,
            pnl_usdt: pnl,
            pnl_pct,
            close_reason: "手动卖出落袋".into(),
            opened_at_ms: pos.opened_at_ms,
            closed_at_ms: now_ms,
        };
        self.push_closed_trade(trade.clone());
        self.recompute_equity();
        Ok(trade)
    }

    fn push_closed_trade(&mut self, trade: ClosedMemeTrade) {
        self.closed_trades.insert(0, trade);
        if self.closed_trades.len() > MAX_CLOSED_MEME_TRADES {
            self.closed_trades.truncate(MAX_CLOSED_MEME_TRADES);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn score_golden_dog(
    liquidity_usd: f64,
    fdv_usd: f64,
    vol_h1_usd: f64,
    buys_m5: u32,
    sells_m5: u32,
    buys_h1: u32,
    sells_h1: u32,
    price_change_h1_pct: f64,
    pair_age_hours: f64,
    audit: &mut MemeSecurityAudit,
) -> (u32, String, Vec<String>) {
    let mut flags = audit.risk_flags.clone();
    let mut hard_fail = audit.is_honeypot || !audit.passed;
    if !audit.passed && flags.is_empty() {
        flags.push("未通过安全审计或审计服务不可用，禁止冲狗".into());
    }
    if audit.buy_tax_pct > 10.0 || audit.sell_tax_pct > 10.0 {
        hard_fail = true;
        flags.push(format!(
            "高税率预警 (买{:.1}%/卖{:.1}%)",
            audit.buy_tax_pct, audit.sell_tax_pct
        ));
    }
    if buys_h1 >= 15 && sells_h1 == 0 {
        hard_fail = true;
        flags.push("1小时仅买无卖，疑似貔貅锁死".into());
    }
    if liquidity_usd < 3_000.0 {
        hard_fail = true;
        flags.push(format!("底池过浅 (${liquidity_usd:.0} < $3k)"));
    }
    if audit.mintable {
        flags.push("合约存在增发权限".into());
    }
    if audit.freezable {
        flags.push("存在冻结权限".into());
    }
    flags.dedup();
    audit.risk_flags = flags;
    audit.passed = !hard_fail;

    if hard_fail {
        let mut reasons = audit.risk_flags.clone();
        if reasons.is_empty() {
            reasons.push("触发安全红线，禁止模拟冲狗".into());
        }
        return (15, "高危避坑".into(), reasons);
    }

    let mut score: i32 = 25;
    let mut reasons = Vec::new();

    if (15_000.0..=500_000.0).contains(&liquidity_usd) {
        score += 18;
        reasons.push(format!("底池扎实 (${:.1}k)", liquidity_usd / 1_000.0));
    } else if liquidity_usd > 500_000.0 {
        score += 14;
        reasons.push(format!("大池承接 (${:.1}k)", liquidity_usd / 1_000.0));
    } else {
        score += 6;
    }

    if (40_000.0..=2_500_000.0).contains(&fdv_usd) {
        score += 16;
        reasons.push(format!("早期黄金市值 (${:.0}k)", fdv_usd / 1_000.0));
    } else if fdv_usd > 2_500_000.0 && fdv_usd <= 15_000_000.0 {
        score += 9;
        reasons.push("中盘接力市值".into());
    }

    let liq_turn = vol_h1_usd / liquidity_usd.max(1.0);
    if liq_turn >= 1.5 {
        score += 18;
        reasons.push(format!("1h高换手 ({liq_turn:.1}x池)"));
    } else if liq_turn >= 0.5 {
        score += 10;
        reasons.push(format!("活跃换手 ({liq_turn:.1}x池)"));
    }

    let flow_5m = i64::from(buys_m5) - i64::from(sells_m5);
    if buys_m5 >= 8 && buys_m5 > sells_m5 && sells_h1 > 0 {
        score += 14;
        reasons.push(format!("5m净买+{flow_5m}笔 ({buys_m5}买/{sells_m5}卖)"));
    } else if buys_h1 > sells_h1 && buys_h1 >= 20 {
        score += 8;
        reasons.push("1h买盘占优".into());
    }

    if (5.0..=250.0).contains(&price_change_h1_pct) {
        score += 10;
        reasons.push(format!("1h健康脉冲 (+{price_change_h1_pct:.0}%)"));
    } else if price_change_h1_pct > 500.0 {
        score -= 8;
        reasons.push("短线拉幅过大防追高".into());
    }

    if (0.25..=72.0).contains(&pair_age_hours) {
        score += 6;
    }

    if fdv_usd > 0.0 && liquidity_usd > 0.0 {
        let liq_fdv_ratio = liquidity_usd / fdv_usd;
        if liq_fdv_ratio < 0.015 {
            score -= 12;
            reasons.push("池子/市值比过低(<1.5%)防高控盘".into());
        } else if liq_fdv_ratio >= 0.06 {
            score += 5;
            reasons.push("池深健康(≥6%市值)".into());
        }
    }

    if sells_m5 >= 10 && sells_m5 >= buys_m5.saturating_mul(2) {
        score -= 12;
        reasons.push(format!("5m集中砸盘 ({buys_m5}买/{sells_m5}卖)"));
    }

    if audit.mintable {
        score -= 10;
    }
    if audit.freezable {
        score -= 12;
    }

    let final_score = score.clamp(0, 100) as u32;
    let grade = if final_score >= 80 {
        "金狗 S"
    } else if final_score >= 65 {
        "潜力 A"
    } else if final_score >= 45 {
        "观察 B"
    } else {
        "低分观望"
    }
    .to_string();

    if reasons.is_empty() {
        reasons.push("常规链上热榜标的".into());
    }
    (final_score, grade, reasons)
}

fn json_num_or_str(v: Option<&Value>) -> Option<f64> {
    let val = v?;
    if let Some(n) = val.as_f64() {
        return n.is_finite().then_some(n);
    }
    if let Some(s) = val.as_str() {
        return s.trim().parse::<f64>().ok().filter(|n| n.is_finite());
    }
    None
}

fn push_unique_flag(flags: &mut Vec<String>, msg: impl Into<String>) {
    let s = msg.into();
    if !flags.contains(&s) {
        flags.push(s);
    }
}

fn parse_goplus_bool(v: &Value) -> Option<bool> {
    if let Some(b) = v.as_bool() {
        return Some(b);
    }
    if let Some(s) = v.as_str() {
        return match s.trim().to_ascii_lowercase().as_str() {
            "1" | "true" => Some(true),
            "0" | "false" => Some(false),
            _ => None,
        };
    }
    if let Some(n) = v.as_i64() {
        return match n {
            1 => Some(true),
            0 => Some(false),
            _ => None,
        };
    }
    if let Some(n) = v.as_f64().filter(|n| n.is_finite() && n.fract() == 0.0) {
        if n == 1.0 {
            return Some(true);
        }
        if n == 0.0 {
            return Some(false);
        }
    }
    None
}

fn is_evm_burn_address(addr: &str) -> bool {
    let norm = addr.trim().to_ascii_lowercase();
    matches!(
        norm.as_str(),
        "0x0000000000000000000000000000000000000000"
            | "0x000000000000000000000000000000000000dead"
            | "0x0000000000000000000000000000000000000001"
    )
}

fn is_active_sol_authority(opt: Option<&str>) -> bool {
    opt.map(str::trim)
        .is_some_and(|s| !s.is_empty() && s != "11111111111111111111111111111111")
}

/// Validates that a DexScreener pair matches the requested chain, has `baseToken` in `chunk_set`,
/// and carries a valid positive `priceUsd` before entering pool selection.
fn extract_valid_dex_pair(
    pair: &Value,
    ch: &str,
    chunk_set: &HashSet<String>,
) -> Option<(String, f64, f64)> {
    let pair_chain = pair
        .get("chainId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if pair_chain != ch {
        return None;
    }
    let token_addr = pair
        .get("baseToken")
        .and_then(|b| b.get("address"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if !is_valid_token_address_for_chain(ch, token_addr) {
        return None;
    }
    let norm = normalize_chain_address(ch, token_addr);
    if !chunk_set.contains(&norm) {
        return None;
    }
    let price = value_f64(pair, &["priceUsd"]);
    let liq = value_f64(pair, &["liquidity", "usd"]);
    if !price.is_finite() || price <= 0.0 || !liq.is_finite() {
        return None;
    }
    Some((norm, price, liq))
}

fn value_f64(v: &Value, path: &[&str]) -> f64 {
    let mut cur = v;
    for key in path {
        let Some(next) = cur.get(*key) else {
            return 0.0;
        };
        cur = next;
    }
    if let Some(n) = cur.as_f64() {
        if n.is_finite() { n } else { 0.0 }
    } else if let Some(s) = cur.as_str() {
        s.trim().parse::<f64>().ok().filter(|n| n.is_finite()).unwrap_or(0.0)
    } else {
        0.0
    }
}

fn value_u32(v: &Value, path: &[&str]) -> u32 {
    let mut cur = v;
    for key in path {
        let Some(next) = cur.get(*key) else {
            return 0;
        };
        cur = next;
    }
    cur.as_u64()
        .map(|n| n.min(u32::MAX as u64) as u32)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Default)]
pub struct MtmPriceFetchResult {
    pub prices: HashMap<String, f64>,
    pub missing_keys: Vec<String>,
    pub rate_limited_retry_secs: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct OnchainScanOutcome {
    pub result: Result<Vec<GoldenDogCandidate>, String>,
    pub rate_limited_retry_secs: Option<u64>,
}

fn parse_retry_after_secs(resp: &reqwest::Response) -> u64 {
    resp.headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(60)
        .clamp(15, 180)
}

pub async fn scan_golden_dogs(
    chain: OnchainChain,
    cfg: &MemeSniperConfig,
    now_ms: i64,
) -> Result<Vec<GoldenDogCandidate>, String> {
    scan_golden_dogs_with_proxy(chain, cfg, now_ms, &ProxyMode::DirectFirstAuto).await
}

pub async fn scan_golden_dogs_with_proxy(
    chain: OnchainChain,
    cfg: &MemeSniperConfig,
    now_ms: i64,
    proxy_mode: &ProxyMode,
) -> Result<Vec<GoldenDogCandidate>, String> {
    scan_golden_dogs_with_base_urls_and_proxy(
        chain,
        cfg,
        now_ms,
        DEFAULT_DEXSCREENER_BASE,
        DEFAULT_RUGCHECK_BASE,
        DEFAULT_GOPLUS_BASE,
        proxy_mode,
    )
    .await
}

pub async fn scan_golden_dogs_with_report_proxy(
    chain: OnchainChain,
    cfg: &MemeSniperConfig,
    now_ms: i64,
    proxy_mode: &ProxyMode,
) -> OnchainScanOutcome {
    scan_golden_dogs_with_report_and_proxy(
        chain,
        cfg,
        now_ms,
        DEFAULT_DEXSCREENER_BASE,
        DEFAULT_RUGCHECK_BASE,
        DEFAULT_GOPLUS_BASE,
        proxy_mode,
    )
    .await
}

pub async fn scan_golden_dogs_with_base_urls(
    chain: OnchainChain,
    cfg: &MemeSniperConfig,
    now_ms: i64,
    dex_base: &str,
    rugcheck_base: &str,
    goplus_base: &str,
) -> Result<Vec<GoldenDogCandidate>, String> {
    scan_golden_dogs_with_base_urls_and_proxy(
        chain,
        cfg,
        now_ms,
        dex_base,
        rugcheck_base,
        goplus_base,
        &ProxyMode::DirectFirstAuto,
    )
    .await
}

pub async fn scan_golden_dogs_with_base_urls_and_proxy(
    chain: OnchainChain,
    cfg: &MemeSniperConfig,
    now_ms: i64,
    dex_base: &str,
    rugcheck_base: &str,
    goplus_base: &str,
    proxy_mode: &ProxyMode,
) -> Result<Vec<GoldenDogCandidate>, String> {
    scan_golden_dogs_with_report_and_proxy(
        chain,
        cfg,
        now_ms,
        dex_base,
        rugcheck_base,
        goplus_base,
        proxy_mode,
    )
    .await
    .result
}

pub async fn scan_golden_dogs_with_report_and_proxy(
    chain: OnchainChain,
    cfg: &MemeSniperConfig,
    now_ms: i64,
    dex_base: &str,
    rugcheck_base: &str,
    goplus_base: &str,
    proxy_mode: &ProxyMode,
) -> OnchainScanOutcome {
    let dex_base = dex_base.trim_end_matches('/');
    let rugcheck_base = rugcheck_base.trim_end_matches('/');
    let goplus_base = goplus_base.trim_end_matches('/');
    let clean = cfg.clone().sanitize();
    let clients = match ONCHAIN_SCAN_HTTP_POOL
        .get_or_build_async(
            proxy_mode,
            Duration::from_secs(8),
            Some(bcm_binance::CLIENT_USER_AGENT),
        )
        .await
    {
        Ok(c) => std::sync::Arc::new(c),
        Err(_) => {
            return OnchainScanOutcome {
                result: Err("链上扫链 HTTP 客户端初始化失败，请检查代理配置".to_string()),
                rate_limited_retry_secs: None,
            };
        }
    };

    let boosts_url = format!("{dex_base}/token-boosts/latest/v1");
    let profiles_url = format!("{dex_base}/token-profiles/latest/v1");
    let (boost_res, prof_res) = tokio::join!(
        clients.send_request_with_fallback(&boosts_url, |c| c.get(&boosts_url)),
        clients.send_request_with_fallback(&profiles_url, |c| c.get(&profiles_url))
    );

    let mut by_chain: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut seen_chain_addrs: HashSet<(String, String)> = HashSet::new();
    let mut any_feed_ok = false;
    let mut rate_limited_retry_secs: Option<u64> = None;

    for resp in [boost_res, prof_res].into_iter().flatten() {
        if resp.status().as_u16() == 429 {
            let secs = parse_retry_after_secs(&resp);
            rate_limited_retry_secs = Some(rate_limited_retry_secs.unwrap_or(0).max(secs));
            continue;
        }
        if resp.status().is_success() {
            if let Ok(arr) = bcm_binance::read_response_json_limited::<Vec<Value>>(
                resp,
                bcm_binance::MAX_ONCHAIN_RESPONSE_BYTES,
            )
            .await
            {
                any_feed_ok = true;
                for item in arr {
                    let ch = item
                        .get("chainId")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_ascii_lowercase();
                    let addr = item
                        .get("tokenAddress")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if chain.matches_chain_id(&ch) && is_valid_token_address_for_chain(&ch, &addr) {
                        let norm = normalize_chain_address(&ch, &addr);
                        if seen_chain_addrs.insert((ch.clone(), norm.clone())) {
                            by_chain.entry(ch).or_default().push(norm);
                        }
                    }
                }
            }
        }
    }

    if !any_feed_ok {
        let msg = match rate_limited_retry_secs {
            Some(secs) => format!("DexScreener 链上热榜触发限流 (HTTP 429)，退避 {secs}s"),
            None => "DexScreener 链上热榜拉取失败（网络超时或接口限流）".into(),
        };
        return OnchainScanOutcome {
            result: Err(msg),
            rate_limited_retry_secs,
        };
    }

    // Deduplicate highest-liquidity pair per (chain, token_address)
    let had_addresses = !by_chain.is_empty();
    let mut any_tokens_ok = false;
    let mut best_pairs: HashMap<(String, String), Value> = HashMap::new();
    'chain_loop: for (ch, addrs) in by_chain {
        let addr_vec: Vec<String> = addrs.into_iter().take(50).collect();
        for chunk in addr_vec.chunks(25) {
            let chunk_set: HashSet<String> = chunk.iter().cloned().collect();
            let joined = chunk.join(",");
            let url = format!("{dex_base}/tokens/v1/{ch}/{joined}");
            let Ok(resp) = clients
                .send_request_with_fallback(&url, |c| c.get(&url))
                .await
            else {
                continue;
            };
            if resp.status().as_u16() == 429 {
                let secs = parse_retry_after_secs(&resp);
                rate_limited_retry_secs = Some(rate_limited_retry_secs.unwrap_or(0).max(secs));
                break 'chain_loop;
            }
            if !resp.status().is_success() {
                continue;
            }
            let Ok(pairs) = bcm_binance::read_response_json_limited::<Vec<Value>>(
                resp,
                bcm_binance::MAX_ONCHAIN_RESPONSE_BYTES,
            )
            .await
            else {
                continue;
            };
            any_tokens_ok = true;
            for pair in pairs {
                let Some((norm_addr, _price, liq)) = extract_valid_dex_pair(&pair, &ch, &chunk_set) else {
                    continue;
                };
                let key = (ch.clone(), norm_addr);
                let replace = best_pairs
                    .get(&key)
                    .map(|existing| liq > value_f64(existing, &["liquidity", "usd"]))
                    .unwrap_or(true);
                if replace {
                    best_pairs.insert(key, pair);
                }
            }
        }
    }

    if had_addresses && !any_tokens_ok {
        let msg = match rate_limited_retry_secs {
            Some(secs) => format!("DexScreener 代币详情接口触发限流 (HTTP 429)，退避 {secs}s"),
            None => "DexScreener 代币详情接口请求失败（网络超时或接口限流）".into(),
        };
        return OnchainScanOutcome {
            result: Err(msg),
            rate_limited_retry_secs,
        };
    }

    // Pre-filter strictly against configured liquidity/FDV thresholds and distribute quotas across chains
    let mut by_chain_pairs: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for ((ch, _), p) in best_pairs {
        let price = value_f64(&p, &["priceUsd"]);
        let liq = value_f64(&p, &["liquidity", "usd"]);
        let fdv = value_f64(&p, &["fdv"]);
        let fdv_ok = fdv >= clean.min_fdv_usd && fdv <= clean.max_fdv_usd;
        if price > 0.0 && liq >= clean.min_liquidity_usd && fdv_ok {
            by_chain_pairs.entry(ch).or_default().push(p);
        }
    }
    let mut pre_pairs: Vec<(String, Value)> = Vec::new();
    let per_chain_cap = |ch: &str| -> usize {
        if chain == OnchainChain::All {
            match ch {
                "solana" => 8,
                "bsc" => 6,
                "base" => 6,
                _ => 4,
            }
        } else {
            10
        }
    };
    for (ch, mut list) in by_chain_pairs {
        list.sort_by(|a, b| {
            value_f64(b, &["volume", "h1"])
                .partial_cmp(&value_f64(a, &["volume", "h1"]))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| {
                    let a_addr = a.get("baseToken").and_then(|v| v.get("address")).and_then(|v| v.as_str()).unwrap_or("");
                    let b_addr = b.get("baseToken").and_then(|v| v.get("address")).and_then(|v| v.as_str()).unwrap_or("");
                    a_addr.cmp(b_addr)
                })
        });
        for p in list.into_iter().take(per_chain_cap(&ch)) {
            pre_pairs.push((ch.clone(), p));
        }
    }

    let audit_sem = std::sync::Arc::new(tokio::sync::Semaphore::new(5));
    let mut join_set = tokio::task::JoinSet::new();
    for (ch, pair) in pre_pairs {
        let base_token = pair.get("baseToken").unwrap_or(&Value::Null);
        let token_address = base_token
            .get("address")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if !is_valid_token_address_for_chain(&ch, &token_address) {
            continue;
        }
        let symbol = base_token
            .get("symbol")
            .and_then(|v| v.as_str())
            .unwrap_or("UNKNOWN")
            .trim()
            .to_string();
        let name = base_token
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or(&symbol)
            .trim()
            .to_string();
        let pair_address = pair
            .get("pairAddress")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();

        let price_usd = value_f64(&pair, &["priceUsd"]);
        let liquidity_usd = value_f64(&pair, &["liquidity", "usd"]);
        let fdv_usd = value_f64(&pair, &["fdv"]);
        let vol_h1_usd = value_f64(&pair, &["volume", "h1"]);
        let vol_h24_usd = value_f64(&pair, &["volume", "h24"]);
        let price_change_m5_pct = value_f64(&pair, &["priceChange", "m5"]);
        let price_change_h1_pct = value_f64(&pair, &["priceChange", "h1"]);
        let buys_m5 = value_u32(&pair, &["txns", "m5", "buys"]);
        let sells_m5 = value_u32(&pair, &["txns", "m5", "sells"]);
        let buys_h1 = value_u32(&pair, &["txns", "h1", "buys"]);
        let sells_h1 = value_u32(&pair, &["txns", "h1", "sells"]);
        let created_ms = pair
            .get("pairCreatedAt")
            .and_then(|v| v.as_i64())
            .unwrap_or(now_ms);
        let pair_age_hours = (now_ms.saturating_sub(created_ms).max(0) as f64) / 3_600_000.0;
        let dex_url = bcm_core::sanitize_allowed_external_url(
            pair.get("url").and_then(|v| v.as_str()).unwrap_or(""),
        );

        let clients_c = clients.clone();
        let rug_base = rugcheck_base.to_string();
        let gp_base = goplus_base.to_string();
        let audit_sem_c = audit_sem.clone();
        join_set.spawn(async move {
            let _permit = audit_sem_c.acquire_owned().await.ok();
            let mut audit = if ch == "solana" {
                fetch_rugcheck_audit(&clients_c, &rug_base, &token_address).await
            } else if ch == "bsc" || ch == "base" {
                let chain_num = if ch == "bsc" { "56" } else { "8453" };
                fetch_goplus_audit(&clients_c, &gp_base, chain_num, &token_address).await
            } else {
                unavailable_audit("未审计 (不支持链)", "不支持的链，禁止冲狗")
            };

            let (score, grade, reasons) = score_golden_dog(
                liquidity_usd,
                fdv_usd,
                vol_h1_usd,
                buys_m5,
                sells_m5,
                buys_h1,
                sells_h1,
                price_change_h1_pct,
                pair_age_hours,
                &mut audit,
            );

            GoldenDogCandidate {
                chain: ch,
                token_address,
                pair_address,
                symbol,
                name,
                price_usd,
                liquidity_usd,
                fdv_usd,
                vol_h1_usd,
                vol_h24_usd,
                price_change_m5_pct,
                price_change_h1_pct,
                buys_m5,
                sells_m5,
                buys_h1,
                sells_h1,
                pair_age_hours,
                score,
                grade,
                reasons,
                audit,
                dex_url,
                scanned_at_ms: now_ms,
            }
        });
    }

    let mut candidates = match collect_audit_join_set(&mut join_set).await {
        Ok(c) => c,
        Err(err) => {
            return OnchainScanOutcome {
                result: Err(err),
                rate_limited_retry_secs,
            };
        }
    };

    candidates.sort_by(|a, b| {
        b.audit
            .passed
            .cmp(&a.audit.passed)
            .then_with(|| b.score.cmp(&a.score))
            .then_with(|| {
                b.vol_h1_usd
                    .partial_cmp(&a.vol_h1_usd)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.chain.cmp(&b.chain))
            .then_with(|| a.token_address.cmp(&b.token_address))
    });
    OnchainScanOutcome {
        result: Ok(candidates),
        rate_limited_retry_secs,
    }
}

fn rugcheck_warn_is_high_risk(lower: &str) -> bool {
    const HIGH_WARN_PATTERNS: &[&str] = &[
        "lp unlocked",
        "unlocked lp",
        "liquidity unlocked",
        "no lp lock",
        "lp not locked",
        "single holder",
        "top 10",
        "top holder",
        "high concentration",
        "holder concentration",
        "high ownership",
        "insider",
        "mutable metadata",
        "low liquidity",
        "low amount of lp",
        "transfer fee",
        "transfer_fee",
        "transfer tax",
        "permanent delegate",
        "non transferable",
        "non-transferable",
        "transfer hook",
        "honeypot",
        "rug",
        "scam",
        "copycat",
        "blacklist",
        "pausable",
    ];
    if HIGH_WARN_PATTERNS.iter().any(|p| lower.contains(p)) {
        return true;
    }
    lower.contains("mutable") && !lower.contains("immutable")
}

/// Evaluates Solana Token-2022 `transferFee` & `token_extensions` into `(fee_pct, blocked, non_transferable, flags)`.
fn parse_rugcheck_token2022_extensions(json: &Value) -> (f64, bool, bool, Vec<String>) {
    let mut flags = Vec::new();
    let mut blocked = false;
    let mut non_transferable = false;

    let fee_pct_direct = json
        .get("transferFee")
        .and_then(|tf| json_num_or_str(tf.get("pct")))
        .unwrap_or(0.0);
    let ext = json.get("token_extensions");
    let tf_cfg = ext.and_then(|e| e.get("transferFeeConfig"));
    let newer_bps = tf_cfg
        .and_then(|c| c.get("newerTransferFee"))
        .and_then(|f| json_num_or_str(f.get("transferFeeBasisPoints")))
        .unwrap_or(0.0);
    let older_bps = tf_cfg
        .and_then(|c| c.get("olderTransferFee"))
        .and_then(|f| json_num_or_str(f.get("transferFeeBasisPoints")))
        .unwrap_or(0.0);
    let transfer_fee_pct = fee_pct_direct
        .max(newer_bps.max(older_bps) / 100.0)
        .clamp(0.0, 100.0);

    let mutable_fee_auth = is_active_sol_authority(
        json.get("transferFee")
            .and_then(|tf| tf.get("authority"))
            .and_then(|v| v.as_str()),
    ) || is_active_sol_authority(
        tf_cfg
            .and_then(|c| c.get("transferFeeConfigAuthority"))
            .and_then(|v| v.as_str()),
    );
    if mutable_fee_auth {
        blocked = true;
        flags.push("Token-2022 转账税权限未放弃，税率可被动态调高".into());
    }
    if ext.and_then(|e| e.get("nonTransferable")).is_some_and(|v| {
        v.as_bool() == Some(true)
            || v.as_str().is_some_and(|s| s.trim().eq_ignore_ascii_case("true"))
            || v.is_object()
    }) {
        blocked = true;
        non_transferable = true;
        flags.push("Token-2022 禁止转账 (nonTransferable)".into());
    }
    let has_perm_delegate = ext
        .and_then(|e| e.get("permanentDelegate"))
        .is_some_and(|pd| {
            pd.as_bool() == Some(true)
                || is_active_sol_authority(pd.as_str())
                || is_active_sol_authority(pd.get("delegate").and_then(|v| v.as_str()))
                || is_active_sol_authority(pd.get("authority").and_then(|v| v.as_str()))
        });
    if has_perm_delegate {
        blocked = true;
        flags.push("Token-2022 存在永久托管权限 (permanentDelegate)".into());
    }
    let has_transfer_hook = ext
        .and_then(|e| e.get("transferHook"))
        .is_some_and(|th| {
            is_active_sol_authority(th.as_str())
                || is_active_sol_authority(th.get("programId").and_then(|v| v.as_str()))
        });
    if has_transfer_hook {
        blocked = true;
        flags.push("Token-2022 存在自定义转账钩子 (transferHook)".into());
    }
    if transfer_fee_pct > 10.0 {
        blocked = true;
        flags.push(format!("Token-2022 转账税过高 ({transfer_fee_pct:.1}% > 10%)"));
    }
    (transfer_fee_pct, blocked, non_transferable, flags)
}

async fn collect_audit_join_set(
    join_set: &mut tokio::task::JoinSet<GoldenDogCandidate>,
) -> Result<Vec<GoldenDogCandidate>, String> {
    let mut candidates = Vec::new();
    let mut first_join_err: Option<String> = None;
    while let Some(res) = join_set.join_next().await {
        match res {
            Ok(cand) => candidates.push(cand),
            Err(join_err) => {
                let err_str = join_err.to_string();
                eprintln!("[bcm-strategy] onchain token audit task failed/panicked: {err_str}");
                if first_join_err.is_none() {
                    first_join_err = Some(err_str);
                }
            }
        }
    }
    if candidates.is_empty() {
        if let Some(err) = first_join_err {
            return Err(format!("链上代币安全审计子任务异常中断: {err}"));
        }
    }
    Ok(candidates)
}

async fn fetch_rugcheck_audit(
    clients: &ProxyHttpClients,
    rugcheck_base: &str,
    mint: &str,
) -> MemeSecurityAudit {
    let url = format!("{rugcheck_base}/v1/tokens/{mint}/report");
    let Ok(resp) = clients
        .send_request_with_fallback(&url, |c| c.get(&url).timeout(Duration::from_secs(5)))
        .await
    else {
        return unavailable_audit("RugCheck (超时)", "RugCheck 接口超时，Fail-Closed 按高危拦截");
    };
    if !resp.status().is_success() {
        return unavailable_audit(
            "RugCheck (暂无报告)",
            "RugCheck 返回异常或暂无审计记录，Fail-Closed 按高危拦截",
        );
    }
    let Ok(json) = bcm_binance::read_response_json_limited::<Value>(
        resp,
        bcm_binance::MAX_ONCHAIN_RESPONSE_BYTES,
    )
    .await
    else {
        return unavailable_audit("RugCheck (解析异常)", "RugCheck 响应解析失败，按高危拦截");
    };
    let Some(risks) = json.get("risks").and_then(|v| v.as_array()) else {
        return unavailable_audit("RugCheck (字段缺失)", "RugCheck 缺少 risks 风险清单，Fail-Closed 按高危拦截");
    };
    let mut flags = Vec::new();
    let mut mintable = false;
    let mut freezable = false;
    let mut honeypot = json.get("rugged").and_then(|v| v.as_bool()) == Some(true);
    let mut has_danger = honeypot;
    let mut has_high_warn = false;
    if honeypot {
        push_unique_flag(&mut flags, "RugCheck 标记已跑路 (rugged)");
    }

    let raw_score = json_num_or_str(json.get("score"));
    let norm_score = json_num_or_str(json.get("score_normalised"));
    let missing_score = raw_score.is_none() && norm_score.is_none();
    if missing_score {
        push_unique_flag(&mut flags, "RugCheck 暂无有效安全评分，Fail-Closed 拦截");
    }
    let high_score = raw_score.is_some_and(|s| s >= 1_000.0) || norm_score.is_some_and(|s| s >= 21.0);
    if high_score {
        push_unique_flag(
            &mut flags,
            format!(
                "RugCheck 风险评分过高 (score={:.0}, norm={:.0})",
                raw_score.unwrap_or(0.0),
                norm_score.unwrap_or(0.0)
            ),
        );
    }

    if is_active_sol_authority(json.get("mintAuthority").and_then(|v| v.as_str())) {
        mintable = true;
        push_unique_flag(&mut flags, "RugCheck 顶层 mintAuthority 未放弃，存在增发风险");
    }
    if is_active_sol_authority(json.get("freezeAuthority").and_then(|v| v.as_str())) {
        freezable = true;
        push_unique_flag(&mut flags, "RugCheck 顶层 freezeAuthority 未放弃，存在冻结拉黑风险");
    }

    let mut lp_unlocked = false;
    if let Some(markets) = json.get("markets").and_then(|v| v.as_array()) {
        let lp_pcts: Vec<f64> = markets
            .iter()
            .filter_map(|m| {
                m.get("lp")
                    .and_then(|lp| json_num_or_str(lp.get("lpLockedPct")))
            })
            .collect();
        if let Some(max_locked_pct) = lp_pcts.into_iter().reduce(f64::max) {
            if max_locked_pct < 50.0 {
                lp_unlocked = true;
                push_unique_flag(
                    &mut flags,
                    format!("RugCheck 检测 LP 锁仓比例不足 ({max_locked_pct:.1}% < 50%)"),
                );
            }
        }
    }

    for r in risks {
        let name = r.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let desc = r.get("description").and_then(|v| v.as_str()).unwrap_or("");
        let level = r.get("level").and_then(|v| v.as_str()).unwrap_or("");
        let is_danger = level.eq_ignore_ascii_case("danger") || level.eq_ignore_ascii_case("critical");
        let is_warn = level.eq_ignore_ascii_case("warn") || level.eq_ignore_ascii_case("warning");
        if !is_danger && !is_warn {
            continue;
        }
        let name_lower = name.to_ascii_lowercase();
        let combined_lower = format!("{name} {desc}").to_ascii_lowercase();
        let explicitly_revoked = name_lower.contains("disabled")
            || name_lower.contains("revoked")
            || name_lower.contains("renounced");
        if !explicitly_revoked && name_lower.contains("mint") {
            mintable = true;
        }
        if !explicitly_revoked && name_lower.contains("freeze") {
            freezable = true;
        }
        if is_danger {
            has_danger = true;
            if combined_lower.contains("honeypot") || combined_lower.contains("rug") {
                honeypot = true;
            }
        } else if rugcheck_warn_is_high_risk(&combined_lower) {
            has_high_warn = true;
        }
        if !name.is_empty() && flags.len() < 8 {
            push_unique_flag(&mut flags, name);
        }
    }

    let (transfer_fee_pct, ext_blocked, non_transferable, ext_flags) =
        parse_rugcheck_token2022_extensions(&json);
    if non_transferable {
        honeypot = true;
    }
    for f in ext_flags {
        push_unique_flag(&mut flags, f);
    }

    MemeSecurityAudit {
        provider: "RugCheck".into(),
        is_honeypot: honeypot,
        mintable,
        freezable,
        buy_tax_pct: transfer_fee_pct,
        sell_tax_pct: transfer_fee_pct,
        risk_flags: flags,
        passed: !honeypot
            && !has_danger
            && !has_high_warn
            && !missing_score
            && !high_score
            && !mintable
            && !freezable
            && !lp_unlocked
            && !ext_blocked,
    }
}

/// Checks GoPlus `holders` top-10 unlocked non-burn/non-DEX concentration (>= 50% triggers block).
fn check_goplus_holder_concentration(entry: &Value) -> Option<String> {
    let Some(holders) = entry.get("holders").and_then(|v| v.as_array()) else {
        return Some("GoPlus 缺少持仓分布字段 (holders)，Fail-Closed 拦截".into());
    };
    let dex_pairs: HashSet<String> = entry
        .get("dex")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|d| d.get("pair").and_then(|p| p.as_str()))
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();
    let mut top10_unlocked_pct = 0.0_f64;
    for h in holders.iter().take(10) {
        let addr = h.get("address").and_then(|v| v.as_str()).unwrap_or("");
        let addr_norm = addr.trim().to_ascii_lowercase();
        let is_locked = h.get("is_locked").and_then(parse_goplus_bool) == Some(true);
        let tag = h
            .get("tag")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_infra_tag = tag.contains("burn")
            || tag.contains("null")
            || tag.contains("pancake")
            || tag.contains("uniswap")
            || tag.contains("aerodrome")
            || tag.contains("baseswap")
            || tag.contains("biswap")
            || tag.contains("sushi")
            || tag.contains("four.meme")
            || tag.contains("locker")
            || tag.contains("pool")
            || tag.contains("pair")
            || tag.contains("router");
        if is_locked || is_evm_burn_address(addr) || dex_pairs.contains(&addr_norm) || is_infra_tag {
            continue;
        }
        if let Some(pct) = json_num_or_str(h.get("percent")).filter(|p| *p > 0.0) {
            top10_unlocked_pct += pct;
        }
    }
    (top10_unlocked_pct >= 0.50).then(|| {
        format!(
            "GoPlus 检测前十大未锁仓持仓高度集中 ({:.1}% >= 50%)",
            top10_unlocked_pct * 100.0
        )
    })
}

/// Checks GoPlus `lp_holders` lock/burn ratio (< 50% locked/burned triggers block).
fn check_goplus_lp_lock(entry: &Value) -> Option<String> {
    let has_only_cl_pools = entry
        .get("dex")
        .and_then(|v| v.as_array())
        .is_some_and(|arr| {
            !arr.is_empty()
                && arr.iter().all(|d| {
                    let lt = d
                        .get("liquidity_type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    lt.contains("v3") || lt.contains("v4")
                })
        });
    let Some(lp_holders) = entry.get("lp_holders").and_then(|v| v.as_array()) else {
        return Some("GoPlus 缺少 LP 持仓字段 (lp_holders)，Fail-Closed 拦截".into());
    };
    if lp_holders.is_empty() {
        return (!has_only_cl_pools)
            .then(|| "GoPlus 检测未发现锁仓或销毁的 LP 持仓，Fail-Closed 拦截".into());
    }
    let mut total_lp_pct = 0.0_f64;
    let mut locked_lp_pct = 0.0_f64;
    for lp in lp_holders {
        let Some(pct) = json_num_or_str(lp.get("percent")).filter(|p| *p > 0.0) else {
            continue;
        };
        total_lp_pct += pct;
        let addr = lp.get("address").and_then(|v| v.as_str()).unwrap_or("");
        let tag = lp
            .get("tag")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let tag_says_unlocked =
            tag.contains("unlock") || tag.contains("not lock") || tag.contains("expired");
        let tag_says_locked = !tag_says_unlocked
            && (tag.contains("burn")
                || tag.contains("null")
                || tag.contains("locker")
                || tag.contains("unicrypt")
                || tag.contains("pinklock")
                || tag.contains("uncx"));
        let is_locked = lp.get("is_locked").and_then(parse_goplus_bool) == Some(true)
            || is_evm_burn_address(addr)
            || tag_says_locked;
        if is_locked {
            locked_lp_pct += pct;
        }
    }
    if total_lp_pct <= 0.0 {
        return (!has_only_cl_pools)
            .then(|| "GoPlus 检测 LP 持仓有效占比缺失或为 0，Fail-Closed 拦截".into());
    }
    ((locked_lp_pct / total_lp_pct) < 0.50).then(|| {
        format!(
            "GoPlus 检测 LP 锁仓/销毁比例不足 ({:.1}% < 50%)",
            (locked_lp_pct / total_lp_pct) * 100.0
        )
    })
}

async fn fetch_goplus_audit(
    clients: &ProxyHttpClients,
    goplus_base: &str,
    chain_id: &str,
    contract: &str,
) -> MemeSecurityAudit {
    let url = format!("{goplus_base}/api/v1/token_security/{chain_id}?contract_addresses={contract}");
    let Ok(resp) = clients
        .send_request_with_fallback(&url, |c| c.get(&url).timeout(Duration::from_secs(4)))
        .await
    else {
        return unavailable_audit("GoPlus (超时)", "GoPlus 接口超时，Fail-Closed 按高危拦截");
    };
    if !resp.status().is_success() {
        return unavailable_audit(
            "GoPlus (限流/异常)",
            "GoPlus 返回非 2xx 状态，Fail-Closed 按高危拦截",
        );
    }
    let Ok(json) = bcm_binance::read_response_json_limited::<Value>(
        resp,
        bcm_binance::MAX_ONCHAIN_RESPONSE_BYTES,
    )
    .await
    else {
        return unavailable_audit("GoPlus (解析异常)", "GoPlus 响应解析失败，按高危拦截");
    };
    let Some(entry) = json
        .get("result")
        .and_then(|r| r.as_object())
        .and_then(|m| {
            m.get(&contract.to_ascii_lowercase())
                .or_else(|| m.iter().find(|(k, _)| k.eq_ignore_ascii_case(contract)).map(|(_, v)| v))
        })
    else {
        return unavailable_audit("GoPlus (未收录)", "GoPlus 暂无该合约安全记录，Fail-Closed 拦截");
    };

    let mut missing_fields: Vec<&'static str> = Vec::new();
    let mut read_flag = |k: &'static str| -> Option<bool> {
        let res = entry.get(k).and_then(parse_goplus_bool);
        if res.is_none() {
            missing_fields.push(k);
        }
        res
    };
    let opt_pct_field = |k: &str| {
        json_num_or_str(entry.get(k))
            .filter(|n| *n >= 0.0)
            .map(|n| n * 100.0)
    };

    let open_src_opt = entry.get("is_open_source").and_then(parse_goplus_bool);
    let is_open_source = open_src_opt == Some(true);
    let is_honeypot = read_flag("is_honeypot") == Some(true)
        || read_flag("cannot_sell_all") == Some(true)
        || read_flag("cannot_buy") == Some(true);
    let owner_change_balance = read_flag("owner_change_balance") == Some(true);
    let transfer_pausable = read_flag("transfer_pausable") == Some(true);
    let mintable = read_flag("is_mintable") == Some(true);
    let freezable = read_flag("is_blacklisted") == Some(true);
    let is_proxy = read_flag("is_proxy") == Some(true);
    let hidden_owner = read_flag("hidden_owner") == Some(true);
    let tax_modifiable = read_flag("slippage_modifiable") == Some(true)
        || read_flag("personal_slippage_modifiable") == Some(true);
    let can_selfdestruct = read_flag("selfdestruct") == Some(true);

    let buy_tax_opt = opt_pct_field("buy_tax");
    let sell_tax_opt = opt_pct_field("sell_tax");
    let tax_missing = buy_tax_opt.is_none() || sell_tax_opt.is_none();
    let buy_tax_pct = buy_tax_opt.unwrap_or(0.0);
    let sell_tax_pct = sell_tax_opt.unwrap_or(0.0);

    let mut flags = Vec::new();
    if is_honeypot {
        flags.push("GoPlus 检测疑似貔貅/禁买卖".into());
    }
    match open_src_opt {
        Some(false) => flags.push("GoPlus 检测合约未开源".into()),
        None => flags.push("GoPlus 合约开源状态缺失/未知，Fail-Closed 拦截".into()),
        Some(true) => {}
    }
    if owner_change_balance {
        flags.push("GoPlus 检测管理员可改余额".into());
    }
    if transfer_pausable {
        flags.push("GoPlus 检测可暂停转账".into());
    }
    if is_proxy {
        flags.push("GoPlus 检测可升级代理合约 (is_proxy)".into());
    }
    if hidden_owner {
        flags.push("GoPlus 检测存在隐藏管理员 (hidden_owner)".into());
    }
    if tax_modifiable {
        flags.push("GoPlus 检测管理员可随时调税 (slippage_modifiable)".into());
    }
    if can_selfdestruct {
        flags.push("GoPlus 检测合约存在自毁权限 (selfdestruct)".into());
    }
    if !missing_fields.is_empty() {
        flags.push(format!(
            "GoPlus 关键风控字段缺失/未知 ({})，Fail-Closed 拦截",
            missing_fields.join(", ")
        ));
    }
    if tax_missing {
        flags.push("GoPlus 买卖税率字段缺失，Fail-Closed 拦截".into());
    }

    let holder_conc_flag = check_goplus_holder_concentration(entry);
    let high_holder_conc = holder_conc_flag.is_some();
    if let Some(flag) = holder_conc_flag {
        flags.push(flag);
    }

    let lp_lock_flag = check_goplus_lp_lock(entry);
    let lp_unlocked_risk = lp_lock_flag.is_some();
    if let Some(flag) = lp_lock_flag {
        flags.push(flag);
    }

    let passed = !is_honeypot
        && is_open_source
        && !owner_change_balance
        && !transfer_pausable
        && !mintable
        && !freezable
        && !is_proxy
        && !hidden_owner
        && !tax_modifiable
        && !can_selfdestruct
        && missing_fields.is_empty()
        && !tax_missing
        && !high_holder_conc
        && !lp_unlocked_risk
        && buy_tax_pct <= 10.0
        && sell_tax_pct <= 10.0;
    MemeSecurityAudit {
        provider: "GoPlus".into(),
        is_honeypot,
        mintable,
        freezable,
        buy_tax_pct,
        sell_tax_pct,
        risk_flags: flags,
        passed,
    }
}

pub async fn fetch_token_prices_usd(pairs: &[(String, String)]) -> HashMap<String, f64> {
    fetch_token_prices_usd_with_proxy(pairs, &ProxyMode::DirectFirstAuto).await
}

pub async fn fetch_token_prices_usd_with_proxy(
    pairs: &[(String, String)],
    proxy_mode: &ProxyMode,
) -> HashMap<String, f64> {
    fetch_token_prices_usd_with_base_url_and_proxy(pairs, DEFAULT_DEXSCREENER_BASE, proxy_mode)
        .await
}

pub async fn fetch_token_prices_usd_with_report_proxy(
    pairs: &[(String, String)],
    proxy_mode: &ProxyMode,
) -> MtmPriceFetchResult {
    fetch_token_prices_usd_with_report_and_proxy(pairs, DEFAULT_DEXSCREENER_BASE, proxy_mode)
        .await
}

pub async fn fetch_token_prices_usd_with_base_url(
    pairs: &[(String, String)],
    dex_base: &str,
) -> HashMap<String, f64> {
    fetch_token_prices_usd_with_base_url_and_proxy(pairs, dex_base, &ProxyMode::DirectFirstAuto)
        .await
}

pub async fn fetch_token_prices_usd_with_base_url_and_proxy(
    pairs: &[(String, String)],
    dex_base: &str,
    proxy_mode: &ProxyMode,
) -> HashMap<String, f64> {
    fetch_token_prices_usd_with_report_and_proxy(pairs, dex_base, proxy_mode)
        .await
        .prices
}

pub async fn fetch_token_prices_usd_with_report_and_proxy(
    pairs: &[(String, String)],
    dex_base: &str,
    proxy_mode: &ProxyMode,
) -> MtmPriceFetchResult {
    let mut best_by_addr: HashMap<String, (f64, f64)> = HashMap::new();
    if pairs.is_empty() {
        return MtmPriceFetchResult::default();
    }
    let mut by_chain: HashMap<String, Vec<String>> = HashMap::new();
    let mut requested_keys: Vec<String> = Vec::new();
    let mut seen_req_keys: HashSet<String> = HashSet::new();
    for (ch, addr) in pairs {
        let ch_norm = ch.trim().to_ascii_lowercase();
        let addr_trim = addr.trim();
        if is_valid_token_address_for_chain(&ch_norm, addr_trim) {
            let norm_addr = normalize_chain_address(&ch_norm, addr_trim);
            let key = chain_address_key(&ch_norm, &norm_addr);
            if seen_req_keys.insert(key.clone()) {
                requested_keys.push(key);
                by_chain.entry(ch_norm).or_default().push(norm_addr);
            }
        }
    }
    let clients = match ONCHAIN_PRICE_HTTP_POOL
        .get_or_build_async(
            proxy_mode,
            Duration::from_secs(6),
            Some(bcm_binance::CLIENT_USER_AGENT),
        )
        .await
    {
        Ok(c) => c,
        Err(err) => {
            let msg = format!("链上报价 HTTP/代理客户端初始化失败: {err}");
            eprintln!("[bcm-strategy] {msg}");
            return MtmPriceFetchResult {
                prices: HashMap::new(),
                missing_keys: requested_keys,
                rate_limited_retry_secs: None,
                error: Some(msg),
            };
        }
    };
    let dex_base = dex_base.trim_end_matches('/');
    let mut rate_limited_retry_secs: Option<u64> = None;
    let mut first_error: Option<String> = None;
    'chain_loop: for (ch, addrs) in by_chain {
        for chunk in addrs.chunks(25) {
            let chunk_set: HashSet<String> = chunk.iter().cloned().collect();
            let url = format!("{dex_base}/tokens/v1/{ch}/{}", chunk.join(","));
            let resp = match clients
                .send_request_with_fallback(&url, |c| c.get(&url))
                .await
            {
                Ok(r) => r,
                Err(err) => {
                    let msg = format!("链上报价请求失败 ({ch}): {err}");
                    eprintln!("[bcm-strategy] {msg}");
                    if first_error.is_none() {
                        first_error = Some(msg);
                    }
                    continue;
                }
            };
            if resp.status().as_u16() == 429 {
                let secs = parse_retry_after_secs(&resp);
                rate_limited_retry_secs = Some(rate_limited_retry_secs.unwrap_or(0).max(secs));
                break 'chain_loop;
            }
            if !resp.status().is_success() {
                let msg = format!("链上报价接口返回异常状态 HTTP {} ({ch})", resp.status().as_u16());
                eprintln!("[bcm-strategy] {msg}");
                if first_error.is_none() {
                    first_error = Some(msg);
                }
                continue;
            }
            let rows = match bcm_binance::read_response_json_limited::<Vec<Value>>(
                resp,
                bcm_binance::MAX_ONCHAIN_RESPONSE_BYTES,
            )
            .await
            {
                Ok(v) => v,
                Err(err) => {
                    let msg = format!("链上报价响应解析失败 ({ch}): {err}");
                    eprintln!("[bcm-strategy] {msg}");
                    if first_error.is_none() {
                        first_error = Some(msg);
                    }
                    continue;
                }
            };
            for row in rows {
                let Some((norm_addr, px, liq)) = extract_valid_dex_pair(&row, &ch, &chunk_set) else {
                    continue;
                };
                if liq >= MIN_VALID_MTM_LIQUIDITY_USD {
                    let key = chain_address_key(&ch, &norm_addr);
                    let replace = best_by_addr
                        .get(&key)
                        .map(|(best_liq, _)| liq > *best_liq)
                        .unwrap_or(true);
                    if replace {
                        best_by_addr.insert(key, (liq, px));
                    }
                }
            }
        }
    }
    let prices: HashMap<String, f64> = best_by_addr
        .into_iter()
        .map(|(addr, (_, px))| (addr, px))
        .collect();
    let missing_keys: Vec<String> = requested_keys
        .into_iter()
        .filter(|k| !prices.contains_key(k))
        .collect();
    MtmPriceFetchResult {
        prices,
        missing_keys,
        rate_limited_retry_secs,
        error: first_error,
    }
}

/// Deterministic fixture candidates for isolated dogfood sandbox (zero outbound HTTP).
pub fn sample_sandbox_candidates(now_ms: i64) -> Vec<GoldenDogCandidate> {
    let mut audit_s = MemeSecurityAudit {
        provider: "RugCheck".into(),
        passed: true,
        ..Default::default()
    };
    let (score_s, grade_s, reasons_s) = score_golden_dog(
        82_000.0,
        420_000.0,
        195_000.0,
        24,
        11,
        142,
        78,
        64.0,
        3.5,
        &mut audit_s,
    );
    let mut audit_a = MemeSecurityAudit {
        provider: "GoPlus".into(),
        buy_tax_pct: 1.0,
        sell_tax_pct: 1.0,
        passed: true,
        ..Default::default()
    };
    let (score_a, grade_a, reasons_a) = score_golden_dog(
        48_000.0,
        610_000.0,
        74_000.0,
        12,
        7,
        68,
        49,
        28.0,
        9.0,
        &mut audit_a,
    );
    let mut audit_rug = MemeSecurityAudit {
        provider: "GoPlus".into(),
        is_honeypot: true,
        buy_tax_pct: 5.0,
        sell_tax_pct: 99.0,
        risk_flags: vec!["GoPlus 检测高卖出税 99%".into()],
        passed: false,
        ..Default::default()
    };
    let (score_r, grade_r, reasons_r) = score_golden_dog(
        18_000.0,
        260_000.0,
        45_000.0,
        32,
        0,
        110,
        0,
        185.0,
        1.0,
        &mut audit_rug,
    );

    vec![
        GoldenDogCandidate {
            chain: "solana".into(),
            token_address: "So1GoldenDogSample1111111111111111111111111".into(),
            pair_address: "PairSolGolden111".into(),
            symbol: "GOLDDOG".into(),
            name: "Golden Dog Sandbox".into(),
            price_usd: 0.0042,
            liquidity_usd: 82_000.0,
            fdv_usd: 420_000.0,
            vol_h1_usd: 195_000.0,
            vol_h24_usd: 680_000.0,
            price_change_m5_pct: 14.5,
            price_change_h1_pct: 64.0,
            buys_m5: 24,
            sells_m5: 11,
            buys_h1: 142,
            sells_h1: 78,
            pair_age_hours: 3.5,
            score: score_s,
            grade: grade_s,
            reasons: reasons_s,
            audit: audit_s,
            dex_url: "https://dexscreener.com/solana/PairSolGolden111".into(),
            scanned_at_ms: now_ms,
        },
        GoldenDogCandidate {
            chain: "bsc".into(),
            token_address: "0xBscAlphaMemeSample2222222222222222222222".into(),
            pair_address: "PairBscAlpha222".into(),
            symbol: "ALPHA4".into(),
            name: "Alpha Four Meme".into(),
            price_usd: 0.015,
            liquidity_usd: 48_000.0,
            fdv_usd: 610_000.0,
            vol_h1_usd: 74_000.0,
            vol_h24_usd: 220_000.0,
            price_change_m5_pct: 6.2,
            price_change_h1_pct: 28.0,
            buys_m5: 12,
            sells_m5: 7,
            buys_h1: 68,
            sells_h1: 49,
            pair_age_hours: 9.0,
            score: score_a,
            grade: grade_a,
            reasons: reasons_a,
            audit: audit_a,
            dex_url: "https://dexscreener.com/bsc/PairBscAlpha222".into(),
            scanned_at_ms: now_ms,
        },
        GoldenDogCandidate {
            chain: "bsc".into(),
            token_address: "0xHoneypotTrapSample333333333333333333333333".into(),
            pair_address: "PairHoneypot333".into(),
            symbol: "RUGTRAP".into(),
            name: "Honeypot Trap Token".into(),
            price_usd: 0.008,
            liquidity_usd: 18_000.0,
            fdv_usd: 260_000.0,
            vol_h1_usd: 45_000.0,
            vol_h24_usd: 45_000.0,
            price_change_m5_pct: 40.0,
            price_change_h1_pct: 185.0,
            buys_m5: 32,
            sells_m5: 0,
            buys_h1: 110,
            sells_h1: 0,
            pair_age_hours: 1.0,
            score: score_r,
            grade: grade_r,
            reasons: reasons_r,
            audit: audit_rug,
            dex_url: "https://dexscreener.com/bsc/PairHoneypot333".into(),
            scanned_at_ms: now_ms,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn test_score_golden_dog_filters_honeypot_and_scores_clean_gem() {
        let mut bad = MemeSecurityAudit::default();
        let (bad_score, bad_grade, _) = score_golden_dog(
            35_000.0,
            180_000.0,
            40_000.0,
            18,
            0,
            45,
            0, // 0 sells with 45 buys -> honeypot trap!
            120.0,
            1.5,
            &mut bad,
        );
        assert!(!bad.passed);
        assert_eq!(bad_grade, "高危避坑");
        assert!(bad_score <= 25);

        let mut good = MemeSecurityAudit {
            provider: "RugCheck".into(),
            passed: true,
            ..Default::default()
        };
        let (good_score, good_grade, reasons) = score_golden_dog(
            85_000.0,
            420_000.0,
            210_000.0,
            25,
            12,
            140,
            80,
            65.0,
            4.0,
            &mut good,
        );
        assert!(good.passed);
        assert_eq!(good_grade, "金狗 S");
        assert!(good_score >= 80);
        assert!(!reasons.is_empty());
    }

    #[test]
    fn test_paper_meme_snipe_double_principal_out_and_stop_loss() {
        let mut portfolio = MemeSniperPortfolio::new(500.0);
        let cfg = MemeSniperConfig {
            budget_per_snipe_usdt: 50.0,
            double_take_half: true,
            stop_loss_pct: 35.0,
            ..Default::default()
        };
        let cands = sample_sandbox_candidates(1_000_000);
        let good = &cands[0];
        let trap = &cands[2];

        // Honeypot candidate must be rejected
        assert!(portfolio.snipe_buy(trap, &cfg, 1_000_000).is_err());

        // Clean snipe succeeds and duplicate buy is rejected
        let pos = portfolio.snipe_buy(good, &cfg, 1_000_000).expect("snipe");
        assert!(portfolio.snipe_buy(good, &cfg, 1_000_500).is_err());
        let entry = pos.entry_price_usd;

        // 2x surge triggers auto "翻倍出本" (sells half, locks SL >= 1.05x)
        let mut px_2x = HashMap::new();
        px_2x.insert(chain_address_key(&good.chain, &good.token_address), entry * 2.05);
        let ev1 = portfolio.mark_to_market(&px_2x, &cfg, 1_060_000);
        assert_eq!(ev1.len(), 1);
        assert!(ev1[0].contains("翻倍出本"));
        assert_eq!(portfolio.open_positions.len(), 1);
        assert!(portfolio.open_positions[0].doubled_principal_out);
        assert!(portfolio.open_positions[0].stop_loss_price_usd >= entry * 1.049);

        // Retrace to 1.02x hits raised trailing breakeven SL cleanly with net profit!
        let mut px_be = HashMap::new();
        px_be.insert(chain_address_key(&good.chain, &good.token_address), entry * 1.02);
        let ev2 = portfolio.mark_to_market(&px_be, &cfg, 1_120_000);
        assert_eq!(ev2.len(), 1);
        assert!(portfolio.open_positions.is_empty());
        assert_eq!(portfolio.closed_trades.len(), 1);
        // 500 - 50.25 + ~50.23 (half @2.05x) + ~24.87 (half @1.02x) ~= 524.85
        assert!(
            portfolio.equity_usdt > 520.0 && portfolio.realized_pnl_usdt > 20.0,
            "expected >520 equity and >20 profit, got equity={} pnl={}",
            portfolio.equity_usdt,
            portfolio.realized_pnl_usdt
        );
    }

    #[tokio::test]
    async fn test_scan_golden_dogs_parses_mock_dexscreener_and_rugcheck() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let mint = "MockMintSo1ana11111111111111111111111111111";

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let body = if first_line.contains("/token-boosts/") {
                    format!(r#"[{{"chainId":"solana","tokenAddress":"{mint}"}}]"#)
                } else if first_line.contains("/token-profiles/") {
                    "[]".to_string()
                } else if first_line.contains("/tokens/v1/solana/") {
                    format!(
                        r#"[{{"chainId":"solana","pairAddress":"MockPair1","url":"https://dexscreener.com/solana/MockPair1","baseToken":{{"address":"{mint}","symbol":"MOCKDOG","name":"Mock Dog"}},"priceUsd":"0.0025","liquidity":{{"usd":75000}},"fdv":350000,"volume":{{"h1":160000,"h24":400000}},"priceChange":{{"m5":12.0,"h1":58.0}},"txns":{{"m5":{{"buys":20,"sells":8}},"h1":{{"buys":120,"sells":65}}}},"pairCreatedAt":1700000000000}}]"#
                    )
                } else if first_line.contains("/v1/tokens/") {
                    r#"{"score":400,"risks":[]}"#.to_string()
                } else {
                    "{}".to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let base = format!("http://{addr}");
        let cfg = MemeSniperConfig::default();
        let res = scan_golden_dogs_with_base_urls(
            OnchainChain::Solana,
            &cfg,
            1_700_010_000_000,
            &base,
            &base,
            &base,
        )
        .await
        .expect("scan ok");
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].symbol, "MOCKDOG");
        assert_eq!(res[0].audit.provider, "RugCheck");
        assert!(res[0].audit.passed);
        assert_eq!(res[0].grade, "金狗 S");
    }

    #[tokio::test]
    async fn test_failed_audit_and_tokens_endpoint_fail_closed_and_prefer_max_liq_price() {
        let listener_fail_audit = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr_fail_audit = listener_fail_audit.local_addr().expect("addr");
        let mint = "MockMintFai1C1osed11111111111111111111111111";
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener_fail_audit.accept().await {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let (status, body) = if first_line.contains("/token-boosts/") {
                    ("200 OK", format!(r#"[{{"chainId":"solana","tokenAddress":"{mint}"}}]"#))
                } else if first_line.contains("/token-profiles/") {
                    ("200 OK", "[]".to_string())
                } else if first_line.contains("/tokens/v1/solana/") {
                    (
                        "200 OK",
                        format!(
                            r#"[{{"chainId":"solana","pairAddress":"P1","url":"https://dexscreener.com/solana/P1","baseToken":{{"address":"{mint}","symbol":"UNAUD","name":"Unaudited"}},"priceUsd":"0.005","liquidity":{{"usd":90000}},"fdv":300000,"volume":{{"h1":180000,"h24":300000}},"priceChange":{{"m5":5.0,"h1":40.0}},"txns":{{"m5":{{"buys":15,"sells":5}},"h1":{{"buys":90,"sells":40}}}},"pairCreatedAt":1700000000000}}]"#
                        ),
                    )
                } else {
                    ("500 Internal Server Error", r#"{"error":"down"}"#.to_string())
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        let base_fail = format!("http://{addr_fail_audit}");
        let cands = scan_golden_dogs_with_base_urls(
            OnchainChain::Solana,
            &MemeSniperConfig::default(),
            1_700_010_000_000,
            &base_fail,
            &base_fail,
            &base_fail,
        )
        .await
        .expect("scan returns candidate marked fail-closed");
        assert_eq!(cands.len(), 1);
        assert!(!cands[0].audit.passed, "unavailable audit must fail-closed");

        let listener_tokens_err = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr_tokens_err = listener_tokens_err.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener_tokens_err.accept().await {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let (status, body) = if first_line.contains("/token-boosts/") {
                    ("200 OK", format!(r#"[{{"chainId":"solana","tokenAddress":"{mint}"}}]"#))
                } else if first_line.contains("/token-profiles/") {
                    ("200 OK", "[]".to_string())
                } else {
                    ("503 Service Unavailable", "upstream error".to_string())
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        let base_err = format!("http://{addr_tokens_err}");
        let err_res = scan_golden_dogs_with_base_urls(
            OnchainChain::Solana,
            &MemeSniperConfig::default(),
            1_700_010_000_000,
            &base_err,
            &base_err,
            &base_err,
        )
        .await;
        assert!(err_res.is_err(), "all /tokens/v1 failing must return Err");

        let listener_liq = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr_liq = listener_liq.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener_liq.accept().await {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let body = format!(
                    r#"[
                        {{"chainId":"solana","baseToken":{{"address":"{mint}"}},"priceUsd":"99.0","liquidity":{{"usd":120.0}}}},
                        {{"chainId":"solana","baseToken":{{"address":"{mint}"}},"priceUsd":"0.0042","liquidity":{{"usd":185000.0}}}}
                    ]"#
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        let price_map = fetch_token_prices_usd_with_base_url(
            &[("solana".into(), mint.into())],
            &format!("http://{addr_liq}"),
        )
        .await;
        let px = price_map
            .get(&chain_address_key("solana", mint))
            .copied()
            .expect("price present");
        assert!(
            (px - 0.0042).abs() < 1e-9,
            "expected highest-liq pool price 0.0042, got {px}"
        );
    }

    #[tokio::test]
    async fn test_onchain_price_fetch_respects_custom_proxy_and_dynamic_user_agent() {
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let captured_ua = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let ua_bg = captured_ua.clone();
        let mint = "So11111111111111111111111111111111111111112";
        tokio::spawn(async move {
            if let Ok((mut s, _)) = proxy_listener.accept().await {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                *ua_bg.lock().unwrap() = raw;
                let body = format!(
                    r#"[{{"chainId":"solana","baseToken":{{"address":"{mint}"}},"priceUsd":"123.45","liquidity":{{"usd":500000.0}}}}]"#
                );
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

        let prices = fetch_token_prices_usd_with_base_url_and_proxy(
            &[("solana".into(), mint.into())],
            &format!("http://{dead_addr}"),
            &ProxyMode::CustomProxy {
                url: format!("http://{proxy_addr}"),
            },
        )
        .await;
        assert!(
            (prices.get(&chain_address_key("solana", mint)).copied().unwrap_or(0.0) - 123.45).abs() < 1e-6
        );
        let raw_req = captured_ua.lock().unwrap();
        assert!(
            raw_req.contains(bcm_binance::CLIENT_USER_AGENT),
            "expected dynamic package version User-Agent {}, got: {raw_req}",
            bcm_binance::CLIENT_USER_AGENT
        );
    }

    #[tokio::test]
    async fn test_onchain_rejects_malicious_addresses_filters_dust_liq_and_preserves_solana_case() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requested_urls = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let url_log = requested_urls.clone();
        let sol_mint = "So11111111111111111111111111111111111111112";
        let dust_mint = "DuSt111111111111111111111111111111111111111";

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = url_log.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(first_line.clone());

                    let body = if first_line.contains("/token-boosts/") {
                        r#"[{"chainId":"solana","tokenAddress":"../../admin?x=1"},{"chainId":"bsc","tokenAddress":"0xnothex"}]"#.to_string()
                    } else if first_line.contains("/token-profiles/") {
                        "[]".to_string()
                    } else if first_line.contains(&format!("/tokens/v1/solana/{dust_mint}")) {
                        format!(r#"[{{"chainId":"solana","baseToken":{{"address":"{dust_mint}"}},"priceUsd":"99.0","liquidity":{{"usd":80.0}}}}]"#)
                    } else if first_line.contains("/tokens/v1/solana/") {
                        format!(r#"[{{"chainId":"solana","baseToken":{{"address":"{sol_mint}"}},"priceUsd":"1.50","liquidity":{{"usd":50000.0}}}}]"#)
                    } else {
                        "[]".to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let base = format!("http://{addr}");
        let cfg = MemeSniperConfig::default();
        let cands = scan_golden_dogs_with_base_urls(
            OnchainChain::All,
            &cfg,
            1_700_010_000_000,
            &base,
            &base,
            &base,
        )
        .await
        .expect("scan succeeds cleanly ignoring malformed addresses");
        assert!(cands.is_empty(), "malformed addresses must be rejected, got: {cands:?}");
        assert!(
            !requested_urls.lock().unwrap().iter().any(|u| u.contains("admin") || u.contains("0xnothex")),
            "malformed addresses must never be interpolated into outbound URLs"
        );

        let dust_map = fetch_token_prices_usd_with_base_url(
            &[("solana".into(), dust_mint.into())],
            &base,
        )
        .await;
        assert!(
            dust_map.is_empty(),
            "dust pool with liquidity < $1000 must be filtered out, got: {dust_map:?}"
        );

        let sol_map = fetch_token_prices_usd_with_base_url(
            &[("solana".into(), sol_mint.into())],
            &base,
        )
        .await;
        assert!(
            sol_map.values().any(|&px| (px - 1.50).abs() < 1e-9)
                && !sol_map.keys().any(|k| k == &sol_mint.to_ascii_lowercase()),
            "Solana price key must preserve Base58 case, got: {sol_map:?}"
        );
    }

    #[test]
    fn test_paper_meme_snipe_accounts_for_buy_and_sell_taxes_and_chain_isolation() {
        let mut port = MemeSniperPortfolio::new(500.0);
        let cfg = MemeSniperConfig {
            budget_per_snipe_usdt: 100.0,
            double_take_half: true,
            stop_loss_pct: 35.0,
            ..Default::default()
        };
        let mut bsc_taxed = sample_sandbox_candidates(1_000_000)[1].clone();
        bsc_taxed.token_address = "0x1111111111111111111111111111111111111111".into();
        bsc_taxed.price_usd = 1.0;
        bsc_taxed.audit.buy_tax_pct = 10.0;
        bsc_taxed.audit.sell_tax_pct = 10.0;

        let mut base_same_addr = bsc_taxed.clone();
        base_same_addr.chain = "base".into();
        base_same_addr.symbol = "BASECOPY".into();
        base_same_addr.audit.buy_tax_pct = 0.0;
        base_same_addr.audit.sell_tax_pct = 0.0;

        let pos_bsc = port.snipe_buy(&bsc_taxed, &cfg, 1_000_000).expect("bsc snipe");
        // 10% buy tax reduces received qty by 10%
        let expected_qty = 90.0 / (1.0 * (1.0 + PAPER_SWAP_SLIPPAGE));
        assert!((pos_bsc.qty - expected_qty).abs() < 1e-6);
        assert!((pos_bsc.buy_tax_pct - 10.0).abs() < 1e-6);
        assert!((pos_bsc.sell_tax_pct - 10.0).abs() < 1e-6);

        // Same contract address on Base must NOT be falsely blocked as duplicate of BSC
        let pos_base = port.snipe_buy(&base_same_addr, &cfg, 1_000_100).expect("base snipe");
        assert_eq!(port.open_positions.len(), 2);

        // At 2.0x raw price on BSC taxed token, 10%+10% tax means net value is NOT 2x yet -> must NOT trigger 2x principal-out early!
        let mut px_2x_raw = HashMap::new();
        px_2x_raw.insert(
            chain_address_key("bsc", &bsc_taxed.token_address),
            pos_bsc.entry_price_usd * 2.0,
        );
        let ev_early = port.mark_to_market(&px_2x_raw, &cfg, 1_010_000);
        assert!(ev_early.is_empty(), "taxed token at raw 2.0x must not falsely trigger 2x principal-out");

        // Closing taxed position deducts 10% sell tax
        let cash_before = port.cash_usdt;
        let closed = port.close_position(&pos_bsc.id, 1_020_000).expect("close bsc");
        let expected_proceeds =
            pos_bsc.qty * (pos_bsc.entry_price_usd * 2.0) * (1.0 - PAPER_SWAP_SLIPPAGE) * 0.90
                - PAPER_SWAP_GAS_USDT;
        assert!(((port.cash_usdt - cash_before) - expected_proceeds).abs() < 1e-6);
        assert!((closed.pnl_usdt - (expected_proceeds - pos_bsc.cost_usdt)).abs() < 1e-6);
        // Base position remains untouched
        assert_eq!(port.open_positions[0].id, pos_base.id);
    }

    #[tokio::test]
    async fn test_rugcheck_and_goplus_fail_closed_on_high_risk_flags_and_missing_fields() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let sol_mintable = "Mintab1e11111111111111111111111111111111111";
        let sol_freezable = "Freezab1e1111111111111111111111111111111111";
        let bsc_closed_src = "0x1111111111111111111111111111111111111111";
        let bsc_missing_tax = "0x2222222222222222222222222222222222222222";
        let bsc_pausable = "0x3333333333333333333333333333333333333333";

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let body = if first_line.contains(sol_mintable) {
                    r#"{"score":500,"risks":[{"name":"Mutable / Mint authority enabled","level":"warn"}]}"#.to_string()
                } else if first_line.contains(sol_freezable) {
                    r#"{"score":500,"risks":[{"name":"Freeze authority still active","level":"danger"}]}"#.to_string()
                } else if first_line.contains(bsc_closed_src) {
                    format!(
                        r#"{{"result":{{"{bsc_closed_src}":{{"is_open_source":"0","is_honeypot":"0","buy_tax":"0.01","sell_tax":"0.01"}}}}}}"#
                    )
                } else if first_line.contains(bsc_missing_tax) {
                    format!(
                        r#"{{"result":{{"{bsc_missing_tax}":{{"is_open_source":"1","is_honeypot":"0"}}}}}}"#
                    )
                } else if first_line.contains(bsc_pausable) {
                    format!(
                        r#"{{"result":{{"{bsc_pausable}":{{"is_open_source":"1","is_honeypot":"0","transfer_pausable":"1","buy_tax":"0.01","sell_tax":"0.01"}}}}}}"#
                    )
                } else {
                    "{}".to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let base = format!("http://{addr}");
        let clients = ONCHAIN_SCAN_HTTP_POOL
            .get_or_build(&ProxyMode::DirectFirstAuto, Duration::from_secs(2), None)
            .expect("clients");

        let rug_mint = fetch_rugcheck_audit(&clients, &base, sol_mintable).await;
        assert!(!rug_mint.passed, "mintable Solana token must NOT pass RugCheck");

        let rug_freeze = fetch_rugcheck_audit(&clients, &base, sol_freezable).await;
        assert!(!rug_freeze.passed, "freezable/danger Solana token must NOT pass RugCheck");

        let gp_closed = fetch_goplus_audit(&clients, &base, "56", bsc_closed_src).await;
        assert!(!gp_closed.passed, "unverified closed-source contract must fail GoPlus");

        let gp_notax = fetch_goplus_audit(&clients, &base, "56", bsc_missing_tax).await;
        assert!(!gp_notax.passed, "missing buy_tax/sell_tax must fail-closed in GoPlus");

        let gp_pause = fetch_goplus_audit(&clients, &base, "56", bsc_pausable).await;
        assert!(!gp_pause.passed, "transfer_pausable=1 must fail GoPlus");
    }

    #[test]
    fn test_meme_portfolio_recompute_and_mtm_handle_non_finite_values() {
        let mut port = MemeSniperPortfolio::new(500.0);
        port.open_positions.push(PaperMemePosition {
            id: "nan-pos".into(),
            chain: "solana".into(),
            token_address: "So11111111111111111111111111111111111111112".into(),
            symbol: "NAN".into(),
            name: "NaN Test".into(),
            entry_price_usd: 1.0,
            current_price_usd: 1e308,
            qty: 1e308,
            cost_usdt: 20.0,
            realized_usdt: 0.0,
            doubled_principal_out: false,
            quad_take_profit_done: false,
            peak_price_usd: 0.0,
            stop_loss_price_usd: f64::NAN,
            buy_tax_pct: 0.0,
            sell_tax_pct: 0.0,
            unrealized_pnl_usdt: 0.0,
            unrealized_pnl_pct: 0.0,
            dex_url: String::new(),
            opened_at_ms: 1_000,
        });
        port.recompute_equity();
        assert!(port.equity_usdt.is_finite(), "equity_usdt must remain finite");
        assert!(
            port.open_positions[0].unrealized_pnl_usdt.is_finite(),
            "unrealized_pnl_usdt must remain finite"
        );
        let events = port.mark_to_market(&HashMap::new(), &MemeSniperConfig::default(), 2_000);
        assert!(port.equity_usdt.is_finite(), "equity_usdt after MTM must remain finite");
        assert!(!events.is_empty() || port.open_positions.is_empty(), "NaN stop_loss must fail-safe close position");
    }

    #[tokio::test]
    async fn test_goplus_fail_closed_on_null_missing_non_string_and_high_risk_permissions() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        let addr_null_hp = "0x1000000000000000000000000000000000000001";
        let addr_num_hp = "0x1000000000000000000000000000000000000002";
        let addr_bool_pause = "0x1000000000000000000000000000000000000003";
        let addr_proxy = "0x1000000000000000000000000000000000000004";
        let addr_hidden_owner = "0x1000000000000000000000000000000000000005";
        let addr_mod_tax = "0x1000000000000000000000000000000000000006";
        let addr_selfdestruct = "0x1000000000000000000000000000000000000007";
        let addr_unlocked_lp = "0x1000000000000000000000000000000000000008";
        let addr_top10_conc = "0x1000000000000000000000000000000000000009";
        let addr_missing_proxy = "0x100000000000000000000000000000000000000b";
        let addr_unlocked_tag_lp = "0x100000000000000000000000000000000000000c";
        let addr_dex_pair_holder = "0x100000000000000000000000000000000000000d";
        let addr_clean = "0x100000000000000000000000000000000000000a";

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let contract = first_line
                    .split("contract_addresses=")
                    .nth(1)
                    .and_then(|s| s.split(&['&', ' '][..]).next())
                    .unwrap_or("");
                let fields = match contract {
                    c if c == addr_null_hp => {
                        r#"{"is_open_source":"1","is_honeypot":null,"cannot_buy":"0","cannot_sell_all":"0","owner_change_balance":"0","transfer_pausable":"0","is_mintable":"0","is_blacklisted":"0","is_proxy":"0","hidden_owner":"0","slippage_modifiable":"0","personal_slippage_modifiable":"0","selfdestruct":"0","buy_tax":"0.01","sell_tax":"0.01"}"#
                    }
                    c if c == addr_num_hp => {
                        r#"{"is_open_source":1,"is_honeypot":1,"cannot_buy":0,"cannot_sell_all":0,"owner_change_balance":0,"transfer_pausable":0,"is_mintable":0,"is_blacklisted":0,"is_proxy":0,"hidden_owner":0,"slippage_modifiable":0,"personal_slippage_modifiable":0,"selfdestruct":0,"buy_tax":0.01,"sell_tax":0.01}"#
                    }
                    c if c == addr_bool_pause => {
                        r#"{"is_open_source":true,"is_honeypot":false,"cannot_buy":false,"cannot_sell_all":false,"owner_change_balance":false,"transfer_pausable":true,"is_mintable":false,"is_blacklisted":false,"is_proxy":false,"hidden_owner":false,"slippage_modifiable":false,"personal_slippage_modifiable":false,"selfdestruct":false,"buy_tax":"0.01","sell_tax":"0.01"}"#
                    }
                    c if c == addr_proxy => {
                        r#"{"is_open_source":"1","is_honeypot":"0","cannot_buy":"0","cannot_sell_all":"0","owner_change_balance":"0","transfer_pausable":"0","is_mintable":"0","is_blacklisted":"0","is_proxy":"1","hidden_owner":"0","slippage_modifiable":"0","personal_slippage_modifiable":"0","selfdestruct":"0","buy_tax":"0.01","sell_tax":"0.01"}"#
                    }
                    c if c == addr_hidden_owner => {
                        r#"{"is_open_source":"1","is_honeypot":"0","cannot_buy":"0","cannot_sell_all":"0","owner_change_balance":"0","transfer_pausable":"0","is_mintable":"0","is_blacklisted":"0","is_proxy":"0","hidden_owner":"1","slippage_modifiable":"0","personal_slippage_modifiable":"0","selfdestruct":"0","buy_tax":"0.01","sell_tax":"0.01"}"#
                    }
                    c if c == addr_mod_tax => {
                        r#"{"is_open_source":"1","is_honeypot":"0","cannot_buy":"0","cannot_sell_all":"0","owner_change_balance":"0","transfer_pausable":"0","is_mintable":"0","is_blacklisted":"0","is_proxy":"0","hidden_owner":"0","slippage_modifiable":"0","personal_slippage_modifiable":"1","selfdestruct":"0","buy_tax":"0.01","sell_tax":"0.01"}"#
                    }
                    c if c == addr_selfdestruct => {
                        r#"{"is_open_source":"1","is_honeypot":"0","cannot_buy":"0","cannot_sell_all":"0","owner_change_balance":"0","transfer_pausable":"0","is_mintable":"0","is_blacklisted":"0","is_proxy":"0","hidden_owner":"0","slippage_modifiable":"0","personal_slippage_modifiable":"0","selfdestruct":"1","buy_tax":"0.01","sell_tax":"0.01"}"#
                    }
                    c if c == addr_unlocked_lp => {
                        r#"{"is_open_source":"1","is_honeypot":"0","cannot_buy":"0","cannot_sell_all":"0","owner_change_balance":"0","transfer_pausable":"0","is_mintable":"0","is_blacklisted":"0","is_proxy":"0","hidden_owner":"0","slippage_modifiable":"0","personal_slippage_modifiable":"0","selfdestruct":"0","buy_tax":"0.01","sell_tax":"0.01","lp_holders":[{"address":"0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","percent":"0.95","is_locked":0}]}"#
                    }
                    c if c == addr_top10_conc => {
                        r#"{"is_open_source":"1","is_honeypot":"0","cannot_buy":"0","cannot_sell_all":"0","owner_change_balance":"0","transfer_pausable":"0","is_mintable":"0","is_blacklisted":"0","is_proxy":"0","hidden_owner":"0","slippage_modifiable":"0","personal_slippage_modifiable":"0","selfdestruct":"0","buy_tax":"0.01","sell_tax":"0.01","holders":[{"address":"0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","percent":"0.65","is_locked":0}]}"#
                    }
                    c if c == addr_missing_proxy => {
                        r#"{"is_open_source":"1","is_honeypot":"0","cannot_buy":"0","cannot_sell_all":"0","owner_change_balance":"0","transfer_pausable":"0","is_mintable":"0","is_blacklisted":"0","hidden_owner":"0","slippage_modifiable":"0","personal_slippage_modifiable":"0","selfdestruct":"0","buy_tax":"0.01","sell_tax":"0.01"}"#
                    }
                    c if c == addr_unlocked_tag_lp => {
                        r#"{"is_open_source":"1","is_honeypot":"0","cannot_buy":"0","cannot_sell_all":"0","owner_change_balance":"0","transfer_pausable":"0","is_mintable":"0","is_blacklisted":"0","is_proxy":"0","hidden_owner":"0","slippage_modifiable":"0","personal_slippage_modifiable":"0","selfdestruct":"0","buy_tax":"0.01","sell_tax":"0.01","lp_holders":[{"address":"0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","tag":"LP Unlocked","percent":"0.99","is_locked":0}]}"#
                    }
                    c if c == addr_dex_pair_holder => {
                        r#"{"is_open_source":"1","is_honeypot":"0","cannot_buy":"0","cannot_sell_all":"0","owner_change_balance":"0","transfer_pausable":"0","is_mintable":"0","is_blacklisted":"0","is_proxy":"0","hidden_owner":"0","slippage_modifiable":"0","personal_slippage_modifiable":"0","selfdestruct":"0","buy_tax":"0.01","sell_tax":"0.01","dex":[{"pair":"0xdddddddddddddddddddddddddddddddddddddddd","liquidity_type":"UniV2"}],"lp_holders":[{"address":"0x000000000000000000000000000000000000dead","percent":"0.99","is_locked":1}],"holders":[{"address":"0xdddddddddddddddddddddddddddddddddddddddd","tag":"","percent":"0.65","is_locked":0}]}"#
                    }
                    _ => {
                        r#"{"is_open_source":"1","is_honeypot":"0","cannot_buy":"0","cannot_sell_all":"0","owner_change_balance":"0","transfer_pausable":"0","is_mintable":"0","is_blacklisted":"0","is_proxy":"0","hidden_owner":"0","slippage_modifiable":"0","personal_slippage_modifiable":"0","selfdestruct":"0","buy_tax":"0.01","sell_tax":"0.01","lp_holders":[{"address":"0x000000000000000000000000000000000000dead","percent":"0.99","is_locked":1}],"holders":[{"address":"0x000000000000000000000000000000000000dead","percent":"0.50","is_locked":1},{"address":"0xcccccccccccccccccccccccccccccccccccccccc","percent":"0.08","is_locked":0}]}"#
                    }
                };
                let body = format!(r#"{{"code":1,"result":{{"{contract}":{fields}}}}}"#);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let base = format!("http://{addr}");
        let clients = ONCHAIN_SCAN_HTTP_POOL
            .get_or_build(&ProxyMode::DirectFirstAuto, Duration::from_secs(2), None)
            .expect("clients");

        for (label, c) in [
            ("null is_honeypot", addr_null_hp),
            ("numeric is_honeypot=1", addr_num_hp),
            ("boolean transfer_pausable=true", addr_bool_pause),
            ("is_proxy=1", addr_proxy),
            ("hidden_owner=1", addr_hidden_owner),
            ("personal_slippage_modifiable=1", addr_mod_tax),
            ("selfdestruct=1", addr_selfdestruct),
            ("unlocked LP", addr_unlocked_lp),
            ("LP Unlocked tag must NOT count as locked", addr_unlocked_tag_lp),
            ("top10 holder concentration >= 50%", addr_top10_conc),
            ("missing is_proxy field", addr_missing_proxy),
        ] {
            let audit = fetch_goplus_audit(&clients, &base, "56", c).await;
            assert!(
                !audit.passed,
                "GoPlus must fail-closed on {label}, got passed=true flags={:?}",
                audit.risk_flags
            );
        }

        let dex_holder_ok = fetch_goplus_audit(&clients, &base, "56", addr_dex_pair_holder).await;
        assert!(
            dex_holder_ok.passed,
            "DEX pair holding >= 50% supply must not trigger whale concentration false positive, got flags={:?}",
            dex_holder_ok.risk_flags
        );

        let clean = fetch_goplus_audit(&clients, &base, "56", addr_clean).await;
        assert!(
            clean.passed,
            "clean GoPlus contract with locked LP & burn holder must pass, got flags={:?}",
            clean.risk_flags
        );
    }

    #[tokio::test]
    async fn test_rugcheck_strict_score_warn_risks_and_token2022_transfer_fee() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        let mint_high_score = "HighScore1111111111111111111111111111111111";
        let mint_warn_lp = "WarnLpUn1ocked11111111111111111111111111111";
        let mint_warn_conc = "WarnTopHo1der111111111111111111111111111111";
        let mint_fee_15 = "Fee15Pct11111111111111111111111111111111111";
        let mint_fee_5_auth = "Fee5Auth11111111111111111111111111111111111";
        let mint_non_xfer = "NonXfer111111111111111111111111111111111111";
        let mint_non_xfer_obj = "NonXferObj111111111111111111111111111111111";
        let mint_perm_del = "PermDel111111111111111111111111111111111111";
        let mint_xfer_hook = "XferHook11111111111111111111111111111111111";
        let mint_info_imm = "InfoImmut1111111111111111111111111111111111";
        let mint_clean = "C1eanSo111111111111111111111111111111111111";

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let body = if first_line.contains(mint_high_score) {
                    r#"{"score":1800,"score_normalised":45,"risks":[]}"#.to_string()
                } else if first_line.contains(mint_warn_lp) {
                    r#"{"score":300,"score_normalised":12,"risks":[{"name":"LP Unlocked","level":"warn"}]}"#.to_string()
                } else if first_line.contains(mint_warn_conc) {
                    r#"{"score":300,"score_normalised":12,"risks":[{"name":"Top 10 holders high ownership","level":"warn"}]}"#.to_string()
                } else if first_line.contains(mint_fee_15) {
                    r#"{"score":100,"score_normalised":5,"risks":[],"transferFee":{"pct":15.0,"authority":"11111111111111111111111111111111"},"token_extensions":{"transferFeeConfig":{"newerTransferFee":{"transferFeeBasisPoints":1500}}}}"#.to_string()
                } else if first_line.contains(mint_fee_5_auth) {
                    r#"{"score":100,"score_normalised":5,"risks":[],"transferFee":{"pct":5.0,"authority":"2apBGMsS6ti9RyF5TwQTDswXBWskiJP2LD4cUEDqYJjk"},"token_extensions":{"transferFeeConfig":{"transferFeeConfigAuthority":"2apBGMsS6ti9RyF5TwQTDswXBWskiJP2LD4cUEDqYJjk","newerTransferFee":{"transferFeeBasisPoints":500}}}}"#.to_string()
                } else if first_line.contains(mint_non_xfer) {
                    r#"{"score":100,"score_normalised":5,"risks":[],"token_extensions":{"nonTransferable":true}}"#.to_string()
                } else if first_line.contains(mint_non_xfer_obj) {
                    r#"{"score":100,"score_normalised":5,"risks":[],"token_extensions":{"nonTransferable":{}}}"#.to_string()
                } else if first_line.contains(mint_perm_del) {
                    r#"{"score":100,"score_normalised":5,"risks":[],"token_extensions":{"permanentDelegate":{"delegate":"2apBGMsS6ti9RyF5TwQTDswXBWskiJP2LD4cUEDqYJjk"}}}"#.to_string()
                } else if first_line.contains(mint_xfer_hook) {
                    r#"{"score":100,"score_normalised":5,"risks":[],"token_extensions":{"transferHook":{"programId":"HookProg11111111111111111111111111111111111"}}}"#.to_string()
                } else if first_line.contains(mint_info_imm) {
                    r#"{"score":100,"score_normalised":5,"risks":[{"name":"Immutable metadata","description":"This mint has disabled freeze authority","level":"info"}]}"#.to_string()
                } else {
                    r#"{"score":100,"score_normalised":5,"risks":[],"transferFee":{"pct":0,"authority":"11111111111111111111111111111111"}}"#.to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let base = format!("http://{addr}");
        let clients = ONCHAIN_SCAN_HTTP_POOL
            .get_or_build(&ProxyMode::DirectFirstAuto, Duration::from_secs(2), None)
            .expect("clients");

        assert!(!fetch_rugcheck_audit(&clients, &base, mint_high_score).await.passed);
        assert!(!fetch_rugcheck_audit(&clients, &base, mint_warn_lp).await.passed);
        assert!(!fetch_rugcheck_audit(&clients, &base, mint_warn_conc).await.passed);

        let fee15 = fetch_rugcheck_audit(&clients, &base, mint_fee_15).await;
        assert!((fee15.buy_tax_pct - 15.0).abs() < 1e-6);
        assert!((fee15.sell_tax_pct - 15.0).abs() < 1e-6);
        assert!(!fee15.passed, "15% Token-2022 transfer fee must fail audit");

        let fee5_auth = fetch_rugcheck_audit(&clients, &base, mint_fee_5_auth).await;
        assert!((fee5_auth.buy_tax_pct - 5.0).abs() < 1e-6);
        assert!(!fee5_auth.passed, "mutable Token-2022 transferFeeConfigAuthority must fail audit");

        let non_xfer = fetch_rugcheck_audit(&clients, &base, mint_non_xfer).await;
        assert!(non_xfer.is_honeypot && !non_xfer.passed, "nonTransferable Token-2022 must fail");

        let non_xfer_obj = fetch_rugcheck_audit(&clients, &base, mint_non_xfer_obj).await;
        assert!(non_xfer_obj.is_honeypot && !non_xfer_obj.passed, "object nonTransferable Token-2022 must fail");

        assert!(!fetch_rugcheck_audit(&clients, &base, mint_perm_del).await.passed, "permanentDelegate Token-2022 must fail");
        assert!(!fetch_rugcheck_audit(&clients, &base, mint_xfer_hook).await.passed, "transferHook Token-2022 must fail");

        let info_imm = fetch_rugcheck_audit(&clients, &base, mint_info_imm).await;
        assert!(info_imm.passed, "info-level immutable/disabled mint notice must NOT false-positive, got flags={:?}", info_imm.risk_flags);

        assert!(fetch_rugcheck_audit(&clients, &base, mint_clean).await.passed);
    }

    #[tokio::test]
    async fn test_dexscreener_chain_isolation_quote_token_zero_price_and_fdv_alignment() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let mint_good = "GoodSo1Mint11111111111111111111111111111111";
        let mint_zero_fdv = "ZeroFdvMint11111111111111111111111111111111";
        let mint_unrequested = "UnreqSo111111111111111111111111111111111111";

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let body = if first_line.contains("/token-boosts/") {
                    format!(
                        r#"[{{"chainId":"solana","tokenAddress":"{mint_good}"}},{{"chainId":"solana","tokenAddress":"{mint_zero_fdv}"}}]"#
                    )
                } else if first_line.contains("/token-profiles/") {
                    "[]".to_string()
                } else if first_line.contains("/tokens/v1/solana/") {
                    format!(
                        r#"[
                            {{"chainId":"ethereum","pairAddress":"WrongChain","url":"https://dexscreener.com/ethereum/1","baseToken":{{"address":"{mint_good}","symbol":"GOOD","name":"Good"}},"priceUsd":"999.0","liquidity":{{"usd":900000}},"fdv":300000,"volume":{{"h1":100000}},"txns":{{"m5":{{"buys":10,"sells":2}},"h1":{{"buys":50,"sells":20}}}}}},
                            {{"chainId":"solana","pairAddress":"QuoteLeak","url":"https://dexscreener.com/solana/2","baseToken":{{"address":"{mint_unrequested}","symbol":"UNREQ","name":"Unrequested"}},"quoteToken":{{"address":"{mint_good}"}},"priceUsd":"1.0","liquidity":{{"usd":800000}},"fdv":300000,"volume":{{"h1":100000}},"txns":{{"m5":{{"buys":10,"sells":2}},"h1":{{"buys":50,"sells":20}}}}}},
                            {{"chainId":"solana","pairAddress":"ZeroPriceBigLiq","url":"https://dexscreener.com/solana/3","baseToken":{{"address":"{mint_good}","symbol":"GOOD","name":"Good"}},"priceUsd":"0","liquidity":{{"usd":500000}},"fdv":300000,"volume":{{"h1":100000}},"txns":{{"m5":{{"buys":10,"sells":2}},"h1":{{"buys":50,"sells":20}}}}}},
                            {{"chainId":"solana","pairAddress":"ValidPool","url":"https://dexscreener.com/solana/4","baseToken":{{"address":"{mint_good}","symbol":"GOOD","name":"Good"}},"priceUsd":"0.05","liquidity":{{"usd":60000}},"fdv":300000,"volume":{{"h1":100000}},"txns":{{"m5":{{"buys":15,"sells":5}},"h1":{{"buys":60,"sells":25}}}}}},
                            {{"chainId":"solana","pairAddress":"ZeroFdvPool","url":"https://dexscreener.com/solana/5","baseToken":{{"address":"{mint_zero_fdv}","symbol":"ZFDV","name":"ZeroFdv"}},"priceUsd":"0.02","liquidity":{{"usd":60000}},"fdv":0,"volume":{{"h1":100000}},"txns":{{"m5":{{"buys":15,"sells":5}},"h1":{{"buys":60,"sells":25}}}}}}
                        ]"#
                    )
                } else {
                    r#"{"score":10,"score_normalised":1,"risks":[]}"#.to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let base = format!("http://{addr}");
        let cfg = MemeSniperConfig::default();
        let cands = scan_golden_dogs_with_base_urls(
            OnchainChain::Solana,
            &cfg,
            1_700_010_000_000,
            &base,
            &base,
            &base,
        )
        .await
        .expect("scan ok");

        assert_eq!(
            cands.len(),
            1,
            "expected only ValidPool for mint_good (excluding wrong chain, quote leak, zero-price overwrite, and fdv==0), got: {:?}",
            cands.iter().map(|c| (&c.symbol, c.price_usd, c.fdv_usd)).collect::<Vec<_>>()
        );
        assert_eq!(cands[0].token_address, mint_good);
        assert!((cands[0].price_usd - 0.05).abs() < 1e-9);

        // fetch_token_prices_usd must also reject wrong chainId & unrequested baseToken
        let pmap = fetch_token_prices_usd_with_base_url(
            &[("solana".into(), mint_good.into())],
            &base,
        )
        .await;
        assert!((pmap.get(&chain_address_key("solana", mint_good)).copied().unwrap_or(0.0) - 0.05).abs() < 1e-9);
        assert!(!pmap.contains_key(&chain_address_key("solana", mint_unrequested)));

        // mark_to_market must NOT fall back to bare address keys (cross-chain isolation)
        let mut port = MemeSniperPortfolio::new(500.0);
        let mut bsc_cand = sample_sandbox_candidates(1_000_000)[1].clone();
        bsc_cand.chain = "bsc".into();
        bsc_cand.token_address = "0x4444444444444444444444444444444444444444".into();
        bsc_cand.price_usd = 1.0;
        let pos = port.snipe_buy(&bsc_cand, &cfg, 1_000_000).expect("snipe");
        let mut bare_price_map = HashMap::new();
        bare_price_map.insert("0x4444444444444444444444444444444444444444".to_string(), 9.99);
        port.mark_to_market(&bare_price_map, &cfg, 1_010_000);
        assert!(
            (port.open_positions[0].current_price_usd - pos.current_price_usd).abs() < 1e-9,
            "mark_to_market must ignore bare address keys without chain prefix"
        );
    }

    #[tokio::test]
    async fn test_collect_audit_join_set_propagates_all_task_panics_instead_of_empty() {
        let mut js: tokio::task::JoinSet<GoldenDogCandidate> = tokio::task::JoinSet::new();
        js.spawn(async move {
            panic!("simulated audit panic");
        });
        let err = collect_audit_join_set(&mut js)
            .await
            .expect_err("all-panicked join_set must return Err instead of empty Vec");
        assert!(
            err.contains("审计子任务异常中断"),
            "expected structured panic error message, got: {err}"
        );
    }

    #[tokio::test]
    async fn test_onchain_429_aborts_remaining_chunks_and_reports_backoff() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let tokens_hits = Arc::new(AtomicUsize::new(0));
        let tokens_hits_c = tokens_hits.clone();

        // Generate 30 valid Solana base58 addresses so chunks(25) produces 2 chunks
        let b58: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
        let mints: Vec<String> = (0..30)
            .map(|i| {
                let c1 = b58[i / b58.len()] as char;
                let c2 = b58[i % b58.len()] as char;
                format!("So11111111111111111111111111111111111111{c1}{c2}")
            })
            .collect();
        let boost_items: Vec<Value> = mints
            .iter()
            .map(|m| serde_json::json!({ "chainId": "solana", "tokenAddress": m }))
            .collect();
        let boosts_json = serde_json::to_string(&boost_items).unwrap();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let th = tokens_hits_c.clone();
                let bj = boosts_json.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    let line = raw.lines().next().unwrap_or("");
                    if line.contains("/token-boosts/") {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bj}",
                            bj.len()
                        );
                        let _ = s.write_all(resp.as_bytes()).await;
                    } else if line.contains("/token-profiles/") {
                        let body = "[]";
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = s.write_all(resp.as_bytes()).await;
                    } else if line.contains("/tokens/v1/") {
                        th.fetch_add(1, Ordering::SeqCst);
                        let body = r#"{"error":"rate limited"}"#;
                        let resp = format!(
                            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 45\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = s.write_all(resp.as_bytes()).await;
                    }
                });
            }
        });

        let base = format!("http://{addr}");
        let cfg = MemeSniperConfig::default();
        let outcome = scan_golden_dogs_with_report_and_proxy(
            OnchainChain::Solana,
            &cfg,
            1_700_020_000_000,
            &base,
            &base,
            &base,
            &ProxyMode::DirectFirstAuto,
        )
        .await;
        assert_eq!(outcome.rate_limited_retry_secs, Some(45));
        let err = outcome.result.expect_err("429 on tokens/v1 must error");
        assert!(err.contains("429"), "expected 429 error detail, got: {err}");
        assert_eq!(
            tokens_hits.load(Ordering::SeqCst),
            1,
            "429 on chunk 1 must abort remaining chunks instead of hammering chunk 2"
        );

        let mtm_res = fetch_token_prices_usd_with_report_and_proxy(
            &[
                ("solana".into(), mints[0].clone()),
                ("solana".into(), mints[1].clone()),
            ],
            &base,
            &ProxyMode::DirectFirstAuto,
        )
        .await;
        assert_eq!(mtm_res.rate_limited_retry_secs, Some(45));
        assert!(mtm_res.prices.is_empty());
        assert_eq!(mtm_res.missing_keys.len(), 2);
    }

    #[tokio::test]
    async fn test_onchain_dex_url_sanitization_enforces_external_allowlist_and_url_parse() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let mint_evil = "EvixSo1Mint11111111111111111111111111111111";
        let mint_cred = "CredSo1Mint11111111111111111111111111111111";
        let mint_ws = "WsSo1Mint1111111111111111111111111111111111";
        let mint_gmgn = "GmgnSo1Mint11111111111111111111111111111111";

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let body = if first_line.contains("/token-boosts/") {
                    format!(
                        r#"[{{"chainId":"solana","tokenAddress":"{mint_evil}"}},{{"chainId":"solana","tokenAddress":"{mint_cred}"}},{{"chainId":"solana","tokenAddress":"{mint_ws}"}},{{"chainId":"solana","tokenAddress":"{mint_gmgn}"}}]"#
                    )
                } else if first_line.contains("/token-profiles/") {
                    "[]".to_string()
                } else if first_line.contains("/tokens/v1/solana/") {
                    format!(
                        r#"[
                            {{"chainId":"solana","pairAddress":"EvilPair","url":"https://evil.example.com/phish","baseToken":{{"address":"{mint_evil}","symbol":"EVIL","name":"Evil"}},"priceUsd":"0.05","liquidity":{{"usd":60000}},"fdv":300000,"volume":{{"h1":100000}},"txns":{{"m5":{{"buys":15,"sells":5}},"h1":{{"buys":60,"sells":25}}}}}},
                            {{"chainId":"solana","pairAddress":"CredPair","url":"https://user:pass@dexscreener.com/solana/cred","baseToken":{{"address":"{mint_cred}","symbol":"CRED","name":"Cred"}},"priceUsd":"0.05","liquidity":{{"usd":60000}},"fdv":300000,"volume":{{"h1":100000}},"txns":{{"m5":{{"buys":15,"sells":5}},"h1":{{"buys":60,"sells":25}}}}}},
                            {{"chainId":"solana","pairAddress":"WsPair","url":"https://dexscreener.com/\nsolana/ws","baseToken":{{"address":"{mint_ws}","symbol":"WSURL","name":"WsUrl"}},"priceUsd":"0.05","liquidity":{{"usd":60000}},"fdv":300000,"volume":{{"h1":100000}},"txns":{{"m5":{{"buys":15,"sells":5}},"h1":{{"buys":60,"sells":25}}}}}},
                            {{"chainId":"solana","pairAddress":"GmgnPair","url":"https://gmgn.ai/sol/token/good","baseToken":{{"address":"{mint_gmgn}","symbol":"GMGN","name":"Gmgn"}},"priceUsd":"0.05","liquidity":{{"usd":60000}},"fdv":300000,"volume":{{"h1":100000}},"txns":{{"m5":{{"buys":15,"sells":5}},"h1":{{"buys":60,"sells":25}}}}}}
                        ]"#
                    )
                } else {
                    r#"{"score":10,"score_normalised":1,"risks":[]}"#.to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let base = format!("http://{addr}");
        let cfg = MemeSniperConfig::default();
        let cands = scan_golden_dogs_with_base_urls(
            OnchainChain::Solana,
            &cfg,
            1_700_010_000_000,
            &base,
            &base,
            &base,
        )
        .await
        .expect("scan ok");

        let find_url = |addr: &str| {
            cands
                .iter()
                .find(|c| c.token_address == addr)
                .map(|c| c.dex_url.clone())
                .expect("candidate present")
        };
        assert_eq!(find_url(mint_evil), "");
        assert_eq!(find_url(mint_cred), "");
        assert_eq!(find_url(mint_ws), "");
        assert_eq!(find_url(mint_gmgn), "https://gmgn.ai/sol/token/good");

        let mut port = MemeSniperPortfolio::new(500.0);
        let mut forged = sample_sandbox_candidates(1_000_000)[0].clone();
        forged.dex_url = "https://evil.example.com/phish".into();
        let pos = port.snipe_buy(&forged, &cfg, 1_000_000).expect("snipe");
        assert_eq!(pos.dex_url, "");
    }

    #[tokio::test]
    async fn test_issue_542_mtm_price_fetch_surfaces_proxy_and_http_errors() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let bad_proxy = ProxyMode::CustomProxy {
            url: "://invalid-proxy-url".into(),
        };
        let proxy_err_res = fetch_token_prices_usd_with_report_and_proxy(
            &[("solana".into(), "So11111111111111111111111111111111111111112".into())],
            "http://127.0.0.1:9",
            &bad_proxy,
        )
        .await;
        assert!(
            proxy_err_res.error.is_some(),
            "invalid proxy config must surface error in MtmPriceFetchResult"
        );
        assert_eq!(proxy_err_res.missing_keys.len(), 1);

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf).await;
                let resp = "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 3\r\nConnection: close\r\n\r\nbad";
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        let http_err_res = fetch_token_prices_usd_with_report_and_proxy(
            &[("solana".into(), "So11111111111111111111111111111111111111112".into())],
            &format!("http://{addr}"),
            &ProxyMode::DirectFirstAuto,
        )
        .await;
        assert!(
            http_err_res
                .error
                .as_deref()
                .is_some_and(|e| e.contains("502")),
            "HTTP 502 must surface error in MtmPriceFetchResult, got: {:?}",
            http_err_res.error
        );
    }

    #[test]
    fn test_ladder_4x_tp_peak_trailing_stop_and_chip_health_scoring() {
        let mut portfolio = MemeSniperPortfolio::new(1000.0);
        let cfg = MemeSniperConfig {
            double_take_half: true,
            stop_loss_pct: 35.0,
            ..Default::default()
        };
        let mut cand = sample_sandbox_candidates(1_000)
            .into_iter()
            .find(|c| c.audit.passed)
            .expect("sandbox candidate");
        cand.price_usd = 1.0;
        cand.audit.buy_tax_pct = 0.0;
        cand.audit.sell_tax_pct = 0.0;

        portfolio.snipe_buy(&cand, &cfg, 1_000).expect("snipe");
        let key = chain_address_key(&cand.chain, &cand.token_address);

        let mut pmap = HashMap::new();
        pmap.insert(key.clone(), 2.2);
        let ev1 = portfolio.mark_to_market(&pmap, &cfg, 2_000);
        assert!(ev1.iter().any(|e| e.contains("翻倍出本")));
        assert!(portfolio.open_positions[0].doubled_principal_out);

        pmap.insert(key.clone(), 5.0);
        let ev2 = portfolio.mark_to_market(&pmap, &cfg, 3_000);
        assert!(ev2.iter().any(|e| e.contains("4倍阶梯止盈")));
        assert!(portfolio.open_positions[0].quad_take_profit_done);
        assert!((portfolio.open_positions[0].stop_loss_price_usd - 3.5).abs() < 0.05);

        pmap.insert(key.clone(), 3.4);
        let ev3 = portfolio.mark_to_market(&pmap, &cfg, 4_000);
        assert!(portfolio.open_positions.is_empty());
        assert_eq!(portfolio.closed_trades.len(), 1);
        assert!(portfolio.closed_trades[0].pnl_usdt > 50.0);
        assert!(!ev3.is_empty());

        let mut audit = MemeSecurityAudit {
            provider: "GoPlus".into(),
            passed: true,
            ..Default::default()
        };
        let (bad_score, _, bad_reasons) = score_golden_dog(
            10_000.0,
            2_000_000.0,
            20_000.0,
            4,
            16,
            30,
            25,
            20.0,
            2.0,
            &mut audit,
        );
        assert!(bad_reasons.iter().any(|r| r.contains("池子/市值比过低")));
        assert!(bad_reasons.iter().any(|r| r.contains("5m集中砸盘")));
        assert!(bad_score < 70);
    }

    #[tokio::test]
    async fn test_issue_607_goplus_and_rugcheck_missing_fields_fail_closed_and_limit_concurrency() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        let gp_missing_holders = "0x4000000000000000000000000000000000000001";
        let gp_null_lp = "0x4000000000000000000000000000000000000002";
        let gp_empty_lp_no_dex = "0x4000000000000000000000000000000000000003";
        let gp_zero_pct_lp = "0x4000000000000000000000000000000000000004";
        let gp_cl_v3_empty_lp = "0x4000000000000000000000000000000000000005";

        let rug_unscored_stub = "StubUnscored1111111111111111111111111111111";
        let rug_top_mint_auth = "TopMintAuth11111111111111111111111111111111";
        let rug_top_freeze_auth = "TopFreezeAuth111111111111111111111111111111";
        let rug_market_lp_unlocked = "MarketLpUn1ock11111111111111111111111111111";

        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight = Arc::new(AtomicUsize::new(0));
        let in_flight_c = in_flight.clone();
        let max_in_flight_c = max_in_flight.clone();

        let b58: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
        let conc_mints: Vec<String> = (0..12)
            .map(|i| {
                let c1 = b58[i / b58.len()] as char;
                let c2 = b58[i % b58.len()] as char;
                format!("ConcSo1Mint111111111111111111111111111111{c1}{c2}")
            })
            .collect();
        let boost_items: Vec<Value> = conc_mints
            .iter()
            .map(|m| serde_json::json!({ "chainId": "solana", "tokenAddress": m }))
            .collect();
        let boosts_json = serde_json::to_string(&boost_items).unwrap();
        let tokens_items: Vec<Value> = conc_mints
            .iter()
            .enumerate()
            .map(|(i, m)| {
                serde_json::json!({
                    "chainId": "solana",
                    "pairAddress": format!("Pair{i}"),
                    "url": "https://dexscreener.com/solana/pair",
                    "baseToken": { "address": m, "symbol": format!("T{i}"), "name": format!("Token {i}") },
                    "priceUsd": "0.05",
                    "liquidity": { "usd": 80000 },
                    "fdv": 300000,
                    "volume": { "h1": 120000 },
                    "txns": { "m5": { "buys": 10, "sells": 2 }, "h1": { "buys": 60, "sells": 20 } }
                })
            })
            .collect();
        let tokens_json = serde_json::to_string(&tokens_items).unwrap();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let in_f = in_flight_c.clone();
                let max_f = max_in_flight_c.clone();
                let bj = boosts_json.clone();
                let tj = tokens_json.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let body = if first_line.contains("contract_addresses=") {
                        let contract = first_line
                            .split("contract_addresses=")
                            .nth(1)
                            .and_then(|v| v.split(&['&', ' '][..]).next())
                            .unwrap_or("");
                        let fields = match contract {
                            c if c == gp_missing_holders => {
                                r#"{"is_open_source":"1","is_honeypot":"0","cannot_buy":"0","cannot_sell_all":"0","owner_change_balance":"0","transfer_pausable":"0","is_mintable":"0","is_blacklisted":"0","is_proxy":"0","hidden_owner":"0","slippage_modifiable":"0","personal_slippage_modifiable":"0","selfdestruct":"0","buy_tax":"0.01","sell_tax":"0.01","lp_holders":[{"address":"0x000000000000000000000000000000000000dead","percent":"0.99","is_locked":1}]}"#
                            }
                            c if c == gp_null_lp => {
                                r#"{"is_open_source":"1","is_honeypot":"0","cannot_buy":"0","cannot_sell_all":"0","owner_change_balance":"0","transfer_pausable":"0","is_mintable":"0","is_blacklisted":"0","is_proxy":"0","hidden_owner":"0","slippage_modifiable":"0","personal_slippage_modifiable":"0","selfdestruct":"0","buy_tax":"0.01","sell_tax":"0.01","lp_holders":null,"holders":[{"address":"0xcccccccccccccccccccccccccccccccccccccccc","percent":"0.05","is_locked":0}]}"#
                            }
                            c if c == gp_empty_lp_no_dex => {
                                r#"{"is_open_source":"1","is_honeypot":"0","cannot_buy":"0","cannot_sell_all":"0","owner_change_balance":"0","transfer_pausable":"0","is_mintable":"0","is_blacklisted":"0","is_proxy":"0","hidden_owner":"0","slippage_modifiable":"0","personal_slippage_modifiable":"0","selfdestruct":"0","buy_tax":"0.01","sell_tax":"0.01","lp_holders":[],"holders":[{"address":"0xcccccccccccccccccccccccccccccccccccccccc","percent":"0.05","is_locked":0}]}"#
                            }
                            c if c == gp_zero_pct_lp => {
                                r#"{"is_open_source":"1","is_honeypot":"0","cannot_buy":"0","cannot_sell_all":"0","owner_change_balance":"0","transfer_pausable":"0","is_mintable":"0","is_blacklisted":"0","is_proxy":"0","hidden_owner":"0","slippage_modifiable":"0","personal_slippage_modifiable":"0","selfdestruct":"0","buy_tax":"0.01","sell_tax":"0.01","lp_holders":[{"address":"0x000000000000000000000000000000000000dead","is_locked":1}],"holders":[{"address":"0xcccccccccccccccccccccccccccccccccccccccc","percent":"0.05","is_locked":0}]}"#
                            }
                            _ => {
                                r#"{"is_open_source":"1","is_honeypot":"0","cannot_buy":"0","cannot_sell_all":"0","owner_change_balance":"0","transfer_pausable":"0","is_mintable":"0","is_blacklisted":"0","is_proxy":"0","hidden_owner":"0","slippage_modifiable":"0","personal_slippage_modifiable":"0","selfdestruct":"0","buy_tax":"0.01","sell_tax":"0.01","dex":[{"liquidity_type":"UniV3"}],"lp_holders":[],"holders":[{"address":"0xcccccccccccccccccccccccccccccccccccccccc","percent":"0.05","is_locked":0}]}"#
                            }
                        };
                        format!(r#"{{"code":1,"result":{{"{contract}":{fields}}}}}"#)
                    } else if first_line.contains("/token-boosts/") {
                        bj
                    } else if first_line.contains("/token-profiles/") {
                        "[]".to_string()
                    } else if first_line.contains("/tokens/v1/solana/") {
                        tj
                    } else if first_line.contains(rug_unscored_stub) {
                        r#"{"risks":[]}"#.to_string()
                    } else if first_line.contains(rug_top_mint_auth) {
                        r#"{"score":50,"score_normalised":2,"risks":[],"mintAuthority":"2apBGMsS6ti9RyF5TwQTDswXBWskiJP2LD4cUEDqYJjk"}"#.to_string()
                    } else if first_line.contains(rug_top_freeze_auth) {
                        r#"{"score":50,"score_normalised":2,"risks":[],"freezeAuthority":"2apBGMsS6ti9RyF5TwQTDswXBWskiJP2LD4cUEDqYJjk"}"#.to_string()
                    } else if first_line.contains(rug_market_lp_unlocked) {
                        r#"{"score":50,"score_normalised":2,"risks":[],"markets":[{"lp":{"lpLockedPct":12.5}}]}"#.to_string()
                    } else {
                        let cur = in_f.fetch_add(1, Ordering::SeqCst) + 1;
                        max_f.fetch_max(cur, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(60)).await;
                        in_f.fetch_sub(1, Ordering::SeqCst);
                        r#"{"score":50,"score_normalised":2,"risks":[]}"#.to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let base = format!("http://{addr}");
        let clients = ONCHAIN_SCAN_HTTP_POOL
            .get_or_build(&ProxyMode::DirectFirstAuto, Duration::from_secs(2), None)
            .expect("clients");

        for (label, c) in [
            ("missing holders", gp_missing_holders),
            ("null lp_holders", gp_null_lp),
            ("empty lp_holders without is_in_dex", gp_empty_lp_no_dex),
            ("zero total_lp_pct", gp_zero_pct_lp),
        ] {
            let audit = fetch_goplus_audit(&clients, &base, "56", c).await;
            assert!(!audit.passed, "GoPlus must fail-closed on {label}, flags={:?}", audit.risk_flags);
        }
        assert!(
            fetch_goplus_audit(&clients, &base, "56", gp_cl_v3_empty_lp).await.passed,
            "UniV3 concentrated liquidity pool with empty lp_holders and safe holders should pass"
        );

        for (label, mint) in [
            ("unscored empty stub", rug_unscored_stub),
            ("top-level mintAuthority", rug_top_mint_auth),
            ("top-level freezeAuthority", rug_top_freeze_auth),
            ("markets[].lp.lpLockedPct < 50%", rug_market_lp_unlocked),
        ] {
            let audit = fetch_rugcheck_audit(&clients, &base, mint).await;
            assert!(!audit.passed, "RugCheck must fail-closed on {label}, flags={:?}", audit.risk_flags);
        }

        let cfg = MemeSniperConfig::default();
        let cands = scan_golden_dogs_with_base_urls(
            OnchainChain::Solana,
            &cfg,
            1_750_000_000_000,
            &base,
            &base,
            &base,
        )
        .await
        .expect("scan ok");
        assert_eq!(cands.len(), 10);
        let peak = max_in_flight.load(Ordering::SeqCst);
        assert!(
            peak <= 6,
            "onchain audit concurrency must be bounded (<= 6), observed peak={peak}"
        );
    }
}
