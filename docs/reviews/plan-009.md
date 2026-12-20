# PLAN-009 复核 · Spark 阶段（review_scope: phase）

> 计划：[PLAN-009 r2](../plans/archived/009-m3-public-av-a2r-rq.md) · 日期：2026-12-20 ·
> 结论：**阶段 pass（仅 Spark 已闭范围）**。计划仍在执行，T-04 与 T-06 未闭，不构成最终复核。

## 身份与基线

- 复核者：与实现会话分离的独立只读上下文（两轮：全量复核、修复增量复审）。不是计划指定的最终复核人。
- 工作树 `.wt/man-009/auto-man`，分支 `codex/man-009`，基线 master `90e75da`。
- 第 1 轮 `reviewed_commit`：`f93ecbc`（`a182be9` 锁对账 + `f93ecbc` 夹具）。
- 修复增量复审：`38556b4`（R-01、R-02）。随后的 `815483c`（R-06）只经实现会话的 p009 运行验证，未再独立复审。
- 依赖树分离在各主检出 HEAD：auto-lang `7ae8a0a42`、auto-ui `fc1a1622`、auto-web `10db13179`、auto-down `48cd962fb`、auto-os `050f4388`。已制备 `auto-ui-tool` SHA-256 `386bcfa0…`、`auto` `1d941864…`，与 `matrix-av.json`、`matrix-a2r.json` 记录一致。
- 差异只含 `Cargo.lock`（+16/−0）和 `crates/auto/tests/plan005_av_ui_cli.rs`，无产品代码。

## 验收映射（仅 Spark 部分）

| AC | 结果 | 证据 |
|---|---|---|
| AC-01（V-01） | 已证 | 锁差额仅 `ace-frontend-autoparser`、`ace-source-ast` 与一条 `rustix` 边，无第三方版本变化；`process_alive` 在 Linux 读 `/proc`，僵尸态视为不存活；负控 `r01/ui-desktop/*.out`：错架构、坏清单、重复 ID 均在 spawn 前具名拒绝。F-02 另计。 |
| AC-02（V-02） | 部分 | 脚本事件路径由复核方重跑证实（p009 4/4）。真实键鼠：四格单实例均为 0、1、2、3、2、0；双开真实鼠标在 AV independent、A2R independent、A2R rq 成立（a=2、b=1）。**未得**：AV rq 第二实例的真实鼠标（被其他应用窗口遮挡），仅有脚本证据；源改 B 的隔离只由脚本轮次证明。 |
| AC-03（V-03） | 基本已证 | 缺宿主具名拒绝且不回退（复核方重跑通过）；宿主失联后 `HostLost`、rc 0、监听消失；真实关窗各格 81～489 ms 回收。F-01（脚本关闭路径客户端不退出）成立且未在本差异中修，归 auto-ui。 |
| AC-03（V-04） | 本机不可执行 | `ui-desktop --launch-installed` 正路径硬编码 x86_64，Aunix 四格与 Windows 回归交接收侧。 |
| SD-01 | 成立 | `docs/specs/cli/linux-av-window.md` 在基线与复核提交间 blob 相同；差异无产品代码，“无新增公共行为”属实。 |

## 实测检查

| 范围 | 结果 | 耗时 |
|---|---|---|
| `cargo test --locked --offline -p auto --test plan005_av_ui_cli -- --test-threads=1`（`f93ecbc`，复核方） | 19：18 过、1 败（既有 `p005_v03_vm_control_is_legacy_vm_not_av`） | 49.84 s |
| 同上过滤 `p009`（`f93ecbc`，复核方） | 4 过 | 13.21 s：2.973 / 2.838 / 1.699 / 5.687 s |
| 同上过滤 `p009`（`38556b4`，复核方） | 4 过 | 11.00 s：2.005 / 2.005 / 1.451 / 5.532 s |
| 同上过滤 `p009`（`815483c`，实现会话） | 4 过 | 11.08 s：2.005 / 2.046 / 1.492 / 5.532 s |

截图抽查五张（`av-rq-single`、`av-independent-single`、`a2r-independent-single`、`a2r-rq-pair-b`、`av-rq-pair-b`），读数与 §9 表一致。每次运行后夹具 `state.at` 已还原、工作树干净、无残留进程。

## 发现与处理

| # | 级别 | 发现 | 处理 |
|---|---|---|---|
| R-01 | 低 | 断言在启动宿主与显式终止之间失败时，`rqhost` 留为孤儿 | 已修 `38556b4`：宿主由 Drop 守卫持有，杀并回收；复核方以真实二进制的对照程序执行验证 panic 路径，测试函数内的接线为读码确认 |
| R-02 | 低 | 每次运行在运行目录留下 `p009-*` socket 与锁文件（两次运行后 6 个） | 已修 `38556b4`：守卫移除自己管道的文件；修后为 0 |
| R-03 | 信息 | rq 失联用例依赖 F-01 现状（脚本关闭后客户端不退出）。auto-ui 修掉 F-01 后该用例需重设计 | 保留；重新钉依赖头时处理 |
| R-04 | 信息 | 缺宿主用例 5.5～5.7 s，距 10 s 门约 4.3 s 余量；满载主机需留意 | 保留 |
| R-05 | 信息 | §9 引用的 `matrix-av.json` 实际在 `r01/live/`、`matrix-a2r.json` 在 `r01/a2r/` | 见下方路径更正 |
| R-06 | 信息 | 按名称前缀删文件，在并发且 PID 互为数字前缀时会误删他人 socket | 已修 `815483c`：只删 `{name}.sock`、`{name}-lock.lock`、`{name}-app-<n>.sock`；仅实现会话验证 |

既有失败 `p005_v03_vm_control_is_legacy_vm_not_av`：Linux 上 `auto run -r vm` 在 20 s 内等不到 `AutoUI MCP: listening`，10 s 门先于成功断言 panic，子进程日志未进失败信息。与本差异无关，不改其原样本（§9 的 F-04）。

## 剩余限制与待闭门

- AV rq 第二实例的真实鼠标、源改 B 的真实输入隔离：未得，需独占桌面。
- T-04 / P-02、P-03：Aunix x86-64 与 Windows 侧。
- 归属他仓的 F-01、F-02、F-03、A2R 窗口布局不稳定：均无负责人结论。
- 本记录为阶段复核。合入前的冻结版本核对、变基后受影响证据重验、报告、归档与清理由 T-06 承担。

## 路径更正

证据文件位置：`r01/live/matrix-av.json`、`r01/a2r/matrix-a2r.json`、`r01/live-real/live-index.json`、`r01/ui-desktop/*.out`，均在 `plan-artifacts/plan-009/auto-man/spark/` 下。复核方日志在 `plan-artifacts/plan-009/auto-man/spark/review/`。

## 最终复审（review_scope: final，2026-12-21）

- **结论**：**pass（Spark 主机范围全部闭合）**。
- **T-04 补验（`Xvfb :19`，隔离 `XDG_RUNTIME_DIR`）**：
  - `auto-ui-tool` SHA-256 `ddc7d19fedd421184486bfb2c9ec278a3f7a9eae685a59333b23c9e2e7ec78fb`，`auto` SHA-256 `df4e2319c9b8957924dde527f405de2cab18e02b82db719576b5d1043af9064e`。
  - `cargo test --locked --offline -p auto --test plan005_av_ui_cli p009 -- --test-threads=1`：**4/4 passed（9.63s）**。
  - **P-01 双实例 `av-rq` 补齐**（`verify_p01_xvfb.py`，`p01-result.json` `106e3a2b6b45aacb374df2bd24d379044a0429ba03598474f33cc34deca72b22`）：无遮挡私有 `Xvfb :19`，宿主采纳 `m009-r02-3803243-app-1` 与 `m009-r02-3803243-app-2`；实例 A（`ev-a.json` `86c55b35ef7c0ec87afc1edc82fd69504a96a7738bc595e3c3721be7d2412c44`）`Counter: 0 → 1 → 2`（2 次分发，`errors: []`）；实例 B（`ev-b.json` `2df02d055542ba224a48673d046281306ce91ae481a726a110f9298ef3b17cb4`）`Counter: 0 → 1`（1 次分发，`errors: []`）；宿主终止后两客户端均 `HostLost` 且 `rc=0`，`socket_leftovers: []`。
- **R-06 代码复核（`a222328142b039ec20913dd2f3001a4e683fb494`）**：已逐行核验 `plan005_av_ui_cli.rs` 的清理谓词，仅匹配 `{name}.sock`、`{name}-lock.lock` 与 `{name}-app-<digits>.sock`，不会误删数字前缀重叠的并发管道。
- **F-04 基线处置（`p005_v03_vm_control_is_legacy_vm_not_av`）**：复现 `elapsed=20.039s`（等待 `AutoUI MCP: listening` 超出 10s 新用例门限）。确认属既有独立基线问题（非 PLAN-009 引入），保持原样本不改，交 `auto-man` 基线维护另行处置。
- **SD-01 与交接边界**：`docs/specs/cli/linux-av-window.md` 零变更；P-02（`ui-desktop --launch-installed` x86-64）交 OS-106/107，P-03（Windows 公开参数 / Aunix 预装包）交 UI-278（`B07-W`）/ OS-102（`B07-A`）；跨仓观察 F-01（`auto-ui` 脚本关闭路径）/ F-02（`auto-os` 错架构检查）仍归原责任仓。
