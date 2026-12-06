# PLAN-006 阶段报告 · `auto install` CLI、共享任务与 WinGet 适配

> 计划：[PLAN-006 r6](../plans/006-install-cli-and-nix-provider.md) · 交付合同：
> [`docs/specs/software/install-provider.md`](../specs/software/install-provider.md)、
> [`install-windows.md`](../specs/software/install-windows.md) ·
> 日期：2026-12-06 · 结论：**阶段 pass（`review_scope: phase`），已范围受限合入；计划仍在执行，未归档**

本报告是 PLAN-006 的 T-08 阶段复审及其合入记录，不是最终复审。最终复审（AC-09）
要等工作全部完成；Nix 部分仍受 AutoOS PLAN-088 阻塞。

## 范围

| 范围内（本报告覆盖） | 范围外（保留受阻，不计入本结论） |
|---|---|
| `auto install` CLI 路由与 `auto env install` 兼容 | Nix 适配的真实安装/升级/卸载（T-01/T-03/T-06） |
| `auto.install/1` 契约：catalog/inventory/plan/submit/task、错误码 | 带 Nix 适配的 Core `auto` 交付与 profile 发现（T-05） |
| 持久任务、原子 `tasks.json`、跨进程 profile 锁、幂等 | SD-02（等 088 交付） |
| 进程调用与输出上限 | AC-02 及 AC-01/03/05/06 中依赖真实 Nix 的部分 |
| WinGet 适配与 Win32 注册表回读 | |
| SD-03（`install-provider.md`、`install-windows.md`） | |

`nix.rs` 与 `tests/nix_adapter.rs` 随代码一并合入（契约需要一个提供方实现，Core 测试
用假宿主走它），但只经过假宿主验证，本报告不对它作真安装结论。

## 复审身份与基线

- 复审者：独立只读复审（与实现会话分离的上下文，两轮）+ 实现会话的 SD-03 核对。
  不是计划指定的最终复审人；阶段结论不替代 T-08 最终复审。
- 工作树 `D:/autostack/.wt/man-006/auto-man`，分支 `codex/plan-006-install-cli`，
  基线 master `59f8edd`。
- 第 1 轮 `reviewed_commit`：`eb3bc6f`（= `f833a31` 合入 master `59f8edd`，仅 `Cargo.lock` 自动合并）。
- 第 2 轮 `reviewed_commit`：`c8c4398`（修复提交），随后 `840952e`（仅两处测试缩进）。
- 合入形态：rebase 到 master 后的线性提交，末端 `ddce5ab`（本报告提交之前）。rebase 前后树哈希相同
  （`git rev-parse HEAD^{tree}` 一致），因此下述证据对合入提交原样有效。

## 发现与处理

| # | 级别 | 位置 | 发现 | 处理 |
|---|---|---|---|---|
| R1-1 | 中 | `service.rs` `with_providers` | 状态目录建不出来时 `expect` panic；`InstallService::open` 永不返回 `Err`，CLI 的错误分支不可达。重放：`AUTO_INSTALL_STATE_DIR` 指向父路径是文件的目录，`auto install tasks` 输出 panic 而非契约文档 | 已修（第 2 轮）：`with_providers` 返回 `Result`，CLI 回 `read_failed`、退出 1 |
| R1-2 | 低 | `cmd_install.rs` `usage`、`install-provider.md` | 用法错误的 `code` 是 `invalid_argument`，不在 `Code` 枚举与规范清单里 | 已修：枚举新增 `InvalidArgument`（加法变更，仓内无对 `Code` 的穷举匹配），规范清单补上并注明退出 2 |
| R1-3 | 低 | `winget.rs` `read_registry` | 重复的文档注释 | 已修 |

第 2 轮确认：范围内生产代码不再有外部条件触发的 panic 路径（状态目录不可写、计划文件
不可删、锁文件打不开均为 `read_failed`）；用法错误在构造服务之前返回，不读目录、不写任何东西。

### 未处理、不阻塞合入的备注

| 位置 | 备注 | 归属 |
|---|---|---|
| `main.rs` 两个结构性用法分支（子命令与应用同时给出／都不给） | 输出纯文本、无契约文档；规范的“出错时输出文档”对这两处说得过满 | 契约负责人（T-07） |
| `tests/winget_adapter.rs` `winget_real_registry_is_readable_on_this_machine` | 依赖本机真实注册表有机器级已装项，不是夹具 | PLAN-008 |
| `store.rs` | 崩溃在写入中途会遗留 `tasks.tmp-<pid>`，无清理 | 后续（T-03 恢复联验时可一并处理） |
| `service.rs` `catalog_view` | 把全部映射交给第一个条目的提供方；仅在宿主只注册一个适配器时正确（CLI 默认满足） | 嵌入式宿主接入 007 时处理 |
| `service.rs` `submit` | 命中幂等键但所指计划已不存在/过期时冲突检查为空，返回 `Existing` 而非 `plan_unknown` | 契约负责人 |
| `winget.rs` | 目录 `package_id` 进入 argv，无前导 `-` 守卫（可信目录信任域内） | 可选加固 |
| `crates/auto` | `auto ape` 的 feature 门控来自 master（PLAN-1214），需其负责人确认 | PLAN-1214 |

## 验收映射（范围内部分）

| AC | 范围内结论 | 证据 |
|---|---|---|
| AC-01 | 部分 | `v01_catalog_state_and_capabilities_are_separate`、`v01_unknown_and_invalid_input_is_rejected_before_any_provider_call`、`v01_failed_read_is_an_error_not_an_empty_list`。“消费 088 同源 schema”未验证 |
| AC-03 | 仅 argv 一项 | 复审确认全部宿主调用为结构化 argv、无 shell；用户输入的 id 只作目录键。Nix profile 写入范围未验证 |
| AC-04 | 部分 | `v04_profile_lock_serializes_writers_across_threads`、`v04_two_processes_one_key_one_task`、`v04_stale_plan_is_state_changed_and_writes_nothing`、`v04_expired_preview_is_refused`、`v08_same_key_across_fresh_previews_names_the_first_task`、`v08_a_busy_worker_leaves_the_stored_task_waiting`。Nix 事务联验待 T-03 |
| AC-05 | 部分 | `v05_interrupted_work_is_settled_from_actual_state`、`v06_damaged_records_are_never_read_as_empty`（假提供方）。真实宿主中断待 T-06 |
| AC-07 | 部分 | `v07_core_auto_install_reports_versioned_documents`、`v07_lifecycle_through_the_real_binary`、`v07_unknown_id_and_unreadable_host_never_write`、`v07_env_install_keeps_the_configuration_file_route`、`nix_unavailable_binary_disables_writes_with_a_reason`。预编译 `auto` 与 profile 发现待 T-05 |
| AC-08 | 部分 | SD-03 已交付并与实现核对（错误码清单与 `Code` 一致）；case 时长见下。真实 CLI 门待 T-06 |
| AC-09 | 未关闭 | 本报告为阶段复审；最终复审待工作完成 |
| AC-10 | 部分 | 范围受限合入完成；归档与清理待计划完成 |

AC-02、SD-01（仅假宿主验证）、SD-02 不在本报告范围内。

## 验证（本树实测，日志在 `plan-artifacts/plan-006/auto-man/`）

| 轮次 | 提交 | `cargo nextest run -p auto-man-install` | `cargo tcore` | Full `cargo check -p auto` |
|---|---|---|---|---|
| 合入 master 后 | `eb3bc6f` | 24/24（0.94 s） | 34 通过/1 跳过（2.08 s） | — |
| 修复后 | `c8c4398` | 见下行 | 35 通过/1 跳过（1.79 s） | 通过 |
| 缩进修正后 | `840952e`（= 合入树） | 25/25（1.85 s） | 沿用上一行（差异仅两处测试缩进） | 沿用上一行 |

三轮均在机器上无其他编译/测试进程时运行（先等待，未终止他人进程）。

| 新 case | 行为与判据 | 实测秒 | 结果 |
|---|---|---|---|
| service::settle_tests::an_uncreatable_state_dir_is_an_error_not_a_panic | 父路径是文件 → `Err(read_failed)`，不 panic | 0.09 | pass |
| auto::plan006_install_cli::v08_bad_arguments_and_unusable_state_dir_answer_in_contract | 未知 op → 退出 2 + `invalid_argument`；状态目录不可建 → 退出 1 + `read_failed`，stderr 无 panic | 1.06 | pass |

两个 case 在修复前都会失败（第 1 个触发 `expect`，第 2 个解析不到 stderr 文档）。

## 合入记录

- 范围受限合入：CLI、契约、任务/锁、进程调用、WinGet 适配、SD-03，以及 Nix 适配的
  假宿主实现。用户于 2026-12-06 明确授权“现在做范围受限的复审并合入”。
- 未做：计划归档、工作树与分支清理（计划仍在执行，T-01/T-03/T-05/T-06/T-07 与最终
  T-08/T-09 未完成）。
- PLAN-008 的真实 WinGet 生命周期样本（T-02 门）在此合入之后执行，结果记入 PLAN-008。
