# PLAN-010 交付报告 · Auto Store 首装服务与 AutoPacs 联调

- **计划**：[PLAN-010](../plans/archived/010-store-install-service.md)（r3，**archived，8/8**）
- **复审**：[docs/reviews/plan-010.md](../reviews/plan-010.md)（`review_scope: final`，**pass**）
- **规范**：[docs/specs/software/install-ui.md](../specs/software/install-ui.md)（SD-01，active）
- **实现提交**：`132fdde`、`42aa359`、`c766b08`、`647d8e2`（基线 `ebd8e24`）
- **日期**：2026-12-25（主机：Spark Linux 11 aarch64 + QEMU Windows Server 2022 x64 验收）

## 1. 交付内容

- **宿主与 HTTP 边界（`crates/auto-man-install-ui`）**：`http_host.rs` 按完整 HTTP/1.1 请求解析（头 ≤16 KiB、JSON 正文 ≤1 MiB、读取超时 5 s），完整 UTF-8/`Content-Length` 校验、截断/超界/长度不符/无效编码拒绝、查询表单单次解码（`+`/`%20` 空格、`%2B` 字面 `+`）、Bearer+`interface_version` 与旧 `cred` 双兼容及冲突拒绝；所有可能阻塞的会话调用经 `spawn_blocking` 隔离，HTTP 保持异步，阻塞 worker panic/取消转为有界 `provider_failed`；`main.rs` 严格解析 `AUTO_INSTALL_PORT`（拒绝 0/非法值）并在绑定后记录实际回环地址。
- **身份、重试与后台任务**：`lib.rs` 预览写入当前目录修订缓存、`retry_task` 先校验 `retry`+`plan` 双权限；`service.rs` 仅允许可重试失败/中断任务重新预览；`DriverGate` 修复旧任务完成与下一任务入队交错的漏驱动，后台驱动记录 panic/非 panic 错误。
- **兼容性修复**：`registry_win.rs` 对全新 profile 缺少 `HKCU\...\Uninstall` 视为空列表而非 `read_failed`（HKLM 仍严格）；`winget.rs` 仅 `cfg(not(windows))` 归一 fake-host POSIX 低字节退出码；`plan008` fake-host 查找兼容 Cargo 1.100 布局。
- **测试与脚本**：`crates/auto-man-install-ui/tests/plan010_store_host.rs`（V-01/V-02/V-04/V-05/V-06，含确定性交错、状态令牌/过期、5 s 超时、离线签名 ZIP、真实宿主+CLI 共享 profile）与 `scripts/test-store-host.py`（`fixture`、`stable-readonly`、`network-fault`、`real-install`；V-03 优先 `auto-scape` 并在运行时不满足时回退可用官方 ID）。
- **规范与样例**：`docs/specs/software/install-ui.md` §1–§5；§4 回环 HTTP 宿主合同、§5 去凭据启动/成功/拒绝样例，供 Store 001 消费。

## 2. Windows x64 实测结果（2026-12-25）

主机：QEMU 8.2.2 TCG（`-machine pc -accel tcg -cpu Haswell-noTSX -smp 1 -m 8192`）运行干净安装的 Windows Server 2022 Standard Evaluation x64 10.0.20348；普通本地用户 `tester`（Users 组）；隔离 `AUTO_INSTALL_STATE_DIR`/`LOCALAPPDATA` 与临时 profile；Python 3.12.8 embeddable amd64；全部 Windows 二进制交叉编译自 `647d8e2`（rustc 1.100.1，`x86_64-pc-windows-gnu` + mingw-w64 13.2）。最终结果 `results-windows-final.json` SHA-256 `7ca959a5783b002949362b849f33c86a5018bed89fbc8305a7245c4a815de22f`。

| 用例 | 结果 | 耗时 | 关键核验 |
|---|---|---:|---|
| W-01 · V-03 `stable-readonly` | rc 0 / `ok:true` | 17.125 s | 正式 `https://pacs.auto-lang.cn/v1/stable/index.json` 快照 `no-host-catalog:pacs-stable-2-a7f784…1478d`；host 与 Core CLI 同快照预览 `auto-edit` 0.5.1、17,204,564 字节、同 target/provider/source/scope/path；HTTP 200、无任务；`auto-scape` 因 Server Core 缺 WebView2 被跳过（`skipped_candidates:["auto-scape"]`） |
| W-02 · V-05/V-06 `real-install` | rc 0 / `ok:true` | 50.167 s | CLI 安装 `auto-scape` 0.1.0；host 预览/提交 `auto-edit` 0.5.1；共享 task/inventory/安装根/文件/启动器；断线重连同一任务；重复键 `existing`；同键异目标 `idempotency_conflict`；修订变化 `state_changed`；两份交错任务完成；可重试失败→预览未提交→确认成功 0.2.0 且既有应用不变；成功任务重试拒绝；host 存活、host/CLI 任务集一致 |
| V-04 `network-fault` | rc 0 / `ok:true` | 6.064 s | 慢目录期间 health 0.0158 s 返回；故障返回 500 `provider_unavailable` 结构化错误；host 存活；同一 host 恢复正式快照；CLI 经代理读回 |
| W-03 · plan007 `install_ui` | 8/8 rc 0 | 6.767 s | 既有 UI 会话/FeaturePack/打包契约回归 |
| W-03 · plan008 `windows_winget` | 4/4 rc 0 | 15.922 s | WinGet 适配/双入口/中断恢复/Windows 打包契约回归 |
| W-03 · plan010 `store_host` | 10/10 rc 0 | 29.702 s | 本案 V-01/V-02/V-04/V-05/V-06 + 超时/缓存/状态令牌/过期；Windows 下签名夹具 availability/actions 与离线 ZIP 激活通过 |
| W-03 · Core `plan002_pacs_cli` | 4/4 rc 0 | 50.601 s | 真实 Core CLI 签名索引/ZIP 生命周期、并发幂等、损坏包与崩溃恢复 |
| PATH / 真实安装目录 | 不变 | — | `path_unchanged:true`、`root_unchanged:true`（用户 PATH 与真实 `%LOCALAPPDATA%\auto` 快照完全一致） |

**W-04 · Store 客户端栈/窗口**：按 PLAN-010 §4 分工由 [Auto Store PLAN-001](../../../auto-store/docs/plans/001-store-first-install.md) 接收客户端/窗口验收；本仓交付了受信启动契约、SD-01 §5 去凭据样例与真实宿主/CLI 证据；Store 报告记录 Linux 真实 host 集成通过，其 Windows handoff 属 Store 计划。

**证据限制（如实记录）**：Windows 验收在 QEMU TCG 虚拟 Windows Server 2022 x64 普通用户上完成，不是物理桌面；Server Core 无 WebView2，V-03 采用可用官方 ID `auto-edit`，未在 VM 内执行 `auto-scape` 在线预览；真实安装 V-05/V-06 使用离线测试签名 ZIP，正式 HTTPS 目录只读已实测；Windows 交叉构建为 GNU 目标，与正式 Windows MSVC 发行产物需在发行阶段另行固定；W-04 Store 窗口由 Store 001 验收。

## 3. Linux/ARM64 验证与证据（r02）

| 范围 | 命令 | 结果 | 耗时 |
|---|---|---|---|
| UI 测试 | `cargo nextest run --locked --offline -p auto-man-install-ui --test plan007_install_ui --test plan008_windows_winget --test plan010_store_host` | 22/22 通过 | 5.012 s |
| 安装核心 | `cargo nextest run --locked --offline -p auto-man-install` | 40/40 通过 | 0.536 s |
| Core CLI | `cargo nextest run --locked --offline --manifest-path core/Cargo.toml -p auto --no-default-features --features core --test plan006_install_cli` | 7/7 通过 | 0.515 s |
| 宿主 fixture 脚本 | `python3 scripts/test-store-host.py --host target/debug/auto-install-ui-host --mode fixture` | exit 0，11 检查 | <1 s |

plan010 逐例：V-01 0.069 s、V-02 0.084 s、V-04 signed 0.026 s、V-04 slow/panic 2.422 s、V-05 离线 ZIP 0.029 s、V-05 CLI+host 0.321 s、V-06 0.351 s、V-06 state/expiry 0.025 s、UI cache 0.046 s、读取超时 5.012 s。

**二进制/输入身份**：最终 Windows 二进制 `auto-install-ui-host.exe 599deab8…`、`auto.exe 677bb5a8…`、`fake-host.exe 90b07c75…`、`plan007_install_ui.exe 9e7ae627…`、`plan008_windows_winget.exe b38758f5…`、`plan010_store_host.exe 84ac35b5…`、`plan002_pacs_cli.exe 79eb5285…`；脚本 `dd978463…`；`stable-trust.json bbade848…`。Windows 期间发现并修复全新 profile 缺 `HKCU\...\Uninstall` 误报与 V-03 可用 ID 回退，随 `647d8e2` 合入。

## 4. 归档与清理

- 计划归档：[010-store-install-service.md](../plans/archived/010-store-install-service.md)（8/8）。
- 路线/设计状态与链接随归档更新。
- 工作树 `.wt/man-010/auto-man` 与依赖树、分支 `codex/plan-010-store-install-service`、owned scratch `plan-artifacts/plan-010`（含 QEMU ISO/磁盘/临时 runner）已清理；结果摘要与哈希折叠在计划 §9、本报告与复审记录。
