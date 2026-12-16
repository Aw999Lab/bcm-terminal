# 更新日志（CHANGELOG）

本文档面向终端用户整理各版本的重点功能更新与体验修复；完整构建产物与 `SHA256SUMS` 校验清单请参阅 **[GitHub Releases](https://github.com/Aw999Lab/bcm-terminal/releases)**。

## 最近版本

### [v0.5.37](https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.37)（2026-12-11）
- 加固全端生命周期容灾、单实例防双开与沙盒隔离，完善 NSIS 中文安装向导、四端打包元数据及 macOS 崩溃诊断采集
- 收口 `429`/`418`/`-1003`/`5xx` 限流退避、代理故障切换与 WS 重连恢复，优化算仓 COIN-M 单位、爆仓带遮挡与时间轴精度
- 修复带单详情/长时挂机缓存内存边界、悬浮窗跨窗跳图与防误触交互，并补齐 10 秒新手引导与键盘无障碍焦点规范

### [v0.5.36](https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.36)（2026-12-11）
- 新增第 6 套「裸K结构 · 流动性扫损」量化策略预设，打通合约全市场动态选币雷达、实时衍生品拥挤度门禁与 Binance/OKX 跨所费率共振
- 升级「链上 P 小将 · 枯坐抓金狗」模拟策略，支持 4x 阶梯止盈、峰值回撤 30% 移动止损与池深/5 分钟砸盘筹码过滤
- 收窄 Tauri CSP `connect-src` 并校对 NSIS 旧版注册表安装路径，加固 Android 通知权限/保活同步及前后端数值与密钥原子持久化

### [v0.5.35](https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.35)（2026-12-11）
- 修复全仓强平价标记价锚点、高危纯浮盈 `∞` 回落与清算磁吸带公式，优化带单详情跳 K 线叠图与多带单员轮询性能
- 优化 K 线 HUD 悬浮避让、极值标签碰撞、浅色主题十字线/MA99 对比度与 `--color-Bg` 等视觉细节
- 补齐喵提醒语音通道自动切换、反馈横幅吸顶、WebView 启动报错脱敏与合约盘口断流热恢复提示

### [v0.5.34](https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.34)（2026-12-11）
- 前置 `BCM_PROFILE` 沙盒与 `WEBVIEW2_USER_DATA_FOLDER` 隔离，加固后台引擎 panic 监督重启、SQLite 高频批写与互斥锁中毒自愈
- 统一 `bcm-core` / 前端外链白名单与广场时间戳/`f64` 非有限值边界防护，修复 Web Audio 提示音解锁与即时停震
- 修复移动端清算磁吸墙与顶部行情条横向溢出、非调试模式隐藏顶栏测试按钮，并同步完善构建缓存与发版流水线

### [v0.5.33](https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.33)（2026-12-11）
- 修复跨端系统代理识别与在线更新 `302` 重定向跳转问题
- 加固弱网下单容错、本地存储自愈与策略持仓对账精度

### [v0.5.32](https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.32)（2026-12-11）
- 优化跨代理通道限流隔离、在线更新可靠性与等比算仓步长精度
- 提升高 DPI 屏幕 K 线清晰度、策略熔断状态落盘与合约操作体验

### [v0.5.31](https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.31)（2026-12-11）
- 完善桌面端/移动端多屏布局与弹窗避让，优化只读广场交互闭环
- 强化个人只读 API 签名与持仓边界校验

### [v0.5.30](https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.30)（2026-12-11）
- 加固金融数值精度与 SQLite WAL 持久化，优化 K 线渲染性能
- 补齐高频键盘快捷键与深/浅双主题视觉一致性

### [v0.5.29](https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.29)（2026-12-10）
- 强化量化策略精度、链上金狗雷达安全过滤与自定义代理 Fail-Closed 隔离
- 新增 Android 后台监控保活引导与端内响应性能优化

### [v0.5.28](https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.28)（2026-12-10）
- 支持 K 线纵轴自由缩放与浅色主题细节对齐
- 修复带单详情缓存刷新与端内更新说明展示

### [v0.5.27](https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.27)（2026-12-10）
- 强化图床与置顶告警悬浮窗隔离，新增 Android `ntfy` 免费强提醒通道
- 对齐合约等比算仓步长精度与跨端界面细节

### [v0.5.26](https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.26)（2026-12-10）
- 统一自定义代理 Fail-Closed 校验，提升高 DPI K 线与手机端适配体验

### [v0.5.25](https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.25)（2026-12-10）
- 修复合约步长精度与策略多仓风控逻辑，优化异动雷达与学院使用体验

### [v0.5.24](https://github.com/Aw999Lab/bcm-terminal/releases/tag/v0.5.24)（2026-12-10）
- 升级策略回测 / Testnet / 金狗雷达精度与免梯热恢复能力
- 完善 Windows / macOS / Linux / Android 四端数据目录与打包发版链路
