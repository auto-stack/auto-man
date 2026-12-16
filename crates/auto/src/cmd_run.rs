//! PLAN-014 T-03：`auto run`/裸脚本命令编排（自 main.rs 原样收编）。
//! 职责：裸脚本 VM 执行与 dump-lowered 审查面（run_script_file）、
//! run 面编排（run_project：双模入口/端口/env 注入/-q 分岔/am.run）。
//! 行为合同：exit_audit（main_err_ai_mode）、Core/Full 形态分岔、
//! env 通道与输出逐行零改；owned/daemon 设施仍走既有 tool_ui_ops/
//! auto_tool_execution，不造第二设施。
use crate::cli_spec::{init_logger, println_logo};
use crate::cmd_autodesk;
use crate::diag::{format_error_json, to_miette_err};
use crate::load_am_config;
use auto_diagnostics::error::AutoError;
use colored::Colorize;
use log::info;

/// 裸脚本入口参数（Cli 的 file/dump_lowered/script_args 三字段）。
pub(crate) struct ScriptArgs {
    pub(crate) file: Option<String>,
    pub(crate) dump_lowered: bool,
    pub(crate) script_args: Vec<String>,
}

/// 执行裸脚本（含 dump-lowered 审查面与 ui-extra 动态 UI 分岔）。
/// 返回 true = 已处理（real_main 直接 Ok 返回）；false = 无脚本，继续分派。
pub(crate) fn run_script_file(ai_mode: bool, s: ScriptArgs) -> miette::Result<bool> {
    let ScriptArgs {
        file,
        dump_lowered,
        script_args,
    } = s;

    // PLAN-982 A 切片（route C）：显式 ACE 候选执行腿。选中后本次调用**所有**
    // 面（含 `--dump-lowered` 审查面）都由候选腿服务；任何拒绝具名返回，绝不
    // 落到下面的旧执行器/旧审查面（无 fallback、无静默引擎切换）。本检查必须
    // 早于 dump-lowered 早退，否则候选会把旧 lowering 当成功输出。
    //
    // PLAN-982 round 199（默认切换收尾刀，Q-982-2 裁定 (a) 第二步收官）：
    // **脚本面默认**（Windows、`AUTO_ACE_CANDIDATE` 未设）翻转为 ACE sys
    // 车道（round-198 完整兼容门收据闭合切换条件）。两个**命名边界**保持
    // 各自车道（不是回退）：①UI 关键字脚本在默认下仍走 legacy 动态 UI 车道
    //（sys 车道不服务 UI 面——显式候选选 UI 脚本仍由候选腿具名拒）；②
    // `--dump-lowered` 是 legacy 审查面：默认下保持 legacy 审查路径，显式候选
    // 仍具名拒（A 切片无回退合同不变）。
    #[cfg(feature = "ace-candidate")]
    if crate::ace_candidate::legacy_explicitly_requested() {
        return Err(miette::miette!(
            "ace.engine/legacy-retired: explicit AUTO_ACE_CANDIDATE=0/legacy is retired on Windows (PLAN-1274)"
        ));
    }
    #[cfg(feature = "ace-candidate")]
    if let Some(unknown) = crate::ace_candidate::unknown_explicitly_requested() {
        return Err(miette::miette!(
            "ace.engine/unknown-engine: unknown AUTO_ACE_CANDIDATE `{unknown}` (expected `1`, `true`, `ace`, or `av`)"
        ));
    }
    #[cfg(feature = "ace-candidate")]
    if crate::ace_candidate::script_face_selected() {
        if let Some(path) = file.as_ref() {
            #[cfg(feature = "ui-extra")]
            let ui_lane = std::fs::read_to_string(path)
                .map(|code| auto_ui_runtime::has_ui_keywords(&code))
                .unwrap_or(false);
            #[cfg(not(feature = "ui-extra"))]
            let ui_lane = false;
            // 边界只属**默认**路径：显式候选选中的调用永不顺延（A 片无回退
            // 合同——UI 面/审查面由候选腿具名拒，绝不静默落 legacy）。
            let explicit_candidate = crate::ace_candidate::explicitly_selected();
            let defers_to_legacy_lane = !explicit_candidate && (ui_lane || dump_lowered);
            if !defers_to_legacy_lane {
                return crate::ace_candidate::run_script(
                    ai_mode,
                    &path,
                    &script_args,
                    dump_lowered,
                )
                .map(|()| true);
            }
        }
    }

    if let Some(path) = &file.clone() {
        if dump_lowered {
            let source = std::fs::read_to_string(path)
                .map_err(|e| to_miette_err(AutoError::Io(format!("Failed to read {path}: {e}"))))?;
            let header = if path.ends_with(".as") {
                "// syntax: script\n"
            } else {
                ""
            };
            let body = auto_s2s::auto_s2s::lower_source(&source).map_err(to_miette_err)?;
            println!("{header}{body}");
            return Ok(true);
        }
    }

    if let Some(_path) = file {
        let _ = script_args;
        let err = AutoError::Msg(
            "ace.run/vm-retired: legacy AutoVM script runner retired by PLAN-1317; run with ACE enabled (`AUTO_ACE_CANDIDATE=1`) or build a project".into(),
        );
        if ai_mode {
            eprintln!("{}", format_error_json(&err));
            std::process::exit(1);
        }
        return Err(to_miette_err(err));
    }
    Ok(false)
}

/// Run 臂参数（clap 变体字段一一对应）。
pub(crate) struct ProjectArgs {
    pub(crate) dir: Option<String>,
    pub(crate) port: Option<String>,
    pub(crate) back_port: Option<String>,
    pub(crate) front_port: Option<String>,
    pub(crate) render: Option<String>,
    pub(crate) render_queue: bool,
    pub(crate) desktop_endpoint: Option<String>,
    pub(crate) server: Option<String>,
    pub(crate) no_merge: bool,
    pub(crate) scene: Option<String>,
    pub(crate) theme: Option<String>,
    pub(crate) accent: Option<String>,
    pub(crate) desktop: bool,
    pub(crate) gallery: bool,
    pub(crate) apps: Option<String>,
    pub(crate) merged: bool,
    pub(crate) av_window: Vec<String>,
    pub(crate) args: Vec<String>,
}

/// Validate Linux explicit AV window host selection (`--av-window independent|rq`)
/// before any project load or `auto-ui-tool` discovery/spawn.
pub(crate) fn resolve_av_window_for_platform(
    is_linux: bool,
    desktop_profile: Option<&str>,
    render: Option<&str>,
    render_queue: bool,
    has_desktop_endpoint: bool,
    cli_values: &[String],
    passthrough_args: &[String],
) -> Result<Option<&'static str>, String> {
    let has_passthrough_flag = passthrough_args
        .iter()
        .any(|arg| arg == "--av-window" || arg.starts_with("--av-window="));
    if cli_values.is_empty() && !has_passthrough_flag {
        return Ok(None);
    }
    if has_passthrough_flag {
        return Err(
            "av.window/passthrough-disallowed: pass `--av-window <independent|rq>` as an `auto run` option before `--`"
                .to_string(),
        );
    }
    if cli_values.len() > 1 {
        return Err(format!(
            "av.window/duplicate-flag: `--av-window` may only be passed once (got {} values)",
            cli_values.len()
        ));
    }
    let raw = cli_values[0].as_str();
    let mode = match raw {
        "independent" => "independent",
        "rq" => "rq",
        other => {
            return Err(format!(
                "av.window/invalid-mode: unknown `--av-window` value `{other}` (expected `independent` or `rq`)"
            ));
        }
    };
    if desktop_profile != Some(auto_man_runtime::automan::AV_RUN_RENDER) {
        let actual = render.unwrap_or("<default>");
        return Err(format!(
            "av.window/invalid-render: `--av-window {mode}` requires `-r av` (got `-r {actual}`)"
        ));
    }
    if render_queue || has_desktop_endpoint {
        return Err(
            "av.window/conflicting-flag: `--av-window` cannot be combined with `-q/--render-queue` or `--desktop-endpoint`"
                .to_string(),
        );
    }
    if !is_linux {
        return Err(
            "av.window/unsupported-platform: `--av-window` is only supported on Linux with `-r av`"
                .to_string(),
        );
    }
    Ok(Some(mode))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_project(ai_mode: bool, a: ProjectArgs) -> miette::Result<()> {
    let ProjectArgs {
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
        mut args,
    } = a;
    // PLAN-781 T-15: 宿主可信预算配置 fail-fast——非法值指名报错 +
    // 非零退出，先于任何业务 dispatch/窗口/服务启动（决策报告 D-1；
    // run 面覆盖 vm/vue/desktop 全形态）。
    if let Err(e) = auto_host_runtime::host_runtime::budget_policy::parse_http_step_budget(
        std::env::var(auto_host_runtime::host_runtime::budget_policy::HTTP_STEP_BUDGET_ENV)
            .ok()
            .as_deref(),
    ) {
        return Err(miette::miette!("{e}"));
    }
    if !ai_mode {
        init_logger();
        println_logo();
    }
    // Plan 480 S2: 双模入口裁决——孵化标记在册 → 协议 client 循环
    // （走完即返回）；无标记 = ③ 独立形态，现行行为零改动。
    if let Some(client_result) = cmd_autodesk::run_if_client_entry(&args) {
        client_result.map_err(|e| {
            if ai_mode {
                eprintln!("{}", format_error_json(&AutoError::Msg(e)));
                std::process::exit(1);
            }
            miette::miette!("{e}")
        })?;
        if !ai_mode {
            println!("------------- end --------------");
        }
        return Ok(());
    }
    let desktop_profile_early = render
        .as_deref()
        .and_then(auto_man_runtime::automan::checked_desktop_render);
    let resolved_av_window = resolve_av_window_for_platform(
        cfg!(target_os = "linux"),
        desktop_profile_early,
        render.as_deref(),
        render_queue,
        desktop_endpoint.is_some(),
        &av_window,
        &args,
    )
    .map_err(|e| {
        if ai_mode {
            eprintln!("{}", format_error_json(&AutoError::Msg(e)));
            std::process::exit(1);
        }
        miette::miette!("{e}")
    })?;
    crate::tool_ui_ops::set_checked_desktop_av_window(resolved_av_window);
    let dir = dir.unwrap_or_else(|| ".".to_string());
    let config = load_am_config().unwrap_or_default();
    let mut am = auto_man_runtime::Automan::new(&dir, config).map_err(|e| {
        if ai_mode {
            eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
            std::process::exit(1);
        }
        miette::miette!("{}", e)
    })?;
    if let Some(p) = port {
        am.set_port(p.into()).map_err(|e| {
            if ai_mode {
                eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
                std::process::exit(1);
            }
            miette::miette!("{}", e)
        })?;
    }
    if let Some(ref b) = render {
        // PLAN-063 T-02：desktop 是底座声明不是前端目标（BackendType 无
        // 底座变体）——前端归一 vm（与 PLAN-690 `remote`→Vm 别名同律）；
        // 底座选择经下方 -q/底座 gate 的 env 通道（AUTO_VM_RENDER）。
        let frontend = if b.eq_ignore_ascii_case("desktop") {
            "vm"
        } else {
            b.as_str()
        };
        let frontend =
            auto_man_runtime::automan::checked_desktop_render(frontend).unwrap_or(frontend);
        am.set_render(frontend.to_string());
    }
    if let Some(ref s) = scene {
        am.set_scene(s.clone());
    }
    let pac_api = am.pac_api();
    let is_rust_api = pac_api.as_deref() == Some("rust");
    let explicit_rust_server = server.as_deref() == Some("rust");
    let desktop_profile = render
        .as_deref()
        .and_then(auto_man_runtime::automan::checked_desktop_render);
    let project_path = std::path::Path::new(&dir);
    let has_auto_back = project_path.join("src/back/api.at").is_file();
    let has_rust_only_back = project_path.join("src/back/Cargo.toml").is_file() && !has_auto_back;
    let server = server.or_else(|| {
        if is_rust_api && desktop_profile.is_none() {
            Some("rust".to_string())
        } else {
            None
        }
    });
    let desktop_fail = |ai_mode: bool, msg: String| -> miette::Result<()> {
        if ai_mode {
            eprintln!("{}", format_error_json(&AutoError::Msg(msg.clone())));
            std::process::exit(1);
        }
        Err(miette::miette!("{msg}"))
    };
    if let Some(profile) = desktop_profile {
        let lane = if profile == auto_man_runtime::automan::RS_RUN_RENDER {
            "A2R"
        } else {
            "AV"
        };
        if render_queue {
            return desktop_fail(
                ai_mode,
                format!("`-r {profile}` 不支持 -q/--render-queue：受检 {lane} 打开本地 Iced 窗口，不经 rqhost 合成器"),
            );
        }
        if server.as_deref() == Some("vm") {
            return desktop_fail(
                ai_mode,
                format!("`-r {profile}` 不支持 --server=vm：受检 {lane} 的后端在进程内会话（merged）或受检 back proxy（split）执行，不启动 AutoVM HTTP 服务进程"),
            );
        }
        if explicit_rust_server || (is_rust_api && has_rust_only_back) {
            return desktop_fail(
                ai_mode,
                format!("`-r {profile}` 不支持 Rust 后端（--server rust / 纯 Rust `src/back/Cargo.toml`）：受检 {lane} 需要 Auto 源 `src/back/api.at`"),
            );
        }
    }

    // Plan 317: --server=vm uses AutoVM HTTP server (with module
    // flattening for use db), --server=rust (default) uses a2r.
    let vm_server_mode = server.as_deref() == Some("vm");
    if vm_server_mode {
        am.set_vm_server_mode(true);
    }
    // Plan 345: --server=rust with --render=vm selects VM+Rust mode
    // (frontend VM + backend Rust axum server, HTTP between them).
    // AUTO_BACKEND_IMPL tells run_vm_ui which backend to start in split mode.
    if let Some(s) = &server {
        if s == "rust" || s == "vm" {
            std::env::set_var("AUTO_BACKEND_IMPL", s);
        }
    }
    // Plan 340: --merge/--no-merge controls VM+VM in-process merging.
    // When backend is Rust (`api: "rust"` or `--server=rust`), merging is impossible:
    // Rust backend runs in a separate process, so VM+Rust is always split mode.
    let merge_mode = !no_merge && server.as_deref() != Some("rust") && !is_rust_api;
    if let Some(profile) = desktop_profile {
        let (lane, engine) = if profile == auto_man_runtime::automan::RS_RUN_RENDER {
            ("A2R", "a2r")
        } else {
            ("AV", "ace")
        };
        // The checked desktop host owns backend topology. CLI switches take
        // precedence over the tool environment and the merged default.
        let inherited = std::env::var("AUTO_UI_BACK_TOPOLOGY")
            .ok()
            .map(|v| v.trim().to_ascii_lowercase())
            .filter(|v| !v.is_empty());
        let (topology, via) = if no_merge {
            ("split", " (--no-merge)")
        } else if merged {
            ("merged", " (--merged)")
        } else if let Some(t) = inherited.as_deref() {
            (t, " (from AUTO_UI_BACK_TOPOLOGY)")
        } else {
            ("merged", " (default)")
        };
        let window_desc = match resolved_av_window {
            Some("rq") => "standalone RQHost (--av-window rq)",
            Some("independent") => "local Iced window (--av-window independent)",
            _ => "local Iced window",
        };
        if let Some(mode) = resolved_av_window {
            let mut forwarded = vec!["--av-window".to_string(), mode.to_string()];
            forwarded.extend(args);
            args = forwarded;
        }
        println!(
            "  {} {lane} desktop: engine={engine}, topology={topology}{via}, {window_desc}",
            "→".bright_cyan()
        );
        crate::tool_ui_ops::set_checked_desktop_topology(topology);
    } else {
        std::env::set_var("AUTO_VM_MERGE", if merge_mode { "1" } else { "0" });
        if merged {
            // The Rust UI runner already uses AUTO_VM_MERGE=1 by default;
            // retaining this explicit switch makes the documented command
            // (`auto run --render rust --server rust --merged`) parse as a
            // mode flag instead of leaking `--merged` to Cargo.
            std::env::set_var("AUTO_VM_MERGE", "1");
        }
        if !merge_mode {
            let backend = server
                .as_deref()
                .unwrap_or(if is_rust_api { "rust" } else { "vm" });
            let frontend = render.as_deref().unwrap_or("vm");
            println!(
                "  {} split mode: frontend {} ↔ backend {} over HTTP",
                "→".bright_cyan(),
                frontend,
                backend
            );
        }
    }
    // Plan 330/401: resolve dev-server ports. CLI flags (-B/-F) win;
    // otherwise fall back to pac.at `back_port`/`front_port`; otherwise
    // leave unset (global default 8080/3000 applies downstream). The
    // resolved value is injected into AUTO_HTTP_PORT/AUTO_FRONT_PORT so
    // all consumers stay in sync: the generated backend main.rs (reads
    // it at runtime via inherited child env), the vite proxy, and the
    // rust-ui client (both read crate::util::http_port() at generation
    // time, inside am.run below).
    let (pac_front, pac_back) = am.pac_dev_ports();
    let back_src = if back_port.is_some() {
        "cli"
    } else if pac_back.is_some() {
        "pac.at"
    } else {
        ""
    };
    let effective_back = backend_port(
        back_port.as_deref(),
        pac_back,
        desktop_profile.is_some() && has_auto_back,
    );
    if let Some(p) = &effective_back {
        if p.trim().parse::<u16>().is_err() {
            return Err(miette::miette!(
                "Invalid backend port '{}': must be a number 0-65535",
                p
            ));
        }
        std::env::set_var("AUTO_HTTP_PORT", p.trim());
        if std::env::var_os("AUTO_HTTP_BASE").is_none() {
            std::env::set_var("AUTO_HTTP_BASE", format!("http://127.0.0.1:{}", p.trim()));
        }
        let via = if back_src.is_empty() {
            String::new()
        } else {
            format!(" (from {})", back_src)
        };
        println!("  Backend API server port: {}{}", p.trim(), via);
    }
    let front_src = if front_port.is_some() {
        "cli"
    } else if pac_front.is_some() {
        "pac.at"
    } else {
        ""
    };
    let effective_front = front_port
        .clone()
        .or_else(|| pac_front.map(|p| p.to_string()));
    if let Some(p) = &effective_front {
        if p.trim().parse::<u16>().is_err() {
            return Err(miette::miette!(
                "Invalid frontend port '{}': must be a number 0-65535",
                p
            ));
        }
        std::env::set_var("AUTO_FRONT_PORT", p.trim());
        let via = if front_src.is_empty() {
            String::new()
        } else {
            format!(" (from {})", front_src)
        };
        println!("  Frontend dev server port: {}{}", p.trim(), via);
    }
    // Plan 411: VM native window startup size from pac.at `window: "WxH"`.
    // Injected via env so the iced renderer (same process for -r vm)
    // picks it up at window creation; non-VM renders ignore it.
    if let Some((w, h)) = am.pac_window_size() {
        std::env::set_var("AUTO_VM_WINDOW", format!("{}x{}", w as u32, h as u32));
        println!("  VM window size: {}x{} (from pac.at)", w as u32, h as u32);
    }
    // Plan 504: `window: "fit"` — content-fit mode. Same env channel;
    // the renderer measures the first frame and resizes.
    if am.pac_window_fit() {
        std::env::set_var("AUTO_VM_WINDOW", "fit");
        println!("  VM window size: fit (content-measured, from pac.at)");
    }
    // VM native window title from pac.at, same env injection path as
    // AUTO_VM_WINDOW above. PLAN-015: locale-aware — AUTO_LOCALE
    // (default zh) prefers `title_zh:` when declared, else `title:`.
    if let Some(t) = am.pac_display_title() {
        std::env::set_var("AUTO_VM_TITLE", &t);
        println!("  VM window title: {} (from pac.at)", t);
    }
    // PLAN-617 T-11: pac.at `media_root` → `AUTO_MEDIA_ROOT` env（媒体
    // 服务与生成后端从进程 env 读根目录，子进程继承）。解析序是
    // env → pac.at → 无（诚实空库），故 env 已设时这里不覆盖。
    if std::env::var_os("AUTO_MEDIA_ROOT").is_none() {
        if let Some(root) = am.pac_media_root() {
            std::env::set_var("AUTO_MEDIA_ROOT", &root);
            println!("  Media root: {} (from pac.at)", root);
        }
    }
    // PLAN-043 Part 1: pac.at `photo_root` → `AUTO_PHOTO_ROOT` env
    // （photo_service 解析序的 pac 层；同 media_root 的 env 优先纪律）。
    if std::env::var_os("AUTO_PHOTO_ROOT").is_none() {
        if let Some(root) = am.pac_photo_root() {
            std::env::set_var("AUTO_PHOTO_ROOT", &root);
            println!("  Photo root: {} (from pac.at)", root);
        }
    }
    // Plan 458: UI theme + accent presets. CLI --theme/--accent >
    // pac.at `theme:`/`accent:` > built-in default (dark/indigo,
    // applied by the consumers when these env vars are absent).
    // Plan 504 S7: priority chain gains an os-config tier —
    // CLI > os-config (~/.config/autoos/apps/<name>/config.at) >
    // pac.at > default. Injected via env so the iced renderer
    // (-r vm, same process) and the vue index.html generator read
    // the same effective value.
    #[cfg_attr(not(feature = "ui-extra"), allow(unused_variables))]
    let osc_app = am.pac_name();
    #[cfg(feature = "ui-extra")]
    let (osc_theme, osc_accent) = osc_app
        .as_deref()
        .map(auto_ui_runtime::ui::osconfig_apps::read_app_theme_accent)
        .unwrap_or((None, None));
    // Core 形态：os-config 读取属 UI 域（ui-extra）——CLI>pac.at
    // 两级仍解析，os-config 层缺席（与 --theme 显式值语义正交）。
    #[cfg(not(feature = "ui-extra"))]
    let (osc_theme, osc_accent) = (None, None);
    #[cfg(feature = "ui-extra")]
    let theme_from_osc = osc_theme.is_some();
    #[cfg(feature = "ui-extra")]
    let accent_from_osc = osc_accent.is_some();
    #[cfg(not(feature = "ui-extra"))]
    let _ = (&osc_theme, &osc_accent);
    let theme_eff = theme
        .as_deref()
        .map(str::to_lowercase)
        .or(osc_theme)
        .or_else(|| am.pac_theme());
    #[cfg(feature = "ui-extra")]
    match theme_eff.as_deref() {
        Some(t) if auto_ui_runtime::ui::style::theme::THEME_PREFS.contains(&t) => {
            std::env::set_var("AUTO_UI_THEME", t);
            let via = if theme.is_some() {
                " (from cli)"
            } else if theme_from_osc {
                " (from os-config)"
            } else {
                " (from pac.at)"
            };
            println!("  UI theme: {}{}", t, via);
        }
        Some(t) => {
            println!(
                "  UI theme: {} unknown (want dark|light) — using default dark",
                t
            );
        }
        None => {}
    }
    // Core 形态：主题名校验表属 UI 域——显式值原样透传（下游
    // 工具进程/生成器自行校验），不做 CLI 侧白名单拦截。
    #[cfg(not(feature = "ui-extra"))]
    if let Some(t) = theme_eff.as_deref() {
        std::env::set_var("AUTO_UI_THEME", t);
        println!("  UI theme: {} (passed through; core profile)", t);
    }
    // Plan 465: desktop host mode + apps dir for the vue registry.
    // Env-injection idiom shared with AUTO_UI_THEME so both the vue
    // and tauri pipelines (which run vue generation internally) see it.
    if desktop {
        std::env::set_var("AUTO_DESKTOP", "1");
        println!("  Desktop host mode: ON");
    }
    if gallery {
        std::env::set_var("AUTO_GALLERY", "1");
        println!("  Gallery host mode: ON");
    }
    if let Some(a) = &apps {
        std::env::set_var("AUTO_DESKTOP_APPS", a);
        println!("  Desktop apps dir: {}", a);
    }
    let accent_eff = accent
        .as_deref()
        .map(str::to_lowercase)
        .or(osc_accent)
        .or_else(|| am.pac_accent());
    #[cfg(feature = "ui-extra")]
    match accent_eff.as_deref() {
        Some(a) if auto_ui_runtime::ui::style::theme::ACCENT_PRESETS.contains(&a) => {
            std::env::set_var("AUTO_UI_ACCENT", a);
            let via = if accent.is_some() {
                " (from cli)"
            } else if accent_from_osc {
                " (from os-config)"
            } else {
                " (from pac.at)"
            };
            println!("  UI accent: {}{}", a, via);
        }
        Some(a) => {
            println!(
                "  UI accent: {} unknown (want {}) — using default indigo",
                a,
                auto_ui_runtime::ui::style::theme::ACCENT_PRESETS.join("|")
            );
        }
        None => {}
    }
    #[cfg(not(feature = "ui-extra"))]
    if let Some(a) = accent_eff.as_deref() {
        std::env::set_var("AUTO_UI_ACCENT", a);
        println!("  UI accent: {} (passed through; core profile)", a);
    }
    // Plan 418: UI action/binding config (Action declaration layer).
    // Resolved against the project dir (auto run's cwd) so the
    // renderer can load it via a stable absolute path.
    if let Some(cfg) = am.pac_ui_config() {
        let path = std::path::Path::new(&cfg);
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().unwrap_or_default().join(path)
        };
        if abs.exists() {
            std::env::set_var("AUTO_VM_ACTION_CONFIG", abs.to_string_lossy().to_string());
            println!("  VM action config: {} (from pac.at)", cfg);
        } else {
            println!(
                "  VM action config: {} not found (from pac.at) — skipped",
                cfg
            );
        }
    }
    // Plan 451: app identity for the OS user keymap layer — pac.at
    // `name` (the DSL-actions id source when no ui_config file exists).
    if let Some(n) = am.pac_name() {
        std::env::set_var("AUTO_APP_ID", &n);
    }
    // PLAN-031 T-06：-q 两轨分岔 gate（run_if_client_entry 同位族——
    // 此处已过孵化 gate 与 pac/api 侦测）。ensure 保 daemon 在线
    // （探活→spawn→退避）；vm 轨信号 = env（装载链内 lib.rs 分岔
    // 认领）；rust 轨信号 = 前注 args（cargo `--` 透传 → 生成 gate
    // 消费）。两信号并发注入，各轨只认各的；vue/jet/arkts/tauri
    // 前端 = 出界显式报错（--rq-host 预留未实现）。
    // PLAN-816 T-05：-q 渲染队列=桌面协议域（ui-extra）——Core
    // 形态具名失败（stub 内实现）。
    // PLAN-031 T-06 / PLAN-063 T-02：queue 族底座 gate（`-q` = rqhost 底座
    // 语义糖；`--render=remote|desktop` = 显式底座声明同族生效——remote 缺
    // -q 不再静默直渲染；desktop 连接在先的虚拟桌面合成器端点，不代孵）。
    let base_desktop = render
        .as_deref()
        .map(|r| r.trim().eq_ignore_ascii_case("desktop"))
        .unwrap_or(false);
    let base_remote = render
        .as_deref()
        .map(|r| {
            let l = r.trim().to_lowercase();
            l == "remote" || l == "rq" || l == "rqhost"
        })
        .unwrap_or(false);
    if render_queue || base_remote || base_desktop {
        cmd_autodesk::rqhost_gate_validate(render.as_deref(), &args).map_err(|e| {
            if ai_mode {
                eprintln!("{}", format_error_json(&AutoError::Msg(e.clone())));
                std::process::exit(1);
            }
            miette::miette!("{e}")
        })?;
        if base_desktop {
            // PLAN-063 T-02：desktop 底座 = 连接在先的虚拟桌面合成器端点
            //（不孵化——rqhost ensure/spawn 分支不进入；端点缺席 = 具名
            // 报错提示先启动桌面）。env 通道 = AUTO_VM_RENDER +
            // AUTO_DESKTOP_ENDPOINT（run_vm_rqhost_client::resolve_vm_rq_base
            // 消费；纯 std env，无需 ui-extra 符号——Core 形态已在上方
            // rqhost_gate_validate 具名失败，不落此臂）。
            let endpoint = desktop_endpoint.clone().ok_or_else(|| {
            miette::miette!(
                "--render=desktop 需要 --desktop-endpoint <pipe>（虚拟桌面合成器端点）——请先启动虚拟桌面"
            )
        })?;
            std::env::set_var("AUTO_VM_RENDER", "desktop");
            std::env::set_var("AUTO_DESKTOP_ENDPOINT", &endpoint);
            println!("  render-queue: desktop compositor endpoint ({endpoint})");
        } else {
            #[cfg(feature = "ui-extra")]
            auto_ui_runtime::ui::desktop_protocol::rqhost::ensure_rqhost_ready().map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&AutoError::Msg(e.clone())));
                    std::process::exit(1);
                }
                miette::miette!("{e}")
            })?;
            // Core 形态在上方 rqhost_gate_validate 已具名返回；此块
            // 仅 ui-extra 编译（桌面协议面）。
            #[cfg(feature = "ui-extra")]
            {
                let wellknown = auto_ui_runtime::ui::desktop_protocol::rqhost::wellknown_pipe();
                std::env::set_var("AUTO_RQHOST_PIPE", &wellknown);
                args = cmd_autodesk::rqhost_injected_args(&wellknown, &args);
                // PLAN-683（remote 模式）：pac `desktop_render: remote` /
                // `--render=remote` → vm 轨分岔信号（AUTO_VM_RENDER env——
                // AUTO_RQHOST_PIPE 同位缝；run_vm_rqhost_client 消费）。
                let render_mode =
                    auto_ui_runtime::ui::desktop_protocol::coverage::RenderMode::resolve(
                        render.as_deref(),
                        am.pac_desktop_render().as_deref(),
                    );
                if render_mode
                    == auto_ui_runtime::ui::desktop_protocol::coverage::RenderMode::Remote
                {
                    std::env::set_var("AUTO_VM_RENDER", "remote");
                    println!("  render-queue: remote mode (headless iced host, DisplayList v2)");
                }
                println!("  render-queue: rqhost shared compositor ({wellknown})");
            }
        }
    }
    if !ai_mode {
        info!("Running project ...");
        println!();
        println!("------------ output ------------");
    }
    am.run(args).map_err(|e| {
        if ai_mode {
            eprintln!("{}", format_error_json(&AutoError::Msg(e.to_string())));
            // PLAN-765 T-03（纪要三 F-7）：进程内唯一未审计的静默
            // exit(1) 臂补挂——与 main_err 挂点（下方 951 行）同册。
            auto_host_runtime::host_runtime::exit_audit::exit_audit(1, "main_err_ai_mode");
            std::process::exit(1);
        }
        miette::miette!("{}", e)
    })?;
    if !ai_mode {
        println!("------------- end --------------");
    }
    Ok(())
}

/// The checked desktop session dispatches relative URLs to its own backend
/// (in-process or through the session proxy). A development port from pac.at
/// would rewrite them to absolute URLs before the session could handle them.
fn backend_port(cli: Option<&str>, pac: Option<u16>, checked_session: bool) -> Option<String> {
    match (cli, checked_session) {
        (Some(port), _) => Some(port.to_owned()),
        (None, true) => None,
        (None, false) => pac.map(|port| port.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::{backend_port, resolve_av_window_for_platform};

    #[test]
    fn av_window_resolution_enforces_linux_av_only_and_rejects_conflicts() {
        // Default unset stays None on both Linux and Windows.
        assert_eq!(
            resolve_av_window_for_platform(true, Some("av"), Some("av"), false, false, &[], &[])
                .unwrap(),
            None
        );
        assert_eq!(
            resolve_av_window_for_platform(false, Some("av"), Some("av"), false, false, &[], &[])
                .unwrap(),
            None
        );

        // Linux -r av accepts independent and rq.
        assert_eq!(
            resolve_av_window_for_platform(
                true,
                Some("av"),
                Some("av"),
                false,
                false,
                &["independent".to_string()],
                &[]
            )
            .unwrap(),
            Some("independent")
        );
        assert_eq!(
            resolve_av_window_for_platform(
                true,
                Some("av"),
                Some("av"),
                false,
                false,
                &["rq".to_string()],
                &[]
            )
            .unwrap(),
            Some("rq")
        );

        // Non-Linux rejected before tool spawn.
        for mode in ["independent", "rq"] {
            let err = resolve_av_window_for_platform(
                false,
                Some("av"),
                Some("av"),
                false,
                false,
                &[mode.to_string()],
                &[],
            )
            .unwrap_err();
            assert!(err.contains("unsupported-platform"), "{mode}: {err}");
        }

        // Duplicate values rejected.
        let err = resolve_av_window_for_platform(
            true,
            Some("av"),
            Some("av"),
            false,
            false,
            &["independent".to_string(), "rq".to_string()],
            &[],
        )
        .unwrap_err();
        assert!(err.contains("duplicate-flag"), "{err}");

        // Unknown / empty values rejected.
        for bad in ["", "desktop", "Independent"] {
            let err = resolve_av_window_for_platform(
                true,
                Some("av"),
                Some("av"),
                false,
                false,
                &[bad.to_string()],
                &[],
            )
            .unwrap_err();
            assert!(err.contains("invalid-mode"), "{bad}: {err}");
        }

        // Non-AV renders rejected.
        for (prof, render) in [
            (Some("rs"), Some("rs")),
            (None, Some("vue")),
            (None, Some("iced")),
            (None, None),
        ] {
            let err = resolve_av_window_for_platform(
                true,
                prof,
                render,
                false,
                false,
                &["rq".to_string()],
                &[],
            )
            .unwrap_err();
            assert!(err.contains("invalid-render"), "{render:?}: {err}");
        }

        // Conflicting `-q` or `--desktop-endpoint` rejected.
        let err = resolve_av_window_for_platform(
            true,
            Some("av"),
            Some("av"),
            true,
            false,
            &["rq".to_string()],
            &[],
        )
        .unwrap_err();
        assert!(err.contains("conflicting-flag"), "{err}");
        let err = resolve_av_window_for_platform(
            true,
            Some("av"),
            Some("av"),
            false,
            true,
            &["rq".to_string()],
            &[],
        )
        .unwrap_err();
        assert!(err.contains("conflicting-flag"), "{err}");

        // Passthrough bypass after `--` rejected.
        let err = resolve_av_window_for_platform(
            true,
            Some("av"),
            Some("av"),
            false,
            false,
            &[],
            &["--av-window".to_string(), "rq".to_string()],
        )
        .unwrap_err();
        assert!(err.contains("passthrough-disallowed"), "{err}");
    }

    #[test]
    fn checked_session_keeps_relative_urls_unless_the_user_selects_a_port() {
        assert_eq!(backend_port(None, Some(17825), true), None);
        assert_eq!(
            backend_port(Some("9100"), Some(17825), true).as_deref(),
            Some("9100")
        );
        assert_eq!(
            backend_port(None, Some(17825), false).as_deref(),
            Some("17825")
        );
        assert_eq!(
            backend_port(Some("bad"), None, true).as_deref(),
            Some("bad")
        );
        assert_eq!(backend_port(None, None, false), None);
    }
}
