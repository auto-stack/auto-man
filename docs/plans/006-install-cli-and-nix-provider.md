---
plan_id: PLAN-006
status: drafting
feature_name: AutoMan 应用安装 CLI、共享任务与 Nix 适配
author: [Codex]
created_at: 2026-12-02
updated_at: 2026-12-05
plan_revision: 4
depends_on: [] # auto-os/PLAN-088 是 Nix 写入验收的依赖；公共契约可先行
current_step: 0
total_steps: 9
supersedes_spec_components: [auto-os-distro/docs/specs/software-baseline.md]
new_spec_components: [docs/specs/software/install-provider.md, docs/specs/software/nix-user-install.md]
touched_goals: []
affects: [crates/auto, crates/auto-man-runtime, core, auto-os-distro/software, auto-os-distro/modules, auto-os-distro/flake.nix]
---

# PLAN-006：AutoMan 应用安装 CLI、共享任务与 Nix 适配

## 0. 变更摘要

交付[产品设计r7](../design/auto-install-product.md)与[路线S1](../roadmaps/auto-install-roadmap.md)的后台：消费[088](../../../auto-os/docs/plans/088-autonix-software-baseline.md)清单，以同一核心提供操作预览、Nix用户应用安装/更新/卸载、任务及实际状态回读。CLI先验证真实能力，[007](007-install-app-and-featurepack.md)再接搜索和管理界面。应用安装作为 `auto install <app>` 交付，`auto env install <file>` 保留配置文件安装行为。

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

已查源码：auto-os host/desktop/Cargo.toml已有Rust平台宿主与auto-tool-execution消费；AutoMan 拥有公共 CLI、安装接口、任务和 Nix 适配。AutoOS 提供目录与策略，发行仓负责目标装配。已读 AutoMan `2e2a0bb` 的 `crates/auto/src/cli_spec.rs`、`cmd_env.rs`、`crates/auto-man-runtime/src/automan.rs` 与 `crates/auto/Cargo.toml`。`EnvAction::Install` 走 `install_config`，用于复制 `am.at`。CLI 的 Core 构建采用 `--no-default-features --features core`。auto-ui=920cc555efb54e314ada33a5f450a701a233d6c3作为未来消费者输入，当前不改它。distro基线仍须执行前核定，088尚drafting，未交付清单/镜像。

已核对 AutoOS 的 docs/specs/shell/desktop-app-launch.md：产品入口归OS、app组合不等于安装状态。暂无Nix产品适配Spec，本计划新增；[产品设计r7](../design/auto-install-product.md)和088是目标合同，不冒充当前运行能力。

desktop-app-launch.md读取时SHA-256=c3a20adeebe80be86ae7a3c2b309318d19e56fa18988fdb028e062207085fc61。前端merged API可能同步内联，submit必须只入队并返回任务ID，Nix长作业由后台worker持有；不能把函数名async当成UI非阻塞的证据。

088的目录schema/固定样本及测试镜像就绪后才能进入写安装；T-01可先只读调查。不能因当前用户VM有SSH就直接用visus的真实profile跑卸载测试。下载/store/profile预算需核算，不自动删除原ISO/VM。

## 5. 详细设计

### 5.1 有界机制验证与输入合同

T-01最多比较两种标准Nix路径：profile条目操作与聚合声明用户环境。用实际版本证明查询、目标版本变更、失败后旧代际保留及路径可用，再冻结一种；不手写Nix store symlink/manifest。不能满足代际/回读要求则needs_replan，不用两步remove/add伪造原子更新。

新增接口合同至少覆盖：catalog/revision、inventory、plan(op,id,scope,expected-state)、submit(plan-id,idempotency-key)、task(job-id)。先产出计划（实际目标/来源/版本、范围、预期旧代际、可得空间信息），提交时持锁重查。stale计划返回state_changed并要求重新预览；不按旧名单删除新出现的软件。只读查询不隐式下载/编译。

目录支持、后台capability及实际Nix状态共同决定可用动作；supported目录项也不等于installed。Helix为真实未预装样本首候选，最终由T-01按088锁及目标冻结。更新路径需两份固定来源/输出身份；可以独立准备测试目录验证故障路径，但生产安装至少有真实Nixpkgs软件运行证据，不能全靠假nix。

公共接口按 target OS/arch、provider、精确包 ID、scope 和实际支持的动作分派。产品状态凭据对客户端不透明；Nix 代际只在 Nix 适配内解释。未知或缺失适配返回原因并禁写，不能回退到另一个管理器。公共库可在 Windows 无 Nix 的构建中加载。将版本化 schema 和测试样本先交给 [Windows 线](008-install-windows-winget.md) 与 007，Linux 真安装门仍须 088。

### 5.2 任务与恢复

任务至少有queued/preparing/running/reconciling/succeeded/failed/interrupted，携带操作计划、实际Nix退出结果、前后代际和包身份。同用户同管理profile串行写，重复idempotency-key只产生一个逻辑任务；跨进程CLI与宿主均遵守锁。回读结束才宣告成功，失败不提前改选择记录为已安装。

若Nix已提交但产品日志尚未提交，重开用真实代际恢复结果；未提交则保持旧代际并记录可重试失败/中断。profile外部变更不得被过时状态覆盖；未知外部项只读呈现，不自动接管。重试重新规划，不盲目重复删除。卸载不删除项目/设置/数据、不执行GC。

后台库持有自身Nix子进程并有明确退出/收尾策略；UI关闭视图不取消任务由007宿主生命周期保证。宿主退出可中断，恢复并非承诺同一子进程永续。取消未交付则API/UI不宣称支持。

### 5.3 装配与执行入口

AutoMan 的主实施树为 `D:/autostack/.wt/man-006/auto-man`，分支 `codex/plan-006-install-cli`，基于 AutoMan 默认分支 master。涉及发行装配时在同组建立唯一的 auto-os-distro 实施树，分支 `codex/plan-006-install-distro`。Linux 构建使用固定源码输入和相应目标产物。

T-02 冻结 CLI 路由、管理层接口和 JSON 版本。Core 实际构建走 `core/Cargo.toml`，复用 `crates/auto/src`。按 AutoMan 的 Core 测试入口 `cargo tcore` 注册受影响测试。发行仓改动限于可信目录能力、普通用户profile的PATH/XDG集成及后台包，不重建大ISO作为本Plan必需门。用088隔离目标安装该包并验证新登录PATH；不固定visus目录，不全局接管其他管理器。

### 规范增量

| ID | action | target | 规则增量 | AC |
|---|---|---|---|---|
| SD-01 | add | docs/specs/software/nix-user-install.md | 单核心API/CLI、用户范围、实际状态/代际、并发/幂等/恢复及数据保留 | AC-01～07 |
| SD-03 | add | docs/specs/software/install-provider.md | `auto install <app>` 与 `auto env install <file>` 路由兼容、跨平台查询、身份/能力、显式预览、任务及宿主状态凭据；Nix/WinGet 分别解释回读证据 | AC-01/07 |
| SD-02 | modify | auto-os-distro/docs/specs/software-baseline.md（088交付后） | 目录与真实可用动作/安装事实区分，专用profile发现与后台包集成 | AC-01/02/07 |

touched_goals为空因未改目标定义；canonical只在实现通过后落地，不写legacy ledger/索引。

## 6. 测试设计

均NOT_RUN。工具/软件闭包先显式dev/debug准备，日常case不隐式编译或下载；新增case及可执行wrapper完整<=10s并逐例计时。真实网络获取/发行包构建/人工验证作为单列作业，不伪装为快速单测。统一门前检查全机占用，复用未变证据，不跑无关语言/UI全局门。

日常真Nix用例先核预备输出/闭包身份，运行采用禁止下载/本地构建的受控Nix配置；缺准备直接preparation_failure，不回退ensure-built。生产安装允许的下载/构建仅作为显式安装作业单独验证，不能让测试缓存未命中时偷偷编译。

| ID | AC | 区分性输入/入口与oracle |
|---|---|---|
| V-01 | AC-01/02 | 实际清单+普通账户；未知ID/错误schema/不支持scope先拒绝，合法预览无写入，查询失败不显示空列表 |
| V-02 | AC-02/07 | 真Nix安装/运行Helix、固定输出更新/卸载；profile代际与版本回读一致，新登录能找到；系统Neovim和旁观profile hash保持 |
| V-03 | AC-03 | 系统预装/外部项申请删除拒绝；同名不同scope不会删错；普通用户不sudo，不执行查询字符串 |
| V-04 | AC-04 | CLI/库并发同profile、重复请求、提交前外部改代际；单逻辑任务或state_changed，旁观条目保留 |
| V-05 | AC-05 | 故障分别落在准备、Nix提交前、提交后/任务日志前；重开实际profile可用，状态从真代际对账，不乐观成功 |
| V-06 | AC-06 | 卸载保留合成项目/设置；目标缺失/损坏、恢复未知状态给错误；不自动GC |
| V-07 | AC-07/08 | 运行 Core `auto install <样本ID>`，核对预览/确认后的任务与结构接口一致；单独测试 `auto env install <file>` 保留配置语义，未知 ID 不调用 provider；无 GUI/SDK 的目标机验证已准备产物 |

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

有原生TODO工具时登记这些ID，否则用本节。当前drafting0/9。

- [ ] T-01 核依赖并验证Nix代际机制（owner_stage: work；AC-01/02/05）
  - 只读核088/版本/布局，最多两机制有界探测，冻结schema/路径/样本/资源及恢复oracle；088未交付时不开展正式写入门。
- [ ] T-02 交付 auto 应用路由与接口（owner_stage: work；与T-01并行；AC-01/03/07）
  - 在 `crates/auto` 接顶层路由，冻结跨平台 catalog/inventory/plan/submit/task、能力、错误与状态凭据；对 Core 在无 Nix 的目标验证路由及兼容，并向 007/008 交接版本化契约。
- [ ] T-03 实现用户适配和事务对账（owner_stage: work；依赖T-01/02及088；AC-02/03/05/06）
  - 结构化Nix调用、实际代际读取、用户数据保留、提交失败恢复。
- [ ] T-04 实现任务与跨进程幂等锁（owner_stage: work；依赖 T-02；AC-04/05）
  - 交付公共持久任务与幂等接口供 008 复用，按提供方回读处理过期预览和中断。Nix 事务联验在 T-03 后执行。
- [ ] T-05 交付带 Nix 适配的 Core auto（owner_stage: work；依赖 T-03/04；AC-07）
  - 以 `auto` 为唯一 CLI 交付物，发布 Core 命令、版本化输出和 distro 可信目录/profile 路径集成，使用隔离测试用户。
- [ ] T-06 完成真安装及负例门（owner_stage: work；依赖T-05；AC-01～08）
  - V-01～07实际命令/样本、故障前后对照、逐例时长；固定可交给007的接口/产物。
- [ ] T-07 沉淀规范和消费者交接（owner_stage: work；依赖T-06；AC-08）
  - SD-01/02/03、源码/包/接口身份、已测和未测边界，不把后台完成算UI完成。
- [ ] T-08 最终复审（owner_stage: review；依赖T-07；AC-09）
  - 同树核实现/真Nix故障恢复及Spec，记录真实上下文。
- [ ] T-09 合入归档清理（owner_stage: merge；依赖T-08；AC-10）
  - ff-only/canonical/远端，主Plan入archive后guard与已登记scope清理，不删用户应用或数据。

## 9. 复审记录


2026-12-02 stage:new / revision:1 / outcome:pass（可进入T-01有界调查，正式实现依赖088交付）/ next:T-01。用户本轮只授权规划；status=drafting0/9，验证均NOT_RUN，无实施树/软件安装。主改面OS宿主适配，AutoMan通用制品核心仍在S3；不新开产品app仓或手改apps子模块。

文档门pass：本批5文件32本地链接及设计锚点、三Plan各9任务/10 AC/编号唯一/状态正确，完整0.1570874s；格式检查通过。new阶段只有文档/源码只读检查，没有运行上述生产/测试入口。

2026-12-02 stage:new / revision:2 / outcome:pass / next:T-01 与 T-02 可并行。用户确认跨平台范围；公共契约与 Nix 实现分开验收，T-02 可在公共接口调查后独立交接，088 仅阻挡 Nix 真安装。更新 SD-03、AC-07、T-02/07。

2026-12-05 stage:new / revision:3 / outcome:pass / next:T-01/T-02。用户确定 CLI 融入 AutoMan `auto install`。修订 SD-03、V-07、AC-07 及 T-02/04/05。共用路由与任务可先交接，088 仍约束 Nix 实装。

2026-12-05 stage:new / revision:4 / outcome:pass / next:T-01/T-02。用户确认将安装设计、规划和实施归 AutoMan；本计划自 auto-os/PLAN-089 迁为 auto-man/PLAN-006。以上为迁移前的历史记录。草案任务和未运行验证继续由本计划跟踪。

## 10. 待澄清事项

AutoOS PLAN-088 的清单/测试目标尚未交付；Nix实际版本与事务/查询格式由T-01关闭。重大机制无法满足既定oracle则needs_replan，不靠关闭失败用例过门。007 在 T-02/T-04 交付公共接口和任务能力后接入写安装，当前不声称可用。
