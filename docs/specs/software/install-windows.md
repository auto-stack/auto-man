# Windows 安装（WinGet 用户范围）（install-windows）

> PLAN-008 SD-01 交付合同（r2，2026-12-21）。Windows x64 普通用户的 `auto install`
> 适配、双入口宿主与回读规则。分类：behavior ｜ 状态：**active（as-built @ PLAN-008，2026-12-21）**｜
> 来源计划：[PLAN-008](../../plans/archived/008-install-windows-winget.md)
> 上位合同：[install-provider](install-provider.md) · [install-ui](install-ui.md)

实现：`crates/auto-man-install/src/provider/winget.rs`、`registry_win.rs`、`crates/auto-man-install-ui/src/{lib.rs,http_host.rs,main.rs}`、Windows 入口清单 `packaging/windows/autonix-install-windows.json`。

## 1. 目标机实测（Windows 10.0.26200；App Installer 1.29.380 → 1.30.320）

| 接口 | 实测结果 | 结论 |
|---|---|---|
| 管理 API `Microsoft.Management.Deployment`（Rust 进程激活） | `PackageManager` 激活失败 `0x80040154 没有注册类` | 未打包进程（`auto.exe`）不可用 |
| `winget list --output json` | 参数不被识别 | CLI 无 JSON 输出 |
| `winget export -o f.json` | 无版本/范围，耗时 38.8 s 且联网 | 不用于回读 |
| `winget list --id X -e --scope user [--source S]` | 命中退出 0；未命中退出 **-1978335212（0x8A150014）**；多源歧义退出 **-1978335211（0x8A150015）** | 只信退出码；多匹配报 `read_failed`（歧义），不当作未装 |
| `winget list`（无过滤） | 本地化表格，一次约 1.5 s | 包 ID 是整词，按词匹配不按列 |
| `winget show --id X -e [--source S] --versions` | 单列版本、最新在前，约 1 s | 用于取目标版本；多源歧义返回 `invalid_argument` |
| 卸载注册表 HKCU / HKLM / WOW6432Node | 有名称、版本、发布者、位置；无包 ID | 回读来源，Win32 API 读取 0.10 s |
| `reg.exe query … /s` | 间歇性卡住 30 s 以上且中文乱码 | 不使用 |

## 2. 身份、来源绑定与归属

WinGet 的 CLI 与注册表都不带可关联的结构化包身份，归属由本适配的**凭据（receipt）**证明：

- 目录映射声明 `source` 时，`list`、`show --versions`、`install`、`update`、`uninstall` 全链路显式透传 `--source <S>`，防止同名异源歧义。
- `resolve` 显式拒绝 `scope != user`（`unsupported_scope`）；`install`/`update` 仅在用户范围执行，不提权。
- 诊断 HRESULT 常量：`EXIT_NO_MATCH`（`-1978335212` / `-1978335189` / `20`）、`EXIT_MULTIPLE_MATCHES`（`-1978335211`）、`EXIT_NO_APPLICABLE_INSTALLER`（`-1978335216`）、`EXIT_REQUIRES_ADMIN`（`-1978335190`）。
- 用户范围安装成功后，对比装前/装后的 HKCU 卸载项。**恰好一个新键**出现才记入 `winget-receipts.json`（`arp_key`、`target_version`、`previous_version`）；零个或多个新键且无既有凭据 → 不记凭据，任务判失败。
- 没有凭据的条目一律只读：`arp:<键>` / `arp-machine:<键>` 归属 `external`；`winget list` 可见但无凭据的包同样只读（`not_managed`）。

## 3. 写操作与更新判据

全部为结构化 argv、无 shell、仅用户范围、不提权：

```text
winget install   --id <包ID> -e --scope user [--source <S>] --version <V> --silent --accept-package-agreements --accept-source-agreements --disable-interactivity
winget uninstall --id <包ID> -e --scope user [--source <S>] --silent --disable-interactivity
```

- 目标版本：目录固定 `version` 或 `show --versions` 首行；已是目标版本时 `update` 拒绝（`unsupported_action`）。
- **更新回读硬判据**（`desired_met`）：除要求凭据键仍存在且可写外，当 `before` 含版本号时，回读注册表版本必须与更新前不同；宿主退出 0 但版本未变一律判 `failed`。
- `winget list` 非未命中退出码、`show` 失败、读取超过 30 s → `read_failed`；写操作上限 20 分钟。
- 卸载保留用户数据；不承诺 Nix 式代际回退。

## 4. 双入口、FeaturePack 与 HTTP 回环桥

- CLI（`auto.exe`）、独立应用宿主（`auto-install-ui-host.exe`）与内嵌 FeaturePack（`installfp` `0.1.0`，导出 `FpInstallSearch`）共享同一 `AUTO_INSTALL_STATE_DIR`、`AUTO_INSTALL_CATALOG`、`auto.install/1` 接口与任务 ID。
- 所有回环请求携带 `interface_version` 与 `cred`，由 `PolicyConfig::authorize` 在接触 `InstallService` 前鉴权（错版本 `400`、未授权/只读 `403`、`not_managed`/`unsupported_scope` `403`、`profile_busy`/`state_changed`/`idempotency_conflict` `409`）。
- 端点：`GET /api/health`、`GET /api/catalog`、`GET /api/inventory`、`GET /api/tasks`、`GET /api/tasks/:task_id`、`POST /api/plan`、`POST /api/submit`、`POST /api/retry`。
- Windows 入口清单：`packaging/windows/autonix-install-windows.json`；`auto-man-install` 保持零 UI 依赖。

## 5. 中断与对账

沿用 [install-provider §6](install-provider.md)：持有 `profile.lock` 的 worker 先按实际 HKCU 凭据键与版本对账遗留任务。

- 进行中 `install` 若凭据键存在 → 对账为 `succeeded`（`recovered: true`，`after.ownership: managed`）；若不存在 → `interrupted`（可重试）。
- 进行中 `update` 若实际注册表版本等于计划版本 → `succeeded`（`recovered: true`）；若被外部改成其他版本 → `interrupted`，绝不误报成功。
- 进行中 `uninstall` 若包仍存在 → `interrupted`，绝不自动重放卸载。

## 6. 测试锚点与实测记录

- 自动化：`cargo test --locked --offline -p auto-man-install -p auto-man-install-ui -- --test-threads=1`（**47/47 PASS**）：
  - `auto-man-install`：lib 3/3、`core` 19/19、`nix_adapter` 8/8、`winget_adapter` 5/5（含本机真实注册表读取）。
  - `auto-man-install-ui`：`plan007_install_ui` `V-01..V-08` 8/8、`plan008_windows_winget` 4/4（缺失、仅机器、多源歧义、外部只读、过期预览、鉴权拒绝、双入口共享任务与焦点恢复、中断恢复/外部改版/不重放卸载、同版退出 0 判失败、Windows 入口清单）。
- 真机生命周期（2026-12-21，`winget v1.30.320`，`jqlang.jq`）：
  - `auto.exe` 安装 `1.8.1`（33.42 s，`jq-1.8.1` 实跑，`managed`，`--source winget`）。
  - `auto-install-ui-host.exe` 共享回读同一 `job_id`，`fp-readonly` `403`、`auto.install/99` `400`、`sys-only` `403`、错 `scope` `403`、缺 `winget.exe` `provider_unavailable`。
  - 并发提交命中 `ProfileLock` 保护（`409`）；宿主停止后在途 `winget` 升级 `1.8.2` 完成后，经 `auto.exe install run` 按实际注册表对账为 `succeeded`（`recovered: true`，`managed`，`1.8.2`）；`jq-1.8.2` 实跑；重放同幂等键返回 `200 existing`（同一 `job_id`）。
  - `fp-desktop` 卸载（1.8 s）→ `winget list` 退出 `-1978335212`，`winget-receipts.json` 清空，`user-data/sample.json` SHA-256 逐字节一致。

## 7. 已知边界（诚实披露）

- 真机验证在当前 Windows 开发账户（`10.0.26200`）隔离 `AUTO_INSTALL_STATE_DIR` 下执行，未新建独立本地测试账户；`jqlang.jq` 在验收前后均保持未安装状态。
- WinGet 不承诺 Nix 式代际回退。
- 不写入 HKCU 卸载注册表键的安装器仍按不可证明归属拒绝为失败/不可写。
