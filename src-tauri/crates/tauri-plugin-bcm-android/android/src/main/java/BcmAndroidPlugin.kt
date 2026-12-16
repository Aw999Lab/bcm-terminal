package com.bcm.terminal.android

import android.app.Activity
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.ProxyInfo
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.provider.Settings
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import androidx.appcompat.app.AppCompatActivity
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import app.tauri.PermissionState
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import org.json.JSONObject
import java.security.KeyStore
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

@InvokeArg
class WrapMasterKeyArgs {
    lateinit var alias: String
    lateinit var keyB64: String
}

@InvokeArg
class UnwrapMasterKeyArgs {
    lateinit var alias: String
    lateinit var wrappedB64: String
}

@InvokeArg
class PostAlertArgs {
    lateinit var id: String
    lateinit var title: String
    lateinit var summary: String
    var severity: String? = null
    var symbol: String? = null
}

@TauriPlugin(
    permissions = [
        Permission(
            strings = ["android.permission.POST_NOTIFICATIONS"],
            alias = "postNotifications",
        ),
    ],
)
class BcmAndroidPlugin(private val activity: Activity) : Plugin(activity) {

    private val mainHandler = Handler(Looper.getMainLooper())
    private val pendingEventsLock = Any()
    private var pendingEventsInvoke: Invoke? = null
    private var pendingEventsTimeoutRunnable: Runnable? = null

    private val notifIdLock = Any()
    private val nextAlertNotificationId = AtomicInteger(1000)
    private val alertNotificationIds = object : LinkedHashMap<String, Int>(128, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Int>?): Boolean {
            return size > 512
        }
    }

    private val networkCallbackLock = Any()
    private var lastNetworkSignature: String? = null
    private var networkBaselineReady = false
    private var registeredNetworkCallback: ConnectivityManager.NetworkCallback? = null
    private val isInitialResume = AtomicBoolean(true)

    init {
        BcmMonitorForegroundService.isHostActive.set(true)
        BcmMonitorForegroundService.ensureChannels(activity)
        BcmMonitorForegroundService.setNativeEventListener {
            flushPendingNativeEvents()
        }
        registerNetworkChangeMonitor()
    }

    override fun onResume(activity: AppCompatActivity) {
        super.onResume(activity)
        BcmMonitorForegroundService.isHostActive.set(true)
        if (isInitialResume.compareAndSet(true, false)) {
            return
        }
        BcmMonitorForegroundService.pushNativeEvent(
            JSONObject().apply {
                put("type", "appResumed")
                put("foregroundServiceActive", BcmMonitorForegroundService.isRunning.get())
            },
        )
    }

    override fun onPause(activity: AppCompatActivity) {
        super.onPause(activity)
        if (!activity.isChangingConfigurations) {
            BcmMonitorForegroundService.pushNativeEvent(
                JSONObject().apply {
                    put("type", "appPaused")
                    put("foregroundServiceActive", BcmMonitorForegroundService.isRunning.get())
                },
            )
        }
    }

    override fun onDestroy(activity: AppCompatActivity) {
        if (!activity.isChangingConfigurations) {
            BcmMonitorForegroundService.isHostActive.set(false)
            if (BcmMonitorForegroundService.isRunning.get()) {
                try {
                    activity.applicationContext.stopService(
                        Intent(activity.applicationContext, BcmMonitorForegroundService::class.java),
                    )
                } catch (_: Exception) {
                    // Ignore stopService failures during host Activity teardown.
                }
                BcmMonitorForegroundService.isRunning.set(false)
                BcmMonitorForegroundService.lastStopReason.set("app_exit")
            }
            unregisterNetworkChangeMonitor()
            BcmMonitorForegroundService.setNativeEventListener(null)
            cancelPendingNativeEventsInvoke()
        }
        super.onDestroy(activity)
    }

    private fun unregisterNetworkChangeMonitor() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N) return
        synchronized(networkCallbackLock) {
            val cb = registeredNetworkCallback ?: return
            registeredNetworkCallback = null
            try {
                val cm = activity.applicationContext.getSystemService(Context.CONNECTIVITY_SERVICE)
                    as? ConnectivityManager
                cm?.unregisterNetworkCallback(cb)
            } catch (_: Exception) {
                // Ignore ConnectivityManager unregister failure on teardown.
            }
        }
    }

    private fun cancelPendingNativeEventsInvoke() {
        val pending: Invoke? = synchronized(pendingEventsLock) {
            pendingEventsTimeoutRunnable?.let { mainHandler.removeCallbacks(it) }
            pendingEventsTimeoutRunnable = null
            val current = pendingEventsInvoke
            pendingEventsInvoke = null
            current
        }
        pending?.resolve(JSObject().apply { put("events", JSArray()) })
    }

    private fun registerNetworkChangeMonitor() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N) return
        try {
            val cm = activity.applicationContext.getSystemService(Context.CONNECTIVITY_SERVICE)
                as? ConnectivityManager ?: return
            synchronized(networkCallbackLock) {
                if (registeredNetworkCallback != null) return
                val active = cm.activeNetwork
                val caps = active?.let { cm.getNetworkCapabilities(it) }
                val linkProps = active?.let {
                    try {
                        cm.getLinkProperties(it)
                    } catch (_: Exception) {
                        null
                    }
                }
                lastNetworkSignature = describeNetwork(active, caps, linkProps)
                networkBaselineReady = true

                val cb = object : ConnectivityManager.NetworkCallback() {
                    override fun onAvailable(network: Network) {
                        val nextCaps = try {
                            cm.getNetworkCapabilities(network)
                        } catch (_: Exception) {
                            null
                        }
                        val nextLinkProps = try {
                            cm.getLinkProperties(network)
                        } catch (_: Exception) {
                            null
                        }
                        handleNetworkUpdate(network, nextCaps, nextLinkProps)
                    }

                    override fun onCapabilitiesChanged(
                        network: Network,
                        networkCapabilities: NetworkCapabilities,
                    ) {
                        val nextLinkProps = try {
                            cm.getLinkProperties(network)
                        } catch (_: Exception) {
                            null
                        }
                        handleNetworkUpdate(network, networkCapabilities, nextLinkProps)
                    }

                    override fun onLinkPropertiesChanged(
                        network: Network,
                        linkProperties: LinkProperties,
                    ) {
                        val nextCaps = try {
                            cm.getNetworkCapabilities(network)
                        } catch (_: Exception) {
                            null
                        }
                        handleNetworkUpdate(network, nextCaps, linkProperties)
                    }

                    override fun onLost(network: Network) {
                        val nextActive = try {
                            cm.activeNetwork
                        } catch (_: Exception) {
                            null
                        }
                        val nextCaps = nextActive?.let {
                            try {
                                cm.getNetworkCapabilities(it)
                            } catch (_: Exception) {
                                null
                            }
                        }
                        val nextLinkProps = nextActive?.let {
                            try {
                                cm.getLinkProperties(it)
                            } catch (_: Exception) {
                                null
                            }
                        }
                        handleNetworkUpdate(nextActive, nextCaps, nextLinkProps)
                    }
                }
                cm.registerDefaultNetworkCallback(cb)
                registeredNetworkCallback = cb
            }
        } catch (_: Exception) {
            // Ignore ConnectivityManager registration failure on restricted devices.
        }
    }

    private fun formatProxyHostPort(host: String, port: Int): String {
        val clean = host.trim().trimStart('[').trimEnd(']')
        return if (clean.contains(':')) "[$clean]:$port" else "$clean:$port"
    }

    private fun readJvmProxyPropertyUrl(hostKey: String, portKey: String, scheme: String): String? {
        val host = System.getProperty(hostKey)?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        val port = System.getProperty(portKey)?.trim()?.toIntOrNull()?.takeIf { it in 1..65535 } ?: return null
        return "$scheme://${formatProxyHostPort(host, port)}"
    }

    @Suppress("DEPRECATION")
    private fun readSystemProxyJson(linkPropsOverride: LinkProperties? = null): JSONObject {
        val cm = try {
            activity.applicationContext.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
        } catch (_: Exception) {
            null
        }
        val proxyInfo: ProxyInfo? = try {
            if (linkPropsOverride != null) {
                linkPropsOverride.httpProxy
            } else {
                (if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                    cm?.activeNetwork?.let { cm.getLinkProperties(it)?.httpProxy }
                } else {
                    null
                }) ?: cm?.defaultProxy
            }
        } catch (_: Exception) {
            null
        }

        var httpsProxy: String? = null
        var httpProxy: String? = null
        var allProxy: String? = null
        var pacUrl: String? = null
        val bypassRules = mutableListOf<String>()

        if (proxyInfo != null) {
            val host = proxyInfo.host?.trim()?.takeIf { it.isNotEmpty() }
            val port = proxyInfo.port
            val pac = proxyInfo.pacFileUrl?.toString()?.trim()?.takeIf {
                it.isNotEmpty() && !it.equals("null", true) && !it.equals("about:blank", true)
            }
            if (host != null && port in 1..65535) {
                val url = "http://${formatProxyHostPort(host, port)}"
                httpsProxy = url
                httpProxy = url
            } else if (pac != null) {
                pacUrl = pac
            }
            proxyInfo.exclusionList?.forEach { entry ->
                val trimmed = entry?.trim()
                if (!trimmed.isNullOrEmpty()) {
                    bypassRules.add(trimmed)
                }
            }
        }

        if (httpsProxy == null && httpProxy == null && allProxy == null && pacUrl == null) {
            httpsProxy = readJvmProxyPropertyUrl("https.proxyHost", "https.proxyPort", "http")
            httpProxy = readJvmProxyPropertyUrl("http.proxyHost", "http.proxyPort", "http")
            allProxy = readJvmProxyPropertyUrl("socksProxyHost", "socksProxyPort", "socks5h")
            val nonProxy = System.getProperty("http.nonProxyHosts")?.trim()
            if (!nonProxy.isNullOrEmpty()) {
                nonProxy.split('|').map { it.trim() }.filter { it.isNotEmpty() }.forEach {
                    bypassRules.add(it)
                }
            }
        }

        return JSONObject().apply {
            if (httpsProxy != null) put("httpsProxy", httpsProxy)
            if (httpProxy != null) put("httpProxy", httpProxy)
            if (allProxy != null) put("allProxy", allProxy)
            if (pacUrl != null) put("pacUrl", pacUrl)
            if (bypassRules.isNotEmpty()) {
                val arr = org.json.JSONArray()
                bypassRules.distinct().forEach { arr.put(it) }
                put("bypassRules", arr)
            }
        }
    }

    private fun describeNetwork(
        network: Network?,
        caps: NetworkCapabilities?,
        linkProps: LinkProperties?,
    ): String {
        if (network == null || caps == null) return "none"
        val transport = when {
            caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN) -> "vpn"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> "wifi"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> "cellular"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> "ethernet"
            else -> "other"
        }
        val proxySig = readSystemProxyJson(linkProps).toString()
        return "$transport:${network.hashCode()}:$proxySig"
    }

    private fun transportKind(caps: NetworkCapabilities?): String {
        if (caps == null) return "none"
        return when {
            caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN) -> "vpn"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> "wifi"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> "cellular"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> "ethernet"
            else -> "other"
        }
    }

    private fun handleNetworkUpdate(
        network: Network?,
        caps: NetworkCapabilities?,
        linkProps: LinkProperties?,
    ) {
        val nextSig = describeNetwork(network, caps, linkProps)
        val shouldEmit = synchronized(networkCallbackLock) {
            if (!networkBaselineReady) {
                lastNetworkSignature = nextSig
                networkBaselineReady = true
                false
            } else if (lastNetworkSignature != nextSig) {
                lastNetworkSignature = nextSig
                true
            } else {
                false
            }
        }
        if (shouldEmit && nextSig != "none") {
            val proxyJson = readSystemProxyJson(linkProps)
            BcmMonitorForegroundService.pushNativeEvent(
                JSONObject().apply {
                    put("type", "networkChanged")
                    put("transport", transportKind(caps))
                    put("systemProxy", proxyJson)
                },
            )
        }
    }

    private fun allocateNotificationId(alertId: String): Int {
        synchronized(notifIdLock) {
            val existing = alertNotificationIds[alertId]
            if (existing != null) return existing
            val id = nextAlertNotificationId.getAndUpdate { cur ->
                if (cur >= 2_000_000_000) 1000 else cur + 1
            }
            alertNotificationIds[alertId] = id
            return id
        }
    }

    private fun isNotificationGranted(): Boolean {
        val managerEnabled = NotificationManagerCompat.from(activity).areNotificationsEnabled()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val runtimeGranted = ContextCompat.checkSelfPermission(
                activity,
                "android.permission.POST_NOTIFICATIONS",
            ) == PackageManager.PERMISSION_GRANTED
            return runtimeGranted && managerEnabled
        }
        return managerEnabled
    }

    private fun isIgnoringBatteryOptimizations(): Boolean {
        val pm = activity.getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return false
        return pm.isIgnoringBatteryOptimizations(activity.packageName)
    }

    private fun buildStatusObject(): JSObject {
        return JSObject().apply {
            put("supported", true)
            put("postNotificationsGranted", isNotificationGranted())
            put("foregroundServiceActive", BcmMonitorForegroundService.isRunning.get())
            put("ignoringBatteryOptimizations", isIgnoringBatteryOptimizations())
            put("sdkInt", Build.VERSION.SDK_INT)
            val stopReason = BcmMonitorForegroundService.lastStopReason.get()
            if (stopReason != null) {
                put("lastStopReason", stopReason)
            }
        }
    }

    private fun toJsValue(value: Any?): Any? {
        return when (value) {
            null, JSONObject.NULL -> null
            is JSONObject -> toJsObject(value)
            is org.json.JSONArray -> {
                val jsArr = JSArray()
                for (i in 0 until value.length()) {
                    jsArr.put(toJsValue(value.opt(i)))
                }
                jsArr
            }
            else -> value
        }
    }

    private fun toJsObject(json: JSONObject): JSObject {
        val obj = JSObject()
        val keys = json.keys()
        while (keys.hasNext()) {
            val k = keys.next()
            obj.put(k, toJsValue(json.opt(k)))
        }
        return obj
    }

    private fun toJsArray(events: List<JSONObject>): JSArray {
        val arr = JSArray()
        for (ev in events) {
            arr.put(toJsObject(ev))
        }
        return arr
    }

    private fun flushPendingNativeEvents() {
        val invokeToResolve: Invoke?
        val events: List<JSONObject>
        synchronized(pendingEventsLock) {
            if (pendingEventsInvoke == null) return
            events = BcmMonitorForegroundService.drainNativeEvents()
            if (events.isEmpty()) return
            invokeToResolve = pendingEventsInvoke
            pendingEventsInvoke = null
            pendingEventsTimeoutRunnable?.let { mainHandler.removeCallbacks(it) }
            pendingEventsTimeoutRunnable = null
        }
        invokeToResolve?.resolve(JSObject().apply { put("events", toJsArray(events)) })
    }

    @Command
    fun awaitNativeEvents(invoke: Invoke) {
        val immediate = BcmMonitorForegroundService.drainNativeEvents()
        if (immediate.isNotEmpty()) {
            invoke.resolve(JSObject().apply { put("events", toJsArray(immediate)) })
            return
        }
        var staleInvoke: Invoke? = null
        synchronized(pendingEventsLock) {
            val again = BcmMonitorForegroundService.drainNativeEvents()
            if (again.isNotEmpty()) {
                invoke.resolve(JSObject().apply { put("events", toJsArray(again)) })
                return
            }
            staleInvoke = pendingEventsInvoke
            pendingEventsTimeoutRunnable?.let { mainHandler.removeCallbacks(it) }
            pendingEventsInvoke = invoke
            val timeoutRunnable = Runnable {
                val timedOutInvoke: Invoke? = synchronized(pendingEventsLock) {
                    if (pendingEventsInvoke === invoke) {
                        pendingEventsInvoke = null
                        pendingEventsTimeoutRunnable = null
                        invoke
                    } else {
                        null
                    }
                }
                timedOutInvoke?.resolve(JSObject().apply { put("events", JSArray()) })
            }
            pendingEventsTimeoutRunnable = timeoutRunnable
            mainHandler.postDelayed(timeoutRunnable, 25_000L)
        }
        staleInvoke?.resolve(JSObject().apply { put("events", JSArray()) })
    }

    @Command
    fun getStatus(invoke: Invoke) {
        invoke.resolve(buildStatusObject())
    }

    @Command
    fun getSystemProxy(invoke: Invoke) {
        invoke.resolve(toJsObject(readSystemProxyJson()))
    }

    @Command
    fun requestNotificationPermission(invoke: Invoke) {
        BcmMonitorForegroundService.ensureChannels(activity)
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            invoke.resolve(buildStatusObject())
            return
        }
        if (getPermissionState("postNotifications") == PermissionState.GRANTED) {
            invoke.resolve(buildStatusObject())
            return
        }
        requestPermissionForAlias(
            "postNotifications",
            invoke,
            "onPostNotificationPermissionResult",
        )
    }

    @PermissionCallback
    fun onPostNotificationPermissionResult(invoke: Invoke) {
        invoke.resolve(buildStatusObject())
    }

    @Command
    fun startForegroundService(invoke: Invoke) {
        try {
            BcmMonitorForegroundService.isHostActive.set(true)
            BcmMonitorForegroundService.ensureChannels(activity)
            val intent = Intent(activity, BcmMonitorForegroundService::class.java).apply {
                action = BcmMonitorForegroundService.ACTION_START
            }
            ContextCompat.startForegroundService(activity, intent)
            BcmMonitorForegroundService.awaitNextStart(1500L) {
                invoke.resolve(buildStatusObject())
            }
        } catch (ex: Exception) {
            invoke.reject("启动后台监控前台服务失败: ${ex.message ?: "unknown"}")
        }
    }

    @Command
    fun stopForegroundService(invoke: Invoke) {
        try {
            activity.stopService(Intent(activity, BcmMonitorForegroundService::class.java))
            BcmMonitorForegroundService.isRunning.set(false)
            BcmMonitorForegroundService.lastStopReason.set(null)
            invoke.resolve(buildStatusObject())
        } catch (ex: Exception) {
            invoke.reject("停止后台监控前台服务失败: ${ex.message ?: "unknown"}")
        }
    }

    @Command
    fun openBatteryOptimizationSettings(invoke: Invoke) {
        try {
            val pkgUri = Uri.parse("package:${activity.packageName}")
            val directIntent = Intent(
                Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
                pkgUri,
            ).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            try {
                activity.startActivity(directIntent)
            } catch (_: Exception) {
                val fallbackIntent = Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS).apply {
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                }
                activity.startActivity(fallbackIntent)
            }
            invoke.resolve(buildStatusObject())
        } catch (ex: Exception) {
            invoke.reject("打开电池优化设置失败: ${ex.message ?: "unknown"}")
        }
    }

    @Command
    fun openNotificationSettings(invoke: Invoke) {
        try {
            val intent = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).apply {
                    putExtra(Settings.EXTRA_APP_PACKAGE, activity.packageName)
                }
            } else {
                Intent(
                    Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.parse("package:${activity.packageName}"),
                )
            }.apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            activity.startActivity(intent)
            invoke.resolve(buildStatusObject())
        } catch (ex: Exception) {
            invoke.reject("打开系统通知设置失败: ${ex.message ?: "unknown"}")
        }
    }

    @Command
    fun postAlertNotification(invoke: Invoke) {
        try {
            val args = invoke.parseArgs(PostAlertArgs::class.java)
            BcmMonitorForegroundService.ensureChannels(activity)
            if (!isNotificationGranted()) {
                invoke.resolve(JSObject().apply { put("posted", false) })
                return
            }

            val launchIntent = activity.packageManager.getLaunchIntentForPackage(activity.packageName)?.apply {
                flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            }
            val contentPendingIntent = launchIntent?.let {
                PendingIntent.getActivity(
                    activity,
                    10,
                    it,
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                )
            }

            val priority = if (args.severity == "CriticalPhone") {
                NotificationCompat.PRIORITY_MAX
            } else {
                NotificationCompat.PRIORITY_HIGH
            }
            val title = args.title.ifBlank {
                args.symbol?.takeIf { it.isNotBlank() }?.let { "$it 行情信号" } ?: "BCM Terminal 告警"
            }

            val notification = NotificationCompat.Builder(
                activity,
                BcmMonitorForegroundService.ALERT_CHANNEL_ID,
            )
                .setSmallIcon(BcmMonitorForegroundService.resolveSmallIcon(activity))
                .setContentTitle(title)
                .setContentText(args.summary)
                .setStyle(NotificationCompat.BigTextStyle().bigText(args.summary))
                .setPriority(priority)
                .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
                .setCategory(NotificationCompat.CATEGORY_ALARM)
                .setAutoCancel(true)
                .apply {
                    if (contentPendingIntent != null) {
                        setContentIntent(contentPendingIntent)
                    }
                }
                .build()

            val notifId = allocateNotificationId(args.id)
            NotificationManagerCompat.from(activity).notify(notifId, notification)
            invoke.resolve(JSObject().apply { put("posted", true) })
        } catch (ex: Exception) {
            invoke.reject("发送系统通知失败: ${ex.message ?: "unknown"}")
        }
    }

    private fun getOrCreateKeystoreSecretKey(alias: String): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        if (ks.containsAlias(alias)) {
            val existing = (ks.getEntry(alias, null) as? KeyStore.SecretKeyEntry)?.secretKey
            if (existing != null) {
                return existing
            }
        }
        val keyGen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        val spec = KeyGenParameterSpec.Builder(
            alias,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setRandomizedEncryptionRequired(true)
            .build()
        keyGen.init(spec)
        return keyGen.generateKey()
    }

    @Command
    fun wrapMasterKey(invoke: Invoke) {
        var plainBytes: ByteArray? = null
        try {
            val args = invoke.parseArgs(WrapMasterKeyArgs::class.java)
            if (args.alias.isBlank()) {
                invoke.reject("Android Keystore alias 不能为空")
                return
            }
            plainBytes = Base64.decode(args.keyB64, Base64.DEFAULT)
            if (plainBytes.size != 32) {
                invoke.reject("主密钥长度必须为 32 字节")
                return
            }
            val secretKey = getOrCreateKeystoreSecretKey(args.alias)
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.ENCRYPT_MODE, secretKey)
            val iv = cipher.iv
            if (iv.size !in 12..16) {
                invoke.reject("Android Keystore IV 长度异常")
                return
            }
            val ct = cipher.doFinal(plainBytes)
            val out = ByteArray(1 + iv.size + ct.size)
            out[0] = iv.size.toByte()
            System.arraycopy(iv, 0, out, 1, iv.size)
            System.arraycopy(ct, 0, out, 1 + iv.size, ct.size)
            val wrappedB64 = Base64.encodeToString(out, Base64.NO_WRAP)
            invoke.resolve(JSObject().apply { put("wrappedB64", wrappedB64) })
        } catch (ex: Exception) {
            invoke.reject("Android Keystore 加密主密钥失败: ${ex.message ?: "unknown"}")
        } finally {
            plainBytes?.fill(0)
        }
    }

    @Command
    fun unwrapMasterKey(invoke: Invoke) {
        var plainBytes: ByteArray? = null
        try {
            val args = invoke.parseArgs(UnwrapMasterKeyArgs::class.java)
            if (args.alias.isBlank()) {
                invoke.reject("Android Keystore alias 不能为空")
                return
            }
            val raw = Base64.decode(args.wrappedB64, Base64.DEFAULT)
            if (raw.size < 14) {
                invoke.reject("封装密钥格式无效")
                return
            }
            val ivLen = raw[0].toInt() and 0xFF
            if (ivLen !in 12..16 || raw.size <= 1 + ivLen) {
                invoke.reject("封装密钥 IV 长度无效")
                return
            }
            val iv = raw.copyOfRange(1, 1 + ivLen)
            val ct = raw.copyOfRange(1 + ivLen, raw.size)
            val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
            val secretKey = (ks.getEntry(args.alias, null) as? KeyStore.SecretKeyEntry)?.secretKey
                ?: run {
                    invoke.reject("Android Keystore 中未找到密钥别名")
                    return
                }
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, secretKey, GCMParameterSpec(128, iv))
            plainBytes = cipher.doFinal(ct)
            if (plainBytes.size != 32) {
                invoke.reject("解封后的主密钥长度异常")
                return
            }
            val keyB64 = Base64.encodeToString(plainBytes, Base64.NO_WRAP)
            invoke.resolve(JSObject().apply { put("keyB64", keyB64) })
        } catch (ex: Exception) {
            invoke.reject("Android Keystore 解密主密钥失败: ${ex.message ?: "unknown"}")
        } finally {
            plainBytes?.fill(0)
        }
    }
}
