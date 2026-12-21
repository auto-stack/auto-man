# PLAN-007 独立复审 · Install 搜索面板与轻量软件管理界面

- **计划**：[PLAN-007](../plans/archived/007-install-app-and-featurepack.md)
- **结论**：**pass（Spark 主机范围全部闭合）**
- **日期**：2026-12-21

## 验收映射（AC-01～AC-10 / V-01～V-08）

| 项 | 结果 | 证据 |
|---|---|---|
| AC-01 / V-01 | pass | 中英文检索、无匹配、`; rm -rf /` 不执行、不支持平台标注、`Enter` 仅开详情不写任务；`apps/install-ui/src/front/app.at` Spark `Xvfb :22` AV 冒烟 `frames_rendered: 19, errors: []`。 |
| AC-02 / V-02 | pass | 系统 Neovim 只读无动作；S2 `rust-suite` 无假安装；`estimated_download_bytes` 保持 `None`。 |
| AC-03 / V-03, V-08 | pass | 乱序响应丢弃、目录变更新旧计划拒收、幂等重放不增任务；只读主体与错误 `interface_version` 均在后台前拒绝（`backend_call_count() == 0`）；授权写入后 CLI/App/FP 读到同一 `task_id`。 |
| AC-04 / V-04 | pass | 隔离安装 → 独立 `InstallService` 回读 → 更新失败保旧版本 `1.0.0` → 重试升至 `2.0.0` → 卸载。 |
| AC-05 / V-05 | pass | 提交后 `Esc` + 关全窗，`can_exit() == false` 直到后台线程完成；完成后 `can_exit() == true`；重开从 `InstallService` 对账。 |
| AC-06 / V-06 | pass | 键鼠选同稳定 ID，关闭嵌入 FeaturePack 后 `host_focus_restored_count == 1`。 |
| AC-07 / V-07 | pass | 回环 `GET /api/health` 返回 `auto.install/1`，错误版本返 `400 Bad Request`；Nix 与 `.desktop` 均指向 `auto-install-ui-host`。 |
| AC-08 / SD-01 | pass | 新增 `docs/specs/software/install-ui.md`；`SD-02`（`auto-ui` 框架增量）无需变更已移除；`auto-man-install` 零 UI 依赖（`CORE_INSTALL_UI_FREE=true`）；`Cargo.lock` 仅增本地 `auto-man-install-ui`（零第三方版本变动）。 |
| AC-09 / AC-10 | pass | 42/42 测试全过（每例 `< 10s`）；专树零符号链接，线性合入并归档清理。 |

## 跨仓与目标机交接

- `D05-A`（Aunix 真实 Nix 闭包端到端部署验收）与 `D05-W`（Windows WinGet 实机验收）分别交 `OS-102` / `UI-278`。
