use auto_diagnostics::error::AutoError;
use clap::Parser;
use log::info;
use miette::{MietteHandlerOpts, Result};
use serde_json::json;
use std::path::PathBuf;

use cli_spec::{init_logger, println_logo, Cli, Commands, DeviceAction, OutputFormat};
use diag::{format_error_json, format_success_json, output_success, to_miette_err};

mod cmd_a2c_stdlib;
#[cfg(feature = "ape")]
mod cmd_ape;
// PLAN-816 T-05：UI 域子命令模块（ui-extra）——Core 形态缺席，分发臂
// 具名失败；cmd_autodesk 在 Core 形态以桌面协议缺席 stub 提供（孵化
// 标记永不认领 / -q 具名失败），Run 臂调用面保持编译。
#[cfg(feature = "ui-extra")]
mod cmd_autodesk;
#[cfg(not(feature = "ui-extra"))]
mod cmd_autodesk {
    //! Core 形态 stub：桌面协议宿主面不链接——run_if_client_entry 永不
    //! 认领（③ 独立形态现行行为），render-queue 具名失败。
    pub fn run_if_client_entry(_args: &[String]) -> Option<Result<(), String>> {
        None
    }
    pub fn rqhost_gate_validate(render: Option<&str>, _args: &[String]) -> Result<(), String> {
        Err(format!(
            "render-queue (-q) requires the full profile (ui-extra): desktop protocol host is not linked (render={render:?})"
        ))
    }
    #[allow(dead_code)]
    pub fn rqhost_injected_args(_wellknown: &str, args: &[String]) -> Vec<String> {
        args.to_vec()
    }
}
#[cfg(feature = "ui-extra")]
mod cmd_bp;
mod cmd_docs;
mod cmd_service;
mod cmd_service_export;
mod cmd_stdlib;
// PLAN-816 T-05：runtime ui_ops seam 的工具进程实现（I-TOOL 五操作臂）。
#[cfg(feature = "ui-extra")]
mod cmd_ui;
mod cmd_watch;
mod tool_ui_ops;

// PLAN-014 T-03：CLI 职责四分——解析声明（cli_spec）、诊断/机器输出
// （diag）、命令编排（cmd_*，按面收编 main.rs 巨臂）、分派（本文件
// real_main 保清晰分派）。行为合同 §5.3：help/flag/默认值/机器 JSON/
// stdio/退出码零改；复用既有 cmd 模块与 tool_ui_ops，不造第二工具
// 发现或 owned 进程设施。
mod cli_spec;
// PLAN-982 A 切片（route C）：显式 ACE 候选执行腿（opt-in 特性）。
#[cfg(feature = "ace-candidate")]
mod ace_candidate;
mod cmd_build;
mod cmd_env;
mod cmd_install;
mod cmd_req;
mod cmd_run;
mod cmd_test;
mod cmd_trans;
mod cmd_wizard;
mod diag;

fn load_am_config() -> Option<auto_man_runtime::AmConfig> {
    auto_man_runtime::load_am_config()
}

fn main() -> Result<()> {
    // PLAN-816 T-03: 安装管理服务的 UI seam（runtime 编排的 UI 臂经 compat
    // 门面回调 auto-ui-tools/残留;未安装时 UI 臂具名失败,非 UI 路径不受影响）。
    // PLAN-816 T-05：UI 臂改经真实工具进程（I-TOOL 五操作；无静态 UI
    // 大库 fallback）。惰性发现——非 UI 命令不触达工具。
    tool_ui_ops::install();

    let cli = Cli::parse();

    // The binary is linked with a 4MB stack (see build.rs) so the main thread
    // has enough headroom for both UI (iced needs the main thread) and the
    // parser's deep recursion on complex UI files.
    let result = real_main(cli);
    // PLAN-080 §10-9: main 层 Err 退出审计——Err 路径（会打印 miette 报告）
    // 与外部终止在 exit-audit.log 上一刀切开（Err 有 main_err 行，外部终止
    // 无任何行）。
    if let Err(ref e) = result {
        auto_host_runtime::host_runtime::exit_audit::exit_audit(1, "main_err");
        eprintln!("[X9] main Err: {e:?}");
    }
    result
}

/// ui-extra 形态的 UI 宿主装配：SDK 钩子注册 + provider 实装
///（auto-ui-runtime 单点）。UI 文法由调用方经 `parse_domain` 显式组合，
/// 不再进程级注入；Core 形态无本调用。
#[cfg(feature = "ui-extra")]
fn install_ui_host_capabilities() {
    auto_host_runtime::set_ui_host_install_hook(|| {
        auto_ui_runtime::install_ui_host_capabilities();
    });
    auto_ui_runtime::install_ui_host_capabilities();
}

/// PLAN-982: Resolve the effective ACE UI render target ("vue" or "iced") from
/// explicit `--render` or the project's `pac.at` (evaluated via the ACE config
/// engine). Returns `Err` when `pac.at` exists but fails config evaluation so
/// the real config diagnostic is never swallowed as `unsupported-command`.
#[cfg(feature = "ace-candidate")]
fn resolve_candidate_ui_render(
    dir: Option<&str>,
    render: Option<&str>,
) -> Result<Option<&'static str>, String> {
    let classify = |s: &str| match s.trim().to_ascii_lowercase().as_str() {
        "vue" => Some("vue"),
        "iced" => Some("iced"),
        "vm" => Some("vm"),
        _ => None,
    };
    if let Some(r) = render {
        return Ok(auto_man_runtime::automan::checked_desktop_render(r).or_else(|| classify(r)));
    }
    let root = std::path::Path::new(dir.unwrap_or("."));
    let pac_at = root.join("pac.at");
    if !pac_at.is_file() {
        return Ok(None);
    }
    let cfg = auto_man_runtime::config_engine::parse_file(&pac_at, &auto_val::Obj::new())
        .map_err(|e| e.to_string())?;
    let prop = match cfg.root.get_prop("render") {
        auto_val::Value::Nil => cfg.root.get_prop("backend"),
        v => v,
    };
    if matches!(prop, auto_val::Value::Nil) {
        return Ok(None);
    }
    Ok(classify(&prop.to_astr()))
}

/// PLAN-982: Propagate the ACE UI lane selection env var to child `auto-ui-tool`
/// when `ace-candidate` is active for Vue or Iced projects, scrubbing the
/// opposing lane variable so inherited shell env never leaks across targets.
/// Suppresses human banner output under `--ai` / `--format json`.
#[cfg(feature = "ace-candidate")]
fn propagate_candidate_ui_lane(
    ai_mode: bool,
    dir: Option<&str>,
    render: Option<&str>,
) -> miette::Result<()> {
    if crate::ace_candidate::legacy_explicitly_requested() {
        return Err(miette::miette!(
            "ace.engine/legacy-retired: explicit AUTO_ACE_CANDIDATE=0/legacy is retired on Windows (PLAN-1275)"
        ));
    }
    if let Some(unknown) = crate::ace_candidate::unknown_explicitly_requested() {
        return Err(miette::miette!(
            "ace.engine/unknown-engine: unknown AUTO_ACE_CANDIDATE `{unknown}` (expected `1`, `true`, `ace`, or `av`)"
        ));
    }
    if let Ok(raw) = std::env::var("AUTO_UI_ACE_VUE") {
        let trimmed = raw.trim().to_ascii_lowercase();
        if matches!(trimmed.as_str(), "0" | "false" | "no" | "legacy" | "vm") {
            return Err(miette::miette!(
                "ace.vue/legacy-retired: AUTO_UI_ACE_VUE={raw} is retired on Windows; omit it or set `1`"
            ));
        }
    }
    if !crate::ace_candidate::selected() && !cfg!(windows) {
        return Ok(());
    }
    match resolve_candidate_ui_render(dir, render) {
        Ok(Some("vue")) => {
            std::env::remove_var("AUTO_UI_ENGINE");
            std::env::set_var("AUTO_UI_ACE_VUE", "1");
            if !ai_mode {
                println!("  ACE vue lane: AUTO_UI_ACE_VUE=1 (generation via auto-ui-tool)");
            }
        }
        Ok(Some("iced")) => {
            std::env::remove_var("AUTO_UI_ACE_VUE");
            std::env::set_var("AUTO_UI_ENGINE", "a2r");
            if !ai_mode {
                println!("  ACE iced lane: AUTO_UI_ENGINE=a2r (A2R via auto-ui-tool)");
            }
        }
        Ok(Some("vm")) if cfg!(windows) => {
            return Err(miette::miette!(
                "ace.ui/vm-retired: renderer `vm` is retired on Windows; use `av`, `iced`, or `vue`"
            ));
        }
        _ => {}
    }
    Ok(())
}

/// 候选腿未实现、必须具名拒绝的 run 家族子命令（`None` = 走既有分派）。
fn candidate_unsupported_command(command: Option<&Commands>) -> Option<&'static str> {
    #[cfg(feature = "ace-candidate")]
    {
        if !crate::ace_candidate::selected() {
            return None;
        }
        match command {
            // PLAN-982（U0 + v0.6 UI 双端裁定）：**Vue 与 Iced 目标的 run 分派接通**——
            // 显式 `--render vue|iced` 或 `pac.at` 声明 `render: "vue"|"iced"` 走
            // auto-ui-tool ACE 通道；若 `pac.at` 存在但求值失败则放行至 `cmd_run`
            // 显式报出真实配置诊断（不吞错冒充 unsupported-command）；缺 pac 或
            // 其它未迁移目标（vm 等）保持具名拒绝。
            Some(Commands::Run {
                dir, render, args, ..
            }) => {
                if args.iter().any(|a| {
                    a == "--autodesk-shell"
                        || a == "--autodesk-incubate"
                        || a == "--autodesk-launcher"
                        || a.starts_with("--autodesk-client=")
                }) {
                    None
                } else {
                    match resolve_candidate_ui_render(dir.as_deref(), render.as_deref()) {
                        Ok(Some(_)) | Err(_) => None,
                        Ok(None) => Some("run"),
                    }
                }
            }
            Some(Commands::Service { .. }) => Some("service"),
            Some(Commands::ServiceExport { .. }) => Some("service-export"),
            // PLAN-982（EXEC，round 186/189）：**`auto test` 分派接通**——候选腿
            // 经 ACE 项目测试门（lang 侧 `run_ace_project_tests`，宿主
            // ProjectHost 为 971 已备形状）；round 189 起 `--filter` 一并接通
            //（legacy 匹配/退出语义：限定名子串、执行前筛选、零匹配＝退出 0）。
            // `test:ui`（Playwright 面）保持具名拒绝。
            Some(Commands::Test { .. }) => None,
            Some(Commands::TestUi { .. }) => Some("test-ui"),
            // PLAN-982（EXEC，round 187）：**`auto debug` 分派接通**——候选腿
            // 经 ACE 调试门（971 形状：入口断点 + continue 到终态）。交互式
            // GDB 面与 agent 协议保持具名拒绝（未迁移）。
            Some(Commands::Debug { agent: false, .. }) => None,
            Some(Commands::Debug { .. }) => Some("debug"),
            // PLAN-982（EXEC，round 187）：**`auto req` 分派接通**——候选腿
            // 的匿名 one-shot 走 ACE 会话宿主（`run_req_one_shot`），会话化
            // 形态是 wire 客户端（ACE daemon 由候选腿 `serve` 起，legacy
            // 方法名协议兼容），无 legacy 求值分派。
            Some(Commands::Req { .. }) => None,
            _ => None,
        }
    }
    #[cfg(not(feature = "ace-candidate"))]
    {
        let _ = command;
        None
    }
}
fn real_main(cli: Cli) -> Result<()> {
    auto_web::install_http_service_host_if_absent();
    // PLAN-816 T-05：UI 宿主装配先行（ui-extra 形态；见函数注记）。
    #[cfg(feature = "ui-extra")]
    install_ui_host_capabilities();
    // PLAN-779: 宿主能力装配——UI host 启动即注册 frame provider 进程默认
    //（frame_bench adapter；幂等）。auto bin 默认带 ui-extra；无 UI 构建下
    // 本调用随 feature 一起缺席（core 缺席语义=未捕获 0，不损失行为——
    // 无渲染泵进程的 frame 读数本就恒 0）。
    #[cfg(feature = "ui-extra")]
    auto_ui_runtime::ui::frame_provider::install_process_default();
    // PLAN-785: clipboard text adapter 同点装配（if-absent 兼容默认；auto
    // 的 ui-iced 传递开启 auto-lang/ui-iced ⇒ ui-clipboard，门控随形）。
    #[cfg(feature = "ui-extra")]
    auto_ui_runtime::ui::clipboard_provider::install_process_default();
    // PLAN-790: clipboard media adapter 同点装配（if-absent 兼容默认；
    // ui-iced 传递开启 native-clipboard，windows × native-clipboard 双门控
    // 与 adapter 模块一致——非 Windows 不装配）。
    #[cfg(all(windows, feature = "ui-extra"))]
    auto_ui_runtime::ui::clipboard_media_provider::install_process_default();

    // Determine AI mode: -ai flag or --format json
    let ai_mode = cli.ai || matches!(cli.format, Some(OutputFormat::Json));
    // PLAN-982：桥与 A2R 渲染器在**启动时**装配（幂等）——`AUTO_CONFIG_ENGINE=ace`
    // 或 `AUTO_ACE_RUST=ace` 因此在没有 `AUTO_ACE_CANDIDATE` 时也能工作；未安装时
    // `config_engine` 仍会可观测地落到 legacy（`ace` 则具名拒绝）。
    #[cfg(feature = "ace-candidate")]
    {
        if let Err(message) = auto_lang_ace_host::install() {
            eprintln!("auto.ace/install-failed: {message}");
        }
        crate::ace_candidate::install_rust_renderer();
        // PLAN-982（982/RUST · round 200）：包级 A2R 渲染器——多模块工程的
        // rust 目标在 `AUTO_ACE_RUST=ace` 时整工程一次编译；缺席 ⇒ 具名拒绝。
        crate::ace_candidate::install_rust_package_renderer();
        crate::ace_candidate::install_rust_multi_package_renderer();
        crate::ace_candidate::install_script_renderer();
        // PLAN-982（982/C）：包级 A2C 渲染器——`auto build` 的 C 目标在
        // `AUTO_ACE_C=1` 时经它整工程一次编译；缺席（无特性构建）⇒ 具名拒绝。
        crate::ace_candidate::install_c_renderer();
    }
    // PLAN-982 EXEC：候选腿只服务裸脚本入口。它没有实现的 run 家族子命令在
    // 选中候选后**具名拒绝**，不静默落回旧执行器（未知目标不 legacy fallback）。
    // 该拒绝面只在候选构建里存在（`ace_candidate` 模块是特性门控的），默认构建
    // 走既有分派——否则无特性构建会引用不存在的模块。
    #[cfg(feature = "ace-candidate")]
    if let Some(command) = candidate_unsupported_command(cli.command.as_ref()) {
        return crate::ace_candidate::refuse_unsupported_command(ai_mode, command);
    }

    miette::set_hook(Box::new(move |_| {
        Box::new(MietteHandlerOpts::new().terminal_links(true).build())
    }))
    .ok();

    // Set error limit from CLI if provided
    if let Some(limit) = cli.error_limit {
        auto_host_runtime::set_error_limit(limit);
    }

    if cli.debug {
        eprintln!("warning: legacy AutoVM --debug flag retired by PLAN-1317");
    }

    // Plan 555 T08 / Plan 524：裸脚本执行与 dump-lowered 审查面
    //（PLAN-014 T-03 收编 cmd_run；true = 已处理，real_main 直接返回）。
    if cmd_run::run_script_file(
        ai_mode,
        cmd_run::ScriptArgs {
            file: cli.file.clone(),
            dump_lowered: cli.dump_lowered,
            script_args: cli.script_args.clone(),
        },
    )? {
        return Ok(());
    }

    match cli.command {
        // ========== Project Creation ==========
        Some(Commands::New { name, template }) => {
            if !ai_mode {
                init_logger();
                println_logo();
                info!("Creating new project: {}", name);
            }
            if let Some(t) = template {
                auto_man_runtime::Automan::create_by_template(&name, &t).map_err(|e| {
                    if ai_mode {
                        eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                        std::process::exit(1);
                    }
                    miette::miette!("{}", e)
                })?;
            } else {
                auto_man_runtime::Automan::create_app(&name).map_err(|e| {
                    if ai_mode {
                        eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                        std::process::exit(1);
                    }
                    miette::miette!("{}", e)
                })?;
            }
            if ai_mode {
                println!(
                    "{}",
                    format_success_json(json!({"message": "Project created", "path": name}))
                );
            }
        }
        Some(Commands::Init { template }) => {
            if !ai_mode {
                init_logger();
                println_logo();
                info!("Initializing Auto project in current directory");
            }
            if let Some(t) = template {
                auto_man_runtime::Automan::create_by_template(".", &t).map_err(|e| {
                    if ai_mode {
                        eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                        std::process::exit(1);
                    }
                    miette::miette!("{}", e)
                })?;
            } else {
                auto_man_runtime::Automan::create_app(".").map_err(|e| {
                    if ai_mode {
                        eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                        std::process::exit(1);
                    }
                    miette::miette!("{}", e)
                })?;
            }
            if ai_mode {
                println!(
                    "{}",
                    format_success_json(json!({"message": "Project initialized"}))
                );
            }
        }

        // ========== Build & Run ==========
        Some(Commands::Build {
            dir,
            port,
            back_port,
            front_port,
            render,
            scene,
            gen_only,
            strict,
            lenient,
        }) => {
            #[cfg(feature = "ace-candidate")]
            propagate_candidate_ui_lane(ai_mode, dir.as_deref(), render.as_deref())?;
            cmd_build::run(
                ai_mode,
                cmd_build::Args {
                    dir,
                    port,
                    back_port,
                    front_port,
                    render,
                    scene,
                    gen_only,
                    strict,
                    lenient,
                },
            )?;
        }
        // PLAN-031：rqhost daemon——阻塞直至末窗退出（锁管道被占 =
        // 第二实例干净退出码 0）。
        Some(Commands::Rqhost {
            pipe,
            bridge_ws,
            bridge_token,
        }) => {
            // PLAN-816 T-05：rqhost=桌面协议宿主（UI runtime 域）——Core
            // 形态具名失败（不静默 no-op）。
            #[cfg(not(feature = "ui-extra"))]
            {
                let _ = (&pipe, &bridge_ws, &bridge_token);
                return Err(miette::miette!(
                    "rqhost requires the full profile (ui-extra): desktop protocol host is not linked in core builds"
                ));
            }
            #[cfg(feature = "ui-extra")]
            {
                let wellknown = pipe.unwrap_or_else(|| {
                    auto_ui_runtime::ui::desktop_protocol::rqhost::wellknown_pipe()
                });
                if !ai_mode {
                    init_logger();
                    println_logo();
                }
                // PLAN-102 D-1：bridge 宿主分岔（去窗 + WS 桥）。
                if let Some(port) = bridge_ws {
                    let token = bridge_token.as_deref().unwrap_or_default().to_string();
                    auto_ui_runtime::ui::desktop_protocol::rqhost::run_bridge(
                        &wellknown, port, &token,
                    )
                    .map_err(|e| {
                        if ai_mode {
                            eprintln!("{}", format_error_json(&AutoError::Msg(e)));
                            std::process::exit(1);
                        }
                        miette::miette!("{e}")
                    })?;
                    return Ok(());
                }
                auto_ui_runtime::ui::desktop_protocol::rqhost::run_daemon(&wellknown).map_err(
                    |e| {
                        if ai_mode {
                            eprintln!("{}", format_error_json(&AutoError::Msg(e)));
                            std::process::exit(1);
                        }
                        miette::miette!("{e}")
                    },
                )?;
                if !ai_mode {
                    println!("------------- end --------------");
                }
                return Ok(());
            }
        }
        Some(Commands::Service {
            dir,
            server,
            http_config,
            http_config_inline,
            back_port,
            api,
            stack,
        }) => {
            // PLAN-781 T-15: 宿主可信预算配置 fail-fast——非法值指名报错 +
            // 非零退出，先于任何业务 dispatch（决策报告 D-1；serve 面）。
            if let Err(e) = auto_host_runtime::host_runtime::budget_policy::parse_http_step_budget(
                std::env::var(auto_host_runtime::host_runtime::budget_policy::HTTP_STEP_BUDGET_ENV)
                    .ok()
                    .as_deref(),
            ) {
                return Err(miette::miette!("{e}"));
            }
            // PLAN-736: server-only 启动；错误经 main Err 面 = 非零退出。
            return cmd_service::cmd_service(cmd_service::ServeArgs {
                dir,
                server,
                http_config,
                http_config_inline,
                back_port,
                api,
                stack,
            });
        }
        // PLAN-1006 T-04: Web 生成成员独立交付公开入口（export-only，不监听）。
        Some(Commands::ServiceExport {
            dir,
            delivery_root,
            resource,
        }) => {
            return cmd_service_export::cmd_service_export(cmd_service_export::ExportArgs {
                dir,
                delivery_root,
                resource,
            });
        }
        Some(Commands::Run {
            dir,
            port,
            back_port,
            front_port,
            render,
            render_queue,
            desktop_endpoint,
            server,
            no_merge,
            scene,
            theme,
            accent,
            desktop,
            gallery,
            apps,
            merged,
            av_window,
            args,
        }) => {
            // PLAN-982（U0 + v0.6 UI 双端）：候选腿把 ACE UI 车道选择显式传给
            // auto-ui-tool（Vue ⇒ `AUTO_UI_ACE_VUE=1`；Iced ⇒ `AUTO_UI_ENGINE=a2r`）。
            // 车道缺席时工具必须具名拒绝，不静默落 legacy。
            #[cfg(feature = "ace-candidate")]
            propagate_candidate_ui_lane(ai_mode, dir.as_deref(), render.as_deref())?;
            cmd_run::run_project(
                ai_mode,
                cmd_run::ProjectArgs {
                    dir,
                    port,
                    back_port,
                    front_port,
                    render,
                    render_queue,
                    desktop_endpoint,
                    server,
                    no_merge,
                    scene,
                    theme,
                    accent,
                    desktop,
                    gallery,
                    apps,
                    merged,
                    av_window,
                    args,
                },
            )?;
        }
        Some(Commands::Test {
            dir,
            filter,
            verbose,
        }) => {
            // PLAN-982（EXEC，round 186/189）：候选腿的 `auto test` 分派——ACE
            // 项目测试门（round 186 无过滤；round 189 起 `--filter` 一并走
            // ACE：执行前筛选、legacy 匹配/退出语义）；非候选构建走既有 runner。
            #[cfg(feature = "ace-candidate")]
            {
                if crate::ace_candidate::selected() {
                    crate::ace_candidate::run_tests(ai_mode, dir, filter.as_deref())?;
                    return Ok(());
                }
            }
            cmd_test::test(dir, filter, verbose)?;
        }
        Some(Commands::TestUi {
            dir,
            headed,
            filter,
            report,
        }) => {
            cmd_test::test_ui(
                ai_mode,
                cmd_test::TestUiArgs {
                    dir,
                    headed,
                    filter,
                    report,
                },
            )?;
        }
        Some(Commands::Clean { dir }) => {
            if !ai_mode {
                init_logger();
                println_logo();
            }
            let dir = dir.unwrap_or_else(|| ".".to_string());
            let config = load_am_config().unwrap_or_default();
            let mut am = auto_man_runtime::Automan::new(&dir, config).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                    std::process::exit(1);
                }
                miette::miette!("{}", e)
            })?;
            am.clean().map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                    std::process::exit(1);
                }
                miette::miette!("{}", e)
            })?;
            if ai_mode {
                println!(
                    "{}",
                    format_success_json(json!({"message": "Clean completed"}))
                );
            }
        }
        Some(Commands::Watch { dir, .. }) => {
            init_logger();
            println_logo();
            let dir = dir.unwrap_or_else(|| ".".to_string());
            let project_dir = PathBuf::from(&dir)
                .canonicalize()
                .map_err(|e| miette::miette!("Invalid project directory: {}", e))?;
            cmd_watch::run_watch(&project_dir).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                    std::process::exit(1);
                }
                miette::miette!("{}", e)
            })?;
        }
        Some(Commands::Wizard { action }) => {
            cmd_wizard::run(action)?;
        }

        // ========== Dependencies ==========
        Some(Commands::Add { package }) => {
            if !ai_mode {
                init_logger();
                println_logo();
                info!("Adding dependency: {}", package);
            }
            // TODO: Implement Automan::add_dependency
            if ai_mode {
                eprintln!(
                    "{}",
                    format_error_json(&AutoError::Msg(
                        "'add' command is not yet implemented".to_string()
                    ))
                );
                std::process::exit(1);
            }
            miette::bail!("'add' command is not yet implemented in the library");
        }
        Some(Commands::Fetch) => {
            if !ai_mode {
                init_logger();
                println_logo();
                info!("Fetching dependencies...");
            }
            let config = load_am_config().unwrap_or_default();
            let mut am = auto_man_runtime::Automan::new(".", config).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                    std::process::exit(1);
                }
                miette::miette!("{}", e)
            })?;
            am.pull().map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                    std::process::exit(1);
                }
                miette::miette!("{}", e)
            })?;
            am.scan().map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                    std::process::exit(1);
                }
                miette::miette!("{}", e)
            })?;
            if ai_mode {
                println!(
                    "{}",
                    format_success_json(json!({"message": "Dependencies fetched"}))
                );
            }
        }
        Some(Commands::Deps) => {
            if !ai_mode {
                init_logger();
                println_logo();
            }
            let config = load_am_config().unwrap_or_default();
            auto_man_runtime::Automan::list_deps(&config).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                    std::process::exit(1);
                }
                miette::miette!("{}", e)
            })?;
        }

        // ========== Hardware & Embedded ==========
        Some(Commands::Device { action }) => {
            if !ai_mode {
                init_logger();
                println_logo();
            }
            let config = load_am_config().unwrap_or_default();
            match action {
                DeviceAction::List => {
                    auto_man_runtime::Automan::list_devices(&config).map_err(|e| {
                        if ai_mode {
                            eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                            std::process::exit(1);
                        }
                        miette::miette!("{}", e)
                    })?;
                }
                DeviceAction::Select { port } => {
                    let mut am = auto_man_runtime::Automan::new(".", config).map_err(|e| {
                        if ai_mode {
                            eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                            std::process::exit(1);
                        }
                        miette::miette!("{}", e)
                    })?;
                    am.set_port(port.clone().into()).map_err(|e| {
                        if ai_mode {
                            eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                            std::process::exit(1);
                        }
                        miette::miette!("{}", e)
                    })?;
                    if !ai_mode {
                        info!("Port updated successfully");
                    }
                    if ai_mode {
                        println!(
                            "{}",
                            format_success_json(json!({"message": "Port selected", "port": port}))
                        );
                    }
                }
            }
        }
        Some(Commands::Export { port, fmt }) => {
            if !ai_mode {
                init_logger();
                println_logo();
            }
            let config = load_am_config().unwrap_or_default();
            let mut am = auto_man_runtime::Automan::new(".", config).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                    std::process::exit(1);
                }
                miette::miette!("{}", e)
            })?;
            am.export(port.clone(), fmt.clone()).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                    std::process::exit(1);
                }
                miette::miette!("{}", e)
            })?;
            if ai_mode {
                println!(
                    "{}",
                    format_success_json(
                        json!({"message": "Export completed", "port": port, "format": fmt})
                    )
                );
            }
        }

        // ========== Project Utils ==========
        Some(Commands::Info { target }) => {
            if !ai_mode {
                init_logger();
                println_logo();
            }
            let config = load_am_config().unwrap_or_default();
            let am = auto_man_runtime::Automan::new(".", config).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                    std::process::exit(1);
                }
                miette::miette!("{}", e)
            })?;
            am.info(target).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                    std::process::exit(1);
                }
                miette::miette!("{}", e)
            })?;
        }
        Some(Commands::Open) => {
            if !ai_mode {
                init_logger();
                println_logo();
            }
            let config = load_am_config().unwrap_or_default();
            let mut am = auto_man_runtime::Automan::new(".", config).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                    std::process::exit(1);
                }
                miette::miette!("{}", e)
            })?;
            am.open_ide().map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                    std::process::exit(1);
                }
                miette::miette!("{}", e)
            })?;
            if ai_mode {
                println!("{}", format_success_json(json!({"message": "IDE opened"})));
            }
        }

        // ========== Environment ==========
        // NOTE: Upgrade disabled — zip dependency removed
        // Some(Commands::Upgrade) => {
        //     if !ai_mode {
        //         init_logger();
        //         println_logo();
        //     }
        //     auto_man_runtime::upgrade().map_err(|e| {
        //         if ai_mode {
        //             eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
        //             std::process::exit(1);
        //         }
        //         miette::miette!("{}", e)
        //     })?;
        //     if ai_mode {
        //         println!("{}", format_success_json(json!({"message": "Upgrade completed"})));
        //     }
        // }

        // ========== Environment ==========
        Some(Commands::Env { action }) => {
            cmd_env::run(ai_mode, action)?;
        }

        // ========== Code Generation ==========
        Some(Commands::Gen {
            dir,
            output,
            project,
            render,
            scene,
            delivery_root,
        }) => {
            if !ai_mode {
                init_logger();
                println_logo();
            }
            #[cfg(feature = "ace-candidate")]
            propagate_candidate_ui_lane(ai_mode, dir.as_deref(), render.as_deref())?;
            let dir_str = dir.unwrap_or_else(|| ".".to_string());
            let config = load_am_config().unwrap_or_default();
            let mut am = auto_man_runtime::Automan::new(&dir_str, config).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                    std::process::exit(1);
                }
                miette::miette!("{}", e)
            })?;
            if let Some(ref r) = render {
                am.set_render(r.clone());
            }
            if let Some(ref s) = scene {
                am.set_scene(s.clone());
            }
            // PLAN-792：显式交付模式根（仅 rust 后端生效；其余后端设置即报错，
            // 不静默忽略）。
            if let Some(ref d) = delivery_root {
                if am.pac_backend_is_rust_only() {
                    am.set_delivery_root(d.clone());
                } else {
                    return Err(miette::miette!(
                        "--delivery-root 仅支持 rust 后端（pac.at render/backend 需为 rust）"
                    ));
                }
            }
            am.gen(output, project).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                    std::process::exit(1);
                }
                miette::miette!("{}", e)
            })?;
            if ai_mode {
                println!(
                    "{}",
                    format_success_json(json!({"message": "Code generated"}))
                );
            }
        }

        // ========== AutoUI Widget Library (Plan 331) ==========
        Some(Commands::Ui { action }) => {
            #[cfg(feature = "ui-extra")]
            {
                cmd_ui::run(action)?;
            }
            #[cfg(not(feature = "ui-extra"))]
            {
                let _ = action;
                return Err(miette::miette!(
                    "`auto ui` requires the full profile (ui-extra): widget registry tooling is not linked in core builds"
                ));
            }
        }

        // ========== AutoUI Blueprints (Plan 343, Design 17; PLAN-639 rename) ==========
        Some(Commands::Bp { action }) => {
            #[cfg(feature = "ui-extra")]
            {
                cmd_bp::run(action, cli.format)?;
            }
            #[cfg(not(feature = "ui-extra"))]
            {
                let _ = (action, &cli.format);
                return Err(miette::miette!(
                    "`auto bp` requires the full profile (ui-extra): blueprint registry is not linked in core builds"
                ));
            }
        }
        Some(Commands::Block { action }) => {
            eprintln!("warning: `auto block` is deprecated (renamed by PLAN-639); use `auto bp`");
            #[cfg(feature = "ui-extra")]
            {
                cmd_bp::run(action, cli.format)?;
            }
            #[cfg(not(feature = "ui-extra"))]
            {
                let _ = (action, &cli.format);
                return Err(miette::miette!(
                    "`auto block` requires the full profile (ui-extra): blueprint registry is not linked in core builds"
                ));
            }
        }

        // ========== Schema Docs (Plan 435 P8-1) ==========
        Some(Commands::Docs { action }) => {
            cmd_docs::run(action)?;
        }

        // ========== Stdlib Assembly (PLAN-738) ==========
        Some(Commands::Stdlib { action }) => {
            cmd_stdlib::run(action, cli.format)?;
        }

        // ========== Application install (PLAN-006) ==========
        Some(Commands::Install { action, app, op, scope, yes, key }) => {
            let code = match (action, app) {
                (Some(action), _) => cmd_install::run(action, cli.format),
                (None, Some(app)) => cmd_install::run_app(app, op, scope, yes, key, cli.format),
                (Some(_), Some(_)) => {
                    eprintln!("usage: `auto install <app>` takes --op/--scope/--yes/--key, not a subcommand");
                    cmd_install::EXIT_USAGE
                }
                (None, None) => {
                    eprintln!("usage: auto install <app> [--op install|update|uninstall] [--yes], or auto install <catalog|inventory|plan|submit|task|tasks|run>");
                    cmd_install::EXIT_USAGE
                }
            };
            if code != cmd_install::EXIT_OK {
                std::process::exit(code);
            }
        }

        // ========== Auto Plugin Engine (PLAN-1214) ==========
        #[cfg(feature = "ape")]
        Some(Commands::Ape { action }) => {
            cmd_ape::run_ape(action)?;
        }
        #[cfg(not(feature = "ape"))]
        Some(Commands::Ape { .. }) => {
            return Err(miette::miette!(
                "`auto ape` requires the full profile (ape): the APE toolchain host is not linked in core builds"
            ));
        }

        // ========== Legacy / Dev Tools ==========
        Some(Commands::Parse { code }) => {
            #[cfg(all(windows, feature = "ace-candidate"))]
            {
                match auto_lang_ace_host::parse_source_ast_debug(&code) {
                    Ok(ast) => {
                        if ai_mode {
                            println!(
                                "{}",
                                json!({ "status": "ok", "engine": "ace", "ast": ast })
                            );
                        } else {
                            println!("{ast}");
                        }
                        return Ok(());
                    }
                    Err(msg) => {
                        let err = AutoError::Msg(format!("ace.parse/diagnostic: {msg}"));
                        if ai_mode {
                            eprintln!("{}", format_error_json(&err));
                            std::process::exit(1);
                        }
                        return Err(to_miette_err(err));
                    }
                }
            }
            #[cfg(not(all(windows, feature = "ace-candidate")))]
            {
                let _ = code;
                let err = AutoError::Msg(
                    "ace.cli/no-ace-host: auto parse requires the ace-candidate feature".into(),
                );
                if ai_mode {
                    eprintln!("{}", format_error_json(&err));
                    std::process::exit(1);
                }
                return Err(to_miette_err(err));
            }
        }
        Some(Commands::Eval { code }) => {
            #[cfg(feature = "ace-candidate")]
            {
                return crate::ace_candidate::run_req_one_shot(ai_mode, &code);
            }
            #[cfg(not(feature = "ace-candidate"))]
            {
                let _ = code;
                let err = AutoError::Msg(
                    "ace.cli/no-ace-host: auto eval requires the ace-candidate feature".into(),
                );
                if ai_mode {
                    eprintln!("{}", format_error_json(&err));
                    std::process::exit(1);
                }
                return Err(to_miette_err(err));
            }
        }
        Some(Commands::Config { path }) => {
            let code = std::fs::read_to_string(path.as_str()).map_err(|e| {
                if ai_mode {
                    eprintln!(
                        "{}",
                        format_error_json(&AutoError::Io(format!("Failed to read file: {}", e)))
                    );
                    std::process::exit(1);
                }
                miette::miette!("Failed to read file: {}", e)
            })?;
            // PLAN-982（EXEC）：stdin 的**CLI 侧替代**——管道输入在这条命令上
            // 预读并作为 `stdin` 文本文档参数注入（不触碰 ACE 的 ISA；脚本侧
            // 的通用 stdin 读取仍具名未支持）。
            let mut args = auto_val::Obj::new();
            if !<std::io::Stdin as std::io::IsTerminal>::is_terminal(&std::io::stdin()) {
                use std::io::Read;
                let mut input = String::new();
                let _ = std::io::stdin().read_to_string(&mut input);
                if !input.is_empty() {
                    args.set("stdin", auto_val::Value::Str(input.into()));
                }
            }
            // PLAN-982 E7（B-CONFIG-R F-982B-02）：`auto config` 也走**显式引擎
            // 选择**（桥已装 ⇒ ACE），不再直接调旧求值边——否则 legacy 会在这条
            // 路径上静默发生而不进观测计数。
            let c =
                auto_man_runtime::config_engine::parse_code(code.as_str(), &args).map_err(|e| {
                    if ai_mode {
                        eprintln!("{}", format_error_json(&e));
                        std::process::exit(1);
                    }
                    to_miette_err(e)
                })?;
            // Node 没有 `repr`；沿用值渲染（`Value::Node` 的 repr 与旧行为同源）。
            output_success(ai_mode, &auto_val::Value::Node(Box::new(c.root)).repr());
        }
        // ========== Transpile (single file) ==========
        Some(Commands::C { path, target }) => {
            cmd_trans::c(ai_mode, path, target)?;
        }
        Some(Commands::Rust { path }) => {
            cmd_trans::rust(ai_mode, path)?;
        }
        Some(Commands::Python { path }) => {
            cmd_trans::python(ai_mode, path)?;
        }
        Some(Commands::JavaScript { path }) => {
            cmd_trans::javascript(ai_mode, path)?;
        }
        Some(Commands::GDScript { path }) => {
            cmd_trans::gdscript(ai_mode, path)?;
        }
        Some(Commands::Trans { path, target }) => {
            cmd_trans::trans(ai_mode, path, target)?;
        }
        Some(Commands::R2a { path, output }) => {
            cmd_trans::r2a(ai_mode, path, output)?;
        }
        Some(Commands::A2cStdlib) => {
            cmd_a2c_stdlib::run()?;
        }

        // Plan 216 Phase 4: C FFI Bindgen
        Some(Commands::Cffi { header }) => {
            let headers = ["string.h", "math.h", "stdio.h", "stdlib.h", "time.h"];
            if let Some(h) = header {
                // Show functions for a specific header
                match auto_host_runtime::host_runtime::c_ffi_manifest::load_builtin_manifest(&h) {
                    Some(manifest) => {
                        println!("=== C FFI: {} ===", manifest.header);
                        println!("Library: {}", manifest.library);
                        println!();
                        for func in &manifest.functions {
                            let variadic = if func.variadic { " (variadic)" } else { "" };
                            println!(
                                "  {}{} — {:?}({})",
                                func.name,
                                variadic,
                                func.return_type,
                                func.params
                                    .iter()
                                    .map(|p| format!("{:?} {}", p.ty, p.name))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            );
                        }
                    }
                    None => {
                        eprintln!("No manifest found for: {}", h);
                        eprintln!("Available headers: {}", headers.join(", "));
                    }
                }
            } else {
                // List all available headers
                println!("=== C FFI Bindings (Plan 216) ===");
                println!();
                for h in &headers {
                    match auto_host_runtime::host_runtime::c_ffi_manifest::load_builtin_manifest(h) {
                        Some(manifest) => {
                            println!("  {} — {} functions", h, manifest.functions.len());
                        }
                        None => {}
                    }
                }
                println!();
                println!("Use --header <name> to see functions for a specific header.");
            }
        }

        // ========== MCP Server (Plan 265) ==========
        Some(Commands::Mcp) => {
            let mut server = auto_ace_config::McpServer::new();
            server.run();
        }

        // ========== AutoVM Daemon (Plan 269) ==========
        Some(Commands::Serve {
            foreground,
            stdio,
            pipe_name,
            max_sessions,
            timeout,
        }) => {
            // PLAN-982（EXEC，round 187/190）：候选腿的 `auto serve`——ACE 会话
            // daemon（970 T-03：管道/stdio JSONL，legacy 方法名兼容旧 wire
            // 客户端）。此前候选环境下 serve 静默落旧 daemon（round-20 拒绝
            // 清单漏列），本刀起由 ACE daemon 承接；非候选构建走既有 legacy
            // daemon。round 190 起 `--max-sessions`/`--timeout` 一并接线
            //（1:1 映射 `AceSessionLimits`——语义与默认值（20/1800s）与
            // legacy 对齐；`--timeout 0`＝不过期 ⇒ u64::MAX 秒）。
            #[cfg(feature = "ace-candidate")]
            {
                if crate::ace_candidate::selected() {
                    crate::ace_candidate::run_serve(
                        foreground,
                        stdio,
                        &pipe_name,
                        max_sessions,
                        timeout,
                    )?;
                    return Ok(());
                }
            }
            cmd_req::serve(cmd_req::ServeArgs {
                foreground,
                stdio,
                pipe_name,
                max_sessions,
                timeout,
            })?;
        }

        // ========== AutoVM Client (Plan 269) ==========
        Some(Commands::Req {
            session,
            pipe_name,
            new_session,
            inspect,
            reset,
            delete,
            snapshot,
            list,
            json,
            code,
        }) => {
            // PLAN-982（EXEC，round 187）：候选腿只分岔**匿名 one-shot** 求值
            // （legacy 面在此调 `eval_one_shot`＝旧 VM 进程内求值；候选腿改
            // 走 ACE 会话宿主的临时会话）。其余 req 形态（--session/--list/
            // --new-session）是 wire 客户端，与 daemon 实现解耦：ACE daemon
            // 由候选腿 `auto serve` 起，协议 legacy 方法名兼容。
            #[cfg(feature = "ace-candidate")]
            {
                if crate::ace_candidate::selected()
                    && session.is_none()
                    && !new_session
                    && !list
                    && code.is_some()
                {
                    if let Some(code) = code.as_deref() {
                        crate::ace_candidate::run_req_one_shot(json, code)?;
                        return Ok(());
                    }
                }
            }
            cmd_req::req(cmd_req::ReqArgs {
                session,
                pipe_name,
                new_session,
                inspect,
                reset,
                delete,
                snapshot,
                list,
                json,
                code,
            })?;
        }

        // ========== Debug (Plan 199) ==========
        Some(Commands::Debug { file, agent }) => {
            if agent {
                return Err(miette::miette!(
                    "ace.cli/vm-retired: legacy AutoVM agent debugger retired by PLAN-1317"
                ));
            } else {
                #[cfg(feature = "ace-candidate")]
                {
                    if crate::ace_candidate::legacy_explicitly_requested() {
                        return Err(miette::miette!(
                            "ace.cli/vm-retired: legacy AutoVM debugger retired by PLAN-1317"
                        ));
                    }
                    crate::ace_candidate::run_debug(ai_mode, &file)?;
                    return Ok(());
                }
                #[cfg(not(feature = "ace-candidate"))]
                {
                    let _ = file;
                    return Err(miette::miette!(
                        "ace.cli/no-ace-host: auto debug requires the ace-candidate feature"
                    ));
                }
            }
        }

        None => {
            return Err(miette::miette!(
                "ace.cli/vm-retired: legacy AutoVM REPL retired by PLAN-1317; pass a subcommand or run `auto --help`"
            ));
        }
    }

    Ok(())
}

#[cfg(test)]
/// PLAN-736: `auto service` CLI 参数面（解析级；不启动任何服务）。
#[cfg(test)]
mod cli_service_tests {
    use super::Cli;
    use clap::Parser;
    fn parse(args: &[&str]) -> Cli {
        Cli::try_parse_from(std::iter::once("auto").chain(args.iter().copied()))
            .expect("service args parse")
    }
    #[test]
    fn service_command_shape() {
        let cli = parse(&["service", "--server", "vm", "--http-config-inline", "{}"]);
        match cli.command {
            Some(super::Commands::Service {
                server,
                http_config_inline,
                ..
            }) => {
                assert_eq!(server, "vm");
                assert_eq!(http_config_inline.as_deref(), Some("{}"));
            }
            _ => panic!("expected Service"),
        }
    }

    #[test]
    fn service_export_command_shape() {
        let cli = parse(&[
            "service-export",
            "--dir",
            "proj",
            "--delivery-root",
            "bundle",
            "--resource",
            "notes.txt",
            "--resource",
            "seed.json",
        ]);
        match cli.command {
            Some(super::Commands::ServiceExport {
                dir,
                delivery_root,
                resource,
            }) => {
                assert_eq!(dir.as_deref(), Some("proj"));
                assert_eq!(delivery_root, "bundle");
                assert_eq!(resource, vec!["notes.txt", "seed.json"]);
            }
            _ => panic!("expected ServiceExport"),
        }
    }

    #[test]
    fn service_export_delivery_root_is_required() {
        assert!(Cli::try_parse_from(["auto", "service-export"]).is_err());
    }

    #[test]
    fn service_config_and_inline_are_separate_fields() {
        let cli = parse(&[
            "service",
            "--server",
            "rust",
            "--http-config",
            "svc.json",
            "-B",
            "9100",
        ]);
        match cli.command {
            Some(super::Commands::Service {
                http_config,
                back_port,
                ..
            }) => {
                assert_eq!(http_config.as_deref(), Some("svc.json"));
                assert_eq!(back_port.as_deref(), Some("9100"));
            }
            _ => panic!("expected Service"),
        }
    }
}

#[cfg(test)]
mod cli_passthrough_tests {
    use super::Cli;
    use clap::Parser;

    fn parse(argv: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("auto").chain(argv.iter().copied()))
    }

    /// Plan 524/W0 形态 B 实测矩阵的入库面：透传成立 + 子命令/全局旗标零破坏。
    #[test]
    fn passthrough_positional_args_land_in_script_args() {
        let c = parse(&["packages/aavm/aavm.at", "crates/x/b07_fib.at"]).expect("直达形态");
        assert_eq!(c.file.as_deref(), Some("packages/aavm/aavm.at"));
        assert_eq!(c.script_args, ["crates/x/b07_fib.at"]);
    }

    #[test]
    fn passthrough_multiple_and_hyphen_values() {
        let c = parse(&["probe.at", "alpha", "beta"]).expect("多参");
        assert_eq!(c.script_args, ["alpha", "beta"]);
        let c = parse(&["probe.at", "--flag-like"]).expect("hyphen 值");
        assert_eq!(c.script_args, ["--flag-like"]);
    }

    #[test]
    fn subcommands_unaffected() {
        let c = parse(&["new", "myapp"]).expect("子命令仍工作");
        assert!(c.file.is_none());
        assert!(c.script_args.is_empty());
        assert!(c.command.is_some());
        let c = parse(&["--error-limit", "5", "new", "myapp"]).expect("全局旗标+子命令");
        assert!(c.command.is_some());
        assert_eq!(c.error_limit, Some(5));
    }

    #[test]
    fn bare_file_without_args_and_empty_invocation() {
        let c = parse(&["probe.at"]).expect("仅 file");
        assert_eq!(c.file.as_deref(), Some("probe.at"));
        assert!(c.script_args.is_empty());
        let c = parse(&[]).expect("空参");
        assert!(c.file.is_none());
        assert!(c.command.is_none());
    }

    /// 裸值撞子命令名 → `--` 消歧（W0 实测 D1）。
    #[test]
    fn double_dash_forces_trailing_passthrough() {
        let c = parse(&["probe.at", "--", "run"]).expect("-- 消歧");
        assert_eq!(c.script_args, ["run"]);
        assert!(c.command.is_none(), "-- 后的裸值不得劫持为子命令");
    }

    /// 已知全局旗标后置于 file 时被旗标吞（文档化行为，W0 实测 B9）。
    #[test]
    fn known_global_flag_after_file_is_consumed_by_flag() {
        let c = parse(&["probe.at", "--error-limit", "5"]).expect("全局旗标后置");
        assert_eq!(c.error_limit, Some(5));
        assert!(c.script_args.is_empty());
    }
}
