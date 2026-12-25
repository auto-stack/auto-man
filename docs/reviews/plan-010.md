# PLAN-010 复审记录 · Auto Store 首装服务与 AutoPacs 联调

- **计划**：[PLAN-010](../plans/archived/010-store-install-service.md)（r3，archived，8/8）
- **规范**：[docs/specs/software/install-ui.md](../specs/software/install-ui.md)（SD-01，active）
- **复审范围**：`review_scope: final`
- **复审身份与边界**：独立 general-purpose 复审上下文（独立于实现会话）三轮审查：`132fdde`、`42aa359` 聚焦复审、以及 `647d8e2` + Windows x64 实测结果的最终复审；合并会话复核落地树与文档。
- **工作树/分支/基线**：`.wt/man-010/auto-man`，`codex/plan-010-store-install-service`，基线 `ebd8e24`
- **复审提交**：`647d8e2`（实现提交 `132fdde`、`42aa359`、`c766b08`、`647d8e2`；后续仅文档提交）
- **依赖身份**：auto-lang `873546c504`、auto-get `0b49579`、auto-ui `5245b313`、auto-web `f5ea253`；AutoPacs 参考 `1a84901`
- **工具链**：Linux rustc/cargo `1.100.1`、nextest `0.9.154`；Windows 交叉目标 `x86_64-pc-windows-gnu`（mingw-w64 13.2）；Windows 验收主机为 QEMU 8.2.2 TCG 下干净安装的 Windows Server 2022 Standard Evaluation x64 10.0.20348（普通用户 `tester`，隔离 profile）

## 1. 验收标准核查（AC-01～AC-06）

| ID | 判定 | 证据 |
|---|---|---|
| AC-01（V-01、V-02） | **pass** | Linux `plan010_store_host.rs` V-01/V-02 + fixture 脚本 11 检查 `ok:true`；Windows `plan010_store_host` 10/10（29.702 s）含 V-01 真实宿主非默认端口/Bearer+`interface_version`/旧 `cred`/冲突/错误版本/占用端口零连接与 V-02 分片 UTF-8 头与 JSON/表单解码/零匹配/迟到响应/边界/截断/鉴权零后端调用；Windows W-01/W-02 另经真实宿主非默认端口与认证头。Store 客户端栈/启动方凭据注入属 W-04 交接。 |
| AC-02（V-03、V-04） | **pass（含环境限制记录）** | V-03 Windows `stable-readonly`：rc 0，17.125 s，`ok:true`，正式 HTTPS 快照 `no-host-catalog:pacs-stable-2-a7f784…1478d`，host+Core CLI 同快照预览 `auto-edit` 0.5.1（17,204,564 字节）、同目标/来源/路径、HTTP 200、无任务；`auto-scape` 因 Server Core 无 WebView2 runtime 跳过（`skipped_candidates:["auto-scape"]`，V-03 允许取同一可用官方 ID）。V-04 Windows `network-fault`：rc 0，6.064 s，慢目录期间 health 0.0158 s 返回、失败返回 500 `provider_unavailable` 结构化错误、host 存活、同一 host 恢复正式快照、CLI 经代理读回；Windows/Linux `v04_signed_fixture...` 与 `v04_slow_request...` 通过（损坏签名/过期夹具、慢目录隔离、失败恢复、worker panic 有界、5 s 读取超时）。 |
| AC-03（V-05、V-06） | **pass** | Windows `real-install`：rc 0，50.167 s，`ok:true`；真实 host+Core CLI 经签名索引/独立 ZIP 安装 `auto-scape` 0.1.0 与 `auto-edit` 0.5.1，共享 task/inventory/安装根/文件/启动器；断线重连按任务 ID/键回读；重复计划/键 `existing`、同键异目标 `idempotency_conflict`、目录修订变化旧计划 `state_changed`、两份交错后台任务完成、可重试失败任务→仅返回新计划→确认成功且既有应用树不变、成功任务重试拒绝 `unsupported_action`、host 存活且与 CLI 任务集一致。确定性交错 gate、UI 预览缓存回归、状态令牌变化与 `plan_expired` 500 映射在 Windows `plan010_store_host` 10/10 中通过；离线签名 ZIP 与多 mock 用例通过。 |
| AC-04（V-07） | **pass** | Windows：plan007 `8/8`（6.767 s）、plan008 `4/4`（15.922 s）、plan010 `10/10`（29.702 s）、Core plan002 `4/4`（50.601 s），全 rc 0；`path_unchanged:true`、`root_unchanged:true`（用户 PATH 与真实 `%LOCALAPPDATA%\auto` 快照不变）。Linux 回归：UI 22/22、install 40/40、Core plan006 7/7。SD-01 §5 去凭据启动/成功/拒绝样例如期交付；W-04 Store 客户端/窗口验收按计划 §4 由 Auto Store PLAN-001 接收，其报告记录 Linux 真实 host 集成通过。 |
| AC-05（review） | **pass** | 三轮独立复审确认无剩余阻塞代码或验收问题；前两轮发现（交错确定性、陈旧 UI 缓存、状态令牌/过期覆盖、签名夹具平台映射、plan008 回归、交接样例）全部关闭；Windows 验收暴露并关闭 `registry_win.rs` 缺 HKCU Uninstall 键报错与 V-03 可用 ID 回退。最终判定 pass。 |
| AC-06（merge） | **pass** | 线性合入实现与文档提交；SD-01 canonical 核对；报告/复审/路线/设计链接与归档更新；专树与 owned scratch 按计划 §9 T-08 清理。 |

## 2. 发现与关闭情况

1. **已关闭 · 交错测试不具确定性**：改为 provider 首次执行 gate，断言首个 drive 活跃、第二提交在 profile 锁后等待，放行后两者成功（Windows plan010 10/10）。
2. **已关闭 · 陈旧 UI 搜索缓存误拒新预览**：`preview_plan` 写入当前 `catalog_revision`；新增搜索 rev-1→目录 rev-2→新预览提交回归，Windows/Linux 通过。
3. **已关闭 · 计划过期/状态令牌/超时覆盖**：新增 HTTP 状态令牌变化 409、`plan_expired` 原 500 映射、5 s 读取超时用例；SD-01 §4.3 明确映射。
4. **已关闭 · 签名夹具平台选择**：夹具使用当前 host os/arch；Windows 断言 `availability=supported`、`actions=["install"]` 与 mapping 字段，Linux 断言 `unsupported/platform_unsupported`。
5. **已关闭 · 既有回归与交接样例**：`winget.rs` 仅 `cfg(not(windows))` 归一 POSIX fake-host 退出码低字节（Windows 行为不变）；`fake-host` 查找兼容 Cargo 1.100 布局；SD-01 §5 提供去凭据样例；Windows `plan008` 4/4 与 Core `plan002` 4/4 通过。
6. **已关闭 · Windows 验收暴露的缺陷**：`registry_win.rs` 在全新用户 profile 没有 `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall` 时误报 `read_failed`，改为缺键得到空 user 列表（HKLM 仍严格）；V-03 在 Server Core 缺 WebView2 时按“优先 AutoScape”回退到可用官方 ID `auto-edit` 并记录跳过候选。
7. **环境限制（已记录，不阻断）**：Windows 验收在 QEMU TCG 虚拟 Windows Server 2022 x64 普通用户 `tester` 上完成，不是物理桌面；V-03 上线只读使用 `auto-edit` 而非 `auto-scape`（缺 WebView2）；真实安装 V-05/V-06 采用离线测试签名索引/ZIP，正式 HTTPS 目录只读已实测；W-04 Store 窗口由 Store 001 计划接收。

## 3. 检查与测量

- Windows x64 验收结果：`results-windows-final.json` SHA-256 `7ca959a5783b002949362b849f33c86a5018bed89fbc8305a7245c4a815de22f`；`post-history-final.log` SHA-256 `7c7cab6cd8e0ec6f0fa9ebc52c6d20680b100f390a6af72f52934e561ddfd74b`。逐例时间见计划 §9 r3。
- Linux r02 证据：UI `plan007/plan008/plan010` 22/22（5.012 s）、install 40/40（0.536 s）、Core plan006 7/7（0.515 s）、fixture 脚本 `ok:true` 11 检查。
- 最终 Windows 二进制与源码身份绑定 `647d8e2`：`auto-install-ui-host.exe 599deab8…`、`auto.exe 677bb5a8…`、`fake-host.exe 90b07c75…`、`plan007_install_ui.exe 9e7ae627…`、`plan008_windows_winget.exe b38758f5…`、`plan010_store_host.exe 84ac35b5…`、`plan002_pacs_cli.exe 79eb5285…`；`scripts/test-store-host.py dd978463…`；`pacs-trust.json/stable-trust.json bbade848…`。

## 4. 文档增量

- `docs/specs/software/install-ui.md`：PLAN-007 + PLAN-010 SD-01；§1.4、§2.3/2.4 同步/重试授权；§4 回环 HTTP 宿主（启动与健康、策略与身份、请求边界/解码/错误映射、同步隔离、持久任务与重试、CLI 共享状态）；§5 去凭据联调样例。
- 设计/路线归档状态与交接链接由合并在 `docs/design/auto-install-product.md` 与 `docs/roadmaps/auto-install-roadmap.md` 更新。

## 5. 结论

**最终复审通过（pass）**：AC-01～AC-06 均有冻结提交与本机/Windows x64 实测证据，无未关闭阻塞问题。计划可归档为 `archived`（8/8）；Windows 环境限制与 W-04 Store 001 交接已明确记录，不构成 PLAN-010 归档阻塞。
