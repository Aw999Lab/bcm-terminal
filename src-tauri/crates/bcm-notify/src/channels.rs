use crate::{ChannelKind, ChannelSecrets, NotifyEndpointOverrides, NotifyError};
use bcm_binance::ProxyHttpClients;
use bcm_core::{AlertEvent, AlertSeverity};
use serde_json::json;

fn field_label_zh(name: &str) -> &str {
    match name {
        "feishu_webhook_url" => "飞书 Webhook 地址",
        "pushplus_token" => "PushPlus Token",
        "wxpusher_app_token" => "WxPusher AppToken",
        "wxpusher_uid" => "WxPusher UID",
        "miaotixing_id" => "喵提醒 ID",
        "ntfy_topic_url" => "ntfy 安卓频道",
        other => other,
    }
}

fn require_non_blank<'a>(val: Option<&'a String>, name: &str) -> Result<&'a str, NotifyError> {
    let trimmed = val.map(|s| s.trim()).unwrap_or("");
    if trimmed.is_empty() {
        let label = field_label_zh(name);
        return Err(NotifyError::InvalidConfig(format!(
            "{label} 不能为空，请先填写并保存配置"
        )));
    }
    Ok(trimmed)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn map_reqwest_err(e: reqwest::Error) -> NotifyError {
    // Strip the target URL so webhook secrets are never exposed in user-visible errors.
    let detail = if e.is_timeout() {
        "请求超时，请检查本机网络或代理连通性".to_string()
    } else if e.is_connect() {
        "无法连接到通知服务器，请检查网络或代理设置".to_string()
    } else if e.is_decode() || e.is_body() {
        "通知服务响应读取异常，请稍后重试".to_string()
    } else {
        let _ = e.without_url();
        "网络请求失败，请检查本机网络或代理设置".to_string()
    };
    NotifyError::HttpFailed(detail)
}

/// Validates a Feishu webhook URL, requiring `https://` for non-loopback hosts.
pub fn validate_feishu_webhook_url(raw: &str) -> Result<String, NotifyError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(NotifyError::InvalidConfig(
            "飞书 Webhook 地址不能为空，请先填写并保存配置".into(),
        ));
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| {
        NotifyError::InvalidConfig(
            "飞书 Webhook 地址格式无效，请核对完整 https:// 地址".into(),
        )
    })?;
    bcm_core::validate_https_or_loopback_parts(
        parsed.scheme(),
        parsed.host_str(),
        !parsed.username().is_empty() || parsed.password().is_some(),
        "飞书 Webhook 地址",
    )
    .map_err(NotifyError::InvalidConfig)?;
    Ok(trimmed.to_string())
}

/// Validates an ntfy topic shorthand (e.g. `bcm-my-secret`) or full HTTPS/loopback topic URL,
/// returning `(server_root_url, topic_name)`.
pub fn validate_ntfy_topic_url(raw: &str) -> Result<(String, String), NotifyError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(NotifyError::InvalidConfig(
            "ntfy 安卓频道不能为空，请先填写私密频道名或完整地址".into(),
        ));
    }
    if !trimmed.contains("://") {
        let valid_short = (3..=64).contains(&trimmed.len())
            && trimmed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !valid_short {
            return Err(NotifyError::InvalidConfig(
                "ntfy 频道名格式无效：请填写 3–64 位字母/数字/-/_（如 bcm-my-secret），或完整 https://ntfy.sh/... 地址".into(),
            ));
        }
        return Ok(("https://ntfy.sh".to_string(), trimmed.to_string()));
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|e| {
        NotifyError::InvalidConfig(format!(
            "ntfy 频道地址格式无效（{e}），请核对完整 https:// 地址或直接填写频道名"
        ))
    })?;
    bcm_core::validate_https_or_loopback_parts(
        parsed.scheme(),
        parsed.host_str(),
        !parsed.username().is_empty() || parsed.password().is_some(),
        "ntfy 频道地址",
    )
    .map_err(NotifyError::InvalidConfig)?;

    let topic = parsed.path().trim_matches('/');
    if topic.is_empty() || topic.contains('/') || parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(NotifyError::InvalidConfig(
            "ntfy 频道地址末尾必须只包含单个频道名（例如 https://ntfy.sh/你的私密频道）".into(),
        ));
    }
    let origin = parsed.origin().ascii_serialization();
    if !origin.starts_with("http://") && !origin.starts_with("https://") {
        return Err(NotifyError::InvalidConfig("ntfy 频道地址缺少有效的服务器源".into()));
    }
    Ok((origin, topic.to_string()))
}

pub fn validate_channel_credentials(
    kind: ChannelKind,
    secrets: &ChannelSecrets,
) -> Result<(), NotifyError> {
    match kind {
        ChannelKind::FeishuWebhook => {
            let url = require_non_blank(
                secrets.feishu_webhook_url.as_deref(),
                "feishu_webhook_url",
            )?;
            validate_feishu_webhook_url(url)?;
            Ok(())
        }
        ChannelKind::WechatPushPlus | ChannelKind::VoicePhonePushPlus => {
            require_non_blank(secrets.pushplus_token.as_deref(), "pushplus_token")?;
            Ok(())
        }
        ChannelKind::WechatWxPusher => {
            require_non_blank(secrets.wxpusher_app_token.as_deref(), "wxpusher_app_token")?;
            require_non_blank(secrets.wxpusher_uid.as_deref(), "wxpusher_uid")?;
            Ok(())
        }
        ChannelKind::VoicePhoneMiaotixing => {
            require_non_blank(secrets.miaotixing_id.as_deref(), "miaotixing_id")?;
            Ok(())
        }
        ChannelKind::NtfyPush => {
            let raw = require_non_blank(secrets.ntfy_topic_url.as_deref(), "ntfy_topic_url")?;
            validate_ntfy_topic_url(raw)?;
            Ok(())
        }
    }
}

pub async fn send_channel_payload(
    http: &ProxyHttpClients,
    endpoints: &NotifyEndpointOverrides,
    kind: ChannelKind,
    event: &AlertEvent,
    secrets: &ChannelSecrets,
) -> Result<(), NotifyError> {
    validate_channel_credentials(kind, secrets)?;

    match kind {
        ChannelKind::FeishuWebhook => {
            let url = secrets
                .feishu_webhook_url
                .as_deref()
                .map(String::as_str)
                .unwrap_or("")
                .trim();
            let body = build_feishu_card_payload(event);
            let resp = http
                .send_non_idempotent_with_connect_fallback(url, |c| c.post(url).json(&body))
                .await
                .map_err(map_reqwest_err)?;
            verify_provider_response(resp, &["code", "StatusCode"], &[0]).await
        }
        ChannelKind::WechatPushPlus => {
            let token = secrets
                .pushplus_token
                .as_deref()
                .map(String::as_str)
                .unwrap_or("")
                .trim();
            let body = json!({
                "token": token,
                "title": event.title,
                "content": format!("### {}\n\n- **摘要**：{}\n- **标的**：{}", event.title, event.summary, event.symbol.as_deref().unwrap_or("-")),
                "template": "markdown",
                "channel": "wechat"
            });
            let url = &endpoints.pushplus_wechat_url;
            let resp = http
                .send_non_idempotent_with_connect_fallback(url, |c| c.post(url).json(&body))
                .await
                .map_err(map_reqwest_err)?;
            verify_provider_response(resp, &["code"], &[200]).await
        }
        ChannelKind::WechatWxPusher => {
            let app_token = secrets
                .wxpusher_app_token
                .as_deref()
                .map(String::as_str)
                .unwrap_or("")
                .trim();
            let uid = secrets
                .wxpusher_uid
                .as_deref()
                .map(String::as_str)
                .unwrap_or("")
                .trim();
            let body = json!({
                "appToken": app_token,
                "summary": event.title,
                "content": format!("### {}\n\n{}", event.title, event.summary),
                "contentType": 3,
                "uids": [uid]
            });
            let url = &endpoints.wxpusher_url;
            let resp = http
                .send_non_idempotent_with_connect_fallback(url, |c| c.post(url).json(&body))
                .await
                .map_err(map_reqwest_err)?;
            verify_provider_response(resp, &["code"], &[1000]).await
        }
        ChannelKind::VoicePhonePushPlus => {
            let token = secrets
                .pushplus_token
                .as_deref()
                .map(String::as_str)
                .unwrap_or("")
                .trim();
            // PushPlus voice call reads `title` aloud on pickup; include concise summary in `title`.
            let spoken = truncate_chars(
                &format!("币安紧急提醒：{}，{}", event.title, event.summary),
                160,
            );
            let body = json!({
                "token": token,
                "title": spoken,
                "content": spoken,
                "template": "txt",
                "channel": "voice"
            });
            let url = &endpoints.pushplus_voice_url;
            let resp = http
                .send_non_idempotent_with_connect_fallback(url, |c| c.post(url).json(&body))
                .await
                .map_err(map_reqwest_err)?;
            verify_provider_response(resp, &["code"], &[200]).await
        }
        ChannelKind::VoicePhoneMiaotixing => {
            let id = secrets
                .miaotixing_id
                .as_deref()
                .map(String::as_str)
                .unwrap_or("")
                .trim();
            let spoken = truncate_chars(&format!("{} {}", event.title, event.summary), 160);
            let url = &endpoints.miaotixing_url;
            let resp = http
                .send_non_idempotent_with_connect_fallback(url, |c| {
                    c.post(url)
                        .form(&[("id", id), ("text", spoken.as_str()), ("type", "json")])
                })
                .await
                .map_err(map_reqwest_err)?;
            verify_provider_response(resp, &["code"], &[0, 200]).await
        }
        ChannelKind::NtfyPush => {
            let raw = secrets
                .ntfy_topic_url
                .as_deref()
                .map(String::as_str)
                .unwrap_or("")
                .trim();
            let (server_root, topic) = validate_ntfy_topic_url(raw)?;
            let priority = if event.severity == AlertSeverity::CriticalPhone {
                5
            } else {
                4
            };
            let tags: &[&str] = if event.severity == AlertSeverity::CriticalPhone {
                &["rotating_light", "bell"]
            } else {
                &["chart_with_upwards_trend"]
            };
            let body = json!({
                "topic": topic,
                "title": truncate_chars(&event.title, 120),
                "message": truncate_chars(&event.summary, 600),
                "priority": priority,
                "tags": tags
            });
            let resp = http
                .send_non_idempotent_with_connect_fallback(&server_root, |c| {
                    c.post(&server_root).json(&body)
                })
                .await
                .map_err(map_reqwest_err)?;
            let status = resp.status();
            if !status.is_success() {
                return Err(NotifyError::HttpFailed(format!(
                    "ntfy 推送返回异常状态（HTTP {}），请核对频道名称或网络连通性",
                    status.as_u16()
                )));
            }
            Ok(())
        }
    }
}

fn extract_code_as_i64(val: &serde_json::Value) -> Option<i64> {
    let finite_to_i64 = |f: f64| -> Option<i64> {
        if !f.is_finite() {
            return None;
        }
        let trunc = f.trunc();
        (trunc >= (i64::MIN as f64) && trunc < (i64::MAX as f64)).then_some(trunc as i64)
    };
    if let Some(n) = val.as_i64() {
        return Some(n);
    }
    if let Some(u) = val.as_u64() {
        return i64::try_from(u).ok();
    }
    if let Some(f) = val.as_f64() {
        return finite_to_i64(f);
    }
    val.as_str().and_then(|s| {
        let t = s.trim();
        t.parse::<i64>()
            .ok()
            .or_else(|| t.parse::<f64>().ok().and_then(finite_to_i64))
    })
}

async fn verify_provider_response(
    resp: reqwest::Response,
    code_fields: &[&str],
    accepted_codes: &[i64],
) -> Result<(), NotifyError> {
    let status = resp.status();
    if !status.is_success() {
        return Err(NotifyError::HttpFailed(format!(
            "通知服务返回异常状态（HTTP {}），请核对通道密钥或网络连通性",
            status.as_u16()
        )));
    }

    let text = bcm_binance::read_response_text_limited(resp, bcm_binance::MAX_NOTIFY_RESPONSE_BYTES)
        .await
        .map_err(NotifyError::HttpFailed)?;
    if text.trim().is_empty() {
        return Err(NotifyError::HttpFailed(
            "通知服务返回空响应，请稍后重试或核对密钥是否有效".into(),
        ));
    }

    let json: serde_json::Value = serde_json::from_str(&text)
        .map_err(|_| NotifyError::HttpFailed("通知服务返回了无法解析的响应格式，请核对接口地址或稍后重试".into()))?;

    for field in code_fields {
        if let Some(raw_val) = json.get(*field) {
            let Some(code_num) = extract_code_as_i64(raw_val) else {
                return Err(NotifyError::HttpFailed(format!(
                    "通知服务返回的状态字段 '{field}' 格式异常"
                )));
            };
            if accepted_codes.contains(&code_num) {
                return Ok(());
            }
            let msg = json
                .get("msg")
                .or_else(|| json.get("message"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("请核对密钥、额度或参数配置");
            return Err(NotifyError::HttpFailed(format!(
                "服务商拒绝请求（状态码 {code_num}）：{msg}"
            )));
        }
    }

    Err(NotifyError::HttpFailed(
        "通知服务响应缺少状态码字段，请核对接口地址或密钥配置".into(),
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeishuAlarmCardContext {
    pub ring_count: u32,
    pub interval_secs: u64,
    pub desktop_stop_url: String,
    pub lan_stop_url: Option<String>,
    pub merged_count: u32,
}

fn build_feishu_card_payload(event: &AlertEvent) -> serde_json::Value {
    let template_color = match event.severity {
        AlertSeverity::CriticalPhone => "red",
        AlertSeverity::Important => "orange",
        AlertSeverity::Info => "wathet",
    };
    let symbol_badge = event.symbol.as_deref().unwrap_or("SYSTEM");
    json!({
        "msg_type": "interactive",
        "card": {
            "header": {
                "template": template_color,
                "title": {
                    "tag": "plain_text",
                    "content": format!("[{}] {}", symbol_badge, event.title)
                }
            },
            "elements": [
                {
                    "tag": "div",
                    "text": {
                        "tag": "lark_md",
                        "content": format!("**详情**：{}\n**级别**：`{}`", event.summary, event.severity.label_zh())
                    }
                }
            ]
        }
    })
}

pub fn build_feishu_alarm_card_payload(
    event: &AlertEvent,
    ctx: &FeishuAlarmCardContext,
) -> serde_json::Value {
    let symbol_badge = event.symbol.as_deref().unwrap_or("带单监控");
    let merged_note = if ctx.merged_count > 1 {
        format!("（本轮已合并 {} 条强提醒）", ctx.merged_count)
    } else {
        String::new()
    };
    let mut actions = vec![json!({
        "tag": "button",
        "text": {
            "tag": "plain_text",
            "content": "电脑端一键停止闹钟"
        },
        "type": "danger",
        "url": ctx.desktop_stop_url
    })];
    if let Some(ref lan_url) = ctx.lan_stop_url {
        let trimmed = lan_url.trim();
        if !trimmed.is_empty() {
            actions.push(json!({
                "tag": "button",
                "text": {
                    "tag": "plain_text",
                    "content": "手机同局域网一键停止"
                },
                "type": "primary",
                "url": trimmed
            }));
        }
    }
    json!({
        "msg_type": "interactive",
        "card": {
            "config": {
                "wide_screen_mode": true
            },
            "header": {
                "template": "red",
                "title": {
                    "tag": "plain_text",
                    "content": format!("[{}] 持续强提醒闹钟（第 {} 次）", symbol_badge, ctx.ring_count)
                }
            },
            "elements": [
                {
                    "tag": "div",
                    "text": {
                        "tag": "lark_md",
                        "content": format!(
                            "<at id=all></at>\n**触发事件**：{}\n**详细上下文**：{}\n**闹钟状态**：`持续连响中 · 每 {} 秒循环`{}\n请立即核对行情或带单员操作，手动停止前将持续响铃。",
                            event.title,
                            event.summary,
                            ctx.interval_secs,
                            merged_note
                        )
                    }
                },
                {
                    "tag": "action",
                    "actions": actions
                }
            ]
        }
    })
}

pub async fn send_feishu_alarm_payload(
    http: &ProxyHttpClients,
    event: &AlertEvent,
    ctx: &FeishuAlarmCardContext,
    secrets: &ChannelSecrets,
) -> Result<(), NotifyError> {
    validate_channel_credentials(ChannelKind::FeishuWebhook, secrets)?;
    let url = secrets
        .feishu_webhook_url
        .as_deref()
        .map(String::as_str)
        .unwrap_or("")
        .trim();
    let body = build_feishu_alarm_card_payload(event, ctx);
    let resp = http
        .send_non_idempotent_with_connect_fallback(url, |c| c.post(url).json(&body))
        .await
        .map_err(map_reqwest_err)?;
    verify_provider_response(resp, &["code", "StatusCode"], &[0]).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use bcm_core::AlertCategory;

    #[test]
    fn test_feishu_card_payload_uses_chinese_severity_label_not_debug_enum() {
        let ev = AlertEvent {
            id: "a1".into(),
            category: AlertCategory::TraderAction,
            severity: AlertSeverity::CriticalPhone,
            cooldown_key: "k1".into(),
            title: "测试告警".into(),
            summary: "仓位变化".into(),
            symbol: Some("BTCUSDT".into()),
            timestamp_ms: 1_000,
        };
        let payload = build_feishu_card_payload(&ev);
        let content = payload["card"]["elements"][0]["text"]["content"]
            .as_str()
            .expect("markdown content");
        assert!(content.contains("紧急强提醒（电话）"), "expected Chinese label: {content}");
        assert!(!content.contains("CriticalPhone"), "must not leak Debug enum: {content}");
    }

    #[test]
    fn test_issue_660_feishu_alarm_card_includes_red_header_at_all_and_stop_buttons() {
        let ev = AlertEvent {
            id: "a2".into(),
            category: AlertCategory::TraderAction,
            severity: AlertSeverity::Important,
            cooldown_key: "trader:p1:BTCUSDT:Long:entry".into(),
            title: "[鎏渊] BTCUSDT 新开多 1.5000".into(),
            summary: "开仓均价 95,000.00 · 标记价 95,100.00".into(),
            symbol: Some("BTCUSDT".into()),
            timestamp_ms: 2_000,
        };
        let ctx = FeishuAlarmCardContext {
            ring_count: 3,
            interval_secs: 15,
            desktop_stop_url: "http://127.0.0.1:45678/stop?token=tok123".into(),
            lan_stop_url: Some("http://192.168.1.50:45678/stop?token=tok123".into()),
            merged_count: 2,
        };
        let payload = build_feishu_alarm_card_payload(&ev, &ctx);
        assert_eq!(payload["msg_type"], "interactive");
        assert_eq!(payload["card"]["header"]["template"], "red");
        let header_title = payload["card"]["header"]["title"]["content"].as_str().unwrap();
        assert!(header_title.contains("第 3 次"));
        let md = payload["card"]["elements"][0]["text"]["content"]
            .as_str()
            .unwrap();
        assert!(md.contains("<at id=all></at>"), "must @all: {md}");
        assert!(md.contains("每 15 秒循环"));
        assert!(md.contains("本轮已合并 2 条强提醒"));
        let actions = payload["card"]["elements"][1]["actions"]
            .as_array()
            .unwrap();
        assert_eq!(actions.len(), 2);
        assert_eq!(
            actions[0]["url"],
            "http://127.0.0.1:45678/stop?token=tok123"
        );
        assert_eq!(
            actions[1]["url"],
            "http://192.168.1.50:45678/stop?token=tok123"
        );
    }

    #[test]
    fn test_validate_ntfy_topic_url_accepts_shorthand_and_rejects_bad_paths() {
        assert_eq!(
            validate_ntfy_topic_url("bcm-my-alert_01").unwrap(),
            ("https://ntfy.sh".to_string(), "bcm-my-alert_01".to_string())
        );
        assert_eq!(
            validate_ntfy_topic_url("https://ntfy.sh/btc-signal").unwrap(),
            ("https://ntfy.sh".to_string(), "btc-signal".to_string())
        );
        assert!(validate_ntfy_topic_url("ab").is_err());
        assert!(validate_ntfy_topic_url("https://ntfy.sh/").is_err());
        assert!(validate_ntfy_topic_url("https://ntfy.sh/a/b").is_err());
    }

    #[tokio::test]
    async fn test_issue_640_notify_verify_provider_response_rejects_oversized_body() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        bcm_binance::ensure_rustls_provider();
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let headers = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 5242880\r\nConnection: close\r\n\r\n";
                    let _ = sock.write_all(headers.as_bytes()).await;
                });
            }
        });

        let resp = bcm_binance::new_reqwest_client_builder()
            .build()
            .expect("build")
            .get(format!("http://{addr}/"))
            .send()
            .await
            .expect("send");
        let err = verify_provider_response(resp, &["code"], &[0])
            .await
            .expect_err("oversized notify response must fail");
        assert!(
            err.to_string().contains("超出上限"),
            "expected size limit error, got: {err}"
        );
        srv.abort();
    }
}
