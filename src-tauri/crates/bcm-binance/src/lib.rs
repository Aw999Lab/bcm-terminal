pub mod copy_api;
pub mod derivatives_api;
pub mod endpoints;
pub mod futures_api;
pub mod personal_api;
pub mod square_api;
pub mod ws_ticker;

pub use copy_api::*;
pub use derivatives_api::*;
pub use futures_api::*;
pub use personal_api::*;
pub use square_api::*;

pub use endpoints::{
    configure_system_proxy_on_reqwest_builder,
    configure_system_proxy_on_reqwest_builder_or_fail_closed, current_system_proxy_signature,
    current_system_proxy_signature_async, github_release_redirect_policy,
    has_usable_static_system_proxy, is_trusted_github_release_redirect_url,
    read_response_bytes_limited, read_response_json_limited, read_response_text_limited,
    resolve_system_proxy, resolve_system_proxy_async, should_bypass_proxy_url, validate_proxy_mode,
    EgressCooldownRegistry, EndpointPool, ProxyHttpClients, ResolvedSystemProxy,
    SharedProxyHttpClient, CLIENT_USER_AGENT, DEFAULT_BAPI_ENDPOINTS, DEFAULT_FAPI_ENDPOINTS,
    HTTP_BROWSER_USER_AGENT, MAX_HTTP_ERROR_BODY_BYTES, MAX_HTTP_TEXT_RESPONSE_BYTES,
    MAX_NOTIFY_RESPONSE_BYTES, MAX_ONCHAIN_RESPONSE_BYTES,
};
pub use ws_ticker::{
    build_futures_market_ws_urls, build_futures_public_ws_urls, parse_anomaly_ws_frame,
    parse_futures_market_ws_frame, parse_mini_ticker_frame, reset_ws_prefer_fallback_proxy,
    sanitize_ws_endpoint_label, sanitize_ws_error, sanitize_ws_error_with_context,
    spawn_anomaly_ws_stream,
    spawn_anomaly_ws_stream_with_idle_timeout, spawn_anomaly_ws_stream_with_idle_timeout_and_status,
    spawn_anomaly_ws_stream_with_status, spawn_futures_market_ws_stream,
    spawn_futures_market_ws_stream_with_idle_and_status, spawn_futures_market_ws_stream_with_status,
    spawn_mini_ticker_stream, spawn_mini_ticker_stream_with_idle_timeout,
    spawn_mini_ticker_stream_with_proxy, AnomalyWsEvent, AnomalyWsStatus, FuturesWsEvent,
    FuturesWsStatus, DEFAULT_ANOMALY_WS_URLS, DEFAULT_FSTREAM_WS_BASES, DEFAULT_FSTREAM_WS_URLS,
};

use std::sync::Once;
use thiserror::Error;

static RUSTLS_INIT: Once = Once::new();

pub fn ensure_rustls_provider() {
    RUSTLS_INIT.call_once(|| {
        // `ring` compiles purely with MSVC/NDK without requiring external CMake/NASM on Windows/Android.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

pub use bcm_core::{
    sanitize_trusted_media_url, sanitize_trusted_media_url_opt,
    validate_optional_trusted_https_url, TRUSTED_BINANCE_LINK_DOMAINS,
    TRUSTED_BINANCE_MEDIA_DOMAINS, TRUSTED_BINANCE_MEDIA_EXACT_HOSTS,
};

fn parse_trusted_https_url(
    val: Option<&serde_json::Value>,
    allowed_domains: &[&str],
) -> Option<String> {
    let raw = val.and_then(|v| v.as_str())?;
    validate_optional_trusted_https_url(Some(raw), "链接", usize::MAX, allowed_domains, &[])
        .ok()
        .flatten()
}

/// Sanitizes all cached media URLs and permalinks inside a `SquarePost` so stale SQLite rows
/// cannot trigger WebView2 CSP errors or open untrusted external links.
pub fn sanitize_square_post_media(post: &mut SquarePost) {
    post.author_avatar = sanitize_trusted_media_url_opt(post.author_avatar.as_deref());
    post.web_link = post
        .web_link
        .as_deref()
        .and_then(sanitize_trusted_square_web_link);
    post.images = post
        .images
        .iter()
        .filter_map(|u| sanitize_trusted_media_url(u))
        .collect();
    for tag in &mut post.coin_tags {
        tag.logo_url = sanitize_trusted_media_url_opt(tag.logo_url.as_deref());
    }
    if let Some(ref mut quote) = post.quote_post {
        quote.author_avatar = sanitize_trusted_media_url_opt(quote.author_avatar.as_deref());
    }
}

/// Validates Binance Square post permalinks (`https://` + official Binance domains).
pub fn sanitize_trusted_square_web_link(raw: &str) -> Option<String> {
    validate_optional_trusted_https_url(
        Some(raw),
        "链接",
        usize::MAX,
        TRUSTED_BINANCE_LINK_DOMAINS,
        &[],
    )
    .ok()
    .flatten()
}

/// Validates and normalizes Binance Square remote image / icon URLs (`https://` + trusted CDN allowlist).
pub(crate) fn parse_square_media_url(val: Option<&serde_json::Value>) -> Option<String> {
    let raw = val.and_then(|v| v.as_str())?;
    sanitize_trusted_media_url(raw)
}

/// Validates Binance Square post permalinks (`https://` + official Binance domains).
pub(crate) fn parse_square_web_link(val: Option<&serde_json::Value>) -> Option<String> {
    parse_trusted_https_url(val, TRUSTED_BINANCE_LINK_DOMAINS)
}

/// Normalizes remote avatar URLs using the same `https://` + CSP-aligned CDN allowlist as Square media.
pub(crate) fn parse_avatar_url(val: Option<&serde_json::Value>) -> Option<String> {
    parse_square_media_url(val)
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BinanceNetError {
    #[error("币安接口请求过于频繁（{0}），系统将自动退避重试")]
    RateLimited(String),
    #[error("当前出口 IP 触发币安冷却封禁（{message}），请等待冷却结束或切换代理节点")]
    IpBanned {
        message: String,
        cooldown_secs: u64,
    },
    #[error("当前节点受地区或防火墙限制（HTTP {0}），系统将自动切换备用域名，或可在「免梯网络」开启系统/自定义代理")]
    RegionBlocked(u16),
    #[error("币安服务繁忙（{0}），系统将自动重试")]
    BusinessBusy(String),
    #[error("全部币安节点均不可用，请在「免梯网络」开启系统/自定义代理或稍后重试（详情：{0}）")]
    AllEndpointsFailed(String),
    #[error("网络传输异常：{0}")]
    Transport(String),
    #[error("接口返回数据异常：{0}")]
    InvalidPayload(String),
    #[error("{0}")]
    InvalidSymbol(String),
    #[error("本机系统时间与币安服务器偏差过大（{0}），请在系统设置中同步网络时间后重试")]
    TimestampSkew(String),
    #[error("{0}")]
    MissingCredentials(String),
    #[error("币安 API 鉴权或权限失败（{0}），请核对只读 API Key/Secret 及合约读取权限或 IP 白名单")]
    AuthOrPermission(String),
}

impl BinanceNetError {
    /// Returns `true` when this error represents a Binance HTTP 418 IP-ban / cooldown,
    /// including aggregated `AllEndpointsFailed` messages from `EndpointPool`.
    pub fn is_ip_banned(&self) -> bool {
        match self {
            Self::IpBanned { .. } => true,
            Self::AllEndpointsFailed(msg) => {
                let lower = msg.to_ascii_lowercase();
                lower.contains("418")
                    || lower.contains("ip banned")
                    || msg.contains("冷却封禁")
                    || msg.contains("临时冷却")
            }
            _ => false,
        }
    }

    /// Returns `true` when this error represents rate limiting (`429` / `90801003`) or
    /// transient Binance business busyness (`11012005`), including aggregated messages.
    pub fn is_rate_limited(&self) -> bool {
        match self {
            Self::RateLimited(_) | Self::BusinessBusy(_) => true,
            Self::AllEndpointsFailed(msg) => {
                let lower = msg.to_ascii_lowercase();
                lower.contains("429")
                    || lower.contains("rate limited")
                    || msg.contains("请求过于频繁")
                    || msg.contains("服务繁忙")
                    || lower.contains("90801003")
                    || lower.contains("11012005")
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bcm_core::ProxyMode;
    use futures_util::SinkExt;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio_util::sync::CancellationToken;

    async fn spawn_http_stub(
        status_line: &'static str,
        body: &'static str,
        delay: Duration,
    ) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = socket.read(&mut buf).await;
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                    let resp = format!(
                        "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn test_probe_all_ranks_fastest_healthy_endpoint_first() {
        let slow_url = spawn_http_stub(
            "200 OK",
            r#"{"serverTime":1700000000000}"#,
            Duration::from_millis(120),
        )
        .await;
        let fast_url = spawn_http_stub(
            "200 OK",
            r#"{"serverTime":1700000000001}"#,
            Duration::from_millis(5),
        )
        .await;

        let closed_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind closed");
        let closed_addr = closed_listener.local_addr().expect("closed addr");
        drop(closed_listener);
        let dead_url = format!("http://{closed_addr}");

        let pool = EndpointPool::new(
            vec![dead_url.clone(), slow_url.clone(), fast_url.clone()],
            ProxyMode::DirectFirstAuto,
            Duration::from_millis(800),
        )
        .expect("create pool");

        let report = pool.probe_all("/fapi/v1/time").await;
        assert_eq!(report.len(), 3);
        assert_eq!(report[0].base_url, fast_url);
        assert!(report[0].healthy);
        assert_eq!(report[1].base_url, slow_url);
        assert!(report[1].healthy);
        assert_eq!(report[2].base_url, dead_url);
        assert!(!report[2].healthy);
        assert!(report[2].last_error.is_some());
    }

    #[tokio::test]
    async fn test_failover_skips_451_and_11012005_to_healthy_mirror() {
        let blocked_451 = spawn_http_stub(
            "451 Unavailable For Legal Reasons",
            r#"{"code":0,"msg":"Service unavailable"}"#,
            Duration::ZERO,
        )
        .await;
        let busy_11012005 = spawn_http_stub(
            "200 OK",
            r#"{"code":"11012005","message":"system busy","success":false}"#,
            Duration::ZERO,
        )
        .await;
        let healthy_mirror = spawn_http_stub(
            "200 OK",
            r#"{"serverTime":1700000000999}"#,
            Duration::ZERO,
        )
        .await;

        let pool = EndpointPool::new(
            vec![
                blocked_451.clone(),
                busy_11012005.clone(),
                healthy_mirror.clone(),
            ],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(2),
        )
        .expect("pool");

        let json = pool
            .get_json("/bapi/futures/v1/friendly/future/copy-trade/home-page/query-list")
            .await
            .expect("failover should succeed on third endpoint");
        assert_eq!(json["serverTime"], 1_700_000_000_999_i64);

        let health = pool.snapshot_health().await;
        let h_451 = health.iter().find(|h| h.base_url == blocked_451).unwrap();
        let h_busy = health.iter().find(|h| h.base_url == busy_11012005).unwrap();
        let h_ok = health.iter().find(|h| h.base_url == healthy_mirror).unwrap();
        assert!(!h_451.healthy);
        assert!(h_451.last_error.as_deref().unwrap_or("").contains("451"));
        assert!(!h_busy.healthy);
        assert!(
            h_busy
                .last_error
                .as_deref()
                .unwrap_or("")
                .contains("11012005")
        );
        assert!(h_ok.healthy);
    }

    #[test]
    fn test_parse_mini_ticker_skips_invalid_entries_and_keeps_valid_ticks() {
        let raw = r#"[
            {"e":"24hrMiniTicker","E":1700000001000,"s":"BTCUSDT","c":"96500.50","o":"94000.00","h":"97000.00","l":"93500.00","v":"12345.6","q":"1180000000.0"},
            {"e":"24hrMiniTicker","E":1700000001001,"s":"BROKENUSDT","c":"not-a-number","o":"10.0","h":"11.0","l":"9.0","v":"1","q":"10"},
            {"e":"24hrMiniTicker","E":1700000001002,"s":"ETHUSDT","c":"3620.25","o":"3500.00","h":"3650.00","l":"3480.00","v":"88000","q":"318000000.0"}
        ]"#;

        let ticks = parse_mini_ticker_frame(raw);
        assert_eq!(ticks.len(), 2);
        assert_eq!(ticks[0].symbol, "BTCUSDT");
        assert!((ticks[0].last_price - 96500.50).abs() < 1e-6);
        assert_eq!(ticks[1].symbol, "ETHUSDT");
        assert!((ticks[1].last_price - 3620.25).abs() < 1e-6);
    }

    #[tokio::test]
    async fn test_spawn_mini_ticker_stream_receives_ws_batches_and_stops_cleanly() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ws");
        let addr = listener.local_addr().expect("ws addr");
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                let mut ws = tokio_tungstenite::accept_async(stream)
                    .await
                    .expect("accept ws");
                let payload = r#"[{"e":"24hrMiniTicker","E":1700000002000,"s":"SOLUSDT","c":"215.5","o":"200.0","h":"218.0","l":"198.0","v":"5000","q":"1050000"}]"#;
                let _ = ws
                    .send(tokio_tungstenite::tungstenite::Message::Text(
                        payload.into(),
                    ))
                    .await;
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        });

        let (tx, mut rx) = tokio::sync::broadcast::channel(16);
        let cancel = CancellationToken::new();
        let handle = spawn_mini_ticker_stream(
            vec![format!("ws://{addr}/ws/!miniTicker@arr")],
            tx,
            cancel.clone(),
        );

        let batch = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("ws timeout")
            .expect("broadcast recv");
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].symbol, "SOLUSDT");

        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("join timeout");
    }

    #[tokio::test]
    async fn test_get_json_demotes_unhealthy_endpoint_so_subsequent_calls_skip_it() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let listener_a = TcpListener::bind("127.0.0.1:0").await.expect("bind a");
        let addr_a = listener_a.local_addr().expect("addr a");
        let hits_a = Arc::new(AtomicUsize::new(0));
        let hits_a_clone = hits_a.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener_a.accept().await {
                let h = hits_a_clone.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let resp = "HTTP/1.1 451 Unavailable\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let healthy_b =
            spawn_http_stub("200 OK", r#"{"serverTime":1700000099999}"#, Duration::ZERO).await;

        let pool = EndpointPool::new(
            vec![format!("http://{addr_a}"), healthy_b],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(2),
        )
        .expect("pool");

        let _ = pool.get_json("/fapi/v1/time").await.expect("call 1");
        assert_eq!(hits_a.load(Ordering::SeqCst), 1);

        // Call 2 MUST hit healthy_b first without hitting demoted 451 endpoint A again!
        let _ = pool.get_json("/fapi/v1/time").await.expect("call 2");
        assert_eq!(
            hits_a.load(Ordering::SeqCst),
            1,
            "Demoted unhealthy endpoint must not be hit first on subsequent requests"
        );
    }

    #[tokio::test]
    async fn test_business_busy_11012005_retries_transient_burst_and_succeeds() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_clone = attempts.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let c = attempts_clone.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    let n = c.fetch_add(1, Ordering::SeqCst) + 1;
                    let body = if n <= 2 {
                        r#"{"code":"11012005","message":"The system is currently busy. Please try again later.","success":false}"#
                    } else {
                        r#"{"code":"000000","data":{"ok":true},"success":true}"#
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
        let pool = EndpointPool::new(
            vec![base],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(2),
        )
        .expect("pool");

        let res = pool
            .post_json(
                "/bapi/futures/v1/friendly/future/copy-trade/lead-portfolio/order-history",
                &serde_json::json!({}),
            )
            .await
            .expect("transient 11012005 should succeed after brief retry");
        assert_eq!(res["data"]["ok"], true);
        assert_eq!(attempts.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn test_proxy_http_response_11012005_preserves_proxy_preference_and_error() {
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");

        tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let body = r#"{"code":"11012005","message":"The system is currently busy. Please try again later.","success":false}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = EndpointPool::new_with_fallback_proxy_for_test(
            vec![
                "http://nonexistent-mirror-a.invalid".to_string(),
                "http://nonexistent-mirror-b.invalid".to_string(),
            ],
            &format!("http://{proxy_addr}"),
            true,
            Duration::from_secs(2),
        )
        .expect("pool");

        let err = pool
            .get_json("/bapi/futures/v1/friendly/future/copy-trade/lead-portfolio/detail")
            .await
            .expect_err("persistent 11012005 should return error");
        let msg = err.to_string();
        assert!(
            msg.contains("11012005"),
            "Expected real 11012005 error from proxy, got masked error: {msg}"
        );
        assert!(
            pool.prefers_fallback_proxy(),
            "Receiving HTTP 200 (11012005) over proxy must NOT clear prefer_fallback_proxy"
        );
        let health = pool.snapshot_health().await;
        assert!(
            health.iter().all(|h| h.via_proxy),
            "Proxy response must NOT be overwritten with direct transport health: {health:?}"
        );
    }

    #[tokio::test]
    async fn test_rate_limited_90801003_retries_transient_burst_and_succeeds() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_clone = attempts.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let c = attempts_clone.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    let n = c.fetch_add(1, Ordering::SeqCst) + 1;
                    // Return 90801003 for the first 3 attempts to verify 3-retry recovery window.
                    let body = if n <= 3 {
                        r#"{"code":"90801003","message":"Too many requests. Please use WebSocket for updates.","success":false}"#
                    } else {
                        r#"{"code":"000000","data":{"ok":true},"success":true}"#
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
        let pool = EndpointPool::new(
            vec![base],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(2),
        )
        .expect("pool");

        let res = pool
            .post_json(
                "/bapi/futures/v1/friendly/future/copy-trade/lead-portfolio/order-history",
                &serde_json::json!({}),
            )
            .await
            .expect("transient 90801003 should retry and succeed");
        assert_eq!(res["data"]["ok"], true);
        assert_eq!(attempts.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn test_http_418_ip_ban_does_not_amplify_retries_and_skips_cooldown_endpoint() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let listener_418 = TcpListener::bind("127.0.0.1:0").await.expect("bind 418");
        let addr_418 = listener_418.local_addr().expect("addr 418");
        let hits_418 = Arc::new(AtomicUsize::new(0));
        let hits_418_clone = hits_418.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener_418.accept().await {
                let h = hits_418_clone.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let resp = "HTTP/1.1 418 I'm a teapot\r\nRetry-After: 30\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        // 1) All endpoints returning 418 must NOT trigger THROTTLE_RETRY_BACKOFF_MS 4x amplification,
        //    and a second immediate call during Retry-After cooldown must fail fast with 0 extra hits.
        let solo_pool = EndpointPool::new(
            vec![format!("http://{addr_418}")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(2),
        )
        .expect("solo pool");

        let err1 = solo_pool
            .get_json("/futures/data/openInterestHist?symbol=BTCUSDT")
            .await
            .expect_err("all 418 endpoints must fail");
        assert!(
            err1.to_string().contains("418"),
            "error should report 418: {err1}"
        );
        assert_eq!(
            hits_418.load(Ordering::SeqCst),
            1,
            "HTTP 418 IP ban must hit endpoint only once without 3x retry amplification"
        );

        let err2 = solo_pool
            .get_json("/futures/data/openInterestHist?symbol=BTCUSDT")
            .await
            .expect_err("cooldown call must fail fast");
        assert!(
            err2.to_string().contains("418"),
            "cooldown error should explain 418 ban: {err2}"
        );
        assert_eq!(
            hits_418.load(Ordering::SeqCst),
            1,
            "Endpoint in 418 cooldown must not be hammered again immediately"
        );
    }

    #[tokio::test]
    async fn test_proxy_transport_failure_keeps_proxy_preference_when_direct_also_fails_transport() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let proxy_hits_clone = proxy_hits.clone();

        tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                let h = proxy_hits_clone.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let attempt = h.fetch_add(1, Ordering::SeqCst) + 1;
                    if attempt == 1 {
                        // Simulate a large Square payload exceeding a short timeout on proxy
                        tokio::time::sleep(Duration::from_millis(400)).await;
                    } else {
                        let body = r#"{"code":"000000","data":{"contents":[]},"success":true}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = s.write_all(resp.as_bytes()).await;
                    }
                });
            }
        });

        let direct_451 = spawn_http_stub(
            "451 Unavailable For Legal Reasons",
            r#"{"code":0,"msg":"Service unavailable"}"#,
            Duration::ZERO,
        )
        .await;

        let pool = EndpointPool::new_with_fallback_proxy_for_test(
            vec![
                "http://nonexistent-mirror-a.invalid".to_string(),
                direct_451.clone(),
            ],
            &format!("http://{proxy_addr}"),
            true,
            Duration::from_millis(150),
        )
        .expect("pool");

        let _ = pool
            .post_json(
                "/bapi/composite/v2/friendly/pgc/feed/community/list",
                &serde_json::json!({"pageIndex": 1, "pageSize": 12}),
            )
            .await
            .expect_err("first timed-out pass should return Err");

        assert!(
            pool.prefers_fallback_proxy(),
            "Transient proxy timeout when direct returns 451 or transport failure must NOT clear prefer_fallback_proxy"
        );
        let health = pool.snapshot_health().await;
        let mirror_health = health
            .iter()
            .find(|h| h.base_url == "http://nonexistent-mirror-a.invalid")
            .expect("nonexistent mirror entry");
        assert!(
            mirror_health.via_proxy,
            "Failed direct fallback probe must NOT overwrite proxy health snapshot: {health:?}"
        );

        // Next call immediately uses proxy and succeeds
        let ok = pool
            .post_json(
                "/bapi/composite/v2/friendly/pgc/feed/community/list",
                &serde_json::json!({"pageIndex": 1, "pageSize": 12}),
            )
            .await
            .expect("proxy recovery must succeed without direct delay");
        assert_eq!(ok["code"], "000000");
    }

    #[tokio::test]
    async fn test_rate_limited_90801003_does_not_amplify_across_mirrors() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let listener_a = TcpListener::bind("127.0.0.1:0").await.expect("bind a");
        let addr_a = listener_a.local_addr().expect("addr a");
        let hits_a = Arc::new(AtomicUsize::new(0));
        let hits_a_c = hits_a.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener_a.accept().await {
                let h = hits_a_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    let n = h.fetch_add(1, Ordering::SeqCst) + 1;
                    let body = if n == 1 {
                        r#"{"code":"90801003","message":"Too many requests. Please use WebSocket for updates.","success":false}"#
                    } else {
                        r#"{"code":"000000","data":{"ok":true},"success":true}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let listener_b = TcpListener::bind("127.0.0.1:0").await.expect("bind b");
        let addr_b = listener_b.local_addr().expect("addr b");
        let hits_b = Arc::new(AtomicUsize::new(0));
        let hits_b_c = hits_b.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener_b.accept().await {
                let h = hits_b_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let body = r#"{"code":"90801003","message":"Too many requests. Please use WebSocket for updates.","success":false}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = EndpointPool::new(
            vec![format!("http://{addr_a}"), format!("http://{addr_b}")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(2),
        )
        .expect("pool");

        let res = pool
            .post_json(
                "/bapi/futures/v1/friendly/future/copy-trade/lead-portfolio/order-history",
                &serde_json::json!({}),
            )
            .await
            .expect("should recover on retry");
        assert_eq!(res["data"]["ok"], true);
        assert_eq!(
            hits_b.load(Ordering::SeqCst),
            0,
            "HTTP 200 90801003 IP rate-limit must NOT immediately hammer sibling mirror B in the same pass"
        );
    }

    #[tokio::test]
    async fn test_probe_all_bounds_slow_hanging_endpoint_to_probe_timeout() {
        let fast_url = spawn_http_stub(
            "200 OK",
            r#"{"serverTime":1700000000123}"#,
            Duration::from_millis(5),
        )
        .await;

        let hang_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind hang");
        let hang_addr = hang_listener.local_addr().expect("hang addr");
        tokio::spawn(async move {
            while let Ok((socket, _)) = hang_listener.accept().await {
                tokio::spawn(async move {
                    let _keep_open = socket;
                    tokio::time::sleep(Duration::from_secs(15)).await;
                });
            }
        });
        let hang_url = format!("http://{hang_addr}");

        // Pool configured with 10s request timeout (like BAPI pool), yet probe_all must stay bounded (~2.5s)
        let pool = EndpointPool::new(
            vec![hang_url.clone(), fast_url.clone()],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(10),
        )
        .expect("pool");

        let started = std::time::Instant::now();
        let report = pool.probe_all("/fapi/v1/time").await;
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_secs(6),
            "probe_all should bound hanging endpoints within ~2.5s instead of waiting full 10s pool timeout (took {elapsed:?})"
        );
        assert_eq!(report.len(), 2);
        assert_eq!(report[0].base_url, fast_url);
        assert!(report[0].healthy);
        assert_eq!(report[1].base_url, hang_url);
        assert!(!report[1].healthy);
        assert!(report[1].last_error.is_some());
    }

    #[tokio::test]
    async fn test_probe_all_runs_primary_and_fallback_concurrently_and_surfaces_fallback_418() {
        let hang_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind hang");
        let hang_addr = hang_listener.local_addr().expect("hang addr");
        tokio::spawn(async move {
            while let Ok((socket, _)) = hang_listener.accept().await {
                tokio::spawn(async move {
                    let _keep_open = socket;
                    tokio::time::sleep(Duration::from_secs(15)).await;
                });
            }
        });

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    // Sleep 1.5s so serial execution (2.5s + 1.5s = 4.0s) would exceed the 3.2s assertion,
                    // whereas concurrent primary + fallback finishes in ~2.5s.
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    let resp = "HTTP/1.1 418 I'm a teapot\r\nRetry-After: 45\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let hang_url = format!("http://{hang_addr}");
        let proxy_url = format!("http://{proxy_addr}");
        let mut pool = EndpointPool::new_with_fallback_proxy_for_test(
            vec![hang_url.clone()],
            &proxy_url,
            false,
            Duration::from_secs(10),
        )
        .expect("pool");
        pool.allow_loopback_fallback_for_test();

        let started = std::time::Instant::now();
        let report = pool.probe_all("/fapi/v1/time").await;
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_millis(3400),
            "concurrent primary + fallback probe_all must finish in ~2.5s (took {elapsed:?})"
        );
        assert_eq!(report.len(), 1);
        assert!(!report[0].healthy);
        let err_text = report[0].last_error.as_deref().unwrap_or("");
        assert!(
            err_text.contains("418"),
            "fallback HTTP 418 must not be swallowed by primary timeout: {err_text}"
        );
    }

    #[tokio::test]
    async fn test_probe_all_caps_stalled_direct_probe_timeout_and_switches_to_fallback_proxy() {
        let stalled_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind stalled");
        let stalled_port = stalled_listener.local_addr().expect("stalled addr").port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = stalled_listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    tokio::time::sleep(Duration::from_secs(15)).await;
                });
            }
        });

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let body = r#"{"code":"000000","data":[],"success":true}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        // 10s request timeout (matching BAPI_POOL_TIMEOUT_SECS); probe_all must cap direct hang well below 10s.
        let mut pool = EndpointPool::new_with_fallback_proxy_for_test(
            vec![format!("http://127.0.0.1:{stalled_port}")],
            &format!("http://{proxy_addr}"),
            false,
            Duration::from_secs(10),
        )
        .expect("pool");
        pool.allow_loopback_fallback_for_test();

        let report = tokio::time::timeout(
            Duration::from_secs(6),
            pool.probe_all("/bapi/futures/v1/public/future/common/get-funding-info"),
        )
        .await
        .expect("probe_all must cap stalled direct probe timeout below 6s and recover via proxy");
        assert_eq!(report.len(), 1);
        assert!(report[0].healthy);
        assert!(report[0].via_proxy);
        assert!(pool.prefers_fallback_proxy());
    }

    #[tokio::test]
    async fn test_direct_pass_aborts_remaining_mirrors_when_proxy_preference_flips_mid_flight() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let mirror_a = TcpListener::bind("127.0.0.1:0").await.expect("bind a");
        let port_a = mirror_a.local_addr().expect("addr a").port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = mirror_a.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    let _ = s.shutdown().await;
                });
            }
        });

        let mirror_b = TcpListener::bind("127.0.0.1:0").await.expect("bind b");
        let port_b = mirror_b.local_addr().expect("addr b").port();
        let hits_b = Arc::new(AtomicUsize::new(0));
        let hits_b_c = hits_b.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = mirror_b.accept().await {
                let h = hits_b_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let body = r#"{"code":"000000","data":{"contents":[]},"success":true}"#;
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
        tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let body = r#"{"code":"000000","data":{"contents":[{"id":"via-proxy"}]},"success":true}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new_with_fallback_proxy_for_test(
                vec![
                    format!("http://localhost:{port_a}"),
                    format!("http://localhost:{port_b}"),
                ],
                &format!("http://{proxy_addr}"),
                false,
                Duration::from_secs(3),
            )
            .expect("pool"),
        );

        let pool_flip = pool.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            pool_flip.set_prefer_fallback_proxy_for_test(true);
        });

        let res = pool
            .post_json(
                "/bapi/composite/v2/friendly/pgc/feed/community/list",
                &serde_json::json!({"pageIndex": 1, "pageSize": 12}),
            )
            .await
            .expect("should fall back to proxy and succeed");
        assert_eq!(res["data"]["contents"][0]["id"], "via-proxy");
        assert_eq!(
            hits_b.load(Ordering::SeqCst),
            0,
            "Once prefer_fallback_proxy flips true mid-flight, direct pass must abort remaining direct mirrors and switch to proxy"
        );
    }

    #[tokio::test]
    async fn test_aborted_direct_pass_preserves_proxy_transport_error_context() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let mirror_a = TcpListener::bind("127.0.0.1:0").await.expect("bind a");
        let port_a = mirror_a.local_addr().expect("addr a").port();
        let hits_a = Arc::new(AtomicUsize::new(0));

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let _ = s.shutdown().await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new_with_fallback_proxy_for_test(
                vec![format!("http://localhost:{port_a}")],
                &format!("http://{proxy_addr}"),
                false,
                Duration::from_secs(3),
            )
            .expect("pool"),
        );

        let pool_flip = pool.clone();
        let hits_a_c = hits_a.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = mirror_a.accept().await {
                let pf = pool_flip.clone();
                let ha = hits_a_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    ha.fetch_add(1, Ordering::SeqCst);
                    pf.set_prefer_fallback_proxy_for_test(true);
                    let body = r#"{"code":"90801003","message":"Too many requests","success":false}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let started = std::time::Instant::now();
        let err = pool
            .post_json(
                "/bapi/composite/v2/friendly/pgc/feed/community/list",
                &serde_json::json!({"pageIndex": 1, "pageSize": 12}),
            )
            .await
            .expect_err("both direct and proxy fail");
        let elapsed = started.elapsed();
        let msg = err.to_string();
        assert_eq!(
            hits_a.load(Ordering::SeqCst),
            1,
            "Must skip direct throttle retry once prefer_fallback_proxy flipped true"
        );
        assert!(
            elapsed < Duration::from_millis(1200),
            "Must not stack 750ms direct retry delay on top of 600ms rate-limit gate (elapsed={elapsed:?})"
        );
        assert!(
            msg.contains("90801003") && msg.contains("网络传输异常"),
            "AllEndpointsFailed must preserve both direct and proxy error context: {msg}"
        );
    }

    #[tokio::test]
    async fn test_stalled_direct_request_aborts_immediately_when_proxy_preferred_flips_true() {
        use std::sync::Arc;

        let mirror_a = TcpListener::bind("127.0.0.1:0").await.expect("bind a");
        let port_a = mirror_a.local_addr().expect("addr a").port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = mirror_a.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    // Simulate GFW TLS/response blackhole holding the socket open for 10s
                    tokio::time::sleep(Duration::from_secs(10)).await;
                });
            }
        });

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let body = r#"{"code":"000000","data":{"total":1,"list":[{"leadPortfolioId":"5108371059752839168","nickname":"proxy-ok"}]},"success":true}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = Arc::new(
            EndpointPool::new_with_fallback_proxy_for_test(
                vec![format!("http://localhost:{port_a}")],
                &format!("http://{proxy_addr}"),
                false,
                Duration::from_secs(10),
            )
            .expect("pool"),
        );

        let pool_flip = pool.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            pool_flip.set_prefer_fallback_proxy_for_test(true);
        });

        let started = std::time::Instant::now();
        let res = pool
            .post_json(
                "/bapi/futures/v1/friendly/future/copy-trade/home-page/query-list",
                &serde_json::json!({"pageNumber": 1, "pageSize": 20}),
            )
            .await
            .expect("stalled direct request must abort when proxy becomes preferred and succeed via proxy");
        let elapsed = started.elapsed();

        assert_eq!(res["data"]["list"][0]["nickname"], "proxy-ok");
        assert!(
            elapsed < Duration::from_millis(1500),
            "Stalled direct request must abort immediately instead of waiting full 10s timeout (elapsed={elapsed:?})"
        );
    }

    #[test]
    fn test_binance_errors_are_actionable_zh_and_preserve_rate_limit_detection() {
        let region = BinanceNetError::RegionBlocked(451).to_string();
        assert!(region.contains("受地区或防火墙限制") && region.contains("451") && region.contains("代理"), "got: {region}");

        let auth = BinanceNetError::AuthOrPermission("code -2015".into()).to_string();
        assert!(auth.contains("只读 API Key/Secret") && auth.contains("IP 白名单"), "got: {auth}");

        let proxy_err = validate_proxy_mode(&ProxyMode::CustomProxy {
            url: "127.0.0.1:7890".into(),
        })
        .expect_err("missing scheme must fail")
        .to_string();
        assert!(proxy_err.contains("自定义代理地址") && proxy_err.contains("socks5://"), "got: {proxy_err}");

        assert!(BinanceNetError::AllEndpointsFailed("HTTP 429 限流".into()).is_rate_limited());
        assert!(BinanceNetError::AllEndpointsFailed("HTTP 418 冷却封禁".into()).is_ip_banned());
    }

    #[tokio::test]
    async fn test_http_418_aborts_sibling_mirrors_in_same_pass() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let listener_a = TcpListener::bind("127.0.0.1:0").await.expect("bind a");
        let addr_a = listener_a.local_addr().expect("addr a");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener_a.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    let resp = "HTTP/1.1 418 I'm a teapot\r\nRetry-After: 30\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let listener_b = TcpListener::bind("127.0.0.1:0").await.expect("bind b");
        let addr_b = listener_b.local_addr().expect("addr b");
        let hits_b = Arc::new(AtomicUsize::new(0));
        let hits_b_c = hits_b.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener_b.accept().await {
                let h = hits_b_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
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

        let pool = EndpointPool::new(
            vec![format!("http://{addr_a}"), format!("http://{addr_b}")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(2),
        )
        .expect("pool");

        let err = pool
            .get_json("/fapi/v1/time")
            .await
            .expect_err("418 must fail without hitting sibling mirror B");
        assert!(err.is_ip_banned(), "expected ip banned error, got: {err}");
        assert_eq!(
            hits_b.load(Ordering::SeqCst),
            0,
            "HTTP 418 IP ban must abort same-pass sibling mirror requests"
        );
    }

    #[tokio::test]
    async fn test_http_429_respects_retry_after_header() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_c = hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let h = hits_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    let n = h.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        let resp = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 2\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                        let _ = s.write_all(resp.as_bytes()).await;
                    } else {
                        let body = r#"{"ok":true}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = s.write_all(resp.as_bytes()).await;
                    }
                });
            }
        });

        let pool = EndpointPool::new(
            vec![format!("http://{addr}")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(5),
        )
        .expect("pool");

        let started = std::time::Instant::now();
        let res = pool
            .get_json("/fapi/v1/time")
            .await
            .expect("429 should recover after Retry-After");
        let elapsed = started.elapsed();
        assert_eq!(res["ok"], true);
        assert!(
            elapsed >= Duration::from_millis(1800),
            "HTTP 429 retry must respect Retry-After: 2 instead of firing at 750ms (elapsed={elapsed:?})"
        );
    }

    #[tokio::test]
    async fn test_direct_first_auto_without_system_proxy_avoids_duplicate_probe_and_retry_amplification() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_c = hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let h = hits_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let resp = "HTTP/1.1 451 Unavailable\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let mut pool = EndpointPool::new_with_proxy_detector_for_test(
            vec![format!("http://{addr}")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(2),
            Arc::new(|| None),
        )
        .expect("pool");
        pool.allow_loopback_fallback_for_test();

        let health = pool.probe_all("/fapi/v1/time").await;
        assert_eq!(health.len(), 1);
        assert!(!health[0].via_proxy);
        assert!(
            !pool.prefers_fallback_proxy(),
            "without a system proxy, DirectFirstAuto must never set prefer_fallback_proxy"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "probe_all without system proxy must send 1 request, not 2x concurrent requests"
        );

        hits.store(0, Ordering::SeqCst);
        let err = pool
            .get_json("/fapi/v1/time")
            .await
            .expect_err("451 should fail");
        assert!(err.to_string().contains("451"), "unexpected err: {err}");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "request_json_with_headers without system proxy must NOT run a fake fallback pass"
        );
        assert!(!pool.prefers_fallback_proxy());
    }

    #[tokio::test]
    async fn test_runtime_system_proxy_refresh_rebuilds_clients_on_enable_port_change_and_disable() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc, RwLock as StdRwLock,
        };

        // Direct target rejects with 451; proxy A & proxy B return distinct payloads.
        let direct_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind direct");
        let direct_addr = direct_listener.local_addr().expect("direct addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = direct_listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    let resp = "HTTP/1.1 451 Unavailable\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        async fn spawn_http_proxy_stub(tag: &'static str) -> (String, Arc<AtomicUsize>) {
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
            let addr = listener.local_addr().expect("proxy addr");
            let hits = Arc::new(AtomicUsize::new(0));
            let hits_c = hits.clone();
            tokio::spawn(async move {
                while let Ok((mut s, _)) = listener.accept().await {
                    let h = hits_c.clone();
                    tokio::spawn(async move {
                        let mut buf = [0u8; 4096];
                        let _ = s.read(&mut buf).await;
                        h.fetch_add(1, Ordering::SeqCst);
                        let body = format!(r#"{{"via":"{tag}"}}"#);
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = s.write_all(resp.as_bytes()).await;
                    });
                }
            });
            (format!("http://{addr}"), hits)
        }

        let (proxy_a_url, hits_a) = spawn_http_proxy_stub("proxy-a").await;
        let (proxy_b_url, hits_b) = spawn_http_proxy_stub("proxy-b").await;

        let active_sig: Arc<StdRwLock<Option<String>>> = Arc::new(StdRwLock::new(None));
        let sig_reader = active_sig.clone();
        let detector_fn: Arc<dyn Fn() -> Option<String> + Send + Sync> =
            Arc::new(move || sig_reader.read().unwrap().clone());

        let mut pool = EndpointPool::new_with_proxy_detector_for_test(
            vec![format!("http://localhost:{}", direct_addr.port())],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(2),
            detector_fn.clone(),
        )
        .expect("pool");
        pool.allow_loopback_fallback_for_test();

        let mut cg_pool = DerivativesHttpPool::new_with_proxy_detector_for_test(
            &ProxyMode::SystemProxy,
            detector_fn,
        );
        assert_eq!(cg_pool.system_proxy_signature(), None);

        // 1. Initially no proxy -> probe fails
        let r0 = pool.probe_all("/fapi/v1/time").await;
        assert!(!r0[0].healthy);
        assert!(!pool.prefers_fallback_proxy());

        // 2. Enable system proxy A -> probe_all & DerivativesHttpPool hot-refresh immediately
        *active_sig.write().unwrap() = Some(proxy_a_url.clone());
        let r1 = pool.probe_all("/fapi/v1/time").await;
        assert!(r1[0].healthy);
        assert!(r1[0].via_proxy);
        assert!(pool.prefers_fallback_proxy());
        assert!(hits_a.load(Ordering::SeqCst) >= 1);
        assert!(!cg_pool.matches_proxy(&ProxyMode::SystemProxy));
        assert!(cg_pool.update_proxy(&ProxyMode::SystemProxy));
        assert_eq!(cg_pool.system_proxy_signature(), Some(proxy_a_url.as_str()));

        // 3. Switch system proxy port to B -> get_json hot-refreshes without restart
        *active_sig.write().unwrap() = Some(proxy_b_url.clone());
        let res = pool
            .get_json("/fapi/v1/time")
            .await
            .expect("must hot-switch to new system proxy port B");
        assert_eq!(res["via"], "proxy-b");
        assert!(hits_b.load(Ordering::SeqCst) >= 1);
        assert!(cg_pool.update_proxy(&ProxyMode::SystemProxy));
        assert_eq!(cg_pool.system_proxy_signature(), Some(proxy_b_url.as_str()));

        // 4. Disable system proxy -> drops fallback client & resets prefer_fallback_proxy
        *active_sig.write().unwrap() = None;
        let r2 = pool.probe_all("/fapi/v1/time").await;
        assert!(!r2[0].healthy);
        assert!(!pool.prefers_fallback_proxy());
        assert!(cg_pool.update_proxy(&ProxyMode::SystemProxy));
        assert_eq!(cg_pool.system_proxy_signature(), None);
    }

    #[tokio::test]
    async fn test_http_429_long_retry_after_skips_inline_retry_and_arms_gate() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_c = hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let h = hits_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let resp = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 25\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = EndpointPool::new(
            vec![format!("http://{addr}")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(3),
        )
        .expect("pool");

        let started = std::time::Instant::now();
        let err = pool
            .get_json("/fapi/v1/time")
            .await
            .expect_err("long Retry-After must fail fast without sleeping 25s");
        let elapsed = started.elapsed();
        assert!(err.is_rate_limited(), "got: {err}");
        assert!(err.to_string().contains("25"), "must preserve Retry-After seconds: {err}");
        assert_eq!(hits.load(Ordering::SeqCst), 1, "must not retry inline when Retry-After > 10s");
        assert!(
            elapsed < Duration::from_secs(2),
            "must return promptly when Retry-After > 10s (elapsed={elapsed:?})"
        );

        // Subsequent request during the 25s gate must also fail fast (< 1s) instead of sleeping 25s
        let started2 = std::time::Instant::now();
        let err2 = pool
            .get_json("/fapi/v1/time")
            .await
            .expect_err("subsequent call during >10s gate must fail fast");
        assert!(err2.is_rate_limited(), "got: {err2}");
        assert!(
            started2.elapsed() < Duration::from_secs(1),
            "subsequent call must fail fast instead of sleeping 25s"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "rate-limit gate must block hitting server while cooldown > 10s"
        );

        // Direct 429 gate (via_proxy=false) must NOT stall fallback proxy (via_proxy=true)
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
        let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = proxy_listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let body = r#"{"ok":true,"via":"proxy"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let mut split_pool = EndpointPool::new_with_fallback_proxy_for_test(
            vec![format!("http://localhost:{}", addr.port())],
            &format!("http://{proxy_addr}"),
            false,
            Duration::from_secs(3),
        )
        .expect("split pool");
        split_pool.allow_loopback_fallback_for_test();

        let started_split = std::time::Instant::now();
        let res = split_pool
            .get_json("/fapi/v1/time")
            .await
            .expect("direct 429 must fall back to proxy without stalling 25s");
        assert_eq!(res["via"], "proxy");
        assert!(
            started_split.elapsed() < Duration::from_secs(2),
            "proxy fallback must not be stalled by direct 25s gate (elapsed={:?})",
            started_split.elapsed()
        );
    }

    #[tokio::test]
    async fn test_timestamp_skew_1021_returns_timestamp_skew_without_poisoning_endpoint() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    let body = r#"{"code":-1021,"msg":"Timestamp for this request was 1000ms ahead of the server's time."}"#;
                    let resp = format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = EndpointPool::new(
            vec![format!("http://{addr}")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(2),
        )
        .expect("pool");
        let err = pool
            .get_json_with_headers("/fapi/v2/account", &[("X-MBX-APIKEY", "k")])
            .await
            .expect_err("-1021 must return TimestampSkew error");
        assert!(matches!(err, BinanceNetError::TimestampSkew(_)), "got {err:?}");
        assert!(err.to_string().contains("-1021"));
        assert!(pool.snapshot_health().await[0].healthy);
    }

    #[tokio::test]
    async fn test_invalid_symbol_1121_short_circuits_without_451_or_poisoning_endpoint() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let l_ok_api = TcpListener::bind("127.0.0.1:0").await.expect("bind ok api");
        let addr_ok_api = l_ok_api.local_addr().expect("addr ok api");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l_ok_api.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    let body = r#"{"code":-1121,"msg":"Invalid symbol."}"#;
                    let resp = format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let l_451 = TcpListener::bind("127.0.0.1:0").await.expect("bind 451");
        let addr_451 = l_451.local_addr().expect("addr 451");
        let fallback_hits = Arc::new(AtomicUsize::new(0));
        let fallback_hits_c = fallback_hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l_451.accept().await {
                let hits = fallback_hits_c.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    hits.fetch_add(1, Ordering::SeqCst);
                    let resp = "HTTP/1.1 451 Restricted\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = EndpointPool::new(
            vec![format!("http://{addr_ok_api}"), format!("http://{addr_451}")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(2),
        )
        .expect("pool");

        let err = pool
            .get_json("/fapi/v1/premiumIndex?symbol=NOTACOIN")
            .await
            .expect_err("-1121 must return InvalidSymbol error");
        let msg = err.to_string();
        assert!(
            matches!(err, BinanceNetError::InvalidSymbol(_)),
            "expected InvalidSymbol, got {err:?}"
        );
        assert!(msg.contains("NOTACOIN"), "must mention symbol: {msg}");
        assert!(!msg.contains("451"), "must not leak 451: {msg}");
        assert!(!msg.contains("全部币安节点均不可用"), "must not wrap as AllEndpointsFailed: {msg}");
        assert_eq!(
            fallback_hits.load(Ordering::SeqCst),
            0,
            "must short-circuit without probing sibling 451/403 mirror"
        );
        assert!(
            pool.snapshot_health().await[0].healthy,
            "HTTP 400 -1121 must not mark healthy endpoint as unhealthy"
        );
    }

    #[tokio::test]
    async fn test_http_400_non_negative_gateway_json_code_still_fails_over() {
        let l_cdn = TcpListener::bind("127.0.0.1:0").await.expect("bind cdn");
        let addr_cdn = l_cdn.local_addr().expect("addr cdn");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l_cdn.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    let body = r#"{"code":400,"msg":"CDN Bad Request"}"#;
                    let resp = format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let l_ok = TcpListener::bind("127.0.0.1:0").await.expect("bind ok");
        let addr_ok = l_ok.local_addr().expect("addr ok");
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l_ok.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    let body = r#"{"ok":true}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = EndpointPool::new(
            vec![format!("http://{addr_cdn}"), format!("http://{addr_ok}")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(2),
        )
        .expect("pool");

        let res = pool
            .get_json("/fapi/v1/time")
            .await
            .expect("non-negative gateway JSON 400 must fail over to mirror 2");
        assert_eq!(res["ok"], true);
    }

    #[test]
    fn test_custom_proxy_validation_blocks_remote_http_credentials_and_redacts_errors() {
        let remote_http_with_creds = validate_proxy_mode(&ProxyMode::CustomProxy {
            url: "http://alice:s3cr3t_pass@proxy.example.com:8080".into(),
        });
        assert!(
            remote_http_with_creds.is_err(),
            "remote plaintext http:// proxy with credentials must be rejected"
        );

        let loopback_http_with_creds = validate_proxy_mode(&ProxyMode::CustomProxy {
            url: "http://alice:s3cr3t_pass@127.0.0.1:7890".into(),
        });
        assert!(
            loopback_http_with_creds.is_ok(),
            "loopback http:// proxy may carry credentials: {loopback_http_with_creds:?}"
        );

        let remote_https_with_creds = validate_proxy_mode(&ProxyMode::CustomProxy {
            url: "https://alice:s3cr3t_pass@proxy.example.com:8443".into(),
        });
        assert!(
            remote_https_with_creds.is_ok(),
            "https:// proxy with credentials should be allowed: {remote_https_with_creds:?}"
        );

        let malformed_err = validate_proxy_mode(&ProxyMode::CustomProxy {
            url: "https://alice:s3cr3t_pass@bad host:8443".into(),
        })
        .expect_err("malformed url must fail")
        .to_string();
        assert!(
            !malformed_err.contains("alice") && !malformed_err.contains("s3cr3t_pass"),
            "proxy validation error must never leak credentials: {malformed_err}"
        );

        assert!(
            validate_proxy_mode(&ProxyMode::CustomProxy {
                url: "https://***@proxy.example.com:8443".into(),
            })
            .is_err(),
            "literal redacted ***@ placeholder must be rejected"
        );
    }

    #[test]
    fn test_media_and_avatar_urls_allow_official_binance_cdns_and_block_untrusted_or_http() {
        let myqcloud_pgc = serde_json::json!(
            "https://public-1306379396.file.myqcloud.com/image/pgc/202508/2f23c0599b19307dd784d570f4b6a229.png"
        );
        let nftstatic_avatar = serde_json::json!(
            "https://public.nftstatic.com/static/nft/res/nft-cex/S3/1698378494921_hzo78p3h172tc2i4b6pygoz5p3sahd9a.png"
        );

        assert_eq!(
            parse_avatar_url(Some(&myqcloud_pgc)).as_deref(),
            Some("https://public-1306379396.file.myqcloud.com/image/pgc/202508/2f23c0599b19307dd784d570f4b6a229.png")
        );
        assert_eq!(
            parse_square_media_url(Some(&nftstatic_avatar)).as_deref(),
            Some("https://public.nftstatic.com/static/nft/res/nft-cex/S3/1698378494921_hzo78p3h172tc2i4b6pygoz5p3sahd9a.png")
        );
        assert_eq!(
            parse_avatar_url(Some(&nftstatic_avatar)).as_deref(),
            Some("https://public.nftstatic.com/static/nft/res/nft-cex/S3/1698378494921_hzo78p3h172tc2i4b6pygoz5p3sahd9a.png")
        );

        // Security boundaries: reject plaintext http://, arbitrary myqcloud buckets, and trackers
        assert_eq!(
            parse_avatar_url(Some(&serde_json::json!("http://public.bnbstatic.com/plain.png"))),
            None
        );
        assert_eq!(
            parse_avatar_url(Some(&serde_json::json!("https://evil-999999.file.myqcloud.com/a.png"))),
            None
        );
        assert_eq!(
            parse_avatar_url(Some(&serde_json::json!(
                "https://sub.public-1306379396.file.myqcloud.com/a.png"
            ))),
            None
        );
        assert_eq!(
            parse_avatar_url(Some(&serde_json::json!("https://evil.tracker.example/pixel.png"))),
            None
        );
        assert_eq!(
            parse_square_media_url(Some(&serde_json::json!("https://evil-999999.file.myqcloud.com/a.png"))),
            None
        );
    }

    #[tokio::test]
    async fn test_http_418_egress_cooldown_blocks_sibling_mirrors_shared_pool_and_probe() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let m1_hits = Arc::new(AtomicUsize::new(0));
        let m2_hits = Arc::new(AtomicUsize::new(0));
        let bapi_hits = Arc::new(AtomicUsize::new(0));

        let l1 = TcpListener::bind("127.0.0.1:0").await.expect("bind m1");
        let a1 = l1.local_addr().expect("addr m1");
        let m1_cnt = m1_hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l1.accept().await {
                let c = m1_cnt.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    c.fetch_add(1, Ordering::SeqCst);
                    let resp = "HTTP/1.1 418 I'm a teapot\r\nRetry-After: 12\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let l2 = TcpListener::bind("127.0.0.1:0").await.expect("bind m2");
        let a2 = l2.local_addr().expect("addr m2");
        let m2_cnt = m2_hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l2.accept().await {
                let c = m2_cnt.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    c.fetch_add(1, Ordering::SeqCst);
                    let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let l3 = TcpListener::bind("127.0.0.1:0").await.expect("bind bapi");
        let a3 = l3.local_addr().expect("addr bapi");
        let b_cnt = bapi_hits.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l3.accept().await {
                let c = b_cnt.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    c.fetch_add(1, Ordering::SeqCst);
                    let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let shared_cd = EgressCooldownRegistry::new();
        let fapi_pool = EndpointPool::new_with_cooldowns(
            vec![format!("http://{a1}"), format!("http://{a2}")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(2),
            shared_cd.clone(),
        )
        .expect("fapi pool");
        let bapi_pool = EndpointPool::new_with_cooldowns(
            vec![format!("http://{a3}")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(2),
            shared_cd,
        )
        .expect("bapi pool");

        let err1 = fapi_pool.get_json("/fapi/v1/time").await.expect_err("first 418");
        assert!(err1.is_ip_banned());
        assert_eq!(m1_hits.load(Ordering::SeqCst), 1);
        assert_eq!(m2_hits.load(Ordering::SeqCst), 0, "418 must abort sibling mirror immediately");

        let err2 = fapi_pool
            .get_json("/fapi/v1/time")
            .await
            .expect_err("second request must short-circuit via egress cooldown");
        assert!(err2.is_ip_banned());
        assert_eq!(m1_hits.load(Ordering::SeqCst), 1);
        assert_eq!(m2_hits.load(Ordering::SeqCst), 0, "second request must not hit sibling mirror");

        let err_bapi = bapi_pool
            .get_json("/bapi/test")
            .await
            .expect_err("shared egress cooldown must block bapi pool on same egress");
        assert!(err_bapi.is_ip_banned());
        assert_eq!(bapi_hits.load(Ordering::SeqCst), 0);

        let probed = fapi_pool.probe_all("/fapi/v1/time").await;
        assert!(probed.iter().all(|p| !p.healthy));
        assert_eq!(m1_hits.load(Ordering::SeqCst), 1, "probe_all must skip cooled-down egress");
        assert_eq!(m2_hits.load(Ordering::SeqCst), 0, "probe_all must skip cooled-down egress");
    }

    #[test]
    fn test_parse_retry_after_header_supports_integer_and_http_date_formats() {
        use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};
        let now_unix = 1_445_412_400; // 2015-10-21 07:26:40 GMT

        let mut h_int = HeaderMap::new();
        h_int.insert(RETRY_AFTER, HeaderValue::from_static("45"));
        assert_eq!(
            crate::endpoints::parse_retry_after_header_secs(&h_int, now_unix),
            Some(45)
        );

        let mut h_imf = HeaderMap::new();
        h_imf.insert(
            RETRY_AFTER,
            HeaderValue::from_static("Wed, 21 Oct 2015 07:28:00 GMT"),
        );
        assert_eq!(
            crate::endpoints::parse_retry_after_header_secs(&h_imf, now_unix),
            Some(80)
        );

        let mut h_rfc850 = HeaderMap::new();
        h_rfc850.insert(
            RETRY_AFTER,
            HeaderValue::from_static("Wednesday, 21-Oct-15 07:28:00 GMT"),
        );
        assert_eq!(
            crate::endpoints::parse_retry_after_header_secs(&h_rfc850, now_unix),
            Some(80)
        );

        let mut h_asctime = HeaderMap::new();
        h_asctime.insert(
            RETRY_AFTER,
            HeaderValue::from_static("Wed Oct 21 07:28:00 2015"),
        );
        assert_eq!(
            crate::endpoints::parse_retry_after_header_secs(&h_asctime, now_unix),
            Some(80)
        );

        let mut h_past = HeaderMap::new();
        h_past.insert(
            RETRY_AFTER,
            HeaderValue::from_static("Wed, 21 Oct 2015 07:20:00 GMT"),
        );
        assert_eq!(
            crate::endpoints::parse_retry_after_header_secs(&h_past, now_unix),
            Some(0)
        );
    }

    #[test]
    fn test_custom_proxy_validation_rejects_missing_port_and_extra_path_query_hash() {
        for bad in [
            "http://127.0.0.1",
            "http://[::1]",
            "https://proxy.example.com",
            "http://127.0.0.1:7890/extra",
            "http://127.0.0.1:7890?a=1",
            "http://127.0.0.1:7890#frag",
            "socks5://127.0.0.1:1080/path",
        ] {
            assert!(
                validate_proxy_mode(&ProxyMode::CustomProxy { url: bad.into() }).is_err(),
                "custom proxy '{bad}' must be rejected"
            );
        }
        for ok in [
            "http://127.0.0.1:7890",
            "http://[::1]:7890",
            "https://proxy.example.com:443",
            "socks5h://alice:pw@127.0.0.1:1080",
            "socks5h://alice:p@ss:123@[::1]:1080",
        ] {
            assert!(
                validate_proxy_mode(&ProxyMode::CustomProxy { url: ok.into() }).is_ok(),
                "valid custom proxy '{ok}' must be accepted"
            );
        }
    }

    #[tokio::test]
    async fn test_issue_575_429_total_inline_budget_caps_repeated_long_retry_after() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_bg = hits.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let h = hits_bg.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let resp = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 8\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = EndpointPool::new(
            vec![format!("http://{addr}")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(5),
        )
        .expect("pool");

        let started = std::time::Instant::now();
        let err = pool
            .get_json("/fapi/v1/time")
            .await
            .expect_err("repeated Retry-After: 8 must fail within total inline wait budget");
        let elapsed = started.elapsed();
        assert!(err.is_rate_limited(), "got {err}");
        assert!(
            elapsed < Duration::from_secs(14),
            "429 inline retries must cap total wait instead of sleeping 24-37s (elapsed={elapsed:?})"
        );
        assert!(
            hits.load(Ordering::SeqCst) <= 2,
            "must stop after 1 inline retry when second 8s wait would blow budget, hits={}",
            hits.load(Ordering::SeqCst)
        );
        srv.abort();
    }

    #[tokio::test]
    async fn test_issue_575_minus_1003_parses_unban_timestamp_and_arms_cooldown() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        use std::time::{SystemTime, UNIX_EPOCH};

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_bg = hits.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let h = hits_bg.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    h.fetch_add(1, Ordering::SeqCst);
                    let until_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0)
                        + 45_000;
                    let body = format!(
                        r#"{{"code":-1003,"msg":"Way too many requests; IP(1.2.3.4) banned until {until_ms}. Please use the websocket."}}"#
                    );
                    let resp = format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = EndpointPool::new(
            vec![format!("http://{addr}")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(3),
        )
        .expect("pool");

        let started = std::time::Instant::now();
        let err = pool
            .get_json("/fapi/v1/time")
            .await
            .expect_err("-1003 banned until +45s must fail fast");
        assert!(err.is_ip_banned(), "expected IpBanned semantics for -1003 ban, got {err}");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "long -1003 ban must skip inline retries"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Second call must hit local cooldown without touching server
        let _ = pool.get_json("/fapi/v1/time").await.expect_err("cooldown active");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        srv.abort();
    }

    #[tokio::test]
    async fn test_issue_575_5xx_applies_short_backoff_before_mirror_failover() {
        let listener_a = TcpListener::bind("127.0.0.1:0").await.expect("bind a");
        let addr_a = listener_a.local_addr().expect("addr a");
        let listener_b = TcpListener::bind("127.0.0.1:0").await.expect("bind b");
        let addr_b = listener_b.local_addr().expect("addr b");

        let srv_a = tokio::spawn(async move {
            if let Ok((mut s, _)) = listener_a.accept().await {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf).await;
                let resp = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        let srv_b = tokio::spawn(async move {
            if let Ok((mut s, _)) = listener_b.accept().await {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf).await;
                let body = r#"{"ok":true}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let pool = EndpointPool::new(
            vec![format!("http://{addr_a}"), format!("http://{addr_b}")],
            ProxyMode::DirectFirstAuto,
            Duration::from_secs(3),
        )
        .expect("pool");

        let started = std::time::Instant::now();
        let res = pool.get_json("/fapi/v1/time").await.expect("mirror B succeeds");
        assert_eq!(res["ok"], true);
        assert!(
            started.elapsed() >= Duration::from_millis(140),
            "5xx mirror failover must wait short backoff before hitting next mirror (elapsed={:?})",
            started.elapsed()
        );
        srv_a.abort();
        srv_b.abort();
    }
}
