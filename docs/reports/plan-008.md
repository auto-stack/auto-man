# PLAN-008 交付报告 · Windows 原生安装与 FeaturePack

- **计划**：[PLAN-008](../plans/archived/008-install-windows-winget.md)
- **复审**：[docs/reviews/plan-008.md](../reviews/plan-008.md)（**pass**）
- **规范**：[docs/specs/software/install-windows.md](../specs/software/install-windows.md)（`SD-01`，**active**）
- **实现提交**：`ac0348b1c73d81541523ed13493fd98467a01434`
- **日期**：2026-12-21

## 交付内容

- `crates/auto-man-install/src/provider/winget.rs`：全链路透传 `--source`；新增 `EXIT_MULTIPLE_MATCHES` / `EXIT_NO_APPLICABLE_INSTALLER` / `EXIT_REQUIRES_ADMIN` 常量与多源歧义拒绝；`resolve` 拒绝非 `user` 范围；`desired_met` 强制更新回读版本必须变化。
- `crates/auto-man-install/src/bin/fake-host.rs`：支持 `--source` 与 `FAKE_WINGET_AMBIGUOUS_SOURCE` / `FAKE_WINGET_MACHINE_ONLY` / `FAKE_WINGET_REQUIRES_ADMIN` / `FAKE_WINGET_SAME_VERSION` 故障注入。
- `crates/auto-man-install-ui/src/http_host.rs`：新增 `POST /api/retry`；修复真机 E2E 捕获的状态码映射缺陷（`Code::NotManaged` / `Code::UnsupportedScope` → `403 Forbidden`，原为 `500`）。
- `crates/auto-man-install-ui/tests/plan008_windows_winget.rs`：新增 4 组 Windows WinGet 集成验证。
- `packaging/windows/autonix-install-windows.json`：Windows x64 双入口与 `installfp 0.1.0` 契约清单。
- `docs/specs/software/install-windows.md`：更新为 active（r2）。

## 构建产物（`dev` profile）

| 二进制 | 字节数 | SHA-256 |
|---|---:|---|
| `auto.exe` | 88,714,752 | `78C7080F0868C732FA477F8226458492D52D19C4DDCBC5541DDA5EDAFBCE5E63` |
| `auto-install-ui-host.exe`（403 修复后） | 3,197,440 | `79714A8AAD9AF92A33FAFC867AE036D782C78403C21C1CD7B548C6662F2C084A` |

## 验证摘要

### 1. 冻结提交自动化（`ac0348b1`）

- `cargo check --locked --offline -p auto`：exit `0`。
- `cargo test --locked --offline -p auto-man-install -p auto-man-install-ui -- --test-threads=1`：**47/47 PASS（0 failed，0 ignored）**：
  - `auto-man-install`：lib `3/3`、`core` `19/19`（`1.54s`）、`nix_adapter` `8/8`（`1.83s`）、`winget_adapter` `5/5`（`1.36s`）
  - `auto-man-install-ui`：`plan007_install_ui` `8/8`（`0.45s`）、`plan008_windows_winget` `4/4`（`1.16s`）
- `cargo tree --locked --offline -p auto-man-install`：零 UI 依赖；`Cargo.lock` 零改动。

### 2. 真机 Windows 生命周期（`10.0.26200` + `winget v1.30.320` + `jqlang.jq`）

| 步骤 | 命令/入口 | 结果与关键核验 | 耗时 |
|---|---|---|---:|
| 前置检查 | `winget list --id jqlang.jq -e --scope user` | exit `-1978335212`（未安装） | <1s |
| CLI 安装 v1 | `auto.exe install jq --op install --scope user --yes` | `succeeded`，`job_008b47007c54bb45b1ec5c99001c00d5`，`managed`，`--source winget`，`jq-1.8.1` 实跑读出 `user-data-intact` | 33.42s |
| 缺失负控 | `AUTO_INSTALL_WINGET_BIN=C:\nonexistent\winget.exe` | exit `1`，`provider_unavailable` | <1s |
| 宿主共享回读 | `auto-install-ui-host.exe` `GET /api/tasks` | 命中同一 `job_008b47007c54bb45b1ec5c99001c00d5` | <1s |
| 鉴权与范围负控 | HTTP `POST /api/plan` | `fp-readonly` `403`、`auto.install/99` `400`、`sys-only` `403 not_managed`、错 `scope` `403 unsupported_scope` | <1s |
| 并发互斥与中断恢复 | 并发提交 + 宿主停后 `auto.exe install run` | 并发 `409 ProfileBusy`；在途 `winget` 升至 `1.8.2` 后对账 `job_fabebcabc219baa924847b86ed879eb9` → `succeeded`、`recovered: true`、`managed`、`1.8.2`；`jq-1.8.2` 实跑；稳态重复提交 `200 existing` | — |
| 嵌入主体卸载 | `fp-desktop` `POST /api/plan` + `/api/submit` | `succeeded`，`job_c718e8059b5ea8e0652cf883de4049f0`，`winget list` exit `-1978335212`，`winget-receipts.json` 为 `{}` | 1.80s |
| 用户数据完整性 | `user-data/sample.json` SHA-256 | 前后均为 `BAF2C3648BB92F2FAE349649F986CE9CD7069CB3747322BB0F95EC90D77952B8` | — |

### 原始日志 SHA-256（已按规则随合入清理 `plan-artifacts/plan-008/auto-man/`）

- `real-v01-v03.log`：`8E1A34C39FE8F4AA799D10EADF34285ED70DD4A1A418427A9B982DD35536390A`
- `real-v01-v03-part2.log`：`D9F79F9BE75E4E4C65B11CEF87978839B88907544ED1B11A8AC38444F17216A5`
- `real-v01-v04-part3.log`：`3297F4786E2E57FA89BD2B370A0B954A5FFD3DD39EB8614882FCF22A27B03CD7`
- `real-v01-v04-part4.log`：`F8D894737CF5D2478547E053CA2D2B79810440D3ED1D5096876C0E70FF6D6D56`
