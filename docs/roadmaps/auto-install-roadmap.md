# AutoMan：auto-install 跨平台演进路线

**2026-12-25 · 路线规划 r6 · 交付状态见各 Plan。**

本路线细化 [AutoMan 跨平台统一安装与增量更新底座设计](../design/auto-install-unified-base.md) 的分阶段落地顺序，并与 [AutoMan 安装服务与 Auto Store](../design/auto-install-product.md)和 [Autonix 发行集成路线](../../../auto-os/docs/roadmaps/autonix-software-install.md)对齐。

---

## 1. 总体路线决策

- **最终目标**：终端机器首次仅需一个极小的平台引导包把 `auto`（Windows 下 `auto.exe`）装入用户空间；此后所有 Auto 桌面与 CLI 应用（`auto-scape`、`auto-get`、`auto-kanban`、`auto-edit`、`auto-store` 等）跨 **Windows / Linux / macOS** 统一由 `auto install` / `auto update` / `auto uninstall`（及调用同一核心的独立 Auto Store 与 Install FeaturePack）完成安装与增量更新。
- **不走 Velopack 过渡层**：跳过引入 Velopack（及其 .NET `vpk` 打包链），直接在纯 Rust 的 `auto-man` 内基于现有受管安装骨架分阶段补齐「预编译验签拉取 → 文件级增量 + 版本目录原子切换 → 桌面集成与极简自举 → 字节级差分」。
- **过渡期共存策略**：在 `auto-man` 底座尚未覆盖普通终端用户之前，单个产品的独立预览包（如 AutoScape PLAN-018 已交付的 Windows Inno Setup 预览安装包）继续复用同一套自包含 `payload/ + release-manifest.json` 载荷契约；待 M3 就绪后，产品仓只需继续发布同一份载荷与索引元数据即可无缝并入 `auto install`，不重复造轮子。

---

## 2. 分阶段路线（M0 – M4）

| 阶段 | 核心交付 | 必须观察到的验收结果 | 与 AutoOS 路线对齐 | 状态 |
|---|---|---|---|---|
| **M0 现状基线** | `scripts/man-install.py`（Core/Full 源码安装）、`install-manifest.json` 逐文件 SHA-256、staging 校验、`.man-backup-*` 备份、整体搬移；AutoScape PLAN-018 自包含载荷契约 | 已在现有 `auto-man` 与 `auto-scape` 交付并实测，作为后续升级基线，不回退已有保护纪律。 | 既有基线 | 已具备 |
| **M1 统一载荷与预编译拉取/验签** | 冻结统一制品清单与静态签名索引格式。由 `auto-pacs` 生成签名索引，AutoMan Core 接入 Ed25519 验签、防降级和制品安装。 | 在无 Git/Rust/源码的干净用户目录，经真实 Release 和官方签名索引安装、验证、启动 AutoScape。篡改、过期、倒退或制品损坏可定位，已安装状态仍可读回。 | 对齐 AutoOS **S3** 核心前置 | [AutoPacs 001](../../../auto-pacs/docs/plans/archived/001-official-artifact-index.md) / [002](../../../auto-pacs/docs/plans/archived/002-signed-artifact-cli.md) 已归档。Windows x64 受限 PATH 首装和启动通过，裸机自举待 M3。 |
| **M2 文件级增量与版本目录原子切换** | 拆分为两阶段交付：**M2-A（Stage 1 · v1.1）** 落地 `apps/<id>/versions/<ver>/` + `.auto-app-state.json`、`Op::Update`、失败/手工回滚（`rollback`），保留已有平铺首装布局兼容且运行中旧版进程不阻塞升级；**M2-B（Stage 2 · v1.2）** 复用同一单 ZIP 与可选 `.filemap.json` + HTTP `Range` 实现多文件应用文件级增量更新（本地未变文件按 SHA-256 复核后零 symlink 复制复用，任意 Range/基线失败透明回退全量 ZIP）。 | 两版真实应用升级时运行中旧版本不阻塞后台准备，重启切换新版本且用户数据完整保留；回滚可切回旧版；多文件应用在 M2-B 仅拉取变更条目且实际传输字节显著低于全量 ZIP。 | 对齐 AutoOS **S3** 生命周期验收 | [PLAN-011](../plans/011-versioned-update-and-incremental.md) 已立项（分 Stage 1 / Stage 2 推进） |
| **M3 跨平台桌面集成与 `auto` 极简首装自举** | 补齐平台桌面适配：Windows 每用户 `.lnk` + `HKCU\...\Uninstall` + Restart Manager 关停协调、Linux `.desktop` 与图标注册；交付极简首装引导包将 `auto`（`auto.exe`）装入用户空间并支持 `auto` 自身版本切换自更新；支持托管副本自动禁用独立自更新 | 干净 Windows x64 与 Linux（Autonix/COSMIC）普通用户仅运行极简引导包即可装好 `auto`，随后 `auto install auto-scape` 生成真实系统菜单/Launcher 入口，卸载后入口与程序目录清零、用户数据逐字节保留；`auto update self` 自我升级与回滚通过。 | 对齐 AutoOS **S3/S4** 跨平台落地 | 待立项 |
| **M4 纯 Rust 字节级差分与全平台扩展** | **Stage 3 · v2.0（下一大版本规划）**：发布端与客户端叠加纯 Rust 二进制差分（`zstd --patch-from` 或 `qbsdiff`），对大体积单文件主程序/动态库按相邻版本生成补丁；还原后强制校验目标 SHA-256，失败自动回退单文件全量拉取；扩展 macOS `.app` 入口与其他 Linux 发行版适配 | 主程序版本更新实测下载体积相对全量包显著下降（记录真实压缩比）；补丁损坏或基线缺失时透明回退全量且不中断升级；Windows / Linux / macOS 均用真实端到端样本验证。 | 对齐 AutoOS **S4** 扩展与正式分发 | 待立项（v2.0 规划） |

---

## 3. 与 `auto-os` 现有批次的并行边界

- **S1 共用命令先行**。CLI、Nix 和 WinGet 的任务依赖见下文。
- **在 S3 汇合**：当 M1–M2 具备真实预编译制品验签、文件级增量与原子切换能力后，直接承接 AutoOS S3 的「Auto 原生应用制品」验收（以无源码安装 Auto 应用、升级/失败回滚保用户数据为硬门）；随后 M3 接入桌面入口与 `auto` 自举，替代各产品各自维护独立安装器的长期负担。
- **严格区分开发态与发布态**：源码依赖与项目构建命令（`auto build` / `pac.lock`）保留原开发语义；`auto install` / `auto update` 对 Auto 制品使用签名预编译索引，对第三方包通过对应的宿主包管理器读取实际状态。配置文件安装沿用 `auto env install <file>`。

### 官方制品发布与目录站点计划

[AutoPacs 001–003](../../../auto-pacs/docs/roadmaps/auto-pacs-roadmap.md) 于 2026-12-23 归档。002 的原生提供方已合入本仓。正式渠道当前支持 Windows x64 的用户级安装、启动器和状态回读。旧视图尚未贯通这些动作。

<a id="store-phase-1"></a>
### 多应用第一阶段与独立 Store

| 顺序 | 责任和依赖 | 完成条件 |
|---|---|---|
| A · 双应用发行已交付 | [AutoPacs 004–006](../../../auto-pacs/docs/roadmaps/auto-pacs-roadmap.md#phase-1) 已于 2026-12-25 完成多包官网、公共打包工具和 AutoEdit 试点。 | [006 交付报告](../../../auto-pacs/docs/reports/006-auto-edit-pilot.md)记录正式索引序号 2，AutoScape 0.1.0 和 AutoEdit 0.5.1 的同根安装、启动、失败隔离和网页对账均已通过。 |
| 并行 B · 服务 | [本仓 PLAN-010](../plans/archived/010-store-install-service.md) · 已归档（2026-12-25，r3，8/8）。对齐工具链和锁文件，验证可信地址与授权头，修复同步查询影响 HTTP 宿主的问题，再验证提交和任务恢复。 | Linux/ARM64 与 Windows x64 验收通过（[报告](../reports/plan-010.md)）：正式目录在线只读（Server Core 下取可用官方 `auto-edit`）、真实 AutoPacs 主机+CLI 双 ID 安装/重试、网络故障恢复、Windows plan007/008/010 与 Core plan002 回归及 PATH/安装目录不变；W-04 Store 客户端/窗口由 Store 001 接收。 |
| 并行 B · 窗口 | [Auto Store PLAN-001](../../../auto-store/docs/plans/001-store-first-install.md) 先与 010 交换连接样例、开发窗口和测试，真实联验接收 010 的宿主。 | 用户确认前无安装，重开可回读相同任务、版本和路径。旧 `apps/install-ui` 与 `installfp` 的消费者继续可用。 |

**跨机接手**　AutoMan 010 与 Store 001 均从 T-01 开始。Spark 可先核对工具链、协议和测试输入，Windows x64 的真实安装与窗口验收仍在对应平台完成。[AutoExplorer 发行](../../../auto-pacs/docs/roadmaps/auto-pacs-roadmap.md#explorer-release)由 AutoPacs 007 单独推进。

**后续依赖**　Store 上架需真实远端、可独立运行的 ZIP 和审核后的快照。M2 先完善保留用户数据的卸载、版本准备、切换和回滚，再以两版 Store 验证[外部服务更新自身窗口](../design/auto-install-unified-base.md#store-update)。M3 提供 `auto` 自举和宿主配置，确保未装 Store 时能首装、故障时能修复。后续 Launcher / 设置迁移到 Store 维护的组件，旧入口按消费者验证结果退役。AutoInput 的系统安装与用户级 ZIP 分开规划。

---

## 4. 关键风险与准入门槛

1. **Windows 运行中文件锁**：必须在 M2 通过 `versions/<ver>/` 目录隔离 + 启动壳/重启切换从根源解耦，而非在更新时粗暴强杀进程或要求重启系统。
2. **清单与数据边界**：`versions/` 下严禁写入任何可变用户数据；卸载默认不删用户配置/历史/文档，防止误删用户资产。
3. **无 symlink 兼容**：文件级增量复用在 Windows 非管理员环境与本仓工作树规则下不得依赖符号链接或目录联接。
4. **安全与可追溯**：所有远端索引与制品必须带版本、提交 SHA、依赖 pin 与 SHA-256；未验签或校验不通过的制品绝不能进入激活态。

## Auto Store 与宿主适配的交付批次

S0～S4 描述用户功能，和上表 AutoMan 核心的 M1～M4 里程碑对应。Autonix 发行里程碑由发行仓维护。

| 批次 | 交付 | 必须观察到的结果 | 依赖与归属 | 状态 |
|---|---|---|---|---|
| **S0 默认软件基线** | 单源软件清单、Live/target装配、中文输入、只读清单入口、新预览ISO | 真实软件功能及锁屏密码输入可用；镜像/target/payload清单身份一致；可选SDK不进ISO | Autonix M1 发行组合增强 | [AutoOS PLAN-088](../../../auto-os/docs/plans/archive/088-autonix-software-baseline.md) 已归档 |
| **S1-L Autonix 单应用** | 搜索面板/详情、已安装/任务页，同一核心/API及Nix用户适配 | 安装/更新/卸载、预装系统管理；键鼠同路；关闭视图不取消任务，重开/失败/外部变化状态真实 | 006 的 Nix 实装依赖 AutoOS PLAN-088，007 的 Linux 联验另需 AutoOS PLAN-062；M4功能提前试做 | [PLAN-006](../plans/archived/006-install-cli-and-nix-provider.md) / [007](../plans/archived/007-install-app-and-featurepack.md) 已归档；独立 Store 的 Autonix 图形联验待开展。 |
| **S1-W Windows 单应用** | `auto install` 的 WinGet 用户级安装、Windows App 与宿主内的同版 FeaturePack | 普通账户安装、运行、升级、卸载；跨入口回读与权限拒绝可复现 | 依赖 006 的公共契约和 007 的组件 | [PLAN-008](../plans/archived/008-install-windows-winget.md) 已归档；独立 Store 的 WinGet 双入口联验另行跟踪。 |
| **S2 工作环境套件** | Rust、Python、Python AI CPU；Auto SDK待Linux工具准入后接入 | Rust项目编译/测试及sccache；Python环境重开；AI import/CPU运算/notebook；共享成员和卸载保数据 | S1目录/任务/状态契约，Autonix M4 | 待立项，按环境拆Plan |
| **S3 Auto 应用制品** | 签名静态索引、统一载荷 Release 制品、AutoMan 纯 Rust 底座（版本目录原子切换、文件/字节级增量更新、回滚、跨平台桌面注册与极简 `auto` 引导包）、Launcher及后端 | 无源码/编译器机器仅经极简引导装好 `auto` 后安装 Kanban/AutoScape；升级增量切换并保用户数据，失败恢复旧版；验签/下载/并发负例通过 | auto-man 统一安装底座（M1–M4，跳过 Velopack 过渡层）、产品发布及 Linux 准入；保留 Auto Kanban 生命周期验收，服务 M2/M4 | M1 已交付 Windows x64 首装，生命周期与 Autonix 联验待实施，可与 S2 并行。 |
| **S4 配置恢复与扩展** | 导出/恢复选择、Auto配置入口、系统服务/驱动、GPU AI及更多环境 | 干净机器恢复组合；版本/锁可追溯；系统、服务、用户数据边界明确；GPU实算 | Autonix 的 M3 Auto→Nix；各后台状态/恢复及额外硬件准入 | 待立项，按能力拆Plan |

### 首批计划与交接

| AutoMan 计划 | 原 AutoOS 编号 | 首批交接 |
|---|---|---|
| [PLAN-006](../plans/archived/006-install-cli-and-nix-provider.md) | 089 | 公共 CLI、服务与 Nix 适配。 |
| [PLAN-007](../plans/archived/007-install-app-and-featurepack.md) | 090 | 交付旧视图、FeaturePack 原型与宿主。现有视图为兼容参考，独立窗口由 Store 维护。Autonix 环境见 [AutoOS PLAN-062](../../../auto-os/docs/plans/archive/062-linux-native-rqhost-admission.md)。 |
| [PLAN-008](../plans/archived/008-install-windows-winget.md) | 091 | WinGet 用户级适配和宿主联验，详见[交付报告](../reports/plan-008.md)。 |

macOS 和其他 Linux 发行版分别立项。每条线冻结 OS、架构、包管理器和写入范围，在原生目标上验证安装、升级、卸载、外部项保护与中断回读。开发套件也按平台验收。S2 开发环境与 S3 签名制品可在各自前置满足后并行。

### 配置和恢复

- 目录导出由发行仓提供，用户选择由安装核心记录，实际状态由相应后端回读。
- 开发套件固定版本与成员身份，项目环境独立保存。移除套件时保留其他套件或用户显式安装的共享成员及项目数据。
- 恢复时根据本机后端核对实际结果。Autonix 的 Auto→Nix 接入由发行里程碑验证，生成通过后再应用。
