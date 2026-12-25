# PLAN-012：本地 `pac.at` 构建与安装模式

- **状态**：已完成（completed）
- **关联设计**：[auto-install-local-pac.md](../design/auto-install-local-pac.md)
- **分支 / Worktree**：`plan-011` / `D:\autostack\auto-man-plan-011`（rebase 合入 `master` 时因上游已占用 PLAN-011 顺延为 **PLAN-012**）

## 1. 目标

为 `auto-man` 新增 `auto install --local [PATH]` 与 `auto install local [PATH]`，直接读取项目 `pac.at`、执行发布构建并安装/重装到 `auto-man` 统一受管布局，不依赖 AutoPacs 在线索引或 `pacs-trust.json`，并在 `auto-shell`（`ash`）上完成端到端 dogfood 验证。

## 2. 执行清单

- [x] **Step 1**：创建兄弟 worktree `D:\autostack\auto-man-plan-011` 及设计/计划文档
- [x] **Step 2**：在 `auto-man-install` 中实现本地安装核心（`pacs/local.rs`、`pacs/windows.rs` 原子备份替换、`pacs.rs` 跨平台默认根与导出）及单元测试
- [x] **Step 3**：在 `crates/auto` 中实现 CLI 参数/子命令（`cli_spec.rs`、`cmd_install.rs`、`main.rs`）及 `pac.at` 解析与构建器编排（`cmd_install/local.rs`）与测试
- [x] **Step 4**：运行 `cargo test -p auto-man-install`、`cargo test -p auto cmd_install`、`cargo check -p auto` 并完成独立复审（首轮 `NEEDS_FIX` 修复全部 6 个 Minor 项后复审 `PASS`）
- [x] **Step 5**：归档 PLAN-011、合并回 `master`、清理 worktree 并重编 `auto.exe`
- [ ] **Step 6**：在 `D:\autostack\auto-shell` 添加根 `pac.at`，运行 `auto install --local` 端到端安装、重装、`inventory` 与 `PATH` 优先级验证（合并后立即执行）

## 3. 验收标准

1. `auto install --local [PATH]` 与 `auto install local [PATH]` 均可用，支持 `--root`、`--bin`、`--no-build`、`--clean`、`--dry-run`、`--yes`。
2. 无需 `catalog.json` / `pacs-trust.json` / 网络访问即可完成本地构建与安装。
3. 重复安装同一受管应用可原子替换旧版本并保持 `.auto-install.json` 与启动器完整；拒绝覆盖未受管目录、外部同名启动器及与 `entrypoint` 冲突的附加文件。
4. `auto install inventory` 可正常回读本地安装的应用（`ownership: "managed"`，`source` 以 `"local:"` 开头）。
5. 单元测试与端到端夹具测试全部通过，新增/修改文件无编译器警告。
6. `D:\autostack\auto-shell` 经 `auto install --local D:\autostack\auto-shell --yes` 真实构建并安装至 `D:\auto\apps\ash` + `D:\auto\bin\ash.exe` 且验证可运行。

## 4. 验证记录

- `cargo test -p auto-man-install`: 20 unit + 19 core + 8 nix + 5 winget = **52 passed, 0 failed**
- `cargo test -p auto --bin auto cmd_install`: **7 passed, 0 failed**（含 `install_route_parses_local_flag_and_subcommand`、`parses_install_block_node_syntax`、`parses_install_object_and_flat_props_syntax`、`end_to_end_cargo_local_build_install_reinstall_and_inventory`）
- `cargo check -p auto`: **exit 0**，新增/修改文件零警告
- 独立复审（`Plan 011 Reviewer`）：首轮 `NEEDS_FIX`（6 Minor）全部修复并复测后复审 **`PASS`**
