# Nix 用户 profile 安装（nix-user-install）

> PLAN-006 T-03 适配合同（r1）。分类：behavior ｜ 状态：proposed（实现已
> 落地，仅经脚本化替身验证；真 Nix 验收待 AutoOS PLAN-088）｜ 来源计划：
> [PLAN-006](../../plans/006-install-cli-and-nix-provider.md)
> 上位合同：[install-provider](install-provider.md)

## 1. 写入范围

- 只写 Autonix 专用 profile：`$XDG_STATE_HOME/autonix/auto-install/profile`
  （无 XDG 时 `~/.local/state/autonix/auto-install/profile`），可用
  `AUTO_INSTALL_NIX_PROFILE` 覆盖。
- 不接管用户的 `~/.nix-profile`，不改 `/run/current-system`，不调用 sudo，
  不执行 GC，不删除项目/设置/数据。
- 外部条目（用户默认 profile、系统预装）只读呈现。

## 2. 调用方式

全部为对一个 `nix` 可执行文件的结构化 argv（`std::process::Command`，
无 shell）；输入只接受目录里的 `package_id`、计划里记录的属性路径与
store 路径。

| 操作 | argv |
|---|---|
| 回读 | `nix profile list --profile <P> --json` |
| 安装 | `nix profile install --profile <P> <package-id>` |
| 更新 | `nix profile upgrade --profile <P> <attr-path>` |
| 卸载 | `nix profile remove --profile <P> <转义后的 store 路径>` |

`nix profile remove` 按正则匹配，因此传入预览时记录的确切 store 路径并
转义非字母数字字符：只会删掉预览里看到的那一个路径。

## 3. 回读与状态凭据

- `list --json` 的 `elements`（兼容旧的顶层数组）给出 `attrPath`、
  `storePaths`、`active`。版本取自第一个 store 路径
  `/nix/store/<hash>-<name>-<version>`。
- profile 文件不存在 = 真正的空 profile，不调用 nix；存在但读失败或输出
  无法解析 = `read_failed`，不当成空 profile。
- `state_token` = profile 元素（属性路径 + store 路径）与当前代际链接的
  摘要。回滚或代际变化同样构成 `state_changed`。
- 代际只在适配内解释；核心与客户端只看到凭据和回读条目。

## 4. 系统预装

可选的发行导出 `AUTO_INSTALL_SYSTEM_PACKAGES`（JSON 数组
`[{"pname","version"}]`）作为 `system` 范围、`system` 归属的只读条目进入
inventory。导出格式与路径由 088 冻结，届时对齐。

## 5. 事务与恢复

遵循[安装服务事务规则](install-provider.md)。写入前核对 profile 绝对路径、代际、
元素名称、启用状态、来源、属性和存储路径。预览另行记录独立于包清单的 profile 身份。恢复时若路径不符或旧记录缺失身份，置为中断，不用另一处的状态认领成功。正常成功需要进程成功和
`list` 回读。中断后若更新的进程结果丢失，仅看到包仍存在不足以证明升级，
未固定目标版本的升级按 `interrupted` 处理。

## 6. 已验证边界与真机事实（PLAN-006 r7 / D03，2026-12-17）

- **真实 Nix 2.34.9 用户 profile 全生命周期（Aunix 26.05 `visus@192.168.29.131`）**：
  - `nix profile add`、`profile list --json`（v3 `elements` 对象映射解析）与按 `elements` 键名执行的 `profile upgrade <element>`、`profile remove <element>` 与按需原义路径移除均已验证，幂等重复提交、`state_changed` 拒绝及回读生成 `state_token` 与实际 Nix profile 代际一致。
- **目标盘默认只读目录与系统预装发现（Aunix `d02test@192.168.29.142`）**：
  - 不设置 `AUTO_INSTALL_CATALOG` 时自动发现 `/etc/autonix/software-catalog.json`（`catalog_revision="autonix-v1-target-8839fcb2bddba4cb"`，`50` 条目）；系统内置软件（如 `firefox` 映射 `provider="nixos-module"`, `scope="system"`）在 `uninstall` 时返回 `not_managed`（退出码 `1`）；仅含系统/不可写映射时拒绝安装（如 `dev-rust` 返回 `unsupported_action`），`inventory` 正确返回空列表（`state_token="58a53041508434863d0473be61866fb6"`, `entries=[]`）。
- **尚未跨入的非本轮边界**：新登录自动桌面菜单图标渲染与 GUI 商店消费归 `007`/后续桌面集成；全机 root/system-level 更新归 [PLAN-002](../../../../auto-os-distro/docs/plans/archive/002-m3-system-update-and-recovery.md)。
