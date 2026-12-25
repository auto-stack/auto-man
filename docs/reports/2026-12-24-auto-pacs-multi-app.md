# AutoPacs 从一个应用扩到五个应用

2026-12-24 · 调研与建议 · 首批沿用已部署的 Windows x64 渠道

> **后续决定**　调研后已确定将 Auto Store 建为独立应用仓库。下文保留最初五款应用的调研快照和原建议。当前六个登记产品、分仓职责及实施顺序以 [AutoPacs 路线](../../../auto-pacs/docs/roadmaps/auto-pacs-roadmap.md#phase-1)、[AutoMan 设计](../design/auto-install-product.md#store-boundary)和 [Auto Store 设计](../../../auto-store/docs/designs/auto-store.md)为准。

**建议先让 AutoScape 和 AutoEdit 在同一台机器上完成安装、启动和回读。** 这一步能验证官网多包、第二个产品的独立构建和同一安装根下的共存。Explorer 和 Jade 可以复用这条路径。AutoInput 先提供明确标注权限的系统安装包，待系统安装能力就绪后再开放托管安装。最终可以有五个产品页，其中四个走现有用户级安装流程。

## 一、哪些环节已经支持多应用

| 环节 | 已核实的行为 | 接入时的处理 |
|---|---|---|
| 官方发行 | [正式索引](https://pacs.auto-lang.cn/v1/stable/index.json) 验签后只有 AutoScape 0.1.0，序号 1，2027-01-22 06:30 UTC 到期。[白名单](../../../auto-pacs/catalog/approved-repositories.json)和[候选记录](../../../auto-pacs/catalog/stable-candidate.json)均只有这一项。 | 上架按产品进度分批进行。即使新包推迟，也要在到期前以更高序号续签，避免新安装中断。 |
| 发布工具 | [生成器](../../../auto-pacs/indexer/release_index.at#L77)遍历数组，按 `id / version / os / arch` 去重。[发布脚本](../../../auto-pacs/scripts/publish-index.mjs#L140)逐项下载附件并核对大小和 SHA-256。 | 普通应用沿用 v1。发布前增加包内清单和启动检查，现有发布脚本核对的是归档文件。 |
| AutoMan | [PacsProvider](../../crates/auto-man-install/src/provider/pacs.rs#L143)按 ID 管理，当前仅支持 Windows x64 用户级首装。[目录](../../crates/auto-man-install/src/provider/pacs/index.rs#L511)按 ID 和目标选最高版本，[服务](../../crates/auto-man-install/src/service.rs#L141)合并宿主与 Pacs 目录，宿主同名 ID 优先。 | 无需为每个产品增加 CLI 分支。检查 ID 冲突。当前正式渠道需要预置 [pacs-trust.json](../specs/software/install-provider.md#L143)，并共用同一用户状态目录。 |
| 官网 | [prepare-website.mjs](../../../auto-pacs/scripts/prepare-website.mjs#L81)要求恰好一个制品、至少两项运行时，渲染只取前两项。[模板](../../../auto-pacs/website/src/front/app.at#L59)和[搜索](../../../auto-pacs/website/browser/catalog.js#L4)只处理一行，[汇编与对账](../../../auto-pacs/scripts/finalize-website.mjs#L31)只生成并检查一份详情。 | 这是第二个应用上线前的共同阻塞点。目录、详情、筛选和对账要一起改。 |

[AutoPacs 交付记录](../../../auto-pacs/docs/roadmaps/auto-pacs-roadmap.md)显示 001–003 已归档。AutoMan [安装路线](../roadmaps/auto-install-roadmap.md)中的 M1 进度仍是较早记录。现有版本选择只决定首次安装哪个版本，已安装副本尚无 Pacs 更新、回滚或卸载动作。

## 二、四个产品怎样接入

本次匿名读取 GitHub Releases，只有 [AutoScape v0.1.0](https://github.com/auto-stack/auto-scape/releases/tag/v0.1.0) 返回了 ZIP 和摘要。下列四仓的公开 Release 列表均为空。产品清单版本、Git 标签和已发布附件要分别核对。

### 1. [AutoEdit](https://github.com/auto-stack/auto-edit/releases) · 首个打包试点

- [工程清单](../../../auto-edit/specs/auto-edit/pac.at#L14)位于 `specs/auto-edit`，依赖 StyleKit 和 AutoLang 蓝图。[便携构建脚本](../../../auto-edit/tools/portable/build_portable.py#L239)已有生成 Rust 工程和构建 `dist/portable/auto-edit.exe` 的路径。清单写 1.0.0，最近本地标签为 v0.5.0。先确定产品版本和发布提交。
- 在独立的干净构建目录固定 AutoLang、AutoUI、AutoMan 版本，试跑 `python tools/portable/build_portable.py --regen`。避免复用旧工作区。首包固定一个构建变体，并说明是否携带 Tree-sitter。
- [文档保护与查找替换](../../../auto-edit/docs/strategy/004-m5-m9-roadmap.md#L9)已合入。用最终 EXE 在无源码环境验证多标签切换、中文和 BOM 文件保存重开、外部改动冲突、草稿恢复。通过后再把该 EXE 装入发行 ZIP。

### 2. [AutoExplorer](https://github.com/auto-stack/auto-explorer/releases) · 先保证文件操作独立可用

- 发行 ID 建议用 `auto-explorer`。保留 [工程名](../../../auto-explorer/pac.at#L8) `file-manager` 和 [AutoOS 桌面 ID](../../../auto-os/apps.manifest#L346) `027-file-manager`，由桌面适配层维护映射。已有 [Linux ARM64 离线构建](../../../auto-ui/docs/plans/README.md#L19)记录，Windows x64 仍需验证独立交付。
- 将主题、StyleKit、下载组件和受管后端的构建输入固定下来。区分构建期的 `downloadsfp` 组件与运行期的 [AutoGet 服务](../../../auto-explorer/README.md#L130)。AutoMan 下载 ZIP 使用的库不能提供 Explorer 的桌面下载服务。
- 首包建议支持无 AutoOS、无 AutoGet 的启动方式。先验证浏览、复制、移动、重启和偏好恢复。未连接授权服务时明确禁用下载功能。若保留独立后端，由产品入口负责启停、端口冲突和健康检查。服务授权由宿主运行时提供。

### 3. [AutoJade](https://github.com/auto-stack/auto-jade/releases) · 独立打包和恢复保存并行

- [现有启动脚本](../../../auto-jade/scripts/start-editor.mjs#L32)依赖 Node 和 `auto run`。[工程](../../../auto-jade/pac.at#L3)的原生窗口使用生成的 Rust 后端。建议验证小型原生宿主、预构建 UI 运行时、后端和主题整体交付，参考 [AutoInput 管理器](../../../auto-input/manager/scripts/prepare-ui.ps1#L71)。[AV 是运行入口](../../crates/auto-man-runtime/src/automan.rs#L435)，`auto build -r av` 无法直接生成发行包。
- [保存操作目前主动关闭](../../../auto-jade/src/front/editor_store.at#L896)。按 [Jade 路线](../../../auto-jade/docs/analysis/2026-12-22-default-editor-roadmap.md#L5)，044 恢复带版本检查的原子保存。建议在保存、冲突和重开验收前只做内部试包。将[工作区和草稿](../../../auto-jade/src/back/wsys.at#L13)放到应用安装目录外。
- 发行 ID 用 `auto-jade`，保留[桌面 ID](../../../auto-os/apps.manifest#L116) `jade-edit`。清单为 0.1.0，最近本地标签为 v0.5.0，发版前统一。桌面打开和另存为沿 050 验收，首次安装保留原文件关联。

### 4. [AutoInput](https://github.com/auto-stack/auto-input/releases) · 系统级安装单独处理

- [现有 Inno Setup](../../../auto-input/windows/installer/autoime-setup.iss#L15)定义 0.3.18，生成 `AutoInput-Setup-x64.exe`。管理员在机器范围安装并注册 TSF，原用户部署词典、启用输入法。卸载需注销组件并保留个人数据。仅解压安装器或短语管理器会错误报告整套输入法已安装。
- 先按[离线打包说明](../../../auto-input/windows/installer/README.md)稳定 [Rime 引擎及共享数据来源](../../../auto-input/docs/plans/DEBTS.md#L91)，验证干净机器安装、切换、中文输入、升级及卸载保词库。发布经核验的 EXE 和摘要后，官网可以展示“下载 Windows 安装包 · 需要管理员权限”。
- 建议扩展同一发布记录，区分用户级应用和外部安装器。外部安装器记录需独立校验来源和摘要，网页单独对账，v1 仅导出兼容 ZIP。旧客户端会[校验整个索引并拒绝非 ZIP](../../crates/auto-man-install/src/provider/pacs/index.rs#L374)，混入 EXE 会连带影响其余应用。后续用版本化协议和系统安装适配器提供提权确认、注册与启用回读、升级、卸载及取消后的状态核对。届时再开放 `auto install auto-input`。

## 三、建议按这个顺序交付

1. **AutoPacs 先支持多包官网。** 核对候选与签名快照的完整制品集合及每项字段，检出缺项、多项、重复项和摘要错配。按 ID 生成 `/packages/<id>/`，按目标选与 CLI 相同的最新版。支持零至多项运行时，搜索遍历所有行，计数按产品计算。对账要检查各详情页实际显示的命令、下载地址、版本和摘要，避免共用脚本中的其他包内容掩盖串页。扩展[网站测试](../../../auto-pacs/test/website-reconciliation.test.mjs#L31)，覆盖 1、2、5 个应用、同包多版本和 0、1、3 项依赖。
2. **产品仓制作独立载荷。** 参考 [AutoScape 打包脚本](../../../auto-scape/scripts/package-preview.ps1#L140)，提取清单、归档、摘要与发布记录生成逻辑。产品仓各自负责构建和选取资源。用 `auto-edit` 举例，ZIP 包含 `payload/auto-edit.exe`、运行所需资源和 `payload/resources/release-manifest.json`。清单中 `app` 等于发行 ID，`version` 是产品版本，`source_revision` 等于发布记录的完整 `source_commit`。列出除清单自身以外的全部文件，路径相对 `payload/`，每项有 `path / bytes / sha256`。[客户端逐文件核验](../../crates/auto-man-install/src/provider/pacs/archive.rs#L240)。[启动器](../../crates/auto-man-install/launcher/main.rs#L27)继承调用者工作目录，资源需按程序位置查找，文档路径按用户意图解析。
3. **从真实 Release 生成候选。** 先验证无源码、无编译器、无兄弟仓库的普通用户能直接启动。按产品上传固定版本 ZIP 和摘要，在 AutoPacs 白名单登记对应仓库，将已核实的记录合入完整候选，保留 AutoScape。若无需外部运行时就填空数组。当前仅有 [WebView2 和 VC++ x64 检测](../../crates/auto-man-install/src/provider/pacs/windows.rs#L191)，其他硬依赖应随包提供或先补检测。签发前检查产品版本、目标、包内入口、下载地址、长度和摘要。
4. **发布同一快照并回读。** 以上一份受信快照为发布工具的比较基线。序号递增、更新有效期，已有版本的同目标制品保持不变。用 [build-website.ps1 的 -IndexFile](../../../auto-pacs/scripts/build-website.ps1#L19)传入新签发文件，避免默认下载旧索引。网页、签名快照和逐包对账结果一起上线，保留预览入口。普通用户依次运行 `auto install catalog`、`auto install plan --op install --id auto-edit`、`auto install auto-edit`、`auto install inventory`。同时检查两份 `apps/<id>`、两个 `bin/<id>.exe`、重开后的文件内容和一次失败安装对其他应用的影响。

## 四、GUI 与 Auto Store

**建议保留一个可选的图形“软件中心”，沿用 AutoMan 仓内的 Install UI。** 有了五个产品，用户最需要的是能找到适用版本、看懂权限、安装并重新打开应用。桌面端值得做，现阶段可以用 Auto Store 作为展示名，暂缓另建仓库、后台或账号体系。

| 用户问题 | 入口与职责 |
|---|---|
| 有哪些软件，在哪里下载？ | AutoPacs 网页展示已审核产品、适用平台、安装方式、版本和来源。没有安装器的用户也能看到获取引导程序的方法。 |
| 本机能否安装，装到了哪里，失败后怎么处理？ | 图形软件中心展示搜索、详情、已安装和任务。显示来源、权限、路径、大小、失败原因。确认后提交，重开按任务 ID 回读。仅当接口返回对应动作时才显示按钮。 |
| 脚本和 Launcher 怎么复用？ | CLI、图形 App、嵌入式 [Install FeaturePack](../specs/software/install-ui.md) 共用 `auto.install/1`、用户状态、安装计划和任务。Core 继续保持无 GUI 依赖。 |

已有 [AutoUI 前端](../../apps/install-ui/src/front/app.at#L90)、[会话和后台任务](../../crates/auto-man-install-ui/src/lib.rs#L289)及 [HTTP 宿主](../../crates/auto-man-install-ui/src/http_host.rs#L89)。前端当前只改本地文字，宿主只启动回环服务。[AutoOS 也记录了这个缺口](../../../auto-os/docs/plans/DEBTS.md#L670)。建议先用 AutoEdit 验证完整流程。用户能用鼠标搜索应用、预览并确认安装，关闭窗口再打开可以查看任务，安装完成后可以启动应用。CLI 应能读到同一个任务和版本。

并行推进可信首装、Pacs 卸载保数据、升级和失败恢复，再完善桌面菜单与批量更新。若后续开放第三方作者提交，届时再根据审核、撤回和维护工作量评估独立商店服务。

## 五、本轮验证及边界

基线为本地工作区，HEAD 分别为 AutoMan `ab21959`、AutoPacs `bc7910f`、Scape `d2b3236`、Edit `2233dac`、Explorer `24dbefd`、Jade `81f9eff`、Input `68bec80`。部分工作区存在未提交变更。这些提交用于定位本次调研，发行须另行冻结。

| 检查 | 结果 |
|---|---|
| 正式渠道只读核对 | 使用仓库公开信任配置，由本地 Core CLI 和 AutoPacs 网站校验函数分别核对线上索引。载荷 SHA-256 均为 `24cc4b95cb40fa44b91a9a692532cf705f355fc6bd4ea4d0375c9e14b33f3495`。 |
| 五个本地测试包 | 沿用 [CLI 测试方法](../../crates/auto/tests/plan002_pacs_cli.rs#L41)，临时用户状态、测试签名、五个独立 ZIP、系统样例 EXE 和不同资源。五项均可查询、预览、安装，资源分别匹配，五个启动器均返回 0，回读五项。没有改用户 PATH。相同五包索引被官网拒绝，单包零依赖也被拒绝。 |
| 图形宿主在线查询 | 在临时工作区编译安装核心、UI 宿主与 AutoGet 下载库。原实现的健康检查和已安装清单均返回 200，查询线上目录时 Tokio 工作线程因同步 HTTP 调用触发 panic，请求断开。只在临时副本将搜索和计划调用移到 `spawn_blocking` 后，两项均返回 200，预览 AutoScape 0.1.0 为 55,808,897 字节。建议同样检查提交、重试等可能访问远端的路径，补在线与离线回归。 |
| 构建条件 | 当前完整工作区 `cargo build --locked --offline -p auto-man-install-ui --bin auto-install-ui-host` 要求更新锁文件。临时复制清单解析出的差异仅为 [a2r-std 所需 chrono](../../../auto-lang/crates/a2r-std/Cargo.toml#L8) 未列入[根锁文件对应项](../../Cargo.lock#L6)。发布构建先对齐源码和锁文件。 |

本轮未构建、安装或发布四个真实产品，未提交线上安装任务。测试包只能证明通用安装路径能够容纳五个 ID。临时宿主实验只验证查询与计划，全程未修改生产代码、锁文件、正式索引或站点。
