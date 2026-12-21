# PLAN-007 交付报告 · Install 搜索面板与轻量软件管理界面

- **计划**：[PLAN-007](../plans/archived/007-install-app-and-featurepack.md)
- **复审**：[docs/reviews/plan-007.md](../reviews/plan-007.md)（**pass**）
- **规范**：[docs/specs/software/install-ui.md](../specs/software/install-ui.md)（`SD-01`；`SD-02` 无需变更）
- **日期**：2026-12-21

## 交付内容

- 新增可选 workspace 成员 `crates/auto-man-install-ui`（未加入 `default-members`）：含 `PolicyConfig`/`CallerAuth` 鉴权门、`InstallUiSession` 状态机与后台 worker、`http_host` 回环桥及 `auto-install-ui-host` 二进制。
- 新增 `apps/install-ui/`（`pac.at`、`src/front/app.at`）与 `installfp` 0.1.0 FeaturePack（导出 `FpInstallSearch`）。
- 新增 `packaging/nix/auto-install-ui.nix` 与 `packaging/desktop/autonix-install.desktop`。
- `Cargo.lock` 仅增 `auto-man-install-ui` 本地包条目；`auto-man-install` 零 UI 依赖。

## 验证摘要（Spark ARM64）

- `cargo test --locked --offline -p auto-man-install -p auto-man-install-ui -- --test-threads=1`：**42/42 PASS（0 failed）**
  - `auto-man-install`：lib 3/3（0.00s）、`core` 19/19（0.76s）、`nix_adapter` 8/8（1.38s）、`winget_adapter` 4/4（1.01s）
  - `auto-man-install-ui`：`plan007_install_ui` **`V-01..V-08` 8/8（0.34s）**
- Spark `Xvfb :22` 原生 AV 冒烟（`apps/install-ui/src/front/app.at`）：**`frames_rendered: 19, errors: []`**。
