//! PLAN-982（982/RUST）：**Rust 转译引擎的显式选择与观测**。
//!
//! 与 `config_engine` 同族、同纪律：选择是**具名**的、被选择的那条路径会记账，
//! 失败/未实现不静默落到另一条引擎。
//!
//! - `AUTO_ACE_RUST=1|true|ace` ⇒ A2R（`auto-lang-ace-host` 驱动，需
//!   `ace-candidate` 特性）；未设置 ⇒ 旧 `transpile_rust*`（现状不变）；
//! - `AUTO_ACE_RUST=legacy|0|vm` ⇒ 显式旧路径（对照臂）；
//! - 未知取值 ⇒ 保持默认（旧路径），**不**静默改成 A2R；
//! - 每次派发都进计数器，`observation()` 给真实数字（测试与候选见证用）。
//!
//! 记账是本模块唯一职责的一半：真正的渲染在 `crates/auto` 的 CLI 层或宿主
//! 驱动里，本模块只决定"哪条腿"并计数。

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// PLAN-1188（T-02）：受控工程根下发现的显式模块包闭包。
///
/// 路径映射合同：
/// - 相对工程根去 `.at` 后以 `.` 连接（`tools/registry.at` → `tools.registry`）；
/// - 子目录入口 `<dir>/mod.at` 映射为 `<dir>`（`tools/mod.at` → `tools`）；
/// - `<dir>.at` 与 `<dir>/mod.at` 同在具名冲突（`ace.rust/module-conflict`）；
/// - 跳过 `.git`/`.am`/`rust`/`target`/`gen`/`node_modules`/隐藏目录与根 `pac.at`；
/// - 符号链接/联接点（`ace.rust/symlink-rejected`）、越出工程根
///   （`ace.rust/path-escape`）与非法标识符段（`ace.rust/module-identity`）具名拒绝；
/// - 输出按模块 id 字典序固定，遍历序与目录重定位不改变输入闭包身份。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredPackage {
    pub root: PathBuf,
    pub entry_module: String,
    pub modules: Vec<(String, String)>,
}

fn valid_module_segment(seg: &str) -> bool {
    let mut b = seg.bytes();
    matches!(b.next(), Some(b'a'..=b'z' | b'A'..=b'Z' | b'_'))
        && b.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn is_skipped_dir_name(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "rust" | "target" | "gen" | "node_modules")
}

fn is_symlink_or_reparse(path: &Path) -> Result<bool, (String, String)> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| {
        (
            "ace.rust/io".to_string(),
            format!("failed to inspect '{}': {e}", path.display()),
        )
    })?;
    if meta.file_type().is_symlink() {
        return Ok(true);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 将相对工程根的 `.at` 路径归一化为点分模块 id（`<dir>/mod.at` → `<dir>`）。
pub fn module_id_from_relative(rel: &Path) -> Result<String, (String, String)> {
    let mut parts: Vec<String> = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(os) => parts.push(os.to_string_lossy().to_string()),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err((
                    "ace.rust/path-escape".to_string(),
                    format!("module path '{}' escapes the project root", rel.display()),
                ));
            }
        }
    }
    let Some(last) = parts.last_mut() else {
        return Err((
            "ace.rust/module-identity".to_string(),
            "empty module path".to_string(),
        ));
    };
    let Some(stem) = last.strip_suffix(".at") else {
        return Err((
            "ace.rust/module-identity".to_string(),
            format!("expected an `.at` source file, found '{}'", rel.display()),
        ));
    };
    *last = stem.to_string();
    if parts.len() >= 2 && parts.last().map(|s| s.as_str()) == Some("mod") {
        parts.pop();
    }
    if parts.is_empty() || parts.iter().any(|seg| !valid_module_segment(seg)) {
        return Err((
            "ace.rust/module-identity".to_string(),
            format!(
                "invalid module identifier derived from '{}' (segments must be ASCII identifiers)",
                rel.display()
            ),
        ));
    }
    Ok(parts.join("."))
}

fn is_root_pac_manifest(rel: &Path) -> bool {
    let normals: Vec<_> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s),
            _ => None,
        })
        .collect();
    normals.len() == 1 && normals[0] == "pac.at"
}

fn check_contained_canonical(root: &Path, path: &Path) -> Result<PathBuf, (String, String)> {
    if is_symlink_or_reparse(path)? {
        return Err((
            "ace.rust/symlink-rejected".to_string(),
            format!(
                "refusing symlink or junction inside project root: '{}'",
                path.display()
            ),
        ));
    }
    let canon = std::fs::canonicalize(path).map_err(|e| {
        (
            "ace.rust/io".to_string(),
            format!("failed to resolve '{}': {e}", path.display()),
        )
    })?;
    if !canon.starts_with(root) {
        return Err((
            "ace.rust/path-escape".to_string(),
            format!(
                "source '{}' escapes project root '{}'",
                path.display(),
                root.display()
            ),
        ));
    }
    Ok(canon)
}


/// Find only modules named by the script's checked import syntax. Unrelated
/// files are never read or passed to the compiler.
pub fn discover_script_modules(
    entry: &Path,
    source: String,
    imports: impl Fn(&str, &str) -> Option<Vec<String>>,
) -> Result<Option<DiscoveredPackage>, (String, String)> {
    let Some(mut pending) = imports(&source, "main") else {
        return Ok(None);
    };
    let parent = entry.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let root = parent.canonicalize().map_err(|e| script_path_error(parent, e))?;
    let entry_file = check_contained_canonical(&root, entry)?;
    let entry_module = module_id_from_relative(entry_file.strip_prefix(&root).expect("contained entry"))?;
    if entry_module != "main" {
        pending = imports(&source, &entry_module).unwrap_or_default();
    }
    let mut modules = BTreeMap::from([(entry_module.clone(), source)]);
    let mut seen = std::collections::BTreeSet::new();
    while let Some(id) = pending.pop() {
        if id.is_empty() || modules.contains_key(&id) || !seen.insert(id.clone()) {
            continue;
        }
        if !id.split('.').all(valid_module_segment) || id == "pac" {
            continue; // binder reports a missing module at the import
        }
        let stem = id.split('.').fold(root.clone(), |path, segment| path.join(segment));
        let mut found: Option<PathBuf> = None;
        for candidate in [stem.with_extension("at"), stem.join("mod.at")] {
            match std::fs::symlink_metadata(&candidate) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(script_path_error(&candidate, error)),
                Ok(meta) if meta.is_dir() => continue,
                Ok(_) => {}
            }
            let canonical = check_contained_canonical(&root, &candidate)?;
            if let Some(previous) = found {
                return Err((
                    "ace.project/module-identity".into(),
                    format!("module `{id}` has both '{}' and '{}'", previous.display(), canonical.display()),
                ));
            }
            found = Some(canonical);
        }
        if let Some(file) = found {
            let text = std::fs::read_to_string(&file).map_err(|e| script_path_error(&file, e))?;
            pending.extend(imports(&text, &id).unwrap_or_default());
            modules.insert(id, text);
        }
    }
    Ok(Some(DiscoveredPackage { root, entry_module, modules: modules.into_iter().collect() }))
}

fn script_path_error(path: &Path, error: std::io::Error) -> (String, String) {
    ("ace.project/io".into(), format!("{}: {error}", path.display()))
}

/// 从公开入口文件递归发现受控工程根内的全部 `.at` 模块。
pub fn discover_project_modules(entry_file: &Path) -> Result<DiscoveredPackage, (String, String)> {
    let entry_dir = entry_file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let root = std::fs::canonicalize(entry_dir).map_err(|e| {
        (
            "ace.rust/io".to_string(),
            format!(
                "failed to resolve project root '{}': {e}",
                entry_dir.display()
            ),
        )
    })?;
    let entry_canon = check_contained_canonical(&root, entry_file)?;
    let entry_rel = entry_canon.strip_prefix(&root).map_err(|_| {
        (
            "ace.rust/path-escape".to_string(),
            format!(
                "entry '{}' escapes project root '{}'",
                entry_file.display(),
                root.display()
            ),
        )
    })?;
    if is_root_pac_manifest(entry_rel) {
        return Err((
            "ace.rust/module-identity".to_string(),
            "pac.at is a project manifest, not an Auto source module entry".to_string(),
        ));
    }
    let entry_module = module_id_from_relative(entry_rel)?;

    let mut seen: BTreeMap<String, (PathBuf, String)> = BTreeMap::new();
    fn walk(
        root: &Path,
        dir: &Path,
        seen: &mut BTreeMap<String, (PathBuf, String)>,
    ) -> Result<(), (String, String)> {
        let entries = std::fs::read_dir(dir).map_err(|e| {
            (
                "ace.rust/io".to_string(),
                format!("failed to read dir '{}': {e}", dir.display()),
            )
        })?;
        let mut children: Vec<PathBuf> = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| {
                (
                    "ace.rust/io".to_string(),
                    format!("failed to enumerate '{}': {e}", dir.display()),
                )
            })?;
            children.push(entry.path());
        }
        children.sort();
        for path in children {
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let symlink = is_symlink_or_reparse(&path)?;
            let is_dir_meta = std::fs::symlink_metadata(&path)
                .map(|m| m.is_dir())
                .unwrap_or(false);
            let is_at = path.extension().map(|e| e == "at").unwrap_or(false);
            if symlink {
                if is_skipped_dir_name(&name) && !is_at {
                    continue;
                }
                if is_dir_meta || is_at || path.is_dir() {
                    return Err((
                        "ace.rust/symlink-rejected".to_string(),
                        format!(
                            "refusing symlink or junction inside project root: '{}'",
                            path.display()
                        ),
                    ));
                }
                continue;
            }
            if is_dir_meta {
                if is_skipped_dir_name(&name) {
                    continue;
                }
                let canon_dir = check_contained_canonical(root, &path)?;
                walk(root, &canon_dir, seen)?;
                continue;
            }
            if !is_at {
                continue;
            }
            let canon = check_contained_canonical(root, &path)?;
            let rel = canon.strip_prefix(root).map_err(|_| {
                (
                    "ace.rust/path-escape".to_string(),
                    format!(
                        "source '{}' escapes project root '{}'",
                        path.display(),
                        root.display()
                    ),
                )
            })?;
            if is_root_pac_manifest(rel) {
                continue;
            }
            let id = module_id_from_relative(rel)?;
            if let Some((prev, _)) = seen.get(&id) {
                return Err((
                    "ace.rust/module-conflict".to_string(),
                    format!(
                        "duplicate module identity `{id}` mapped from both '{}' and '{}'",
                        prev.display(),
                        rel.display()
                    ),
                ));
            }
            let text = std::fs::read_to_string(&canon).map_err(|e| {
                (
                    "ace.rust/io".to_string(),
                    format!("failed to read '{}': {e}", canon.display()),
                )
            })?;
            seen.insert(id, (rel.to_path_buf(), text));
        }
        Ok(())
    }

    walk(&root, &root, &mut seen)?;
    if !seen.contains_key(&entry_module) {
        return Err((
            "ace.rust/module-missing".to_string(),
            format!(
                "entry module `{entry_module}` was not discovered under '{}'",
                root.display()
            ),
        ));
    }
    let modules = seen.into_iter().map(|(id, (_, text))| (id, text)).collect();
    Ok(DiscoveredPackage {
        root,
        entry_module,
        modules,
    })
}

/// 按显式工程根将 `Target.autos` 归一化为层级模块闭包（与 `discover_project_modules` 同合同）。
pub fn collect_target_modules<P: AsRef<Path>>(
    root_dir: &Path,
    auto_paths: &[P],
    preferred_entry: Option<&Path>,
) -> Result<DiscoveredPackage, (String, String)> {
    let root = std::fs::canonicalize(root_dir).map_err(|e| {
        (
            "ace.rust/io".to_string(),
            format!(
                "failed to resolve target root '{}': {e}",
                root_dir.display()
            ),
        )
    })?;
    let mut seen: BTreeMap<String, (PathBuf, String)> = BTreeMap::new();
    for raw in auto_paths {
        let path = raw.as_ref();
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        };
        let canon = check_contained_canonical(&root, &resolved)?;
        let rel = canon.strip_prefix(&root).map_err(|_| {
            (
                "ace.rust/path-escape".to_string(),
                format!(
                    "source '{}' escapes target root '{}'",
                    path.display(),
                    root.display()
                ),
            )
        })?;
        if is_root_pac_manifest(rel) {
            continue;
        }
        let id = module_id_from_relative(rel)?;
        if let Some((prev, _)) = seen.get(&id) {
            if prev == rel {
                // `Target.autos`（`pac.at` `recurse: true`）可能多次列举同一规范路径：
                // 同物理文件幂等去重；不同文件映射到同 id（如 `tools.at` 与 `tools/mod.at`）
                // 仍按 `ace.rust/module-conflict` 具名拒绝。
                continue;
            }
            return Err((
                "ace.rust/module-conflict".to_string(),
                format!(
                    "duplicate module identity `{id}` mapped from both '{}' and '{}'",
                    prev.display(),
                    rel.display()
                ),
            ));
        }
        let text = std::fs::read_to_string(&canon).map_err(|e| {
            (
                "ace.rust/io".to_string(),
                format!("failed to read '{}': {e}", canon.display()),
            )
        })?;
        seen.insert(id, (rel.to_path_buf(), text));
    }
    if seen.is_empty() {
        return Err((
            "ace.rust/module-missing".to_string(),
            "no Auto source modules remain after target discovery".to_string(),
        ));
    }
    let entry_module = if let Some(pref) = preferred_entry {
        let resolved = if pref.is_absolute() {
            pref.to_path_buf()
        } else {
            root.join(pref)
        };
        let canon = check_contained_canonical(&root, &resolved)?;
        let rel = canon.strip_prefix(&root).map_err(|_| {
            (
                "ace.rust/path-escape".to_string(),
                format!(
                    "entry '{}' escapes target root '{}'",
                    pref.display(),
                    root.display()
                ),
            )
        })?;
        module_id_from_relative(rel)?
    } else if seen.contains_key("main") {
        "main".to_string()
    } else {
        seen.keys().next().cloned().unwrap_or_default()
    };
    if !seen.contains_key(&entry_module) {
        return Err((
            "ace.rust/module-missing".to_string(),
            format!("entry module `{entry_module}` is absent from target modules"),
        ));
    }
    let modules = seen.into_iter().map(|(id, (_, text))| (id, text)).collect();
    Ok(DiscoveredPackage {
        root,
        entry_module,
        modules,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredMultiPackage {
    pub root: PathBuf,
    pub entry_package: String,
    pub entry_module: String,
    pub modules: Vec<(String, String, String)>,
}

fn valid_package_dep_name(name: &str) -> bool {
    valid_module_segment(name) && name != "app" && name != "std"
}

fn strip_line_comments_preserving_strings(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let mut chars = line.chars().peekable();
        let mut in_quote: Option<char> = None;
        let mut esc = false;
        while let Some(c) = chars.next() {
            if let Some(q) = in_quote {
                out.push(c);
                if esc {
                    esc = false;
                } else if c == '\\' {
                    esc = true;
                } else if c == q {
                    in_quote = None;
                }
            } else if c == '"' || c == '\'' {
                in_quote = Some(c);
                out.push(c);
            } else if c == '/' && chars.peek() == Some(&'/') {
                break;
            } else {
                out.push(c);
            }
        }
        out.push('\n');
    }
    out
}

fn extract_dep_path_from_block(block: &str) -> Option<String> {
    let mut idx = 0;
    while let Some(rel_pos) = block[idx..].find("path") {
        let pos = idx + rel_pos;
        let before = block[..pos].chars().last();
        if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
            idx = pos + 4;
            continue;
        }
        let rest = block[pos + 4..].trim_start();
        let Some(after_sep) = rest.strip_prefix(':').or_else(|| rest.strip_prefix('=')) else {
            idx = pos + 4;
            continue;
        };
        let after_ws = after_sep.trim_start();
        let mut chars = after_ws.chars();
        let quote = match chars.next() {
            Some(q @ ('"' | '\'')) => q,
            _ => return None,
        };
        let mut val = String::new();
        let mut esc = false;
        for ch in chars {
            if esc {
                val.push(ch);
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == quote {
                return Some(val);
            } else if ch == '\n' || ch == '\r' {
                return None;
            } else {
                val.push(ch);
            }
        }
        return None;
    }
    None
}

/// Parse `dep "<name>" { path: "<rel>" }` / `dep <name> { path: "<rel>" }` from `pac.at`.
pub fn parse_pac_local_deps(pac_path: &Path) -> Result<Vec<(String, String)>, (String, String)> {
    if !pac_path.exists() {
        return Ok(Vec::new());
    }
    if is_symlink_or_reparse(pac_path)? {
        return Err((
            "ace.rust/symlink-rejected".to_string(),
            format!(
                "refusing symlink or junction manifest '{}'",
                pac_path.display()
            ),
        ));
    }
    let raw = std::fs::read_to_string(pac_path).map_err(|e| {
        (
            "ace.rust/io".to_string(),
            format!("failed to read '{}': {e}", pac_path.display()),
        )
    })?;
    let content = strip_line_comments_preserving_strings(&raw);
    let mut deps: Vec<(String, String)> = Vec::new();
    let mut seen_names: BTreeMap<String, String> = BTreeMap::new();
    let bytes = content.as_bytes();
    let mut i = 0;
    let mut in_quote: Option<u8> = None;
    let mut esc = false;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            i += 1;
            continue;
        }
        if content[i..].starts_with("dep") {
            let prev_ok = i == 0
                || !matches!(bytes[i - 1], b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_');
            let next_ok = bytes
                .get(i + 3)
                .is_some_and(|c| c.is_ascii_whitespace() || *c == b'"' || *c == b'\'');
            if prev_ok && next_ok {
                let mut j = i + 3;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                let dep_name = if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let q = bytes[j];
                    j += 1;
                    let start = j;
                    while j < bytes.len() && bytes[j] != q && bytes[j] != b'\n' {
                        j += 1;
                    }
                    if j >= bytes.len() || bytes[j] != q {
                        return Err((
                            "ace.rust/dep-syntax".to_string(),
                            format!("unterminated dep name in '{}'", pac_path.display()),
                        ));
                    }
                    let name = content[start..j].to_string();
                    j += 1;
                    name
                } else {
                    let start = j;
                    while j < bytes.len()
                        && matches!(bytes[j], b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'-')
                    {
                        j += 1;
                    }
                    content[start..j].to_string()
                };
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'{' {
                    if !valid_package_dep_name(&dep_name) {
                        return Err((
                            "ace.rust/module-identity".to_string(),
                            format!(
                                "invalid dependency package name `{dep_name}` in '{}'",
                                pac_path.display()
                            ),
                        ));
                    }
                    if let Some(msg) = auto_host_runtime::pac_dep_version_violation(&content, &dep_name) {
                        return Err(("ace.rust/dep-version".to_string(), msg));
                    }
                    let mut depth = 0usize;
                    let block_start = j + 1;
                    let mut k = j;
                    let mut bq: Option<u8> = None;
                    let mut besc = false;
                    let mut block_end = None;
                    while k < bytes.len() {
                        let ch = bytes[k];
                        if let Some(q) = bq {
                            if besc {
                                besc = false;
                            } else if ch == b'\\' {
                                besc = true;
                            } else if ch == q {
                                bq = None;
                            }
                        } else if ch == b'"' || ch == b'\'' {
                            bq = Some(ch);
                        } else if ch == b'{' {
                            depth += 1;
                        } else if ch == b'}' {
                            depth -= 1;
                            if depth == 0 {
                                block_end = Some(k);
                                break;
                            }
                        }
                        k += 1;
                    }
                    let Some(bend) = block_end else {
                        return Err((
                            "ace.rust/dep-syntax".to_string(),
                            format!("unclosed dep `{dep_name}` block in '{}'", pac_path.display()),
                        ));
                    };
                    let block = &content[block_start..bend];
                    let Some(dep_path) = extract_dep_path_from_block(block) else {
                        return Err((
                            "ace.rust/dep-path".to_string(),
                            format!(
                                "dep `{dep_name}` in '{}' must declare `path`",
                                pac_path.display()
                            ),
                        ));
                    };
                    if dep_path.is_empty() {
                        return Err((
                            "ace.rust/dep-path".to_string(),
                            format!(
                                "dep `{dep_name}` in '{}' has an empty `path`",
                                pac_path.display()
                            ),
                        ));
                    }
                    if let Some(prev_path) = seen_names.get(&dep_name) {
                        if prev_path != &dep_path {
                            return Err((
                                "ace.rust/dep-conflict".to_string(),
                                format!(
                                    "duplicate dep `{dep_name}` with differing paths in '{}'",
                                    pac_path.display()
                                ),
                            ));
                        }
                    } else {
                        seen_names.insert(dep_name.clone(), dep_path.clone());
                        deps.push((dep_name, dep_path));
                    }
                    i = bend + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    Ok(deps)
}

fn resolve_package_pac_at(entry_root: &Path) -> Option<(PathBuf, PathBuf)> {
    let direct = entry_root.join("pac.at");
    if direct.exists() {
        return Some((entry_root.to_path_buf(), direct));
    }
    if entry_root.file_name().and_then(|s| s.to_str()) == Some("src") {
        if let Some(parent) = entry_root.parent() {
            let parent_pac = parent.join("pac.at");
            if parent_pac.exists() {
                return Some((parent.to_path_buf(), parent_pac));
            }
        }
    }
    None
}

fn walk_dir_auto_modules(root: &Path) -> Result<Vec<(String, String)>, (String, String)> {
    let mut seen: BTreeMap<String, (PathBuf, String)> = BTreeMap::new();
    fn walk_rec(
        root: &Path,
        dir: &Path,
        seen: &mut BTreeMap<String, (PathBuf, String)>,
    ) -> Result<(), (String, String)> {
        let entries = std::fs::read_dir(dir).map_err(|e| {
            (
                "ace.rust/io".to_string(),
                format!("failed to read dir '{}': {e}", dir.display()),
            )
        })?;
        let mut children: Vec<PathBuf> = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| {
                (
                    "ace.rust/io".to_string(),
                    format!("failed to enumerate '{}': {e}", dir.display()),
                )
            })?;
            children.push(entry.path());
        }
        children.sort();
        for path in children {
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let symlink = is_symlink_or_reparse(&path)?;
            let is_dir_meta = std::fs::symlink_metadata(&path)
                .map(|m| m.is_dir())
                .unwrap_or(false);
            let is_at = path.extension().map(|e| e == "at").unwrap_or(false);
            if symlink {
                if is_skipped_dir_name(&name) && !is_at {
                    continue;
                }
                if is_dir_meta || is_at || path.is_dir() {
                    return Err((
                        "ace.rust/symlink-rejected".to_string(),
                        format!(
                            "refusing symlink or junction inside project root: '{}'",
                            path.display()
                        ),
                    ));
                }
                continue;
            }
            if is_dir_meta {
                if is_skipped_dir_name(&name) {
                    continue;
                }
                let canon_dir = check_contained_canonical(root, &path)?;
                walk_rec(root, &canon_dir, seen)?;
                continue;
            }
            if !is_at {
                continue;
            }
            let canon = check_contained_canonical(root, &path)?;
            let rel = canon.strip_prefix(root).map_err(|_| {
                (
                    "ace.rust/path-escape".to_string(),
                    format!(
                        "source '{}' escapes project root '{}'",
                        path.display(),
                        root.display()
                    ),
                )
            })?;
            if is_root_pac_manifest(rel) {
                continue;
            }
            let id = module_id_from_relative(rel)?;
            if let Some((prev, _)) = seen.get(&id) {
                return Err((
                    "ace.rust/module-conflict".to_string(),
                    format!(
                        "duplicate module identity `{id}` mapped from both '{}' and '{}'",
                        prev.display(),
                        rel.display()
                    ),
                ));
            }
            let text = std::fs::read_to_string(&canon).map_err(|e| {
                (
                    "ace.rust/io".to_string(),
                    format!("failed to read '{}': {e}", canon.display()),
                )
            })?;
            seen.insert(id, (rel.to_path_buf(), text));
        }
        Ok(())
    }

    walk_rec(root, root, &mut seen)?;
    Ok(seen.into_iter().map(|(id, (_, text))| (id, text)).collect())
}

fn discover_local_dep_modules(
    app_root: &Path,
) -> Result<Vec<(String, String, String)>, (String, String)> {
    let Some((pac_base_dir, pac_path)) = resolve_package_pac_at(app_root) else {
        return Ok(Vec::new());
    };
    let mut queue = std::collections::VecDeque::new();
    queue.push_back((pac_base_dir, pac_path));
    let mut resolved_deps: BTreeMap<String, PathBuf> = BTreeMap::new();

    while let Some((base_dir, cur_pac)) = queue.pop_front() {
        let deps = parse_pac_local_deps(&cur_pac)?;
        for (dep_name, rel_path) in deps {
            let candidate = base_dir.join(&rel_path);
            if !candidate.exists() {
                return Err((
                    "ace.rust/dep-missing".to_string(),
                    format!(
                        "dependency `{dep_name}` path '{}' (resolved '{}') does not exist",
                        rel_path,
                        candidate.display()
                    ),
                ));
            }
            if is_symlink_or_reparse(&candidate)? {
                return Err((
                    "ace.rust/symlink-rejected".to_string(),
                    format!(
                        "refusing symlink or junction dependency `{dep_name}` at '{}'",
                        candidate.display()
                    ),
                ));
            }
            let canon_dep = std::fs::canonicalize(&candidate).map_err(|e| {
                (
                    "ace.rust/io".to_string(),
                    format!(
                        "failed to resolve dependency `{dep_name}` at '{}': {e}",
                        candidate.display()
                    ),
                )
            })?;
            if let Some(prev) = resolved_deps.get(&dep_name) {
                if prev != &canon_dep {
                    return Err((
                        "ace.rust/dep-conflict".to_string(),
                        format!(
                            "conflicting paths for dependency `{dep_name}`: '{}' vs '{}'",
                            prev.display(),
                            canon_dep.display()
                        ),
                    ));
                }
                continue;
            }
            resolved_deps.insert(dep_name.clone(), canon_dep.clone());
            let dep_pac = canon_dep.join("pac.at");
            if dep_pac.exists() {
                if is_symlink_or_reparse(&dep_pac)? {
                    return Err((
                        "ace.rust/symlink-rejected".to_string(),
                        format!(
                            "refusing symlink or junction manifest '{}'",
                            dep_pac.display()
                        ),
                    ));
                }
                queue.push_back((canon_dep, dep_pac));
            }
        }
    }

    let mut out = Vec::new();
    for (dep_name, canon_dep) in resolved_deps {
        let src_dir = canon_dep.join("src");
        let walk_root = if src_dir.exists() {
            if is_symlink_or_reparse(&src_dir)? {
                return Err((
                    "ace.rust/symlink-rejected".to_string(),
                    format!(
                        "refusing symlink or junction src directory '{}'",
                        src_dir.display()
                    ),
                ));
            }
            if !src_dir.is_dir() {
                return Err((
                    "ace.rust/dep-missing".to_string(),
                    format!(
                        "dependency `{dep_name}` src '{}' is not a directory",
                        src_dir.display()
                    ),
                ));
            }
            std::fs::canonicalize(&src_dir).map_err(|e| {
                (
                    "ace.rust/io".to_string(),
                    format!("failed to resolve '{}': {e}", src_dir.display()),
                )
            })?
        } else {
            canon_dep.clone()
        };
        let mods = walk_dir_auto_modules(&walk_root)?;
        if mods.is_empty() {
            return Err((
                "ace.rust/module-missing".to_string(),
                format!(
                    "dependency `{dep_name}` at '{}' contains no `.at` modules",
                    walk_root.display()
                ),
            ));
        }
        for (mod_id, text) in mods {
            out.push((dep_name.clone(), mod_id, text));
        }
    }
    Ok(out)
}

/// Discover an Auto project and any transitive local `dep` packages declared in `pac.at`.
pub fn discover_project_with_deps(
    entry_file: &Path,
) -> Result<DiscoveredMultiPackage, (String, String)> {
    let base = discover_project_modules(entry_file)?;
    let dep_modules = discover_local_dep_modules(&base.root)?;
    let mut modules: Vec<(String, String, String)> = base
        .modules
        .into_iter()
        .map(|(id, text)| ("app".to_string(), id, text))
        .collect();
    modules.extend(dep_modules);
    Ok(DiscoveredMultiPackage {
        root: base.root,
        entry_package: "app".to_string(),
        entry_module: base.entry_module,
        modules,
    })
}

/// Collect target modules plus any transitive local `dep` packages declared in `pac.at`.
pub fn collect_target_modules_with_deps<P: AsRef<Path>>(
    root_dir: &Path,
    auto_paths: &[P],
    preferred_entry: Option<&Path>,
) -> Result<DiscoveredMultiPackage, (String, String)> {
    let base = collect_target_modules(root_dir, auto_paths, preferred_entry)?;
    let dep_modules = discover_local_dep_modules(&base.root)?;
    let mut modules: Vec<(String, String, String)> = base
        .modules
        .into_iter()
        .map(|(id, text)| ("app".to_string(), id, text))
        .collect();
    modules.extend(dep_modules);
    Ok(DiscoveredMultiPackage {
        root: base.root,
        entry_package: "app".to_string(),
        entry_module: base.entry_module,
        modules,
    })
}

/// 原子发布生成的 Rust 源树：先在同级临时目录落盘校验，再替换目标目录；
/// 任何校验或写盘失败都保留前一版文件集，不留半成品。
pub fn write_project_files_atomic(
    out_dir: &Path,
    files: &[(String, String)],
) -> Result<Vec<String>, (String, String)> {
    for (name, _) in files {
        let p = Path::new(name);
        if name.is_empty()
            || p.is_absolute()
            || p.components()
                .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err((
                "ace.rust/emit-path".to_string(),
                format!("unsafe generated output path '{name}'"),
            ));
        }
    }
    let parent = out_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| {
        (
            "ace.rust/io".to_string(),
            format!("failed to create output parent '{}': {e}", parent.display()),
        )
    })?;
    let stamp = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let stage = parent.join(format!(".a2r-stage-{stamp}"));
    let backup = parent.join(format!(".a2r-prev-{stamp}"));
    std::fs::create_dir_all(&stage).map_err(|e| {
        (
            "ace.rust/io".to_string(),
            format!("failed to create staging dir '{}': {e}", stage.display()),
        )
    })?;
    let mut written = Vec::with_capacity(files.len());
    for (name, text) in files {
        let target = stage.join(name);
        if let Some(p) = target.parent() {
            if let Err(e) = std::fs::create_dir_all(p) {
                let _ = std::fs::remove_dir_all(&stage);
                return Err((
                    "ace.rust/io".to_string(),
                    format!("failed to create dir '{}': {e}", p.display()),
                ));
            }
        }
        if let Err(e) = std::fs::write(&target, text) {
            let _ = std::fs::remove_dir_all(&stage);
            return Err((
                "ace.rust/io".to_string(),
                format!("failed to write '{}': {e}", target.display()),
            ));
        }
        written.push(format!(
            "{}/{name}",
            out_dir.to_string_lossy().replace('\\', "/")
        ));
    }
    let had_prev = out_dir.exists();
    if had_prev {
        if let Err(e) = std::fs::rename(out_dir, &backup) {
            let _ = std::fs::remove_dir_all(&stage);
            return Err((
                "ace.rust/io".to_string(),
                format!("failed to stage backup of '{}': {e}", out_dir.display()),
            ));
        }
    }
    if let Err(e) = std::fs::rename(&stage, out_dir) {
        if had_prev {
            let _ = std::fs::rename(&backup, out_dir);
        }
        let _ = std::fs::remove_dir_all(&stage);
        return Err((
            "ace.rust/io".to_string(),
            format!("failed to publish '{}': {e}", out_dir.display()),
        ));
    }
    if had_prev {
        let _ = std::fs::remove_dir_all(&backup);
    }
    Ok(written)
}

/// 本次进程选择的 Rust 转译引擎。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RustEngineChoice {
    /// 新 A2R（`ace-a2x-rust`，经 `auto-lang-ace-host` 驱动；默认）。
    AceA2r,
    /// 已退役（仅作枚举兼容性占位；显式请求会具名拒绝）。
    #[allow(dead_code)]
    Legacy,
}

static ACE_A2R_DISPATCHES: AtomicU64 = AtomicU64::new(0);
static LEGACY_DISPATCHES: AtomicU64 = AtomicU64::new(0);

/// 环境变量名（显式选择/对照）。
pub const RUST_ENGINE_ENV: &str = "AUTO_ACE_RUST";

/// 校验后的 Rust 转译引擎选择（显式 `legacy`/`vm` 或未知取值均具名拒绝，无静默回退）。
pub fn validate_choice() -> Result<RustEngineChoice, String> {
    if let Ok(v) = std::env::var(RUST_ENGINE_ENV) {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return match trimmed {
                "1" | "true" | "yes" | "ace" | "a2r" | "ace-a2r" => Ok(RustEngineChoice::AceA2r),
                "legacy" | "0" | "false" | "vm" => Err(format!(
                    "ace.rust/legacy-retired: {RUST_ENGINE_ENV}={trimmed} is retired on Windows; use `ace` or `a2r`"
                )),
                other => Err(format!(
                    "ace.rust/unknown-engine: unknown {RUST_ENGINE_ENV} `{other}` (expected `ace`, `a2r`, or `ace-a2r`)"
                )),
            };
        }
    }
    if let Ok(v) = std::env::var("AUTO_RUST_ENGINE") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return match trimmed {
                "1" | "true" | "yes" | "ace" | "a2r" | "ace-a2r" => Ok(RustEngineChoice::AceA2r),
                "legacy" | "0" | "false" | "vm" => Err(format!(
                    "ace.rust/legacy-retired: AUTO_RUST_ENGINE={trimmed} is retired on Windows; use `ace` or `a2r`"
                )),
                other => Err(format!(
                    "ace.rust/unknown-engine: unknown AUTO_RUST_ENGINE `{other}` (expected `ace`, `a2r`, or `ace-a2r`)"
                )),
            };
        }
    }
    if renderer_installed() {
        Ok(RustEngineChoice::AceA2r)
    } else {
        Err("ace.rust/renderer-unavailable: no ACE A2R renderer is installed in this build".into())
    }
}

/// 当前选择（默认 `AceA2r`）。
pub fn choice() -> RustEngineChoice {
    match std::env::var(RUST_ENGINE_ENV).as_deref() {
        Ok("legacy") | Ok("0") | Ok("false") | Ok("vm") => RustEngineChoice::AceA2r,
        _ => RustEngineChoice::AceA2r,
    }
}

/// A2R 是否被显式选中。
pub fn ace_a2r_selected() -> bool {
    choice() == RustEngineChoice::AceA2r
}

/// 记录一次 A2R 派发（由 CLI 在真正调用宿主驱动前记账）。
pub fn note_ace_a2r_dispatch() {
    ACE_A2R_DISPATCHES.fetch_add(1, Ordering::Relaxed);
}

/// 记录一次旧路径派发（默认路径也必须可观测——否则"零 legacy"无从谈起）。
pub fn note_legacy_dispatch() {
    LEGACY_DISPATCHES.fetch_add(1, Ordering::Relaxed);
}

/// A2R 文件渲染器（由 `auto` crate 在启动时注入宿主驱动）。
///
/// 参数：`(source, module, entry)`；返回 `(文件名, 文本)` 列表或 `(code, message)`。
/// 运行时 crate 不能依赖 `auto-lang-ace-host`（分层），因此用**注册**而不是直接调用。
pub type RustRenderer = fn(&str, &str, &str) -> Result<Vec<(String, String)>, (String, String)>;

static RENDERER: std::sync::Mutex<Option<RustRenderer>> = std::sync::Mutex::new(None);

/// 安装渲染器（幂等；返回是否首次安装）。
pub fn install_renderer(renderer: RustRenderer) -> bool {
    let mut slot = RENDERER.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_some() {
        return false;
    }
    *slot = Some(renderer);
    true
}

/// 是否已安装渲染器（默认构建没有 ⇒ 项目面保持旧路径/具名拒绝）。
pub fn renderer_installed() -> bool {
    RENDERER.lock().map(|slot| slot.is_some()).unwrap_or(false)
}

/// 通过安装的渲染器渲染一个单模块工程（未安装 ⇒ 具名错误，不静默）。
pub fn render_files(
    source: &str,
    module: &str,
    entry: &str,
) -> Result<Vec<(String, String)>, (String, String)> {
    let renderer = *RENDERER
        .lock()
        .map_err(|_| {
            (
                "ace.rust/renderer-poisoned".to_string(),
                "the A2R renderer registry is poisoned".to_string(),
            )
        })?
        .as_ref()
        .ok_or_else(|| {
            (
                "ace.rust/renderer-unavailable".to_string(),
                "no A2R renderer is installed in this build".to_string(),
            )
        })?;
    renderer(source, module, entry)
}
/// PLAN-982（982/RUST · round 200）：**包级** A2R 渲染器——参数
/// `(modules, entry)`（工程全部 `.at` 的 `(模块名, 源码)` ＋入口模块名）；
/// 返回 `(文件名, 文本)` 列表或 `(code, message)`。与单模块渲染器同一分层
/// 理由（运行时 crate 不能依赖 `auto-lang-ace-host`，注册注入）。
pub type PackageRustRenderer =
    fn(&[(String, String)], &str) -> Result<Vec<(String, String)>, (String, String)>;

static PACKAGE_RENDERER: std::sync::Mutex<Option<PackageRustRenderer>> =
    std::sync::Mutex::new(None);

/// 安装包级渲染器（幂等；返回是否首次安装）。
pub fn install_package_renderer(renderer: PackageRustRenderer) -> bool {
    let mut slot = PACKAGE_RENDERER.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_some() {
        return false;
    }
    *slot = Some(renderer);
    true
}

/// 通过安装的包级渲染器渲染整个多模块工程（未安装 ⇒ 具名错误，不静默）。
pub fn render_package_files(
    modules: &[(String, String)],
    entry: &str,
) -> Result<Vec<(String, String)>, (String, String)> {
    let renderer = *PACKAGE_RENDERER
        .lock()
        .map_err(|_| {
            (
                "ace.rust/renderer-poisoned".to_string(),
                "the A2R package renderer registry is poisoned".to_string(),
            )
        })?
        .as_ref()
        .ok_or_else(|| {
            (
                "ace.rust/renderer-unavailable".to_string(),
                "no A2R package renderer is installed in this build".to_string(),
            )
        })?;
    renderer(modules, entry)
}

/// Multi-package A2R renderer `(modules: [(pkg, id, src)], entry_pkg, entry_mod)`.
pub type MultiPackageRustRenderer =
    fn(&[(String, String, String)], &str, &str) -> Result<Vec<(String, String)>, (String, String)>;

static MULTI_PACKAGE_RENDERER: std::sync::Mutex<Option<MultiPackageRustRenderer>> =
    std::sync::Mutex::new(None);

/// Install the multi-package A2R renderer (idempotent; returns whether newly installed).
pub fn install_multi_package_renderer(renderer: MultiPackageRustRenderer) -> bool {
    let mut slot = MULTI_PACKAGE_RENDERER.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_some() {
        return false;
    }
    *slot = Some(renderer);
    true
}

/// Render a multi-package Auto project through the registered A2R renderer.
pub fn render_multi_package_files(
    modules: &[(String, String, String)],
    entry_package: &str,
    entry_module: &str,
) -> Result<Vec<(String, String)>, (String, String)> {
    let renderer = *MULTI_PACKAGE_RENDERER
        .lock()
        .map_err(|_| {
            (
                "ace.rust/renderer-poisoned".to_string(),
                "the A2R multi-package renderer registry is poisoned".to_string(),
            )
        })?
        .as_ref()
        .ok_or_else(|| {
            (
                "ace.rust/renderer-unavailable".to_string(),
                "no A2R multi-package renderer is installed in this build".to_string(),
            )
        })?;
    renderer(modules, entry_package, entry_module)
}

/// 回执文件名（测试钩子）：写 `{engine, a2r_dispatches, legacy_dispatches}`。
pub const RUST_PROOF_ENV: &str = "AUTO_ACE_RUST_PROOF";

/// 若 `AUTO_ACE_RUST_PROOF` 指定了路径，写一份**真实计数**回执（原子替换）。
///
/// 这是"旧 RustTrans 零 dispatch"的**对外**见证面：进程内计数在真 CLI 测试里
/// 跨不过进程边界，回执把数字落盘，测试读它而不是相信叙述。
pub fn write_proof_if_requested() {
    let Some(path) = std::env::var_os(RUST_PROOF_ENV) else {
        return;
    };
    let (ace, legacy, engine) = observation();
    let payload = serde_json::json!({
        "schema": "auto.plan982.rust.proof/1",
        "engine": engine,
        "a2r_dispatches": ace,
        "legacy_dispatches": legacy,
    });
    if let Some(parent) = std::path::Path::new(&path).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let tmp = format!("{}.tmp", path.to_string_lossy());
    if std::fs::write(&tmp, payload.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}
/// 引擎名（回执/诊断用）。
pub fn engine_name() -> &'static str {
    match choice() {
        RustEngineChoice::AceA2r => "a2r",
        RustEngineChoice::Legacy => "legacy",
    }
}

/// 真实计数：(a2r 派发数, legacy 派发数, 当前引擎名)。
pub fn observation() -> (u64, u64, &'static str) {
    (
        ACE_A2R_DISPATCHES.load(Ordering::Relaxed),
        LEGACY_DISPATCHES.load(Ordering::Relaxed),
        engine_name(),
    )
}

/// 测试用：清零计数并临时设置/清除环境变量（进程内串行，测试需自己加锁）。
pub fn set_choice_for_test(ace: Option<bool>) {
    match ace {
        Some(true) => std::env::set_var(RUST_ENGINE_ENV, "ace"),
        Some(false) => std::env::remove_var(RUST_ENGINE_ENV),
        None => std::env::remove_var(RUST_ENGINE_ENV),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn p982_rust_engine_env_selects_and_counts() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_choice_for_test(None);
        assert_eq!(choice(), RustEngineChoice::AceA2r);
        assert_eq!(engine_name(), "a2r");
        note_ace_a2r_dispatch();
        assert_eq!(observation().0, 1);

        // 未知取值：validate_choice 具名拒绝；legacy 明确拒绝。
        std::env::set_var(RUST_ENGINE_ENV, "not-an-engine");
        assert!(validate_choice()
            .unwrap_err()
            .contains("ace.rust/unknown-engine"));
        std::env::set_var(RUST_ENGINE_ENV, "legacy");
        assert!(validate_choice()
            .unwrap_err()
            .contains("ace.rust/legacy-retired"));
        std::env::remove_var(RUST_ENGINE_ENV);
    }

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "p1188-rust-engine-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp_root");
        dir
    }

    #[test]
    fn p1188_discover_nested_distinct_leaves_and_mod_entry() {
        let dir = temp_root("nested");
        std::fs::write(dir.join("pac.at"), "name: \"demo\"\n").unwrap();
        std::fs::write(dir.join("main.at"), "fn main() int { return 0 }\n").unwrap();
        std::fs::create_dir_all(dir.join("tools")).unwrap();
        std::fs::write(dir.join("tools/mod.at"), "").unwrap();
        std::fs::write(
            dir.join("tools/registry.at"),
            "pub fn a() int { return 1 }\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("relay")).unwrap();
        std::fs::write(
            dir.join("relay/registry.at"),
            "pub fn b() int { return 2 }\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("rust/src")).unwrap();
        std::fs::write(dir.join("rust/src/ignored.at"), "not auto").unwrap();
        std::fs::create_dir_all(dir.join(".am")).unwrap();
        std::fs::write(dir.join(".am/state.at"), "not auto").unwrap();

        let pkg = discover_project_modules(&dir.join("main.at")).expect("discover");
        assert_eq!(pkg.entry_module, "main");
        let ids: Vec<&str> = pkg.modules.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["main", "relay.registry", "tools", "tools.registry"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn p1188_discover_rejects_file_and_dir_mod_conflict() {
        let dir = temp_root("conflict");
        std::fs::write(dir.join("main.at"), "fn main() int { return 0 }\n").unwrap();
        std::fs::write(dir.join("tools.at"), "pub fn x() int { return 1 }\n").unwrap();
        std::fs::create_dir_all(dir.join("tools")).unwrap();
        std::fs::write(dir.join("tools/mod.at"), "").unwrap();

        let err = discover_project_modules(&dir.join("main.at")).unwrap_err();
        assert_eq!(err.0, "ace.rust/module-conflict");
        assert!(err.1.contains("tools"), "msg={}", err.1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn p1188_discover_rejects_invalid_segment_and_escape() {
        let dir = temp_root("invalid");
        std::fs::write(dir.join("main.at"), "fn main() int { return 0 }\n").unwrap();
        std::fs::create_dir_all(dir.join("bad-dir")).unwrap();
        std::fs::write(dir.join("bad-dir/util.at"), "pub fn x() int { return 1 }\n").unwrap();

        let err = discover_project_modules(&dir.join("main.at")).unwrap_err();
        assert_eq!(err.0, "ace.rust/module-identity");

        let outside = temp_root("outside");
        let ext = outside.join("leak.at");
        std::fs::write(&ext, "pub fn leak() int { return 0 }\n").unwrap();
        let target_dir = temp_root("target");
        std::fs::write(target_dir.join("main.at"), "fn main() int { return 0 }\n").unwrap();
        let escape_err = collect_target_modules(
            &target_dir,
            &[target_dir.join("main.at"), ext],
            Some(&target_dir.join("main.at")),
        )
        .unwrap_err();
        assert_eq!(escape_err.0, "ace.rust/path-escape");

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside);
        let _ = std::fs::remove_dir_all(&target_dir);
    }

    #[test]
    fn p1188_write_atomic_preserves_previous_tree_on_bad_path() {
        let dir = temp_root("atomic");
        let out = dir.join("rust/src");
        write_project_files_atomic(&out, &[("main.rs".into(), "fn main() {}".into())])
            .expect("initial write");
        let before = std::fs::read(out.join("main.rs")).unwrap();

        let err =
            write_project_files_atomic(&out, &[("../escape.rs".into(), "bad".into())]).unwrap_err();
        assert_eq!(err.0, "ace.rust/emit-path");
        assert_eq!(std::fs::read(out.join("main.rs")).unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn p1188_collect_target_deduplicates_same_file_and_rejects_distinct_conflict() {
        let dir = temp_root("target-dedup");
        std::fs::create_dir_all(dir.join("tools")).unwrap();
        let main_at = dir.join("main.at");
        let tool_at = dir.join("tools/bash.at");
        std::fs::write(&main_at, "fn main() int { return 0 }\n").unwrap();
        std::fs::write(&tool_at, "pub fn ok() int { return 1 }\n").unwrap();

        // 同一规范路径重复传入：幂等去重，不误报冲突。
        let pkg = collect_target_modules(
            &dir,
            &[main_at.clone(), tool_at.clone(), tool_at.clone()],
            Some(&main_at),
        )
        .expect("duplicate canonical path must deduplicate");
        let ids: Vec<&str> = pkg.modules.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, vec!["main", "tools.bash"]);

        // 不同物理文件映射到同 id（tools.at vs tools/mod.at）：仍具名冲突拒绝。
        let tools_file = dir.join("tools.at");
        let tools_mod = dir.join("tools/mod.at");
        std::fs::write(&tools_file, "pub fn a() int { return 1 }\n").unwrap();
        std::fs::write(&tools_mod, "").unwrap();
        let err = collect_target_modules(
            &dir,
            &[main_at.clone(), tools_file, tools_mod],
            Some(&main_at),
        )
        .unwrap_err();
        assert_eq!(err.0, "ace.rust/module-conflict");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dsh_018_discover_project_with_deps_handles_same_module_name_transitive_and_diamond() {
        let ws = temp_root("multi-pkg");
        let cosmokit = ws.join("vendor/cosmokit");
        let schemastery = ws.join("vendor/schemastery");
        let consumer = ws.join("apps/consumer");
        std::fs::create_dir_all(cosmokit.join("src")).unwrap();
        std::fs::create_dir_all(schemastery.join("src")).unwrap();
        std::fs::create_dir_all(consumer.join("src")).unwrap();

        std::fs::write(cosmokit.join("pac.at"), "name: \"cosmokit\"\n").unwrap();
        std::fs::write(cosmokit.join("src/misc.at"), "pub fn k() int { return 7 }\n").unwrap();
        std::fs::write(cosmokit.join("src/index.at"), "pub use misc.k\n").unwrap();

        std::fs::write(
            schemastery.join("pac.at"),
            "name: \"schemastery\"\ndep \"cosmokit\" {\n    path: \"../cosmokit\"\n}\n",
        )
        .unwrap();
        std::fs::write(
            schemastery.join("src/index.at"),
            "use cosmokit.index.k\npub fn s() int { return k() + 1 }\n",
        )
        .unwrap();

        std::fs::write(
            consumer.join("pac.at"),
            "name: \"consumer\"\ndep \"cosmokit\" { path: \"../../vendor/cosmokit\" }\ndep \"schemastery\" { path: \"../../vendor/schemastery\" }\n",
        )
        .unwrap();
        std::fs::write(
            consumer.join("src/main.at"),
            "use cosmokit.index.k\nuse schemastery.index.s\nfn main() int { return 0 }\n",
        )
        .unwrap();

        let disc = discover_project_with_deps(&consumer.join("src/main.at"))
            .expect("multi-pkg diamond dep discovery");
        assert_eq!(disc.entry_package, "app");
        assert_eq!(disc.entry_module, "main");
        let keys: Vec<String> = disc
            .modules
            .iter()
            .map(|(p, m, _)| format!("{p}::{m}"))
            .collect();
        assert_eq!(
            keys,
            vec![
                "app::main",
                "cosmokit::index",
                "cosmokit::misc",
                "schemastery::index",
            ]
        );

        let conflicting = ws.join("vendor/cosmokit_alt");
        std::fs::create_dir_all(conflicting.join("src")).unwrap();
        std::fs::write(conflicting.join("src/index.at"), "pub fn k() int { return 9 }\n").unwrap();
        std::fs::write(
            consumer.join("pac.at"),
            "name: \"consumer\"\ndep \"cosmokit\" { path: \"../../vendor/cosmokit_alt\" }\ndep \"schemastery\" { path: \"../../vendor/schemastery\" }\n",
        )
        .unwrap();
        let err = discover_project_with_deps(&consumer.join("src/main.at")).unwrap_err();
        assert_eq!(err.0, "ace.rust/dep-conflict");
        let _ = std::fs::remove_dir_all(&ws);
    }
}
