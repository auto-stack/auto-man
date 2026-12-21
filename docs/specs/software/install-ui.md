# Install 搜索面板与轻量软件管理界面契约（PLAN-007 SD-01）

- **状态**：active（as-built @ PLAN-007，2026-12-21）
- **接口**：`auto.install/1`（`schema_version: 1`）
- **实现**：可选 workspace 成员 `crates/auto-man-install-ui`（含 `auto-install-ui-host`）、AutoUI 应用与 FeaturePack `apps/install-ui/`、打包定义 `packaging/nix/auto-install-ui.nix` 与 `packaging/desktop/autonix-install.desktop`。
- **边界**：`auto-man-core` 与 `auto-man-install` 保持零 UI 依赖；`SD-02`（`auto-ui` 框架增量）无需修改框架，已移除。

## 1. 搜索、详情与状态规则

1. 查询字符串仅作纯文本检索，永不拼接 shell 执行；`Enter` 仅打开详情页，不直接提交安装。
2. 系统预装项（`Ownership::System`）只读、无卸载动作；未支持平台标记 `Availability::Unsupported`；S2 开发环境套件（`ItemKind::Environment`）无假安装动作；未知下载大小保持 `None`。
3. 异步查询使用单调递增 `query_rev`：晚于新查询到达的旧响应（`rev < query_rev`）必须丢弃，不得覆盖新查询选中项。
4. 写操作严格遵循 `plan` → `submit(plan_id, idempotency_key, drive=false)` → 后台线程 `drive()` → 独立回读；目录修订变化后旧计划拒绝（`Code::StateChanged`）。

## 2. 授权与 FeaturePack（`installfp` 0.1.0）

1. 所有调用携带 `CallerAuth { interface_version, cred }`。
2. `interface_version != "auto.install/1"` 或无对应操作权限（如只读主体请求 `plan`/`submit`/`retry`）在接触 `InstallService` 前拒绝（`backend_call_count == 0`）。
3. 独立 App、嵌入式 FeaturePack（导出 `FpInstallSearch`）与 `auto install` CLI 共享同一用户状态目录与任务 ID。

## 3. 窗口与后台生命周期

1. `Esc` 与关闭窗口不取消已提交任务；无取消按钮（未实现真实取消前不暴露）。
2. `can_exit()` 仅在 `open_windows == 0 && !has_active_tasks()` 时返回 `true`。
3. 重开窗口调用 `reopen_and_reconcile()` 从 `InstallService` 重新读取权威任务与已安装状态。
4. 打包交付仅面向用户级入口（`Exec=auto-install-ui-host`），不接管 COSMIC Launcher 或全局热键。
