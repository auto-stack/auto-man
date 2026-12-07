//! PLAN-014 T-03：transpile 命令编排（自 main.rs 原样收编）。
//! 职责：单文件 `auto trans` 及 C/Rust/Python/JavaScript/GDScript/r2a 各
//! 语言臂。行为合同：输出形式（stdout/文件/成功信封）、错误 JSON、
//! 退出码零改。
use crate::cli_spec::TransTarget;
use crate::diag::{format_error_json, output_success, to_miette_err};

pub(crate) fn c(ai_mode: bool, path: String, target: Option<String>) -> miette::Result<()> {
    if let Some(target_val) = target {
        // SAFETY: set_var is safe in single-threaded context during CLI startup
        #[allow(deprecated)]
        unsafe {
            std::env::set_var("AUTO_TARGET", target_val);
        }
    }
    let c = auto_lang_core::trans_c(path.as_str()).map_err(|e| {
        if ai_mode {
            eprintln!("{}", format_error_json(&e));
            std::process::exit(1);
        }
        to_miette_err(e)
    })?;
    output_success(ai_mode, &c);
    Ok(())
}

/// A2R 的 `--merge` 面：渲染三件套 → 内联合并 → 写文件/打印。
#[cfg(feature = "ace-candidate")]
fn rust_merged_via_a2r(ai_mode: bool, path: &str, output: Option<&str>) -> miette::Result<()> {
    let source =
        std::fs::read_to_string(path).map_err(|e| miette::miette!("Failed to read file: {e}"))?;
    auto_man_runtime::rust_engine::note_ace_a2r_dispatch();
    auto_man_runtime::rust_engine::write_proof_if_requested();
    let module = std::path::Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "trans".to_string());
    let fileset =
        auto_lang_ace_host::rust_transpile::transpile_scalar_source(&source, &module, "main")
            .map_err(|e| miette::miette!("{}: {}", e.code, e.message))?;
    let merged = auto_lang_ace_host::rust_transpile::merge_fileset(&fileset)
        .map_err(|e| miette::miette!("{}: {}", e.code, e.message))?;
    match output {
        Some(out) => {
            std::fs::write(out, &merged).map_err(|e| miette::miette!("Failed to write: {e}"))?;
            if !ai_mode {
                println!("[trans] {path} -> {out} (merged, a2r)");
            }
        }
        None => output_success(ai_mode, &merged),
    }
    Ok(())
}

#[cfg(not(feature = "ace-candidate"))]
fn rust_merged_via_a2r(_ai_mode: bool, _path: &str, _output: Option<&str>) -> miette::Result<()> {
    Err(miette::miette!(
        "ace.rust/executor-unavailable: AUTO_ACE_RUST selects A2R but this build has no ACE host"
    ))
}
/// A2R 候选腿（`AUTO_ACE_RUST` 选中时）：读源 → 宿主驱动渲染 → 把
/// `generated.rs`（降级后的程序）作为单文件输出；失败**具名**且不回退旧路径。
#[cfg(feature = "ace-candidate")]
fn rust_via_a2r(ai_mode: bool, path: String) -> miette::Result<()> {
    let source = std::fs::read_to_string(&path).map_err(|e| {
        let err = auto_lang_core::error::AutoError::Io(format!("Failed to read file: {e}"));
        if ai_mode {
            eprintln!("{}", format_error_json(&err));
            std::process::exit(1);
        }
        to_miette_err(err)
    })?;
    auto_man_runtime::rust_engine::note_ace_a2r_dispatch();
    auto_man_runtime::rust_engine::write_proof_if_requested();
    // PLAN-1188（T-02）：受控工程根递归发现（`a/b.at` → `a.b`，`a/mod.at` → `a`，
    // 同名冲突/符号链接/越界具名拒绝，跳过 `.am`/`rust`/`target`/`pac.at`）；
    // 多模块 ⇒ 包级车道整工程一次编译并原子发布 `rust/src/`；单文件保持原打印面。
    let discovered =
        auto_man_runtime::rust_engine::discover_project_modules(std::path::Path::new(&path))
            .map_err(|(code, message)| {
                if ai_mode {
                    eprintln!(
                        "{}",
                        serde_json::json!({"status": "error", "code": code, "message": message})
                    );
                    std::process::exit(1);
                }
                miette::miette!("{code}: {message}")
            })?;
    if discovered.modules.len() > 1 {
        let files = auto_man_runtime::rust_engine::render_package_files(
            &discovered.modules,
            &discovered.entry_module,
        )
        .map_err(|(code, message)| {
            if ai_mode {
                eprintln!(
                    "{}",
                    serde_json::json!({"status": "error", "code": code, "message": message})
                );
                std::process::exit(1);
            }
            miette::miette!("{code}: {message}")
        })?;
        auto_man_runtime::rust_engine::write_project_files_atomic(
            std::path::Path::new("rust/src"),
            &files,
        )
        .map_err(|(code, message)| {
            if ai_mode {
                eprintln!(
                    "{}",
                    serde_json::json!({"status": "error", "code": code, "message": message})
                );
                std::process::exit(1);
            }
            miette::miette!("{code}: {message}")
        })?;
        println!(
            "[a2r] project form: {} modules -> rust/src (entry `{}`)",
            discovered.modules.len(),
            discovered.entry_module
        );
        return Ok(());
    }
    let module = discovered.entry_module;
    match auto_lang_ace_host::rust_transpile::transpile_scalar_source(&source, &module, "main") {
        Ok(fileset) => {
            // 单文件面：输出降级后的程序（三件套中的 generated.rs）。
            let generated = fileset
                .files
                .iter()
                .find(|f| f.name == "generated.rs")
                .map(|f| f.text.clone())
                .unwrap_or_default();
            output_success(ai_mode, &generated);
            Ok(())
        }
        Err(err) => {
            let message = format!("{}: {}", err.code, err.message);
            if ai_mode {
                eprintln!(
                    "{}",
                    serde_json::json!({
                        "status": "error",
                        "code": err.code,
                        "message": err.message,
                    })
                );
                std::process::exit(1);
            }
            Err(miette::miette!("{message}"))
        }
    }
}

/// 无桥构建：A2R 被显式选中也没有实现 ⇒ **具名拒绝**，不静默回退旧路径。
#[cfg(not(feature = "ace-candidate"))]
fn rust_via_a2r(ai_mode: bool, _path: String) -> miette::Result<()> {
    let message = "AUTO_ACE_RUST selects A2R but this build has no ACE host \
                   (`ace-candidate` off); refusing instead of falling back to the legacy transpiler";
    if ai_mode {
        eprintln!(
            "{}",
            serde_json::json!({
                "status": "error",
                "code": "ace.rust/executor-unavailable",
                "message": message,
            })
        );
        std::process::exit(1);
    }
    Err(miette::miette!("ace.rust/executor-unavailable: {message}"))
}
pub(crate) fn rust(ai_mode: bool, path: String) -> miette::Result<()> {
    // PLAN-982 982/RUST：显式引擎选择。A2R 选中时走宿主驱动（无缓存、确定性
    // FileSet），并把**真实派发**记进观测；未选中时行为与旧路径完全一致。
    if auto_man_runtime::rust_engine::ace_a2r_selected() {
        return rust_via_a2r(ai_mode, path);
    }
    auto_man_runtime::rust_engine::note_legacy_dispatch();
    auto_man_runtime::rust_engine::write_proof_if_requested();
    let r = auto_lang_core::trans_rust(path.as_str()).map_err(|e| {
        if ai_mode {
            eprintln!("{}", format_error_json(&e));
            std::process::exit(1);
        }
        to_miette_err(e)
    })?;
    output_success(ai_mode, &r);
    Ok(())
}

pub(crate) fn python(ai_mode: bool, path: String) -> miette::Result<()> {
    let py = auto_lang_core::trans_python(path.as_str()).map_err(|e| {
        if ai_mode {
            eprintln!("{}", format_error_json(&e));
            std::process::exit(1);
        }
        to_miette_err(e)
    })?;
    output_success(ai_mode, &py);
    Ok(())
}

pub(crate) fn javascript(ai_mode: bool, path: String) -> miette::Result<()> {
    let js = auto_lang_core::trans_javascript(path.as_str()).map_err(|e| {
        if ai_mode {
            eprintln!("{}", format_error_json(&e));
            std::process::exit(1);
        }
        to_miette_err(e)
    })?;
    output_success(ai_mode, &js);
    Ok(())
}

pub(crate) fn gdscript(ai_mode: bool, path: String) -> miette::Result<()> {
    let gd = auto_lang_core::trans_gdscript(path.as_str()).map_err(|e| {
        if ai_mode {
            eprintln!("{}", format_error_json(&e));
            std::process::exit(1);
        }
        to_miette_err(e)
    })?;
    output_success(ai_mode, &gd);
    Ok(())
}

#[cfg(feature = "ace-candidate")]
fn refuse_deferred_godot_if_ace(ai_mode: bool, target: &str) -> miette::Result<()> {
    if crate::ace_candidate::script_face_selected() {
        let code = "ace.target/deferred";
        let message = format!(
            "target `{target}` (Godot/GDScript/TSCN) is deferred past M2 per M2-TARGET-SCOPE-20261116; \
             refusing instead of falling back to the legacy emitter"
        );
        if ai_mode {
            eprintln!(
                "{}",
                serde_json::json!({"status": "error", "code": code, "message": message})
            );
            std::process::exit(1);
        }
        return Err(miette::miette!("{code}: {message}"));
    }
    Ok(())
}

#[cfg(not(feature = "ace-candidate"))]
fn refuse_deferred_godot_if_ace(_ai_mode: bool, _target: &str) -> miette::Result<()> {
    Ok(())
}

pub(crate) fn trans(ai_mode: bool, path: String, target: TransTarget) -> miette::Result<()> {
    match target {
        TransTarget::Ts { output } => {
            let out_path = output.unwrap_or_else(|| {
                std::path::Path::new(&path)
                    .with_extension("ts")
                    .to_string_lossy()
                    .into_owned()
            });
            let msg = auto_lang_core::trans_typescript_to(&path, &out_path).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&e));
                    std::process::exit(1);
                }
                to_miette_err(e)
            })?;
            println!("{}", msg);
        }
        TransTarget::C { output } => {
            let c = auto_lang_core::trans_c(path.as_str()).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&e));
                    std::process::exit(1);
                }
                to_miette_err(e)
            })?;
            if let Some(out) = output {
                std::fs::write(&out, &c).map_err(|e| miette::miette!("Failed to write: {}", e))?;
                println!("[trans] {} -> {}", path, out);
            } else {
                output_success(ai_mode, &c);
            }
        }
        TransTarget::Rust { output, merge } => {
            // 同一回执面：这条路径也把真实派发记下来（旧路径不静默）。
            if !auto_man_runtime::rust_engine::ace_a2r_selected() {
                auto_man_runtime::rust_engine::note_legacy_dispatch();
                auto_man_runtime::rust_engine::write_proof_if_requested();
            }
            if merge {
                // PLAN-982 982/RUST：A2R 的 merge 面 = 三件套**模块内联**成单个 .rs
                //（生成文本一字不改；只过滤 wrapper 的模块声明与 use）。
                if auto_man_runtime::rust_engine::ace_a2r_selected() {
                    return rust_merged_via_a2r(ai_mode, path.as_str(), output.as_deref());
                }
                let merged = auto_lang_core::trans_rust_merged(path.as_str()).map_err(|e| {
                    if ai_mode {
                        eprintln!("{}", format_error_json(&e));
                        std::process::exit(1);
                    }
                    to_miette_err(e)
                })?;
                let content = String::from_utf8_lossy(&merged);
                if let Some(out) = output {
                    std::fs::write(&out, &*merged)
                        .map_err(|e| miette::miette!("Failed to write: {}", e))?;
                    println!("[trans] {} -> {} (merged)", path, out);
                } else {
                    output_success(ai_mode, &content);
                }
            } else {
                let r = auto_lang_core::trans_rust(path.as_str()).map_err(|e| {
                    if ai_mode {
                        eprintln!("{}", format_error_json(&e));
                        std::process::exit(1);
                    }
                    to_miette_err(e)
                })?;
                if let Some(_out) = output {
                    println!("{}", r);
                } else {
                    output_success(ai_mode, &r);
                }
            }
        }
        TransTarget::Python { output } => {
            let py = auto_lang_core::trans_python(path.as_str()).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&e));
                    std::process::exit(1);
                }
                to_miette_err(e)
            })?;
            if let Some(out) = output {
                std::fs::write(&out, &py).map_err(|e| miette::miette!("Failed to write: {}", e))?;
                println!("[trans] {} -> {}", path, out);
            } else {
                output_success(ai_mode, &py);
            }
        }
        TransTarget::Js { output } => {
            let js = auto_lang_core::trans_javascript(path.as_str()).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&e));
                    std::process::exit(1);
                }
                to_miette_err(e)
            })?;
            if let Some(out) = output {
                std::fs::write(&out, &js).map_err(|e| miette::miette!("Failed to write: {}", e))?;
                println!("[trans] {} -> {}", path, out);
            } else {
                output_success(ai_mode, &js);
            }
        }
        TransTarget::Gd { output } => {
            refuse_deferred_godot_if_ace(ai_mode, "gd")?;
            let gd = auto_lang_core::trans_gdscript(path.as_str()).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&e));
                    std::process::exit(1);
                }
                to_miette_err(e)
            })?;
            if let Some(out) = output {
                std::fs::write(&out, &gd).map_err(|e| miette::miette!("Failed to write: {}", e))?;
                println!("[trans] {} -> {}", path, out);
            } else {
                output_success(ai_mode, &gd);
            }
        }
        TransTarget::Tscn { output } => {
            refuse_deferred_godot_if_ace(ai_mode, "tscn")?;
            let tscn = auto_lang_core::trans_tscn(path.as_str()).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&e));
                    std::process::exit(1);
                }
                to_miette_err(e)
            })?;
            if let Some(out) = output {
                std::fs::write(&out, &tscn)
                    .map_err(|e| miette::miette!("Failed to write: {}", e))?;
                println!("[trans] {} -> {}", path, out);
            } else {
                output_success(ai_mode, &tscn);
            }
        }
        TransTarget::Godot { output: _ } => {
            refuse_deferred_godot_if_ace(ai_mode, "godot")?;
            // trans_godot writes <base>.tscn and <base>.gd next to the source.
            let msg = auto_lang_core::trans_godot(path.as_str()).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&e));
                    std::process::exit(1);
                }
                to_miette_err(e)
            })?;
            output_success(ai_mode, &msg);
        }
        // Plan 555 T07: Auto → Auto（s2s 改写器；W1 identity passthrough）
        // PLAN-982（982/REVERSE · round 202）：`--map` ⇒ 977 面——**ACE 规范
        // 方言**产物＋行级 source map sidecar（诊断位置经
        // `auto_lang_core::trans::emit::source_line_for_output` 映回原源行）。
        TransTarget::Auto { output, map } => {
            if let Some(map_path) = map {
                let src_text = std::fs::read_to_string(&path)
                    .map_err(|e| miette::miette!("Failed to read {}: {}", path, e))?;
                let (canonical, entries) = auto_lang_core::trans::auto_s2s::lower_source_for_ace(
                    &src_text,
                )
                .map_err(|e| {
                    if ai_mode {
                        eprintln!("{}", format_error_json(&e));
                        std::process::exit(1);
                    }
                    to_miette_err(e)
                })?;
                let out_path = output.clone().unwrap_or_else(|| {
                    // sidecar 形态必须有产物文件：缺省落在输入旁的 .s2s.at。
                    format!("{}.s2s.at", path.trim_end_matches(".at"))
                });
                std::fs::write(&out_path, &canonical)
                    .map_err(|e| miette::miette!("Failed to write {}: {}", out_path, e))?;
                let sidecar = serde_json::json!(entries
                    .iter()
                    .map(|e| serde_json::json!({
                        "output_line": e.output_line,
                        "source_line": e.source_line,
                    }))
                    .collect::<Vec<_>>());
                std::fs::write(&map_path, serde_json::to_string_pretty(&sidecar).unwrap())
                    .map_err(|e| miette::miette!("Failed to write {}: {}", map_path, e))?;
                println!(
                    "[s2s] {} -> {} (ACE canonical dialect, map: {})",
                    path, out_path, map_path
                );
                return Ok(());
            }
            let lowered = auto_lang_core::trans_auto_s2s(path.as_str()).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&e));
                    std::process::exit(1);
                }
                to_miette_err(e)
            })?;
            if let Some(out) = output {
                std::fs::write(&out, &lowered)
                    .map_err(|e| miette::miette!("Failed to write: {}", e))?;
                println!("[s2s] {} -> {}", path, out);
            } else {
                output_success(ai_mode, &lowered);
            }
        }
    }
    Ok(())
}

pub(crate) fn r2a(ai_mode: bool, path: String, output: Option<String>) -> miette::Result<()> {
    let r = auto_lang_core::transpile_r2a_file(path.as_str()).map_err(|e| {
        if ai_mode {
            eprintln!("{}", format_error_json(&e));
            std::process::exit(1);
        }
        to_miette_err(e)
    })?;
    if let Some(out) = output {
        std::fs::write(&out, &r).map_err(|e| miette::miette!("Failed to write: {}", e))?;
        println!("[r2a] {} -> {}", path, out);
    } else {
        output_success(ai_mode, &r);
    }
    Ok(())
}
