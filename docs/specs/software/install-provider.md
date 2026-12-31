# 应用安装提供方契约（install-provider）

> PLAN-006 T-02/T-04 交付合同（r2）。`auto install` 的路由、版本化接口、
> 任务与 provider 接缝。分类：behavior ｜ 状态：active（核心、CLI 与 Nix/WinGet
> 适配已交付；真实安装生命周期尚未验收，见 §9）｜ 来源计划：
> [PLAN-006](../../plans/006-install-cli-and-nix-provider.md)

实现：`crates/auto-man-install`（无 UI 依赖，Core `auto` 直接链接）、
`crates/auto/src/cmd_install.rs`（薄 CLI）。

## 1. 入口与路由

| 命令 | 行为 |
|---|---|
| `auto install <app>` | 应用安装入口：预览→确认→提交→回读。`--op install\|update\|uninstall`、`--scope`、`--yes`、`--key` |
| `auto install catalog [query]` | 搜索可信目录，附实际状态与可用动作 |
| `auto install inventory` | 回读本机已安装条目及归属 |
| `auto install plan --op --id [--scope]` | 生成一份预览，不改动系统 |
| `auto install submit --plan [--key] [--detach]` | 把预览提交为任务；默认就地驱动到终态 |
| `auto install task <id>` / `tasks` | 任务回读 |
| `auto install run` | 后台 worker 入口：驱动排队任务并对账 |
| `auto env install <file>` | 不变：安装 `am.at` 配置文件 |

`<app>` 是目录里的稳定 ID，不是搜索串；与子命令同名的 ID 用 `plan`/`submit`。
退出码：0 完成；1 被拒、失败或中断；2 用法错误。结构化子命令默认输出
JSON，`--format text` 为人类摘要。

## 2. 版本化契约

所有文档带 `interface: "auto.install/1"` 与 `schema_version: 1`；身份不符
即无效。接口身份不符的调用方在读包管理器之前被拒。

| 文档 | 关键字段 |
|---|---|
| CatalogView | `platform`、`catalog_revision`、`provider`、`query`、`entries[]`：`id/title/summary/keywords/item_kind`、`availability`、`mapping`、`installed`、`actions`、`reason` |
| Inventory | `state_token`、`entries[]`：`provider/package_id/source/scope`、`version?`、`ownership`、`actions` |
| Plan | `plan_id`、`op`、`id`、`target`、`current_version?`、`target_version?`、`state_token`、`catalog_revision`、`estimated_download_bytes?`、`requires_elevation`、`created_at_ms`、`expires_at_ms` |
| SubmitReceipt | `task_id`、`status: created\|existing`、`state?` |
| Task | `task_id`、`plan_id`、`op`、`id`、`target`、`state`、`before?`、`after?`、`outcome?`（程序、argv、退出码、输出尾）、`failure?`、`attempts`、`recovered`、`events[]` |

产品状态对客户端不透明：`state_token` 只是摘要。Nix 代际、WinGet 安装记录
只在各自适配内解释；计划里的 provider 私有事实不入客户端文档。

出错时 stderr 输出 `{schema_version, interface, error:{code,message,detail?}}`，
退出 1。`code` 是稳定枚举：`invalid_argument`（仅参数错误，退出 2）、`unknown_id`、`invalid_schema`、
`unsupported_scope`、`provider_unavailable`、`provider_mismatch`、
`platform_unsupported`、`unsupported_action`、`not_managed`、`state_changed`、
`plan_expired`、`plan_unknown`、`idempotency_conflict`、`profile_busy`、
`read_failed`、`corrupt_state`、`provider_failed`、`interrupted`、`task_unknown`。

## 3. 目录、实际状态与能力分离

目录是 AutoOS 提供的只读输入，schema `auto-install-catalog/1`：

```json
{"schema":"auto-install-catalog/1","revision":"…","items":[
 {"id":"helix","title":"Helix","summary":"…","keywords":["editor"],"item_kind":"application",
  "mappings":[{"provider":"nix","package_id":"helix","source":"nixpkgs","scope":"user",
               "platform":{"os":"linux","arch":"x86_64","distro":"autonix"},
               "support":{"install":true,"update":true,"uninstall":true}}]}]}
```

映射可选 `version`：固定版本；缺省取来源的最新版本。

- schema 身符不符、重复 ID、缺 `provider`/`package_id` 一律 `invalid_schema`；
  目录读不到是 `read_failed`，不当作“没有可用项”。
- 映射按目标选择：无 `platform` 限定的匹配全部，有 `distro` 的最具体。
- `package_id` 是精确包身份，原样进入 provider 的 argv；用户搜索文本永不
  执行。
- 目录视图里的 `installed` 是提示性回读：适配可用一次批量读取回答多个
  条目（`catalog_state`）。**预览与提交始终按 ID 重新 `observe`**，不以目录
  视图为写入依据。
- 目录支持 ≠ 已安装。`installed` 只来自回读；`actions` 由目录 `support`、
  实际状态与归属共同得出，UI/调用方不得自行推导。
- 归属：`managed`（本核心可写）、`system`（镜像预装，只读）、`external`
  （他方安装，只读）。只有身份、归属、用户范围都能证明的条目才开放写。
- 适配缺失或不可用：`provider_mismatch` / `provider_unavailable`，禁写，
  **不回退到另一个包管理器**。
- 只读查询不下载、不编译、不写 profile。

## 4. 预览 → 提交 → 任务

1. `plan(op,id,scope?)`：校验 ID、映射、scope（必须等于目录声明）、动作
   支持、归属，再向 provider 读取当前状态，生成一次性预览。预览有效期
   10 分钟。
2. `submit(plan-id, idempotency-key?)`：持锁重读状态与目录。状态或目录
   与预览不一致 → `state_changed`，预览作废，须重新预览；过期 →
   `plan_expired`；不存在或已消费 → `plan_unknown`。任何拒绝都不触碰
   包管理器。
3. 同一 `idempotency-key` 只产生一个逻辑任务；同 key 不同预览 →
   `idempotency_conflict`。
4. 任务状态：`queued → preparing → running → reconciling → succeeded |
   failed`，另有 `interrupted`。**只有回读确认期望状态后才是
   `succeeded`**；宿主退出码非 0、或退出 0 但回读不符，都是 `failed`。
5. 重试是用同一意图重新 `plan`，不重放旧操作。

## 5. 锁与持久记录

状态目录：`AUTO_INSTALL_STATE_DIR`，否则 `$XDG_STATE_HOME/auto-man/install`
（Windows `%LOCALAPPDATA%\auto-man\install`）。内含 `tasks.json`（任务与
幂等索引，schema `auto-install-tasks/1`）、`plans/<plan-id>.json`、
`profile.lock`。

- 同一用户同一 profile 的写串行：`submit` 入队与 `run` 执行都持
  `profile.lock`（线程内槽位 + OS 文件锁；持有者退出即释放）。等待超过
  超时返回 `profile_busy`，CLI 与图形宿主遵守同一把锁。
- 宿主工具的读取有 30 s 上限，超时即终止并返回 `read_failed`（实测
  `reg.exe` 在机器负载下曾卡住数分钟）；写操作上限 20 分钟。
- `tasks.json` 原子替换。文件损坏或 schema 不符 → `corrupt_state`，原文件
  保留待查，绝不当作“没有任务”。文件不存在才是首次运行。
- provider 私有事实（映射、解析结果）随任务持久化，供后续进程驱动，但
  不出现在对外的 `Task` 文档里。

## 6. 中断与恢复

`run` 取得 profile 锁后先对账遗留任务，再处理队列。每次写入前重新核对
目录、提供方指纹、来源、作用域、版本和所有权。预览令牌失效或缺失需重新
规划。外部执行前持久化 `running` 和变更前快照，保存失败不得启动执行。
执行返回后保存 `reconciling` 和退出结果，再读回实际状态并保存终态。

遗留的执行中任务只对账，不重放。已知失败、尚处于 `preparing` 或无法证明
成功时结为 `interrupted`，重新预览后重试。更新缺失退出结果时，同一包的
已知版本必须变为预览明确指定的目标版本。满足提供方目标且证据充分才记 `succeeded` 和
`recovered: true`。不承诺同一子进程跨会话存活。

## 7. Provider 接缝

`InstallProvider`：`availability`、`inventory`、`observe(mapping)`、
`resolve`、`execute`、`desired_met`。适配返回 `state_token` 与条目，核心不
解释证据。适配：[Nix 用户 profile](nix-user-install.md)、
[WinGet 用户范围](install-windows.md)。

| 环境变量 | 用途 |
|---|---|
| `AUTO_INSTALL_CATALOG` | 可信目录路径；默认 Linux `/etc/autonix/software-catalog.json`，Windows 状态目录下 `catalog.json` |
| `AUTO_INSTALL_STATE_DIR` | 状态目录 |
| `AUTO_INSTALL_PROVIDER` | 指定本目标的宿主适配（`nix`/`winget`）；默认取编译平台，未知值则无适配 |
| `AUTO_INSTALL_DISTRO` | 目标 distro 限定 |
| `AUTO_PACS_PREVIEW=1` | 显式使用 AutoPacs 预览入口与预览公钥 |

### AutoPacs Windows x64 原生制品

已有宿主目录 ID 继续走其声明的提供方。原生包按签名索引中的 ID、版本和目标平台精确匹配。正式入口为 `https://pacs.auto-lang.cn/v1/stable/index.json`，使用 profile 中预置的 `pacs-trust.json`，字段为 `key_id` 和标准 Base64 编码的 32 字节 Ed25519 公钥 `public_key_b64`。联调设置 `AUTO_PACS_PREVIEW=1` 后，CLI 读取同域的 `/v1/preview/index.json`，使用编入 CLI 的预览公钥与独立的防回退记录。

首次交互式安装先选择本地固定盘符，再确认该盘上的统一安装根。用户应用数据所在盘默认 `%LOCALAPPDATA%\auto`，其他盘默认 `<盘符>:\auto`。确认操作后将根目录保存到 profile 内的 `pacs-install-root.json`，后续安装复用该目录。`--yes` 在首次安装采用默认值。预览和 inventory 的可选 `install_path` 字段回读实际应用目录。

原生应用安装在 `<根>\apps\<包 ID>`，小型启动器位于 `<根>\bin\<包 ID>.exe`。启动器从应用目录读取已验证的相对入口，传递参数并返回应用的退出码。默认 profile 只向 Windows 用户 PATH 添加一次 `<根>\bin`，新开的终端可使用包 ID 启动。`AUTO_INSTALL_STATE_DIR` 指定的独立 profile 可通过完整启动器路径运行。旧安装记录和文件继续在原位置可用，旧安装目录设置会转换为统一根。

Windows 重装时可复用同一启动器的其他构建。判定只忽略内置启动器中已定位的 PE 链接时间戳、调试目录时间戳和 PDB 标识及修订号。其余字节必须一致。遇到不同程序或重解析点时，安装报告冲突，卸载保留该文件。

安装检查签名、到期时间、索引序号、运行时、ZIP 长度与 SHA-256，并逐项核对清单。ZIP 在激活前清理。同一卷内的暂存目录通过一次重命名发布，安装记录与载荷一起激活。该阶段开放原生安装，更新和卸载待后续验收。

ZIP 由 AutoGet 的进程内下载库获取。库从经批准的 HTTPS 跳转目标验证 Range 和强 ETag，并在条件允许时使用最多四个分块请求，否则回退到单流。AutoMan 提供签名声明的归档长度和 SHA-256、HTTPS 跳转限制与代理策略，下载端校验完成后再解包并校验逐文件清单。

交互式 `auto install <app>` 使用终端选单和确认卡。下载进度显示已接收字节、文件大小、速度和预计剩余时间，终端不支持动态刷新的场景按阶段输出。成功和失败用文本展示，`--format json` 和结构化子命令保留 `auto.install/1`。

AutoPacs 的索引、安装包、补丁和分段请求共用 AutoGet 的 Omega 代理规则，Auto Store 和 `auto install` 都通过这一入口下载。在 AutoScape 的 Zero Omega 中选择并保存自动切换模式，将 `github.com` 和 `*.githubusercontent.com` 指向本地代理，默认选择直连，即可让 GitHub Release 及其跳转后的附件走代理，`pacs.auto-lang.cn` 直连。每次创建下载客户端时读取当前模式，每次跳转时按新目标域名重新匹配。仅允许本地回环的测试请求始终直连。

配置文件名为 `zero-omega.json`。配置目录优先使用 `AUTO_OMEGA_HOME`，其次使用 `AUTOSCAPE_HOME`，默认是 `~/.config/autoos/apps/autoscape`。显式选择直连时忽略环境代理。配置损坏时返回错误，避免意外绕过代理。配置缺失或选择系统模式时，沿用 `HTTPS_PROXY`、`ALL_PROXY`、`NO_PROXY` 和系统代理。若 v2rayN 的本地 HTTP 监听端口为 10809，可在当前 PowerShell 设置 `$env:HTTPS_PROXY = 'http://127.0.0.1:10809'`。

## 8. 验证锚点

- `cargo nextest run -p auto-man-install`：`tests/core.rs`（假 provider，
  目录/状态分离、未知输入、stale 预览、幂等、锁、失败、恢复、损坏记录）、
  `tests/nix_adapter.rs`（脚本化 `fake-host`，argv 形状与回读规则；**不是**
  真 Nix 门）。
- `cargo tcore` 中的 `plan006_install_cli`：真实 `auto` 进程走完
  catalog/plan/submit/task，双进程同 key，`auto env install` 路由保持。
- `fake-host` 由常规测试构建产出（`cargo build -p auto-man-install --bin
  fake-host`），测试内不编译；缺失即具名准备失败。

## 9. r7 实测闭合边界（PLAN-006 / D03，2026-12-17）

- **双格式目录兼容（`catalog.rs` / `contract.rs`）**：同时支持 `autonix.software-catalog/v1`（Aunix 目标盘 `/etc/autonix/software-catalog.json` 默认发现）与原 `auto-install-catalog/1`，保留 `Scope::System` 只读隔离及拒绝码：`unsupported_action`（如只读项 `install`）、`not_managed`（系统托管项 `firefox` `uninstall`）、`unknown_id`（不在目录项）。
- **已合入验证**：Windows `auto-man-install` 全套（lib 3/3、core 16/16、nix_adapter 6/6、winget_adapter 5/5）+ `plan006_install_cli` 7/7 + `cmd_install::tests` 3/3；Aunix 26.05 真机 Nix 2.34.9 用户 profile 全生命周期与目标盘 50 条目目录实测全部通过；[auto-os-distro software-baseline](../../../../auto-os-distro/docs/specs/software-baseline.md) 同步记入 SD-02 只读目录边界。
- **仍留待后续计划**：WinGet 真实写入生命周期与 Windows 双入口（PLAN-008 T-02/T-03、PLAN-007）；`auto-pacs` Windows x64 正式签名渠道（`https://pacs.auto-lang.cn/v1/stable/index.json`，`key_id: official-20261223`）安装链路已由 AutoPacs PLAN-002 r6 验证（原生更新/卸载、独立裸机 Windows 发行验证、S2 套件与系统级安装由后续计划维护）。
