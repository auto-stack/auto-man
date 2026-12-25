# PLAN-010 复审记录 · Auto Store 首装服务与 AutoPacs 联调

- **计划**：[PLAN-010](../plans/010-store-install-service.md)
- **规范**：[docs/specs/software/install-ui.md](../specs/software/install-ui.md)（SD-01，active）
- **复审范围**：`review_scope: internal`（Linux/ARM64 服务范围；Windows x64 验收项未完成，最终复审尚未通过）
- **复审身份与边界**：独立 general-purpose 复审上下文（独立于实现会话）两轮审查 `132fdde` 与聚焦复审 `42aa359`；合并会话复核落地树与文档。复审主机为 Spark Linux 11 aarch64（`spark-805f`），无 Windows x64 runner。
- **工作树/分支/基线**：`.wt/man-010/auto-man`，`codex/plan-010-store-install-service`，基线 `ebd8e24`
- **复审提交**：`42aa359`（实现提交 `132fdde` + 聚焦修复 `42aa359`；后续仅文档提交）
- **依赖身份**：auto-lang `873546c504`、auto-get `0b49579`、auto-ui `5245b313`、auto-web `f5ea253`；AutoPacs 参考 `1a84901`
- **工具链**：rustc/cargo `1.100.1`，cargo-nextest `0.9.154`
- **复审记录修订**：PLAN-010 r2（平台分工见计划 §9/§10）

## 1. 验收标准核查（AC-01～AC-06）

| ID | 判定 | 证据 |
|---|---|---|
| AC-01（V-01、V-02） | **pass（Linux 宿主行为）** | `plan010_store_host.rs`：`v01_trusted_launcher_non_default_port_and_header_auth`（0.069 s）真实宿主非默认端口/健康/新 Bearer+`interface_version` GET/旧 `cred` GET/冲突 400/错误版本 400/非法端口/占用端口无连接；`v02_fragmented_requests_query_decoding_and_auth_refusals`（0.084 s）分片 UTF-8 头与 JSON、表单解码、零匹配、迟到响应、截断/长度/编码边界、强制鉴权拒绝零 `backend_call_count`；`script-fixture.json` 11 项 `ok:true`。Store 客户端栈与启动方注入仍按 W-04 交接。 |
| AC-02（V-03、V-04） | **blocked / Windows x64 pending** | V-04 本机通过：`v04_slow_request_does_not_block_health_and_failure_recovers`（2.422 s，慢目录期间健康 200、失败结构化、恢复、阻塞工作线程 panic 有界 + 日志）、`v04_signed_fixture_queries_and_bad_signature_expiry_rejection`（0.026 s，签名有效查询/映射字段、损坏签名与过期夹具 400、无任务/清单变化）、`request_read_timeout_is_bounded`（5.012 s）。V-03 正式 HTTPS 目录只读需 Windows x64（`--mode stable-readonly` 在本机明确 fail-closed），交接 W-01；未以离线夹具冒充 V-03。 |
| AC-03（V-05、V-06） | **blocked / Windows x64 pending** | 本机通过：`v05_offline_signed_zip_fixture_installs_and_reads_back`（0.029 s，生产 PacsProvider 签名索引、ZIP 长度/SHA-256/清单/激活/收据/inventory）、`v05_cli_and_host_share_task_store_and_inventory`（0.321 s，真实宿主+Core CLI+同 profile/任务/inventory/关闭客户端后完成）、`v06_idempotency_revision_interleaving_and_retry`（0.351 s，同键重复/冲突、目录修订、确定性 gate 交错、可重试失败重试仅预览后确认成功、成功/不可重试拒绝）、`v06_state_token_change_and_plan_expiry_over_http`（0.025 s，状态令牌 409 与 `plan_expired` 原 500 映射）。真实 Windows x64 AutoPacs 双 ID 主机+CLI 安装/重试交接 W-02。 |
| AC-04（V-07） | **blocked / Windows x64 pending** | 本机回归：`plan007_install_ui` 8/8、`plan008_windows_winget` 4/4、`plan010_store_host` 10/10（合计 22/22，5.012 s）；`auto-man-install` 40/40（0.536 s）；Core `plan006_install_cli` 7/7（0.515 s）；`plan002_pacs_cli` 非 Windows 0 tests。SD-01 §1–§5 与去凭据启动/成功/拒绝样例已落地。Windows 002/008 与 PATH/安装目录核对交接 W-03。 |
| AC-05（review） | **internal pass / final blocked** | 两轮独立复审确认本机服务范围无未关闭阻塞代码缺陷；可修复发现均已修复并复验（见 §2）。Windows x64 项未完成，不构成最终复审通过。 |
| AC-06（merge） | **partial / archive pending** | 实现提交 `132fdde`、`42aa359` 已在线性默认分支；SD-01 canonical 核对；路线/设计链接指向执行中的计划；专树与 owned scratch 已清理；因 Windows x64 验收缺口未归档。 |

## 2. 发现与关闭情况

1. **已关闭 · 交错测试不具确定性**：`v06_idempotency_revision_interleaving_and_retry` 改为 provider 首次执行 gate，断言首个 drive 活跃且第二个提交在锁后等待，随后放行并验证两者成功（0.351 s）。
2. **已关闭 · 陈旧 UI 搜索缓存误拒新预览**：`preview_plan` 写入当前 `catalog_revision`；新增 `ui_search_cache_does_not_reject_a_newer_preview`（0.046 s）验证 rev-1 搜索→rev-2 目录→新预览提交成功。
3. **已关闭 · 计划过期/状态令牌 HTTP 覆盖**：新增 `v06_state_token_change_and_plan_expiry_over_http`；明确 `plan_expired` 保持既有 500 映射；新增 5 s 读取超时用例；SD-01 §4.3 注记。
4. **已关闭 · 签名夹具平台映射覆盖弱**：`fixture_artifact` 使用当前宿主 os/arch，测试断言 mapping 字段与平台对应 availability/actions；Linux 为 `unsupported/platform_unsupported`，Windows x64 为 `supported/install`。
5. **已关闭 · 既有回归与交接样例**：`winget.rs` 仅 `cfg(not(windows))` 归一 POSIX 低字节 exit code，使 `plan008_windows_winget` 4/4 在 Linux 通过（Windows 行为不变）；`fake-host` 搜索兼容 Cargo 1.100 构建布局；SD-01 §5 增加去凭据 Store 启动/成功/拒绝样例。
6. **保持交接 · Windows x64 在线与真实安装验收**：V-03、V-05/V-06 真实 AutoPacs 主机+CLI、V-07 Windows 002/008 与 PATH/安装目录、Store 001 客户端栈/窗口无法在本机执行，按计划 §10 W-01～W-04 交接，未伪造通过。
7. **低风险备注**：非 Windows 的 `WingetProvider` 若被指向其他可执行文件，小退出码 16/21/42 会被归一为 WinGet HRESULT；该适配只用于跨平台 fake-host 回归，Windows 路径不受影响。后台驱动 `ProfileBusy` 等非 panic 错误会记录日志并将任务留在存储中等待下一次驱动（既有语义）。

## 3. 检查与测量

- `nextest-ui.log`（r02，SHA-256 `a0ff3132…`）：3 个 UI 测试二进制 22/22 通过，总 5.012 s；逐例时间见计划 §9。
- `nextest-install.log`（r02，`4e7d8591…`）：40/40，0.536 s。
- `nextest-core.log`（r02，`033f170d…`）：plan006 7/7，0.515 s；plan002 0 tests（非 Windows）。
- `script-fixture.json`（r02，`a8a1d77d…`）：`ok:true`，11 检查；`stable-readonly`/`network-fault` 在本机 exit 1 并记录平台要求。

## 4. 文档增量

- `docs/specs/software/install-ui.md`：标题/状态更新为 PLAN-007 + PLAN-010 SD-01；§1.4 写操作与后台；§2.3/2.4 共享状态与 `retry` 双权限/可重试条件；新增 §4 回环 HTTP 宿主（启动与健康、策略与身份、请求边界/解码/错误映射、同步隔离、持久任务与重试、CLI 共享状态）；新增 §5 去凭据联调样例。
- 设计/路线状态与归档交接链接由合并在 `docs/design/auto-install-product.md` 与 `docs/roadmaps/auto-install-roadmap.md` 更新。

## 5. 结论与待办

Linux/ARM64 服务范围 **internal pass**：无未关闭阻塞代码缺陷，AC-01 通过，AC-02/03/04 本机可验证部分通过且有逐项证据。Windows x64 专属验收项（W-01～W-04）尚未执行，**最终复审/归档未通过**；计划保持 `executing`，待 Windows x64 验收主机补齐证据后重新复审并归档。合并清理已完成，无需重复执行。
