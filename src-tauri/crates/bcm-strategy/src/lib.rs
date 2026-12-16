pub mod ai_filter;
pub mod attribution;
pub mod backtest;
pub mod indicators;
pub mod onchain;
pub mod paper;
pub mod risk;
pub mod strategies;
pub mod testnet;

pub use ai_filter::{
    evaluate_crowding_guard, evaluate_with_ai, evaluate_with_ai_context,
    evaluate_with_ai_context_with_proxy, evaluate_with_ai_full_context_with_proxy,
    fetch_okx_swap_funding_rate_pct, map_binance_symbol_to_okx_swap, AiDecision, AiVerdict,
    MarketMicrostructureContext,
};
pub use attribution::{
    compute_meme_trade_attribution, compute_trade_attribution, export_alert_logs_review,
    export_meme_trades_review, export_simulated_trades_review, AlertReviewRecord,
    TradeAttributionBucket, TradeAttributionSummary, TradeReviewExportFormat,
    TradeReviewExportKind, TradeReviewExportResult,
};
pub use backtest::{
    compute_2r_target, compute_partial_2r_split, run_backtest, run_backtest_with_options,
    run_backtest_with_spec, run_backtest_with_spec_and_event, BacktestOptions, BacktestReport,
    BacktestSegmentMetrics, EquityPoint, SimulatedTrade, WalkForwardSummary,
};
pub use onchain::{
    chain_address_key, fetch_token_prices_usd, fetch_token_prices_usd_with_base_url,
    fetch_token_prices_usd_with_base_url_and_proxy, fetch_token_prices_usd_with_proxy,
    fetch_token_prices_usd_with_report_and_proxy, fetch_token_prices_usd_with_report_proxy,
    is_valid_token_address_for_chain, normalize_chain_address, sample_sandbox_candidates,
    scan_golden_dogs, scan_golden_dogs_with_base_urls, scan_golden_dogs_with_base_urls_and_proxy,
    scan_golden_dogs_with_proxy, scan_golden_dogs_with_report_and_proxy,
    scan_golden_dogs_with_report_proxy, score_golden_dog, ClosedMemeTrade, GoldenDogCandidate,
    MemeSecurityAudit, MemeSniperConfig, MemeSniperPortfolio, MtmPriceFetchResult, OnchainChain,
    OnchainScanOutcome, PaperMemePosition,
};
pub use paper::{AutoPosition, PaperLedgerSnapshot, PaperPortfolio, TAKER_FEE_RATE};
pub use risk::{
    rank_futures_opportunities, validate_ai_endpoint_url, AiFilterConfig, EventCatalystBias,
    EventCatalystConfig, ExecutionMode, OpenExposureSnapshot, OrderSizingInput,
    PortfolioConcentrationDecision, RiskGuard, StrategyConfig, StrategyPreset, StrategyRiskConfig,
};
pub use strategies::{
    evaluate_signal_at, evaluate_signal_at_with_event, evaluate_signal_at_with_mode,
    evaluate_signal_with_indicators, evaluate_signal_with_indicators_and_mode, MarketRegime,
    PrecomputedIndicators, SignalAction, StrategySignal,
};
pub use testnet::{
    CloseSymbolsError, ClosedSymbolFill, TestnetBalanceInfo, TestnetExecutor, TestnetOrderError,
    TestnetOrderReceipt, TestnetOrderRequest, TestnetPosition, BINANCE_FUTURES_TESTNET_URL,
};
