# PLAN-011：版本化原子更新、回滚与文件级增量更新

- **状态**：Stage 1 / Stage 2 / Stage 3 已实现
- **日期**：2026-12-25
- **路线对齐**：[auto-install-roadmap.md](../roadmaps/auto-install-roadmap.md)（M2-A / M2-B / M4）
- **关联计划**：
  - [AutoPacs 008：增量 Filemap 与自动更新管线](../../../auto-pacs/docs/plans/008-incremental-filemap-and-update-pipeline.md)
  - [Auto Store 003：自动检查更新与一键更新体验](../../../auto-store/docs/plans/003-auto-update-ux.md)

## 1. 目标

在纯 Rust 的 `auto-man` 安装核心内分三阶段演进应用更新能力：

1. **Stage 1（v1.1 · M2-A）**：版本目录隔离与原子切换 + `Op::Update` + 失败/手工回滚（`rollback`），在不中断运行中旧版进程的前提下完成更新准备与切换，同时保持已有平铺首装布局完全兼容。
2. **Stage 2（v1.2 · M2-B）**：多文件应用文件级增量更新。复用同一个 GitHub Release `.zip` 与可选 `.filemap.json`（`auto-pacs-filemap/1`），通过 HTTP `Range` 仅拉取发生变更的 ZIP 条目，本地未变文件经 SHA-256 复核后**零 symlink 复制复用**；任何基线缺失、Range 失败或校验不一致均透明回退全量 ZIP 下载。
3. **Stage 3（v2.0 · M4，路线规划）**：面向大体积单文件主程序的纯 Rust `zstd --patch-from` 字节级二进制差分，还原后强制校验目标 SHA-256，失败自动回退全量下载。

## 2. Stage 1 目录布局与状态文件

- **稳定应用根**：`<root>/apps/<id>/`（`plan.install_path` 保持不变）。
- **首次安装（`Op::Install`）**：维持既有平铺布局，保证现有首装测试与历史安装零破坏。
- **应用更新（`Op::Update`）**：
  - 新版本先解压校验到 `<root>/apps/<id>/versions/.auto-stage-*`，通过后重命名为 `<root>/apps/<id>/versions/<new_ver>/`。
  - 版本目录内写入本地收据 `versions/<new_ver>/.auto-install.json`（含 `previous_version`）。
  - 取得 `.auto-pacs.lock` 后，按顺序原子替换应用根目录指针文件：
    1. `.auto-app-state.json`（schema `1`，记录 `active_*` 与 `previous_*` 的版本、相对目录、入口与归档 SHA-256）
    2. `.auto-launch-target`（内容为 `versions/<new_ver>/<entrypoint>`，现有 Windows/Linux 启动器与 `verified_launch_target()` 原生支持子目录相对路径）
    3. `.auto-install.json`（根活动收据，更新 `version`、`entrypoint`、`archive_sha256`、`previous_version`）
  - 最佳努力清理比 `previous_version` 更旧的历史版本目录（遇到运行中文件锁时跳过，绝不阻塞本次更新）。
- **回滚（`rollback`）**：
  - 校验 `.auto-app-state.json` 中的 `previous_*` 字段与目标可执行文件真实存在且位于应用目录内。
  - 互换 `active_*` 与 `previous_*` 并原子更新上述三个文件，返回 `RollbackReceipt`。

## 3. 接口与契约

- `contract.rs`：
  - `InstalledEntry` 新增可选字段 `previous_version: Option<String>`（`#[serde(default, skip_serializing_if = "Option::is_none")]`）。
  - 新增 `RollbackReceipt`。
- `PacsProvider`：
  - `Index::catalog()` 声明 `support.update = true`。
  - `catalog_entry()` 仅在远端版本严格高于已安装版本时（semver 比较，或不等的非 semver）保留 `Op::Update`。
  - `resolve_at()` 对 `Op::Update` 校验 `target_ver > current_ver`，拒绝同版或降级。
  - `execute_with_progress()` 与 `desired_met()` 支持 `Op::Update`。
- `InstallService::rollback(&self, id: &str) -> Result<RollbackReceipt>`。
- `auto-man-install-ui`：
  - 授权策略新增 `"rollback"`。
  - HTTP 回环宿主新增 `POST /api/rollback`（请求体同 `POST /api/launch`：`{ interface_version, cred, id }`）。
- CLI：`auto install rollback <id>`。

## 4. Stage 2 文件级增量更新（`auto-pacs-filemap/1` + HTTP `Range`）

- `Artifact` 新增可选字段 `filemap_url` 与 `filemap_sha256`（必须成对出现，`filemap_url == format!("{}.filemap.json", entry.url)`）。
- `try_stage_incremental()` 流程：
  1. 若无 filemap 或旧版缺少 `resources/release-manifest.json`，直接返回 `Ok(None)` 回退全量 ZIP。
  2. 下载并校验 filemap SHA-256、`schema == "auto-pacs-filemap/1"`、`zip_bytes`、`zip_sha256` 与条目上限（`<= 10_000`）。
  3. 对每个新条目，若旧清单中存在相同 `(bytes, sha256)` 且非 manifest，按 `copy_checked` 本地复制并复核 SHA-256（**严禁 symlink**）；若本地文件损坏则重新加入 Range 下载队列。
  4. 合并相邻/邻近（间隔 `<= 4096 B`、单请求 `<= 8 MiB`）的字节区间，向远端 ZIP 发送 `Range: bytes=start-end`（严格要求 HTTP `206 Partial Content`）。
  5. 对每个拉取的条目按 `method`（`0` raw / `8` deflate）解压，校验 CRC-32、`uncompressed_size` 与 SHA-256，设置 Unix 可执行位。
  6. 与全量解压共用 `verify_staged_manifest()` 完整核验清单；任何失败立即清理并回退全量 ZIP。

## 5. 安全与兼容性不变量

- 严禁创建符号链接或目录联接（Windows 非管理员与工作树规则）。
- `.auto-app-state.json` 列入 ZIP 保留名，禁止制品覆盖。
- 生产环境 HTTP `Range` 客户端保持 `https_only(true)` 与既有重定向白名单；明文回环 HTTP 仅限稳定测试夹具 `fixture_base_url`（`http://127.0.0.1:<port>`）。
- 未验签或校验失败的文件绝不进入激活态。

## 6. 验收门禁

- **Stage 1**：
  - Linux 集成测试：v1.0.0 安装与启动 -> v1.1.0 更新期间旧文件完好可读 -> 新版启动输出 v1.1.0 -> `catalog_view` 不再提示重复更新 -> 回滚切回 v1.0.0 -> 再次更新至 v1.1.0 成功。
  - `auto-man-install`、`auto-man-install-ui`、`auto` 测试全过并重建 `auto` 与 `auto-install-ui-host`。
- **Stage 2**：
  - 真实本地 HTTP/1.1 `Range` 服务器测试：256 KiB 未变资产零重复下载，实际传输字节 `< 25%` 全量 ZIP 且目标文件非 symlink。
  - 本地资产损坏时自动重新经 `Range` 拉取并校验通过。
  - 服务端对 `Range` 返回错误/非 `206` 时透明回退全量 ZIP 并成功。
