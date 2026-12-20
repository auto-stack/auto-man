---
plan_id: PLAN-009
status: archived
feature_name: "M3 B07 · 公开运行入口与双窗口联调"
author: [Codex]
created_at: 2026-12-20
updated_at: 2026-12-21
plan_revision: 3
supersedes_spec_components: []
new_spec_components: []
touched_goals: []
affects: [auto-man/cli]
current_step: 6
total_steps: 6
---

# PLAN-009 · M3 B07 · 公开运行入口与双窗口联调

## 0. 变更摘要

**Spark 主办。** 统一核对 AV 工程命令与预编译 A2R 开发包与安装参数合同，给 D04 一个可以复用的四格样本。

## 1. 目标

一次公开调用能追到实际业务进程、窗口、消息处理者和退出回收，既能判断用错执行器，也能辨认未接入 RQ 的窗口。

## 2. 架构方案

AutoMan 维护公开参数与工具选择。AutoUI 维护独立窗口、RQ 客户端和宿主。AutoOS 消费包及菜单。以 Counter 作为单一输入，保持执行器和窗口模式两条轴独立。

## 3. 技术栈

Rust、auto CLI、auto-ui-tool、ui-desktop、独立 RQHost。Spark 使用 Linux ARM64 原生工具。开发包按实际架构、宿主及进程身份取证。

## 4. 需求分析与背景调查

[联合排期](../../../../auto-lang/docs/design/strategy/v06-m3-delivery-roadmap.md#wave-3) · [状态与执行顺序](../../../../auto-lang/docs/design/strategy/v06-m3-m35-execution.md) · [当前合同](../../specs/cli/linux-av-window.md)。规划时 auto-man 为 `664b9adc64`，语言仓为 `00145dec1b`，UI 为 `8d42e2d4df`，AutoOS 为 `cddc39e38b`。开工时重新核对实际采用提交、依赖锁与活动写入者。

[Man-005](005-cli-explicit-av-run.md) 已交显式 AV，[OS-099](../../../../auto-os/docs/plans/archive/099-m3-linux-launch-and-package-consumption.md) 已交包消费，[UI-277](../../../../auto-ui/docs/guides/spark-counter-matrix.md) 已验开发四格。三份结果采用不同入口和提交，须联合复验。

**前置和交接。** B02～05 已交。使用本机 AV 工程和固定 A2R 开发包，先交最小复现与包合同给 D04、C02、D05。B08 已独立归档。

**本案归档边界**　按用户 2026-12-21 的分工，Spark 在 Linux/ARM64 完成本案实现与实际验证。涉及 Aunix/ARM64 的应用验收由 Spark 的 OS-105 集中执行（KVM/QEMU），按清单和适用范围收件。Windows/x86-64 和 Aunix/x86-64 分别由 Win 端验收。四种结果按系统与架构分列。

本案在 §9 或正式报告中给出提交、工具与依赖锁、可复建输入、命令、逐项预期和实测、首败与剩余项。核 [分平台交接表](../../../../auto-lang/docs/design/strategy/v06-m3-m35-execution.md#handoff) 中的接收计划和键后，可独立复审、合入及归档，无需下游运行或回签。缺少本机必验证据、真实失败未处置或未通过复审仍阻断本案。下游失败阻断对应验收和签收，具名回交修复并按同版重测。

- **B07-W** → [UI-278 · W3a](../../../../auto-ui/docs/plans/278-m35-windows-ui-desktop-acceptance.md)。P-03 的 Windows 公开参数、默认执行器、独立窗与 RQ、双实例和非法组合拒绝。记录实际进程与宿主退出。
- **B07-A** → [OS-102 · W3b](../../../../auto-os/docs/plans/102-m35-aunix-wayland-acceptance.md)、[OS-106 · D04](../../../../auto-os/docs/plans/106-m3-first-integrated-image.md)、[OS-107 · C02](../../../../auto-os/docs/plans/107-m3-counter-installed-matrix.md)。P-02/P-03 的 x86-64 正路径。OS-102 先按 H3 最小包核 AV 工程与 A2R 安装包各两窗。OS-106 核包、菜单与发行记录，OS-107 在安装机复测 Counter 计数、双实例、断连和重开。

## 5. 详细设计

1. 在 `crates/auto/tests/plan005_av_ui_cli.rs` 旁补公开参数与错误分流。记录可执行路径、版本、项目、模式、请求 ID、退出状态和下游实际处理者。
2. 对照 `auto-os/host/desktop/src/ace_host.rs` 与 `private_rqhost.rs`，分别保留独立客户端、独立 RQHost 和桌面嵌入的差异。缺模块、坏清单、缺宿主不改走其他执行器。
3. 按 A → 断连 → B 重开，核端点归属、旧事件不重投、第二实例独立和退出后端点消失。共享代码缺陷交原仓单独修复。

### 规范增量

SD-01 · 沿用 `docs/specs/cli/linux-av-window.md`，本案验证既有合同，无新增公共行为。AC-02、03 的结果记入报告。若需要改变接口或扩大支持范围，先交责任仓复核并修订计划。

路线状态跟随实际证据更新，开发机、安装机及未执行项分列。历史归档保持原验收范围。

## 6. 测试设计

执行记录见 §9。按原配置记录主机、命令、退出码、实际分母、耗时、原始失败、重放、排除、产物摘要与回收。无样本、缺件或未触达业务保持待验。

先运行 `cargo test --locked --offline -p auto --test plan005_av_ui_cli`。在 Counter 工程分别执行 `auto run -r av` 与 `auto run -r av --av-window rq`。预编译路径从固定 ARM64 开发包启动真实 ELF 与 RQHost。按[安装入口](../../../../auto-os/docs/specs/release/linux-app-launch.md)核清单与架构拒绝。x86-64 的 ui-desktop --launch-installed 正例列在 B07-A。

- **V-01**　追溯 AV 会话和实际 A2R ELF 的 SHA、架构及装载路径，错架构包应在启动前拒绝。
- **V-02**　四条入口分别由键鼠触发计数，双实例分别达到 2 与 1。修改源重启只影响 AV，A2R 仍来自固定包。
- **V-03**　非法参数、缺模块、缺宿主、重复入口和断连要给出明确结果，关闭后进程树、映射、端点可回收。
- **V-04**　用错架构包、坏清单和缺宿主复核拒绝路径，按 P-02/P-03 写清真实执行器、参数、包布局与预期。

## 7. 验收标准

- AC-01 · work · V-01 核清来源、实际入口、依赖与原失败，具备可复建输入。
- AC-02 · work · V-02 四条本机开发路径均到达真实事件处理者，版本和计数一致。
- AC-03 · work · V-03、04 错误不静默回退，复连、清退和交接可追溯。
- AC-04 · review · 独立复核 Spark 实际生产与消费路径、差异、负控、SD-01 与移交的完整性。
- AC-05 · merge · 核本机冻结版本和影响集，合入后核报告、规范、交接清单、归档、材料与专树清理。

## 8. 执行步骤

获准后使用独立专树。专树必须位于仓组内，使 `crates/*` 的 `../../../auto-lang`、`auto-ui`、`auto-web`、`auto-down` 解析到同组依赖，因此取仓组相对的 `.wt/man-009/auto-man`（分支 `codex/man-009`）并在 `.wt/man-009/` 下以分离 HEAD 建同组 `auto-lang`、`auto-ui`、`auto-web`、`auto-down`、`auto-os` 依赖树；不建链接。（r2 修正：原写的 `~/.codex/worktrees/man-009/auto-man` 下这些路径依赖不存在。）主检出仅做计划簿记。材料登记到仓组 `plan-artifacts/plan-009/auto-man/<主机>/<轮次>/`，按机器和轮次隔离，原始日志不入库。禁止在树内建链接，清理前按仓规做归属与守卫检查。

- [x] T-01 · work · 核 §4 前置，复查 CLI 夹具和包记录。 V-01，AC-01。
- [x] T-02 · work · 接 T-01，核 AV 与安装参数，补 CLI 正反例。 V-02，AC-02。
- [x] T-03 · work · 接 T-02，联调 RQHost、双实例和断连。 V-02、03，AC-02、03。
- [x] T-04 · work · 接 T-03，复核本机矩阵和拒绝路径，交 P-02、P-03。V-04，AC-03。
- [x] T-05 · review · 接全部 work，独立核 §7，记录于 `docs/reviews/plan-009.md`。AC-04。
- [x] T-06 · merge · 接 T-05，在冻结提交验证并交 `docs/reports/plan-009.md`，更新排期引用，归档和守卫清理。AC-05。

## 9. 复审记录

### 修订前记录（以下旧排期按本节末尾的修订执行）

2026-12-20 · stage: new · r1 · outcome: pass · 仅完成规划。next: work，待执行授权。§1～8 以获准时本文件的 Git 版本为准。未开工，V-01～04 未执行。

### 2026-12-20 · stage: work · r2 · outcome: executing（Spark ARM64 · X11 · 锁屏会话）

**身份。** 专树 `.wt/man-009/auto-man`，分支 `codex/man-009`，基线 master `90e75da`，当前 `f93ecbc`。依赖树均分离在各主检出 HEAD：auto-lang `7ae8a0a42`、auto-ui `fc1a1622`、auto-web `10db13179`、auto-down `48cd962fb`、auto-os `050f4388`。工具链 `rustc 1.100.1`。预测试制备（显式阶段，均 `dev`）：`auto-ui-tool` 与 `emit-aunix-a2r-app`（`--features ace-vue,linux-x11`，90 s）、`os-desktop` 的 `ui-desktop`（61 s）、专树 `plan005_av_ui_cli` 目标（47 s）。`auto` SHA-256 `1d941864…`，`auto-ui-tool` `386bcfa0…`，A2R ELF `8de14e5f…`（AArch64，包 `arch aarch64`、`spark-arm64-dev-unsigned`，由样本 A 生成）。样本经 `scripts/stage_counter_iteration.py` 取自 `fc1a1622`：A=restored `02a29bf0…`，B `fd9f837e…`。材料在 `plan-artifacts/plan-009/auto-man/spark/r01/`（`matrix-av.json`、`matrix-a2r.json`、`ui-desktop/*.out`）。

**T-01 · V-01 · AC-01 · 已闭。**
- 依赖锁：auto-lang `32913f2c1` 起 auto-man 已提交的 `Cargo.lock` 落后于其依赖图，本案规定的 `cargo test --locked --offline` 在 master 上无法启动。提交 `a182be9` 仅补两个路径包（`ace-frontend-autoparser`、`ace-source-ast`）和一条 `rustix` 边，无第三方版本变化。auto-ui 的锁有同样的 10 行差额，只落在一次性依赖树，未入库（见 F-03）。
- 夹具：`process_alive` 仅实现 Windows `tasklist`，Linux 上两个窗口用例在最后一个断言 panic；注释的制备命令缺 `linux-x11`。`f93ecbc` 两处均修。
- 来源与入口：AV 两格经 `auto run -r av [--av-window rq]` → `auto-ui-tool`（`op=describe`、`op=run_ui`）→ `AUTO_UI_AV_WINDOW` 分流；RQ 在 Linux 只连接不拉起宿主。A2R 经 `emit-aunix-a2r-app launch-dev --package-target spark-arm64-dev`。`ui-desktop --launch-installed` 的 `REQUIRED_ARCH` 硬编码 `x86_64`，正路径只能在 Aunix x86-64 执行。
- 错架构在启动前拒绝：x86_64 包过 `launch-dev` → `unsupported arch \`x86_64\``（rc 1）；aarch64 包过 `ui-desktop` → `signature_status mismatch for Aunix`（rc 1，两种模式）；坏清单 → `elf_sha256 mismatch vs release identity`（rc 1，`spawned` 0 行）；包根下重复 ID → `duplicate packages for \`counter\``（rc 1）。例外见 F-02。

**T-03 · V-02、03 · AC-02、03 · 已闭（脚本事件）。** 事件为 `AUTO_UI_SCRIPT` 的进程内点击，不是键鼠。

| 入口 | 单实例 | 双实例 | 退出与回收 |
|---|---|---|---|
| AV independent | 0→1→2，rc 0，1.67 s | a=2、b=1，rc 0，1.52 s | 关窗即返回，无残留 |
| AV rq | 0→1→2，证据 1.2 s | a=2、b=1 | 宿主 SIGTERM 后客户端 64 ms `exit=HostLost`、rc 0，监听消失，无残留 |
| A2R independent | 窗口归属客户端 PID；离线 `--trace-script` 为 0,1,2,1,0,1,0 | 两启动器两客户端，两窗各归属自己的客户端 | 客户端 SIGTERM 后 151 ms 回收 |
| A2R rq | 采纳为 `…-app-1`，窗口归属宿主 PID | `…-app-1`、`…-app-2`，两窗归属同一宿主 | 宿主 SIGTERM 后 50 ms `HostLost`，监听消失，无残留 |

- 源改 B：AV independent 与 rq 均一次点击 0→2；A2R 仍用 A 的固定包。
- A → 断连 → B 重开：同名 well-known 上以新宿主重开，历史从 `Counter: 0` 起，旧事件不重投。
- 缺宿主：AV `--av-window rq` 与 A2R `--render-mode rq` 均 rc 1、约 5.5 s / 7.1 s、`rqhost 采纳失败`，无本地窗回退、无已派发点击、未创建宿主。
- 新用例（均 ≤10 s）：`p009_av_dual_independent_instances_count_independently` 1.485 s；`p009_av_window_independent_explicit_reaches_handler` 1.727 s；`p009_av_window_rq_reaches_handlers_and_exits_on_host_loss` 1.451 s；`p009_av_window_rq_without_host_is_named_refusal` 5.502 s。宿主为已制备工具的 `rqhost` 子命令，用例内不构建。

**本次会话测试。**

| 范围 | 结果 | 制备 | 执行 |
|---|---|---|---|
| `cargo test --locked --offline -p auto --test plan005_av_ui_cli`（专树 `f93ecbc`） | 19：18 过、1 败（既有 `p005_v03_vm_control_is_legacy_vm_not_av`，见 F-04） | 复用上文 47 s / 90 s | 41.4 s |
| 同上过滤 `p009` | 4 过 | — | 5.5 s |
| 基线 `90e75da`（改夹具前） | 15：12 过、3 败（2 个为 `tasklist` panic，1 个为 F-04） | — | 35.9 s |

未执行：`cargo t`、`cargo ti`（非本案受影响范围）。

**未闭，保留待验。**
- **P-01 · T-02 · V-02 键鼠触发 · Spark 部分已闭。** 前两轮因锁屏和外部窗口夺焦中止。第三轮解锁后完成，输入为 XTest 真实鼠标点击与按键，逐窗截图在 `plan-artifacts/plan-009/auto-man/spark/r01/live-real/`（索引 `live-index.json`）。

  | 入口 | 单实例：鼠标 `+`、`+`，键盘 `↑`、`↓`、`Home` | 双开（先 a 后 b，真实鼠标） | 真实关窗 |
  |---|---|---|---|
  | AV independent | 0、1、2、3、2、0 | a 0→1→2，b 0→1，回读 a 仍 2 | 489 ms 返回 `Completed` |
  | AV rq（窗归属宿主） | 0、1、2、3、2、0 | a 0→1→2；b 未得 | 174 ms 返回，宿主 rc 0，监听消失 |
  | A2R independent | 0、1、2、3、2、0 | a 0→1→2，b 0→1，回读 a 仍 2 | 349 ms 回收 |
  | A2R rq（窗归属宿主） | 0、1、2、3、2、0 | a 0→1→2，b 0→1 | 230 ms 回收，监听消失 |

  - **AV rq 的 b 实例真实鼠标未得**：两次重试中 b 窗标签区都被另一个应用的窗口压住，无法确认点击落在 Counter 上。该格双实例的 a=2、b=1 只有脚本事件证据（上表 T-03）。桌面非独占时不再重试。
  - 真实关窗走 `WM_DELETE_WINDOW`。AV rq 下真实关窗后宿主“末窗关闭”自行退出，与 F-01 的脚本关闭路径不同；F-01 只影响进程内退出请求。
  - **A2R 窗口布局不稳定**（观察，归 auto-ui/A2R 包）：同一包、同一入口，内容有时左对齐、有时居中。固定坐标因此点空过数轮，后改为逐帧从截图定位 `+` 再点击。AV 窗口未见此现象。
  - 源改 B 只影响 AV、A2R 仍用固定包：由脚本轮次证明，未再用真实输入重做。
- **P-02 · V-02 后两格**　`ui-desktop --launch-installed` 的正路径要求 x86-64 主机，交 OS-106（D04）、OS-107（C02）。输入：Aunix x86-64 Counter 包与独立发行记录（OS-100 H2 档 `share/autoos/packages/counter`、`releases/counter.release.json`）。
- **P-03 · T-04 · V-04**　Aunix 最小预装包四格与 Windows 公开参数回归由接收侧执行，Spark 只交上表的命令、预期和负控。

**观察。** 宿主退出后监听消失（连接被拒），但 socket 文件留在 `$XDG_RUNTIME_DIR/autoos-rq/`，由下一次同名启动按“陈旧”回收，不是退出即删。本案自己的 `man009-*`、`p009-*` 已清。AV 窗口在本机为 960×1360，`window: "fit"` 未收缩。

**发现，均不在本案修。**
- **F-01 · auto-ui · 违反 V-03“关闭后进程树可回收”**　`auto run -r av --av-window rq`：会话自身已关（evidence `closed:true`），客户端进程不退出，持续向宿主推 revision，56 s 内 CLI 不返回；独立窗同脚本 1.4 s 返回。只有宿主被 SIGTERM 才结束。重放：`AUTO_RQHOST_WELLKNOWN=<名>`，先 `auto-ui-tool rqhost --pipe <名>`，再 `auto run -r av --av-window rq` 配 `AUTO_UI_SCRIPT=3:click:0:2,5:click:0:2,7:close`。归属：UI-272 一线。
- **F-02 · auto-os · 违反 V-01“错架构包在启动前拒绝”**　aarch64 主机上 `ui-desktop --launch-installed counter` 对 x86_64 包报 `verified` 并 `spawned`，子进程在 binfmt 处失败，rc 255；`--verify-only` 也报 `verified`。校验的是包内 `arch` 等于硬编码的 `x86_64`，未比对主机。规范声明范围仅 x86_64，是否收窄由 OS 侧定。
- **F-03 · auto-ui**　`fc1a1622` 的 `Cargo.lock` 缺 `ace-frontend-autoparser`，`--locked` 构建失败。UI-286 已在同一差额上做本地修正。
- **F-04 · auto-man · 既有**　`p005_v03_vm_control_is_legacy_vm_not_av` 在 Linux 上等不到 `AutoUI MCP: listening`，20 s 超时。非新用例，不改其原样本。

**SD-01**　无新增公共行为，`docs/specs/cli/linux-av-window.md` 未改。该规范 §3 的“关窗 EOF 干净退出”来自 Aunix 实机，与 F-01 的脚本关闭路径不是同一入口，是否修订待 UI 侧结论。

**主线已前进。** 本轮期间各主检出前进到 auto-lang `0d6835774`、auto-ui `bc918b21`。上述证据绑定于钉住的依赖头，重新钉头或变基后受影响部分需重验。

**路径更正。** 上文证据文件实际位置：`matrix-av.json` 在 `spark/r01/live/`，`matrix-a2r.json` 在 `spark/r01/a2r/`，其余同前。

### 2026-12-20 · stage: review · r2 · outcome: phase pass（仅 Spark 已闭范围）

`review_scope: phase`，独立只读上下文两轮。`reviewed_commit` `f93ecbc`；修复 `38556b4`（R-01 宿主孤儿、R-02 陈旧 socket，已闭）经复审，`815483c`（R-06 前缀误删，收窄为精确匹配）只经实现会话的 p009 运行验证。专树当前 `815483c` 之后另有仅文档的复核提交。AC-01 已证；AC-02 部分（AV rq 第二实例真实鼠标、源改 B 的真实输入未得）；AC-03 的 V-03 基本已证、V-04 本机不可执行；SD-01 成立。完整记录见 [docs/reviews/plan-009.md](../../reviews/plan-009.md)。T-05 是最终复核，未勾选；计划保持 `executing`。

**下一步。** T-04 与 P-02、P-03 由接收侧执行。范围受限落地 Spark 部分需负责人授权；未经授权不合入、不归档。

### 2026-12-20 · stage: merge · r2 · outcome: 范围受限落地（负责人授权），计划仍 `executing`

- **prepared → landed**　分支变基到 master `2962261`，`git range-diff` 五个提交逐一 `=`；变基前后 `crates/` 与 `Cargo.lock` 无差异，差异只有 master 上的计划簿记。`git merge --ff-only` 后 master 为 `f86b8be`。
- **旧 → 新映射**　`a182be9`→`bd1a072`（锁对账）；`f93ecbc`→`ec860a6`（夹具与用例）；`38556b4`→`0f1d244`（R-01、R-02）；`815483c`→`a222328`（R-06）；`3af98ec`→`f86b8be`（阶段复核文档）。复核文档内的 `reviewed_commit` 等仍指旧号，按此映射读。
- **变基后复验**　`cargo test --locked --offline -p auto --test plan005_av_ui_cli -- --test-threads=1`：19 个里 18 过、1 败（既有 `p005_v03_vm_control_is_legacy_vm_not_av`），52.13 s；无残留进程与 `p009-*` 文件。
- **canonical_verified**　SD-01 无规范变更，`docs/specs/cli/linux-av-window.md` 未动；`docs/reviews/plan-009.md` 已在 master。
- **cleaned**（负责人指示）　专树组 `.wt/man-009/` 六棵树与分支 `codex/man-009` 已删（分支曾为 `f86b8be`，在 master 祖先链上）；材料域 `plan-artifacts/plan-009/auto-man` 已删并在留存登记表标为 cleaned；本案 socket 无残留。上文引用的截图、矩阵 JSON 与日志随之不在，可按本节命令从 Git 重建输入。
- **未做**　未归档；无最终报告。T-04 / P-02、P-03 待接收侧，T-05 最终复核与 T-06 归档未开始。`ui-desktop --launch-installed` 正路径需要一台 x86-64 Linux 桌面机（不限于 Aunix，与 Windows 无关）；Windows 只负责 V-04 的公开参数回归。

### 2026-12-21 · stage: new · PLAN-009 · revision: 3 · outcome: pass（仅分工修订） · next: work（T-04）

用户确认两台主机、四种系统与架构组合。原计划 r2 文本 SHA-256 为 `6d7bdc1d28f7cb25f13a6bf1e233c3e84c80bf435657412286c692f76ba6a11c`。本次仅修订计划，未新增验证通过项。此前排期和等待条件保留作历史，当前按 §§4、6～8 及 [分平台交接表](../../../../auto-lang/docs/design/strategy/v06-m3-m35-execution.md#handoff) 执行。

T-01～03 保留。既有合入与清理仅为阶段结果。T-04 核 P-01 的 AV/RQ 第二实例真实输入缺口、F-01 等发现和命令重建。T-05 须复核 R-06 及 18/19 中的 p005_v03_vm_control_is_legacy_vm_not_av 首败，核是否为独立基线问题并记录处置。不得据阶段记录直接归档。

采用版本、工具或场景变化时，原证据仅供对照，补验受影响项。本次修订不扩大执行、发布或环境操作授权。


### 2026-12-21 · stage: merge · PLAN-009 · outcome: **archived（Spark 6/6 完成）**

- **T-04**：在私有 `Xvfb :19`（隔离 `XDG_RUNTIME_DIR`）重跑 `p009` 4/4 passed（9.63s）；双实例 `av-rq` 补验（`p01-result.json` `106e3a2b…`）宿主采纳 `app-1`/`app-2`，A `0→1→2`、B `0→1`、`errors: []`，宿主停止后两客户端均 `HostLost`、`rc=0`、零 socket 残留。
- **T-05**：终审见 [docs/reviews/plan-009.md](../../reviews/plan-009.md)（`review_scope: final`，pass）；逐行核实 R-06（`a222328`）仅精确匹配 `{name}.sock`、`{name}-lock.lock`、`{name}-app-<digits>.sock`；F-04（`p005_v03_vm_control_is_legacy_vm_not_av` 20.039s 超 10s）定性为既有独立基线问题，原样本保留不改。
- **T-06**：报告见 [docs/reports/plan-009.md](../../reports/plan-009.md)；SD-01 零变更；`P-02`/`P-03` 分别交 `OS-102/106/107`（`B07-A`）与 `UI-278`（`B07-W`）；本案归档并清理 `man-009-close` 专树、`codex/man-009-close` 分支与 `plan-artifacts/plan-009`。

## 10. 待澄清事项

由 AutoMan 负责人确认当前 CLI 和工具配对。缺少同版包或真实宿主时先保留未验入口。
