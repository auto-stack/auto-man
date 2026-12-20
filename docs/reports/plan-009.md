# PLAN-009 交付报告 · M3 B07 公开运行入口与双窗口联调（Spark）

- **计划**：[PLAN-009](../plans/archived/009-m3-public-av-a2r-rq.md)
- **复审**：[docs/reviews/plan-009.md](../reviews/plan-009.md)（`review_scope: final`，**pass**）
- **日期**：2026-12-21
- **主机**：Spark（Linux ARM64），私有 `Xvfb :19`（无遮挡）
- **范围结论**：Spark 侧全部必验项（T-01～T-06）闭合归档。

## 关键提交与工具身份

- 阶段落地：`bd1a072`（锁对账）、`ec860a6`（夹具与用例）、`0f1d244`（R-01/R-02）、`a222328`（R-06 精确 socket 清理）、`f86b8be`（阶段复核）。
- 工具摘要：`auto-ui-tool` `ddc7d19fedd421184486bfb2c9ec278a3f7a9eae685a59333b23c9e2e7ec78fb`、`auto` `df4e2319c9b8957924dde527f405de2cab18e02b82db719576b5d1043af9064e`。

## 验证摘要

- `cargo test --locked --offline -p auto --test plan005_av_ui_cli p009 -- --test-threads=1`：**4/4 passed（9.63s）**。
- P-01 双实例 `av-rq`（`Xvfb :19`，`p01-result.json` `106e3a2b…`）：实例 A `0→1→2`（`ev-a.json` `86c55b35…`），实例 B `0→1`（`ev-b.json` `2df02d05…`），`errors: []`，宿主停止后两客户端均 `HostLost`、`rc=0`、`socket_leftovers: []`。
- R-06（`a222328`）代码复核通过：仅删除 `{name}.sock`、`{name}-lock.lock`、`{name}-app-<digits>.sock`。
- F-04（`p005_v03_vm_control_is_legacy_vm_not_av`）：确认为既有独立基线问题（20.039s 超 10s 门），保留原样本不改。

## 跨仓交接（P-02 / P-03）

- **B07-W → UI-278**：Windows 公开参数回归与默认执行器核验。
- **B07-A → OS-102 / OS-106 / OS-107**：Aunix x86-64 `ui-desktop --launch-installed` 正路径与安装态四格。
- **既有跨仓问题（不属本案修改）**：F-01（`auto-ui` 脚本关闭路径）、F-02（`auto-os` 错架构预检）。
- **规范增量**：SD-01 无变更（`docs/specs/cli/linux-av-window.md` 未动）。
