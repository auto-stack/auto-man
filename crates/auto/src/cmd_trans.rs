//! PLAN-014 T-03：transpile 命令编排（自 main.rs 原样收编）。
//! 职责：单文件 `auto trans` 及 C/Rust/Python/JavaScript/GDScript/r2a 各
//! 语言臂。行为合同：输出形式（stdout/文件/成功信封）、错误 JSON、
//! 退出码零改。
use crate::cli_spec::TransTarget;
use crate::diag::{format_error_json, output_success, to_miette_err};

fn cli_err(ai_mode: bool, code: &str, message: &str) -> miette::Report {
    if ai_mode {
        eprintln!(
            "{}",
            serde_json::json!({"status": "error", "code": code, "message": message})
        );
        std::process::exit(1);
    }
    miette::miette!("{code}: {message}")
}

fn stem_of(path: &str) -> String {
    std::path::Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "main".to_string())
}

#[cfg(all(windows, feature = "ace-candidate"))]
fn transpile_c_via_ace(path: &str) -> auto_diagnostics::error::AutoResult<String> {
    let source = std::fs::read_to_string(path)
        .map_err(|e| auto_diagnostics::error::AutoError::Msg(format!("Failed to read {path}: {e}")))?;
    let stem = stem_of(path);
    let fileset = auto_lang_ace_host::c_transpile::transpile_package_c(&[(stem, source)], "main")
        .map_err(|(code, msg)| auto_diagnostics::error::AutoError::Msg(format!("{code}: {msg}")))?;
    let mut out = String::new();
    for f in &fileset.files {
        if f.name.ends_with(".h") {
            out.push_str(&format!("/* --- {} --- */\n{}\n", f.name, f.text));
        }
    }
    for name in ["generated.c", "main.c"] {
        if let Some(f) = fileset.files.iter().find(|item| item.name == name) {
            out.push_str(&format!("/* --- {} --- */\n{}\n", f.name, f.text));
        }
    }
    if out.is_empty() {
        for f in &fileset.files {
            if f.name != "manifest.txt" {
                out.push_str(&f.text);
                out.push('\n');
            }
        }
    }
    Ok(out)
}

#[cfg(not(all(windows, feature = "ace-candidate")))]
fn transpile_c_via_ace(_path: &str) -> auto_diagnostics::error::AutoResult<String> {
    Err(auto_diagnostics::error::AutoError::Msg(
        "ace.c/renderer-unavailable: A2C renderer requires Windows and `ace-candidate` feature".into(),
    ))
}

#[cfg(all(windows, feature = "ace-candidate"))]
fn transpile_py_via_ace(path: &str) -> auto_diagnostics::error::AutoResult<String> {
    let source = std::fs::read_to_string(path)
        .map_err(|e| auto_diagnostics::error::AutoError::Msg(format!("Failed to read {path}: {e}")))?;
    let stem = stem_of(path);
    let fileset = auto_lang_ace_host::python_transpile::transpile_scalar_source(&source, &stem, "main")
        .map_err(|e| auto_diagnostics::error::AutoError::Msg(format!("{}: {}", e.code, e.message)))?;
    Ok(fileset
        .files
        .iter()
        .filter(|f| f.name != "manifest.txt" && f.name.ends_with(".py"))
        .map(|f| format!("# --- {} ---\n{}", f.name, f.text))
        .collect::<Vec<_>>()
        .join("\n"))
}

#[cfg(not(all(windows, feature = "ace-candidate")))]
fn transpile_py_via_ace(_path: &str) -> auto_diagnostics::error::AutoResult<String> {
    Err(auto_diagnostics::error::AutoError::Msg(
        "ace.py/renderer-unavailable: Python ACE renderer requires Windows and `ace-candidate` feature".into(),
    ))
}

#[cfg(all(windows, feature = "ace-candidate"))]
fn transpile_js_via_ace(path: &str) -> auto_diagnostics::error::AutoResult<String> {
    let source = std::fs::read_to_string(path)
        .map_err(|e| auto_diagnostics::error::AutoError::Msg(format!("Failed to read {path}: {e}")))?;
    let stem = stem_of(path);
    let fileset = auto_lang_ace_host::script_transpile::transpile_scalar_source(&source, &stem, "main")
        .map_err(|e| auto_diagnostics::error::AutoError::Msg(format!("{}: {}", e.code, e.message)))?;
    Ok(fileset
        .files
        .iter()
        .filter(|f| f.name != "manifest.txt" && f.name.ends_with(".js"))
        .map(|f| format!("// --- {} ---\n{}", f.name, f.text))
        .collect::<Vec<_>>()
        .join("\n"))
}

#[cfg(not(all(windows, feature = "ace-candidate")))]
fn transpile_js_via_ace(_path: &str) -> auto_diagnostics::error::AutoResult<String> {
    Err(auto_diagnostics::error::AutoError::Msg(
        "ace.js/renderer-unavailable: JS ACE renderer requires Windows and `ace-candidate` feature".into(),
    ))
}

#[cfg(all(windows, feature = "ace-candidate"))]
fn transpile_ts_via_ace(path: &str) -> auto_diagnostics::error::AutoResult<String> {
    let source = std::fs::read_to_string(path)
        .map_err(|e| auto_diagnostics::error::AutoError::Msg(format!("Failed to read {path}: {e}")))?;
    let stem = stem_of(path);
    let fileset = auto_lang_ace_host::script_transpile::transpile_typescript_source(&source, &stem, "main")
        .map_err(|e| auto_diagnostics::error::AutoError::Msg(format!("{}: {}", e.code, e.message)))?;
    Ok(fileset
        .files
        .iter()
        .filter(|f| f.name != "manifest.txt" && f.name.ends_with(".ts"))
        .map(|f| format!("// --- {} ---\n{}", f.name, f.text))
        .collect::<Vec<_>>()
        .join("\n"))
}

#[cfg(not(all(windows, feature = "ace-candidate")))]
fn transpile_ts_via_ace(_path: &str) -> auto_diagnostics::error::AutoResult<String> {
    Err(auto_diagnostics::error::AutoError::Msg(
        "ace.ts/renderer-unavailable: TS ACE renderer requires Windows and `ace-candidate` feature".into(),
    ))
}

pub(crate) fn c(ai_mode: bool, path: String, target: Option<String>) -> miette::Result<()> {
    if let Some(target_val) = target {
        // SAFETY: set_var is safe in single-threaded context during CLI startup
        #[allow(deprecated)]
        unsafe {
            std::env::set_var("AUTO_TARGET", target_val);
        }
    }
    auto_man_runtime::c_engine::validate_choice()
        .map_err(|e| cli_err(ai_mode, "ace.engine/legacy-retired", &e))?;
    let c = transpile_c_via_ace(path.as_str()).map_err(|e| {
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
        let err = auto_diagnostics::error::AutoError::Io(format!("Failed to read file: {e}"));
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
        auto_man_runtime::rust_engine::discover_project_with_deps(std::path::Path::new(&path))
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
    let has_external_deps = discovered
        .modules
        .iter()
        .any(|(pkg, _, _)| pkg != &discovered.entry_package);
    if has_external_deps {
        let files = auto_man_runtime::rust_engine::render_multi_package_files(
            &discovered.modules,
            &discovered.entry_package,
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
    if discovered.modules.len() > 1 {
        let app_modules: Vec<(String, String)> = discovered
            .modules
            .iter()
            .map(|(_, id, src)| (id.clone(), src.clone()))
            .collect();
        let files = auto_man_runtime::rust_engine::render_package_files(
            &app_modules,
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
    auto_man_runtime::rust_engine::validate_choice().map_err(|e| miette::miette!("{e}"))?;
    rust_via_a2r(ai_mode, path)
}

pub(crate) fn python(ai_mode: bool, path: String) -> miette::Result<()> {
    let py = transpile_py_via_ace(path.as_str()).map_err(|e| {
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
    auto_man_runtime::script_engine::validate_choice()
        .map_err(|e| cli_err(ai_mode, "ace.engine/legacy-retired", &e))?;
    let js = transpile_js_via_ace(path.as_str()).map_err(|e| {
        if ai_mode {
            eprintln!("{}", format_error_json(&e));
            std::process::exit(1);
        }
        to_miette_err(e)
    })?;
    output_success(ai_mode, &js);
    Ok(())
}

pub(crate) fn gdscript(ai_mode: bool, _path: String) -> miette::Result<()> {
    refuse_deferred_godot(ai_mode, "gd")
}

fn refuse_deferred_godot(ai_mode: bool, target: &str) -> miette::Result<()> {
    let code = "ace.target/deferred";
    let message = format!(
        "target `{target}` (Godot/GDScript/TSCN) is deferred past M2 and legacy emitter is retired (PLAN-1315)"
    );
    Err(cli_err(ai_mode, code, &message))
}

pub(crate) fn trans(ai_mode: bool, path: String, target: TransTarget) -> miette::Result<()> {
    match target {
        TransTarget::Ts { output } => {
            auto_man_runtime::script_engine::validate_choice()
                .map_err(|e| cli_err(ai_mode, "ace.engine/legacy-retired", &e))?;
            let out_path = output.unwrap_or_else(|| {
                std::path::Path::new(&path)
                    .with_extension("ts")
                    .to_string_lossy()
                    .into_owned()
            });
            let ts = transpile_ts_via_ace(path.as_str()).map_err(|e| {
                if ai_mode {
                    eprintln!("{}", format_error_json(&e));
                    std::process::exit(1);
                }
                to_miette_err(e)
            })?;
            std::fs::write(&out_path, &ts)
                .map_err(|e| miette::miette!("Failed to write: {}", e))?;
            println!("[trans] {} -> {}", path, out_path);
        }
        TransTarget::C { output } => {
            auto_man_runtime::c_engine::validate_choice()
                .map_err(|e| cli_err(ai_mode, "ace.engine/legacy-retired", &e))?;
            let c = transpile_c_via_ace(path.as_str()).map_err(|e| {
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
            auto_man_runtime::rust_engine::validate_choice().map_err(|e| miette::miette!("{e}"))?;
            if merge {
                return rust_merged_via_a2r(ai_mode, path.as_str(), output.as_deref());
            }
            return rust_via_a2r(ai_mode, path);
        }
        TransTarget::Python { output } => {
            let py = transpile_py_via_ace(path.as_str()).map_err(|e| {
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
            auto_man_runtime::script_engine::validate_choice()
                .map_err(|e| cli_err(ai_mode, "ace.engine/legacy-retired", &e))?;
            let js = transpile_js_via_ace(path.as_str()).map_err(|e| {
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
        TransTarget::Gd { output: _ } => {
            return refuse_deferred_godot(ai_mode, "gd");
        }
        TransTarget::Tscn { output: _ } => {
            return refuse_deferred_godot(ai_mode, "tscn");
        }
        TransTarget::Godot { output: _ } => {
            return refuse_deferred_godot(ai_mode, "godot");
        }
        // Plan 555 T07: Auto → Auto（s2s 改写器；W1 identity passthrough）
        // PLAN-982（982/REVERSE · round 202）：`--map` ⇒ 977 面——**ACE 规范
        // 方言**产物＋行级 source map sidecar（诊断位置经
        // `auto_s2s::emit::source_line_for_output` 映回原源行）。
        TransTarget::Auto { output, map } => {
            if let Some(map_path) = map {
                let src_text = std::fs::read_to_string(&path)
                    .map_err(|e| miette::miette!("Failed to read {}: {}", path, e))?;
                let (canonical, entries) = auto_s2s::auto_s2s::lower_source_for_ace(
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
            let src_text = std::fs::read_to_string(&path)
                .map_err(|e| miette::miette!("Failed to read {}: {}", path, e))?;
            let (lowered, _) =
                auto_s2s::auto_s2s::lower_source_for_ace(&src_text).map_err(|e| {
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
    let _ = (path, output);
    let err = auto_diagnostics::error::AutoError::Msg(
        "ace.trans/retired: legacy r2a transpiler retired by PLAN-1317".into(),
    );
    if ai_mode {
        eprintln!("{}", format_error_json(&err));
        std::process::exit(1);
    }
    Err(to_miette_err(err))
}
