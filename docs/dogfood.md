# 持续沙箱巡检与 AI 用户体验闭环（`scripts/dogfood/`）

`BinanceCopyMonitor-v2`（BCM Terminal）针对真实打包出来的 Release 二进制（Windows 便携版 `.exe`、macOS `.app` 与 Linux 二进制）全天候运行两条互不干扰的巡检闭环，绝不触碰、杀掉或覆盖用户正在使用的日常客户端：
1. **脚本回归巡检（`BCM Dogfood`，每 15 分钟）**：在隔离沙箱档案下执行确定性 Playwright-CDP 用例，覆盖每个页面与抽屉（Windows WebView2 下执行完整 CDP 断言；macOS `WKWebView` 与 Linux `WebKitGTK` 在无法启用 Chromium CDP 时验证启动及无 Panic 存活并以 `status = "cdp-unsupported"` 正常退出 `0`）。
2. **AI 用户体验巡检（`BCM AI User Dogfood`，每 30 分钟）**：通过 [`scripts/dogfood/drive.mjs`](../scripts/dogfood/drive.mjs) 分步操作沙箱客户端，直接审阅截图并核对公开盘口数据，自动登记 UX/可用性/数据缺陷（`agent-found,ux`）。

## 沙箱隔离机制（`BCM_PROFILE=dogfood`）

以 `BCM_PROFILE=dogfood` 启动已打包客户端（Windows 为 `binance-copy-monitor.exe`，macOS 为 `BCM Terminal.app/Contents/MacOS/binance-copy-monitor`，Linux 为 `binance-copy-monitor`）会激活内置沙箱运行时：
- **独立数据目录**：SQLite 与加密密钥存放在 `profiles/dogfood` 子目录下，完全隔离用户主库 `bcm_v2.sqlite3`、关注列表与 API 密钥：
  - Windows：`%APPDATA%\com.bcm.terminal\profiles\dogfood\bcm_v2.sqlite3`
  - macOS：`~/Library/Application Support/com.bcm.terminal/profiles/dogfood/bcm_v2.sqlite3`
  - Linux：`~/.local/share/com.bcm.terminal/profiles/dogfood/bcm_v2.sqlite3`
- **双实例共存**：跳过 `tauri_plugin_single_instance` 互斥锁，允许沙箱分身与用户日常客户端同时运行。
- **静默无感窗口（无托盘与浮窗）**：跳过系统托盘与 `#alert-overlay`，窗口标题设为 `BCM Terminal [试用分身]`，隐藏任务栏图标（`set_skip_taskbar(true)`）、保持置底（`set_always_on_bottom(true)`）且绝不抢占焦点（`set_focus`）。
- **外发通道硬阻断**：`AppCoreState` 仍正常记录本地 `alert_logs`，但硬性拦截所有外发 HTTP 通知（飞书、PushPlus、WxPusher、喵提醒、ntfy、语音电话）；`test_channel` 返回 `试用分身已屏蔽外发通道`。
- **禁用更新弹窗**：前端读取 `get_runtime_profile` 后在顶栏展示 `试用分身` 微标，并跳过自动更新检测与角标提示。

## 便携产物下载与核心组件

- [`scripts/dogfood/install-latest.ps1`](../scripts/dogfood/install-latest.ps1)：默认使用 `-Portable`，按操作系统与架构（`amd64` / `arm64`）自动下载并校验 `SHA256SUMS`，解压至 `dogfood-runs/bin/<tag>/` 并记录状态到 `dogfood-runs/sandbox.json`（除非显式传入 `-Installer`，绝不执行 `Stop-Process` 或 NSIS `/S`；`-Installer` 仅限 Windows）：
  - Windows：`BinanceCopyMonitor-v2-windows-<arch>.exe` → `dogfood-runs/bin/<tag>/binance-copy-monitor.exe`
  - macOS：`BinanceCopyMonitor-v2-darwin-<arch>.zip` → 解压至 `dogfood-runs/bin/<tag>/BCM Terminal.app/Contents/MacOS/binance-copy-monitor`
  - Linux：`BinanceCopyMonitor-v2-linux-<arch>` → `dogfood-runs/bin/<tag>/binance-copy-monitor`
- [`scripts/dogfood/launch-smoke.ps1`](../scripts/dogfood/launch-smoke.ps1)：启用 `-Sandbox` 时设置 `BCM_PROFILE=dogfood`（并在 Windows 下隔离 `WEBVIEW2_USER_DATA_FOLDER` 及 `--remote-debugging-port=9333` 且关闭遮挡节流），仅在 `dogfood-runs/sandbox-instance.json` 追踪沙箱 PID，验证进程存活与 `#root` DOM 渲染（或在无 CDP 的 macOS `WKWebView` / Linux `WebKitGTK` 验证无 Panic 存活），失败时收集 stderr 与系统事件日志。
- [`scripts/dogfood/ensure-sandbox.ps1`](../scripts/dogfood/ensure-sandbox.ps1)：确保最新便携版已下载并在沙箱模式运行，输出 `{ port, pid, tag, sandbox }`（在不支持 CDP 的 macOS/Linux 上输出 `{ status: "cdp-unsupported", platform, ... }`）。
- [`scripts/dogfood/drive.mjs`](../scripts/dogfood/drive.mjs)：面向 AI 用户巡检的单步 CDP 命令行工具（`elements`、`click-index`、`click-text`、`type`、`press`、`scroll`、`text`、`shot`、`viewport`、`perf`）。
- [`scripts/dogfood/run.ps1`](../scripts/dogfood/run.ps1)：默认以 Portable + Sandbox 运行全套巡检；在无 CDP 的 macOS/Linux 上通过冒烟测试后记录 `status = "cdp-unsupported"` 并退出 `0`；在 Windows 上检查 `试用分身` 徽标（旧版未支持时返回 `sandbox-unsupported` 退出 `0`），依次执行 `scenarios/*.mjs`、断言沙箱 PID 存活并调用 `file-issues.mjs`。
- [`scripts/dogfood/file-issues.mjs`](../scripts/dogfood/file-issues.mjs)：按 ``sha1(`${scenario}:${assertion}`).slice(0, 12)`` 对跨版本重复失败进行去重，并通过 `lib/redact.mjs` 脱敏本地路径与用户名。
- [`scripts/dogfood/register-task.ps1`](../scripts/dogfood/register-task.ps1)：使用系统 `pwsh` 注册每 15 分钟运行的 `BCM Dogfood` Windows 计划任务（在 macOS/Linux 上返回退出码 `2` 并提示 `BLOCKED` 与手动运行命令 `pwsh -NoProfile -File scripts/dogfood/run.ps1`）。

## 手动运行方式

```powershell
# 确保便携沙箱正在运行，并通过 drive CLI 交互观察（CDP 场景需 Windows WebView2）
pwsh -NoProfile -File scripts/dogfood/ensure-sandbox.ps1
node scripts/dogfood/drive.mjs elements
node scripts/dogfood/drive.mjs shot home

# 运行完整沙箱回归（演练模式，不向 GitHub 提交 Issue）
pwsh -NoProfile -File scripts/dogfood/run.ps1 -SkipFileIssues

# 注册 15 分钟周期的 Windows 计划任务（仅限 Windows）
pwsh -NoProfile -File scripts/dogfood/register-task.ps1
```

## 安全与隐私不变量

1. **零干扰用户主客户端**：沙箱模式绝不检查、聚焦、重启或终止用户的日常主客户端（`binance-copy-monitor.exe` / `BCM Terminal.app` / `binance-copy-monitor`），也不修改主档案 `bcm_v2.sqlite3`（Windows `%APPDATA%\com.bcm.terminal\bcm_v2.sqlite3`、macOS `~/Library/Application Support/com.bcm.terminal/bcm_v2.sqlite3`、Linux `~/.local/share/com.bcm.terminal/bcm_v2.sqlite3`）。发版预检（[`scripts/release.ps1`](../scripts/release.ps1)）在检测到主客户端运行时同样仅走隔离的 `试用分身` 沙箱冒烟，无需关闭用户日常客户端。
2. **零外发骚扰**：当设置 `BCM_PROFILE` 时，Rust `AppCoreState` 内部硬性阻断一切外发提醒与通道测试；AI 用户旅程也禁止点击 `模拟信号弹窗` 或输入任何真实密钥。
3. **公开隐私红线**：绝不将包含系统用户名、本地绝对路径、主机名、PID 或密钥的截图或日志上传至 GitHub。
