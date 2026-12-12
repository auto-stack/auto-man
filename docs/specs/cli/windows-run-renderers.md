# Windows 桌面渲染入口

Windows 的 `auto run` 与别名 `auto r` 使用 `-r av` 或 `-r rs` 分别选择 ACE AV、ACE A2R 桌面。默认后端为进程内合并模式，分离部署仍须满足工程后端合同。

`-r vm`、`--render rust` 及其长短形式在参数解析阶段以退出码 2 拒绝。前者给出 `ace.ui/vm-retired`，后者给出 `ace.ui/rust-retired`。匹配旧值时忽略首尾空白和 ASCII 大小写，禁止回退或隐式替换。解析失败不得启动项目、脚本或渲染器。

`--server rust` 和工程 `api: "rust"` 选择后端。构建或转译目标仍按相应子命令解析。

来源为 AutoLang PLAN-1336 T-04，AutoMan aaf6db1 合入 bf2d976。执行入口见 `crates/auto/src/cli_spec.rs` 的 Commands::Run 与 run_renderer。回归见 run_renderer_tests 和 plan005_av_ui_cli。
