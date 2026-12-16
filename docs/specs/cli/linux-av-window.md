# Linux 受检 AV `--av-window` CLI 合同（PLAN-099 / B05）

> **状态**：已合入并实机验证（2026-12-17，[PLAN-099](../../../../auto-os/docs/plans/archive/099-m3-linux-launch-and-package-consumption.md)）。
> **适用范围**：`crates/auto` 公开 CLI（Linux 受检 AV 开发入口）；保留既有独立窗默认值及 `-q` / `--server` 拒绝语义。

## 1. 参数定义与解析规则

- 公开形态：`auto run -d <dir> -r av [--av-window independent|rq]`（`crates/auto/src/cli_spec.rs`、`cmd_run.rs`、`tool_ui_ops.rs`）。
- 作用域限制：**仅允许在 Linux 目标 + `-r av` 时使用**。解析后消费并剥离，向底层 `auto-ui-tool` 传递 `AUTO_UI_ENGINE=ace`、`AUTO_UI_BACK_TOPOLOGY=merged` 及 `av_window=independent|rq`。
- 默认值：省略 `--av-window` 时保持既有的 `independent` 本地独立窗口，零回归影响。

## 2. 拒绝边界（在启动任何工具进程前拦截）

- 非 Linux 平台（如 Windows）：具名拒绝（`p099_av_window_refused_on_windows_before_tool_spawn`）。
- 非 AV 模式（`-r rs` / 普通运行）、重复声明 `--av-window`、未知值、以及与 `-q` 等既有禁用参数冲突：一律在委托前具名报错（`p099_av_window_refuses_non_av_duplicate_unknown_and_conflicts`）。
- 帮助文档：`auto run --help` 明确列出 `--av-window`（`p099_help_mentions_av_window`）。

## 3. 委托与 Aunix 实机表现

- Linux 离线委托探针（`192.168.29.131`）验证了未制备 `ui980` 时 `RC1=1` / `RC2=1` 具名拒绝，以及装配 `b02/auto-ui-tool` 后发出 `op=describe` 与 `op=run_ui` 并停在 provider 门禁（无 `op=input` 竞态）。
- Aunix 26.05 COSMIC/Wayland 全链路（`192.168.29.142`，装配 `ui980` `rustc 1.98.0 (88d9e12ae 2026-08-18)`）：
  - `--av-window independent`：窗口 `'计数器'` 点击推进 `0 -> 2`，重开归 `0`。
  - `--av-window rq`：经活跃 `auto-rqhost` 呈现 `'计数器'`，点击推进 `0 -> 2`，关窗 EOF 干净退出，活动宿主重开归 `0`。
