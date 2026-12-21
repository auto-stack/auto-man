---
plan_id: PLAN-007
status: archived
feature_name: Install搜索面板与轻量软件管理界面
author: [Codex]
created_at: 2026-12-02
updated_at: 2026-12-21
plan_revision: 6
depends_on: [] # 006 接口已交，目标机集中验收另列
current_step: 9
total_steps: 9
supersedes_spec_components: []
new_spec_components: [docs/specs/software/install-ui.md, auto-ui/docs/specs/runtime/product-ui-host-bridge.md]
touched_goals: []
affects: [app-and-featurepack, auto-os/host-integration, auto-ui/runtime-seam-if-needed, auto-os-distro/packaging]
---

# PLAN-007：Install搜索面板与轻量软件管理界面

## 0. 变更摘要

交付[产品设计r7 §2.5](../../design/auto-install-product.md#25-launcher搜索与轻量管理界面)的 **Launcher搜索安装为主、轻量管理页为辅**。消费[088](../../../../auto-os/docs/plans/archive/088-autonix-software-baseline.md)目录与[006](006-install-cli-and-nix-provider.md)同一后台，在 Spark 上交付独立原生 Install 窗口与系统菜单定义；不等待自研桌面或替换COSMIC Launcher。

首版是搜索/详情、已安装和任务。开发环境页与创建项目属于S2，不显示假Rust/Python安装能力；不建设推荐流、排行、评分、评论、账号和支付。

## 1. 目标

1. 用户按软件名/用途搜索，用键盘或鼠标选择、看详情，再通过真实后台安装/更新/卸载。
2. 已安装页显示版本/来源/范围/实际可用动作；任务页在关闭重开后显示真实进度/失败/结果。
3. 系统预装项只读，unsupported环境说明原因；界面不执行搜索字符串、不乐观成功、不另维护包列表。
4. 交付无需源码或 SDK 的原生包定义与启动合同，由 D05-A 核目标部署；保持搜索组件/数据可被未来AutoOS Launcher复用。

非目标：S2套件/项目、S3签名Auto应用分发、系统级安装/驱动/服务、COSMIC Launcher接管、自研合成器/完整AutoOS桌面迁移、全局热键覆盖、账号商店、实际取消任务。Linux原生未准入不降级为Vue/截图验收。

## 2. 架构方案

图形 App 与可嵌入搜索/详情 FeaturePack 共用 Auto 页面、状态及确认流程，消费 006 的 AutoMan 版本化服务接口并与 `auto install` 共用任务记录。两种图形入口在 `auto-man` 同仓的可选 UI 模块开发，CLI Core 保持无 UI 依赖。T-01 核实组件导出方式和独立发布件。AutoOS 负责桌面与设置宿主装配、调用身份和授权。宿主绑定同版组件，退出时恢复焦点。

同一窗口优先显示紧凑搜索面板，可展开详情或管理视图；菜单/命令启动同一原生客户端。后续AutoOS Launcher provider复用相同查询/选择/详情模型，但当前不强制把AutoOS完整桌面作为运行前置。沿现有召唤/快捷键配置，不把Super+Space写死为跨平台全局键。

UI的目录/实际状态/任务来自006版本化模型，安装意图只提交稳定ID/plan-id，不拼shell。渲染、焦点和通用宿主回调如需扩展auto-ui，只加通用类型化接缝；AutoMan 持有安装业务。AutoOS 提供目录映射、Nix 策略与宿主装配。

## 3. 技术栈

Auto UI视图、已准入的Linux独立Rust生成/原生窗口、006平台库、Nix打包与COSMIC desktop entry。Vue/VM开发轨按现有双端纪律验证对应交互，正式发行验收以真实Linux原生窗口为准，不能用浏览器代替。

所有构建准备显式dev/debug；发行包另列作业，最终机器不现场编译。使用既有主题/字体/图标约定，不新建商店视觉体系。

## 4. 需求分析与背景调查

2026-12-02 用户认可该交互方向并要求更新设计、路线和首批计划。当时仅规划，不实现界面、启动VM/GUI、安装软件、创建树/新仓或改gitlink；未来明确执行时先核前置，未授权另起代理。

已读docs/specs/shell/desktop-app-launch.md、desktop-bootstrap.md：产品入口归auto-os，app注册/启动协议在auto-ui，不应把apps.manifest当安装状态。shell/shell.at已有SummonLauncher经SendCmd(summon launcher)路径；auto-ui session.rs/iced renderer subscriptions.rs已有召唤与热键，shell_projection.rs已有LauncherSnapshot，但没有已证明可直接用的Install provider/API，不能假设存在。

同时读取auto-ui/runtime的handler-dispatch-async.md（SHA-256=123ad0394521a5200b7c560c20df6c89336e1176bcda43b6344b4291d7ef4abd）和rq-execution-input-and-host-services.md（6027a6b02b359e18bcd89ce7690efb117bdd2192fb373389b65dc4962565a190）。前者明确merged API仍同步内联；所以提交仅入队返回job-id，长Nix工作必须在后台，不用“异步handler”名义阻塞事件循环。后者界定执行/宿主边界，不证明Install API已存在。OS启动Spec读取hash=c3a20adeebe80be86ae7a3c2b309318d19e56fa18988fdb028e062207085fc61。

来源auto-os main读取时1f8c0d72b942473d7a58bc6ec2691604aa4ed6fd；auto-ui=920cc555efb54e314ada33a5f450a701a233d6c3；这些是规划读源码基线，work时重核，不切走他方WIP。host/desktop/Cargo.toml已有原生宿主/执行能力消费，不证明Linux Install客户端已可生成。

采用已归档的 088 目录、006 Nix 适配与 062 准入。Spark 本机接同版服务和真实宿主，向 Man-008 提供同版共享组件和拒绝样本。Nix 与 WinGet 部署验证分别登记。

**本案归档边界**　按用户 2026-12-21 的分工，Spark 在 Linux/ARM64 完成本案实现与实际验证。涉及 Aunix/ARM64 的应用验收由 Spark 的 OS-105 集中执行（KVM/QEMU），按清单和适用范围收件。Windows/x86-64 和 Aunix/x86-64 分别由 Win 端验收。四种结果按系统与架构分列。

本案在 §9 或正式报告中给出提交、工具与依赖锁、可复建输入、命令、逐项预期和实测、首败与剩余项。核 [分平台交接表](../../../../auto-lang/docs/design/strategy/v06-m3-m35-execution.md#handoff) 中的接收计划和键后，可独立复审、合入及归档，无需下游运行或回签。缺少本机必验证据、真实失败未处置或未通过复审仍阻断本案。下游失败阻断对应验收和签收，具名回交修复并按同版重测。

- **D05-W** → [Man-008 · WinGet](008-install-windows-winget.md)、[UI-278 · W3a](../../../../auto-ui/docs/plans/278-m35-windows-ui-desktop-acceptance.md)。Man-008 用 WinGet 核独立与嵌入入口、身份拒绝、同一任务、关闭重开、失败与恢复。UI-278 核 Windows 宿主与焦点，另列 WinGet 外部结果。
- **D05-A** → [OS-108 · D06](../../../../auto-os/docs/plans/108-m3-release-candidate-freeze.md)、[OS-109 · J02](../../../../auto-os/docs/plans/109-m3-installed-system-acceptance.md)。V-04/05/07/08 在无源码和 SDK 的 COSMIC 普通账户验 Nix 包、菜单与命令同入口、热键不变、真实用户 profile 安装更新卸载、预装只读、同一任务、崩溃重登、重试和旧代数据保护。

## 5. 详细设计

### 5.1 交互与数据合同

| 视图 | 合同 |
|---|---|
| 搜索 | 名称、别名、中文/英文用途关键词；install加词只表示查询；空/无匹配/不支持有明确状态，不启动下载/编译 |
| 结果 | 图标、标题/摘要、application/environment类型、来源/范围和实际状态；按稳定ID选择，同名异来源分开 |
| 详情 | 目标版本/锁、用途、来源/范围、可得空间、硬件/服务要求；未知值标记；仅后台支持的动作可提交 |
| 已安装 | 系统管理、Autonix用户管理、外部只读项有区别；支持动作来自006，不用目录勾选或PATH存在冒充安装 |
| 任务 | 真实阶段/结果/错误和安全重试；不造百分比、不提前成功；重试走006重新规划，不重复旧删除 |
| 开发环境 | S1不交付可写套件页；环境结果可显示尚不支持并说明，不给安装/创建项目按钮 |

上下键选结果、Enter开详情、Tab切焦点、Esc退当前视图；详情中的显式安装/更新/卸载才提交。输入框/中文IME焦点不被导航吞字；鼠标与键盘提交同一ID/操作。延迟查询结果带query/catalog revision，不能用旧响应替换新查询的选择后按错ID安装；stale计划/能力变化须回读/重新预览。

### 5.2 窗口与任务生命周期

Esc/关闭面板不等于取消任务。关闭整个窗口时若已有任务，原生宿主隐藏界面继续持有工作，完成后无窗口可退出；无任务时正常退出。该行为需真实证明，不能依赖“最后窗口关闭即退出”的默认行为。新打开窗口读取006任务/实际profile；不把关闭前UI快照当完成事实。

宿主崩溃/系统注销可以中断，下一次按006对账显示实际结果/可重试失败；不承诺跨会话进程永续。未实现真实取消则不显示取消按钮。保留用户项目/设置，错误反馈不泄露凭据。

### 5.3 实施位置与打包验证

AutoMan 的主实施树拟为 `/home/zpm/.codex/worktrees/man-007/auto-man`，分支 `codex/plan-007-install-ui`。AutoOS 接入使用同组唯一 auto-os 实施树，分支 `codex/plan-007-os-integration`。若需通用桥接或发行装配，分别使用同组 auto-ui 或 auto-os-distro 实施树。AutoMan 先衔接 006 的公共接口提交，再推进可选图形模块。T-01 冻结产品目录、组件版本与启动方式。

T-01先核前置，沿现有独立原生生成路径验证Auto视图→宿主类型化006调用→异步UI更新→关闭窗口后台继续的完整接缝，只比较现有宿主回调的两种等价接入方式。不能满足时具名needs_replan，不另写手工GUI、扩成全桌面迁移或暗换VM发行。拟新增的 OS 薄宿主、图形 App/组件及对应 distro 包必须在此冻结具体路径/命令。

### 规范增量

| ID | action | target | 新规则 | AC |
|---|---|---|---|---|
| SD-01 | add | docs/specs/software/install-ui.md | 搜索/详情/管理、键鼠焦点、真实任务/动作、稳定ID/响应新旧、后台窗口生命周期、App/FeaturePack 版本与宿主授权、双入口任务一致性和S1范围 | AC-01～08 |
| SD-02 | add if needed | auto-ui/docs/specs/runtime/product-ui-host-bridge.md（拟新增） | 通用类型化宿主桥接、只入队/后台完成及快照回传，不放Nix规则；若不改框架则确认无影响后移除拟定delta | AC-03/05/07 |

SD-02是有条件的新规范提案，不是当前已实现接缝。T-01必须核实际回调及现有Spec关系、冻结增量后再改框架；若需不同平台/语言能力则先needs_replan，若无需框架改动则记录无影响并移除该拟定delta，沿用现有宿主接口。touched_goals为空，legacy ledger及生成索引不写。

## 6. 测试设计

当前 V-01～08 待验。仅使用真实原生接缝核 GUI。dev/debug依赖先显式准备，UI/测试不隐式编译或下载；新增自动case/wrapper完整<=10s，逐项记含准备/子进程/清理的wall time。真实Nix获取/发行包构建与人工GUI交互单列，不能用等待真实网络使每日测试超限。统一门前检查全机占用，跨仓只跑实际受影响模块。

Spark 调用真实 006 计划、提交、任务和回读接口。隔离根可配受控 provider，须确实产生并核对文件、版本、失败与任务记录，禁止伪造成功。D05-A 使用已准备闭包，自动用例禁构建与下载，真实部署另列。

| ID | AC | 实际路径/输入与oracle |
|---|---|---|
| V-01 | AC-01/02 | 真实页面搜索名字/中文用途、无匹配、不支持环境；键盘/鼠标进入相同ID详情；查询文本不作命令，Enter选择结果不安装 |
| V-02 | AC-02/03 | 系统Neovim与用户样本、同名不同scope；标题/ID/来源/动作一致，系统只读、未知尺寸不造值；Rust不可假安装 |
| V-03 | AC-03/04 | 查询A→B的乱序响应、旧catalog/plan、重复点击；不把A安装成B、不重复任务，错误可见并从006回读 |
| V-08 | AC-03/05 | 从嵌入组件以只读身份请求写入及用错版本，后台调用计数为零；获准用户确认后在独立 App 查到同一 job-id，关闭嵌入视图恢复宿主焦点，不丢任务。本机核真实原生宿主，目标机分交 D05-A 和 D05-W |
| V-04 | AC-04/06 | Spark 原生客户端通过 006 对隔离样本执行安装、更新、卸载，独立进程重新查询。验证失败、重试、保留旧版与数据 |
| V-05 | AC-05 | 已提交任务后Esc、关闭全部窗口，再打开客户端；同job不被重发，后台宿主/子进程按所有权继续并完成，空闲后可退出；崩溃后正确对账 |
| V-06 | AC-01/07 | 中英输入、焦点、Enter/Esc/Tab及鼠标；Vue/VM对应交互对照，真实Linux独立原生门仍必过，不用截图替代 |
| V-07 | AC-07/08 | 实启本机预编译客户端，核菜单与命令指向同一入口、热键不变，缺后台和错误 schema 明确拒绝 |

定位脚本/真实命令在T-01冻结，新fixture不是现成测试。受控状态/乱序输入验证UI规则，D05-A 另证真 Nix E2E，二者不可互相替代。无全局语言回归，auto-ui若修改按其现有受影响测试路由选择；新cases均记录成本。review同一树，不默认开代理或另一个review checkout。

## 7. 验收标准

| ID | owner_stage | 可观察结果 |
|---|---|---|
| AC-01 | work | 名称/用途/中英搜索与状态正确，原生窗口输入/焦点及键鼠操作可用，无隐式下载/编译 |
| AC-02 | work | 结果→详情→显式动作同稳定ID，预装/外部/用户归属及未知信息真实，未支持环境无可执行动作 |
| AC-03 | work | 独立 App 与真实宿主嵌入同版 FeaturePack，对同一任务 ID、目标与状态在 `auto`、App 和 FeaturePack 间一致；只读宿主和接口版本错误在后台调用前拒绝；旧响应、过期计划和重复操作均有可见结果 |
| AC-04 | work | 真实 006 调用与隔离样本生命周期可回读，重试可控且数据保留，交 Nix 与 WinGet 复现清单 |
| AC-05 | work | 关闭视图/窗口不取消已提交任务，后台继续/重开对账/无任务退出真实验证，无乐观成功 |
| AC-06 | work | 已安装/任务页真实状态、版本/来源/范围、进度/错误、重开/外部改变正确，无假store首页 |
| AC-07 | work | Spark 原生双入口及 Vue/VM 对应交互一致，Nix 包定义和应用清单可复建，命令与菜单项一致 |
| AC-08 | work | 原有软件/项目/配置及热键不受破坏，Spec/来源/新增case时长完整，S2/3/4边界准确 |
| AC-09 | review | 独立核冻结源码、接口、原生 GUI、后台、打包定义、全部 work AC、规范和移交输入，核生命周期与乱序反例 |
| AC-10 | merge | 各仓线性合入与canonical核对，主Plan归档入Git后guard/登记scope清理；不提前关闭M1/M4 |

## 8. 执行步骤

有原生TODO工具时登记下列ID，否则用本节/进度消息。当前 executing 0/9。

- [x] T-01 核前置和原生接缝可行性（owner_stage: work；AC-01/03/05/07）
  - 分开核共享契约和 Linux 前置。以 [Notes FeaturePack v0](../../../../auto-os/docs/specs/communication/featurepack-v0.md) 与[下载托管 Spec](../../../../auto-os/docs/specs/communication/downloads-featurepack-hosting.md)作基线，核实同仓可选 UI 能否独立打包、复用组件并维持 Core 构建无 UI 依赖，并冻结版本、组件导出、真实嵌入宿主和调用方权限。冻结Auto生成/宿主桥接、后台存活、依赖和实际Spec路径。
- [x] T-02 实现同源搜索与详情（owner_stage: work；依赖 T-01 与 006 T-02；AC-01/02）
  - 独立 App 与 FeaturePack 共用 Auto 页面和从 006 取得的目标目录，冻结组件版本供 008 使用；Autonix 消费088/006，不写包列表；键鼠/中英查询和支持边界。
- [x] T-03 接入类型化安装/状态桥（owner_stage: work；依赖 T-02 与 006 T-04；AC-03/04）
  - 调006计划/提交/任务/回读，防旧响应与旧计划、重复点击，不内嵌shell/Nix规则。
- [x] T-04 实现管理视图与后台窗口生命周期（owner_stage: work；依赖T-03；AC-05/06）
  - 已安装/任务、真实错误/重试，关闭视图/全部窗口后后台继续，崩溃重开对账。
- [x] T-05 打包独立原生入口（owner_stage: work；依赖T-04；AC-07/08）
  - 交 Nix 打包配置，核 COSMIC 菜单定义和命令同入口，受控普通用户，不接管COSMIC Launcher/全局热键。
- [x] T-06 完成 Spark 原生 GUI、006 后台及对应轨验证（owner_stage: work；依赖T-05；AC-01～08）
  - V-01～08、真实双入口/拒绝路径及隔离样本生命周期/乱序/窗口关闭，逐例成本和产物身份，保持M1其余义务。
- [x] T-07 沉淀规范和交付边界（owner_stage: work；依赖T-06；AC-08）
  - SD-01及必要通用delta、README/软件路线；不称套件/Auto制品已可用。
- [x] T-08 最终复审（owner_stage: review；依赖T-07；AC-09）
  - 同树核冻结源码/原生界面/真后台和全部反例，披露真实上下文限制。
- [x] T-09 合入归档清理（owner_stage: merge；依赖T-08；AC-10）
  - ff-only/canonical/远端、主Plan归档、fresh guard及登记scope清理，无用户数据删除。

## 9. 复审记录

### 修订前记录（以下旧排期按本节末尾的修订执行）

2026-12-02 stage:new / revision:1 / outcome:pass（合同已成文，当前仅T-01只读依赖/源码调查可开始）/ next:先核088/089/062交付。三项尚未交付，正式原生实现/验收前置pending，不能称功能ready。status=drafting0/9，无界面实现、测试/VM/安装或工作树，未新开代理。此记录不是最终review通过。

文档门pass：本批5文件32本地链接及本Plan的设计锚点、三Plan各9任务/10 AC/编号唯一/状态正确，完整0.1570874s；格式检查通过。没有执行原生GUI、Nix或产品测试，不以文档检查关闭运行AC。

2026-12-02 stage:new / revision:2 / outcome:pass / next:T-01。用户指定跨平台 App/FeaturePack，更新产品归属、依赖、SD-01、AC-03、V-08 和 T-01/02/06。共享组件交付可供 Windows 先验，Linux 原生验收仍为本计划完成条件。

2026-12-05 stage:new / revision:3 / outcome:pass / next:T-01。App 与 FeaturePack 确定调用 AutoMan 服务。图形归仓建议放在 AutoMan 的可选模块，等待 T-01 确认后再实施仓库结构与打包。

2026-12-05 stage:new / revision:4 / outcome:pass / next:T-01。用户确认将安装设计、规划和实施归 AutoMan；本计划自 auto-os/PLAN-090 迁为 auto-man/PLAN-007。以上为迁移前的历史记录。草案任务和未运行验证继续由本计划跟踪。

2026-12-06 stage:work / revision:5 / outcome:blocked（T-01 只读核查已做，未进入实现，current_step 保持 0）。未创建 `man-007` 实施树。

T-01 只读核查结论：

- **共享契约已可消费**：006 交付了 `auto.install/1`（catalog/inventory/plan/submit/task）与 `auto-man-install` crate；图形 App 与 FeaturePack 的数据模型可直接取自它。
- **形态已确认**（参照 auto-notes / auto-reader）：`pac.at` 应用（`render`、`api: "rust"`、`desktop`、固定端口、`daemon` 清单项）+ `src/front/*.at` + 由 `src/back/api.at` 生成的 Rust 后端（axum），FeaturePack 为 `src/front/components/{pac.at,package.at,*.at}` 目录包，宿主以 `dep <pkg> { path: … }` 构建期固定版本消费；授权沿用 featurepack-v0 的 policy 凭据与 `interface_version` 拒绝。
- **接缝未验证**：Auto 视图 → 宿主类型化调用 `auto-man-install` → 异步刷新 → “关闭全部窗口后后台继续”这条链没有任何一段被实际跑通过；生成的后端 crate 如何链接 `auto-man-install`、独立 App 的后台存活、嵌入视图关闭后的焦点恢复（现有规范只有通用对话框/路由级的焦点恢复规则，没有 FeaturePack 级机制）都未证实。
- **阻塞**：(1) Linux 原生准入 AutoOS PLAN-062 仍为 drafting 0/13，AC-04/AC-07 的 Linux 门不可能通过；(2) 界面必须有真实后端——Linux 侧依赖 006 的 Nix 真安装（受 088 阻塞），Windows 侧依赖 008 的真实 WinGet 生命周期（尚未执行）；在没有真实后端的情况下做界面只能显示假能力，违反本计划 §1.3。
- dev 轨所需的 `auto-ui-tool.exe` 只存在于其他 owner 的主检出，版本与同版 `auto.exe` 的匹配未经确认（PLAN-005 刚出现过两次错位）。

结论：T-01 不能判定接缝“可行”，按 §5.3 应在具备真实后端的目标上再做有界验证。未写任何界面代码，未运行 GUI/Nix/VM。V-01～V-08 均 NOT_RUN。

**2026-12-20 · 排期核对**　[顺序 1 · Spark](../../../../auto-lang/docs/design/strategy/v06-m3-m35-execution.md#spark)。仅恢复 D05 的 T-01 依赖与真实后台接线核查。D03 已归档。B07、D04 齐备后在 Aunix 验用户级安装、更新、卸载。 OS-062、088 及 Man-006 已归档，原 2026-12-06 的依赖状态仅作历史。以真实 Nix 后端核查为准，先接 Man-009 和 OS-106 阶段产物。 本次仅更新分工，未新增实测或签收。

### 2026-12-21 · stage: new · PLAN-007 · revision: 6 · outcome: pass（仅分工修订） · next: work（T-01）

用户确认两台主机、四种系统与架构组合。原计划 r5 文本 SHA-256 为 `510c89876f26ede5f45bea2f338a0d584b5ae7ec6c348bc443caca273f07970f`。本次仅修订计划，未新增验证通过项。此前排期和等待条件保留作历史，当前按 §§4、6～8 及 [分平台交接表](../../../../auto-lang/docs/design/strategy/v06-m3-m35-execution.md#handoff) 执行。

保留 executing 0/9。006、062、088 已归档，T-01 核真实接口版本、部署输入与本机接缝后即可继续。原 Nix 目标机与 Windows 实机义务分别交 D05-A、D05-W。

采用版本、工具或场景变化时，原证据仅供对照，补验受影响项。本次修订不扩大执行、发布或环境操作授权。


### 2026-12-21 · stage: merge · PLAN-007 · outcome: **archived（Spark 9/9 完成）**

- **交付**：可选 crate `crates/auto-man-install-ui`（含 `auto-install-ui-host`、`PolicyConfig`/`CallerAuth`、`InstallUiSession`、后台 worker、`http_host`）、`apps/install-ui/` 与 `installfp` 0.1.0 FeaturePack、`packaging/nix/auto-install-ui.nix` 与 `packaging/desktop/autonix-install.desktop`。`Cargo.lock` 仅增本地包条目（零第三方版本变化）；`auto-man-install` 零 UI 依赖。
- **验证**：`cargo test --locked --offline -p auto-man-install -p auto-man-install-ui -- --test-threads=1` **42/42 PASS**（`V-01..V-08` 8/8 在 0.34s 内完成，含只读/错版本零后台调用、乱序丢弃、旧计划拒收、幂等重放、失败保旧与重试、关窗后台存活与重开对账、回环健康检查与打包合同）；`apps/install-ui/src/front/app.at` 在 `Xvfb :22` AV 冒烟 `frames_rendered: 19, errors: []`。
- **规范与收尾**：新增 [docs/specs/software/install-ui.md](../../specs/software/install-ui.md)（`SD-01`；`SD-02` 无需变更移除）；终审 [docs/reviews/plan-007.md](../../reviews/plan-007.md)（pass）；报告 [docs/reports/plan-007.md](../../reports/plan-007.md)。目标机 `D05-A` / `D05-W` 分交 `OS-102` / `UI-278`。专树（零符号链接）、分支 `codex/plan-007-install-ui` 与 `plan-artifacts/plan-007` 已清理。

## 10. 待澄清事项

安装与管理行为由用户本轮明确，未发现需先询问的产品偏好。具体原生 Auto 与 PLAN-006 的桥接、窗口后台生命周期和通用Spec owner由T-01有限验证；若需新平台/语言能力或完整桌面重构，具名needs_replan，不悄悄扩大。S2环境、S3制品、M3自有会话继续各自立项。
