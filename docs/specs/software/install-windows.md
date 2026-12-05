# Windows 安装（WinGet 用户范围）（install-windows）

> PLAN-008 T-01/T-02 交付合同（r1）。Windows x64 普通用户的 `auto install`
> 适配与回读规则。分类：behavior ｜ 状态：proposed（适配与只读回读已实现并在
> 目标机只读验证；真实安装/升级/卸载样本与图形双入口未验收，见 §7）｜
> 来源计划：[PLAN-008](../../plans/008-install-windows-winget.md)
> 上位合同：[install-provider](install-provider.md)

实现：`crates/auto-man-install/src/provider/winget.rs`、`registry_win.rs`。

## 1. 目标机实测（2026-12-06，Windows 10.0.26200，App Installer 1.29.380）

| 接口 | 实测结果 | 结论 |
|---|---|---|
| 管理 API `Microsoft.Management.Deployment`（`windows-bindgen` 生成绑定，Rust 进程激活） | `PackageManager` 激活失败 `0x80040154 没有注册类` | 未打包进程（`auto.exe`）不可用 |
| `winget list --output json` | 参数不被识别 | CLI 无 JSON 输出 |
| `winget export -o f.json` | 有 `PackageIdentifier` 的 JSON，但无版本/范围，耗时 38.8 s 且联网 | 不用于回读 |
| `winget list --id X -e --scope user` | 命中退出 0；未命中退出 **-1978335212（0x8A150014）** | 只信退出码；shell 里看到的 20 是取模结果 |
| `winget list`（无过滤） | 本地化表格，一次约 1.5 s | 包 ID 是整词，按词匹配不按列 |
| `winget show --id X -e --versions` | 单列版本、最新在前，约 1 s | 用于取目标版本 |
| 卸载注册表 HKCU / HKLM / WOW6432Node | 386 项（36 / 350），有名称、版本、发布者、位置；无包 ID | 回读来源，Win32 API 读取 0.10 s |
| `reg.exe query … /s` | 间歇性卡住 30 s 以上，控制台代码页使中文名乱码 | 不使用 |

## 2. 身份与归属

WinGet 的 CLI 与注册表都不带可关联的结构化包身份，所以归属由本适配的
**凭据（receipt）**证明：

- 用户范围安装成功后，对比装前/装后的 HKCU 卸载项。**恰好一个新键**出现
  才把它记为该包的凭据（`winget-receipts.json`：注册表键、目标版本、更新前
  版本）。零个或多个新键且无既有凭据 → 不记凭据，任务判为失败（宿主退出 0
  也不算成功）。
- 凭据键仍存在 → 该包可读回版本，核心再依据自身成功任务记录开放
  update/uninstall。卸载成功即移除凭据。
- 没有凭据的条目一律只读：注册表项以 `arp:<键>` / `arp-machine:<键>` 列出，
  归属 `external`；`winget list` 能见到但无凭据的包同样只读
  （`not_managed`）。
- 预览与提交都用 `winget list --id X -e --scope user` 精确复核；目录视图的
  “已安装”是一次 `winget list` 的词匹配，仅作提示。

## 3. 写操作

全部为结构化 argv、无 shell、仅用户范围、不提权：

```text
winget install   --id <包ID> -e --scope user --version <V> --silent --accept-package-agreements --accept-source-agreements --disable-interactivity
winget uninstall --id <包ID> -e --scope user --silent --disable-interactivity
```

- 目标版本：目录映射的 `version`（固定）或 `show --versions` 的第一行。
  已是该版本时 update 拒绝（`unsupported_action`）。
- 更新 = 以新版本 install；回读要求凭据键的版本与更新前不同。
- 接受包协议与源协议发生在用户确认那一步；无人确认不安装。
- `winget list` 的其他退出码、`show` 失败、读取超过 30 s → `read_failed`，
  不当作未安装。写操作上限 20 分钟。
- 卸载走 WinGet；不承诺 Nix 式代际回退。保留用户数据。

## 4. 回读

注册表经 Win32 API（`RegOpenKeyExW`/`RegEnumKeyExW`/`RegGetValueW`）读取
三个视图的**直接子键**，只收有 `DisplayName` 的项；UTF-16 → 字符串，无
子进程。`HKCU` = `user` 范围；两个 HKLM 视图 = `system` 范围、只读。

## 5. 中断与对账

沿用 [install-provider §6](install-provider.md)：持有锁的 worker 先按实际
状态结清遗留任务。Windows 上“实际状态”= 凭据键是否存在及其版本。

## 6. 测试锚点

- `cargo nextest run -p auto-man-install`：`tests/winget_adapter.rs` 用
  `fake-host`（`FAKE_HOST_AS=winget`）和 JSON 注册表替身覆盖装/更新/卸载、
  固定版本、外部项只读、身份不可证明/歧义不算成功、宿主失败、本机真实
  注册表只读读取。
- 真机只读：Core `auto install inventory`（386 项，0.10 s）、`catalog`、
  `plan`（jq → 1.8.2）已在目标机执行，未安装任何软件。

## 7. 未交付边界

- 真实安装 → 运行 → 升级 → 卸载（V-01）与中断恢复（V-04）未执行：需在
  隔离 Windows 测试账户内接受包协议并安装样本（候选 `jqlang.jq`，portable，
  用户范围，有 1.8.1 / 1.8.2）。
- 安装器需要提升权限、仅机器范围、或安装器不写 HKCU 卸载项的包：当前
  表现为失败/不可写，尚未按原因分类（V-02 部分）。
- 嵌入入口、同版组件与双入口一致性（AC-03）依赖 PLAN-007，未交付。
