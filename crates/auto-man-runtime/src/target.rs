//! Target 数据半与语言/FS 效果方法（PLAN-809 T-03 起）：
//! - `Target`/`TargetKind`/`TargetOrigin`/`get_root_dir`/`set_to_vec` 单一
//!   实现于 `auto-man-core/src/target.rs`（声明归一/选择/投影纯规则），
//!   本模块 re-export 保持旧公开路径与类型身份；
//! - transpile/scan/clean 等**效果方法**以 `TargetEffects` 扩展 trait 承接
//!   （Rust 不允许跨 crate inherent impl）——`use auto_man::target::*` 或
//!   `use auto_man::*` 即可继续 `t.scan()`/`t.transpile_auto()` 方法语法；
//! - `TargetStatus`（tabled 展示）留本模块。

use crate::dir::Dir;
use crate::git::check_changes;
use crate::AutoResult;
use auto_host_runtime::util::*;
use auto_val::{AutoPath, AutoStr};
use log::*;
use std::path::{Path, PathBuf};
use tabled::Tabled;

pub use auto_man_core::target::{
    get_root_dir, get_root_dir_with_probe, set_to_vec, Target, TargetKind, TargetOrigin,
};

/// Target 的语言转译/FS 扫描/清理效果方法（原 inherent impl 的逐字承接；
/// 纯规则半见 auto-man-core::target）。
pub trait TargetEffects {
    fn transpile_auto(&mut self) -> AutoResult<()>;
    fn transpile_auto_with_cache(&mut self) -> AutoResult<()>;
    fn exists(&self) -> bool;
    fn downloaded(&self) -> bool;
    fn clean(&self) -> AutoResult<()>;
    fn print_info(&self) -> AutoResult<()>;
    fn scan(&mut self) -> AutoResult<()>;
}

/// collect_srcs 的自由函数形态（原 pub(crate) 方法；避免 trait 可见面扩宽）。
pub fn collect_target_srcs(t: &mut Target) -> AutoResult<()> {
    use crate::dir::DirEffects;
    let mut sub_srcs = std::collections::HashSet::new();
    for d in t.dirs.values() {
        let dir_srcs = d.collect_srcs()?;
        sub_srcs.extend(dir_srcs);
    }
    t.srcs.extend(sub_srcs);

    if !t.deps.is_empty() {
        for dep in t.deps.iter_mut() {
            collect_target_srcs(dep)?;
        }
    }
    Ok(())
}

impl TargetEffects for Target {
    fn transpile_auto(&mut self) -> AutoResult<()> {
        use indicatif::{ProgressBar, ProgressStyle};

        if self.autos.is_empty() {
            return Ok(());
        }

        // PLAN-982 / PLAN-1188：项目构建面遵守显式引擎选择，按受控工程根保留层级
        // 模块身份（`<dir>/<file>.at` → `<dir>.<file>`、`<dir>/mod.at` → `<dir>`），
        // 原子发布 `rust/src/` 并在失败时保留前一版；绝不静默回退旧转译。
        if self.lang.as_str() == "rust" {
            crate::rust_engine::validate_choice()?;
            crate::rust_engine::note_ace_a2r_dispatch();
            crate::rust_engine::write_proof_if_requested();
            let raw_paths: Vec<PathBuf> = self
                .autos
                .iter()
                .map(|p| PathBuf::from(p.as_str()))
                .collect();
            let preferred_entry = raw_paths
                .iter()
                .find(|p| p.file_name().and_then(|n| n.to_str()) == Some("main.at"))
                .cloned();
            let root_dir = preferred_entry
                .as_deref()
                .and_then(|p| p.parent())
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let discovered = crate::rust_engine::collect_target_modules_with_deps(
                root_dir,
                &raw_paths,
                preferred_entry.as_deref(),
            )
            .map_err(|(code, message)| format!("{code}: {message}"))?;
            let has_external_deps = discovered
                .modules
                .iter()
                .any(|(pkg, _, _)| pkg != &discovered.entry_package);
            if has_external_deps {
                let files = crate::rust_engine::render_multi_package_files(
                    &discovered.modules,
                    &discovered.entry_package,
                    &discovered.entry_module,
                )
                .map_err(|(code, message)| format!("{code}: {message}"))?;
                let written =
                    crate::rust_engine::write_project_files_atomic(Path::new("rust/src"), &files)
                        .map_err(|(code, message)| format!("{code}: {message}"))?;
                for target in written {
                    self.srcs.insert(AutoStr::from(target));
                }
                return Ok(());
            }
            if self.autos.len() > 1 {
                let app_modules: Vec<(String, String)> = discovered
                    .modules
                    .into_iter()
                    .map(|(_, id, src)| (id, src))
                    .collect();
                let files = crate::rust_engine::render_package_files(
                    &app_modules,
                    &discovered.entry_module,
                )
                .map_err(|(code, message)| format!("{code}: {message}"))?;
                let written =
                    crate::rust_engine::write_project_files_atomic(Path::new("rust/src"), &files)
                        .map_err(|(code, message)| format!("{code}: {message}"))?;
                for target in written {
                    self.srcs.insert(AutoStr::from(target));
                }
                return Ok(());
            }
            let path = &self.autos[0];
            let source = std::fs::read_to_string(path.as_str())
                .map_err(|e| format!("Failed to read Auto file '{}': {}", path.as_str(), e))?;
            let module = AutoPath::new(path.as_str()).basename().as_str().to_string();
            let files = crate::rust_engine::render_files(&source, &module, "main")
                .map_err(|(code, message)| format!("{code}: {message}"))?;
            let written =
                crate::rust_engine::write_project_files_atomic(Path::new("rust/src"), &files)
                    .map_err(|(code, message)| format!("{code}: {message}"))?;
            for target in written {
                self.srcs.insert(AutoStr::from(target));
            }
            return Ok(());
        }

        // PLAN-982 (982/C): C/TS/Rust all execute exclusively through registered ACE renderers.
        let mut ace_c_package_done = false;

        // Create progress bar for transpilation
        let pb = ProgressBar::new(self.autos.len() as u64);
        pb.set_message("Transpiling Auto files");
        pb.set_style(
            ProgressStyle::default_bar()
                .template("{spinner} {msg} [{elapsed_precise}] [{wide_bar:.cyan/blue}] {pos}/{len}")
                .unwrap()
                .progress_chars("=> "),
        );

        for path in self.autos.iter() {
            pb.set_message(format!("Transpiling {}", path.as_str()));
            info!("Transpiling {}", path.as_str());

            if self.lang.as_str() == "ts" || self.lang.as_str() == "typescript" {
                crate::script_engine::validate_choice()?;
                crate::script_engine::write_proof_if_requested();
                if self.autos.len() > 1 {
                    return Err(format!(
                        "ace.ts/project-multi-unsupported: the A2X script leg does not serve \
                         multi-module projects yet ({} files to ts)",
                        self.autos.len()
                    )
                    .into());
                }
                let source = std::fs::read_to_string(path.as_str()).map_err(|e| {
                    format!("Failed to read Auto file '{}': {}", path.as_str(), e)
                })?;
                let module = AutoPath::new(path.as_str()).basename().as_str().to_string();
                let files = crate::script_engine::render_files(&source, &module, "main")
                    .map_err(|(code, message)| format!("{code}: {message}"))?;
                std::fs::create_dir_all("ts/src")
                    .map_err(|e| format!("Failed to create dir 'ts/src': {e}"))?;
                crate::script_engine::note_a2js_dispatch();
                for (name, text) in files {
                    let target = format!("ts/src/{name}");
                    std::fs::write(&target, text)
                        .map_err(|e| format!("Failed to write '{target}': {e}"))?;
                    self.srcs.insert(AutoStr::from(target));
                }
                return Ok(());
            } else {
                crate::c_engine::validate_choice()?;
                if !crate::c_engine::renderer_installed() {
                    return Err("ace.c/renderer-unavailable: no A2C renderer is installed in this build (enable the ace-candidate feature)".into());
                }
                if !ace_c_package_done {
                    let mut modules: Vec<(String, String)> = Vec::with_capacity(self.autos.len());
                    for module_path in self.autos.iter() {
                        let source = std::fs::read_to_string(module_path.as_str()).map_err(|e| {
                            format!("Failed to read Auto file '{}': {}", module_path.as_str(), e)
                        })?;
                        let module = AutoPath::new(module_path.as_str())
                            .basename()
                            .as_str()
                            .to_string();
                        modules.push((module, source));
                    }
                    let files = crate::c_engine::render_package_files(&modules, "main")
                        .map_err(|(code, message)| format!("{code}: {message}"))?;
                    crate::c_engine::note_ace_a2c_dispatch();
                    let root = Path::new(path.as_str())
                        .parent()
                        .map(|d| d.to_path_buf())
                        .unwrap_or_else(|| PathBuf::from("."));
                    for (name, text) in &files {
                        let out_path = root.join(name);
                        std::fs::write(&out_path, text)
                            .map_err(|e| format!("Failed to write '{}': {e}", out_path.display()))?;
                        if name.ends_with(".h") {
                            if let Some(d) = out_path.parent() {
                                let d_str = d.to_string_lossy().to_string();
                                if !d_str.is_empty() {
                                    self.incs.insert(AutoStr::from(d_str));
                                }
                            }
                        } else {
                            self.srcs
                                .insert(AutoStr::from(out_path.to_string_lossy().to_string()));
                        }
                    }
                    crate::c_engine::write_proof_if_requested();
                    ace_c_package_done = true;
                }
            }

            pb.inc(1);
        }

        pb.finish_with_message("Transpilation complete");

        // PLAN-982（982/C）：legacy 腿也留回执（只在 `AUTO_ACE_C_PROOF` 请求时
        // 写）——"零 legacy 派发"因此可以被外部见证，而不是自报。
        crate::c_engine::write_proof_if_requested();

        // Recursively transpile dependencies
        for dep in self.deps.iter_mut() {
            dep.transpile_auto()?;
        }

        // Plan 328: If this is a Rust target with #[api] endpoints, generate
        // the Axum server code (router.rs + main.rs) after a2r transpilation.
        if self.lang.as_str() == "rust" {
            if let Err(e) = generate_api_server(self) {
                eprintln!("[a2r] API server generation failed: {}", e);
            }
        }

        Ok(())
    }

    /// Transpile Auto files through ACE (legacy C-only cache path retired in PLAN-1315).
    fn transpile_auto_with_cache(&mut self) -> AutoResult<()> {
        self.transpile_auto()
    }

    fn exists(&self) -> bool {
        if self.is_main {
            return true;
        }
        for dir in self.dirs.values() {
            if dir.name != "." && Path::new(dir.to_string().as_str()).is_dir() {
                return true;
            }
        }
        false
    }

    fn downloaded(&self) -> bool {
        let loc = self.location();
        return loc.is_dir();
    }

    fn clean(&self) -> AutoResult<()> {
        if !(self.kind == TargetKind::Dep || self.kind == TargetKind::Device) {
            return Err(format!(
                "Target {} is not a dependency or device, no need to clean",
                self.name
            )
            .into());
        }
        // check if dir is a git directory
        let dir = AutoPath::new(&self.at);
        check_changes(&dir)?;
        println!("target {} is ok to clean!", self.name);
        std::fs::remove_dir_all(&dir.path())?;
        Ok(())
    }

    fn print_info(&self) -> AutoResult<()> {
        println!("Target: {}", self.name);
        println!("Kind: {}", self.kind);
        println!("Root: {}", self.at);
        println!(
            "Dirs: {}",
            self.dirs
                .values()
                .map(|d| d.name.to_string())
                .collect::<Vec<String>>()
                .join(", ")
        );

        Ok(())
    }

    fn scan(&mut self) -> AutoResult<()> {
        use crate::dir::{check_incs, scan_specific_srcs, DirEffects};
        println!(
            "scanning target: {}:{} at {}",
            self.kind, self.name, self.at
        );
        if !self.props.has("defines") {
            let defines = Vec::<AutoStr>::new();
            self.props.set("defines", defines);
        }

        // 0. check for properties that needs to be scanned
        for (_, v) in self.props.iter() {
            if let auto_val::Value::Node(n) = v {
                if n.name == "file" {
                    // TODO: for file node, check it's existence
                }
            }
        }
        // info!("scanning sources for {}", self.name);
        // TODO: why do we need to clone dirs?
        // 1. check dirs for existence
        check_dirs(self)?;

        let mut succ_srcs = std::collections::HashSet::new();
        let mut succ_incs = std::collections::HashSet::new();

        if self.is_scan {
            let mut target_dir = Dir::from_str(".".into(), self.at.clone(), self.kind.clone());
            target_dir.show_headers = self.show_headers;
            target_dir.scan()?;
            succ_srcs.extend(target_dir.srcs.clone());
            succ_incs.extend(target_dir.incs.clone());
        }

        // 2. check for target level specified srcs/incs
        let srcs = self
            .srcs
            .iter()
            .map(|s| s.clone())
            .collect::<Vec<AutoStr>>();
        let scanned_srcs = scan_specific_srcs(&srcs, &self.at)?;
        succ_srcs.extend(scanned_srcs);

        let incs = self
            .incs
            .iter()
            .map(|s| s.clone())
            .collect::<Vec<AutoStr>>();
        let scanned_incs = check_incs(&incs, &self.at)?;
        succ_incs.extend(scanned_incs);

        // 3. for each dir, scan for source files, include dirs
        let mut dirs = std::mem::take(&mut self.dirs);
        for dir in dirs.values_mut() {
            // info!("scanning dir: {}", dir.to_string());
            dir.show_headers = self.show_headers;
            dir.scan()?;
            // NOTE: srcs in dirs should be included into the target in needed builder
            // succ_srcs.extend(dir.srcs.clone());
            succ_incs.extend(dir.incs.clone());
        }
        self.dirs = dirs;

        self.srcs = succ_srcs.into_iter().collect();
        self.incs = succ_incs.into_iter().collect();
        // dirs are moved out and scanned, with all infomation merged into the target
        // so we don't need to store dirs anymore
        // self.dirs is empty now

        // 4. scan deps of this target

        for dep in &mut self.deps {
            dep.scan()?;
        }

        scan_auto(self)?;

        Ok(())
    }
}

/// scan 的私有辅助（原 Target 私有方法，效果半留此）。

/// 原 Target 私有效果辅助（自由函数形态，供 TargetEffects 调用）。
fn check_dirs(t: &Target) -> AutoResult<()> {
    // 1. check prop `dirs` for existing dirs
    for dir in t.dirs.values() {
        let path = dir.to_string();
        let path = Path::new(path.as_str());
        if !path.is_dir() {
            return Err(format!("checking dir: {} is not a directory", path.display()).into());
        }
    }
    Ok(())
}

fn scan_auto(t: &mut Target) -> AutoResult<()> {
    let mut auto_files = Vec::new();
    let root = Path::new(t.at.as_str());
    scan_auto_dir(t, root, &mut auto_files);
    t.autos.extend(auto_files);
    Ok(())
}

fn scan_auto_dir(t: &Target, dir: &Path, files: &mut Vec<AutoStr>) {
    // PLAN-809 T-05：排除表/下潜过滤规则单源在 auto_man_core::selection。
    if let Ok(entries) = dir.read_dir() {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension() == Some(std::ffi::OsStr::new("at")) {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if auto_man_core::is_excluded_auto_config(name) {
                    continue;
                }
                files.push(path.unified());
            } else if path.is_dir() && t.recurse {
                let dir_name = path.file_name().unwrap_or_default().to_string_lossy();
                if !auto_man_core::auto_recurse_into(&dir_name) {
                    continue;
                }
                scan_auto_dir(t, &path, files);
            }
        }
    }
}

/// Plan 328: Generate Axum HTTP server code from #[api] endpoints.
fn generate_api_server(t: &Target) -> Result<(), String> {
    use auto_api_contract::targets::TauriGenerator;
    use auto_api_contract::ApiExtractor;
    use auto_api_contract::ApiModule;
    use auto_web::api::AxumGenerator; // Plan 328 IPC

    // Collect #[api] endpoints from all .at source files
    let mut combined_module = ApiModule::new("api".to_string());
    let extractor = ApiExtractor::new();

    for path in t.autos.iter() {
        let content = std::fs::read_to_string(path.as_str())
            .map_err(|e| format!("Failed to read '{}': {}", path, e))?;
        let api_module = match extractor.extract_from_source("api", &content) {
            Ok(m) => m,
            Err(_) => continue, // skip unparseable files
        };
        for endpoint in api_module.endpoints {
            combined_module.add_endpoint(endpoint);
        }
        for typ in api_module.types {
            combined_module.types.push(typ);
        }
    }

    if combined_module.endpoints.is_empty() {
        return Ok(()); // No #[api] endpoints, skip server generation
    }

    let rs_dir = "rust/src";
    std::fs::create_dir_all(rs_dir)
        .map_err(|e| format!("Failed to create dir '{}': {}", rs_dir, e))?;

    // Plan 328 IPC: detect Tauri frontend by checking for tauri.conf.json
    // in the project root. If present → IPC commands (invoke_handler).
    // Otherwise → Axum HTTP server.
    let at_str = t.at.to_string();
    let project_root = std::path::Path::new(&at_str)
        .parent()
        .unwrap_or(std::path::Path::new("."));
    let is_tauri = project_root.join("tauri.conf.json").exists()
        || project_root.join("src-tauri").exists()
        || project_root.join("tauri/tauri.conf.json").exists();

    if is_tauri {
        eprintln!(
            "[a2r] Generating Tauri IPC commands with {} endpoint(s)",
            combined_module.endpoints.len()
        );
        let gen = TauriGenerator::new();
        let commands_code = gen.generate_full(&combined_module);
        std::fs::write(format!("{}/commands.rs", rs_dir), commands_code)
            .map_err(|e| format!("Failed to write commands.rs: {}", e))?;
        let main_code = gen.generate_server_main(&combined_module.endpoints);
        std::fs::write(format!("{}/main.rs", rs_dir), main_code)
            .map_err(|e| format!("Failed to write main.rs: {}", e))?;
        eprintln!("[a2r] Generated rust/src/commands.rs and rust/src/main.rs (Tauri IPC)");
    } else {
        eprintln!(
            "[a2r] Generating Axum HTTP server with {} endpoint(s)",
            combined_module.endpoints.len()
        );
        let gen = AxumGenerator::new();
        let router_code = gen.generate_full(&combined_module);
        std::fs::write(format!("{}/router.rs", rs_dir), router_code)
            .map_err(|e| format!("Failed to write router.rs: {}", e))?;
        let main_code = gen.generate_server_main();
        std::fs::write(format!("{}/main.rs", rs_dir), main_code)
            .map_err(|e| format!("Failed to write main.rs: {}", e))?;
        eprintln!("[a2r] Generated rust/src/router.rs and rust/src/main.rs (Axum HTTP)");
    }
    Ok(())
}

#[derive(Tabled)]
pub struct TargetStatus {
    pub name: AutoStr,
    pub kind: AutoStr,
    pub at: AutoStr,
    pub dirs: AutoStr,
}

impl TargetStatus {
    pub fn from(target: &Target) -> Self {
        Self {
            name: target.name.clone(),
            kind: target.kind.to_string().into(),
            at: target.at.clone(),
            dirs: target
                .dirs
                .values()
                .map(|d| d.name.to_string())
                .collect::<Vec<String>>()
                .join(", ")
                .into(),
        }
    }
}
