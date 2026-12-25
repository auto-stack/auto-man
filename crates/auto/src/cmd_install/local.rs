//! Local `pac.at` build-and-install mode (`auto install --local [PATH]` and
//! `auto install local [PATH]`).
//!
//! Reads a local project's `pac.at`, builds its release binary, and installs
//! (or atomically replaces) it under the unified AutoPacs layout without
//! querying the remote AutoPacs index or requiring `pacs-trust.json`.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use auto_man_install::contract::{Code, InstallError, Result, INTERFACE, SCHEMA_VERSION};
use auto_man_install::provider::pacs::{
    self, LocalInstallResult, LocalPackageSpec,
};
use auto_man_install::service::default_state_dir;
use auto_val::{Node, Obj, Value};
use serde::Serialize;

use super::terminal::InstallTerminal;
use super::{error_json, EXIT_FAILED, EXIT_OK};

#[derive(Debug, Clone)]
pub struct LocalInstallOptions {
    pub path: Option<PathBuf>,
    pub root: Option<PathBuf>,
    pub bin: Option<String>,
    pub no_build: bool,
    pub clean: bool,
    pub dry_run: bool,
    pub yes: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BuilderPlan {
    Cargo {
        manifest_path: Option<PathBuf>,
        package: Option<String>,
        bin: Option<String>,
        features: Vec<String>,
        no_default_features: bool,
        target_dir: Option<PathBuf>,
    },
    Command {
        argv: Vec<String>,
    },
    Auto,
}

#[derive(Debug, Clone)]
struct ResolvedLocalPlan {
    id: String,
    title: String,
    version: String,
    project_dir: PathBuf,
    pac_path: PathBuf,
    builder: BuilderPlan,
    artifact_path: PathBuf,
    entrypoint: String,
    extra_files: Vec<(PathBuf, String)>,
    root: PathBuf,
    install_path: PathBuf,
    launcher_path: PathBuf,
    will_replace: bool,
}

#[derive(Debug, Clone, Serialize)]
struct LocalDryRunDoc {
    schema_version: u32,
    interface: &'static str,
    mode: &'static str,
    dry_run: bool,
    id: String,
    title: String,
    version: String,
    project_dir: PathBuf,
    pac_path: PathBuf,
    builder: &'static str,
    build_command: Option<Vec<String>>,
    no_build: bool,
    clean: bool,
    artifact_path: PathBuf,
    entrypoint: String,
    root: PathBuf,
    install_path: PathBuf,
    launcher_path: PathBuf,
    will_replace: bool,
}

#[derive(Debug, Clone, Serialize)]
struct LocalSuccessDoc {
    schema_version: u32,
    interface: &'static str,
    mode: &'static str,
    #[serde(flatten)]
    result: LocalInstallResult,
    cleaned: bool,
}

fn strip_windows_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}

fn normalize_dir(path: &Path) -> Result<PathBuf> {
    let canonical = std::fs::canonicalize(path).map_err(|e| {
        InstallError::new(
            Code::ReadFailed,
            format!("cannot access {}: {e}", path.display()),
        )
    })?;
    Ok(strip_windows_verbatim(canonical))
}

fn resolve_pac_and_dir(input: Option<&Path>) -> Result<(PathBuf, PathBuf)> {
    let raw = input.unwrap_or_else(|| Path::new("."));
    let (dir, pac) = if raw.is_file()
        && raw
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("pac.at"))
    {
        let parent = raw.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
        (parent.to_path_buf(), raw.to_path_buf())
    } else {
        (raw.to_path_buf(), raw.join("pac.at"))
    };
    if !pac.is_file() {
        return Err(InstallError::new(
            Code::ReadFailed,
            format!("no pac.at found at {}", pac.display()),
        ));
    }
    let project_dir = normalize_dir(&dir)?;
    let pac_path = project_dir.join(
        pac.file_name()
            .unwrap_or_else(|| std::ffi::OsStr::new("pac.at")),
    );
    Ok((project_dir, pac_path))
}

/// Property lookup across `install { ... }` kid node, `install: { ... }` Obj
/// prop, and top-level root properties (in that priority order).
struct PacLookup<'a> {
    root: &'a Node,
    install_node: Option<&'a Node>,
    install_obj: Option<&'a Obj>,
}

impl<'a> PacLookup<'a> {
    fn new(root: &'a Node) -> Self {
        let install_node = root.kids_iter().find_map(|(_, kid)| match kid {
            auto_val::Kid::Node(n) if n.name == "install" => Some(n.as_ref()),
            _ => None,
        });
        let install_obj = root.props_get_obj("install");
        Self {
            root,
            install_node,
            install_obj,
        }
    }

    fn prop_from_install(&self, keys: &[&str]) -> Option<Value> {
        for key in keys {
            if let Some(node) = self.install_node {
                let v = node.get_prop(key);
                if !matches!(v, Value::Nil | Value::Null) {
                    return Some(v);
                }
            }
            if let Some(obj) = self.install_obj {
                if let Some(v) = obj.get(*key) {
                    if !matches!(v, Value::Nil | Value::Null) {
                        return Some(v.clone());
                    }
                }
            }
        }
        None
    }

    fn prop_from_root(&self, keys: &[&str]) -> Option<Value> {
        for key in keys {
            let v = self.root.get_prop(key);
            if !matches!(v, Value::Nil | Value::Null) {
                return Some(v);
            }
        }
        None
    }

    fn get_any(&self, keys: &[&str]) -> Option<Value> {
        self.prop_from_install(keys)
            .or_else(|| self.prop_from_root(keys))
    }

    fn get_str_any(&self, keys: &[&str]) -> Option<String> {
        let v = self.get_any(keys)?;
        let s = v.to_astr().trim().to_string();
        (!s.is_empty()).then_some(s)
    }

    fn get_str_root(&self, keys: &[&str]) -> Option<String> {
        let v = self.prop_from_root(keys)?;
        let s = v.to_astr().trim().to_string();
        (!s.is_empty()).then_some(s)
    }

    fn get_bool_any(&self, keys: &[&str]) -> bool {
        let Some(v) = self.get_any(keys) else {
            return false;
        };
        match v {
            Value::Bool(b) => b,
            other => matches!(
                other.to_astr().trim().to_ascii_lowercase().as_str(),
                "true" | "1" | "yes"
            ),
        }
    }

    fn get_string_list_any(&self, keys: &[&str]) -> Vec<String> {
        let Some(v) = self.get_any(keys) else {
            return Vec::new();
        };
        match v {
            Value::Array(arr) => arr
                .iter()
                .map(|item| item.to_astr().trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            Value::Str(s) => s
                .split(|c: char| c == ',' || c.is_whitespace())
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(str::to_owned)
                .collect(),
            other => {
                let s = other.to_astr();
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    Vec::new()
                } else {
                    vec![trimmed.to_owned()]
                }
            }
        }
    }

    fn get_command_argv(&self, keys: &[&str]) -> Vec<String> {
        let Some(v) = self.get_any(keys) else {
            return Vec::new();
        };
        match v {
            Value::Array(arr) => arr
                .iter()
                .map(|item| item.to_astr().trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            other => split_command_line(other.to_astr().as_str()),
        }
    }
}

/// Minimal extension trait to borrow an `Obj` property from `auto_val::Node`
/// without moving it.
trait NodeObjExt {
    fn props_get_obj(&self, key: &str) -> Option<&Obj>;
}

impl NodeObjExt for Node {
    fn props_get_obj(&self, key: &str) -> Option<&Obj> {
        self.props_iter().find_map(|(k, v)| match (k, v) {
            (auto_val::ValueKey::Str(s), Value::Obj(obj)) if s == key => Some(obj.as_ref()),
            _ => None,
        })
    }
}

fn split_command_line(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in s.chars() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => current.push(c),
            (None, q @ ('"' | '\'')) => quote = Some(q),
            (None, c) if c.is_whitespace() => {
                if !current.is_empty() {
                    parts.push(std::mem::take(&mut current));
                }
            }
            (None, c) => current.push(c),
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

/// Lightweight parser for `[package].version` or `[workspace.package].version`
/// in a `Cargo.toml` file (avoids pulling `toml` into the `auto` crate).
fn read_cargo_version(cargo_toml: &Path) -> Option<String> {
    let content = std::fs::read_to_string(cargo_toml).ok()?;
    let mut section = String::new();
    let mut pkg_version = None;
    let mut ws_version = None;
    for raw in content.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = rest.trim().to_string();
            continue;
        }
        if section == "package" || section == "workspace.package" {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim() == "version" {
                    let val = v.trim();
                    let quoted = val
                        .strip_prefix('"')
                        .and_then(|s| s.strip_suffix('"'))
                        .or_else(|| val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')));
                    if let Some(ver) = quoted {
                        let ver = ver.trim().to_string();
                        if !ver.is_empty() {
                            if section == "package" {
                                pkg_version = Some(ver);
                            } else {
                                ws_version = Some(ver);
                            }
                        }
                    }
                }
            }
        }
    }
    pkg_version.or(ws_version)
}

fn resolve_relative_or_abs(base: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

fn resolve_plan(opts: &LocalInstallOptions, state_dir: &Path) -> Result<ResolvedLocalPlan> {
    let (project_dir, pac_path) = resolve_pac_and_dir(opts.path.as_deref())?;
    let cfg = auto_man_runtime::config_engine::parse_file(&pac_path, &Obj::new()).map_err(|e| {
        InstallError::new(
            Code::InvalidSchema,
            format!("failed to parse {}: {e}", pac_path.display()),
        )
    })?;
    resolve_plan_from_root(&cfg.root, project_dir, pac_path, opts, state_dir)
}

fn resolve_plan_from_root(
    root_node: &Node,
    project_dir: PathBuf,
    pac_path: PathBuf,
    opts: &LocalInstallOptions,
    state_dir: &Path,
) -> Result<ResolvedLocalPlan> {
    let lookup = PacLookup::new(root_node);
    let name = lookup.get_str_root(&["name"]).ok_or_else(|| {
        InstallError::new(
            Code::InvalidSchema,
            format!("{} is missing required `name` property", pac_path.display()),
        )
    })?;
    let id = lookup
        .prop_from_install(&["id"])
        .map(|v| v.to_astr().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| name.clone());
    if !pacs::is_id(&id) {
        return Err(InstallError::new(
            Code::InvalidArgument,
            format!(
                "package id `{id}` (from {}) must contain only lowercase ASCII letters, digits, and single hyphens; set `install {{ id: \"...\" }}`",
                pac_path.display()
            ),
        ));
    }

    let title = lookup
        .get_str_any(&["title"])
        .unwrap_or_else(|| name.clone());
    let lang = lookup
        .get_str_root(&["lang"])
        .unwrap_or_default()
        .to_ascii_lowercase();
    let explicit_builder = lookup
        .get_str_any(&["builder"])
        .map(|s| s.to_ascii_lowercase());
    let package = lookup.get_str_any(&["package"]);
    let manifest_raw = lookup.get_str_any(&["manifest", "cargo_manifest"]);
    let manifest_path = manifest_raw
        .as_deref()
        .map(|m| resolve_relative_or_abs(&project_dir, m));
    let features = lookup.get_string_list_any(&["features"]);
    let no_default_features = lookup.get_bool_any(&["no_default_features"]);
    let target_dir_raw = lookup.get_str_any(&["target_dir"]);
    let target_dir = target_dir_raw
        .as_deref()
        .map(|t| resolve_relative_or_abs(&project_dir, t));
    let artifact_raw = lookup.get_str_any(&["artifact", "release_bin", "desktop_exe"]);
    let build_cmd = lookup.get_command_argv(&["build_cmd"]);
    let declared_bin = lookup.get_str_any(&["bin"]);
    let bin_name = opts
        .bin
        .clone()
        .or(declared_bin.clone())
        .unwrap_or_else(|| id.clone());
    let resources = lookup.get_string_list_any(&["resources", "extra_files"]);

    let has_cargo_toml = manifest_path.is_some() || project_dir.join("Cargo.toml").is_file();
    let builder = match explicit_builder.as_deref() {
        Some("cargo") => BuilderPlan::Cargo {
            manifest_path: manifest_path.clone(),
            package: package.clone(),
            bin: opts.bin.clone().or(declared_bin.clone()),
            features,
            no_default_features,
            target_dir: target_dir.clone(),
        },
        Some("command") => {
            if build_cmd.is_empty() {
                return Err(InstallError::new(
                    Code::InvalidSchema,
                    "`builder: \"command\"` requires `build_cmd` in pac.at",
                ));
            }
            BuilderPlan::Command { argv: build_cmd }
        }
        Some("auto") => BuilderPlan::Auto,
        Some(other) => {
            return Err(InstallError::new(
                Code::InvalidSchema,
                format!("unknown install builder `{other}` (expected cargo | command | auto)"),
            ));
        }
        None => {
            if lang == "rust" || manifest_path.is_some() || package.is_some() || has_cargo_toml {
                BuilderPlan::Cargo {
                    manifest_path: manifest_path.clone(),
                    package: package.clone(),
                    bin: opts.bin.clone().or(declared_bin.clone()),
                    features,
                    no_default_features,
                    target_dir: target_dir.clone(),
                }
            } else if !build_cmd.is_empty() {
                BuilderPlan::Command { argv: build_cmd }
            } else {
                BuilderPlan::Auto
            }
        }
    };

    let cargo_toml_for_version = manifest_path
        .clone()
        .unwrap_or_else(|| project_dir.join("Cargo.toml"));
    let version = lookup
        .get_str_any(&["version"])
        .or_else(|| {
            matches!(builder, BuilderPlan::Cargo { .. })
                .then(|| read_cargo_version(&cargo_toml_for_version))
                .flatten()
        })
        .unwrap_or_else(|| "0.0.0-local".to_string());

    let artifact_path = if opts.bin.is_none() {
        if let Some(rel) = artifact_raw.as_deref() {
            let candidate = resolve_relative_or_abs(&project_dir, rel);
            #[cfg(windows)]
            let candidate = if candidate.extension().is_none()
                && !candidate.is_file()
            {
                candidate.with_extension("exe")
            } else {
                candidate
            };
            candidate
        } else {
            default_artifact_path(&project_dir, &builder, &bin_name)?
        }
    } else {
        default_artifact_path(&project_dir, &builder, &bin_name)?
    };

    let exe_file_name = artifact_path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| {
            InstallError::new(
                Code::InvalidArgument,
                format!("cannot determine executable filename from {}", artifact_path.display()),
            )
        })?
        .to_string();
    let entrypoint = if cfg!(windows) && !exe_file_name.to_ascii_lowercase().ends_with(".exe") {
        format!("{exe_file_name}.exe")
    } else {
        exe_file_name
    };
    if !pacs::valid_path(&entrypoint) {
        return Err(InstallError::new(
            Code::InvalidArgument,
            format!("invalid entrypoint filename `{entrypoint}`"),
        ));
    }

    let mut extra_files = Vec::new();
    for raw in resources {
        let rel = raw.replace('\\', "/");
        if !pacs::valid_path(&rel) {
            return Err(InstallError::new(
                Code::InvalidArgument,
                format!("invalid resource path `{raw}` in pac.at"),
            ));
        }
        let src = project_dir.join(&rel);
        extra_files.push((src, rel));
    }

    let normalized_root = opts.root.clone().map(strip_windows_verbatim);
    let (root, _) = pacs::resolve_local_root(state_dir, normalized_root.as_deref())?;
    let install_path = root.join("apps").join(&id);
    let launcher_name = if cfg!(windows) {
        format!("{id}.exe")
    } else {
        id.clone()
    };
    let launcher_path = root.join("bin").join(launcher_name);
    let will_replace = install_path.join(".auto-install.json").is_file();

    Ok(ResolvedLocalPlan {
        id,
        title,
        version,
        project_dir,
        pac_path,
        builder,
        artifact_path,
        entrypoint,
        extra_files,
        root,
        install_path,
        launcher_path,
        will_replace,
    })
}

fn default_artifact_path(
    project_dir: &Path,
    builder: &BuilderPlan,
    bin_name: &str,
) -> Result<PathBuf> {
    match builder {
        BuilderPlan::Cargo {
            manifest_path,
            target_dir,
            ..
        } => {
            let effective_target = if let Some(td) = target_dir {
                td.clone()
            } else if let Some(env_td) = std::env::var_os("CARGO_TARGET_DIR") {
                resolve_relative_or_abs(project_dir, &env_td.to_string_lossy())
            } else {
                let manifest_dir = manifest_path
                    .as_deref()
                    .and_then(Path::parent)
                    .unwrap_or(project_dir);
                manifest_dir.join("target")
            };
            let exe = if bin_name.ends_with(std::env::consts::EXE_SUFFIX) {
                bin_name.to_string()
            } else {
                format!("{bin_name}{}", std::env::consts::EXE_SUFFIX)
            };
            Ok(effective_target.join("release").join(exe))
        }
        BuilderPlan::Command { .. } | BuilderPlan::Auto => Err(InstallError::new(
            Code::InvalidSchema,
            "non-Cargo local installs must declare `artifact`, `release_bin`, or `desktop_exe` in pac.at",
        )),
    }
}

fn cargo_build_argv(builder: &BuilderPlan) -> Option<Vec<String>> {
    match builder {
        BuilderPlan::Cargo {
            manifest_path,
            package,
            bin,
            features,
            no_default_features,
            target_dir,
        } => {
            let mut argv = vec!["cargo".into(), "build".into(), "--release".into()];
            if let Some(m) = manifest_path {
                argv.push("--manifest-path".into());
                argv.push(m.to_string_lossy().into_owned());
            }
            if let Some(p) = package {
                argv.push("-p".into());
                argv.push(p.clone());
            }
            if let Some(b) = bin {
                argv.push("--bin".into());
                argv.push(b.clone());
            }
            if *no_default_features {
                argv.push("--no-default-features".into());
            }
            if !features.is_empty() {
                argv.push("--features".into());
                argv.push(features.join(","));
            }
            if let Some(td) = target_dir {
                argv.push("--target-dir".into());
                argv.push(td.to_string_lossy().into_owned());
            }
            Some(argv)
        }
        BuilderPlan::Command { argv } => Some(argv.clone()),
        BuilderPlan::Auto => None,
    }
}

fn builder_label(builder: &BuilderPlan) -> &'static str {
    match builder {
        BuilderPlan::Cargo { .. } => "cargo",
        BuilderPlan::Command { .. } => "command",
        BuilderPlan::Auto => "auto",
    }
}

fn run_build(plan: &ResolvedLocalPlan, human: bool) -> Result<()> {
    match &plan.builder {
        BuilderPlan::Cargo { .. } | BuilderPlan::Command { .. } => {
            let argv = cargo_build_argv(&plan.builder).expect("build argv present");
            let mut cmd = Command::new(&argv[0]);
            cmd.args(&argv[1..]).current_dir(&plan.project_dir);
            if human {
                cmd.stdout(Stdio::inherit()).stderr(Stdio::inherit());
            } else {
                // Keep stdout pure JSON in machine output mode.
                cmd.stdout(Stdio::from(std::io::stderr()))
                    .stderr(Stdio::inherit());
            }
            let status = cmd.status().map_err(|e| {
                InstallError::new(
                    Code::ProviderFailed,
                    format!("failed to run `{}`: {e}", argv.join(" ")),
                )
            })?;
            if !status.success() {
                return Err(InstallError::new(
                    Code::ProviderFailed,
                    format!(
                        "build failed (exit {}) for `{}`",
                        status.code().unwrap_or(1),
                        argv.join(" ")
                    ),
                ));
            }
            Ok(())
        }
        BuilderPlan::Auto => {
            let config = crate::load_am_config().unwrap_or_default();
            let dir = plan.project_dir.to_string_lossy().into_owned();
            let mut am = auto_man_runtime::Automan::new(&dir, config).map_err(|e| {
                InstallError::new(Code::ProviderFailed, format!("auto build init failed: {e}"))
            })?;
            am.scan().map_err(|e| {
                InstallError::new(Code::ProviderFailed, format!("auto scan failed: {e}"))
            })?;
            am.build().map_err(|e| {
                InstallError::new(Code::ProviderFailed, format!("auto build failed: {e}"))
            })
        }
    }
}

fn run_clean(plan: &ResolvedLocalPlan, human: bool) -> bool {
    let BuilderPlan::Cargo {
        manifest_path,
        target_dir,
        ..
    } = &plan.builder
    else {
        return false;
    };
    let mut cmd = Command::new("cargo");
    cmd.arg("clean").current_dir(&plan.project_dir);
    if let Some(m) = manifest_path {
        cmd.arg("--manifest-path").arg(m);
    }
    if let Some(td) = target_dir {
        cmd.arg("--target-dir").arg(td);
    }
    if human {
        cmd.stdout(Stdio::inherit()).stderr(Stdio::inherit());
    } else {
        cmd.stdout(Stdio::from(std::io::stderr()))
            .stderr(Stdio::inherit());
    }
    match cmd.status() {
        Ok(status) if status.success() => true,
        Ok(status) => {
            eprintln!(
                "warning: `cargo clean` exited with status {}",
                status.code().unwrap_or(1)
            );
            false
        }
        Err(e) => {
            eprintln!("warning: failed to run `cargo clean`: {e}");
            false
        }
    }
}

fn print_human_preview(plan: &ResolvedLocalPlan, opts: &LocalInstallOptions) {
    let action = if plan.will_replace {
        "REINSTALL"
    } else {
        "LOCAL INSTALL"
    };
    eprintln!();
    eprintln!("  [{action}]  {}  {}", plan.title, plan.version);
    eprintln!("  │ Source     {}", plan.pac_path.display());
    eprintln!("  │ Builder    {}", builder_label(&plan.builder));
    if opts.no_build {
        eprintln!("  │ Build      skipped (--no-build)");
    } else if let Some(argv) = cargo_build_argv(&plan.builder) {
        eprintln!("  │ Build      {}", argv.join(" "));
    } else {
        eprintln!("  │ Build      auto scan + build");
    }
    eprintln!("  │ Artifact   {}", plan.artifact_path.display());
    eprintln!("  │ Folder     {}", plan.install_path.display());
    eprintln!("  │ Launcher   {}", plan.launcher_path.display());
    if opts.clean {
        eprintln!("  │ Clean      yes (after install)");
    }
    eprintln!("  └");
}

fn print_human_result(result: &LocalInstallResult, cleaned: bool) {
    let verb = if result.replaced_existing {
        "Reinstalled"
    } else {
        "Installed"
    };
    println!(
        "{verb} {} {} (local)\n  Folder    {}\n  Launcher  {}\n  SHA-256   {}\n  Source    {}{}",
        result.title,
        result.version,
        result.install_path.display(),
        result.launcher_path.display(),
        result.sha256,
        result.source,
        if cleaned { "\n  Cleaned   yes" } else { "" }
    );
}

fn local_fail(human: bool, e: InstallError) -> i32 {
    if human {
        eprintln!("error ({:?}): {}", e.code, e.message);
    } else {
        eprintln!("{}", error_json(&e));
    }
    EXIT_FAILED
}

pub fn run_local(opts: LocalInstallOptions, format: Option<crate::OutputFormat>) -> i32 {
    let human = matches!(format, Some(crate::OutputFormat::Text))
        || format.is_none() && std::io::stdout().is_terminal() && std::io::stderr().is_terminal();
    let state_dir = default_state_dir();
    let normalized_root = opts.root.clone().map(strip_windows_verbatim);
    let plan = match resolve_plan(&opts, &state_dir) {
        Ok(p) => p,
        Err(e) => return local_fail(human, e),
    };

    if opts.dry_run {
        if human {
            print_human_preview(&plan, &opts);
        } else {
            let doc = LocalDryRunDoc {
                schema_version: SCHEMA_VERSION,
                interface: INTERFACE,
                mode: "local",
                dry_run: true,
                id: plan.id,
                title: plan.title,
                version: plan.version,
                project_dir: plan.project_dir,
                pac_path: plan.pac_path,
                builder: builder_label(&plan.builder),
                build_command: (!opts.no_build)
                    .then(|| cargo_build_argv(&plan.builder))
                    .flatten(),
                no_build: opts.no_build,
                clean: opts.clean,
                artifact_path: plan.artifact_path,
                entrypoint: plan.entrypoint,
                root: plan.root,
                install_path: plan.install_path,
                launcher_path: plan.launcher_path,
                will_replace: plan.will_replace,
            };
            println!("{}", serde_json::to_string_pretty(&doc).unwrap_or_default());
        }
        return EXIT_OK;
    }

    if !opts.yes {
        if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
            return local_fail(
                human,
                InstallError::new(
                    Code::InvalidArgument,
                    "A terminal is required to confirm; pass --yes.",
                ),
            );
        }
        print_human_preview(&plan, &opts);
        let terminal = InstallTerminal::new(human);
        match terminal.confirm("Proceed with local build and install?") {
            Ok(true) => {}
            Ok(false) => {
                return local_fail(
                    human,
                    InstallError::new(Code::Interrupted, "Operation cancelled."),
                );
            }
            Err(e) => return local_fail(human, e),
        }
    }

    if !opts.no_build {
        if let Err(e) = run_build(&plan, human) {
            return local_fail(human, e);
        }
    }

    let spec = LocalPackageSpec {
        id: plan.id.clone(),
        title: plan.title.clone(),
        version: plan.version.clone(),
        source_dir: plan.project_dir.clone(),
        binary_path: plan.artifact_path.clone(),
        entrypoint: plan.entrypoint.clone(),
        extra_files: plan.extra_files.clone(),
    };
    let register_user_path = std::env::var_os("AUTO_INSTALL_STATE_DIR").is_none();
    let result = match pacs::install_local(
        &state_dir,
        normalized_root.as_deref(),
        &spec,
        register_user_path,
    ) {
        Ok(r) => r,
        Err(e) => return local_fail(human, e),
    };

    let cleaned = if opts.clean {
        run_clean(&plan, human)
    } else {
        false
    };

    if human {
        print_human_result(&result, cleaned);
    } else {
        let doc = LocalSuccessDoc {
            schema_version: SCHEMA_VERSION,
            interface: INTERFACE,
            mode: "local",
            result,
            cleaned,
        };
        println!("{}", serde_json::to_string_pretty(&doc).unwrap_or_default());
    }
    EXIT_OK
}

#[cfg(test)]
mod tests {
    use super::*;
    use auto_man_install::contract::Ownership;
    use auto_man_install::service::InstallService;

    fn ensure_ace_host() {
        #[cfg(feature = "ace-candidate")]
        {
            let _ = auto_lang_ace_host::install();
        }
    }

    fn base_opts(dir: &Path, root: &Path) -> LocalInstallOptions {
        LocalInstallOptions {
            path: Some(dir.to_path_buf()),
            root: Some(root.to_path_buf()),
            bin: None,
            no_build: false,
            clean: false,
            dry_run: false,
            yes: true,
        }
    }

    #[test]
    fn parses_install_block_node_syntax() {
        ensure_ace_host();
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        let root = temp.path().join("auto");
        let pac = temp.path().join("pac.at");
        std::fs::write(
            &pac,
            r#"
name: "ash"
version: "0.5.1"
title: "AutoShell"
lang: "rust"

install {
    package: "ash"
    bin: "ash"
    features: ["alpha", "beta"]
}
"#,
        )
        .unwrap();
        let plan = resolve_plan(&base_opts(temp.path(), &root), &state).unwrap();
        assert_eq!(plan.id, "ash");
        assert_eq!(plan.title, "AutoShell");
        assert_eq!(plan.version, "0.5.1");
        assert_eq!(
            cargo_build_argv(&plan.builder).unwrap(),
            vec![
                "cargo",
                "build",
                "--release",
                "-p",
                "ash",
                "--bin",
                "ash",
                "--features",
                "alpha,beta",
            ]
        );
        assert_eq!(plan.install_path, root.join("apps").join("ash"));
    }

    #[test]
    fn parses_install_object_and_flat_props_syntax() {
        ensure_ace_host();
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        let root = temp.path().join("auto");

        // Object syntax
        std::fs::write(
            temp.path().join("pac.at"),
            r#"
name: "demo"
version: "1.2.3"
lang: "rust"
install: {
    id: "demo-cli"
    bin: "demo-bin"
}
"#,
        )
        .unwrap();
        let plan = resolve_plan(&base_opts(temp.path(), &root), &state).unwrap();
        assert_eq!(plan.id, "demo-cli");
        assert_eq!(
            cargo_build_argv(&plan.builder).unwrap(),
            vec!["cargo", "build", "--release", "--bin", "demo-bin"]
        );

        // Flat syntax + CLI --bin override
        std::fs::write(
            temp.path().join("pac.at"),
            r#"
name: "flat-app"
title: "Flat App"
lang: "rust"
package: "flat-pkg"
bin: "old-bin"
release_bin: "custom/old.exe"
"#,
        )
        .unwrap();
        let mut opts = base_opts(temp.path(), &root);
        opts.bin = Some("override-bin".into());
        let plan = resolve_plan(&opts, &state).unwrap();
        assert_eq!(plan.id, "flat-app");
        assert_eq!(plan.title, "Flat App");
        assert!(plan
            .artifact_path
            .ends_with(format!("override-bin{}", std::env::consts::EXE_SUFFIX)));
    }

    #[test]
    fn end_to_end_cargo_local_build_install_reinstall_and_inventory() {
        ensure_ace_host();
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        let root = temp.path().join("local-root");
        let proj = temp.path().join("tiny-cli");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(proj.join("src")).unwrap();

        std::fs::write(
            proj.join("Cargo.toml"),
            r#"[package]
name = "tiny-cli"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();
        std::fs::write(
            proj.join("src/main.rs"),
            "fn main() { println!(\"hello-local-pac\"); }\n",
        )
        .unwrap();
        std::fs::write(
            proj.join("pac.at"),
            r#"name: "tiny-cli"
title: "Tiny CLI"
lang: "rust"

install {
    bin: "tiny-cli"
}
"#,
        )
        .unwrap();

        // 1. Dry-run writes nothing.
        let mut dry = base_opts(&proj, &root);
        dry.dry_run = true;
        let dry_plan = resolve_plan(&dry, &state).unwrap();
        assert_eq!(dry_plan.version, "0.1.0");
        assert!(!root.exists());

        // 2. Full build + install.
        let plan = resolve_plan(&base_opts(&proj, &root), &state).unwrap();
        run_build(&plan, false).unwrap();
        let spec = LocalPackageSpec {
            id: plan.id.clone(),
            title: plan.title.clone(),
            version: plan.version.clone(),
            source_dir: plan.project_dir.clone(),
            binary_path: plan.artifact_path.clone(),
            entrypoint: plan.entrypoint.clone(),
            extra_files: plan.extra_files.clone(),
        };
        let first = pacs::install_local(&state, Some(&root), &spec, false).unwrap();
        assert!(!first.replaced_existing);

        let output = Command::new(&first.launcher_path).output().unwrap();
        assert!(output.status.success(), "launcher failed: {output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "hello-local-pac");

        // 3. Reinstall with bumped version via no-build path.
        let spec_v2 = LocalPackageSpec {
            version: "0.2.0".into(),
            ..spec
        };
        let second = pacs::install_local(&state, Some(&root), &spec_v2, false).unwrap();
        assert!(second.replaced_existing);

        // 4. Inventory reads it back cleanly.
        let (resolved_root, _) = pacs::resolve_local_root(&state, Some(&root)).unwrap();
        assert_eq!(resolved_root, root);
        // Save root explicitly to simulate default root persistence.
        let root_json = serde_json::json!({ "root": root });
        std::fs::write(
            state.join("pacs-install-root.json"),
            serde_json::to_vec(&root_json).unwrap(),
        )
        .unwrap();
        let svc = InstallService::with_providers(
            &state,
            state.join("catalog.json"),
            vec![Box::new(pacs::PacsProvider::default())],
        )
        .unwrap();
        let inv = svc.inventory().unwrap();
        assert_eq!(inv.entries.len(), 1);
        assert_eq!(inv.entries[0].package.package_id, "tiny-cli");
        assert_eq!(inv.entries[0].version.as_deref(), Some("0.2.0"));
        assert_eq!(inv.entries[0].ownership, Ownership::Managed);
    }
}
