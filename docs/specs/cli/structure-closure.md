# Man CLI 结构收口（structure closure）

> PLAN-014 交付合同（r2）。CLI 解析声明/分派/诊断/命令编排的职责分离合同；
> 公开行为零改。分类：structure ｜ 状态：active ｜ 来源计划：
> auto-ui docs/plans/014-ui-man-structure-closure.md

## 1. 模块布局

`crates/auto/src/`：

| 模块 | 职责 |
|---|---|
| `main.rs`（1050行） | `main`/`real_main` 纯分派 + 既有小命令臂 + 2个CLI解析测试mod |
| `cli_spec.rs` | clap面（Cli/Commands/子枚举）、FULL_VERSION、println_logo/init_logger——只声明不编排 |
| `diag.rs` | to_miette_err/format_error_json/format_success_json/output_success——机器诊断唯一格式化来源 |
| `cmd_build.rs` | build编排（strict穿进程登记、端口解析注入、scan/build） |
| `cmd_run.rs` | 裸脚本（dump-lowered审查面+ui-extra动态UI分岔）+run编排（双模入口/端口/env注入/-q分岔/am.run） |
| `cmd_test.rs` | test/test:ui编排 + PATH/包管理器/live子进程助手 |
| `cmd_env.rs` | env/缓存编排 |
| `cmd_trans.rs` | trans/C/Rust/Python/JavaScript/GDScript/r2a 编排 |
| `cmd_req.rs` | serve（前台/stdio/detach经auto_tool_execution）/req 编排 |
| `cmd_wizard.rs` | wizard脚手架（模板include_str路径随迁） |

既有9模块（cmd_service/cmd_ui/cmd_watch/cmd_docs/cmd_a2c_stdlib/cmd_stdlib/
cmd_bp/cmd_autodesk/tool_ui_ops）职责不变，复用不重造。

> 2026-12-21 更新（UI-278 / DEBT-023）：Route B（`80527ac`，2026-12-17）已删除 `cmd_bp`、
> `cmd_autodesk` 与 `cmd_ui`，auto-man 不再依赖 auto-ui。原 `cmd_autodesk` 承担的桌面外壳入口
> `auto run --autodesk-shell` 因此消失，现由 auto-ui 自己的 `auto-ui-tool --internal-desktop-shell`
> 承接；auto-man 不再介入桌面外壳。

## 2. owner与不变量

- 工具进程唯一设施：`tool_ui_ops`（I-TOOL seam）+ `auto_tool_client`；daemon
  detach 唯一走 `auto_tool_execution::spawn_detached`。禁止第二发现/owned设施。
- `GENERATION_STRICT` 唯一写者=Build臂；`ToolUiOps.client` 懒建owned子进程，
  连接按引擎身份（legacy / 显式 AV）区分——身份不同即收尾旧连接另开匹配会话
  （PLAN-005，见 §4）。
- Core（crates/auto-core）经路径共享全部源文件；ui-extra 门内模块在 Core 编译
  为 stub——门结构零改。
- 行为不变量：help/flag/默认值/别名、机器JSON形状、stdio/退出码、Run臂
  `exit_audit(1,"main_err_ai_mode")`、裸脚本透传（plan816矩阵）。

## 3. 验证锚点

unit 24/24（含 cli_service_tests/cli_passthrough_tests）；`cargo tcore` 24/24
（Core形状+plan816共享源重编）；plan816_cli_driver+plan890_web_consumers+cmd_ui
真实进程 10/10；901 consumer漂移（死转发feature with-file-history）已随
PLAN-014 T-03 修复（对 auto-lang b1a4871a 可编译）。

## 4. 显式 AV 桌面入口（`run -r av`）

PLAN-005 的公共 CLI 增量；只服务 `run` 命令。`build/gen/open` 等命令带
`-r av` 沿原规则具名拒绝（`Unknown render target: 'av' — \`-r av\` 只服务
\`auto run\``），不静默当成 vm；`pac.at render` 的其他目标沿各自合同。

- **公共参数**：`-r av` 与 `--render av` 同义，`auto run --help` 可发现。当前
  目录与 `-d <project>` 复用现有项目/前端入口解析。
- **分派**：`av` 是 vm 臂上的显式入口——运行时把 render 覆盖 `av` 解析为 VM
  底座并走独立 `UiOps::av_run`；
  render 值的大小写/空白变体在 CLI 侧规范为小写 `av`，I-PROJECT 请求的有效
  后端名即工具侧精确匹配的接收标识；I-PROJECT 请求的有效后端名 `av` 随请求过线，
  即工具侧的接收标识。
- **工具子进程环境作用域**：AV 选路（`AUTO_UI_ENGINE=ace`）与拓扑
  （`AUTO_UI_BACK_TOPOLOGY=merged`，默认）只经 `ToolClientSpec::env` 注入本次
  工具子进程，不写调用方或 `auto.exe` 的进程级环境；模式绑定工具进程整个
  生命周期。`--no-merge` 选 `split`（受检 back proxy），`--merged` 选
  `merged`，两者皆缺时沿用用户显式的 `AUTO_UI_BACK_TOPOLOGY`，否则默认
  `merged`。
- **兼容入口**：旧 VM 请求沿原逻辑（工具子进程继承调用方环境，用户显式
  `AUTO_UI_ENGINE` 开关保留）；`-r iced` 保持 A2R 执行语义。
- **诊断**：超出受检 AV 支持的运行参数（`-q/--render-queue`、`--server vm`、
  Rust 后端）在发现工具前具名拒绝；工具缺失、未带 AV 能力的旧工具（请求标识
  不被服务）、未带 `ace-vue` 的工具、无效工程与受检拒绝均经既有 CLI 诊断与
  非零退出码返回，不把旧 VM 结果当成 AV 结果。
- **验收锚点**：`cargo test -p auto --test plan005_av_ui_cli`（预备工具：
  auto-ui 仓 `cargo build -p auto-ui-tools --bin auto-ui-tool --features
  ace-vue`，经 `AUTO_UI_TOOL_BIN` 指定）。成功证据以工具会话跟踪
  （`AUTO_UI_ACE_ENTRY_TRACE` 的 lane/topology/stage/exe）与宿主 evidence
  为准，窗口标题或 CLI banner 单独不构成判定。
