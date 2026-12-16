# 子系统架构与 IPC 命令参考

修改任何子系统前，请先阅读下文对应章节与源码文件；每当调整 Crate 边界、Tauri IPC 命令或 SQLite 数据表结构时，必须同步更新本文档（由 `src/readmeSync.test.ts` 与 `scripts/check-invariants.mjs` 自动门禁校验）。

---

## 1. 工作区 Crate 与前端模块总览

| 子系统 | 核心源码文件 | 核心职责与不变量 |
| --- | --- | --- |
| **领域核心与跟单重放** (`bcm-core`) | `src-tauri/crates/bcm-core/src/lib.rs`<br>`src-tauri/crates/bcm-core/src/copy.rs`<br>`src-tauri/crates/bcm-core/src/futures.rs`<br>`src-tauri/crates/bcm-core/src/personal.rs` | 纯确定性领域计算（零 I/O）。通过订单/仓位历史重放穿透带单员隐藏持仓并计算移动开仓均价，推导三层杠杆（`account_margin_leverage`、`position_notional_leverage`、`verified_nominal_leverage`），将 `15s` TWAP 成交归并为 `TimelineNode`，提供精度感知的按比例算仓（`calculate_copy_sizing`）与强平价估算（`estimate_position_liquidation_price`），并计算个人只读账户与带单员仓位偏差报告（`compare_personal_vs_trader`，含 `DeviationStatus::MarginUnavailable`、`personal_isolated` 与 `personal_liquidation_price`）。 |
| **异动与衍生品引擎** (`bcm-anomaly`) | `src-tauri/crates/bcm-anomaly/src/elf.rs`<br>`src-tauri/crates/bcm-anomaly/src/coinglass.rs` | 有状态 `ShortTermElfEngine`（覆盖 10 种异动类型、24h 滚动极值与冷却窗口）、一次性/循环 `PriceAlertRule` 价格闹钟评估器、8 档清算磁吸区间估算器与资金费率极端排行榜。 |
| **量化策略与回测引擎** (`bcm-strategy`) | `src-tauri/crates/bcm-strategy/src/strategies.rs`<br>`src-tauri/crates/bcm-strategy/src/indicators.rs`<br>`src-tauri/crates/bcm-strategy/src/backtest.rs`<br>`src-tauri/crates/bcm-strategy/src/attribution.rs`<br>`src-tauri/crates/bcm-strategy/src/paper.rs`<br>`src-tauri/crates/bcm-strategy/src/risk.rs`<br>`src-tauri/crates/bcm-strategy/src/ai_filter.rs`<br>`src-tauri/crates/bcm-strategy/src/testnet.rs`<br>`src-tauri/crates/bcm-strategy/src/onchain.rs` | 内置 6 套量化策略预设（`RegimeAdaptive`、`TrendBreakout`、`MeanReversion`、`CompoundRollingExp`、`EventDrivenAoying`、`LiquiditySweepStructure`，区分 21 根结构预热与 52 根 EMA50 预热），仅在已收盘 K 线触发信号；全市场 300+ 合约动态机会雷达（`rank_futures_opportunities`，受 `dynamic_radar_enabled` 控制）；零 Token 衍生品拥挤度守卫与 OKX 永续资金费率跨所共振（`fetch_okx_swap_funding_rate_pct` 独立 `OKX_HTTP_POOL`）；`EventCatalystConfig` 事件催化与逻辑破坏过滤；`RiskGuard` 参数消毒与 Kill Switch 回撤熔断；确定性回测（`run_backtest`）、本地 `PaperPortfolio` 模拟盘、可选 OpenAI 兼容 `ai_filter`、Testnet（`testnet.binancefuture.com`）挂撤单，以及只读公开 DEX 链上金狗雷达（`onchain`，纯模拟 2x 抽本、4x 25% 分级止盈与 30% 回撤移动止损，零私钥/零真实链上转账）。 |
| **币安网络与代理连接池** (`bcm-binance`) | `src-tauri/crates/bcm-binance/src/endpoints.rs`<br>`src-tauri/crates/bcm-binance/src/copy_api.rs`<br>`src-tauri/crates/bcm-binance/src/derivatives_api.rs`<br>`src-tauri/crates/bcm-binance/src/futures_api.rs`<br>`src-tauri/crates/bcm-binance/src/personal_api.rs`<br>`src-tauri/crates/bcm-binance/src/square_api.rs`<br>`src-tauri/crates/bcm-binance/src/ws_ticker.rs` | 统一支持 `DirectFirstAuto` / `SystemProxy`（环境变量区分仅 `HTTP_PROXY` 与 `HTTPS_PROXY`/`ALL_PROXY` + Windows 注册表多协议 + macOS `scutil` HTTP/HTTPS/SOCKS5 + Linux GNOME `gsettings` / KDE `kioslaverc` + Android `ProxyInfo` 快照 + `NO_PROXY` 绕过列表与 PAC 诊断） / `CustomProxy`，通过共享 `ProxyHttpClients` / `SharedProxyHttpClient` 连接池服务于行情、通知、Testnet、AI 过滤、链上扫描及受信任 GitHub 更新清单请求；`EndpointPool::fetch_trusted_media_bytes` 严格走代理并校验光栅图片魔数与 8 MiB 上限；自动处理 HTTP `451`/`429`/`418`/`11012005` 冷却与 `.com`/`.info` 故障切换；只读 HMAC-SHA256 `PersonalAccountClient`（仅 `GET /fapi/v2/account` 与 `/fapi/v2/positionRisk`）；只读币安广场流与评论抓取；基于 `webpki_roots` + 系统根证书的非阻塞 WebSocket 重连退避（`/market` 与 `/public` 流），提供 `AnomalyWsStatus`（含 `dropped_events`）与 `FuturesWsStatus`（含 `dropped_frames`）遥测。 |
| **通知总线与防骚扰网关** (`bcm-notify`) | `src-tauri/crates/bcm-notify/src/lib.rs`<br>`src-tauri/crates/bcm-notify/src/channels.rs`<br>`src-tauri/crates/bcm-notify/src/cooldown.rs` | 分发置顶弹窗、TTS 语音播报、飞书 Webhook、PushPlus/WxPusher、Android 零成本 `ntfy` 推送与国内语音电话（PushPlus 语音 / 喵提醒），复用 `bcm-binance` `ProxyHttpClients` 并支持运行时重建；受原子单键冷却与全局电话风暴冷却锁保护（传输失败自动释放锁），支持 `MarketAnomaly` 文本突发合并与免打扰时段（`dnd_enabled`/`dnd_start_minute`/`dnd_end_minute`/`dnd_allow_priority`）。 |
| **持久化存储、密钥与备份日志** (`bcm-storage`) | `src-tauri/crates/bcm-storage/src/lib.rs`<br>`src-tauri/crates/bcm-storage/src/dpapi.rs`<br>`src-tauri/crates/bcm-storage/src/backup.rs`<br>`src-tauri/crates/bcm-storage/src/logger.rs` | SQLite WAL 持久化 15 张表（含 `newer_schema_version` 只读保护锁、损坏数据库隔离标志 `recovered_from_corrupt_db` 与原子 `set_secrets_batch` `IMMEDIATE` 事务）；全平台密钥封装（Windows DPAPI、macOS Keychain、Linux Secret Service、Android Keystore AES-256-GCM 封装及受限环境的 `0600` ChaCha20-Poly1305 降级密钥文件）；支持口令加密 `.bcmbackup` 配置导出/预览/事务化导入（PBKDF2-HMAC-SHA256 + ChaCha20-Poly1305），以及带脱敏过滤的大小受限滚动文件日志（`logs/bcm.log` 单文件上限 2 MiB、最多保留 5 份）与全局 Panic 落盘钩子。 |
| **Tauri IPC 命令与宿主** (`bcm-app`) | `src-tauri/crates/bcm-app/src/lib.rs`<br>`src-tauri/crates/bcm-app/src/commands.rs`<br>`src-tauri/crates/bcm-app/src/copy_poller.rs`<br>`src-tauri/crates/bcm-app/src/anomaly_worker.rs`<br>`src-tauri/crates/bcm-app/src/feishu_alarm.rs`<br>`src-tauri/crates/bcm-app/src/square_poller.rs`<br>`src-tauri/crates/bcm-app/src/strategy_worker.rs`<br>`src-tauri/crates/bcm-app/src/sandbox_bridge.rs`<br>`src-tauri/crates/bcm-app/tauri.conf.json`<br>`src-tauri/crates/bcm-app/Info.plist`<br>`src-tauri/crates/bcm-app/nsis/installer-hooks.nsh` | 管理 `AppCoreState`（`network_epoch` 缓存失效、3 秒系统代理变更监测、受监督 Worker 指数退避重启）、`BCM_PROFILE` 沙箱分身隔离（`profiles/<p>` 目录、禁用单实例/托盘/弹窗、本地回环 `127.0.0.1` 无 CDP 自动化测试桥与硬阻断外发通道/Testnet 下单）、窗口级 IPC ACL（`alert-overlay` 仅允许 `get_overlay_theme`、`get_overlay_pending_alerts`、`dismiss_alert_overlay`、`get_feishu_alarm_status` 与 `stop_feishu_alarm`）、飞书持续连响闹钟与本地/局域网停止服务（`feishu_alarm`）、托盘常驻、`1s` VIP / `15s` 标准跟单轮询、非阻塞异动与盘口 WS Worker、30s 广场创作者轮询、30s 量化策略与金狗雷达 Worker、白名单外部链接打开器、配置备份迁移与脱敏诊断报告导出，以及 78 个 Tauri IPC 命令注册。 |
| **Android 原生插件** (`tauri-plugin-bcm-android`) | `src-tauri/crates/tauri-plugin-bcm-android/src/lib.rs`<br>`src-tauri/crates/tauri-plugin-bcm-android/android/src/main/java/BcmAndroidPlugin.kt` | 提供 Android 13+/14+/15+ 通知权限申请、`dataSync` 前台保活服务、`WifiLock`、`NetworkCallback`（含 `onLinkPropertiesChanged` 与系统 HTTP/PAC 代理变化事件及 `getSystemProxy` 同步/异步读取）、Android Keystore 主密钥包裹/解封桥接及电池优化/系统通知设置跳转。 |
| **1:1 币安原生 React UI** | `src/App.tsx`<br>`src/features/futures/`<br>`src/features/copy-trading/`<br>`src/features/anomaly-radar/`<br>`src/features/strategy/`<br>`src/features/square/`<br>`src/features/academy/`<br>`src/features/settings/`<br>`src/windows/alert-overlay/`<br>`src/design-system/` | 严格还原 `#181A20` 深色 / `#FFFFFF` 浅色与币安品牌原色；适配 PC 端与 Android 竖屏 6-Tab（`6-tab`）安全区导航及底部抽屉；多周期 K 线叠加带单员开仓/强平线、CoinGlass 8 档清算热力与比例算仓；个人只读持仓偏差对照；AI/量化策略对比与模拟/Testnet 看板（`AutoStrategyView`）及链上金狗雷达（`MemeRadarTab`）；1:1 三栏只读币安广场；12 课离线交易学院；`reqSeqRef` 乱序防串台守卫、`纯浮盈 (∞)` 展示、跨机 `.bcmbackup` 备份恢复与一键脱敏诊断导出。 |

---

## 2. SQLite 数据表索引（共 15 张表）

定义位于 `src-tauri/crates/bcm-storage/src/lib.rs`（`CURRENT_SCHEMA_VERSION = 2`）：

| 表名 | 主键 | 用途与保留策略 |
| --- | --- | --- |
| `kv_settings` | `id = 1` | 基础设置与网络代理策略 JSON（代理密码已脱敏至 `secrets`） |
| `secrets` | `key` | 加密后的通道密钥、API Key/Secret 与自定义代理凭据密文 |
| `alert_logs` | `id` | 本地告警历史记录（上限 1000 条滚动裁剪） |
| `watched_traders` | `portfolio_id` | 关注带单员列表、VIP/标准监控档位与告警开关 |
| `trader_snapshots` | `portfolio_id` | 带单员最近一次持仓与历史快照缓存 |
| `copy_lobby_cache` | `query_key` | 跟单大厅分页查询冷启动缓存 |
| `kv_anomaly_config` | `id = 1` | 短线精灵与异动雷达阈值规则 JSON |
| `price_alert_rules` | `id` | 自定义价格/涨跌幅闹钟规则（一次性或循环触发） |
| `elf_anomalies` | `id` | 短线精灵捕获的异动事件历史（受容量上限裁剪） |
| `watched_square_creators` | `author_id` | 关注的币安广场创作者及最近已见帖子游标 |
| `square_bookmarks` | `post_id` | 广场收藏帖子全文（上限 500 条） |
| `square_cached_posts` | `post_id` | 广场推荐/关注流离线缓存（按时间滚动裁剪） |
| `strategy_state` | `id = 1` | AI/量化自动策略配置与模拟盘账本快照 |
| `meme_sniper_state` | `id = 1` | 链上金狗雷达扫描配置与模拟盘账本快照 |
| `corrupt_state_backups` | `key` | 启动检测到 JSON 损坏时保留的历史原始配置备份（上限 32 条） |

---

## 3. Tauri IPC 命令全量索引（共 78 个命令）

全部命令均在 `src-tauri/crates/bcm-app/src/lib.rs` 的 `generate_handler!` 注册，并受 `invoke_with_window_acl` 窗口权限校验保护（`alert-overlay` 仅允许标记为「浮窗允许」的 5 个命令）。

### 3.1 系统配置、密钥与数据库自检（10 个）
- `get_settings`：读取基础配置与网络代理策略（向前端返回时自动脱敏代理凭据）。
- `save_settings`：校验边界并保存设置，动态重建代理连接池与 WebSocket 流。
- `save_secret`：校验并加密写入单个敏感密钥（API Key / 通道令牌等）。
- `save_secrets_batch`：在同一 SQLite `IMMEDIATE` 事务内原子写入或清除多个密钥。
- `get_secret_status`：返回各密钥的配置状态、脱敏预览、加密后端名称及解密失败列表。
- `get_runtime_profile`：返回运行档案（主客户端或 `BCM_PROFILE` 沙箱）、版本号、启动告警与数据库降级状态。
- `retry_open_persistent_db`：在数据库降级保护态下尝试重新打开磁盘数据库并热重载全部内存缓存。
- `reset_corrupt_settings_and_unlock`：备份损坏的 `kv_settings` 后重置为默认值并解除只读锁定。
- `reset_corrupt_anomaly_config_and_unlock`：备份损坏的 `kv_anomaly_config` 后重置为默认值并解除只读锁定。
- `open_external_url`：通过白名单校验后调用 `tauri-plugin-opener` 打开受信任外部链接。

### 3.2 网络测速、全局行情与浮窗通知（13 个）
- `probe_endpoints`：主动探测全部币安 FAPI/BAPI 节点连通性与延迟。
- `get_endpoint_health`：获取当前节点健康状态快照。
- `test_channel`：测试指定通知通道（飞书、PushPlus、WxPusher、喵提醒、ntfy、TTS、弹窗、语音电话）。
- `test_coinglass_api_key`：验证 CoinGlass API Key 有效性并刷新缓存。
- `get_initial_ticks`：获取全局行情缓存初始快照。
- `list_alerts`：读取本地 `alert_logs` 历史告警记录。
- `trigger_demo_alert`：触发一条本地演示告警信号（用于验证弹窗与音频）。
- `get_overlay_theme`（浮窗允许）：供 `#alert-overlay` 读取当前深/浅主题。
- `get_overlay_pending_alerts`（浮窗允许）：供 `#alert-overlay` 拉取待展示告警队列。
- `dismiss_alert_overlay`（浮窗允许）：关闭并确认 `#alert-overlay` 告警（可选跳转至对应交易对）。
- `get_feishu_alarm_status`（浮窗允许）：读取当前飞书持续连响闹钟状态（触发事件、响铃次数与间隔）。
- `stop_feishu_alarm`（浮窗允许）：手动停止当前飞书持续连响闹钟并同步熄灭悬浮窗与顶部横幅。
- `test_feishu_alarm`：手动触发一次飞书持续连响闹钟演示（用于测试红色 `@所有人` 卡片与三端停止链路）。

### 3.3 跟单大厅与带单员穿透（7 个）
- `query_copy_lobby`：查询币安带单广场排行榜（支持关键字、时间周期与满员过滤及 TTL 合并缓存）。
- `get_cached_copy_lobby`：读取本地缓存的跟单大厅列表以加速首屏渲染。
- `get_trader_snapshot`：拉取并重放指定带单员的穿透持仓、移动开仓均价、三层杠杆与操作时间轴。
- `get_cached_trader_snapshots`：读取本地缓存的已关注带单员快照。
- `list_watched_traders`：列出当前关注监控的全部带单员。
- `upsert_watched_trader`：新增或更新关注带单员配置（含 VIP 1s / 标准 15s 监控档位）。
- `remove_watched_trader`：移除关注带单员并清理不再需要的快照缓存。

### 3.4 异动雷达、衍生品与价格闹钟（8 个）
- `get_derivatives_overview`：获取指定币种的衍生品全景数据（资金费率、多空比、吃单量与 8 档清算磁吸估算）。
- `list_elf_anomalies`：读取短线精灵捕获的近期异动事件。
- `get_anomaly_rule_config`：获取当前异动雷达规则配置。
- `save_anomaly_rule_config`：校验并保存异动雷达规则配置。
- `get_anomaly_ws_status`：获取异动流 WebSocket 连接健康状态。
- `list_price_alert_rules`：列出全部自定义价格/涨跌幅闹钟规则。
- `upsert_price_alert_rule`：新增或更新价格闹钟规则。
- `delete_price_alert_rule`：删除指定价格闹钟规则。

### 3.5 U 本位合约看盘（3 个）
- `get_futures_market_snapshot`：获取指定合约与周期的 K 线、盘口深度、逐笔成交与标记价格快照。
- `get_futures_ws_status`：获取合约实时行情 WebSocket 状态与重连统计。
- `subscribe_futures_market`：切换合约实时行情订阅交易对与 K 线周期并触发历史回补。

### 3.6 币安广场只读与创作者关注（9 个）
- `query_square_feed`：拉取币安广场推荐流、快讯流或指定币种讨论流（只读）。
- `get_square_comments`：分页读取指定广场帖子的评论列表（只读）。
- `fetch_trusted_media_image`：通过受代理与域名白名单保护的通道抓取广场头像/配图（带单飞合并与 24 MiB 缓存）。
- `list_watched_square_creators`：列出关注的广场创作者。
- `upsert_watched_square_creator`：新增或更新关注的广场创作者及通知设置。
- `remove_watched_square_creator`：取消关注指定广场创作者。
- `list_square_bookmarks`：列出已收藏的广场帖子。
- `toggle_square_bookmark`：收藏或取消收藏指定广场帖子。
- `list_cached_square_posts`：读取本地缓存的广场帖子以支持离线浏览。

### 3.7 个人只读账户持仓对照（2 个）
- `get_personal_account_snapshot`：调用只读签名接口获取个人 U 本位合约账户余额与持仓。
- `compare_personal_with_trader`：计算个人账户与指定带单员的持仓比例偏差与强平参考。

### 3.8 量化策略、模拟盘与链上金狗雷达（14 个）
- `get_strategy_state`：获取当前量化策略配置、模拟盘账本、近期执行日志与胜率归因摘要。
- `save_strategy_config`：保存策略参数、组合敞口与同向相关性风控阈值、AI 过滤器与 Testnet 执行模式。
- `run_strategy_backtest`：在指定历史 K 线样本上运行单套策略确定性回测（支持 1x–3x 滑点/手续费压力测试与 70%/30% Walk-Forward 样本外验证）。
- `compare_strategy_presets`：横向对比全部 6 套内置量化策略预设的回测收益、回撤与样本外衰减指标。
- `export_trade_review`：脱敏导出合约模拟盘、链上金狗模拟盘、回测成交明细或本地告警复盘日志（支持 CSV / JSON）。
- `reset_paper_portfolio`：重置本地模拟盘初始本金并解除回撤熔断锁。
- `trigger_strategy_kill_switch`：一键平仓并暂停策略自动执行（紧急制动）。
- `test_testnet_connection`：验证 Binance Futures Testnet API 连通性与签名权限。
- `get_meme_radar_state`：获取链上金狗雷达配置、候选代币列表与纯模拟账本状态。
- `save_meme_sniper_config`：保存链上金狗扫描与模拟止盈止损参数。
- `scan_golden_dogs_now`：立即触发一次公开 DEX 数据聚合与安全评分扫描。
- `paper_snipe_golden_dog`：对指定候选代币执行一笔纯模拟买入。
- `close_paper_meme_position`：手动平仓一笔链上金狗模拟持仓。
- `reset_paper_meme_portfolio`：重置链上金狗纯模拟账户本金与持仓。

### 3.9 桌面在线更新、跨机备份、运维诊断与沙箱测试桥（7 个）
- `check_app_update`：通过代理受控清单检查 GitHub Releases 最新签名版本与中文更新摘要。
- `install_app_update`：下载并校验签名更新包后执行在线安装与重启。
- `export_config_backup`：导出可选模块与密钥的 `.bcmbackup` 备份（含密钥时强制使用 PBKDF2-HMAC-SHA256 + ChaCha20-Poly1305 口令加密）。
- `preview_config_backup`：解析 `.bcmbackup` 元信息与条目统计，支持口令解锁明细预览。
- `import_config_backup`：以「合并追加」或「覆盖替换」模式在 SQLite 事务内原子导入配置、重新封装密钥并热重载内存状态。
- `export_diagnostic_report`：生成严格脱敏的 Markdown 运行诊断报告（含版本、代理策略、WS 健康、DB 自检与近期滚动日志）。
- `sandbox_bridge_reply`：仅在 `BCM_PROFILE=dogfood*` 沙箱分身模式下接收 WKWebView / WebView2 自动化驱动桥的脚本执行回传结果。

### 3.10 Android 移动端权限与后台保活（5 个）
- `get_mobile_monitoring_status`：查询 Android 通知权限、前台服务状态与电池优化豁免状态。
- `request_mobile_notification_permission`：向系统发起 `POST_NOTIFICATIONS` 运行时权限请求。
- `set_mobile_background_service`：开启或关闭 `dataSync` 前台保活服务与 `WifiLock`。
- `open_mobile_battery_optimization_settings`：跳转至系统忽略电池优化设置页。
- `open_mobile_notification_settings`：跳转至系统应用通知渠道设置页。

---

## 4. 品牌、打包与版本一致性不变量

- **品牌与数据目录标识**：桌面端与 Android 产品名称及窗口标题统一为 `BCM Terminal`，包标识符保留 `com.bcm.terminal`（确保升级时完整继承 `%APPDATA%\com.bcm.terminal` SQLite/DPAPI 数据、`%LOCALAPPDATA%\com.bcm.terminal\EBWebView` 与 `tauri-plugin-single-instance` 互斥锁）。Windows NSIS `installer-hooks.nsh` 仅清理历史旧品牌快捷方式与安装残留，绝不触碰用户数据目录。
- **二进制与发布产物命名**：主可执行文件名保持 `binance-copy-monitor`，GitHub Release 产物保留 `BinanceCopyMonitor-v2-*` 前缀（其中 `.apk.idsig` 为 `apksigner` v4 增量安装侧车文件，仅 `adb install --incremental` 需要，日常手机直接安装 `.apk` 即可）。
- **单点版本号同步**：`package.json`、`package-lock.json`、`src-tauri/Cargo.toml`、`src-tauri/Cargo.lock` 与 `tauri.conf.json` 必须始终保持同一版本号（由 `scripts/release.ps1`、`scripts/verify-release-version.mjs` 与 `scripts/ci-workflows.test.mjs` 联合门禁校验），确保运行时 `env!("CARGO_PKG_VERSION")` 与发布标签完全一致。
