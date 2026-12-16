use serde::{Deserialize, Serialize};
use tauri::{plugin::TauriPlugin, Manager, Runtime};
#[cfg(feature = "ts-export")]
use ts_rs::TS;
use zeroize::Zeroizing;

#[cfg(target_os = "android")]
use tauri::plugin::PluginHandle;

#[cfg(target_os = "android")]
const PLUGIN_IDENTIFIER: &str = "com.bcm.terminal.android";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
#[serde(rename_all = "camelCase")]
pub struct MobileMonitoringStatus {
    pub supported: bool,
    pub post_notifications_granted: bool,
    pub foreground_service_active: bool,
    pub ignoring_battery_optimizations: bool,
    pub sdk_int: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub last_stop_reason: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AndroidSystemProxyInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub https_proxy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_proxy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_proxy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pac_url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bypass_rules: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AndroidNativeEvent {
    #[serde(rename = "type")]
    pub event_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_service_active: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_proxy: Option<AndroidSystemProxyInfo>,
}

#[cfg(target_os = "android")]
#[derive(Debug, Deserialize)]
struct NativeEventsResponse {
    #[serde(default)]
    events: Vec<AndroidNativeEvent>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AndroidAlertPayload {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub severity: Option<String>,
    pub symbol: Option<String>,
}

#[cfg(target_os = "android")]
#[derive(Debug, Deserialize)]
struct PostAlertResult {
    posted: bool,
}

#[cfg(target_os = "android")]
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WrapMasterKeyPayload<'a> {
    alias: &'a str,
    key_b64: &'a str,
}

#[cfg(target_os = "android")]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WrapMasterKeyResult {
    wrapped_b64: String,
}

#[cfg(target_os = "android")]
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct UnwrapMasterKeyPayload<'a> {
    alias: &'a str,
    wrapped_b64: &'a str,
}

#[cfg(target_os = "android")]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnwrapMasterKeyResult {
    key_b64: String,
}

#[cfg(any(target_os = "android", test))]
fn b64_encode(input: &[u8]) -> Zeroizing<String> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Zeroizing::new(String::with_capacity(input.len().div_ceil(3) * 4));
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(n >> 18) & 0x3F] as char);
        out.push(TABLE[(n >> 12) & 0x3F] as char);
        out.push(if chunk.len() > 1 { TABLE[(n >> 6) & 0x3F] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[n & 0x3F] as char } else { '=' });
    }
    out
}

#[cfg(any(target_os = "android", test))]
fn b64_decode(input: &str) -> Result<Zeroizing<Vec<u8>>, String> {
    fn val(b: u8) -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let (chunks, rem) = clean.as_chunks::<4>();
    if !rem.is_empty() {
        return Err("invalid base64 length".into());
    }
    let mut out = Zeroizing::new(Vec::with_capacity(chunks.len() * 3));
    for chunk in chunks {
        let a = val(chunk[0]).ok_or_else(|| "invalid base64 char".to_string())?;
        let b = val(chunk[1]).ok_or_else(|| "invalid base64 char".to_string())?;
        let c_pad = chunk[2] == b'=';
        let d_pad = chunk[3] == b'=';
        let c = if c_pad { 0 } else { val(chunk[2]).ok_or_else(|| "invalid base64 char".to_string())? };
        let d = if d_pad { 0 } else { val(chunk[3]).ok_or_else(|| "invalid base64 char".to_string())? };
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xFF) as u8);
        if !c_pad {
            out.push(((n >> 8) & 0xFF) as u8);
        }
        if !d_pad {
            out.push((n & 0xFF) as u8);
        }
    }
    Ok(out)
}

pub struct BcmAndroid<R: Runtime> {
    #[cfg(not(target_os = "android"))]
    _marker: std::marker::PhantomData<fn() -> R>,
    #[cfg(target_os = "android")]
    mobile_handle: PluginHandle<R>,
}

impl<R: Runtime> BcmAndroid<R> {
    #[cfg(target_os = "android")]
    pub async fn get_status(&self) -> Result<MobileMonitoringStatus, String> {
        self.mobile_handle
            .run_mobile_plugin_async("getStatus", serde_json::json!({}))
            .await
            .map_err(|e| format!("读取移动端监控状态失败: {e}"))
    }

    #[cfg(not(target_os = "android"))]
    pub async fn get_status(&self) -> Result<MobileMonitoringStatus, String> {
        Ok(MobileMonitoringStatus {
            supported: false,
            post_notifications_granted: true,
            foreground_service_active: false,
            ignoring_battery_optimizations: true,
            sdk_int: 0,
            last_stop_reason: None,
        })
    }

    #[cfg(target_os = "android")]
    pub async fn get_system_proxy(&self) -> Result<AndroidSystemProxyInfo, String> {
        self.mobile_handle
            .run_mobile_plugin_async("getSystemProxy", serde_json::json!({}))
            .await
            .map_err(|e| format!("读取安卓系统代理失败: {e}"))
    }

    #[cfg(not(target_os = "android"))]
    pub async fn get_system_proxy(&self) -> Result<AndroidSystemProxyInfo, String> {
        Ok(AndroidSystemProxyInfo::default())
    }

    #[cfg(target_os = "android")]
    pub fn get_system_proxy_sync(&self) -> Result<AndroidSystemProxyInfo, String> {
        self.mobile_handle
            .run_mobile_plugin("getSystemProxy", serde_json::json!({}))
            .map_err(|e| format!("读取安卓系统代理失败: {e}"))
    }

    #[cfg(not(target_os = "android"))]
    pub fn get_system_proxy_sync(&self) -> Result<AndroidSystemProxyInfo, String> {
        Ok(AndroidSystemProxyInfo::default())
    }

    #[cfg(target_os = "android")]
    pub async fn await_native_events(&self) -> Result<Vec<AndroidNativeEvent>, String> {
        let res: NativeEventsResponse = self
            .mobile_handle
            .run_mobile_plugin_async("awaitNativeEvents", serde_json::json!({}))
            .await
            .map_err(|e| format!("监听安卓原生状态事件失败: {e}"))?;
        Ok(res.events)
    }

    #[cfg(not(target_os = "android"))]
    pub async fn await_native_events(&self) -> Result<Vec<AndroidNativeEvent>, String> {
        Ok(Vec::new())
    }

    #[cfg(target_os = "android")]
    pub async fn request_notification_permission(&self) -> Result<MobileMonitoringStatus, String> {
        self.mobile_handle
            .run_mobile_plugin_async("requestNotificationPermission", serde_json::json!({}))
            .await
            .map_err(|e| format!("申请系统通知权限失败: {e}"))
    }

    #[cfg(not(target_os = "android"))]
    pub async fn request_notification_permission(&self) -> Result<MobileMonitoringStatus, String> {
        self.get_status().await
    }

    #[cfg(target_os = "android")]
    pub async fn set_foreground_service(
        &self,
        enabled: bool,
    ) -> Result<MobileMonitoringStatus, String> {
        let cmd = if enabled {
            "startForegroundService"
        } else {
            "stopForegroundService"
        };
        self.mobile_handle
            .run_mobile_plugin_async(cmd, serde_json::json!({}))
            .await
            .map_err(|e| format!("切换后台保活服务失败: {e}"))
    }

    #[cfg(not(target_os = "android"))]
    pub async fn set_foreground_service(
        &self,
        _enabled: bool,
    ) -> Result<MobileMonitoringStatus, String> {
        self.get_status().await
    }

    #[cfg(target_os = "android")]
    pub async fn open_battery_optimization_settings(
        &self,
    ) -> Result<MobileMonitoringStatus, String> {
        self.mobile_handle
            .run_mobile_plugin_async("openBatteryOptimizationSettings", serde_json::json!({}))
            .await
            .map_err(|e| format!("打开电池优化设置失败: {e}"))
    }

    #[cfg(not(target_os = "android"))]
    pub async fn open_battery_optimization_settings(
        &self,
    ) -> Result<MobileMonitoringStatus, String> {
        self.get_status().await
    }

    #[cfg(target_os = "android")]
    pub async fn open_notification_settings(&self) -> Result<MobileMonitoringStatus, String> {
        self.mobile_handle
            .run_mobile_plugin_async("openNotificationSettings", serde_json::json!({}))
            .await
            .map_err(|e| format!("打开通知设置失败: {e}"))
    }

    #[cfg(not(target_os = "android"))]
    pub async fn open_notification_settings(&self) -> Result<MobileMonitoringStatus, String> {
        self.get_status().await
    }

    #[cfg(target_os = "android")]
    pub async fn post_alert_notification(&self, payload: AndroidAlertPayload) -> Result<bool, String> {
        let res: PostAlertResult = self
            .mobile_handle
            .run_mobile_plugin_async("postAlertNotification", payload)
            .await
            .map_err(|e| format!("投递系统通知失败: {e}"))?;
        Ok(res.posted)
    }

    #[cfg(not(target_os = "android"))]
    pub async fn post_alert_notification(
        &self,
        _payload: AndroidAlertPayload,
    ) -> Result<bool, String> {
        Ok(false)
    }

    #[cfg(target_os = "android")]
    pub fn wrap_master_key(&self, alias: &str, key_bytes: &[u8; 32]) -> Result<Vec<u8>, String> {
        let key_b64 = b64_encode(key_bytes);
        let res: WrapMasterKeyResult = self
            .mobile_handle
            .run_mobile_plugin(
                "wrapMasterKey",
                WrapMasterKeyPayload {
                    alias,
                    key_b64: &key_b64,
                },
            )
            .map_err(|e| format!("Android Keystore 封装主密钥失败: {e}"))?;
        let raw = b64_decode(&res.wrapped_b64)?;
        Ok(raw.to_vec())
    }

    #[cfg(not(target_os = "android"))]
    pub fn wrap_master_key(&self, _alias: &str, _key_bytes: &[u8; 32]) -> Result<Vec<u8>, String> {
        Err("Android Keystore is only supported on Android".into())
    }

    #[cfg(target_os = "android")]
    pub fn unwrap_master_key(
        &self,
        alias: &str,
        wrapped_blob: &[u8],
    ) -> Result<Zeroizing<[u8; 32]>, String> {
        let wrapped_b64 = b64_encode(wrapped_blob);
        let res: UnwrapMasterKeyResult = self
            .mobile_handle
            .run_mobile_plugin(
                "unwrapMasterKey",
                UnwrapMasterKeyPayload {
                    alias,
                    wrapped_b64: &wrapped_b64,
                },
            )
            .map_err(|e| format!("Android Keystore 解封主密钥失败: {e}"))?;
        let raw = b64_decode(&res.key_b64)?;
        if raw.len() != 32 {
            return Err("Android Keystore 解封后的主密钥长度异常".into());
        }
        let mut out = Zeroizing::new([0u8; 32]);
        out.copy_from_slice(&raw);
        Ok(out)
    }

    #[cfg(not(target_os = "android"))]
    pub fn unwrap_master_key(
        &self,
        _alias: &str,
        _wrapped_blob: &[u8],
    ) -> Result<Zeroizing<[u8; 32]>, String> {
        Err("Android Keystore is only supported on Android".into())
    }
}

pub trait BcmAndroidExt<R: Runtime> {
    fn bcm_android(&self) -> &BcmAndroid<R>;
}

impl<R: Runtime, T: Manager<R>> BcmAndroidExt<R> for T {
    fn bcm_android(&self) -> &BcmAndroid<R> {
        self.state::<BcmAndroid<R>>().inner()
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    tauri::plugin::Builder::<R>::new("bcm-android")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            let mobile_handle =
                api.register_android_plugin(PLUGIN_IDENTIFIER, "BcmAndroidPlugin")?;
            #[cfg(not(target_os = "android"))]
            let _ = api;

            app.manage(BcmAndroid {
                #[cfg(not(target_os = "android"))]
                _marker: std::marker::PhantomData::<fn() -> R>,
                #[cfg(target_os = "android")]
                mobile_handle,
            });
            Ok(())
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::MobileMonitoringStatus;

    #[test]
    fn test_android_manifest_declares_required_permissions_and_datasync_service() {
        let manifest = include_str!("../android/src/main/AndroidManifest.xml");
        assert!(manifest.contains("android.permission.POST_NOTIFICATIONS"));
        assert!(manifest.contains("android.permission.FOREGROUND_SERVICE"));
        assert!(manifest.contains("android.permission.FOREGROUND_SERVICE_DATA_SYNC"));
        assert!(manifest.contains("android.permission.WAKE_LOCK"));
        assert!(manifest.contains("android.permission.ACCESS_NETWORK_STATE"));
        assert!(manifest.contains(r#"android:foregroundServiceType="dataSync""#));
        assert!(manifest.contains("BcmMonitorForegroundService"));

        let kt_plugin = include_str!("../android/src/main/java/BcmAndroidPlugin.kt");
        assert!(kt_plugin.contains("postAlertNotification"));
        assert!(kt_plugin.contains("requestNotificationPermission"));
        assert!(kt_plugin.contains("startForegroundService"));
        assert!(kt_plugin.contains("openBatteryOptimizationSettings"));
        assert!(kt_plugin.contains("awaitNativeEvents"));
        assert!(kt_plugin.contains("NetworkCallback"));
        assert!(kt_plugin.contains("onLinkPropertiesChanged"));
        assert!(kt_plugin.contains("getSystemProxy"));
        assert!(kt_plugin.contains("httpProxy"));
        assert!(kt_plugin.contains("defaultProxy"));
        assert!(kt_plugin.contains("allocateNotificationId"));
        assert!(kt_plugin.contains("override fun onResume(activity: AppCompatActivity)"));
        assert!(kt_plugin.contains("override fun onPause(activity: AppCompatActivity)"));
        assert!(kt_plugin.contains("override fun onDestroy(activity: AppCompatActivity)"));
        assert!(kt_plugin.contains("isChangingConfigurations"));
        assert!(kt_plugin.contains("appResumed"));
        assert!(kt_plugin.contains("appPaused"));
        assert!(kt_plugin.contains("unregisterNetworkChangeMonitor"));
        assert!(kt_plugin.contains("AndroidKeyStore"));
        assert!(kt_plugin.contains("AES/GCM/NoPadding"));
        assert!(kt_plugin.contains("wrapMasterKey"));
        assert!(kt_plugin.contains("unwrapMasterKey"));

        let kt_service = include_str!("../android/src/main/java/BcmMonitorForegroundService.kt");
        assert!(kt_service.contains("FOREGROUND_SERVICE_TYPE_DATA_SYNC"));
        assert!(kt_service.contains("PARTIAL_WAKE_LOCK"));
        assert!(kt_service.contains("WifiManager.WifiLock"));
        assert!(kt_service.contains("awaitNextStart"));
        assert!(kt_service.contains("timeout_data_sync_6h"));
        assert!(kt_service.contains("BCM Terminal 正在后台监控行情与跟单"));
        assert!(kt_service.contains("START_NOT_STICKY"));
        assert!(!kt_service.contains("START_STICKY"));
        assert!(kt_service.contains("isHostActive"));
        assert!(kt_service.contains("orphan_restart_aborted"));
        assert!(kt_service.contains("acquire(WAKE_LOCK_TIMEOUT_MS)"));
    }

    #[test]
    fn test_mobile_monitoring_status_camel_case_json() {
        let st = MobileMonitoringStatus {
            supported: true,
            post_notifications_granted: false,
            foreground_service_active: true,
            ignoring_battery_optimizations: false,
            sdk_int: 34,
            last_stop_reason: Some("timeout_data_sync_6h".into()),
        };
        let json = serde_json::to_string(&st).expect("serialize");
        assert!(json.contains(r#""postNotificationsGranted":false"#));
        assert!(json.contains(r#""foregroundServiceActive":true"#));
        assert!(json.contains(r#""ignoringBatteryOptimizations":false"#));
        assert!(json.contains(r#""sdkInt":34"#));
        assert!(json.contains(r#""lastStopReason":"timeout_data_sync_6h""#));

        let st_none = MobileMonitoringStatus {
            last_stop_reason: None,
            ..st
        };
        let json_none = serde_json::to_string(&st_none).expect("serialize none");
        assert!(
            !json_none.contains("lastStopReason"),
            "lastStopReason must be omitted when None, got: {json_none}"
        );
    }

    #[test]
    fn test_issue_415_base64_roundtrip_for_android_keystore_bridge() {
        let sample = [0x5Au8; 32];
        let enc = super::b64_encode(&sample);
        let dec = super::b64_decode(&enc).expect("decode");
        assert_eq!(dec.as_slice(), &sample);
    }

    #[test]
    fn test_issue_627_android_native_event_parses_system_proxy_payload() {
        let raw = r#"{
            "type": "networkChanged",
            "transport": "wifi",
            "systemProxy": {
                "httpsProxy": "http://127.0.0.1:7890",
                "httpProxy": "http://127.0.0.1:7890",
                "bypassRules": ["localhost", "127.0.0.1"]
            }
        }"#;
        let ev: super::AndroidNativeEvent = serde_json::from_str(raw).expect("parse native event");
        assert_eq!(ev.event_type, "networkChanged");
        let proxy = ev.system_proxy.expect("system_proxy");
        assert_eq!(proxy.https_proxy.as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(proxy.http_proxy.as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(proxy.bypass_rules, vec!["localhost", "127.0.0.1"]);
    }
}
