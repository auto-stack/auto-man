---
plan_id: PLAN-006
status: archived
feature_name: AutoMan 应用安装 CLI、共享任务与 Nix 适配
author: [Codex]
created_at: 2026-12-02
updated_at: 2026-12-17
plan_revision: 7
depends_on: [] # auto-os/PLAN-088 是 Nix 写入验收的依赖；公共契约可先行
current_step: 9
total_steps: 9
supersedes_spec_components: [auto-os-distro/docs/specs/software-baseline.md, docs/specs/software/install-provider.md, docs/specs/software/nix-user-install.md]
new_spec_components: []
touched_goals: []
affects: [crates/auto, crates/auto-man-runtime, crates/auto-man-install, core, auto-os-distro/software, auto-os-distro/modules, auto-os-distro/flake.nix]
---

# PLAN-006：AutoMan 应用安装 CLI、共享任务与 Nix 适配

## 0. 变更摘要

交付[产品设计r7](../../design/auto-install-product.md)与[路线S1](../../roadmaps/auto-install-roadmap.md)的后台：消费[088](../../../../auto-os/docs/plans/archive/088-autonix-software-baseline.md)清单，以同一核心提供操作预览、Nix用户应用安装/更新/卸载、任务及实际状态回读。CLI先验证真实能力，[007](../007-install-app-and-featurepack.md)再接搜索和管理界面。应用安装作为 `auto install <app>` 交付，`auto env install <file>` 保留配置文件安装行为。

## 1. 目标

1. 普通用户在隔离测试账户内，从可信目录安装、更新、卸载一款未预装应用，命令真实可运行，系统预装软件不变。
2. 提供可被CLI/UI共同消费的目录、inventory、plan、submit、task接口及持久任务记录；成功须由Nix实际状态确认。
3. 计划过期、重复提交、并发、失败或宿主退出后可对账，不丢可用旧代际、不误删外部软件或用户数据。
4. 以Nix包交付后台及所需profile搜索路径，普通用户不需安装Auto/Rust SDK；实际图形入口归007。

非目标：GUI、Auto制品/签名索引、完整resolver、套件/项目环境、系统服务/驱动/root安装、任意脚本/任意源、账号/模型任务、自动GC、全机跨后台原子回滚。不开网络常驻API或新固定端口，任务库可由进程内宿主调用。

## 2. 架构方案

AutoMan 在 `crates/auto` 增加顶层应用安装路由，公共安装和任务逻辑接在无 UI 的管理层。Nix 用户适配通过同一接口进入，具体模块在 T-02 冻结。AutoOS 提供可信目录、宿主映射与桌面装配。CLI 和 007 宿主共享结构化接口及任务记录，自动化可读取版本化 JSON。S3 的签名制品适配后续注册到同一路由。

写入范围为普通用户的Autonix专用Nix profile（位于XDG用户状态目录，T-01冻结），不接管用户手工维护的默认profile，不改/run/current-system或sudo。可读回系统/默认profile以分类；外部项不自动纳管。同ID不同来源/范围不得按显示名错误合并。

profile代际是应用事实，选择记录与任务日志是产品意图/过程。启动或恢复时以真实Nix代际/包身份对账；记录损坏、Nix读取失败不能当作空profile或成功。调用Nix使用结构化argv，输入只收目录ID、计划ID和受支持范围，不执行用户搜索文本。

## 3. 技术栈

Rust平台库/CLI、标准Nix命令和生成的软件目录；用户profile范围，不依赖AutoUI运行。日常编译/测试用debug/dev显式准备；发行Nix包构建为单列显式产物作业。具体Nix版本、profile格式/更新机制在目标机有界验证，不能假定最新手册命令适用于实际版本。

## 4. 需求分析与背景调查

2026-12-02用户认可Launcher式Install，授权更新设计、路线和首批计划。本轮仅规划/修订，不创建实现树、执行安装、写VM或构建；后续启动work再冻结来源/资源。没有授权新代理、公开发布或迁移用户数据。

初稿历史基线（r7 现状见 §5.4）。已查源码包括 auto-os host/desktop/Cargo.toml已有Rust平台宿主与auto-tool-execution消费；AutoMan 拥有公共 CLI、安装接口、任务和 Nix 适配。AutoOS 提供目录与策略，发行仓负责目标装配。已读 AutoMan `2e2a0bb` 的 `crates/auto/src/cli_spec.rs`、`cmd_env.rs`、`crates/auto-man-runtime/src/automan.rs` 与 `crates/auto/Cargo.toml`。`EnvAction::Install` 走 `install_config`，用于复制 `am.at`。CLI 的 Core 构建采用 `--no-default-features --features core`。auto-ui=920cc555efb54e314ada33a5f450a701a233d6c3作为未来消费者输入，当前不改它。distro基线仍须执行前核定，088尚drafting，未交付清单/镜像。

已核对 AutoOS 的 docs/specs/shell/desktop-app-launch.md：产品入口归OS、app组合不等于安装状态。初稿时尚无 Nix 适配规范，当前已交 [provider](../../specs/software/install-provider.md) 和 [Nix 拟实施合同](../../specs/software/nix-user-install.md)，真机仍待验。[产品设计r7](../../design/auto-install-product.md)和088是目标合同，不冒充当前运行能力。

desktop-app-launch.md读取时SHA-256=c3a20adeebe80be86ae7a3c2b309318d19e56fa18988fdb028e062207085fc61。前端merged API可能同步内联，submit必须只入队并返回任务ID，Nix长作业由后台worker持有；不能把函数名async当成UI非阻塞的证据。

088的目录schema/固定样本及测试镜像就绪后才能进入写安装；T-01可先只读调查。不能因当前用户VM有SSH就直接用visus的真实profile跑卸载测试。下载/store/profile预算需核算，不自动删除原ISO/VM。

## 5. 详细设计

### 5.1 有界机制验证与输入合同

T-01最多比较两种标准Nix路径：profile条目操作与聚合声明用户环境。用实际版本证明查询、目标版本变更、失败后旧代际保留及路径可用，再冻结一种；不手写Nix store symlink/manifest。不能满足代际/回读要求则needs_replan，不用两步remove/add伪造原子更新。

新增接口合同至少覆盖：catalog/revision、inventory、plan(op,id,scope,expected-state)、submit(plan-id,idempotency-key)、task(job-id)。先产出计划（实际目标/来源/版本、范围、预期旧代际、可得空间信息），提交时持锁重查。stale计划返回state_changed并要求重新预览；不按旧名单删除新出现的软件。只读查询不隐式下载/编译。

目录支持、后台capability及实际Nix状态共同决定可用动作；supported目录项也不等于installed。Helix为真实未预装样本首候选，最终由T-01按088锁及目标冻结。更新路径需两份固定来源/输出身份；可以独立准备测试目录验证故障路径，但生产安装至少有真实Nixpkgs软件运行证据，不能全靠假nix。

公共接口按 target OS/arch、provider、精确包 ID、scope 和实际支持的动作分派。产品状态凭据对客户端不透明；Nix 代际只在 Nix 适配内解释。未知或缺失适配返回原因并禁写，不能回退到另一个管理器。公共库可在 Windows 无 Nix 的构建中加载。将版本化 schema 和测试样本先交给 [Windows 线](../008-install-windows-winget.md) 与 007，Linux 真安装门仍须 088。

### 5.2 任务与恢复

任务至少有queued/preparing/running/reconciling/succeeded/failed/interrupted，携带操作计划、实际Nix退出结果、前后代际和包身份。同用户同管理profile串行写，重复idempotency-key只产生一个逻辑任务；跨进程CLI与宿主均遵守锁。回读结束才宣告成功，失败不提前改选择记录为已安装。

若Nix已提交但产品日志尚未提交，重开用真实代际恢复结果；未提交则保持旧代际并记录可重试失败/中断。profile外部变更不得被过时状态覆盖；未知外部项只读呈现，不自动接管。重试重新规划，不盲目重复删除。卸载不删除项目/设置/数据、不执行GC。

后台库持有自身Nix子进程并有明确退出/收尾策略；UI关闭视图不取消任务由007宿主生命周期保证。宿主退出可中断，恢复并非承诺同一子进程永续。取消未交付则API/UI不宣称支持。

### 5.3 装配与执行入口

AutoMan 的主实施树为 `D:/autostack/.wt/man-006/auto-man`，分支 `codex/plan-006-install-cli`，基于 AutoMan 默认分支 master。涉及发行装配时在同组建立唯一的 auto-os-distro 实施树，分支 `codex/plan-006-install-distro`。Linux 构建使用固定源码输入和相应目标产物。

T-02 冻结 CLI 路由、管理层接口和 JSON 版本。Core 实际构建走 `core/Cargo.toml`，复用 `crates/auto/src`。按 AutoMan 的 Core 测试入口 `cargo tcore` 注册受影响测试。发行仓改动限于可信目录能力、普通用户profile的PATH/XDG集成及后台包，不重建大ISO作为本Plan必需门。用088隔离目标安装该包并验证新登录PATH；不固定visus目录，不全局接管其他管理器。

<a id="m3-d03"></a>

### 5.4 M3 W2 D03 · 单源目录与用户安装（r7）

承接 [W2 交接](../../../../auto-lang/docs/design/strategy/v06-m3-wave2.md#distribution) 与 [OS-088](../../../../auto-os/docs/plans/archive/088-autonix-software-baseline.md)。同波 [OS-099 B05](../../../../auto-os/docs/plans/archive/099-m3-linux-launch-and-package-consumption.md) 管 AV 窗口委托和预编译应用启动，B05 的应用包清单不能充作 Nix 软件目录。两者涉及 `crates/auto/src/cli_spec.rs` 或 `main.rs` 时串行交接。D02 管系统代际，D03 只改测试用户的专用 profile，两项用隔离目标。D05 接本计划的真实查询、任务和回读结果。

**T-01 先核实输入。** 起草基线 AutoMan `0ad7587`。OS-088 当前执行中，发行仓在途 `software/catalog.nix` 的 `renderCatalog` 与 `modules/software-baseline.nix` 导出 `/etc/autonix/software-catalog.json`，观察到 `schema_version=autonix.software-catalog/v1`、`entries`、`writable_install_supported=false` 和逐项 `installable_now=false`。Man 的 `crates/auto-man-install/src/service.rs` 默认读取同一路径，`catalog.rs::parse_catalog` 按 `contract.rs` 只认 `schema=auto-install-catalog/1` 及 `revision/items/mappings`。以上是在途源码对照，未取得 D01 正式目标机导出。先锁定真实 Live、target 文件与源码、锁、摘要；若 D01 已调整，按实际差异收窄适配并保留兼容验证。

**T-03 兼容设计。** 优先在 Man 的目录读取边界按明确版本识别并投影至既有模型。保留原 `auto-install-catalog/1` 和 Windows 原入口。用相同输入的内容摘要、平台与已核准映射版本建立可复算 revision，保留条目 ID、提供方、来源、范围和平台。只读目录的图像身份与用户实际安装状态分列。预装、仅 Live、外部或缺少能力的条目禁止写。未知版本、冲突或重复 ID、损坏和角色不符显式报错，不能用空目录或其他管理器掩盖问题。

**写入前置。** D01 的只读目录不自行授予写权限。T-01 由发行仓和 Man 依本计划已有 SD-02 范围，从同源目录核定可独立安装的非预装用户项及真实 provider 映射、两个版本和输出身份。若仍无可写样本，由 D03 在发行仓接收 D01 后提供明确版本的用户范围映射与实际输出，不能从空 store_path 推断可写能力，单独验证生效条件，禁止把只读条目的布尔值硬改成真。缺少可用项时只做只读与拒绝路径，真实安装验收保持待定；Helix 仍为首选，替换需记录同等条件。预览后若目录或 profile 改变，应重新计划。SD-01 与 SD-03 将在现有文档上追加已验证事实，保留 T-02、T-04 成果。

### 规范增量

| ID | action | target | 规则增量 | AC |
|---|---|---|---|---|
| SD-01 | modify | docs/specs/software/nix-user-install.md | 单核心API/CLI、用户范围、实际状态/代际、并发/幂等/恢复及数据保留 | AC-01～07 |
| SD-03 | modify | docs/specs/software/install-provider.md | `auto install <app>` 与 `auto env install <file>` 路由兼容、跨平台查询、身份/能力、显式预览、任务及宿主状态凭据；Nix/WinGet 分别解释回读证据 | AC-01/07 |
| SD-02 | modify | auto-os-distro/docs/specs/software-baseline.md（088交付后） | 目录与真实可用动作/安装事实区分，专用profile发现与后台包集成 | AC-01/02/07 |

touched_goals为空因未改目标定义；canonical只在实现通过后落地，不写legacy ledger/索引。

## 6. 测试设计

r7 新增检查均未执行，已完成的阶段验证见 §9。工具/软件闭包先显式dev/debug准备，日常case不隐式编译或下载；新增case及可执行wrapper完整<=10s并逐例计时。真实网络获取/发行包构建/人工验证作为单列作业，不伪装为快速单测。统一门前检查全机占用，复用未变证据，不跑无关语言/UI全局门。

日常真Nix用例先核预备输出/闭包身份，运行采用禁止下载/本地构建的受控Nix配置；缺准备直接preparation_failure，不回退ensure-built。生产安装允许的下载/构建仅作为显式安装作业单独验证，不能让测试缓存未命中时偷偷编译。

| ID | AC | 区分性输入/入口与oracle |
|---|---|---|
| V-01 | AC-01/02 | 实际清单+普通账户；未知ID/错误schema/不支持scope先拒绝，合法预览无写入，查询失败不显示空列表 |
| V-02 | AC-02/07 | 真 Nix 安装并运行 T-01 冻结的非预装样本（首选 Helix），以两个固定输出验更新和卸载；profile代际与版本回读一致，新登录能找到；系统Neovim和旁观profile hash保持 |
| V-03 | AC-03 | 系统预装/外部项申请删除拒绝；同名不同scope不会删错；普通用户不sudo，不执行查询字符串 |
| V-04 | AC-04 | CLI/库并发同profile、重复请求、提交前外部改代际；单逻辑任务或state_changed，旁观条目保留 |
| V-05 | AC-05 | 故障分别落在准备、Nix提交前、提交后/任务日志前；重开实际profile可用，状态从真代际对账，不乐观成功 |
| V-06 | AC-06 | 卸载保留合成项目/设置；目标缺失/损坏、恢复未知状态给错误；不自动GC |
| V-07 | AC-07/08 | 运行 Core `auto install <样本ID>`，核对预览/确认后的任务与结构接口一致；单独测试 `auto env install <file>` 保留配置语义，未知 ID 不调用 provider；无 GUI/SDK 的目标机验证已准备产物 |

**V-01 补充（T-01、T-03，AC-01/02/03/07）。** 用 D01 实际导出复现未适配行为并验证投影，再分别验证旧格式、错误版本、Live/target 混用、同名不同来源、预装不可删、无可写映射及过期 revision。核未触发写入和未隐式下载。新增样本使用合成测试数据与真实文件摘要，原始导出留材料区。AutoMan 专树运行 `cargo test --locked -p auto-man-install --test core --test nix_adapter` 和 `cargo tcore`，核对 `plan006_install_cli` 的实际终态。平台替身仅验证适配逻辑。V-02～07 仍需在 D01 独立安装目标与普通测试账户实跑，记录两版真实程序、profile、系统及旁观账户的前后状态。关窗不等于取消，宿主中断后按真实状态恢复。

T-01将上述新接口映射到真实测试名和命令，准备后才运行，不把表当已存在脚本。真实Nixpkgs软件门与受控故障目录分别记录。review同一实现树，独立上下文优先但不自动另起代理；当前无指定模型或split角色。

## 7. 验收标准

| ID | owner_stage | 可观察结果 |
|---|---|---|
| AC-01 | work | 消费088同源schema，目录/实际状态/能力分离，未知输入拒绝，无假安装结果 |
| AC-02 | work | 普通用户真实Nix安装/更新/卸载样本，版本/代际/PATH可回读，无源码/SDK使用后台包 |
| AC-03 | work | 只写Autonix用户profile；系统、旁观profile、外部项不被误改；argv调用无任意shell执行 |
| AC-04 | work | 同profile串行、幂等重复、stale计划及同名异来源负例通过 |
| AC-05 | work | 提交前/后故障与宿主中断后重开对账正确，旧可用环境保留，不提前成功 |
| AC-06 | work | 卸载保留用户数据且不GC，读失败/损坏/缺准备不当成功 |
| AC-07 | work | 无 Nix 的 Windows 进程可消费同一版本化查询/计划契约，未知 provider 返回不可写，Nix profile 只在 Nix 适配内出现； Core `auto install` 与 UI 共用结构化接口及任务；`auto env install` 兼容，预编译 `auto` 和 profile 发现实际交付 |
| AC-08 | work | Spec/运行证据及新增case时长齐全，准备/显式构建分列，CLI真实门通过 |
| AC-09 | review | 冻结源码/依赖/输入复核全部work AC，独立审查代际/状态/故障oracle，不用fake nix代替真安装 |
| AC-10 | merge | 各仓线性合入/核canonical及交付身份，主Plan归档入Git后安全清理；UI/S2/S3仍未交付 |

## 8. 执行步骤

有原生TODO工具时登记这些ID，否则用本节。已完成 9/9。

- [x] T-01 核依赖并验证Nix代际机制（owner_stage: work；AC-01/02/05）
  - 按 §5.4 和 V-01 核对两种目录及映射，只读核088/版本/布局，冻结schema/路径/样本/资源及恢复oracle。
- [x] T-02 交付 auto 应用路由与接口（owner_stage: work；与T-01并行；AC-01/03/07）
  - 在 `crates/auto` 接顶层路由，冻结跨平台 catalog/inventory/plan/submit/task、能力、错误与状态凭据；对 Core 在无 Nix 的目标验证路由及兼容，并向 007/008 交接版本化契约。
- [x] T-03 实现用户适配和事务对账（owner_stage: work；依赖T-01/02及088；AC-02/03/05/06）
  - 按 §5.4 验证版本投影、只读限制和受管样本，核结构化Nix调用、实际代际读取、用户数据保留、提交失败恢复。
- [x] T-04 实现任务与跨进程幂等锁（owner_stage: work；依赖 T-02；AC-04/05）
  - 交付公共持久任务与幂等接口供 008 复用，按提供方回读处理过期预览和中断。
- [x] T-05 交付带 Nix 适配的 Core auto（owner_stage: work；依赖 T-03/04；AC-07）
  - 以 `auto` 为唯一 CLI 交付物，发布 Core 命令、版本化输出和 distro 可信目录/profile 路径集成，使用隔离测试用户。
- [x] T-06 完成真安装及负例门（owner_stage: work；依赖T-05；AC-01～08）
  - V-01～07实际命令/样本、故障前后对照、逐例时长；固定可交给007的接口/产物。
- [x] T-07 沉淀规范和消费者交接（owner_stage: work；依赖T-06；AC-08）
  - SD-01/02/03、源码/包/接口身份、已测和未测边界，不把后台完成算UI完成。
- [x] T-08 最终复审（owner_stage: review；依赖T-07；AC-09）
  - 同树核实现/真Nix故障恢复及Spec，记录真实上下文。
- [x] T-09 合入归档清理（owner_stage: merge；依赖T-08；AC-10）
  - 主Plan入archive后guard与已登记scope清理，不删用户应用或数据。

## 9. 复审记录


2026-12-02 stage:new / revision:1 / outcome:pass（可进入T-01有界调查，正式实现依赖088交付）/ next:T-01。用户本轮只授权规划；status=drafting0/9，验证均NOT_RUN，无实施树/软件安装。主改面OS宿主适配，AutoMan通用制品核心仍在S3；不新开产品app仓或手改apps子模块。

文档门pass：本批5文件32本地链接及设计锚点、三Plan各9任务/10 AC/编号唯一/状态正确，完整0.1570874s；格式检查通过。new阶段只有文档/源码只读检查，没有运行上述生产/测试入口。

2026-12-02 stage:new / revision:2 / outcome:pass / next:T-01 与 T-02 可并行。用户确认跨平台范围；公共契约与 Nix 实现分开验收，T-02 可在公共接口调查后独立交接，088 仅阻挡 Nix 真安装。更新 SD-03、AC-07、T-02/07。

2026-12-05 stage:new / revision:3 / outcome:pass / next:T-01/T-02。用户确定 CLI 融入 AutoMan `auto install`。修订 SD-03、V-07、AC-07 及 T-02/04/05。共用路由与任务可先交接，088 仍约束 Nix 实装。

2026-12-05 stage:new / revision:4 / outcome:pass / next:T-01/T-02。用户确认将安装设计、规划和实施归 AutoMan；本计划自 auto-os/PLAN-089 迁为 auto-man/PLAN-006。以上为迁移前的历史记录。草案任务和未运行验证继续由本计划跟踪。

2026-12-06 stage:work / revision:5 / 实施树 `D:/autostack/.wt/man-006/auto-man`，分支 `codex/plan-006-install-cli`，基线 master `2078b81`，当前提交 `72b1c82`；同组依赖为 auto-lang `8220657f`、auto-ui `90370d19`、auto-web `5d97406`、auto-down `5b2dd60` 的 detached 检出。用户授权按顺序执行 006/007/008。

已交付：`crates/auto-man-install`（无 UI 依赖）提供 `auto.install/1` 契约、目录解析、预览/提交/任务、持久任务库与 profile 锁；`crates/auto` 新增 `auto install`（`<app>`、catalog/inventory/plan/submit/task/tasks/run），`auto env install` 不变。规范 SD-03 `docs/specs/software/install-provider.md`、SD-01 `docs/specs/software/nix-user-install.md`（proposed）已写。接口交接给 007/008：见 install-provider §2～§7。

T-01 结论：AutoOS PLAN-088 仍为 drafting 0/9，目录 schema 与测试镜像未交付；本机无 `nix`。**Nix 代际机制未做有界验证**，T-01 保持未完成；T-03 的 Nix 适配代码已写（结构化 argv、确切 store 路径卸载、代际凭据），仅经脚本化 `fake-host` 验证，未对标真实 Nix 版本。T-05/T-06 的真安装门与 T-07 的 SD-02 受阻于 088。

跨计划发现：master 自 PLAN-1214（`dc6edc4`）起 `cmd_ape` 未门控且 Core 清单缺 `auto-ape`，Core 构建（`cargo tcore`）本已断裂。本计划按 `ui-extra` 的既有做法把 `auto ape` 收到 `ape` feature（Full 默认开启，Core 具名失败）以恢复 Core 构建；需 PLAN-1214 的 owner 知悉。

本节测试均在提交 `72b1c82` 的源上执行（debug/test profile；`fake-host` 与 auto-lang 的 `te-child` 在测试前显式 `cargo build` 预备，测试内无编译）：

| 范围 / 实际命令 | 结果 | 预备 | 等待占用 | 执行 | 总 wall |
|---|---|---|---|---|---|
| `cargo nextest run -p auto-man-install --no-fail-fast`（core 11 + nix_adapter 5，根工作区） | 16/16 通过 | 隐含于上次构建，未单列 | 0 | 0.43 | 2.5 |
| `cargo tcore --no-fail-fast`（Core 工作区：auto bin 单测 6、plan816_cli_driver 6、plan006_install_cli 5、core 11、nix_adapter 5；1 个既有跳过） | 33 通过 / 1 跳过 / 0 失败 | `te-child` 1 s、`fake-host` 2 s（更早一次 Core 构建 58 s 未单列拆分） | 41 s（本次；此前多轮各 0～501 s） | 1.8 | 4.2 |

新增 case（每例含 setup/子进程/清理，均为 test profile）：

| 新 case | 行为与判据 | 实测秒 | 结果 |
|---|---|---|---|
| core::v01_catalog_state_and_capabilities_are_separate | 目录支持≠已安装；系统项只读；无适配/无映射/不支持各有原因；中文关键词搜索 | 0.022 | pass |
| core::v01_unknown_and_invalid_input_is_rejected_before_any_provider_call | 未知 ID、坏 schema、重复 ID、错误 scope 在调用 provider 前拒绝 | 0.073 | pass |
| core::v01_failed_read_is_an_error_not_an_empty_list | 读失败返回错误，不显示空列表，不写预览 | 0.061 | pass |
| core::v07_plan_submit_task_roundtrip_and_idempotency | 预览→提交→回读成功；同 key 同任务；同 key 异预览冲突；状态凭据不透明 | 0.061 | pass |
| core::v04_stale_plan_is_state_changed_and_writes_nothing | 提交前外部改变→state_changed，零执行；外部项不可卸载 | 0.097 | pass |
| core::v04_expired_preview_is_refused | 过期预览→plan_expired | 0.072 | pass |
| core::v04_profile_lock_serializes_writers_across_threads | 持锁者存在时等待超时→profile_busy；两写者同 key 只建一个任务 | 0.225 | pass |
| core::v05_provider_failure_is_not_reported_as_success | 退出 3→failed；退出 0 但回读不符→failed；重试走新预览 | 0.252 | pass |
| core::v05_interrupted_work_is_settled_from_actual_state | 已提交→succeeded(recovered)；未提交→interrupted(retryable)；不重放 | 0.212 | pass |
| core::v06_damaged_records_are_never_read_as_empty | 损坏/异 schema 的 tasks.json→corrupt_state 且原文件保留 | 0.076 | pass |
| core::v03_uninstall_keeps_unrelated_entries_and_never_elevates | 卸载不动无关条目、不提权 | 0.231 | pass |
| nix_adapter::nix_lifecycle_install_update_uninstall_through_structured_argv | 结构化 argv 形状；按确切转义 store 路径卸载；版本回读 1.0.0→2.0.0→移除 | 0.426 | pass |
| nix_adapter::nix_system_and_same_name_other_scope_are_not_writable | 系统项卸载/安装→not_managed，profile 未被创建 | 0.053 | pass |
| nix_adapter::nix_unreadable_listing_is_a_read_failure_not_an_empty_profile | 输出不可解析→read_failed；恢复后同一请求可预览 | 0.258 | pass |
| nix_adapter::nix_failed_write_keeps_the_previous_state_and_reports_the_exit（后并入 `core::v05_provider_failure_is_not_reported_as_success`） | 宿主退出 3→failed，保留退出结果，无 profile | 0.134 | pass |
| nix_adapter::nix_committed_write_is_recovered_from_actual_state | 宿主已改而进程异常→failed；下一 worker 从实际状态结清为 succeeded(recovered) | 0.230 | pass |
| nix_adapter::nix_unavailable_binary_disables_writes_with_a_reason | 无 nix 二进制→provider_unavailable，全部禁写 | 0.113 | pass |
| auto::cmd_install::tests（2） | 路由解析；op/scope 闭集 | 0.173 / 0.241 | pass |
| plan006_install_cli::v07_core_auto_install_reports_versioned_documents | 真实 `auto`：版本化文档、unknown_id/unsupported_scope/not_managed、用法错误退出 2 | 0.198 | pass |
| plan006_install_cli::v07_unknown_id_and_unreadable_host_never_write | 未知 ID 不触达宿主；profile 存在后读失败→read_failed | 0.544 | pass |
| plan006_install_cli::v07_lifecycle_through_the_real_binary | 真实进程装/更新（同 key 一次）/`run`/文本摘要/`auto install <app>` 卸载 | 0.802 | pass |
| plan006_install_cli::v04_two_processes_one_key_one_task | 两个真实进程同 key：一个 created、一个 existing，仅一任务 | 0.424 | pass |
| plan006_install_cli::v07_env_install_keeps_the_configuration_file_route | `auto env install <缺失文件>` 仍走配置安装；帮助列出子命令 | 0.188 | pass |

未执行：V-02（真 Nix 安装/运行/代际/PATH）、V-05 的真实宿主退出故障注入、V-06 的合成项目/设置保留、V-07 的“无 SDK 目标机预编译产物”均 NOT_RUN。Full 形态的 `cargo check -p auto` 结果见下一条记录。

2026-12-06 stage:work / revision:6。Full 形态 `cargo check -p auto` 通过（2 m 30 s，确认 `ape` 门控未破坏默认构建）。008 的 WinGet 适配接入本计划的 provider 接缝（提交 `a7d3ed3`），并据此修订本计划：目录视图改为适配可批量回读（`catalog_state`），映射增加可选 `version`，宿主读取加 30 s 超时（实测 `reg.exe` 会卡住）。`cargo nextest run -p auto-man-install` 在 `a7d3ed3` 上 21/21 通过（总 wall 5.2 s），新增 winget_adapter 5 例见 PLAN-008 §9。Core 统一门 `cargo tcore` 最近一次完整通过在 `72b1c82`（33 通过/1 跳过）；`a7d3ed3` 之后的重跑因机器被其他计划的长任务占用而未执行：多轮有界等待（555 s、577 s、587 s、585 s、574 s、583 s、588 s，每 20 s 复查一次，合计约 68 分钟）结束时 auto-lang PLAN-1251 的 `cargo nextest run --archive-file …` 作业（08:00 起）仍在运行，按测试纪律不抢跑、不停止他方进程。属**待补的门**，不以 crate 级结果代替。
2026-12-06 stage:work / revision:6 补记。机器空闲后（另两轮等待 40 分钟、150 分钟结束，复查时外部编译/测试进程为 0）在 `a538dea` 上执行 `cargo tcore --no-fail-fast`：exit 0，33 通过/1 跳过，编译 10.6 s、执行 2.23 s，日志 `plan-artifacts/plan-006/auto-man/tcore-run-122130.log`。该门已在含 WinGet 适配的最新提交上关闭；此前“待补的门”条目作废。T-08 复审与 T-09 合入仍未做。
2026-12-06 stage:work / revision:6 自审与修复。T-08 之前做了一次只读复审（相对 `2078b81` 的全部改动），确认并修复以下缺陷，均为本计划交付面内的实现问题：

| # | 位置 | 缺陷 | 修复 |
|---|---|---|---|
| 1 | `process.rs` `run_capture` | 宿主退出后读管道的 `join` 无上限；安装器派生子进程握着写端时 20 分钟写入上限不起作用，可无限挂起 | 退出后最多再排空 2 s（`DRAIN_GRACE`），单流读入上限 64 MiB；被弃的读线程随管道关闭结束 |
| 2 | `provider/nix.rs` `elements` | 只解析 4 KB 尾巴，profile 约装到 15–25 个包后所有读取 `read_failed` | 读完整输出，尾巴只进错误详情 |
| 3 | `provider/registry_win.rs` | 枚举出错时 `continue` 而索引不前进，可能死循环 | 非 `ERROR_SUCCESS` 即结束枚举 |
| 4 | `provider/winget.rs` `observe_with` | 凭据键以 `trim_start_matches` 处理，损坏的凭据文件会 panic | 与守卫同一 `strip_prefix`，不可解则 `corrupt_state` |
| 5 | `service.rs` `submit` | 幂等键绑定一次性 `plan_id`：同操作重新预览后带同键提交得 `idempotency_conflict`，与帮助文本相悖 | 比较操作（op + id）；同操作返回原任务，异操作仍冲突 |
| 6 | `service.rs` `submit` | 命中已有任务时在 drive 之前返回，带 drive 的提交不推进排队任务 | 已有任务同样进入 drive |
| 7 | `service.rs` `submit` | 任务已入库但抢锁超时 → CLI 退出 1 且丢失任务 id（`settle_created`） | worker 忙时返回收据与 `queued`；其他 drive 错误照常上报 |
| 8 | `cmd_install.rs` `run` | 退出码看全部任务，任何历史失败使其永远退出 1（`run_failed`） | 只看本次等待执行的任务 |
| 9 | `cmd_install.rs` `run_app` | `read_to_string` 等到 EOF，输入 `y` 回车无反应 | `read_line` |
| 10 | `store.rs` `slot` | 每次加锁泄漏一个分配（`tasks` 轮询每次都加锁） | 每路径泄漏一次（`slot_ref`） |
| 11 | `tests/nix_adapter.rs` | 两个故障注入测试改进程级环境而无互斥 | 加 `ENV` 互斥 |

未改、留待契约负责人判断：`auto install` 的用法错误仍输出 `Code` 枚举之外的 `invalid_argument`（枚举无对应码）；`winget_real_registry_is_readable_on_this_machine` 依赖本机有机器级已装项。复审确认无问题的面：全部宿主调用为结构化 argv、无 shell；写入必经 plan → submit → 已存任务；Nix 卸载只删预览时记录的确切转义 store 路径；`tasks.json` 临时文件 + `sync_all` + rename；状态令牌为摘要；`--yes` 真实拦截；`ape` 门控不改变 Full 默认构建。

测试（修复后，test profile；日志 `plan-artifacts/plan-006/auto-man/tcore-run-140652.log`）：`cargo nextest run -p auto-man-install --no-fail-fast` 24/24 通过（总 wall 0.60 s）；`cargo tcore --no-fail-fast` exit 0，34 通过/1 跳过（执行 1.82 s）；Full `cargo check -p auto` 通过（54.6 s）。

| 新 case | 行为与判据 | 实测秒 | 结果 |
|---|---|---|---|
| core::v08_same_key_across_fresh_previews_names_the_first_task | 新预览同键→Existing、同任务并被推进；仅一个任务；异操作同键→idempotency_conflict 且未卸载 | 0.04 | pass |
| core::v08_a_busy_worker_leaves_the_stored_task_waiting | 持锁时 `drive`→profile_busy，任务仍 queued；释放后下一 worker 执行成功 | 0.05 | pass |
| service::settle_tests::a_busy_worker_leaves_the_submission_stored_and_queued | worker 忙→Created + queued；store 损坏不报成 queued | <0.01 | pass |
| auto::cmd_install::tests::run_exit_code_judges_only_what_waited_for_this_run | 历史失败不算；本次等待且失败才算；无先前列表时全算 | 0.12 | pass |

保留的失败记录：`v08_submission_survives_a_busy_worker`（用外部线程抢锁来构造“提交后 worker 忙”）两次得到 `Succeeded`——`drive` 在释放锁的同一瞬间的首次 `try_lock` 总是先于外部线程，竞态无法稳定构造；该用例删除，改为上面的 `settle_created` 单元测试 + 确定性的 `drive` 用例。`run_exit_code` 单元测试前两次失败为用例自身写法（缺 `target` 字段；“之后”列表里被测任务仍是 queued），修正后通过。这是自审，不替代 T-08 的独立复审；T-09 合入未做。T-01（Nix 代际机制）、T-03 真实验证、T-05、T-06 仍受阻于 AutoOS PLAN-088。


2026-12-06 stage:review / revision:6 / outcome:pass（阶段，`review_scope: phase`）/ next:PLAN-008 T-02 真实样本；006 继续 T-01（等 AutoOS PLAN-088）。用户授权“现在做范围受限的复审并合入”。T-08 最终复审与 T-09 归档不因此关闭，状态仍 2/9。

先合入 master `59f8edd`（`eb3bc6f`，仅 `Cargo.lock` 自动合并），回归 nextest 24/24、tcore 34 通过/1 跳过。独立只读复审（与实现分离的上下文）第 1 轮结论 needs_fix：中 1（状态目录建不出来时 `expect` panic，`service.rs` `with_providers`）、低 2（`invalid_argument` 不在 `Code` 枚举与规范清单；`winget.rs` 重复文档注释）。写路径/锁/原子写/幂等/输出上限/退出码六项确认成立。修复 `c8c4398` + 缩进 `840952e`，nextest 25/25、tcore 35 通过/1 跳过、Full `cargo check -p auto` 通过；第 2 轮复核 pass。分支 rebase 到 master 成线性历史，树哈希与 `840952e` 相同，证据沿用。正式报告：[PLAN-006 阶段报告](../../reports/PLAN-006-install-cli-and-nix-provider.md)。未处理的非阻塞备注（结构性用法分支无契约文档、真实注册表测试依赖本机、`tasks.tmp` 无清理、`catalog_view` 单适配器假设、幂等键指向缺失计划返回 `Existing`）及归属见报告。

2026-12-16 · stage: new · PLAN-006 r7 · outcome: pass（调整实施合同）· next: work T-01。Wave 2 复用 D03，补充 §5.4 与 V-01，执行状态保留 2/9。T-02、T-04 已交接口和任务证据仍按原范围有效。新目录适配需重验受影响的预览及状态凭据。未运行新测试，未执行软件安装或写入目标机。T-08、T-09 仍待执行。

2026-12-16 · stage: work (checkpoint, PLAN-006 r7 §5.4) · 专树 `D:/autostack/.wt/man-006/auto-man` 分支 `codex/plan-006-install-cli` (`cc3a045`)。
- 双源目录与 Nix 适配（`contract.rs`/`catalog.rs`/`service.rs`/`provider/nix.rs`）：支持 `autonix.software-catalog/v1` 投影并保留 `auto-install-catalog/1`、支持 Nix 2.24+ `elements` 对象映射格式、`Scope::System` 只读隔离及角色/校验拒；适配 Nix 2.34.9 `profile add`、element name `upgrade` 与原义路径 `remove`。
- 本机验证通过：`cargo test --locked -p auto-man-install --lib` (`3 passed`), `--test core` (`16 passed`), `--test nix_adapter` (`6 passed`)；`cargo check --locked --manifest-path core/Cargo.toml -p auto --no-default-features --features core` 通过；`cargo test --locked --manifest-path core/Cargo.toml -p auto --no-default-features --features core --test plan006_install_cli` (`7 passed`)。
- Linux Core ELF64 交叉产物：`D:/autostack/plan-artifacts/plan-006/auto-man/bin/auto`（`50,782,760` B, `sha256=45df95061b0c49d686900f6ba0eaf05dec4669bb8510f0433d96a5b687c8e302`）。
- 实机验证（`visus@192.168.29.131`, Nix 2.34.9）：只读 `autonix.software-catalog/v1` 与隔离用户 profile 全生命周期（`install`/`idempotency`/`upgrade`/`state_changed`/`uninstall` + Nix profile generation 历史）实测通过，日志 `D:/autostack/plan-artifacts/plan-006/records/linux-live-nix-131.log`。待实机核对目标 `/etc/autonix/software-catalog.json`、沉淀规范、T-08 复审与 T-09 合入归档。
- 2026-12-17 · stage: review & merge | outcome: pass | delivery_commit: `2aba94e2416a18dc29655c674790fd817f943c81` | sd01: [nix-user-install.md](../../specs/software/nix-user-install.md) (`086425c8`) | sd03: [install-provider.md](../../specs/software/install-provider.md) (`086425c8`) | sd02: `auto-os-distro/docs/specs/software-baseline.md`
  - **Windows 重基冻结回归（合入前在含 B05 的 `auto-man` `master` 重基后运行）**：`auto-man-install` lib 3/3 (`0.16s`)、core 16/16 (`0.63s`)、nix_adapter 6/6 (`1.53s`)、winget_adapter 5/5 (`1.65s`)；`plan006_install_cli` 7/7 (`3.57s`)；`auto::cmd_install::tests` 3/3 (`0.01s`)。
  - **Aunix 26.05 安装后目标盘目录核验（`d02test@192.168.29.142`, Core ELF64 `sha256=45df95061b0c49d686900f6ba0eaf05dec4669bb8510f0433d96a5b687c8e302`）**：不设 `AUTO_INSTALL_CATALOG` 默认发现 `/etc/autonix/software-catalog.json`（`sha256=56eedab63844b7f3b88f4bbb060eb2531161fb584a85df4fcdeb9cb3ed11254c`，`autonix-v1-target-8839fcb2bddba4cb`，`50` 条目，`DEFAULT_RC=0`）；负例 `dev-rust` install -> `unsupported_action` (`rc=1`)、`firefox` uninstall -> `not_managed` (`rc=1`)、`missing-app` -> `unknown_id` (`rc=1`)、`inventory` -> `state_token="58a53041508434863d0473be61866fb6"`, `entries=[]` (`rc=0`)。
  - **材料清理（merge 即全删）**：删除 `D:/autostack/plan-artifacts/plan-006/`（11173 文件 / 1,238,545,234 字节），无未关闭持有；`wt-guard.ps1` 检查 clean 后移除 `.wt/man-006` 与 `codex/plan-006-install-cli`。

## 10. 待澄清事项

AutoOS PLAN-088 的清单/测试目标尚未交付；Nix实际版本与事务/查询格式由T-01关闭。重大机制无法满足既定oracle则needs_replan，不靠关闭失败用例过门。007 在 T-02/T-04 交付公共接口和任务能力后接入写安装，当前不声称可用。
