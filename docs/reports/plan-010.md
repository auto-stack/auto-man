# PLAN-010 交付报告 · Auto Store 首装服务与 AutoPacs 联调

- **计划**：[PLAN-010](../plans/010-store-install-service.md)（r2，executing，待 Windows x64 验收）
- **复审**：[docs/reviews/plan-010.md](../reviews/plan-010.md)（`review_scope: internal`，Linux/ARM64 服务范围通过；最终复审待 Windows x64）
- **规范**：[docs/specs/software/install-ui.md](../specs/software/install-ui.md)（SD-01，active）
- **实现提交**：`132fdde`、`42aa359`（基线 `ebd8e24`）
- **日期**：2026-12-25（Spark，Linux 11 aarch64）

## 交付内容

- **宿主与 HTTP 边界（`crates/auto-man-install-ui`）**：`http_host.rs` 按完整 HTTP/1.1 请求解析（头 ≤16 KiB、JSON 正文 ≤1 MiB、读取超时 5 s），完整 UTF-8 校验、`Content-Length` 长度校验、截断/超界/无效编码拒绝、查询表单单次解码（`+`/`%20`、`%2B`）、Bearer + `interface_version` 与旧 `cred` 双兼容且冲突拒绝；所有可能阻塞的会话调用经 `spawn_blocking` 隔离，HTTP 保持异步，阻塞 worker panic/取消转为有界 `provider_failed`；`main.rs` 严格解析 `AUTO_INSTALL_PORT`（拒绝 0/非法值）并在绑定后记录实际回环地址。
- **身份、重试与后台任务**：`lib.rs` 将预览写入 UI 目录缓存、`retry_task` 先校验 `retry`+`plan` 双权限；`service.rs` 仅允许可重试失败/中断任务生成新预览；`DriverGate` 修复旧任务完成与下一任务入队交错时的漏驱动，后台驱动记录 panic/非 panic 错误。
- **测试与脚本**：`crates/auto-man-install-ui/tests/plan010_store_host.rs`（V-01/V-02/V-04/V-05/V-06 覆盖，含确定性交错 gate、状态令牌/过期、5 s 超时、离线签名 ZIP 生产路径、真实宿主+Core CLI 同 profile）与 `scripts/test-store-host.py`（`fixture`、`stable-readonly`、`network-fault`）。
- **规范与样例**：`docs/specs/software/install-ui.md` §1–§5；§4 回环 HTTP 宿主合同，§5 去凭据启动/成功/拒绝样例，供 Store 001 消费。
- **兼容性微调**：`winget.rs` 仅 `cfg(not(windows))` 归一 fake-host POSIX 低字节退出码；Windows 行为不变。`plan008_windows_winget` 的 fake-host 查找兼容 Cargo 1.100 构建布局。

## 验证结果（2026-12-25 · Spark Linux 11 aarch64 · rustc/cargo 1.100.1）

| 范围 | 命令 | 结果 | 耗时 |
|---|---|---|---|
| UI 测试（plan007+plan008+plan010） | `cargo nextest run --locked --offline -p auto-man-install-ui --test plan007_install_ui --test plan008_windows_winget --test plan010_store_host` | **22/22 通过** | 5.012 s |
| 安装核心 | `cargo nextest run --locked --offline -p auto-man-install` | **40/40 通过** | 0.536 s |
| Core CLI | `cargo nextest run --locked --offline --manifest-path core/Cargo.toml -p auto --no-default-features --features core --test plan006_install_cli --test plan002_pacs_cli` | plan006 **7/7**；plan002 0（非 Windows） | 0.515 s |
| 宿主脚本 fixture | `python3 scripts/test-store-host.py --host target/debug/auto-install-ui-host --mode fixture` | **exit 0，11 项检查** | <1 s |
| 宿主脚本在线/故障 | `--mode stable-readonly` / `--mode network-fault` | 本机 exit 1（明确要求 Windows x64） | — |

plan010 逐例（nextest r02）：V-01 0.069 s、V-02 0.084 s、V-04 signed 0.026 s、V-04 slow/panic 2.422 s、V-05 离线 ZIP 0.029 s、V-05 CLI+host 0.321 s、V-06 idempotency/interleave/retry 0.351 s、V-06 state/expiry 0.025 s、UI cache 0.046 s、读取超时 5.012 s（≤10 s/例）。原始日志与哈希记录于计划 §9；owned scratch 已按 T-08 清理。

## 交接与剩余范围（Windows x64）

本案在 Spark 完成服务/宿主/规范/夹具与共享状态交付；以下 Windows x64 项未在本机执行，按计划 §10 交接，**不声称全平台验收通过**：

- **W-01 · V-03**：Windows x64 隔离 profile（仅 `pacs-trust.json`）运行 `test-store-host.py --mode stable-readonly`，host+Core CLI 同快照查询/预览 auto-scape，HTTP 200 无任务。
- **W-02 · V-05/V-06**：Windows x64 运行 `python scripts/test-store-host.py --host <host> --auto <auto> --mode real-install`（内置离线 Ed25519 签名索引与独立 ZIP），先 CLI 安装 `auto-scape`，再经宿主预览/提交 `auto-edit`；断线重连回读任务/清单/文件/启动器，并验证重复/冲突/修订/交错/可重试失败重试及 PATH/真实安装根快照。
- **W-03 · V-07**：Windows x64 `plan008_windows_winget`、Core `plan002_pacs_cli` 与 PATH/安装目录无变化核对。
- **W-04 · Store 001**：按 SD-01 §5 由受信启动方注入地址/凭据，核对 Store 客户端栈请求头、确认前不安装、关窗重连回读。

## 当前状态与清理

- 计划保持 [010-store-install-service.md](../plans/010-store-install-service.md)（`executing`，4/8 已勾选）；**未归档**，原因是 AC-02/AC-03/AC-04 的 Windows x64 验收证据尚未取得，且未取得用户明确确认仅接受 Linux/ARM64 范围。
- 路线/设计链接指向进行中的计划；Windows x64 W-01～W-04 为待办交接项。
- 工作树 `.wt/man-010/auto-man`、分支 `codex/plan-010-store-install-service`、owned scratch `plan-artifacts/plan-010` 已清理，清理回执见计划 §9 T-08。
