# 代码与发布质量规范

`BinanceCopyMonitor-v2`（BCM Terminal）的每一次改动、PR 审查与发版均须严格遵守以下规范。未通过任一门禁的改动不得合入主干或打标发版。

---

## 1. 改动必须守住的核心底线

| 规范项 | 审查者与作者须核验的内容 |
| --- | --- |
| **单目标范围（Single-goal scope）** | 每个 PR 或提交只解决关联 GitHub Issue 或同模块打包任务要求的问题；无关重构另行拆单。 |
| **全链路贯通验证（Whole-path verification）** | 必须从前端 UI 交互 → TypeScript `invoke` 桥接 → Tauri IPC 命令 → Rust Worker/存储 → SQLite/网络逐层核验再回到界面；单个底层函数单测无法替代端到端链路校验。 |
| **同类兄弟分支一次改齐（Fix every sibling）** | 修改任何字段、枚举、文案或网络分支前，先用 `git grep` 扫描全仓同类调用面（如 `bcm-binance`、`bcm-anomaly`、`bcm-notify`、`CopyTradingView`、`AnomalyRadarView`、`NotificationAndNetDrawer`），一次改全。 |
| **读取失败代表「未知」，绝非「空列表」** | 网络超时、HTTP `451`/`429` 或 JSON 解析失败必须返回 `Err`，严禁返回 `Ok(vec![])` 或默认空状态以免触发误报平仓电话或清空本地缓存。 |
| **禁止锁内或热 WS 循环阻塞等待** | 严禁在持有互斥锁/写锁期间 `.await` HTTP 或磁盘 I/O，严禁在实时 WebSocket `select!` 主循环内阻塞等待慢速 REST 请求。 |
| **严禁覆写用户已保存配置** | 新增配置字段必须使用 `#[serde(default = "...")]`，确保升级、重启与导入合并时完整保留用户配置与加密密钥。 |
| **统一限流与 IP 封禁退避** | 统一在 `BinanceNetError` 识别 `429`/`90801003`/`11012005` 与 `418` 语义，同出口 IP 封禁/限流时立即中止同出口镜像重试，按出口通道共享 FAPI/BAPI 冷却时间，并对齐 `EndpointPool`、`copy_poller`、`square_poller`、`anomaly_worker` 与预热路径退避策略。 |

---

## 2. 合入与发版前八项强制验收门禁

1. **Red Check（先确认新测试真能捕获缺陷）**
   - 先编写复现回归测试（或暂存修复后运行测试），确认其以真实行为断言 `FAIL`（编译报错或跳过不计），再恢复修复确认 `PASS`。
2. **全量 6 阶段质量门禁（`./scripts/check.ps1`）**
   - 提交/合并前须运行全仓质量门禁（并行 `npm run typecheck` + `npm run build:vite`、`npm test`、`cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`、静态不变量门禁 `node scripts/check-invariants.mjs` 与隐私脱敏门禁），不能只跑单个 Crate。
3. **真实运行面验证**
   - 改动币安 REST/WS 客户端须实测真实接口（或显式说明无法实测的原因）；影响桌面打包、窗口、托盘或 IPC 的改动须验证 `npm run tauri:build` 产物。
4. **显式列出 `Not run`**
   - 在 PR、提交或 Issue 验收说明中，凡未在真机或真实凭据环境下运行的项目（如 Android 真机 `.apk` 安装或缺少真实 Token 的语音电话实拨），必须在 `Not run:` 下明确列出，严禁静默省略。
5. **主干 CI 全绿后再打发版标签**
   - 在目标提交于 `main` 完成 `.github/workflows/ci.yml` 全绿（`gh run list --branch main` 状态为 `success`）前，绝不允许推送 `v*` 发版标签；被新提交取消的运行不算通过。
6. **原子 SHA 合并与 Issue 闭环**
   - 触及 Rust/CI/发版安全脚本的核心车道 PR（`AGENTS.md §5.3`）须通过 `gh pr merge --match-head-commit <reviewed-sha>` 合并（纯前端 `src/**`、文档、样式与前端测试可在通过 `./scripts/check.ps1` 与对抗式审查后走主干快车道合入 `main`）。`.github/workflows/release.yml` 发布 GitHub Release 后，自动或补充在关联 Issue 下同步修复说明、版本号与下载链接。
7. **候选构建沙箱巡检与浸泡门禁**
   - 打标发版前须在隔离的 `BCM_PROFILE=dogfood` 便携沙箱内通过 `scripts/dogfood/run.ps1` 与 `scripts/dogfood/launch-smoke.ps1 -Sandbox -Exe <release-exe>`（绝不覆盖或干扰用户日常客户端），无用户客户端运行时的默认档案单实例校验通过 `scripts/smoke-launch.ps1 -Exe <release-exe> -Seconds 15 -CheckSecondInstance` 完成，NSIS 安装包静默安装与升级校验在 `.github/workflows/release.yml` 的 Windows runner 上执行。
8. **UI 布局对照官网页还原度检查**
   - 任何修改 `src/**` 页面布局或样式的改动，必须运行 `node scripts/ui-parity/run.mjs --pages <affected>`，并在 PR 描述或快车道提交/Issue 验收评论中附上 `layoutScore` 与列宽/区块对比表（修复新增布局漂移或明确说明原因）。
   - 官方币安页面仅在未登录态抓取，截图仅保留在本地且绝不上传含个人信息的图片；若官方页面触发人机校验（`BLOCKED`），记录至 `Not run`；若官方设计 Token 变更，须同步更新 [docs/ui-spec/binance-extracted-tokens.md](ui-spec/binance-extracted-tokens.md)。
