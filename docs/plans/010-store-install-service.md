---
plan_id: PLAN-010
status: drafting
feature_name: Auto Store 首装服务与 AutoPacs 联调
author: [Codex]
created_at: 2026-12-24
updated_at: 2026-12-25
plan_revision: 1
depends_on: [PLAN-006, PLAN-007, PLAN-008]
current_step: 0
total_steps: 8
supersedes_spec_components: [docs/specs/software/install-ui.md]
new_spec_components: []
touched_goals: []
affects: [auto-man/auto-man-install-ui, auto-man/auto-man-install, auto-store]
---

# PLAN-010 · Auto Store 首装服务与 AutoPacs 联调

## 0. 变更摘要

在 Windows x64 上让独立的 Auto Store 可以通过现有 `auto-install-ui-host` 查询签名目录、预览用户级安装、确认后提交并回读任务。修复宿主在线查询断连，验证与 Core CLI 共用一份安装状态。当前为第一阶段并行计划，尚未实施。

## 1. 目标

- 普通用户从 Store 请求目录时能看到和 CLI 一致的目标、安装能力和版本。中文查询、分段传输、失败与重试都有可判定结果。
- 用户确认的计划只执行一次。关窗重连后能以同一个任务 ID 查到结果，并与磁盘回执核对。
- 向 [Auto Store PLAN-001](../../../auto-store/docs/plans/001-store-first-install.md) 交付可运行宿主、授权配置样例和互操作证据。[AutoPacs 双应用发行](../../../auto-pacs/docs/reports/006-auto-edit-pilot.md)已独立完成，联调时重新读取当前有效快照。

范围限于 AutoMan 服务和测试。Store 的界面、今后的 Install FeaturePack、桌面菜单与应用启动由相应产品计划负责。本案保留 `apps/install-ui/` 兼容参考，不迁移界面，不新增更新、卸载、自更新、系统提权或公开发行能力。

## 2. 架构方案

受信启动方确定会话地址和调用身份 → 独立 Store 通过回环 HTTP 调用 `auto-install-ui-host` → `InstallUiSession` 校验版本及权限 → `InstallService` 生成计划、提交任务 → `PacsProvider` 验签、选择制品、安装与回读。CLI 从同一 `InstallService` 契约进入，沿用同一用户的状态目录、已保存安装根和锁。

宿主独立于窗口运行。HTTP 请求不承载整个下载安装过程。提交持久化后由现有后台线程驱动，Store 通过任务和已安装清单恢复视图。Core 不链接 GUI，不从 Store 接收任意命令、包地址或安装脚本。

## 3. 技术栈

Rust、Tokio、Serde、现有 `reqwest::blocking` 索引读取与 AutoGet 下载引擎。保持 `auto.install/1` 和 `schema_version: 1`。真实进程测试使用 Windows x64 普通账户、独立临时目录及测试签名夹具。使用现有库处理 HTTP 消息边界和 URL 编码，具体依赖由 T-01 在匹配的源码与锁文件上核实。

## 4. 需求分析与背景调查

**依据**　2026-12-24 用户确定独立 Auto Store，要求补齐相关设计、路线与首阶段实施计划。见 [产品职责](../design/auto-install-product.md#store-boundary)、[第一阶段路线](../roadmaps/auto-install-roadmap.md#store-phase-1)、[宿主契约](../specs/software/install-ui.md)、[安装提供方契约](../specs/software/install-provider.md)、[调研报告 §五](../reports/2026-12-24-auto-pacs-multi-app.md) 和 [AutoPacs PLAN-002](../../../auto-pacs/docs/plans/archived/002-signed-artifact-cli.md)。

**现状基线**　AutoMan `master@ab21959`。本仓 006、007、008 与 AutoPacs 002 已归档。下列事实用于确定实施起点，调研实验不计入本案验收。

| 入口 | 已观察到的行为 | 对本案的影响 |
|---|---|---|
| [main.rs](../../crates/auto-man-install-ui/src/main.rs) 和 [http_host.rs](../../crates/auto-man-install-ui/src/http_host.rs) | 仅监听 127.0.0.1，默认 17851。一次读取 65,536 字节后直接拆分，请求参数未解码。异步任务直接调用同步会话。 | 需验证端口占用、完整请求读取、中文查询和异步边界。[AutoOS](../../../auto-os/apps.manifest#L358) 已把 17850/17851 分给 Charts。 |
| [Index::fetch](../../crates/auto-man-install/src/provider/pacs/index.rs#L470) | 本地 `fixture_index` 走文件，正式地址调用同步客户端。调研中健康和本机清单正常，线上目录请求触发 Tokio 工作线程 panic。临时副本隔离同步调用后目录和计划均成功。 | 文件夹具覆盖不了这一执行路径。需在实际宿主进程上同时覆盖真实网络与可重复的离线案例。 |
| [会话](../../crates/auto-man-install-ui/src/lib.rs#L222) 和 [服务](../../crates/auto-man-install/src/service.rs#L141) | 现有搜索、预览、提交及重试都可能读取索引。后台线程调用 `drive()`。主机目录同名 ID 优先。 | 保留分派、授权、目录修订、一次性计划及幂等约束。验证重连与失败后的可恢复性。 |
| [已有测试](../../crates/auto-man-install-ui/tests/plan007_install_ui.rs#L446) 与 [Pacs CLI 夹具](../../crates/auto/tests/plan002_pacs_cli.rs#L41) | 已有健康检查、版本拒绝和真实 CLI 的独立测试。完整工作区曾因 `a2r-std` 与根锁文件不匹配而无法锁定构建。 | T-01 固定匹配的兄弟源码、锁文件和二进制，再比较宿主与 CLI，不依赖 PATH 中的历史程序。 |

**权限与分工**　本次授权为建仓、登记和文档立项。未来实施改面限本仓宿主、必要的安装服务适配、依赖锁、测试和契约。跨仓只读固定输入，Store 的客户端验证由 Store 001 接收。本案不使用正式签发权限、不部署、不写真实用户软件环境。

## 5. 详细设计

### 5.1 宿主、调用身份与请求

- 新客户端在已启动的受信宿主上联调。由受信启动方显式选择非默认空闲回环端口，通过 `AUTO_INSTALL_PORT` 配置宿主，确认该实例成功绑定后才向 Store 注入地址和本会话的身份。旧调用保留默认值。占用、绑定失败、接口不匹配时停止连接，不向未知服务发送凭据。健康检查只能核对接口，不能替代实例来源确认。
- 宿主从 `AUTO_INSTALL_POLICY` 或状态目录的 `policy.json` 读取策略。先按 `CallerAuth` 检查版本和操作权限，再访问服务。新 Store 的受保护 GET 使用 `Authorization: Bearer <会话凭据>`，查询参数含 `interface_version=auto.install/1`。旧 GET 仍接受原 `cred` 参数。两种来源冲突则拒绝。POST 继续在 JSON 中传 `interface_version` 和 `cred`。不在日志、错误、测试证据或代码中保留真实凭据。
- T-01 使用 Store 预定网络栈和接收测试头的回环样例确认发送能力，无需先完成客户端界面。T-02 后在真实宿主复验。若需适配则在 Store 侧明确接收任务。新客户端不得为适配缺口退回 URL 传递凭据。
- 以完整 HTTP 请求为解析单位。按消息长度读取完整 UTF-8 JSON，保留既有单请求响应后关闭连接的使用方式。查询按 UTF-8 表单规则解码一次，文字 `+` 用 `%2B`，空格支持 `+` 与 `%20`。明确拒绝截断、长度不符及无效编码。记录实现采用的字节边界和超时，测试边界内外及断开连接，禁止把残缺内容交给计划或提交方法。

### 5.2 适配既有接口

| 路径 | 输入与返回 | 应用边界 |
|---|---|---|
| `GET /api/health` | 无凭据，返回 `interface`、`schema_version`、`status` | 仅诊断宿主 |
| `GET /api/catalog` | `q` 可空，返回 `CatalogView` | 权限 `search`。按条目 `mapping.provider`、`availability`、`actions` 判断来源与动作。顶层 `provider` 可为 WinGet。Store 按自己的递增请求序号丢弃迟到结果。 |
| `POST /api/plan` | `id`、`op=install`、`scope=user`，返回 `Plan` | 权限 `plan`。展示 `target`、目标版本、可知大小、权限、安装路径与有效期。服务沿用已配置安装根或用户默认根。预览不激活应用。 |
| `POST /api/submit` | `plan_id`、`idempotency_key`，返回 `SubmitReceipt` | 权限 `submit`。点击确认才提交，相同意图重传复用同一键。返回的 `task_id` 只证明提交已受理。 |
| `GET /api/tasks`、`GET /api/tasks/<task_id>`、`GET /api/inventory` | 分别返回 `TaskList`、`Task`、`Inventory` | 前两者需 `task`，后者需 `inventory`。按终态、失败原因及安装回执对账。 |
| `POST /api/retry` | `task_id`，返回新 `Plan` | 需 `retry` 和 `plan`。先验证两项权限，针对 `failed` 或 `interrupted` 且 `failure.retryable=true` 的任务重新预览，确认后另行提交。 |

成功响应沿用现有类型。HTTP 业务错误直接返回 `InstallError { code, message, detail? }`，保留既有状态码映射，CLI 错误封装不变。目录变化或状态变化、过期、任务冲突等按现有错误码处理。Pacs 当前仅开放用户首装。版本、来源、安装动作从受信目录和实际状态取得，Store 不自行合并候选。

### 5.3 同步调用与持久任务

将可能阻塞的会话操作送入 Tokio 阻塞线程或等效受控工作线程，覆盖搜索、清单、任务、计划、提交和重试。HTTP 读写留在异步任务内。等待工作线程时不持有会话状态锁。工作线程退出异常转为有界错误并留下可定位诊断，验收仍要求无 panic。不得吞掉网络错误并返回空目录。

继续 `submit(..., false)` → 后台 `drive()`。由服务重新核对目录修订、计划时效和状态令牌，首次提交创建任务，重复提交沿用既有幂等结果。确认后失联可按键和任务 ID 查回。关窗不取消任务，宿主崩溃后的恢复遵循已有对账协议。验证旧任务完成与下一任务入队交错时无遗漏。无需新增 HTTP `/run`、启动应用或取消接口。

### 规范增量

| ID | 目标文件 | 交付行为变化 | 验收 |
|---|---|---|---|
| SD-01 | `docs/specs/software/install-ui.md` §1–3，补回环 HTTP 一节 | 在已有会话和 FeaturePack 合同上明确独立 Store 的启动输入、GET 头与兼容参数、请求解析、同步隔离、错误响应、重试授权和 CLI 共享状态。旧前端保留兼容说明。 | AC-01～AC-04 |

安装核心模型、签名索引、CLI 格式和 Pacs 用户级动作不变。归档时单独更新 [产品设计](../design/auto-install-product.md#store-boundary) 的实测支持范围和 [路线](../roadmaps/auto-install-roadmap.md#store-phase-1) 的状态与交接链接。

## 6. 测试设计

以下均为拟执行检查，当前未运行。实施树根目录下使用 PowerShell。先固定工具链和对应源码组，记录命令、提交、锁文件摘要、测试输出、二进制路径及 SHA-256。新增测试在 T-02 至 T-05 交付。测试进程只使用其子进程环境，临时目录不能落入开发用户配置。

```powershell
cargo build --locked --offline --manifest-path core/Cargo.toml -p auto --no-default-features --features core
cargo build --locked --offline -p auto-man-install --bin fake-host
cargo build --locked --offline -p auto-man-install-ui --bin auto-install-ui-host
cargo test --locked --offline -p auto-man-install-ui --test plan007_install_ui
cargo test --locked --offline -p auto-man-install-ui --test plan008_windows_winget
cargo test --locked --offline --manifest-path core/Cargo.toml -p auto --no-default-features --features core --test plan002_pacs_cli
```

拟新增 `crates/auto-man-install-ui/tests/plan010_store_host.rs` 和 `scripts/test-store-host.py`。后者以 `python scripts/test-store-host.py --host <本次宿主绝对路径> --auto <本次Core绝对路径> --mode fixture` 及 `--mode stable-readonly` 分次启动。前者通过 `cargo test --locked --offline -p auto-man-install-ui --test plan010_store_host` 运行。既有 Windows 测试先核实夹具和隔离条件，不执行真实 WinGet 写入。

| ID | 输入、实际路径和区分性断言 | owner_stage / 关联 |
|---|---|---|
| V-01 | 受信启动器在非默认端口启动真实宿主，以 Store 预定客户端栈发带头 GET。验证合法身份成功，保留旧 GET 对照。另用测试监听器占据拟用端口，新宿主绑定失败，不向占用者发送凭据。 | work / AC-01 |
| V-02 | 真实回环连接分片发送头和 JSON，拆在多字节字符中。用含“中文 编辑器”和“C++”的签名记录核对 `q` 原文、条目 ID、零匹配及迟到响应。截断或无效编码不生成计划。只读主体请求写操作、版本不符、冲突身份、缺少重试所需任一权限时，断言对应错误及 `backend_call_count` 增量为零。 | work / AC-01 |
| V-03 | 独立临时 profile 仅预置 AutoPacs 仓 `catalog/stable-trust.json` 的公开信任配置，改名 `pacs-trust.json`。不设预览或本地索引。由真实宿主和 CLI 分别查询正式 HTTPS 目录并预览同一可用 ID，优先 AutoScape。两端记录同一快照上的版本、来源、大小、路径和动作，HTTP 200，无 panic，未提交。若快照变更，重新核对同一修订。 | work / AC-02 |
| V-04 | 在受控断网和慢请求条件下经过真实同步网络路径，健康请求在慢请求结束前返回，目录失败给出结构化错误，故障解除后同一宿主查询成功。分别输入损坏签名和过期夹具，拒绝后既有应用和入口不变。 | work / AC-02 |
| V-05 | 复用 002 的测试签名和独立 ZIP 方法，隔离 `AUTO_INSTALL_STATE_DIR`、`LOCALAPPDATA`、`AUTO_INSTALL_WINGET_ARP_FILE` 和策略。两个 ID 用不同资源，先 CLI 安装其一，再经宿主预览和提交另一项。断开客户端再重连，通过 HTTP、`auto install task <id>` 和 `auto install inventory` 比较同一任务 ID、版本、来源、安装根、回执、文件及启动器。客户端关闭后任务仍完成。 | work / AC-03 |
| V-06 | 真实宿主重复提交相同计划和键，另一计划复用此键但改变目标，改变目录修订后提交旧计划。分别验证单一任务、`idempotency_conflict`、`state_changed`，拒绝均无额外激活。用受控后台交错验证连续两份独立任务可驱动。用可重试失败任务验证 `retry` 仅返回新计划，重新确认后成功，旧应用不变。已成功或不可重试的任务拒绝重新预览。 | work / AC-03 |
| V-07 | 执行既有 007、008、002 回归和本案专测，核对 Core 无 GUI 依赖、默认调用兼容、子进程回收、真实用户 PATH 与安装目录无变化。向 Store 交付去除凭据的启动示例与成功、拒绝响应。 | work / AC-04 |

在线受阻、缺失运行时或匹配工具链时记录缺口和重测入口。离线签名样例仅证明夹具安装，不替代 V-03。Store 完整窗口与真实产品发行分别由 Store 001、AutoPacs 产品试点验收。

## 7. 验收标准

- **AC-01 · work**　V-01、V-02 通过。新旧客户端兼容，端口和调用方可核对，中文与分片传输保真，未授权请求在服务调用前拒绝。
- **AC-02 · work**　V-03、V-04 通过。正式目录及预览可用，异常请求不令宿主线程 panic，故障解除后能继续使用。
- **AC-03 · work**　V-05、V-06 通过。实际任务、双入口回读和磁盘结果一致，拒绝、重连、连续提交和重试均可复现。
- **AC-04 · work**　V-07 通过。Store 可用固定版本宿主和隔离配置联调，现有 CLI 与旧前端契约保持兼容。
- **AC-05 · review**　独立复审按冻结提交复核 V-01～V-07 及 SD-01，记录实际结果、证据位置和未覆盖项，无未关闭的本案阻塞问题。
- **AC-06 · merge**　合入后核实规范、路线、下游指针和归档进度一致，记录提交与专树清理结果。

## 8. 执行步骤

主检出登记进度。拟用 `D:/autostack/.wt/man-010/auto-man`、分支 `codex/plan-010-store-install-service`。实施、复审、合入顺序使用同一专树，依赖使用匹配的兄弟检出，不建 junction 或 symlink。证据保存在树外，工作入口核对实际分支、路径和提交。若使用任务跟踪器，按下列 ID 同步归属、依赖、证据与状态。

- [ ] T-01 `owner_stage: work` 无前置。核实 006–008、Pacs 002 的实际提交，锁定源码组和构建路径。用当前宿主复现线上目录问题，验证客户端请求头能力与非默认端口绑定，记录已有行为、所需适配及请求边界，交 Store 001。关联 V-01、V-03 / AC-01、AC-02。
- [ ] T-02 `owner_stage: work` 依赖 T-01。在 `http_host.rs`、`lib.rs` 和必要的 `main.rs` 处理完整请求、版本、调用身份、解码及双权限重试。新增 `plan010_store_host.rs`。关联 V-01、V-02 / AC-01。
- [ ] T-03 `owner_stage: work` 依赖 T-02。隔离所有可能阻塞的会话调用并保留业务错误。新增 `scripts/test-store-host.py` 的在线只读方式和网络故障对照。关联 V-03、V-04 / AC-02。
- [ ] T-04 `owner_stage: work` 依赖 T-03。补齐离线测试签名及 ZIP 方式，贯通 `submit_action`、`spawn_background_driver` 与 CLI 同一 profile，针对实测遗漏修复任务驱动。关联 V-05、V-06 / AC-03。
- [ ] T-05 `owner_stage: work` 依赖 T-04。执行 V-01～V-07，冻结候选并交付宿主、调用样例、SD-01 草案与证据清单。关联 AC-01～AC-04。
- [ ] T-06 `owner_stage: review` 依赖 T-05。独立复核冻结版本、任务和交接，缺陷交原树修复。关联 AC-05。
- [ ] T-07 `owner_stage: merge` 依赖 T-06 通过。合入已复审改动，落实 SD-01，更新设计、路线、交接引用及归档记录。关联 AC-06。
- [ ] T-08 `owner_stage: merge` 依赖 T-07。核实实际合入提交与归档路径，按已有守卫规则检查并清理专树，回填最终计数。关联 AC-06。

## 9. 复审记录

2026-12-24 · stage: new · PLAN-010 r1 · outcome: pass · next: work / T-01。语义基线为本次独立 Store 分仓决定、产品设计 `#store-boundary`、路线 `#store-phase-1` 与 AutoMan `ab21959` 的 `auto.install/1`。当前 0/8，实施、独立复审、合入及清理均未开始。

## 10. 待澄清事项

- T-01 由 AutoMan 实施者与 Store 001 对齐客户端注入方式和请求头能力。以受信启动方、明确地址、实体客户端调用和可复现结果解除依赖。若当前客户端缺少请求头能力，登记客户端适配工作后再交接，禁止把真实凭据置于新客户端 URL。
- T-01 由 AutoMan 实施者核实匹配的兄弟仓提交与锁定构建。若仍不能复建，应记录依赖差异与归属，先完成不依赖该构建的核对工作。不得把调研时的临时编译结果作为发布候选。
