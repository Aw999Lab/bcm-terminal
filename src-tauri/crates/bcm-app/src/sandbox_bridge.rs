//! Sandbox-only local loopback automation bridge (`127.0.0.1`) for platforms
//! whose native WebView does not expose Chromium CDP (e.g., macOS WKWebView).
//!
//! Security invariants:
//! - Strictly disabled unless `state.is_sandbox()` (`BCM_PROFILE=dogfood*`) AND
//!   `BCM_SANDBOX_BRIDGE_PORT` (`1024..=65535`) is explicitly configured.
//! - Binds exclusively to `127.0.0.1`.
//! - Rejects any request with an `Origin` header (CSRF protection).
//! - Requires a matching `X-BCM-Bridge-Token` header on every endpoint.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
#[cfg(desktop)]
use std::sync::Arc;
use tokio::sync::oneshot;

#[cfg(desktop)]
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeEvalReply {
    pub ok: bool,
    pub value: Option<serde_json::Value>,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct SandboxBridgeState {
    pending_replies: Mutex<HashMap<String, oneshot::Sender<BridgeEvalReply>>>,
    next_id: AtomicU64,
    token: OnceLock<String>,
}

impl SandboxBridgeState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_token(&self, token: String) {
        let _ = self.token.set(token);
    }

    pub fn token(&self) -> Option<&str> {
        self.token.get().map(String::as_str)
    }

    pub fn allocate_reply_channel(&self) -> (String, oneshot::Receiver<BridgeEvalReply>) {
        let seq = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let id = format!("sb-{seq}");
        let (tx, rx) = oneshot::channel();
        if let Ok(mut guard) = self.pending_replies.lock() {
            guard.insert(id.clone(), tx);
        }
        (id, rx)
    }

    pub fn cancel_reply_channel(&self, id: &str) {
        if let Ok(mut guard) = self.pending_replies.lock() {
            guard.remove(id);
        }
    }

    pub fn complete_reply(&self, id: &str, reply: BridgeEvalReply) -> bool {
        let sender = self
            .pending_replies
            .lock()
            .ok()
            .and_then(|mut guard| guard.remove(id));
        match sender {
            Some(tx) => tx.send(reply).is_ok(),
            None => false,
        }
    }
}

pub fn parse_sandbox_bridge_port(raw: Option<&str>) -> Option<u16> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let port: u16 = trimmed.parse().ok()?;
    if port < 1024 {
        return None;
    }
    Some(port)
}

pub fn resolve_or_generate_bridge_token(env_token: Option<&str>) -> String {
    if let Some(tok) = env_token.map(str::trim).filter(|s| !s.is_empty()) {
        return tok.to_string();
    }
    use std::hash::{BuildHasher, Hasher};
    let mut h1 = std::collections::hash_map::RandomState::new().build_hasher();
    let mut h2 = std::collections::hash_map::RandomState::new().build_hasher();
    h1.write_u32(std::process::id());
    h2.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
    );
    format!("{:016x}{:016x}", h1.finish(), h2.finish())
}

#[cfg(desktop)]
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let max_len = ab.len().max(bb.len());
    let mut diff = ab.len() ^ bb.len();
    for i in 0..max_len {
        let x = *ab.get(i).unwrap_or(&0);
        let y = *bb.get(i).unwrap_or(&0);
        diff |= usize::from(x ^ y);
    }
    diff == 0 && !ab.is_empty()
}

#[cfg(desktop)]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EvalRequestBody {
    script: String,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

#[cfg(desktop)]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResizeRequestBody {
    width: f64,
    height: f64,
}

#[cfg(desktop)]
const SANDBOX_OBSERVER_PRELUDE_JS: &str = r#"
(() => {
  if (window.__BCM_SANDBOX_OBS__) return;
  const obs = { consoleErrors: [], pageErrors: [] };
  const pushItem = (arr, text) => {
    try {
      arr.push({ at: new Date().toISOString(), text: String(text ?? '') });
      if (arr.length > 200) arr.shift();
    } catch (_) {}
  };
  const origError = console.error ? console.error.bind(console) : null;
  console.error = (...args) => {
    const text = args.map((a) => {
      if (a instanceof Error) return a.stack || a.message || String(a);
      if (typeof a === 'string') return a;
      try { return JSON.stringify(a); } catch (_) { return String(a); }
    }).join(' ');
    pushItem(obs.consoleErrors, text);
    if (origError) origError(...args);
  };
  window.addEventListener('error', (ev) => {
    const msg = ev?.error?.stack || ev?.message || 'Unknown error';
    pushItem(obs.pageErrors, msg);
  });
  window.addEventListener('unhandledrejection', (ev) => {
    const reason = ev?.reason;
    const msg = reason instanceof Error ? (reason.stack || reason.message) : String(reason ?? 'Unhandled rejection');
    pushItem(obs.pageErrors, msg);
  });
  window.__BCM_SANDBOX_OBS__ = obs;
})();
"#;

#[cfg(desktop)]
fn build_eval_wrapper_js(reply_id: &str, user_script: &str) -> String {
    let id_json = serde_json::to_string(reply_id).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"{SANDBOX_OBSERVER_PRELUDE_JS}
(async () => {{
  const __replyId = {id_json};
  const __send = (ok, value, error) => {{
    try {{
      const internals = window.__TAURI_INTERNALS__;
      if (internals && typeof internals.invoke === 'function') {{
        internals.invoke('sandbox_bridge_reply', {{
          id: __replyId,
          ok: Boolean(ok),
          value: value === undefined ? null : value,
          error: error === undefined || error === null ? null : String(error),
        }}).catch(() => {{}});
      }}
    }} catch (_) {{}}
  }};
  try {{
    const __result = await (async () => {{
      {user_script}
    }})();
    let __safeValue = null;
    if (__result !== undefined) {{
      __safeValue = JSON.parse(JSON.stringify(__result));
    }}
    __send(true, __safeValue, null);
  }} catch (__err) {{
    const __msg = __err instanceof Error ? (__err.stack || __err.message || String(__err)) : String(__err);
    __send(false, null, __msg);
  }}
}})();
"#
    )
}

#[cfg(desktop)]
pub async fn evaluate_in_main_window(
    app: &AppHandle,
    bridge: &SandboxBridgeState,
    script: &str,
    timeout_ms: u64,
) -> Result<BridgeEvalReply, String> {
    let Some(main_win) = app.get_webview_window("main") else {
        return Err("主窗口尚未初始化".to_string());
    };
    let (id, rx) = bridge.allocate_reply_channel();
    let wrapped = build_eval_wrapper_js(&id, script);
    if let Err(err) = main_win.eval(&wrapped) {
        bridge.cancel_reply_channel(&id);
        return Err(format!("WebView 脚本注入失败: {err}"));
    }
    let clamped_ms = timeout_ms.clamp(500, 60_000);
    match tokio::time::timeout(std::time::Duration::from_millis(clamped_ms), rx).await {
        Ok(Ok(reply)) => Ok(reply),
        Ok(Err(_)) => {
            bridge.cancel_reply_channel(&id);
            Err("WebView 回传通道已关闭".to_string())
        }
        Err(_) => {
            bridge.cancel_reply_channel(&id);
            Err(format!("WebView 脚本执行超时（>{clamped_ms}ms）"))
        }
    }
}

#[cfg(target_os = "macos")]
async fn capture_main_window_png(app: &AppHandle) -> Result<Vec<u8>, String> {
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
    use objc2_foundation::{NSDictionary, NSError};
    use objc2_web_kit::WKWebView;

    let Some(main_win) = app.get_webview_window("main") else {
        return Err("主窗口尚未初始化".to_string());
    };
    let (tx, rx) = oneshot::channel::<Result<Vec<u8>, String>>();
    let tx_cell = Arc::new(Mutex::new(Some(tx)));
    let tx_outer = tx_cell.clone();

    main_win
        .with_webview(move |wv| {
            let ptr = wv.inner() as *const WKWebView;
            if ptr.is_null() {
                if let Some(sender) = tx_outer.lock().ok().and_then(|mut g| g.take()) {
                    let _ = sender.send(Err("WKWebView 句柄为空".to_string()));
                }
                return;
            }
            let tx_cb = tx_outer.clone();
            let block = RcBlock::new(move |img_ptr: *mut NSImage, err_ptr: *mut NSError| {
                let outcome = (|| -> Result<Vec<u8>, String> {
                    if !err_ptr.is_null() {
                        // SAFETY: `err_ptr` is non-null and provided by WebKit on the main thread callback.
                        let err_ref = unsafe { &*err_ptr };
                        return Err(format!(
                            "WKWebView 截图失败: {}",
                            err_ref.localizedDescription()
                        ));
                    }
                    if img_ptr.is_null() {
                        return Err("WKWebView 返回空截图对象".to_string());
                    }
                    // SAFETY: `img_ptr` is non-null and provided by WebKit for the duration of the callback.
                    let img: Retained<NSImage> = unsafe {
                        Retained::retain(img_ptr)
                            .ok_or_else(|| "无法持有 NSImage 引用".to_string())?
                    };
                    let tiff = img
                        .TIFFRepresentation()
                        .ok_or_else(|| "无法生成 TIFF 图像数据".to_string())?;
                    let rep = NSBitmapImageRep::imageRepWithData(&tiff)
                        .ok_or_else(|| "无法解析 NSBitmapImageRep".to_string())?;
                    let empty_props = NSDictionary::new();
                    // SAFETY: empty properties dictionary is valid for PNG encoding.
                    let png_data = unsafe {
                        rep.representationUsingType_properties(
                            NSBitmapImageFileType::PNG,
                            &empty_props,
                        )
                    }
                    .ok_or_else(|| "PNG 编码失败".to_string())?;
                    Ok(png_data.to_vec())
                })();
                if let Some(sender) = tx_cb.lock().ok().and_then(|mut g| g.take()) {
                    let _ = sender.send(outcome);
                }
            });
            // SAFETY: called on the main thread inside `with_webview` with a valid WKWebView pointer.
            unsafe {
                let wk: &WKWebView = &*ptr;
                wk.takeSnapshotWithConfiguration_completionHandler(None, &block);
            }
        })
        .map_err(|e| format!("调度主线程截图失败: {e}"))?;

    match tokio::time::timeout(std::time::Duration::from_secs(12), rx).await {
        Ok(Ok(res)) => res,
        Ok(Err(_)) => Err("截图回传通道提前关闭".to_string()),
        Err(_) => Err("WKWebView 截图超时（>12s）".to_string()),
    }
}

#[cfg(all(desktop, not(target_os = "macos")))]
async fn capture_main_window_png(_app: &AppHandle) -> Result<Vec<u8>, String> {
    Err("当前平台请使用 Chromium CDP 截图接口".to_string())
}

#[cfg(desktop)]
async fn write_http_response(
    stream: &mut tokio::net::TcpStream,
    status_line: &str,
    content_type: &str,
    body: &[u8],
) {
    use tokio::io::AsyncWriteExt;
    let header = format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes()).await;
    let _ = stream.write_all(body).await;
    let _ = stream.flush().await;
}

#[cfg(desktop)]
async fn write_json_response(
    stream: &mut tokio::net::TcpStream,
    status_line: &str,
    val: &serde_json::Value,
) {
    let body = serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec());
    write_http_response(stream, status_line, "application/json; charset=utf-8", &body).await;
}

#[cfg(desktop)]
struct ParsedHttpRequest {
    method: String,
    target: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

#[cfg(desktop)]
async fn read_http_request(stream: &mut tokio::net::TcpStream) -> Result<ParsedHttpRequest, String> {
    use tokio::io::AsyncReadExt;

    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end;
    loop {
        if buf.len() > 256 * 1024 {
            return Err("请求头过大".to_string());
        }
        let n = tokio::time::timeout(std::time::Duration::from_secs(5), stream.read(&mut tmp))
            .await
            .map_err(|_| "读取请求超时".to_string())?
            .map_err(|e| format!("读取请求失败: {e}"))?;
        if n == 0 {
            return Err("连接提前断开".to_string());
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos;
            break;
        }
    }

    let head_str = std::str::from_utf8(&buf[..header_end])
        .map_err(|_| "请求头非有效 UTF-8".to_string())?;
    let mut lines = head_str.split("\r\n");
    let req_line = lines.next().ok_or_else(|| "缺少 HTTP 请求行".to_string())?;
    let mut req_parts = req_line.split_whitespace();
    let method = req_parts
        .next()
        .ok_or_else(|| "缺少 HTTP 方法".to_string())?
        .to_ascii_uppercase();
    let target = req_parts
        .next()
        .ok_or_else(|| "缺少请求路径".to_string())?
        .to_string();

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    if content_len > 2 * 1024 * 1024 {
        return Err("请求体超过 2 MiB 上限".to_string());
    }

    let body_start = header_end + 4;
    let mut body = buf[body_start..].to_vec();
    while body.len() < content_len {
        let n = tokio::time::timeout(std::time::Duration::from_secs(5), stream.read(&mut tmp))
            .await
            .map_err(|_| "读取请求体超时".to_string())?
            .map_err(|e| format!("读取请求体失败: {e}"))?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_len);

    Ok(ParsedHttpRequest {
        method,
        target,
        headers,
        body,
    })
}

#[cfg(desktop)]
pub fn authorize_bridge_request(
    headers: &HashMap<String, String>,
    expected_token: &str,
) -> Result<(), (&'static str, &'static str)> {
    if headers.contains_key("origin") {
        return Err(("403 Forbidden", "禁止携带 Origin 跨域调用沙箱测试桥"));
    }
    let provided = headers
        .get("x-bcm-bridge-token")
        .map(String::as_str)
        .unwrap_or("");
    if !constant_time_eq(provided, expected_token) {
        return Err(("401 Unauthorized", "缺少或无效的 X-BCM-Bridge-Token"));
    }
    Ok(())
}

#[cfg(desktop)]
async fn handle_connection(
    mut stream: tokio::net::TcpStream,
    app: AppHandle,
    state: Arc<crate::commands::AppCoreState>,
    expected_token: String,
) {
    let req = match read_http_request(&mut stream).await {
        Ok(r) => r,
        Err(msg) => {
            write_json_response(
                &mut stream,
                "400 Bad Request",
                &serde_json::json!({ "ok": false, "error": msg }),
            )
            .await;
            return;
        }
    };

    if let Err((status, msg)) = authorize_bridge_request(&req.headers, &expected_token) {
        write_json_response(
            &mut stream,
            status,
            &serde_json::json!({ "ok": false, "error": msg }),
        )
        .await;
        return;
    }

    let (path_only, query_str) = req
        .target
        .split_once('?')
        .unwrap_or((req.target.as_str(), ""));

    match (req.method.as_str(), path_only) {
        ("GET", "/health") => {
            let main_win = app.get_webview_window("main");
            let window_ready = main_win.is_some();
            let include_dom = query_str.split('&').any(|kv| kv == "dom=1");
            let profile_info = state.get_runtime_profile_info();
            let mut summary_val = serde_json::Value::Null;
            if include_dom && window_ready {
                let dom_script = r#"
const root = document.getElementById('root');
const text = root ? root.innerText.trim() : '';
const theme = document.documentElement.getAttribute('data-theme') || 'dark';
const bodyBg = getComputedStyle(document.body).backgroundColor;
const headerEl = document.querySelector('.bn-header');
const headerBg = headerEl ? getComputedStyle(headerEl).backgroundColor : '';
const hasSandboxBadge = Boolean(
  Array.from(document.querySelectorAll('.bn-h-right .micro-badge')).find(
    (el) => el.textContent?.trim() === '试用分身',
  ),
);
return {
  url: window.location.href,
  title: document.title,
  theme,
  bodyBg,
  headerBg,
  hasSandboxBadge,
  rootTextLength: text.length,
  preview: text.slice(0, 120),
};
"#;
                if let Ok(reply) =
                    evaluate_in_main_window(&app, &state.sandbox_bridge, dom_script, 5000).await
                {
                    if reply.ok {
                        summary_val = reply.value.unwrap_or(serde_json::Value::Null);
                    }
                }
            }
            write_json_response(
                &mut stream,
                "200 OK",
                &serde_json::json!({
                    "ok": true,
                    "sandbox": state.is_sandbox(),
                    "profile": profile_info.profile,
                    "version": profile_info.app_version,
                    "pid": std::process::id(),
                    "platform": std::env::consts::OS,
                    "windowReady": window_ready,
                    "summary": summary_val,
                }),
            )
            .await;
        }
        ("POST", "/eval") => {
            let parsed: EvalRequestBody = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(e) => {
                    write_json_response(
                        &mut stream,
                        "400 Bad Request",
                        &serde_json::json!({ "ok": false, "error": format!("JSON 解析失败: {e}") }),
                    )
                    .await;
                    return;
                }
            };
            let timeout_ms = parsed.timeout_ms.unwrap_or(10_000);
            match evaluate_in_main_window(&app, &state.sandbox_bridge, &parsed.script, timeout_ms)
                .await
            {
                Ok(reply) => {
                    write_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::json!({
                            "ok": reply.ok,
                            "value": reply.value,
                            "error": reply.error,
                        }),
                    )
                    .await;
                }
                Err(err) => {
                    write_json_response(
                        &mut stream,
                        "500 Internal Server Error",
                        &serde_json::json!({ "ok": false, "error": err }),
                    )
                    .await;
                }
            }
        }
        ("POST", "/events") => {
            let drain_script = r#"
const obs = window.__BCM_SANDBOX_OBS__;
if (!obs) return { consoleErrors: [], pageErrors: [] };
const consoleErrors = obs.consoleErrors.splice(0, obs.consoleErrors.length);
const pageErrors = obs.pageErrors.splice(0, obs.pageErrors.length);
return { consoleErrors, pageErrors };
"#;
            match evaluate_in_main_window(&app, &state.sandbox_bridge, drain_script, 5000).await {
                Ok(reply) if reply.ok => {
                    write_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::json!({
                            "ok": true,
                            "events": reply.value.unwrap_or_else(|| serde_json::json!({ "consoleErrors": [], "pageErrors": [] })),
                        }),
                    )
                    .await;
                }
                Ok(reply) => {
                    write_json_response(
                        &mut stream,
                        "500 Internal Server Error",
                        &serde_json::json!({ "ok": false, "error": reply.error }),
                    )
                    .await;
                }
                Err(err) => {
                    write_json_response(
                        &mut stream,
                        "500 Internal Server Error",
                        &serde_json::json!({ "ok": false, "error": err }),
                    )
                    .await;
                }
            }
        }
        ("POST", "/reload") => {
            let Some(main_win) = app.get_webview_window("main") else {
                write_json_response(
                    &mut stream,
                    "500 Internal Server Error",
                    &serde_json::json!({ "ok": false, "error": "主窗口尚未初始化" }),
                )
                .await;
                return;
            };
            match main_win.eval("window.location.reload();") {
                Ok(()) => {
                    write_json_response(&mut stream, "200 OK", &serde_json::json!({ "ok": true }))
                        .await;
                }
                Err(err) => {
                    write_json_response(
                        &mut stream,
                        "500 Internal Server Error",
                        &serde_json::json!({ "ok": false, "error": format!("重载失败: {err}") }),
                    )
                    .await;
                }
            }
        }
        ("POST", "/focus") => {
            let Some(main_win) = app.get_webview_window("main") else {
                write_json_response(
                    &mut stream,
                    "500 Internal Server Error",
                    &serde_json::json!({ "ok": false, "error": "主窗口尚未初始化" }),
                )
                .await;
                return;
            };
            let _ = main_win.show();
            let _ = main_win.unminimize();
            let _ = main_win.set_focus();
            write_json_response(&mut stream, "200 OK", &serde_json::json!({ "ok": true })).await;
        }
        ("POST", "/resize") => {
            let parsed: ResizeRequestBody = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(e) => {
                    write_json_response(
                        &mut stream,
                        "400 Bad Request",
                        &serde_json::json!({ "ok": false, "error": format!("JSON 解析失败: {e}") }),
                    )
                    .await;
                    return;
                }
            };
            if !parsed.width.is_finite()
                || !parsed.height.is_finite()
                || parsed.width < 200.0
                || parsed.height < 200.0
                || parsed.width > 4096.0
                || parsed.height > 4096.0
            {
                write_json_response(
                    &mut stream,
                    "400 Bad Request",
                    &serde_json::json!({ "ok": false, "error": "无效的窗口宽高参数" }),
                )
                .await;
                return;
            }
            let Some(main_win) = app.get_webview_window("main") else {
                write_json_response(
                    &mut stream,
                    "500 Internal Server Error",
                    &serde_json::json!({ "ok": false, "error": "主窗口尚未初始化" }),
                )
                .await;
                return;
            };
            let _ = main_win.set_min_size(None::<tauri::LogicalSize<f64>>);
            match main_win.set_size(tauri::LogicalSize::new(parsed.width, parsed.height)) {
                Ok(()) => {
                    write_json_response(
                        &mut stream,
                        "200 OK",
                        &serde_json::json!({
                            "ok": true,
                            "width": parsed.width,
                            "height": parsed.height,
                        }),
                    )
                    .await;
                }
                Err(err) => {
                    write_json_response(
                        &mut stream,
                        "500 Internal Server Error",
                        &serde_json::json!({ "ok": false, "error": format!("调整窗口尺寸失败: {err}") }),
                    )
                    .await;
                }
            }
        }
        ("POST", "/screenshot") => match capture_main_window_png(&app).await {
            Ok(png_bytes) => {
                write_http_response(&mut stream, "200 OK", "image/png", &png_bytes).await;
            }
            Err(err) => {
                let status = if cfg!(target_os = "macos") {
                    "500 Internal Server Error"
                } else {
                    "501 Not Implemented"
                };
                write_json_response(
                    &mut stream,
                    status,
                    &serde_json::json!({ "ok": false, "error": err }),
                )
                .await;
            }
        },
        _ => {
            write_json_response(
                &mut stream,
                "404 Not Found",
                &serde_json::json!({ "ok": false, "error": "未知测试桥端点" }),
            )
            .await;
        }
    }
}

#[cfg(desktop)]
fn persist_sandbox_bridge_metadata(
    data_dir: &std::path::Path,
    port: u16,
    token: &str,
) -> Result<(), String> {
    let path = data_dir.join("sandbox-bridge.json");
    let payload = serde_json::json!({
        "port": port,
        "pid": std::process::id(),
        "token": token,
    });
    let json = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| format!("写入 sandbox-bridge.json 失败: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

#[cfg(desktop)]
pub fn maybe_start_sandbox_bridge(
    app: AppHandle,
    state: Arc<crate::commands::AppCoreState>,
    sandbox_data_dir: Option<&std::path::Path>,
) -> bool {
    if !state.is_sandbox() {
        return false;
    }
    let Some(port) =
        parse_sandbox_bridge_port(std::env::var("BCM_SANDBOX_BRIDGE_PORT").ok().as_deref())
    else {
        return false;
    };
    let token = resolve_or_generate_bridge_token(
        std::env::var("BCM_SANDBOX_BRIDGE_TOKEN").ok().as_deref(),
    );
    state.sandbox_bridge.set_token(token.clone());
    if let Some(dir) = sandbox_data_dir {
        if let Err(err) = persist_sandbox_bridge_metadata(dir, port, &token) {
            eprintln!("[bcm-app] sandbox bridge metadata warning: {err}");
        }
    }
    let meta_dir = sandbox_data_dir.map(std::path::Path::to_path_buf);
    tauri::async_runtime::spawn(async move {
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let listener = match tokio::net::TcpListener::bind(addr).await {
            Ok(l) => l,
            Err(err) => {
                eprintln!("[bcm-app] failed to bind sandbox bridge on 127.0.0.1:{port}: {err}");
                return;
            }
        };
        eprintln!("[bcm-app] sandbox automation bridge listening on 127.0.0.1:{port}");
        loop {
            tokio::select! {
                _ = state.shutdown.cancelled() => break,
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, _peer)) => {
                            let app_c = app.clone();
                            let state_c = state.clone();
                            let tok_c = token.clone();
                            tauri::async_runtime::spawn(async move {
                                handle_connection(stream, app_c, state_c, tok_c).await;
                            });
                        }
                        Err(err) => {
                            eprintln!("[bcm-app] sandbox bridge accept error: {err}");
                            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        }
                    }
                }
            }
        }
        if let Some(dir) = meta_dir {
            let _ = std::fs::remove_file(dir.join("sandbox-bridge.json"));
        }
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_port_parser_rejects_privileged_invalid_and_empty_ports() {
        assert_eq!(parse_sandbox_bridge_port(None), None);
        assert_eq!(parse_sandbox_bridge_port(Some("")), None);
        assert_eq!(parse_sandbox_bridge_port(Some("0")), None);
        assert_eq!(parse_sandbox_bridge_port(Some("80")), None);
        assert_eq!(parse_sandbox_bridge_port(Some("1023")), None);
        assert_eq!(parse_sandbox_bridge_port(Some("abc")), None);
        assert_eq!(parse_sandbox_bridge_port(Some("9333")), Some(9333));
        assert_eq!(parse_sandbox_bridge_port(Some(" 19333 ")), Some(19333));
    }

    #[test]
    fn bridge_token_resolution_uses_explicit_or_generates_32_hex() {
        assert_eq!(
            resolve_or_generate_bridge_token(Some("  secret-123  ")),
            "secret-123"
        );
        let generated = resolve_or_generate_bridge_token(None);
        assert_eq!(generated.len(), 32);
        assert!(generated.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    #[cfg(desktop)]
    #[test]
    fn bridge_auth_rejects_origin_and_missing_or_wrong_token() {
        let mut hdrs = HashMap::new();
        assert!(authorize_bridge_request(&hdrs, "tok-abc").is_err());

        hdrs.insert("x-bcm-bridge-token".into(), "wrong".into());
        assert_eq!(
            authorize_bridge_request(&hdrs, "tok-abc").unwrap_err().0,
            "401 Unauthorized"
        );

        hdrs.insert("x-bcm-bridge-token".into(), "tok-abc".into());
        assert!(authorize_bridge_request(&hdrs, "tok-abc").is_ok());

        hdrs.insert("origin".into(), "https://evil.example".into());
        assert_eq!(
            authorize_bridge_request(&hdrs, "tok-abc").unwrap_err().0,
            "403 Forbidden"
        );
    }

    #[test]
    fn bridge_reply_channel_completes_and_drops_cleanly() {
        let st = SandboxBridgeState::new();
        let (id, mut rx) = st.allocate_reply_channel();
        assert!(st.complete_reply(
            &id,
            BridgeEvalReply {
                ok: true,
                value: Some(serde_json::json!({ "count": 42 })),
                error: None,
            }
        ));
        let got = rx.try_recv().expect("reply should be received");
        assert!(got.ok);
        assert_eq!(got.value.unwrap()["count"], 42);
        // Second completion on same id returns false
        assert!(!st.complete_reply(
            &id,
            BridgeEvalReply {
                ok: false,
                value: None,
                error: Some("dup".into()),
            }
        ));
    }
}
