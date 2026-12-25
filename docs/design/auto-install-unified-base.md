# AutoMan：跨平台统一安装与增量更新底座设计

**目标设计 r4 · 2026-12-24 · M1 已交付 Windows x64 首装，M2–M4 为后续设计。**

本文定义 `auto-man`（可执行命令 `auto`，Windows 下为 `auto.exe`）作为整个 Auto 生态跨 **Windows / Linux / macOS** 的统一应用安装与增量更新底座的目标架构。

本设计承接 [AutoMan 统一 Package / Install 策略](../../../auto-lang/docs/design/strategy/unified-package-install-strategy.md)，并与 [AutoMan 安装服务与 Auto Store](auto-install-product.md) 配套：第三方软件由 `auto` 通过注册的宿主适配调用本机包管理器（WinGet / Nix / Homebrew 等），AutoOS 提供目录与策略；**全部 Auto 生态原生应用与工具链由 `auto-man` 提供统一的预编译分发、增量更新、原子切换与卸载能力**。分期演进见 [AutoMan auto-install 跨平台演进路线](../roadmaps/auto-install-roadmap.md)；现行源码安装实现仍以 [installation.md](../installation.md) 为准。

---

## 1. 核心架构裁定（2026-12-03）

1. **`auto`（`auto.exe`）成为全生态统一安装底座**
   - 最终形态下，用户终端首次仅需一个极小的平台引导包（bootstrapper）把 `auto` 安装到用户空间并完成自举。
   - 引导完成后，`auto-scape`、`auto-get`、`auto-kanban`、`auto-edit` 等 Auto 桌面与 CLI 应用跨 Windows / Linux / macOS 均通过同一套命令与服务核心安装和管理：
     ```text
     auto search <query>
     auto install <app>[@version]
     auto update [app | --all]
     auto uninstall <app>
     auto verify [app]
     ```
   - `auto install <app>` 是应用安装的 CLI。已有的 `auto env install <file>` 保留 `am.at` 配置文件安装行为。应用安装按可信目录中的来源、平台、包 ID 和范围选适配器。来源歧义须先消解，未支持项返回具体原因。CLI 和图形入口使用同一安装预览与任务记录。
   - [独立 Auto Store 与 Install FeaturePack](auto-install-product.md#store-boundary) 使用 `auto.install/1`。AutoMan 负责服务和 CLI，Core 不依赖 GUI。保留 [PLAN-007](../plans/archived/007-install-app-and-featurepack.md) 旧视图与宿主兼容路径，后续按消费者迁移情况退役视图。

2. **跳过 Velopack 过渡层，直接沉淀纯 Rust 能力至 `auto-man`**
   - 不在中途引入第三方 Velopack 作为过渡安装框架，避免在构建链额外依赖 .NET `vpk` 工具链及后续二次迁移成本。
   - 直接吸收 Velopack 已被工业界验证的核心工程模式——**版本目录隔离 + `current` 原子切换 + 后台拼装避文件锁 + 二进制差分增量**——以纯 Rust 方式整合进 `auto-man` 现有受管安装事务中。

3. **载荷与安装外壳彻底解耦，禁止双包管理器共管同一目录**
   - 产品仓统一构建自包含载荷（可执行文件 + 旁路 `resources/` + 逐文件 SHA-256 的 `release-manifest.json`，以 AutoScape PLAN-018 为首例），同一份载荷既可供过渡期独立离线包（如 Windows Inno Setup 预览包）打包，也可由 `auto-man` 直接托管，避免两套打包流水线。
   - **单一管理者原则**：独立安装包渠道与 `auto-man` 托管渠道使用各自独立的安装根目录，绝不混管同一目录。由 `auto-man` 托管的应用副本若带内置更新入口，必须统一委托给 `auto` 核心（或禁用独立自更新），防止外部原地覆写破坏 `install-manifest.json` 校验。

---

## 2. 承接现有 `auto-man` 受管安装骨架

现行 `scripts/man-install.py` 与 `docs/installation.md` 已经验证了 AutoMan 本地事务的关键不变量，新底座须完整继承而非推倒重来：

| 已有能力（现状基线） | 在统一安装底座中的承接方式 |
|---|---|
| 逐文件 SHA-256 `install-manifest.json` | 升级为全生态统一的制品/安装清单契约（记录稳定包 ID、版本、目标三元组、源码/上游 pin、入口声明与逐文件字节数及 SHA-256）。 |
| Staging 校验后再激活 | 远端拉取或差分还原全部在独立暂存目录完成；所有文件验签与哈希全过才进入激活步骤，未通过绝不破坏现役版本。 |
| 升级保留上一版备份（`.man-backup-*`） | 演进为多代版本目录保留策略（保留上一已验证版本供快速回滚），并沿用明确的清理根与 GC 规则。 |
| 未知非空目录保护与存活 staging 保护 | 继续拒绝向未受管非空目录写入，继续检测活动进程/暂存所有者，防止并发或崩溃误删。 |
| 整体可搬移（relocation）与严格 `verify` | 保持安装树内全部路径相对化，用户可变数据严格位于安装目录之外；`auto verify` 对缺文件、篡改文件与多余文件具名报错。 |
| Core / Full 隔离纪律 | 制品安装与更新核心放入纯 Rust、零 UI 依赖的管理核心层，确保 Core 形态与无图形服务器环境同样可执行 `auto install` / `auto update`。 |

---

## 3. 四大核心能力设计

相比现状，把 `auto` 打造成全生态跨平台增量安装底座需补齐以下 4 块能力：

### 3.1 签名静态索引与预编译制品拉取

- **信任链**：AutoPacs 按 AutoOS 策略签发静态索引快照（格式版本、单调递增发布序号、有效期、目标平台/架构制品条目、下载地址与 SHA-256），随受信任引导包内置官方 **Ed25519 公钥**。`auto-man` 验签并检查发布序号防降级（拒绝签名无效、过期或序号倒退的索引），不要求目标机具备源码仓或任何编译工具链。
- **下载与断点续传**：复用 `auto-get` 下载引擎（或共享 HTTP 断点续传下载组件），支持受控镜像切换（下载地址可变，但版本对应的文件摘要由签名索引锁定）。
- **兼容域检查**：安装/更新前核对 OS、CPU 架构及声明的系统运行时前置（如 Windows WebView2 Evergreen / VC++ 2015–2022 运行库、Linux libc/图形栈要求），不满足时给出明确前置与可执行恢复步骤，而非盲目激活坏包。

#### 3.1.1 官方索引工程与官网接入

官方签名索引、独立工程、官网子站与发布准入见 [AutoPacs 分发设计](../../../auto-pacs/docs/design/official-artifact-distribution.md#1-官方索引工程与官网接入)。AutoMan 在本仓维护客户端验签、兼容判定和安装事务。

当前使用 profile 中预置的 `pacs-trust.json`。AutoPacs v1 在 Windows x64 将用户级 ZIP 激活到 `<根>/apps/<id>`，创建 `<根>/bin/<id>.exe` 和回执。现行提供方按包和目标选最高版本，只提供首装。多包扩容沿用这一格式，具体制品与系统安装器边界见[发行设计](../../../auto-pacs/docs/design/official-artifact-distribution.md#multi-app)。下文的版本目录和自动更新尚未交付。

### 3.2 两级跨平台增量更新

针对桌面应用包体大（主程序数十 MB、静态资源与运行时文件较多）的问题，采用由简入繁的两级增量：

1. **第一级：文件级增量（跨平台零额外构建复杂度）**
   - 对比本地已激活清单与目标版本清单，**仅下载 SHA-256 发生变化或新增的文件**；未变化的文件（例如未改动的 provider DLL、静态资源、文档样例）直接从本地已验证版本目录复用。
   - **无 symlink 纪律**：遵守仓库禁止 symlink/junction 的约束，未变文件复用采用安全副本、同卷只读硬链接（目标支持且确保编辑隔离时）或文件系统 Copy-on-Write，不以符号链接作为依赖/复用前提。
2. **第二级：大二进制字节级差分（纯 Rust Delta）**
   - 对每次版本迭代都会变动的大体积主程序或动态库（如 `auto-scape.exe`），发布端在生成完整制品的同时，针对相邻主流版本额外产出紧凑补丁文件（采用纯 Rust 可还原的 **`zstd --patch-from`** 或 **`qbsdiff`**），并在签名索引中登记补丁源版本 SHA-256、补丁 SHA-256 与还原后目标 SHA-256。
   - 客户端用「本地旧文件 + 补丁」在 staging 目录还原目标二进制并严格校验最终 SHA-256；若本地无匹配基线、跨版本跨度过大或还原校验失败，**自动透明回退到该单文件的全量下载**，绝不卡死升级。

### 3.3 版本目录原子切换、无锁热准备与自动回滚

为彻底解决 Windows 运行中 `.exe`/`.dll` 被系统锁定导致无法原地覆盖的问题，同时在 Linux / macOS 保持一致事务模型，采用类似 Velopack 的受管目录布局：

```text
<auto-install-root>/apps/<app-id>/
  app-state.json            # 原子写入的活动版本、上一可回滚版本与桌面登记元数据
  versions/
    0.1.0-cc1922ba96c8/     # 不可变版本目录（exe + resources/ + release-manifest.json）
    0.1.1-1695289c78a5/     # 后台准备并校验完成的新版本目录
  launcher/                 # 极薄稳定启动入口（可选，按平台装配）
```

- **后台无锁准备**：应用运行期间，`auto update` 可直接在新的 `versions/<new-ver>/` 内完成下载、差分还原与 34/34 全量清单复核，完全不触碰旧版本正在运行的文件。
- **原子切换与重启生效**：准备完成后，通过原子替换 `app-state.json`（及必要时的启动入口指向）提交新版本；若应用当前未运行则立即生效，若正在运行则在下次启动或经用户确认重启后切入新版本（强制升级场景配合 Windows Restart Manager / `WM_QUERYENDSESSION` 优雅退出）。
- **自动/手动回滚**：升级默认保留至少一个上一已验证版本目录；新版本首次启动或配套后端健康检查失败时，可由启动壳或 `auto rollback <app>` 一键切回上一版本。
- **用户数据隔离**：应用配置、历史、数据库与文档严格保存在独立用户数据根（如 `~/.config/autoos/apps/<app-id>` 或平台标准用户数据目录），绝不写入 `versions/` 内部；升级保留用户数据，卸载仅移除安装目录与桌面入口，清数据作为独立显式动作。

<a id="store-update"></a>
#### Auto Store 自身的更新事务

`auto-store` 已登记为用户级应用，尚未发布。目标是让受信的 AutoMan 在 Store 缺席时仍能独立安装、修复或回退该产品。Store 只提交意图并展示任务，驱动进程及其状态位于 Store 的版本目录之外。`auto` 自身的引导和更新在 M3 单独验证。

1. 基于用户策略检查兼容版本、目录与制品身份，预览绑定目标版本和服务协议。后台准备新目录时旧窗口可继续工作。自动更新策略尚未启用时不自动切换。
2. 用户延迟重启或文件占用未解除时保留当前版本。确认重启或正常退出后由外部服务切换。新版需能启动并完成与兼容宿主的健康检查，验证后方可标记成功。
3. 下载、验证、切换或健康检查失败时保持或恢复上一可用版本。重开窗口或使用 CLI 可核实结果。卸载只移除 Store 受管程序与入口，保留共享安装服务、其他应用、任务和用户数据。

### 3.4 跨平台桌面集成与极简首装自举

- **统一声明、分平台注册**：每个应用在包内清单声明可执行入口、展示名、图标、命令行别名与可选配套后端健康口；`auto install` / `auto uninstall` 激活或撤销版本时，由平台适配器执行原生注册：
  - **Windows x64**：每用户无管理员安装（默认 `%LOCALAPPDATA%\Auto\` 下受管树），创建开始菜单/可选桌面 `.lnk` 快捷方式、维护 `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Auto_<app-id>` 卸载项（指向 `auto uninstall <app-id>`），并在升级/卸载时支持 Restart Manager 优雅关闭窗口。
  - **Linux x86_64（含 Autonix）**：用户空间安装（如 `~/.local/share/auto/` + `~/.local/bin/` 稳定入口），写入 XDG `.desktop` 与图标缓存，并供 AutoOS Launcher / COSMIC 发现。
  - **macOS**：用户空间 `~/Applications` 或受管目录装配 `.app` bundle 与 CLI 入口（随平台适配批次推进）。
- **极简首次引导包（Bootstrap）**：
  - 首次装机只需一个极小单文件引导程序（或一行安装命令 / 极简平台安装包），仅负责：检测架构与基础运行前提 → 拉取并验签最新版 `auto` 本体 → 写入用户 `PATH` 与自更新状态 → 可选立即触发 `auto install <目标应用>`（例如直接安装 `auto-scape`）。
  - `auto` 本体自身同样受上述「版本目录 + 原子切换 + 回滚」机制管理，实现自我增量更新。

---

## 4. AutoMan、图形入口与 AutoOS 的职责

| 层 | 职责 |
|---|---|
| **`auto-man` 统一安装核心** | `auto` CLI、共享服务与持久任务、Auto 签名制品的事务，以及用户级宿主适配调用。 |
| **AutoPacs** | 公共打包、发布记录、签名索引及官网的逐包核对。 |
| **独立 Auto Store 与 Install FeaturePack** | 同版搜索、详情及安装确认组件，使用共享接口查看任务与实际状态。 |
| **AutoOS** | 桌面集成、调用方授权、软件目录与宿主映射、官方静态索引签发策略。 |
| **Auto 产品仓（如 `auto-scape`）** | 自包含预编译载荷与 `release-manifest.json`，保障用户数据跨版本兼容与优雅关停。 |
