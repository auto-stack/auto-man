---
plan_id: PLAN-005
status: archived
feature_name: 显式 AV 桌面运行入口
author: [Codex]
created_at: 2026-12-04
updated_at: 2026-12-05
plan_revision: 2
current_step: 5
total_steps: 5
depends_on: [auto-lang/PLAN-982, auto-ui/PLAN-146]
supersedes_spec_components: [docs/specs/cli/structure-closure.md]
new_spec_components: []
touched_goals: []
---

# AutoMan PLAN-005 · 显式 AV 桌面运行入口

## 0. 变更摘要

2026-12-05 r2。`auto run -r av` 已接通：请求的有效后端名 `av` 即工具侧接收标识，AutoMan 以 AV 会话启动工具子进程（仅子进程环境 `AUTO_UI_ENGINE=ace` + 合并拓扑），AutoUI `run_ui` 分流到受检单源/包车道与本地 Iced。V-01 至 V-04 在同版候选上执行完毕；同版 `-r iced` 定向回归曾被依赖头上的既有 A2R 代码生成缺陷阻塞（见 §10），r2 修 auto-lang 后补跑 4/4。T-04 已关闭，T-05 待合入。

2026-12-04 r1。增加 `auto run -r av`，供 UI Demo 直接启动受检 AV。用户授权本轮只立项，产品实施与验证待开工。

## 1. 目标

从项目目录运行 `auto run -r av`，或用 `-d` 明确指定项目目录。AutoMan 自动发现同版工具并为本次工具子进程选择 AV，默认打开本地 Iced 窗口。带后端的项目默认在进程内合并。使用同一份 `auto.exe` 与 `auto-ui-tool.exe` 仍可按原约定运行 `auto run -r vm`。用户无需手动设环境变量或直接启动工具。

范围包括 AutoMan 公共 CLI、已有工具发现与会话边界，以及达到该入口所需的 AutoUI 分派和验收。RQ、分离后端、VM 默认切换与旧链退役继续按各自合同。`-r iced` 保持现有 A2R 执行语义。

## 2. 架构方案

沿用 `auto.exe → tool_ui_ops → auto_tool_client → auto-ui-tool.exe`。`-r av` 是 `run` 的显式选择，使用现有版本与能力检查、进程管理及运行终态。`AUTO_UI_ENGINE=ace` 和 AV 合并模式配置通过独立的工具启动参数进入本次子进程，复用 `ToolClientSpec::env`。模式绑定在工具进程整个生命周期，同一连接若已按另一引擎启动，使用现有发现及启动设施另开匹配的会话。AV 选路及拓扑配置无需写入调用方或 `auto.exe` 的进程级环境。

AutoUI 由受检入口进入已有单源/包判定、后端准备和 AV 窗口链。AV 显式路由应有可识别的接收能力或请求标识，使旧工具、无 ACE 支持的工具及不兼容协议具名拒绝，避免把旧 VM 运行结果误当成 AV 结果。T-01 确定最小接线点和同版能力检查，优先复用现有协议扩展与发现机制。

## 3. 技术栈

Rust、clap、I-TOOL v1、ACE/AGE AV、Iced。首验 Windows x64 的同版 `auto.exe` / `auto-ui-tool.exe`，工具以 `ace-vue` 启用现有 `ace-bridge`，同时保留旧 VM。开发与产物准备分开，真窗验证在同一候选上串行。

## 4. 需求分析与背景调查

- 2026-12-04 用户授权在 AutoMan 新建小计划，范围为显式 AV 入口、子进程临时环境、默认本地 Iced/merged，以及单文件和带后端 Demo 验收。本稿只写执行合同。
- AutoMan 当前对照点 `dc6edc4`。[CLI 结构规范](../specs/cli/structure-closure.md) 规定分派、诊断及工具进程的既有职责。[参数声明](../../crates/auto/src/cli_spec.rs)、[运行编排](../../crates/auto/src/cmd_run.rs)、[工具适配器](../../crates/auto/src/tool_ui_ops.rs) 以及 [ToolClientSpec](../../crates/auto-tool-client/src/lib.rs) 是本计划接口。既有工具连接为惰性单连接，启动规格已有进程级环境覆盖能力。
- [AutoLang 982](../../../auto-lang/docs/plans/archive/982-ace-m2-man-gen.md) 提供公开 CLI 与同版工具发现、A2R 与 Vue 证据。[AutoUI 146](../../../auto-ui/docs/plans/archived/146-os064-ace-desktop-package-entry.md) 提供生产受检 AV 单源和包车道，依赖版本至少含 `5306915b`。[工具分派](../../../auto-ui/crates/auto-ui-tools/src/tool_ops.rs)、[AV 入口](../../../auto-ui/crates/auto-ui-tools/src/run_vm.rs) 和[受检包规范](../../../auto-ui/docs/specs/runtime/ace-package-widgets.md) 已核对。[OS-064 的独立单文件复验](../../../auto-os/docs/plans/064-ace-desktop-and-app-migration-batches.md) 已用 002 原入口确认受检 AV 能启动。本计划需要重验新公共命令。

## 5. 详细设计

| 接缝 | 约定 |
|---|---|
| 公共命令 | `-r av` 与 `--render av` 同义，帮助中可发现。当前目录与 `-d <demo>` 复用现有项目及前端入口解析。只承诺本计划的 `run` 命令，`build/gen/watch` 和 `pac.at render` 的其他目标沿既有合同。 |
| 工具启动与引擎 | 发现到的同版工具以 AV 会话启动，子进程环境显式选择 `AUTO_UI_ENGINE=ace` 和合并模式，受检包复用 `AUTO_UI_BACK_TOPOLOGY=merged`。旧 VM 请求沿原逻辑，保留已有用户显式环境开关。若同进程内发生跨引擎请求，核实际子进程身份与初始环境。 |
| 桌面/后端 | 单前端单元且无包意图走受检单源。带 `src/back/api.at` 的工程走 `load_app`，端点在进程内会话执行，窗口用本地 Iced。第一版验收范围为默认窗口和合并模式。运行参数请求超出现有 AV 支持时给出明确诊断。 |
| 失败和观察 | 工具缺失、旧版工具/能力、无效项目或受检拒绝通过既有 CLI 诊断与退出码返回。成功证据须包含实际 AV 选路，沿已有工具跟踪及宿主状态观察，窗口标题或 CLI banner 单独不足以判定。 |

### 规范增量

| delta_id | 动作 | 目标 | 规则 | 原因 | 验收 |
|---|---|---|---|---|---|
| SD-01 | modify | `docs/specs/cli/structure-closure.md` | 在命令编排与工具进程规则补充 `run -r av`、子进程引擎作用域、默认本地 Iced/merged，以及与 VM/A2R 的兼容入口。 | 记录公共 CLI 的新可用行为。 | AC-01/02/03/04 |

## 6. 测试设计

以下为待执行验证。每腿固定两二进制的版本和哈希，记录实际命令、阶段诊断和退出状态。真窗用现有窗口验证接口或 AutoUI 受检跟踪取证，进程与端点观测按实际候选记录。

| ID | 输入和正式入口 | 独立可观察预期 |
|---|---|---|
| V-01 · 单前端文件 | [002-counter](../../../auto-ui/examples/ui/002-counter/src/front/app.at) 原项目，从该目录跑 `auto run -r av`。用原始主题依赖，子进程引擎选择由 CLI 提供。 | 受检单源、实际 AV 和本地 Iced 首帧。按加、加、减、重置，核显示值 `0→1→2→1→0`。关闭时回收窗口与本次工具会话。 |
| V-02 · 带后端 Demo | T-03 新增最小项目夹具 `crates/auto/tests/fixtures/plan005/av_backend_demo/`，含 `pac.at`、单个 `src/front/app.at` 与 `src/back/api.at`。沿 146 已有 `GET /api/ping` 验证形态，前端按钮通过现有受检 API 调用。执行 `auto run -d <demo> --render av`。 | 到达 AV 包 loader，拓扑为 merged，出现本地 Iced 首帧。点击后将真实后端的返回值从待查态显示为 `42`。独立副本只改后端返回值为 `73`，重跑必须显示 `73`。无独立后端 HTTP listener 或进程，关窗后会话回收。 |
| V-03 · 同版引擎隔离 | 同一对预建二进制交替执行 `-r vm → -r av → -r vm`。干净环境走 VM 控制，再用继承值和进程边界探针检查 AV 局部覆盖及上一会话隔离。 | 两次 VM 控制观察到旧动态 UI 路径，AV 仅对自己的工具子进程注入引擎值。调用方原环境一致，后续 VM 不接到先前的 AV 子进程。同版 `-r iced` 定向回归保持 A2R。 |
| V-04 · 拒绝与诊断 | 公共 AV 命令指定缺失工具、旧/未带 AV 能力工具，并重放坏包入口。 | 非零退出和可区分的阶段错误，未发布成功窗口或旧 VM 结果。修正输入后同一正式入口恢复。 |

定向覆盖现有 AutoMan [Iced CLI 集成测试](../../crates/auto/tests/plan982_iced_ui_cli.rs) 与现有 CLI 工具发现和子进程门。拟新增 `cargo test -p auto --test plan005_av_ui_cli`，T-03 固定准备预建工具的命令、无窗断言和经同一公开命令的有窗入口。AutoUI 触及共用启动逻辑时复用 `run_vm::` 定向回归和 146 已有合并拓扑边界。

## 7. 验收标准

| ID | owner_stage | 关闭条件 |
|---|---|---|
| AC-01 | work | 公共参数可发现，V-01 真窗和独立状态轨迹证实 AV 单源执行。 |
| AC-02 | work | V-02 两条输入都从实际后端读回，确认包车道、进程内合并及关窗回收。 |
| AC-03 | work | V-03/V-04 证明同版双引擎隔离、进程级环境作用域、既有 A2R 和具名拒绝。 |
| AC-04 | review | 冻结同版两仓及工具候选，独立复核真实入口、回退反例、进程隔离和 SD-01。 |
| AC-05 | merge | 合入已审版本与 SD-01，登记可执行命令、候选来源和两例收据，归档并清理。 |

## 8. 执行步骤

开工时使用可用的任务工具登记以下 ID。计划组树为 `D:/autostack/.wt/man-005/auto-man`，分支 `codex/plan-005-dev`。需要产品接线时在同组 `auto-ui` 工作树实施，实际依赖版本在 T-01 冻结。计划证据放在 `D:/autostack/plan-artifacts/auto-man/plan-005/`。

- [x] T-01 冻结入口、候选和两例输入
  - `owner_stage: work` · AC-01/02/03。对照现有 CLI、工具发现、会话复用和 AV 受检入口，明确兼容工具的接收标识与拒绝点。
  - 结论：接收标识 = I-PROJECT 请求的 `render.effective_backend == "av"`（随请求过线，单源为 CLI 本次有效前端）。旧工具的 `frontend_names()` 对未知后端为空，`run_ui` 在任何副作用前具名拒绝（`request declares []`）；未带 `ace-vue` 的工具在 AV 臂具名拒绝 `av.lane-unavailable`。无需改 auto-tool-protocol。可行性探针（2026-12-05，OS-064 组预建二进制）确认托管工具路径下 `AUTO_UI_ENGINE=ace` 即进入受检 AV（trace `lane=single_file` / `lane=package, topology=merged`）。
- [x] T-02 接通显式 AV CLI 和工具子进程
  - `owner_stage: work` · AC-01/02/03，依赖 T-01。接通实际分派、环境覆盖、包拓扑和诊断。
- [x] T-03 验证双引擎与两个 Demo
  - `owner_stage: work` · V-01 至 V-04，依赖 T-02。补带后端夹具与必要定向回归，在同版候选上跑公开命令并留证。
- [x] T-04 独立复核冻结候选
  - `owner_stage: review` · AC-04，依赖 T-03。结论：`blocked`（iced 回执）→ r2 用户授权修 auto-lang 后补跑通过，关闭。
- [x] T-05 合入、规范沉淀与归档
  - `owner_stage: merge` · AC-05，依赖 T-04。

## 9. 复审记录

2026-12-04 · `stage: new | plan_id: auto-man/PLAN-005 | plan_revision: 1 | outcome: pass | next: T-01，待开工`。静态合同覆盖 AC-01 至 AC-05 与 V-01 至 V-04。本轮只立项，候选未构建，验证未执行。

2026-12-05 · `stage: work | plan_id: auto-man/PLAN-005 | plan_revision: 2 | outcome: partial → 待 T-04 | next: review`。

**工作树与候选**

- auto-man：`D:/autostack/.wt/man-005/auto-man`，分支 `codex/plan-005-dev`，基线 `82f2fd4`，工作提交 `600d632`。
- auto-ui：`D:/autostack/.wt/man-005/auto-ui`，分支 `codex/plan-005-dev`，基线 `056751f1`，工作提交 `4c907f88`（detached 同级依赖：auto-lang `36ffc3579e`、auto-web `5d97406`、auto-down `680255b`）。
- 冻结候选（debug）：`auto.exe`（复核修复 r1 后）sha256 `addefc28c7aa4976588773c8071556d7a1d620ffe8881ecba4b6922fc5b52789`（复核前的链接 `4e505a4115085d2b4ec5ae580d70174f5d396ae4c5eb8eca1de2539242192d9b`（运行时/CLI 定向回归跑在同一源码的前一次链接 `8777045f…` 上）；`auto-ui-tool.exe`（`--features ace-vue`）sha256 `74fee1a7a2537ec256010aed796e40e332f5fa9a05e8b939746f7f3b065efa28`（末轮 plan005 与 AutoUI 侧回归所用；更早一次链接 `58fdb8fbde1f454c3c0e4b49b8f6bfbf1d855c60621e5a954f107a679432cad6` 用于前几轮，源码相同）。旧工具对照：`D:/autostack/auto-ui/target/debug/auto-ui-tool.exe`（2026-12-03 构建，无 AV 能力）sha256 `1c7d9eef8f36359b9de6fce1e4b6c8227d27732c15c140d5b1ea09972562a1e1`。
- 预备（显式预测试构建，测试体内不编译）：auto-ui 仓 `cargo build -p auto-ui-tools --bin auto-ui-tool --features ace-vue`（对齐依赖头后 2m20s）；auto-man 仓 `cargo build -p auto --bin auto` 与 `cargo test -p auto --test plan005_av_ui_cli --no-run`（最终重建未单独计时）。日常运行：`AUTO_UI_TOOL_BIN=<工具> AUTO005_PRE_AV_TOOL_BIN=<旧工具> cargo test -p auto --test plan005_av_ui_cli -- --test-threads=1`。

**实现要点**

- AutoMan：`cli_spec` 帮助可发现 `av`；`cmd_run` 在发现工具前具名拒绝超出的运行参数、解析拓扑并登记 AV 会话；运行时把 `av` 解析为 VM 底座上的 `UiOps::av_run`；`ToolUiOps` 按引擎身份区分工具连接，AV 连接经 `ToolClientSpec::env` 注入 `AUTO_UI_ENGINE=ace` 与拓扑，旧工具/缺能力工具的拒绝被映射为可区分诊断。
- AutoUI：`run_ui` 以请求有效后端名 `av` 分流到受检 AV 臂（环境守卫 + 同一 `run_vm` 托管链，未带 `ace-vue` 具名拒绝）；受检会话横幅不再冒充旧 VM；evidence 新增有界 `text_history`。

**本轮实际执行的测试**（最终候选；此前各轮见 `D:/autostack/plan-artifacts/auto-man/plan-005/`。plan005 前一轮较空闲时最大 2.702s，末轮因机器并发最大 4.970s，两轮均 10/10；复核修复 r1 后为 11 例 11/11，下表为 r1 一轮）

| 测试模块 / 实际范围 | 结果 | 准备/构建 | 发现 | 测试 | 清理 | 总墙钟 |
|---|---|---|---|---|---|---|
| `cargo test -p auto --test plan005_av_ui_cli -- --test-threads=1` | 11 执行 / 11 过 / 0 跳过 | 复用预备产物 | 未单测 | 17.89s | 含在各例内 | 30.33s |
| `cargo nextest run -p auto-man-runtime --lib` | 133 执行 / 133 过 / 4 跳过 | 含在 62.7s 墙钟内 | — | 5.36s | — | 62.67s |
| `cargo test -p auto --test plan816_cli_driver --test cmd_ui --test autodesk_client_smoke --test plan1188_nested_project_cli` | 10 执行 / 10 过（plan1188 0 例） | 含在墙钟内 | — | 各 0.00–1.94s | — | 13.01s |
| `cargo test -p auto-ui-tools --features ace-vue --lib run_vm::` | 13 执行 / 13 过（253 过滤掉） | 含在墙钟内 | — | 0.73s | — | 4m39.54s |
| `cargo nextest run -p auto-ui-tools --features ace-vue --test tool_process --test legacy_build_semantics --test resources_manifest` | 27 执行 / 27 过 / 11 跳过 | 含在墙钟内 | — | 0.50s | — | 14.76s |
| `cargo test -p auto --features ace-candidate --test plan982_iced_ui_cli`（定向回归） | 4 执行 / **0 过 / 4 败** | — | — | 4.82s | — | 42.87s |

plan816 首轮 3 例因缺预备产物 `te-child.exe` 失败（同级 auto-lang 未构建），在同级仓 `cargo build -p auto-tool-execution --bin te-child` 后复跑通过。机器占用：执行期间另有 lang-1068 nextest 与 auto-shell plan-098 的 cargo test 在跑；本轮只做定向测试，未启动统一联合，也未等待其结束。

**新增用例**

| 用例 | 行为与断言 | profile | 实测秒 | 结果 / ≤10s |
|---|---|---|---|---|
| `p005_run_help_lists_av_render` | `auto run --help` 含 `av` 说明 | debug | 0.154 | 过 / 是 |
| `p005_av_refuses_flags_beyond_av_support_before_any_tool` | `-q`、`--server vm`、`--server rust` 在工具发现前具名拒绝 | debug | 0.576 | 过 / 是 |
| `p005_av_missing_tool_is_named_refusal` | 缺工具 = 具名发现失败，无 AV 会话 | debug | 0.212 | 过 / 是 |
| `p005_v01_counter_single_file_checked_av_trajectory` | 真窗：trace `single_file/completed` 且 exe 为预备工具，`text_history` 为 0→1→2→1→0，会话关闭且进程回收 | debug | 1.968 | 过 / 是 |
| `p005_v02_backend_demo_merged_reads_real_backend` | 真窗：包车道 merged、`REQ GET /api/ping`、显示 42；独立副本显示 73；两次会话进程均已回收 | debug | 3.708 | 过 / 是 |
| `p005_v03_vm_control_is_legacy_vm_not_av` | 真窗：`-r vm` 走旧动态 UI，无 AV 横幅、无 ACE trace | debug | 1.257 | 过 / 是 |
| `p005_v03_av_overrides_inherited_engine_for_its_child` | 真窗：继承 `AUTO_UI_ENGINE=a2r` 下 `-r av` 仍进受检 AV | debug | 1.698 | 过 / 是 |
| `p005_av_no_merge_selects_checked_split_topology` | 真窗：`--no-merge` → 包车道 split，显示 42 | debug | 3.030 | 过 / 是 |
| `p005_v04_bad_package_refused_then_same_entry_recovers` | 越界 `photo_root` 在 `plan_failed` 具名拒绝、未进 loader；修正后同一入口恢复 | debug | 2.184 | 过 / 是 |
| `p005_av_variants_normalized_and_refused_outside_run` | `-r AV` 仍进受检 AV 且不被误报为旧工具；`build/gen -r av` 具名拒绝 | debug | 2.385 | 过 / 是 |
| `p005_v04_pre_av_tool_is_named_refusal` | 旧工具被具名拒绝（不服务 `av`），未开 AV 会话；未设 `AUTO005_PRE_AV_TOOL_BIN` 时记为跳过 | debug | 0.450 | 过 / 是 |

2026-12-05 · `stage: review | plan_id: auto-man/PLAN-005 | plan_revision: 2 | review_scope: internal | outcome: blocked | reviewed_commit: auto-man 600d632 / auto-ui 4c907f88`。独立复核上下文（只读、不构建；自测哈希与基线一致）重验：AC-01、AC-02 的真实入口、轨迹、进程回收成立；AC-03 的双引擎隔离（含反向对照：`-r vm` + 继承 `AUTO_UI_ENGINE=ace` 仍走旧会话身份进受检 AV）、子进程环境作用域、具名拒绝成立；SD-01 逐条可执行核对一致。**未闭合**：`-r iced` 通过性回执——复核者自己用 OS-064 对照对子复现了同一 `fn_d___age_ev_init`，认定“与坏基线等价”不构成通过回执，AC-03 不能据此关闭。次要发现 4 项（无阻断）：① V-02 的 10s 计时门只盖住第一段窗口；② `-r AV` 等变体经 CLI 门后在工具侧精确匹配失败，被误报为“旧工具”；③ `build/gen -r av` 被静默当成 vm（基线是 `Unknown render target`）且 SD-01 未记；④ SD-01 章节插在 §3 之前。

修复 r1（auto-man `7a00305`，auto-ui 无改动）：`av` 只在 `run` 臂放行，其他命令恢复具名拒绝；CLI 侧把变体规范为小写 `av`；V-02 计时门移到两段之后；新增 `p005_av_variants_normalized_and_refused_outside_run`；SD-01 调序并记录拒绝与规范化。r1 后：plan005 11/11（最大 3.708s），auto-man-runtime 133/133，plan816_cli_driver 7 + cmd_ui 2 + autodesk 1 通过。`av.lane-unavailable`（未带 `ace-vue` 的同版工具）仍未验证。

**验收状态**

- AC-01 过：`-r av` 可发现；V-01 真窗与逐次轨迹证实 AV 单源执行。
- AC-02 过：V-02 两份输入都从实际后端读回（42 / 73），包车道、进程内合并、关窗回收。
r2（2026-12-05，用户选择“修 auto-lang”）：auto-lang 同级工作树分支 `codex/plan-005-dev` 提交 `d4775f0685` 修复 `fn_d___age_ev_init`（见 §10 更正）；`auto-ui-tool.exe`（`--features ace-vue`）带该修复重建，sha256 `929318835b077c83c5d828ec03f2b92bda023dfe5e28e7eee895ac3d7b0d24c8`。重建后的回执（`reg-iced-fix.log`、`r2-plan005.log`、`lang-modtests.log`）：

| 测试模块 | 结果 | 测试秒 |
|---|---|---|
| `cargo test -p auto --features ace-candidate --test plan982_iced_ui_cli`（同版 `-r iced` 定向回归） | 4 执行 / 4 过 | 15.39 |
| `cargo test -p auto --test plan005_av_ui_cli`（新工具重跑） | 11 执行 / 11 过 | 9.96 |
| `cargo test -p ace-a2x-rust --test plan1103_age_module --test plan1074_event_module --test plan1193_a2r_topdown_png_and_touch --test plan1187_a2r_gfx_host --test plan1217_recursive_records --test plan1192_hidden_record_free` | 15 过 / 0 败 / 8 忽略 | ≤1.27/套件 |

`auto.exe` 未重建（`addefc28…`），其源码与依赖头未变；两套 CLI 测试用同一 `auto.exe` 与同一新工具。

**验收状态**

- AC-03 过：V-03/V-04 的双引擎隔离、子进程环境作用域与具名拒绝已证（独立复核确认）；同版 `-r iced` 定向回归在 auto-lang 修复后 4/4。
- AC-04 过：独立复核已执行；阻断项（iced 回执）经 r2 补跑闭合，4 项次要发现已在 r1 修复。
- AC-05 过：三仓已快进合入 master，计划归档（见下方 `landed`/`archived` 回执）。

**T-05 合入回执（2026-12-05）**

- `landed`：rebase 后各仓 master 与分支基线一致，`git merge --ff-only` 无拒绝——auto-lang master `bdfbb22863`（修复提交）、auto-ui master `1583ebf5`（`feat(tools): serve the av run_ui request as a checked AV session`）、auto-man master `836b74c`（实现 `600d632`、复核修复 `7a00305`、计划记录）。合入前在主检出删除了未跟踪的计划原稿（已备份到证据目录 `005-plan.original-untracked.md`），其内容为分支版本的祖先。仅本地合入，未推送。
- `canonical_verified`：交付合同即 `docs/specs/cli/structure-closure.md` §4（SD-01），随 `7a00305` 交付，合入后内容未变。
- `archived`：计划移至 `docs/plans/archived/005-cli-explicit-av-run.md`，`status: archived`；报告 `docs/reports/PLAN-005-explicit-av-run.md`。主检出里未跟踪的 `docs/design/`、`docs/roadmaps/` 属于别处在途工作，本计划未改动。
- `cleaned`（2026-12-05）：五个工作树（auto-man、auto-ui、auto-lang、auto-web、auto-down）的 HEAD 均已确认在各自 master 的祖先链上、树干净，逐个经 `wt-guard.ps1` 判为 clean 后用 `git worktree remove` 移除；三仓的 `codex/plan-005-dev` 分支已删除；空组目录 `D:/autostack/.wt/man-005` 已移除。暂存区 `D:/autostack/plan-artifacts/auto-man/plan-005/`（158 个文件，约 16.9 MB，仅日志与计划原稿备份）按“合入即删”政策整目录删除，并登记到 `plan-artifacts/.retention/policy.json`（`auto-man/PLAN-005`，`deleted-at-merge`，无持有项）。各轮命令与结果摘要保留在本节和上方的表格里；重放输入是仓内的 `crates/auto/tests/fixtures/plan005/` 与 `examples/ui/002-counter`。

**T-05 合入前刷新（2026-12-05，`prepared`）**：master 已前进，三仓在各自工作树 rebase 到当前 master 后无冲突、无文件重叠——auto-lang `36ffc3579e→f01821e0` +1（修复提交现为 `bdfbb22863`）、auto-ui `056751f1→26ae2453` +1（`1583ebf506`）、auto-man master 未动（`82f2fd4`）。rebase 使此前证据失效，在新基线上重建后重跑（日志 `land-*.log`）：`auto-ui-tool.exe`（`ace-vue`）sha256 `b4f2a46dc83465344bbd51e139c2b1379972cc9efa28c8d7e1e5a05f8946cebc`、`auto.exe` sha256 `a1a78bfcd448e666c236cbab20706cbf48baae948ef6b1898528184f04a0417b`。plan005 11/11（6.78s）；`plan982_iced_ui_cli` 4/4（10.96s）；auto-man-runtime 133/133（4 跳过）；AutoUI `run_vm::` 13/13；tool_process + legacy_build_semantics + resources_manifest 27/27（11 跳过）；plan816_cli_driver 7 + cmd_ui 2 + autodesk 1 通过。a2x-rust 模块测试在 rebase 前的修复提交上 15 过（rebase 未触及 `module.rs` 及其调用方）。未跑统一联合回归。

## 10. 待澄清事项

T-01 核对当前工具协议如何协商 AV 接收能力，并固定可复现的候选工具发现方式。这两项是开工后的接线核验。986、987 的默认切换与退役沿各自计划执行。

### 开工后记录的事实（2026-12-05）

- **依赖头与 `-r iced` 基线缺陷（阻塞 AC-03 的 iced 子项）**：`cargo test -p auto --features ace-candidate --test plan982_iced_ui_cli` 4 例全部在 `auto build --render iced` 的 rustc 阶段失败：`error[E0425]: cannot find function fn_d___age_ev_init`（定义处名为 `fn___age_ev_init`）。同级 auto-lang 先后落在 `c06d4351d3` 与 master 合并提交 `36ffc3579e`，两个头上都复现；**不含任何 PLAN-005 改动的基线对照对子**（OS-064 组预建 `auto.exe` 574c3bf + `auto-ui-tool.exe` 056751f1）在同一工程上执行 `auto build --render iced` 报同一错误。该缺陷属 auto-lang A2R 代码生成，不属本计划：同一合成 init 函数有两套命名规则：定义处 `experimental/ace/crates/a2x-rust/src/module.rs:404-409` 把 `init_def_id` 的 `d_` 前缀剥掉后发出 `fn___age_ev_init`，而函数体内的调用经 `lower.rs:824-826` 的 `rust_name_of` 直接用源名 `d___age_ev_init` 拼出 `fn_d___age_ev_init`（seed 同理）。2026-12-05 复核后 auto-lang master 又前进 4 个提交（至 `4046404019`），随后又前进至 `04cbce1801`，仍未修；因此“同版 `-r iced` 定向回归保持 A2R”当轮**只有反例等价证据**（带/不带本计划改动失败一致，`iced` 分派臂代码未改），没有通过性回执。
  - **r2 更正与闭合**：上面的定位有误——调用并非来自函数体/`rust_name_of`，而是 `module.rs` 的 init 链：入口 init 以剥掉 `d_` 的名字定义（`fn___age_ev_init`），globals plan 的 init 链却按原始 def id 列出它（`rust_fn_name("d___age_ev_init")` = `fn_d___age_ev_init`），“跳过入口自身”的比较因拼写不同而失效，于是发出了对未定义函数的调用。出错的 `app.a2rmod.rs` 由 `auto-ui-tool.exe`（auto-ui-runtime `ace_a2r_guest`）生成，不是 `auto.exe`——修复必须重建工具才生效。用户选择“修 auto-lang”；auto-lang 分支 `codex/plan-005-dev` 提交 `d4775f0685`（`module.rs`：入口的两种拼写都跳过），补跑 4/4，见 §9。该修复尚未合入 auto-lang master，随 T-05 一并处理。Cargo.lock 随依赖头漂移（新增 `ace-source-cte`、`rustls`、`ureq` 等），不属本计划，不入提交。
- **相对 `-d` 路径翻倍（既有缺陷，范围外）**：`auto run -d <相对目录>` 的请求输入源被拼成 `<dir>\<dir>\src\front\app.at`，旧 `auto.exe` 的 `-r vm` 同样复现（`input-source-missing`）。本计划验收用绝对 `-d`；该缺陷需另行立项，不在本计划修。
- **旧 VM 窗口的收口通道**：旧动态 UI 不支持 `AUTO_UI_SCRIPT`/evidence，`-r vm` 控制用 stdin `q` 收口；须等会话子进程就绪（`AutoUI MCP: listening`）再投递，否则工具具名拒绝 `operation has no interactive child process`。
- **同进程切换的可达性**：`ToolUiOps` 按引擎身份区分工具连接（身份不同即收尾旧连接另开会话），但公共 CLI 一次运行即一进程，vm→av→vm 的同进程切换没有端到端入口；该项只有实现、未做运行验证，V-03 的隔离证据来自跨进程的 vm / av / vm 交替与继承引擎覆盖。
- **同版未带 `ace-vue` 的工具（已手工核验，未进日常用例）**：同一源码（auto-ui `4c907f88`）不带 `ace-vue` 另建一套工具（sha256 `9c8f8ef5a29c2607d4c328667832b28fbb34fdfd37972d77ea958ff28d5262d7`），`auto run -r av` 退出码 1，诊断为 `the discovered auto-ui-tool lacks checked AV support (built without --features ace-vue) … av.lane-unavailable`，未开窗、无 ACE trace（1.19s）。日常用例未覆盖它——需要第二套构建产物。

