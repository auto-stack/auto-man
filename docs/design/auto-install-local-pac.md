# AutoMan：本地 `pac.at` 构建与安装模式设计

**设计状态：已批准 · 2026-12-25 · 对应计划：[PLAN-012](../plans/archived/012-local-pac-install.md)**

本文为 `auto-man`（CLI 命令 `auto`）补充**本地安装模式**，允许开发者或用户在**不查询远端 AutoPacs 索引**、**不需要 `pacs-trust.json`** 的前提下，直接读取本地项目的 `pac.at`，执行发布构建（release build），并将产物原子安装或重装到 `auto-man` 统一受管目录布局中。

---

## 1. 背景与目标

`auto install <app>` 目前通过 AutoPacs 签名索引或本机 `catalog.json` 查找可安装应用。对于仍在本地开发、尚未上架 AutoPacs、或需要直接从源码构建最新版的仓库（例如 `auto-shell` / `ash`），缺少一条基于 `pac.at` 的标准本地安装路径。

本设计实现以下目标：

1. **跳过 AutoPacs 查询**：本地模式直接读取目标目录（默认当前目录 `.`）的 `pac.at`，不请求 `https://pacs.auto-lang.cn`，也不要求 `pacs-trust.json` 或 `catalog.json`。
2. **复用统一安装布局**：沿用 [统一安装底座设计](auto-install-unified-base.md) 的目录结构（`<root>/apps/<id>/` + `<root>/bin/<id>.exe` 启动壳或 POSIX 包装脚本 + 用户 `PATH` 注册 + `.auto-install.json` 回执）。
3. **支持安全重装 / 升级**：本地构建经常反复重装。激活阶段对已有受管目录执行同卷备份与原子替换，同时拒绝覆盖未受管目录或外部同名启动器文件。
4. **`inventory` 可见性**：本地安装写入与 AutoPacs 一致的 `.auto-install.json` 回执（`index_url` 标记为 `local:<source_dir>`，`archive_sha256` 记录主二进制的 64 位小写 SHA-256），因此 `auto install inventory` 可直接回读受管状态。

---

## 2. CLI 契约

支持两种等价入口：

```text
auto install --local [PATH] [OPTIONS]
auto install local [PATH] [OPTIONS]
```

| 参数 | 说明 |
|---|---|
| `PATH` | 项目目录或 `pac.at` 文件路径，默认为当前目录 `.` |
| `--root <DIR>` | 覆盖本次安装根目录（默认读取已配置的 `pacs-install-root.json`，未配置时使用平台默认根；显式传入 `--root` 不改写持久配置） |
| `--bin <NAME>` | 覆盖目标二进制名（优先于 `pac.at` 中的 `bin` / `artifact` / `release_bin` / `desktop_exe`） |
| `--no-build` | 跳过构建步骤，直接安装已存在的发布产物 |
| `--clean` | 安装成功后执行构建清理（Cargo 项目运行 `cargo clean`） |
| `--dry-run` | 仅解析 `pac.at`、计算构建命令与目标路径并输出预览，不执行构建或写入磁盘 |
| `--yes` | 跳过交互确认提示 |

约束：
- `auto install --local` 不能与子命令或 `--op uninstall|remove` 混用（返回退出码 `2`）。
- `--root` / `--bin` / `--no-build` / `--clean` / `--dry-run` 仅允许在 `--local` 或 `auto install local` 模式下使用（否则返回退出码 `2`）。
- `--format json` 或 `--ai` 模式下，构建子进程的标准输出重定向到 stderr，保持 CLI stdout 为纯净 JSON。

---

## 3. `pac.at` 声明与解析优先级

优先使用 `auto_man_runtime::config_engine::parse_file` 解析 `pac.at`。支持三种写法，按优先级由高到低合并：

1. `install { ... }` 子块节点
2. `install: { ... }` 对象属性
3. 顶层扁平属性

支持字段：

| 字段 | 用途 | 默认 / 回退 |
|---|---|---|
| `name` | 项目名（必填） | 无 |
| `id` | 安装包 ID（仅从 `install { id }` / `install: { id }` 读取，须符合 `is_id`：小写 ASCII 字母、数字、单连字符） | `name` |
| `title` | 展示标题 | `name` |
| `version` | 版本号 | `Cargo.toml` 的 `[package].version`，否则 `"0.0.0-local"` |
| `lang` | 语言标识（如 `"rust"`） | 空 |
| `builder` | `"cargo"` \| `"command"` \| `"auto"` | 自动推断 |
| `package` | Cargo `-p` 包名 | 无 |
| `bin` | 目标二进制名 | `id` |
| `manifest` / `cargo_manifest` | 相对或绝对 `Cargo.toml` 路径 | 项目根 `Cargo.toml` |
| `features` | 字符串或字符串数组，传给 `--features` | 无 |
| `no_default_features` | 布尔值，传给 `--no-default-features` | `false` |
| `target_dir` | 自定义 Cargo `target` 目录 | `CARGO_TARGET_DIR` 或 `<manifest_dir>/target` |
| `artifact` / `release_bin` / `desktop_exe` | 相对于项目根的发布产物路径（显式 `--bin` 时忽略） | 按 builder 规则推导 |
| `build_cmd` | 自定义构建命令（字符串或数组，用于 `builder: "command"`） | 无 |
| `resources` / `extra_files` | 随主程序复制的附加相对文件列表 | 空 |

示例（`auto-shell/pac.at`）：

```auto
name: "ash"
version: "0.5.1"
title: "AutoShell"
description: "ASH - A modern shell environment using AutoLang as the scripting language"
lang: "rust"

install {
    package: "ash"
    bin: "ash"
}
```

---

## 4. 构建器选择规则

1. **Cargo (`BuilderPlan::Cargo`)**：`builder == "cargo"`，或未显式指定且满足 `lang == "rust"`、`manifest`/`package` 非空、或存在 `<project_dir>/Cargo.toml`。
   - 执行：`cargo build --release [--manifest-path ...] [-p ...] [--bin ...] [--no-default-features] [--features ...] [--target-dir ...]`。
   - 产物路径：若声明了 `artifact`/`release_bin`/`desktop_exe` 且未传 CLI `--bin`，取 `<project_dir>/<rel>`（Windows 下缺少 `.exe` 时兼容探测 `.exe`）；否则取 `<effective_target_dir>/release/<bin><EXE_SUFFIX>`。
2. **自定义命令 (`BuilderPlan::Command`)**：`builder == "command"` 或声明了 `build_cmd`。
   - 在 `project_dir` 执行 `build_cmd`，要求显式声明产物路径。
3. **Auto 构建器 (`BuilderPlan::Auto`)**：其余场景。
   - 调用 `auto_man_runtime::Automan::new(&project_dir, config)` 执行 `scan()` + `build()`，要求显式声明产物路径。

---

## 5. 目录布局与原子重装语义

沿用 `pacs::layout::Layout`：

- Windows：默认 `%LOCALAPPDATA%\auto`（可通过 `pacs-install-root.json` 或 `--root` 指定）。
  - `<root>/apps/<id>/<entrypoint>`
  - `<root>/apps/<id>/.auto-install.json`
  - `<root>/apps/<id>/.auto-launch-target`
  - `<root>/bin/<id>.exe`（内嵌 `auto-pacs-launcher.exe` 启动壳）
- Unix：默认 `$XDG_DATA_HOME/auto` 或 `$HOME/.local/share/auto`。
  - `<root>/apps/<id>/<entrypoint>`（模式 `0o755`）
  - `<root>/apps/<id>/.auto-install.json`
  - `<root>/bin/<id>`（带 `# auto-man-local-launcher` 标记的可搬移 POSIX 包装脚本，模式 `0o755`）

安全与事务不变量：
- 在 `layout.apps()` 内创建 `.auto-stage-*` 暂存目录，写入完整载荷、回执与启动目标并 `sync_all()` 后再激活。
- 获取 `<root>/.auto-pacs.lock` 排他锁。
- 若 `<root>/bin/<id>`（或 `.exe`）已存在且不是本工具生成的启动器，拒绝覆盖并返回 `Code::StateChanged`。
- 若 `<root>/apps/<id>` 已存在：
  - 必须是目录且包含 `receipt.id == id` 的合法 `.auto-install.json`；否则拒绝覆盖并返回 `Code::StateChanged`。
  - 先将旧目录重命名为同卷 `.auto-backup-{id}-{pid}-{now_ms}`，再将新载荷重命名到 `<root>/apps/<id>`。
  - 若旧目录因运行中被占用而返回 `PermissionDenied`，明确提示进程可能正在运行。
  - 若新载荷重命名失败，尽力将备份重命名回 `<root>/apps/<id>`；成功后尽力清理备份目录。
- 仅在首次未配置 `pacs-install-root.json` 且未传 `--root` 时持久化默认根目录，确保后续 `auto install inventory` 可发现已安装应用。
