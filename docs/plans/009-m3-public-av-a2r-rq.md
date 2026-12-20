---
plan_id: PLAN-009
status: drafting
feature_name: "M3 B07 · 公开运行入口与双窗口联调"
author: [Codex]
created_at: 2026-12-20
updated_at: 2026-12-20
plan_revision: 1
supersedes_spec_components: []
new_spec_components: []
touched_goals: []
affects: [auto-man/cli]
current_step: 0
total_steps: 6
---

# PLAN-009 · M3 B07 · 公开运行入口与双窗口联调

## 0. 变更摘要

**Spark 主办。** 统一核对 AV 工程命令与预编译 A2R 安装入口，给 D04 一个可以复用的四格样本。

## 1. 目标

一次公开调用能追到实际业务进程、窗口、消息处理者和退出回收，既能判断用错执行器，也能辨认未接入 RQ 的窗口。

## 2. 架构方案

AutoMan 维护公开参数与工具选择。AutoUI 维护独立窗口、RQ 客户端和宿主。AutoOS 消费包及菜单。以 Counter 作为单一输入，保持执行器和窗口模式两条轴独立。

## 3. 技术栈

Rust、auto CLI、auto-ui-tool、ui-desktop、独立 RQHost。Spark 使用 Linux ARM64 原生工具。涉及目标系统时，由 Windows 侧在 Aunix x86-64 上单独回验，记录两端的来源差额。

## 4. 需求分析与背景调查

[联合排期](../../../auto-lang/docs/design/strategy/v06-m3-delivery-roadmap.md#wave-3) · [状态与执行顺序](../../../auto-lang/docs/design/strategy/v06-m3-m35-execution.md) · [当前合同](../specs/cli/linux-av-window.md)。规划时 auto-man 为 `664b9adc64`，语言仓为 `00145dec1b`，UI 为 `8d42e2d4df`，AutoOS 为 `cddc39e38b`。开工时重新核对实际采用提交、依赖锁与活动写入者。

[Man-005](archived/005-cli-explicit-av-run.md) 已交显式 AV，[OS-099](../../../auto-os/docs/plans/archive/099-m3-linux-launch-and-package-consumption.md) 已交包消费，[UI-277](../../../auto-ui/docs/guides/spark-counter-matrix.md) 已验开发四格。三份结果采用不同入口和提交，须联合复验。

**前置和交接。** B02～05 已交。可先核默认命令和最小包。向 [OS-106 · D04](../../../auto-os/docs/plans/106-m3-first-integrated-image.md)、[TERM-030 · B08](../../../auto-term/docs/plans/030-m3-shared-linux-pty.md)、[OS-107 · C02](../../../auto-os/docs/plans/107-m3-counter-installed-matrix.md)、Man-007 交已验入口；这里用隔离包根，不反向等待 D04 镜像。

## 5. 详细设计

1. 在 `crates/auto/tests/plan005_av_ui_cli.rs` 旁补公开参数与错误分流。记录可执行路径、版本、项目、模式、请求 ID、退出状态和下游实际处理者。
2. 对照 `auto-os/host/desktop/src/ace_host.rs` 与 `private_rqhost.rs`，分别保留独立客户端、独立 RQHost 和桌面嵌入的差异。缺模块、坏清单、缺宿主不改走其他执行器。
3. 按 A → 断连 → B 重开，核端点归属、旧事件不重投、第二实例独立和退出后端点消失。共享代码缺陷交原仓单独修复。

### 规范增量

SD-01 · 沿用 `docs/specs/cli/linux-av-window.md`，本案验证既有合同，无新增公共行为。AC-02、03 的结果记入报告。若需要改变接口或扩大支持范围，先交责任仓复核并修订计划。

路线状态跟随实际证据更新，开发机、安装机及未执行项分列。历史归档保持原验收范围。

## 6. 测试设计

均待执行。按原配置记录主机、命令、退出码、实际分母、耗时、原始失败、重放、排除、产物摘要与回收。无样本、缺件或未触达业务保持待验。

先运行 `cargo test --locked --offline -p auto --test plan005_av_ui_cli`。在 Counter 工程分别执行 `auto run -r av` 与 `auto run -r av --av-window rq`。预编译路径按 [安装入口](../../../auto-os/docs/specs/release/linux-app-launch.md) 用 `ui-desktop --launch-installed <登记 ID> --render-mode <independent 或 rq> --packages-root <隔离包根>`，按实际安装记录指定清单。

- **V-01**　追溯 AV 会话和实际 A2R ELF 的 SHA、架构及装载路径，错架构包应在启动前拒绝。
- **V-02**　四条入口分别由键鼠触发计数，双实例分别达到 2 与 1。修改源重启只影响 AV，A2R 仍来自固定包。
- **V-03**　非法参数、缺模块、缺宿主、重复入口和断连要给出明确结果，关闭后进程树、映射、端点可回收。
- **V-04**　在 Aunix 用最小预装包复测四格并记录 Windows 公开参数回归。此处不要求首份集成镜像已冻结。

## 7. 验收标准

- AC-01 · work · V-01 核清来源、实际入口、依赖与原失败，具备可复建输入。
- AC-02 · work · V-02 四条公开路径均到达真实事件处理者，版本和计数一致。
- AC-03 · work · V-03、04 错误不发生静默回退，复连和跨平台差额有据。
- AC-04 · review · 独立复核实际生产与消费路径、差异、负控和 SD-01。未解决的必验缺口保持开放。
- AC-05 · merge · 复核冻结版本与受影响验证集。合入后核对报告、规范影响、交接、归档及本案材料和专树清理。

## 8. 执行步骤

获准后使用独立专树 `~/.codex/worktrees/man-009/auto-man`，分支 `codex/man-009`。主检出仅做计划簿记。材料登记到 `~/autostack/plan-artifacts/plan-009/auto-man/`，按机器和轮次隔离，原始日志不入库。禁止在树内建链接，清理前按仓规做归属与守卫检查。

- [ ] T-01 · work · 核 §4 前置，复查 CLI 夹具和包记录。 V-01，AC-01。
- [ ] T-02 · work · 接 T-01，核 AV 与安装参数，补 CLI 正反例。 V-02，AC-02。
- [ ] T-03 · work · 接 T-02，联调 RQHost、双实例和断连。 V-02、03，AC-02、03。
- [ ] T-04 · work · 接 T-03 和 §4 现场条件，向 D04 交实测命令与四格记录。 V-04，AC-03。
- [ ] T-05 · review · 接全部 work，独立核 §7，记录于 `docs/reviews/plan-009.md`。AC-04。
- [ ] T-06 · merge · 接 T-05，在冻结提交验证并交 `docs/reports/plan-009.md`，更新排期引用，归档和守卫清理。AC-05。

## 9. 复审记录

2026-12-20 · stage: new · r1 · outcome: pass · 仅完成规划。next: work，待执行授权。§1～8 以获准时本文件的 Git 版本为准。未开工，V-01～04 未执行。

## 10. 待澄清事项

由 AutoMan 负责人确认当前 CLI 和工具配对。缺少同版包或真实宿主时先保留未验入口。
