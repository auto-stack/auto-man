# PLAN-005 报告 · 显式 AV 桌面运行入口（`auto run -r av`）

> 计划：[PLAN-005 r2](../plans/archived/005-cli-explicit-av-run.md) · 交付合同：
> [`docs/specs/cli/structure-closure.md` §4](../specs/cli/structure-closure.md) ·
> 日期：2026-12-05 · 结论：**pass**（已合入、已归档）

## 交付范围

`auto run -r av` 作为受检 AV 桌面的显式公共入口：只服务 `run` 命令，其他命令带
`-r av` 具名拒绝。AutoMan 以 AV 会话身份启动工具子进程，选路与拓扑只经
`ToolClientSpec::env` 注入该子进程；AutoUI `run_ui` 以请求有效后端名 `av` 分流到
受检 AV 臂（环境守卫 + 同一 `run_vm` 托管链），未带 `ace-vue` 的工具具名拒绝。
旧 VM 入口与 `-r iced` 的 A2R 语义不变。

| 仓库 | 合入提交（master） | 内容 |
|---|---|---|
| auto-man | `600d632`、`7a00305`、`836b74c`（终态 `836b74c`） | CLI 接线、运行时分派、`plan005_av_ui_cli`、SD-01、计划记录 |
| auto-ui | `1583ebf5` | `run_ui` 的 AV 臂、环境守卫、横幅、evidence `text_history` |
| auto-lang | `bdfbb22863` | A2R 模块 init 链命名缺陷修复（见“依赖修复”） |

## 验证结果（rebase 到各仓当前 master 后的最终一轮）

| 测试 | 结果 |
|---|---|
| `cargo test -p auto --test plan005_av_ui_cli` | 11/11 |
| `cargo test -p auto --features ace-candidate --test plan982_iced_ui_cli` | 4/4 |
| `cargo nextest run -p auto-man-runtime --lib` | 133 过 / 4 跳过 |
| `cargo test -p auto-ui-tools --features ace-vue --lib run_vm::` | 13/13 |
| AutoUI `tool_process` + `legacy_build_semantics` + `resources_manifest` | 27 过 / 11 跳过 |
| `plan816_cli_driver` + `cmd_ui` + `autodesk_client_smoke` | 10/10 |

V-01（002 计数器，`text_history` 0→1→2→1→0）、V-02（带后端 Demo，merged 读回 42、
独立副本 73）、V-03（vm 控制为旧 VM；继承引擎被覆盖）、V-04（越界包具名拒绝后同一入口
恢复）均在真实窗口上通过。未带 `ace-vue` 的同版工具返回 `av.lane-unavailable`。
各轮日志已按“合入即删”政策随暂存区删除；命令与结果摘要见计划 §9。
重放输入：仓内 `crates/auto/tests/fixtures/plan005/` 与 `examples/ui/002-counter`。

## 依赖修复：auto-lang `fn_d___age_ev_init`

同版 `-r iced` 定向回归曾在带/不带本计划改动的二进制上同样失败。根因在 auto-lang
`a2x-rust/src/module.rs`：事件入口 init 以剥掉 `d_` 前缀的名字定义，而 globals plan
的 init 链按原始 def id 列出它，“跳过入口自身”的比较因此失效，发出了对未定义函数的
调用。该模块源码由 `auto-ui-tool.exe` 生成，所以修复必须重建工具才生效。

经用户授权修复（auto-lang `bdfbb22863`，6 行），a2x-rust 模块测试 6 套件 15 过，
`plan982_iced_ui_cli` 4/4。**该修复本身没有经过独立复核**，依据是回归结果。

## 遗留与限制

- **相对 `-d` 路径翻倍**（既有，范围外）：`auto run -d <相对目录>` 的请求输入源被拼成
  `<dir>\<dir>\src\front\app.at`，旧版同样复现；本计划验收用绝对 `-d`。
- **同进程 vm↔av 切换**：`ToolUiOps` 按引擎身份区分连接，但公共 CLI 一次运行即一进程，
  同进程切换没有端到端入口，只有实现、未做运行验证。
- **Cargo.lock 漂移**（依赖头带来的 `ace-source-cte`、`rustls`、`ureq` 等）未入提交。
- **未跑统一联合回归**；只跑了上表的定向回归。
- **Design/Roadmap 状态行未更新**：主检出里的 `docs/design/`、`docs/roadmaps/` 是未跟踪的
  在途工作，本计划没有改动它们。
- 三仓均为本地合入，未推送。

## 清理

见计划 §9 的 `cleaned` 回执。
