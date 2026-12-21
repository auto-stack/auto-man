# PLAN-008 冻结复审记录 · Windows 原生安装与 FeaturePack

- **计划**：[PLAN-008](../plans/archived/008-install-windows-winget.md)
- **被审提交**：`ac0348b1c73d81541523ed13493fd98467a01434`（分支 `codex/plan-008-winget-provider`，基于 `master@e9602e0`）
- **日期**：2026-12-21
- **结论**：**pass（可合入归档）**

## 1. 验收标准核对（AC-01～AC-06）

| AC | 核对证据 | 结论 |
|---|---|---|
| AC-01 | 真机 Windows 10.0.26200 + `winget v1.30.320`：`auto.exe` 安装 `jqlang.jq` 1.8.1（33.42 s，`jq-1.8.1` 实跑，`managed`，`--source winget`），经 `auto-install-ui-host.exe` 共享回读同一 `job_008b47007c54bb45b1ec5c99001c00d5`；升级至 1.8.2（`jq-1.8.2` 实跑，`managed`）；卸载（1.8 s）后 `winget list` 退出 `-1978335212`，`user-data/sample.json` SHA-256 逐字节一致（`BAF2C364…7952B8`）。 | **pass** |
| AC-02 | `winget.rs` 全链路透传 `--source`，新增 `EXIT_MULTIPLE_MATCHES` / `EXIT_NO_APPLICABLE_INSTALLER` / `EXIT_REQUIRES_ADMIN`，`resolve` 拒绝 `scope != user`；`plan008_windows_winget` 覆盖缺失、仅机器、多源歧义、外部只读、过期预览与鉴权拒绝。真机核验缺 `winget.exe` → `provider_unavailable`，`sys-only` → HTTP `403 not_managed`，错 `scope` → HTTP `403 unsupported_scope`。 | **pass** |
| AC-03 | `auto.exe`、`auto-install-ui-host.exe` 与 `installfp 0.1.0`（`packaging/windows/autonix-install-windows.json`）共享同一 `AUTO_INSTALL_STATE_DIR` 与任务 ID；修复 E2E 实测发现的 `http_host.rs` HTTP 状态码缺陷（`Code::NotManaged` / `Code::UnsupportedScope` 从 `500` 改为 `403`）；新增 `POST /api/retry`。只读调用与错版本 `auto.install/99` 均在接触 `InstallService` 前拒绝（`backend_call_count` 不变）；并发提交命中 `ProfileLock`（`409`），稳态幂等重放返回 `200 existing`。 | **pass** |
| AC-04 | `desired_met` 强制更新后注册表版本与更新前不同；`plan008_windows_winget::v04` 覆盖中断安装恢复（`managed` 升格）、中断更新外部改版判 `interrupted`、中断卸载不自动重放、同版退出 0 判 `failed`。真机宿主停止后在途 `winget` 升级 1.8.2 完成，经 `auto.exe install run` 按实际注册表对账为 `succeeded`（`recovered: true`，`1.8.2`）。 | **pass** |
| AC-05 | 冻结提交 `ac0348b1`：`cargo check --locked --offline -p auto` rc 0；`cargo test --locked --offline -p auto-man-install -p auto-man-install-ui -- --test-threads=1` **47/47 PASS**；`git diff master --stat` 仅含本案 6 文件（+905/-78）；`auto-man-install` 零 UI 依赖；`winget list --id jqlang.jq -e --scope user` 退出 `-1978335212`；零残留进程。 | **pass** |
| AC-06 | 线形 ff-only 合入、归档至 `docs/plans/archived/008-install-windows-winget.md`、规范 `install-windows.md` 同步为 active、仅清理 `.wt/man-008/*` 与 `plan-artifacts/plan-008/auto-man/`（保留 `autopub/`、`t01/` 及 `master` 他人未提交文档）。 | 待 T-07 执行 |

## 2. 告警、依赖与诚实披露

- **编译器告警**：本案修改文件零新增告警；保留 1 条来自 PLAN-007 的既有未使用导入告警（`crates/auto-man-install-ui/src/lib.rs:17-18` `Interface`、`SCHEMA_VERSION`），本案未越界修改。
- **依赖红线**：`Cargo.lock` 零修改；`cargo tree --locked --offline -p auto-man-install` 仅含 `serde`、`serde_json`、`thiserror`、`windows-sys`，零 UI 依赖。
- **D05-W 交接**：`UI-278` 已核 Windows 宿主与焦点，本案闭合 WinGet 独立与嵌入入口、身份拒绝、同一任务、中断恢复与用户数据保护。
- **运行账户披露**：真机验证在当前 Windows 开发账户（`10.0.26200`）隔离 `AUTO_INSTALL_STATE_DIR` 下执行，未另建独立本地测试账户；`jqlang.jq` 在验收前后均为未安装态。
