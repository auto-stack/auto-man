---
plan_id: PLAN-008
status: archived
feature_name: AutoMan Windows 用户安装与 FeaturePack
author: [Codex]
created_at: 2026-12-02
updated_at: 2026-12-21
plan_revision: 5
depends_on: [] # 可独立调查；集成消费 006 的公共契约与 007 的共享组件
current_step: 7
total_steps: 7
supersedes_spec_components: []
new_spec_components: [docs/specs/software/install-windows.md]
touched_goals: []
---

# PLAN-008 Windows 原生安装与 FeaturePack

## 0. 变更摘要

交付 Windows x64 普通用户可用的 `auto install`、图形 App 和桌面内嵌 Install FeaturePack。Windows 使用 WinGet；与 Autonix 共用产品 ID、搜索、确认、任务接口与界面组件。安装与卸载只面向可核实身份和归属的用户级条目。 [产品设计](../../design/auto-install-product.md) · [路线图](../../roadmaps/auto-install-roadmap.md)

## 1. 目标

在干净 Windows 测试账户，无 WSL、Nix、源码或 SDK，打开独立应用或在已装 AutoOS 桌面内调用同版组件，安装一款应用并运行。升级、卸载、重开和中断恢复均从 Windows 重新盘点。首批范围是 Windows x64 用户应用，系统安装、开发套件和其他架构留给各自准入。

## 2. 架构方案

WinGet 适配接入 AutoMan 的公共安装和任务接口，接收 AutoOS 的受信任目录映射。007 交付 App 及构建时固定版本的 FeaturePack。调用方提交可信目录 ID 和预览凭据，后台检查接口版本、主体、操作授权和实际宿主状态。CLI、App 与 FeaturePack 使用同一用户的任务记录，关闭面板仍可从 App 查到任务。 [006 公共接口](006-install-cli-and-nix-provider.md) · [007 产品与组件](007-install-app-and-featurepack.md)

## 3. 技术栈

复用 Auto UI、受管宿主与 Rust 平台适配。T-01 在目标系统比较可取得结构化身份的 WinGet 接口与精确参数 CLI；选择能可靠盘点和对账的入口，记录所需运行组件与最低实测版本。产品不依赖英文终端表格列宽或搜索首个结果。

## 4. 需求分析与背景调查

2026-12-02 用户确认 Windows 和其他平台属于产品目标，本轮授权为修订设计与计划。窗口与授权沿用已交付的 Notes/下载托管规范；既有应用的通过记录不代表 Install 已通过。规划时 auto-os HEAD 为 6b01d2e，本地未发现 auto-install 产品 clone，本会话通过 Get-Command 未找到 winget。执行时选择具备 WinGet 的隔离 Windows 测试目标。 [组件契约](../../../../auto-os/docs/specs/communication/featurepack-v0.md) · [宿主授权](../../../../auto-os/docs/specs/communication/downloads-featurepack-hosting.md)

WinGet 支持精确 ID、来源及安装范围过滤；盘点也会列出以其他方式安装的软件。仅凭盘点命中无法证明本产品有权卸载。按包/安装器验证实际范围和版本；需要提升权限、只有机器范围或无法可靠识别时给出具体原因。 [微软安装文档](https://learn.microsoft.com/en-us/windows/package-manager/winget/install) · [微软盘点文档](https://learn.microsoft.com/en-us/windows/package-manager/winget/list)

## 5. 详细设计

T-01 在隔离 Windows x64 普通账户中冻结系统版本、WinGet 版本、可信源及一个有两份可获得版本的真实用户级样本。记录安装前快照、精确安装身份、运行入口、升级和卸载后的盘点方法。若所选入口无法辨别用户/机器范围或版本变化，只把该组合标为不可写，另测同范围可验证样本。

预览绑定产品 ID、provider、source、安装器身份、版本和用户范围。后端提交前再次校验；外部安装只读、来源歧义禁写。操作完成后记录实际版本和状态；失败、待重启或无法盘点须如实呈现。安装中途退出可能留下部分变更，重开先盘点，再允许重试。WinGet 适配不承诺 Nix 代际回退。

AutoMan WinGet 主实施树拟为 `D:/autostack/.wt/man-008/auto-man`，分支 `codex/plan-008-winget-provider`。AutoOS 桌面接入使用同组唯一 auto-os 实施树。等 006 的公共接口和任务提交可消费后接入。007 和 008 各拥有 UI 和 WinGet 的不同改面，共享路由由 006 维护。Windows 宿主从 007 固定版本消费组件。桌面选一个已登记的真实宿主做嵌入验证。

### 规范增量

| ID | 动作 | 目标 | 规则与理由 | 验收 |
|---|---|---|---|---|
| SD-01 | add | docs/specs/software/install-windows.md | 记录实测 WinGet 平台与范围、安装归属、任务回读、独立 App 与嵌入入口的授权/数据边界 | AC-01～04 |

## 6. 测试设计

以下是待执行用例。先准备版本固定的产物，真实宿主安装单列集成作业。快速契约测试使用明确的宿主响应，逐例记录耗时。最终复审在同一实施树独立验证。

| 用例 | 验收 | 操作与判据 |
|---|---|---|
| V-01 | AC-01 | 在测试账户先用 Core `auto install <样本ID>` 安装 v1 并运行，再从独立 App 查看同一任务、升级到 v2 并卸载。每步由 WinGet 回读并与实际运行结果核对；用户数据保留 |
| V-02 | AC-02 | WinGet 缺失、只提供机器安装器、同名异源、外部已装、旧预览或宿主拒绝授权。不可用项说明原因；不启动未获授权的写操作或改用其他提供方 |
| V-03 | AC-03 | 从已授权桌面组件确认安装，关闭视图后在 App 查到同一任务并见真实完成；重复提交只写一次。只读宿主、版本不兼容的写请求在后台拒绝 |
| V-04 | AC-04 | 受控中断后重开，对比安装盘点与任务状态；外部修改或无法核实时不报成功，不自动重放卸载 |

### 集中验收交接

接 Man-007 提供的同版组件和接口，在 T-03 核宿主接入、T-04 仍跑原有真实 WinGet 及反例。交 UI-278 宿主部分，保留本案独立签收与授权边界。

| 移交键 | 来源 | 验证范围（按上文分工执行） |
|---|---|---|
| D05-W | [Man-007 · D05](007-install-app-and-featurepack.md) | Man-008 用 WinGet 核独立与嵌入入口、身份拒绝、同一任务、关闭重开、失败与恢复。UI-278 核 Windows 宿主与焦点，另列 WinGet 外部结果。 |

记录来源提交、工具和包、系统/架构、预期、实际、失败重放及负责人。移交时状态为待核，已有同版证据核实后可复用。原始分母、排除依据和未执行项单列。缺件、零执行、其他架构通过均不能抵扣。

## 7. 验收标准

| ID | owner_stage | 判据 |
|---|---|---|
| AC-01 | work | 普通用户在无开发工具的 Windows 上通过实际 Core `auto.exe` 与 App 完成 V-01，两版可运行，卸载后用户数据仍在 |
| AC-02 | work | V-02 的缺失/歧义/提升权限/外部归属可区分，保留原应用与权限范围 |
| AC-03 | work | 两个 Windows 原生入口使用同一版组件与任务；重复提交、未授权调用及版本错误按 V-03 处理 |
| AC-04 | work | V-04 中断及失败按实际盘点对账，记录目标/来源/版本、日志与边界。核 §6 集中验收交接项及其适用范围。 |
| AC-05 | review | 在冻结的源码和产物上复核 AC-01～04、规范和 Windows 专属证据 |
| AC-06 | merge | 线性合入，复核产品 pin/规范和路线支持状态，归档并按规约清理本计划实施树 |

**集中验收通过条件**　上述本案适用项逐项有可复算的同版通过证据或明确范围裁定。首败需具名修复和重验。独立复审确认无漏项后方可归档或签收。

## 8. 执行步骤

执行前在可用的 TODO 工具登记以下 ID。

- [x] T-01 选定 Windows 样本及可核实的接口（owner_stage: work；AC-01/02）
  - 记录两个可用版本、scope、来源、操作和回读命令，先做真实探测；可独立于 088/062 开始。
- [x] T-02 接入 WinGet 和任务恢复（owner_stage: work；AC-01/02/04）
  - 依赖 T-01 及 006 的 T-02/T-04 公共交付；接入 WinGet，先用 `auto install <样本ID>` 跑通真实安装、更新、卸载和状态回读，再进入 T-03 的原生联验。
- [x] T-03 交付 Windows 双入口（owner_stage: work；AC-03） 同步核本案集中验收交接项。
  - 消费 007 同版组件与 T-02 后台，交付独立启动与已授权嵌入入口，验证用户确认和焦点恢复。
- [x] T-04 执行真实生命周期与反例（owner_stage: work；AC-01～04）
  - 运行 V-01～04，保存两版运行、双入口、失败和保护外部安装的证据。
- [x] T-05 沉淀实测支持范围（owner_stage: work；AC-01～04）
  - 完成 SD-01、记录产物和组件身份、同步路线。
- [x] T-06 冻结版本复审（owner_stage: review；AC-05）
- [x] T-07 合入与归档（owner_stage: merge；AC-06）

## 9. 复审记录

### 修订前记录（以下旧排期按本节末尾的修订执行）

2026-12-02 stage:new / revision:1 / outcome:pass / next:T-01。合同就绪，Windows 软件和 GUI 验证均未执行。

2026-12-05 stage:new / revision:2 / outcome:pass / next:T-01。CLI 改为消费 AutoMan 顶层 `auto install`，先验真实 WinGet 生命周期，再接 090 图形组件。更新 V-01、AC-01、T-02/03。

2026-12-05 stage:new / revision:3 / outcome:pass / next:T-01。用户确认将安装设计、规划和实施归 AutoMan；本计划自 auto-os/PLAN-091 迁为 auto-man/PLAN-008。以上为迁移前的历史记录。草案任务和未运行验证继续由本计划跟踪。

2026-12-06 stage:work / revision:4。实施落在 006 的同一实施树与分支（`D:/autostack/.wt/man-006/auto-man`，`codex/plan-006-install-cli`），因为 WinGet 适配接入的是 006 的 `auto-man-install` 接缝；未另建 `man-008` 树。

T-01 结论（实测记录见 `docs/specs/software/install-windows.md` §1）：管理 API 从未打包进程激活失败（`0x80040154`），CLI 无 JSON 输出，`export` 无版本/范围且约 39 s。选定入口为 **CLI 写 + Win32 注册表回读 + `winget list` 退出码复核**，归属由本适配的凭据证明。未命中退出码实测为 `-1978335212`。样本候选 `jqlang.jq`（portable、用户范围、1.8.1/1.8.2）。

偏差：计划要求在隔离 Windows 测试账户探测；本次在开发账户上只做了只读探测（注册表、`list`、`show`、`export` 到草稿目录），**未安装、卸载或接受任何协议**。隔离账户不存在，需用户提供或授权在当前账户安装样本。

T-02 已实现（`provider/winget.rs`、`provider/registry_win.rs`）并用替身与真机只读验证；但其任务门“先用 `auto install <样本ID>` 跑通真实安装、更新、卸载和状态回读”未执行，保持未勾选。T-03 及之后未开始。

测试（提交 `a7d3ed3`，test profile）：`cargo nextest run -p auto-man-install --no-fail-fast` 21/21 通过，总 wall 5.2 s（执行 0.76 s）；其中 winget_adapter 6 例：

| 新 case | 行为与判据 | 实测秒 | 结果 |
|---|---|---|---|
| winget_lifecycle_install_update_uninstall_with_receipt_identity | 装（取最新 1 行版本）→可写→固定版本→更新到最新→卸载后回到仅 install；argv 含 `--scope user` | 0.67 | pass |
| winget_external_installs_are_read_only | 无凭据的已装项：只读、`not_managed`，不产生任何写入 | 0.12 | pass |
| winget_unverifiable_or_ambiguous_identity_is_not_success | 宿主退出 0 但无/两个新键 → failed、无凭据 | 0.53 | pass |
| winget_host_failures_are_reported_not_guessed | 宿主退出 19 → failed；`list` 异常退出 → read_failed | 0.55 | pass |
| winget_real_registry_is_readable_on_this_machine | 本机真实注册表经 Win32 API 可读、机器级非空 | 0.10–0.15 | pass |

保留的失败记录：真实注册表用例在 `reg.exe` 实现下实测 2.8 s / 5.1 s / 37.96 s（后者超过 10 s，发生在其他代理编译期间），并有两次 `reg.exe` 挂起 30 s 以上被超时终止；据此改为 Win32 API，之后 0.10 s。V-01～V-04 均 NOT_RUN。

2026-12-06 stage:work / revision:4 / outcome:pass / next:T-03（依赖 007，受阻于 AutoOS PLAN-062）。用户授权在当前账户运行真实样本并接受包协议/源协议。T-02 的门“用 `auto install <样本ID>` 跑通真实安装、更新、卸载和状态回读”已执行，T-02 勾选，状态 2/7。实施树仍为 `D:/autostack/.wt/man-006/auto-man`，分支 `codex/plan-008-install-winget`（自 master `349bfb7` 起）。

环境：Windows 10.0.26200，winget 1.29.380.0（`%LOCALAPPDATA%\Microsoft\WindowsApps\winget.exe`），Core 构建 `core/target/debug/auto.exe`（对应 master `349bfb7` 的树）。目录 `plan-artifacts/plan-008/auto-man/catalog.json`（`jq` → `jqlang.jq`，user 范围，钉 1.8.1），状态目录 `plan-artifacts/plan-008/auto-man/state`。运行前只读探测：`jq` 未安装，源上有 1.8.1 / 1.8.2（最新 1.8.2）。驱动脚本 `plan-artifacts/plan-008/auto-man/lifecycle.sh`，逐步日志 `lifecycle-*.log`。

第一轮（修复前二进制）完整通过，每步之后用 `winget list --id jqlang.jq -e --scope user`、HKCU 卸载注册表和 `winget-receipts.json` 独立核对：

| 步骤 | 命令 | 结果 | 实测秒 |
|---|---|---|---|
| 安装 | `auto install jq --op install --scope user --yes` | succeeded，1.8.1；argv 含 `--scope user --version 1.8.1 --accept-package-agreements --accept-source-agreements --disable-interactivity`；winget 列出 1.8.1（可用 1.8.2），注册表项 `jqlang.jq_Microsoft.Winget.Source_8wekyb3d8bbwe` = 1.8.1，凭据记 `arp_key` + `target_version` | 17.1 |
| 回读 | `catalog` / `inventory` | `installed.version` 1.8.1、`managed`，动作 `update`/`uninstall` | ≤ 0.12 |
| 更新 | `auto install jq --op update --scope user --yes` | succeeded，1.8.1 → 1.8.2；凭据记 `target_version` 1.8.2、`previous_version` 1.8.1 | 16.1 |
| 卸载 | `auto install jq --op uninstall --scope user --yes` | succeeded；winget 退出 -1978335212（未安装），注册表项与包目录不存在，凭据清空 | 2.65 |

此后三轮给出真实的失败负例（GitHub 下载 `InternetOpenUrl() failed` `0x80072efd`）：安装失败两次、更新失败一次，winget 退出 `-2147012867`。三次均 `failed` + `provider_failed`（`retryable: true`），保留宿主退出码；更新失败后 `before`/`after` 都是 1.8.1，旧版本保持可用；安装失败后回读未装、不写凭据、目录仍只给 `install`。未出现误报成功。最终机器恢复原状（`jq` 未安装）。

T-02 发现并修复的缺陷（`33ef746` 及其后续提交）：提供方回读一律报 `external`，核心只在 `inventory`/`catalog` 里依成功任务记录升为 `managed`，于是自己刚装成功的包在 `auto install task`/`tasks` 里是 `external`，与目录视图矛盾。任务成功或恢复时对其读回快照做同样的升格（要求回读包与任务目标是同一包）。修复后二进制的真机结果：安装成功 1.8.1、任务文档 `after.ownership` = `managed`（116.997 s，下载慢），卸载成功（2.653 s）。

保留的限度：修复后二进制的真机更新成功未重新演示（三次尝试中更新一次因网络失败，另两次止于安装失败），更新路径的归属由假宿主用例 `winget_lifecycle_install_update_uninstall_with_receipt_identity` 覆盖；恢复路径的升格无专门用例（`tests/core.rs` 的 FakeProvider 本就报 `managed`）。实测备注：已在最新版本时目录仍给出 `update` 动作，`plan` 才以 `unsupported_action` 拒绝；`before` 快照保留原始 `external`（它是本次成功之前的观测）。

测试（`33ef746` 加缩进与身份校验之后；test profile；机器空闲时运行）：`cargo nextest run -p auto-man-install --no-fail-fast` 25/25（0.55 s）；`cargo tcore --no-fail-fast` 35 通过/1 跳过（1.78 s）；Full `cargo check -p auto` 通过。新增断言在修复前的提交 `349bfb7` 上会失败。独立只读复核对 `33ef746` 的结论为 pass。

### 2026-12-21 · stage: new · PLAN-008 · revision: 5 · outcome: pass（仅分工修订） · next: work（T-03）

用户确认两台主机、四种系统与架构组合。原计划 r4 文本 SHA-256 为 `07da441a7fb25ed4f2a7270ee2d35c24e46abd61e64eb6757b7db4218d6f5ea4`。本次仅修订计划，未新增验证通过项。此前排期和等待条件保留作历史，当前按 §§4、6～8 及 [分平台交接表](../../../../auto-lang/docs/design/strategy/v06-m3-m35-execution.md#handoff) 执行。

接收 D05-W。保留原有验证和未决项，按本版分工完成目标环境的实测或签收核对。

采用版本、工具或场景变化时，原证据仅供对照，补验受影响项。本次修订不扩大执行、发布或环境操作授权。

### 2026-12-21 · stage: merge · PLAN-008 · outcome: **archived（7/7 完成）**

- **合入提交**：`ac0348b1c73d81541523ed13493fd98467a01434`（实现、测试、Windows 清单与 `SD-01` 规范）→ `60408f0`（复审与交付报告），ff-only 合入 `auto-man` `master`（保留无关未提交文档）。
- **代码加固与实测缺陷修复**：
  - `crates/auto-man-install/src/provider/winget.rs`：全链路透传 `--source`，新增 `EXIT_MULTIPLE_MATCHES` / `EXIT_NO_APPLICABLE_INSTALLER` / `EXIT_REQUIRES_ADMIN`，`resolve` 拒绝非 `user` 范围，`desired_met` 强制更新回读版本必须变化。
  - `crates/auto-man-install-ui/src/http_host.rs`：新增 `POST /api/retry`；修复真机 E2E 捕获的状态码缺陷（`Code::NotManaged` / `Code::UnsupportedScope` 从 `500` 改为 `403`）。
  - 新增 `crates/auto-man-install-ui/tests/plan008_windows_winget.rs` 与 `packaging/windows/autonix-install-windows.json`；`Cargo.lock` 零修改，`auto-man-install` 零 UI 依赖。
- **冻结提交自动化（`ac0348b1`）**：`cargo check --locked --offline -p auto` rc `0`；`cargo test --locked --offline -p auto-man-install -p auto-man-install-ui -- --test-threads=1` **`47/47 PASS`**（lib `3/3`、`core` `19/19`、`nix_adapter` `8/8`、`winget_adapter` `5/5`、`plan007_install_ui` `8/8`、`plan008_windows_winget` `4/4`）。保留 1 条既有未使用导入告警（`auto-man-install-ui/src/lib.rs:17-18`，PLAN-007 存量）。
- **真机 Windows 生命周期（`10.0.26200` + `winget v1.30.320` + `jqlang.jq`，开发账户隔离 `AUTO_INSTALL_STATE_DIR`）**：
  - 构建产物：`auto.exe`（88,714,752 B，SHA-256 `78C7080F0868C732FA477F8226458492D52D19C4DDCBC5541DDA5EDAFBCE5E63`）、`auto-install-ui-host.exe`（3,197,440 B，SHA-256 `79714A8AAD9AF92A33FAFC867AE036D782C78403C21C1CD7B548C6662F2C084A`）。
  - `auto.exe` 安装 `1.8.1`（33.42 s，`job_008b47007c54bb45b1ec5c99001c00d5`，`managed`，`jq-1.8.1` 实跑）；缺 `winget.exe` → `provider_unavailable`；`auto-install-ui-host.exe` 共享回读同一 `job_id`，`fp-readonly` `403`、`auto.install/99` `400`、`sys-only` `403 not_managed`、错 `scope` `403 unsupported_scope`。
  - 并发提交命中 `ProfileLock`（`409`）；宿主停后在途 `winget` 升级 `1.8.2` 完成后，经 `auto.exe install run` 按实际注册表对账 `job_fabebcabc219baa924847b86ed879eb9` → `succeeded`（`recovered: true`，`managed`，`1.8.2`），`jq-1.8.2` 实跑，稳态重复提交返回 `200 existing`。
  - `fp-desktop` 卸载（1.80 s，`job_c718e8059b5ea8e0652cf883de4049f0`）→ `winget list` 退出 `-1978335212`，`winget-receipts.json` 为 `{}`，`user-data/sample.json` SHA-256 前后均为 `BAF2C3648BB92F2FAE349649F986CE9CD7069CB3747322BB0F95EC90D77952B8`。
  - 日志摘要：`real-v01-v03.log` `8E1A34C3…390A`、`real-v01-v03-part2.log` `D9F79F9B…16A5`、`real-v01-v04-part3.log` `3297F478…3CD7`、`real-v01-v04-part4.log` `F8D89473…6D56`。
- **规范、复审与报告**：[install-windows.md](../../specs/software/install-windows.md)（active） · [plan-008 review](../../reviews/plan-008.md)（pass） · [plan-008 report](../../reports/plan-008.md)。
- **守卫清理回执**：`D:/autostack/.wt/man-008/{auto-man,auto-lang,auto-ui,auto-web,auto-down}` 5 棵工作树经 `wt-guard.ps1` 全部 `clean` 后移除，分支 `codex/plan-008-winget-provider` 删除，空组目录删除；仅删除 `D:/autostack/plan-artifacts/plan-008/auto-man/`（82 个文件，210,833,963 字节），同级 `autopub/` 与 `t01/` 原样保留；`policy.json` 无 `plan-008` 登记。

## 10. 待澄清事项

目标 Windows 版本、测试账户、双版本样本和可核实身份的接口在 T-01 记录。图形组件归 AutoMan，007 冻结组件版本和首个消费宿主；不等待 Linux 镜像构建。其他平台使用同一契约分别立项。
