# Install 搜索面板与轻量软件管理界面契约（PLAN-007 / PLAN-010 SD-01）

- **状态**：active（as-built @ PLAN-007，2026-12-21；回环 HTTP 宿主按 PLAN-010，2026-12-25）
- **接口**：`auto.install/1`（`schema_version: 1`）
- **实现**：可选 workspace 成员 `crates/auto-man-install-ui`（含 `auto-install-ui-host`）、AutoUI 应用与 FeaturePack `apps/install-ui/`、打包定义 `packaging/nix/auto-install-ui.nix` 与 `packaging/desktop/autonix-install.desktop`。独立 Auto Store 与本仓服务的联调入口见 §4。
- **边界**：`auto-man-core` 与 `auto-man-install` 保持零 UI 依赖；`SD-02`（`auto-ui` 框架增量）无需修改框架，已移除。

## 1. 搜索、详情与状态规则

1. 查询字符串仅作纯文本检索，永不拼接 shell 执行；`Enter` 仅打开详情页，不直接提交安装。
2. 系统预装项（`Ownership::System`）只读、无卸载动作；未支持平台标记 `Availability::Unsupported`；S2 开发环境套件（`ItemKind::Environment`）无假安装动作；未知下载大小保持 `None`。
3. 异步查询使用单调递增 `query_rev`：晚于新查询到达的旧响应（`rev < query_rev`）必须丢弃，不得覆盖新查询选中项。
4. 写操作严格遵循 `plan` → `submit(plan_id, idempotency_key, drive=false)` → 后台线程 `drive()` → 独立回读；目录修订变化后旧计划拒绝（`Code::StateChanged`）。

## 2. 授权与 FeaturePack（`installfp` 0.1.0）

1. 所有调用携带 `CallerAuth { interface_version, cred }`。
2. `interface_version != "auto.install/1"` 或无对应操作权限（如只读主体请求 `plan`/`submit`/`retry`）在接触 `InstallService` 前拒绝（`backend_call_count == 0`）。
3. 独立 App、嵌入式 FeaturePack（导出 `FpInstallSearch`）与 `auto install` CLI 共享同一用户状态目录、已保存安装根、profile 写锁与任务 ID，见 §4.6。
4. `retry` 需要同时具备 `retry` 与 `plan` 权限，两项都在读取任务或目录前校验；只有 `failed` 或 `interrupted` 且 `failure.retryable = true` 的任务可以重新预览，成功或不可重试任务拒绝（`Code::UnsupportedAction`）。

## 3. 窗口与后台生命周期

1. `Esc` 与关闭窗口不取消已提交任务；无取消按钮（未实现真实取消前不暴露）。
2. `can_exit()` 仅在 `open_windows == 0 && !has_active_tasks()` 时返回 `true`。
3. 重开窗口调用 `reopen_and_reconcile()` 从 `InstallService` 重新读取权威任务与已安装状态。
4. 打包交付仅面向用户级入口（`Exec=auto-install-ui-host`），不接管 COSMIC Launcher 或全局热键。

## 4. 回环 HTTP 宿主（Auto Store 联调，PLAN-010）

1. **受信启动与接口核对**：`auto-install-ui-host` 只监听 `127.0.0.1`，默认端口 `17851` 保留给旧调用。受信启动方显式选择非默认空闲回环端口，经 `AUTO_INSTALL_PORT`（1–65535）配置宿主；非法值或 `0` 直接失败，不回退默认端口。启动方在确认宿主成功绑定且 `GET /api/health` 返回 `interface: "auto.install/1"`、`schema_version: 1`、`status: "ok"` 后才向 Store 注入地址和本会话身份。健康检查只核对接口，不能代替实例来源确认；端口占用、绑定失败或接口不匹配时停止连接，不向未知监听者发送凭据。日志、错误与证据不记录真实凭据。
2. **策略与调用身份**：宿主从 `AUTO_INSTALL_POLICY` 或用户状态目录的 `policy.json` 读取策略。所有受保护调用先按 `CallerAuth` 校验 `interface_version` 与操作权限，再访问 `InstallService`；拒绝时 `backend_call_count` 不增加。受保护 GET 使用 `Authorization: Bearer <会话凭据>`，查询参数携带 `interface_version=auto.install/1`；旧 GET 继续接受 `cred` 查询参数。同一请求同时提供两种凭据来源视为冲突并拒绝（400）；格式错误的 Bearer 头拒绝（403）；缺少凭据时按既有未知凭据拒绝（403）。POST 继续在 JSON 中传 `interface_version` 与 `cred`。`GET /api/health` 不需要凭据。旧 `apps/install-ui` 与 FeaturePack 的 `cred` 参数保持兼容。
3. **请求边界与解析**：一次连接只处理一个完整 HTTP/1.1 请求，响应后关闭连接。请求头（不含结束 CRLF CRLF）上限 16 KiB，声明的 JSON 正文上限 1 MiB，整个请求读取超时 5 s。按 `Content-Length` 读完整个正文后才分派；截断的请求头/正文、长度不符（不足或超出）、无效 UTF-8、无效百分号转义、重复参数/重复 `Content-Length`、`Transfer-Encoding` 都在调用会话前拒绝（400）。查询参数按 UTF-8 表单规则只解码一次：`+` 与 `%20` 为空格，字面 `+` 用 `%2B`；重复查询键拒绝。业务错误直接返回 `InstallError { code, message, detail? }`，沿用既有状态码映射（400 参数/版本、403 权限/不支持动作、404 未知识别/计划/任务、409 状态变化/幂等冲突/占用、500 其余，其中 `plan_expired` 沿用既有 500 回退）；`op`/`scope` 等解析错误为 `invalid_argument`。CLI 的错误封装不变。
4. **同步隔离与错误**：搜索、清单、任务读取、预览、提交和重试可能访问同步文件、子进程或网络，统一送入 Tokio 阻塞线程池；HTTP 读写留在异步任务内。等待阻塞调用时不持有会话状态锁，因此健康检查和其他请求可不被慢目录调用阻塞。网络失败必须作为结构化错误返回，不得吞成空目录。阻塞工作线程 panic/取消时转为有界 `provider_failed` 响应（500），并在宿主日志留下操作名与诊断，宿主继续服务。
5. **持久任务与重试**：`POST /api/plan` 只生成预览；`POST /api/submit` 仅接受确认后的提交，以 `drive=false` 持久化任务并返回 `SubmitReceipt`（`task_id` 仅证明受理），随后由后台线程驱动 `drive()`。相同计划与幂等键重复提交返回 `existing` 及同一任务；同键不同目标返回 `idempotency_conflict`；目录修订、计划过期或状态令牌变化返回 `state_changed`/`plan_expired`，拒绝时不激活应用。后台驱动必须覆盖旧任务完成与下一任务入队的交错，不丢失新入队任务。客户端断开或窗口关闭不取消任务；重连后按任务 ID 和幂等键回读，宿主崩溃后的恢复继续遵循既有对账协议。`POST /api/retry` 仅针对可重试失败/中断任务返回新 `Plan`，不提交、不激活；确认新计划后另行提交。不新增 HTTP `run`、启动应用或取消接口。
6. **与 CLI 共享状态**：宿主与 `auto install` CLI 使用同一用户状态目录（`AUTO_INSTALL_STATE_DIR`）、`tasks.json`、`plans/`、`profile.lock`、已保存安装根与提供方回读。HTTP、CLI `auto install task <id>` 与 `auto install inventory` 必须回读同一任务 ID、版本、来源和实际安装状态；关闭客户端后任务仍由宿主后台线程完成。Core 不链接 GUI，也不从 Store 接收任意命令、包地址或安装脚本。

## 5. Store 联调样例（去除凭据）

以下样例只使用占位符，不包含真实会话凭据；正式凭据由受信启动方在运行时注入 `policy.json` 或调用方环境，不写入仓库、日志或证据。

1. **受信启动（PowerShell 示例）**：选择非默认空闲回环端口，确认健康接口后才注入地址和凭据。

```powershell
$state = "$env:LOCALAPPDATA\auto-man\install"
$env:AUTO_INSTALL_STATE_DIR = $state
$env:AUTO_INSTALL_PORT = "17861"   # 启动方取得的空闲非默认端口
$env:AUTO_INSTALL_POLICY = "$state\policy.json"
$proc = Start-Process -FilePath "C:\<auto-man>\auto-install-ui-host.exe" -PassThru -NoNewWindow
# 轮询 GET /api/health，确认 interface=auto.install/1、schema_version=1、status=ok 后再把地址和本次凭据交给 Store
```

`policy.json` 形状（`<session-cred>` 为运行时替换的占位符）：

```json
{"entries":[{"cred":"<session-cred>","principal":"auto-store","operations":["search","inventory","plan","submit","task","retry"]}]}
```

2. **健康、目录与预览（成功响应）**：

```http
GET /api/health HTTP/1.1
-> 200 {"interface":"auto.install/1","schema_version":1,"status":"ok"}

GET /api/catalog?interface_version=auto.install%2F1&q=auto-scape HTTP/1.1
Authorization: Bearer <session-cred>
-> 200 {"schema_version":1,"interface":"auto.install/1","platform":{...},"catalog_revision":"...","query":"auto-scape","entries":[{"id":"auto-scape","title":"AutoScape","availability":"supported","mapping":{"provider":"auto-pacs","package_id":"auto-scape","source":"...","scope":"user","version":"..."},"actions":["install"],...}]}

POST /api/plan HTTP/1.1
{"interface_version":"auto.install/1","cred":"<session-cred>","id":"auto-scape","op":"install","scope":"user"}
-> 200 {"plan_id":"<plan-id>","op":"install","id":"auto-scape","target":{"provider":"auto-pacs","package_id":"auto-scape","scope":"user","source":"..."},"target_version":"...","estimated_download_bytes":55808897,"requires_elevation":false,"install_path":"...","catalog_revision":"...",...}

POST /api/submit HTTP/1.1
{"interface_version":"auto.install/1","cred":"<session-cred>","plan_id":"<plan-id>","idempotency_key":"store-first-install-1"}
-> 200 {"schema_version":1,"interface":"auto.install/1","task_id":"<task-id>","status":"created","state":"queued"}

GET /api/tasks/<task-id>?interface_version=auto.install%2F1 HTTP/1.1
Authorization: Bearer <session-cred>
-> 200 {"task_id":"<task-id>","op":"install","id":"auto-scape","state":"succeeded",...}
```

3. **拒绝响应**（均为结构化 `InstallError`，服务调用前拒绝）：

```http
GET /api/catalog?interface_version=auto.install/1&cred=<redacted> HTTP/1.1
Authorization: Bearer <redacted>
-> 400 {"code":"invalid_argument","message":"conflicting caller credentials: send Authorization Bearer or query `cred`, not both"}

GET /api/catalog?interface_version=auto.install%2F99&q= HTTP/1.1
Authorization: Bearer <session-cred>
-> 400 {"code":"invalid_schema","message":"unsupported interface_version `auto.install/99`; expected `auto.install/1`"}

POST /api/plan HTTP/1.1
{"interface_version":"auto.install/1","cred":"<readonly-cred>","id":"auto-scape","op":"install","scope":"user"}
-> 403 {"code":"unsupported_action","message":"permission_denied: principal `...` is not authorized for `plan`"}

POST /api/plan HTTP/1.1
{"interface_version":"auto.install/1","cred":"<session-cred>","id":"not-present","op":"install","scope":"user"}
-> 404 {"code":"unknown_id","message":"`not-present` is not in the catalog"}

POST /api/submit HTTP/1.1
{"interface_version":"auto.install/1","cred":"<session-cred>","plan_id":"<stale-plan-id>","idempotency_key":"..."}
-> 409 {"code":"state_changed","message":"the catalog changed since preview ...; run plan again"}
```

补充：`POST /api/retry` 对成功或不可重试任务返回 `403 {"code":"unsupported_action",...}`；对可重试的失败/中断任务只返回一个新的 `Plan`，不提交、不激活。旧 `cred` 查询参数与 `GET /api/catalog?interface_version=auto.install/1&cred=...` 保持兼容。
