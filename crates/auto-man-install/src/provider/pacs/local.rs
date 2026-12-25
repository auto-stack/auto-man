//! Local `pac.at` installation into the unified AutoPacs directory layout.
//!
//! Stages the built executable and optional extra files into `<root>/apps/<id>/`
//! alongside `.auto-install.json` (and `.auto-launch-target` on Windows) so both
//! the launcher shim and `auto install inventory` treat locally installed apps
//! as managed entries. Reinstalling atomically replaces the existing managed
//! directory via a same-volume backup and swap.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};

use super::archive::{Receipt, RECEIPT};
use super::index;
use super::launcher_target::TARGET_FILE;
use super::layout::Layout;
use super::{default_root, validate_root};
use crate::contract::{Code, InstallError, Result};

#[cfg(not(windows))]
const UNIX_LAUNCHER_MARKER: &str = "# auto-man-local-launcher";

/// Input describing a locally built package ready to be staged and activated.
#[derive(Debug, Clone)]
pub struct LocalPackageSpec {
    pub id: String,
    pub title: String,
    pub version: String,
    pub source_dir: PathBuf,
    pub binary_path: PathBuf,
    pub entrypoint: String,
    pub extra_files: Vec<(PathBuf, String)>,
}

/// Outcome of a local package installation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalInstallResult {
    pub id: String,
    pub title: String,
    pub version: String,
    pub source: String,
    pub install_path: PathBuf,
    pub launcher_path: PathBuf,
    pub entrypoint: String,
    pub sha256: String,
    pub replaced_existing: bool,
    pub root: PathBuf,
}

fn failure(message: impl Into<String>) -> InstallError {
    InstallError::new(Code::ProviderFailed, message)
}

fn io_at(path: &Path, e: io::Error) -> InstallError {
    failure(format!("{}: {e}", path.display()))
}

fn is_reserved_name(rel: &str) -> bool {
    rel.eq_ignore_ascii_case(RECEIPT) || rel.eq_ignore_ascii_case(TARGET_FILE)
}

/// Resolves the target installation root for local mode.
///
/// Returns `(root, should_save_layout)`. An explicit `root_override` does NOT
/// overwrite `pacs-install-root.json`. When no root is configured yet, the
/// platform default root is returned with `should_save_layout = true` so the
/// first install persists it for subsequent `auto install inventory` calls.
pub fn resolve_local_root(profile: &Path, root_override: Option<&Path>) -> Result<(PathBuf, bool)> {
    if let Some(root) = root_override {
        validate_root(root)?;
        return Ok((root.to_path_buf(), false));
    }
    if let Some(layout) = Layout::read(profile)? {
        return Ok((layout.root, false));
    }
    let root = default_root()?;
    validate_root(&root)?;
    Ok((root, true))
}

fn copy_and_hash(source: &Path, destination: &Path) -> Result<String> {
    let mut input = File::open(source).map_err(|e| io_at(source, e))?;
    let mut output = File::create_new(destination).map_err(|e| io_at(destination, e))?;
    let mut hasher = Context::new(&SHA256);
    let mut buf = [0u8; 64 * 1024];
    loop {
        let count = input.read(&mut buf).map_err(|e| io_at(source, e))?;
        if count == 0 {
            break;
        }
        hasher.update(&buf[..count]);
        output
            .write_all(&buf[..count])
            .map_err(|e| io_at(destination, e))?;
    }
    output.sync_all().map_err(|e| io_at(destination, e))?;
    Ok(hex::encode(hasher.finish()))
}

/// Formats `source_dir` for `.auto-install.json`'s `index_url` field,
/// normalizing backslashes to forward slashes.
fn format_source_url(source_dir: &Path) -> String {
    format!("local:{}", source_dir.to_string_lossy().replace('\\', "/"))
}

/// Stages and activates a locally built package under `<root>/apps/<id>/` with
/// its launcher under `<root>/bin/<id>[.exe]`.
pub fn install_local(
    profile: &Path,
    root_override: Option<&Path>,
    spec: &LocalPackageSpec,
    register_user_path: bool,
) -> Result<LocalInstallResult> {
    if !index::is_id(&spec.id) {
        return Err(InstallError::new(
            Code::InvalidArgument,
            format!(
                "package id `{}` must contain only lowercase ASCII letters, digits, and single hyphens",
                spec.id
            ),
        ));
    }
    if !index::valid_path(&spec.entrypoint)
        || is_reserved_name(&spec.entrypoint)
        || spec.entrypoint.contains(['$', '`', '\''])
    {
        return Err(InstallError::new(
            Code::InvalidArgument,
            format!("invalid or reserved entrypoint path `{}`", spec.entrypoint),
        ));
    }
    let mut seen_paths = std::collections::BTreeSet::new();
    seen_paths.insert(spec.entrypoint.to_ascii_lowercase());
    for (_, rel) in &spec.extra_files {
        if !index::valid_path(rel) || is_reserved_name(rel) {
            return Err(InstallError::new(
                Code::InvalidArgument,
                format!("invalid or reserved extra file path `{rel}`"),
            ));
        }
        if !seen_paths.insert(rel.to_ascii_lowercase()) {
            return Err(InstallError::new(
                Code::InvalidArgument,
                format!("duplicate or conflicting extra file path `{rel}`"),
            ));
        }
    }
    let bin_meta = fs::metadata(&spec.binary_path).map_err(|e| {
        InstallError::new(
            Code::ReadFailed,
            format!(
                "built binary not found at {}: {e}",
                spec.binary_path.display()
            ),
        )
    })?;
    if !bin_meta.is_file() {
        return Err(InstallError::new(
            Code::InvalidArgument,
            format!(
                "built binary path is not a regular file: {}",
                spec.binary_path.display()
            ),
        ));
    }

    let (root, should_save_layout) = resolve_local_root(profile, root_override)?;
    let layout = Layout::new(root.clone());
    let apps = layout.apps();
    let bin = layout.bin();
    fs::create_dir_all(&apps).map_err(|e| io_at(&apps, e))?;
    fs::create_dir_all(&bin).map_err(|e| io_at(&bin, e))?;

    let staging = tempfile::Builder::new()
        .prefix(".auto-stage-")
        .tempdir_in(&apps)
        .map_err(|e| io_at(&apps, e))?;
    let payload = staging.path().join("payload");
    fs::create_dir_all(&payload).map_err(|e| io_at(&payload, e))?;

    let entrypoint_path = payload.join(&spec.entrypoint);
    if let Some(parent) = entrypoint_path.parent() {
        fs::create_dir_all(parent).map_err(|e| io_at(parent, e))?;
    }
    let sha256 = copy_and_hash(&spec.binary_path, &entrypoint_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o755);
        fs::set_permissions(&entrypoint_path, perms).map_err(|e| io_at(&entrypoint_path, e))?;
    }

    for (src, rel) in &spec.extra_files {
        let src_meta = fs::metadata(src).map_err(|e| {
            InstallError::new(
                Code::ReadFailed,
                format!("extra resource not found at {}: {e}", src.display()),
            )
        })?;
        if !src_meta.is_file() {
            return Err(InstallError::new(
                Code::InvalidArgument,
                format!("extra resource is not a regular file: {}", src.display()),
            ));
        }
        let dst = payload.join(rel);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|e| io_at(parent, e))?;
        }
        let mut extra_dst_file = File::create_new(&dst).map_err(|e| io_at(&dst, e))?;
        let mut extra_src_file = File::open(src).map_err(|e| io_at(src, e))?;
        io::copy(&mut extra_src_file, &mut extra_dst_file).map_err(|e| io_at(&dst, e))?;
        extra_dst_file.sync_all().map_err(|e| io_at(&dst, e))?;
    }

    let source = format_source_url(&spec.source_dir);
    let receipt = Receipt {
        id: spec.id.clone(),
        title: spec.title.clone(),
        version: spec.version.clone(),
        index_url: source.clone(),
        archive_sha256: sha256.clone(),
        entrypoint: spec.entrypoint.clone(),
        previous_version: None,
    };
    let receipt_path = payload.join(RECEIPT);
    let receipt_bytes = serde_json::to_vec(&receipt).map_err(|e| failure(e.to_string()))?;
    let mut receipt_file = File::create_new(&receipt_path).map_err(|e| io_at(&receipt_path, e))?;
    receipt_file
        .write_all(&receipt_bytes)
        .and_then(|_| receipt_file.sync_all())
        .map_err(|e| io_at(&receipt_path, e))?;
    drop(receipt_file);

    let destination = apps.join(&spec.id);
    #[cfg(windows)]
    let (replaced_existing, launcher_path) = {
        let target_path = payload.join(TARGET_FILE);
        let mut target_file = File::create_new(&target_path).map_err(|e| io_at(&target_path, e))?;
        target_file
            .write_all(spec.entrypoint.as_bytes())
            .and_then(|_| target_file.sync_all())
            .map_err(|e| io_at(&target_path, e))?;
        drop(target_file);

        super::launcher_target::app_executable(&payload, &spec.entrypoint).map_err(|e| {
            InstallError::new(
                Code::InvalidArgument,
                format!("invalid Windows entrypoint `{}`: {e}", spec.entrypoint),
            )
        })?;

        let replaced = super::windows::activate_or_replace(
            &layout,
            &spec.id,
            &payload,
            &destination,
            register_user_path,
        )?;
        (replaced, bin.join(format!("{}.exe", spec.id)))
    };

    #[cfg(not(windows))]
    let (replaced_existing, launcher_path) = {
        let _ = register_user_path;
        let replaced = activate_unix(&layout, &spec.id, &spec.entrypoint, &payload, &destination)?;
        (replaced, bin.join(&spec.id))
    };

    if should_save_layout {
        layout.save(profile)?;
    }

    Ok(LocalInstallResult {
        id: spec.id.clone(),
        title: spec.title.clone(),
        version: spec.version.clone(),
        source,
        install_path: destination,
        launcher_path,
        entrypoint: spec.entrypoint.clone(),
        sha256,
        replaced_existing,
        root,
    })
}

#[cfg(not(windows))]
fn activate_unix(
    layout: &Layout,
    id: &str,
    entrypoint: &str,
    payload: &Path,
    destination: &Path,
) -> Result<bool> {
    use std::os::unix::fs::PermissionsExt;

    let _lock = crate::store::ProfileLock::acquire(
        &layout.root.join(".auto-pacs.lock"),
        crate::store::LOCK_TIMEOUT,
    )?;
    let bin = layout.bin();
    let launcher_path = bin.join(id);
    let already_ours = match fs::symlink_metadata(&launcher_path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(io_at(&launcher_path, e)),
        Ok(meta) if meta.is_file() => {
            let content = fs::read_to_string(&launcher_path).map_err(|e| io_at(&launcher_path, e))?;
            if content.contains(UNIX_LAUNCHER_MARKER) {
                true
            } else {
                return Err(InstallError::new(
                    Code::StateChanged,
                    format!(
                        "launcher path is already occupied: {}",
                        launcher_path.display()
                    ),
                ));
            }
        }
        Ok(_) => {
            return Err(InstallError::new(
                Code::StateChanged,
                format!(
                    "launcher path is already occupied: {}",
                    launcher_path.display()
                ),
            ));
        }
    };

    let existing = match fs::symlink_metadata(destination) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(io_at(destination, e)),
        Ok(meta) if meta.is_dir() => {
            let receipt = index::read_json::<Receipt>(&destination.join(RECEIPT))?;
            if !receipt.is_some_and(|r| r.id == id) {
                return Err(InstallError::new(
                    Code::StateChanged,
                    format!(
                        "refusing to replace unmanaged directory: {}",
                        destination.display()
                    ),
                ));
            }
            true
        }
        Ok(_) => {
            return Err(InstallError::new(
                Code::StateChanged,
                format!(
                    "refusing to replace unmanaged directory: {}",
                    destination.display()
                ),
            ));
        }
    };

    let script = format!(
        "#!/bin/sh\n{UNIX_LAUNCHER_MARKER}\nexec \"$(CDPATH= cd -- \"$(dirname -- \"$0\")/..\" && pwd)/apps/{id}/{entrypoint}\" \"$@\"\n"
    );
    let mut temp = tempfile::NamedTempFile::new_in(&bin).map_err(|e| io_at(&launcher_path, e))?;
    temp.write_all(script.as_bytes())
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|e| io_at(&launcher_path, e))?;
    fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o755))
        .map_err(|e| io_at(&launcher_path, e))?;
    let previous_script = if already_ours {
        fs::read(&launcher_path).ok()
    } else {
        None
    };
    temp.persist(&launcher_path)
        .map_err(|e| io_at(&launcher_path, e.error))?;

    let restore_launcher = || {
        if let Some(prev) = &previous_script {
            let _ = fs::write(&launcher_path, prev);
        } else {
            let _ = fs::remove_file(&launcher_path);
        }
    };

    if existing {
        let backup = layout.apps().join(format!(
            ".auto-backup-{id}-{}-{}",
            std::process::id(),
            crate::util::now_ms()
        ));
        if let Err(e) = fs::rename(destination, &backup) {
            restore_launcher();
            return Err(io_at(destination, e));
        }
        if let Err(e) = fs::rename(payload, destination) {
            let _ = fs::rename(&backup, destination);
            restore_launcher();
            return Err(io_at(destination, e));
        }
        let _ = fs::remove_dir_all(&backup);
        return Ok(true);
    }

    if let Err(e) = fs::rename(payload, destination) {
        restore_launcher();
        return Err(io_at(destination, e));
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::Ownership;
    use crate::provider::pacs::PacsProvider;
    use crate::service::InstallService;

    fn test_binary_path() -> PathBuf {
        #[cfg(windows)]
        {
            PathBuf::from(r"C:\Windows\System32\whoami.exe")
        }
        #[cfg(not(windows))]
        {
            std::env::current_exe().unwrap()
        }
    }

    fn exe_name(stem: &str) -> String {
        format!("{stem}{}", std::env::consts::EXE_SUFFIX)
    }

    #[test]
    fn local_install_and_inventory_round_trip() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        let root = temp.path().join("auto-root");
        let src = temp.path().join("my-tool");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&src).unwrap();

        let spec = LocalPackageSpec {
            id: "my-tool".into(),
            title: "My Tool".into(),
            version: "0.1.0".into(),
            source_dir: src.clone(),
            binary_path: test_binary_path(),
            entrypoint: exe_name("my-tool"),
            extra_files: Vec::new(),
        };

        let result = install_local(&state, Some(&root), &spec, false).unwrap();
        assert!(!result.replaced_existing);
        assert_eq!(result.install_path, root.join("apps").join("my-tool"));
        assert_eq!(result.launcher_path, root.join("bin").join(exe_name("my-tool")));
        assert!(result.install_path.join(&spec.entrypoint).is_file());
        assert!(result.launcher_path.is_file());
        assert!(result.source.starts_with("local:"));
        assert!(index::is_hex(&result.sha256, 64));
        // Explicit root override must not persist pacs-install-root.json.
        assert!(!state.join("pacs-install-root.json").exists());

        // Persist root so inventory() reads it back.
        Layout::new(root.clone()).save(&state).unwrap();
        let service = InstallService::with_providers(
            &state,
            state.join("catalog.json"),
            vec![Box::new(PacsProvider::default())],
        )
        .unwrap();
        let inventory = service.inventory().unwrap();
        assert_eq!(inventory.entries.len(), 1);
        let entry = &inventory.entries[0];
        assert_eq!(entry.package.package_id, "my-tool");
        assert_eq!(entry.ownership, Ownership::Managed);
        assert_eq!(entry.version.as_deref(), Some("0.1.0"));
        assert_eq!(entry.display_name.as_deref(), Some("My Tool"));
        assert!(entry
            .package
            .source
            .as_deref()
            .is_some_and(|s| s.starts_with("local:")));
        assert_eq!(entry.install_path.as_deref(), Some(result.install_path.as_path()));
    }

    #[test]
    fn local_reinstall_replaces_managed_dir_cleanly() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        let root = temp.path().join("auto-root");
        let src = temp.path().join("demo");
        let extra = src.join("README.txt");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&src).unwrap();
        fs::write(&extra, "v1").unwrap();

        let v1 = LocalPackageSpec {
            id: "demo-app".into(),
            title: "Demo App".into(),
            version: "0.1.0".into(),
            source_dir: src.clone(),
            binary_path: test_binary_path(),
            entrypoint: exe_name("demo-app"),
            extra_files: vec![(extra.clone(), "README.txt".into())],
        };
        let first = install_local(&state, Some(&root), &v1, false).unwrap();
        assert!(!first.replaced_existing);
        assert_eq!(
            fs::read_to_string(first.install_path.join("README.txt")).unwrap(),
            "v1"
        );

        fs::write(&extra, "v2").unwrap();
        let v2 = LocalPackageSpec {
            version: "0.2.0".into(),
            title: "Demo App v2".into(),
            ..v1
        };
        let second = install_local(&state, Some(&root), &v2, false).unwrap();
        assert!(second.replaced_existing);
        assert_eq!(
            fs::read_to_string(second.install_path.join("README.txt")).unwrap(),
            "v2"
        );
        let receipt: Receipt =
            index::read_json(&second.install_path.join(RECEIPT))
                .unwrap()
                .unwrap();
        assert_eq!(receipt.version, "0.2.0");
        assert_eq!(receipt.title, "Demo App v2");

        // Ensure no leftover staging or backup directories remain.
        let names: Vec<String> = fs::read_dir(root.join("apps"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["demo-app"]);
    }

    #[test]
    fn local_install_refuses_unmanaged_dir_and_foreign_launcher() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        let root = temp.path().join("auto-root");
        let src = temp.path().join("app");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&src).unwrap();

        let spec = LocalPackageSpec {
            id: "guard-app".into(),
            title: "Guard App".into(),
            version: "0.1.0".into(),
            source_dir: src,
            binary_path: test_binary_path(),
            entrypoint: exe_name("guard-app"),
            extra_files: Vec::new(),
        };

        // Unmanaged existing directory must be refused.
        let unmanaged = root.join("apps").join("guard-app");
        fs::create_dir_all(&unmanaged).unwrap();
        fs::write(unmanaged.join("foreign.txt"), "keep").unwrap();
        let err = install_local(&state, Some(&root), &spec, false).unwrap_err();
        assert_eq!(err.code, Code::StateChanged);
        assert!(unmanaged.join("foreign.txt").is_file());
        fs::remove_dir_all(&unmanaged).unwrap();

        // Foreign launcher must be refused.
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let foreign_launcher = bin.join(exe_name("guard-app"));
        fs::write(&foreign_launcher, "not our launcher").unwrap();
        let err = install_local(&state, Some(&root), &spec, false).unwrap_err();
        assert_eq!(err.code, Code::StateChanged);
        assert_eq!(fs::read_to_string(&foreign_launcher).unwrap(), "not our launcher");
        fs::remove_file(&foreign_launcher).unwrap();

        // Extra file colliding with entrypoint (case-insensitively) must be refused.
        let dup_spec = LocalPackageSpec {
            extra_files: vec![(test_binary_path(), exe_name("GUARD-APP"))],
            ..spec
        };
        let err = install_local(&state, Some(&root), &dup_spec, false).unwrap_err();
        assert_eq!(err.code, Code::InvalidArgument);
    }

    #[test]
    fn local_install_rejects_invalid_ids() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        let root = temp.path().join("auto-root");
        fs::create_dir_all(&state).unwrap();

        for bad_id in ["", "Upper", "has_underscore", "../escape", "double--dash", "-lead"] {
            let spec = LocalPackageSpec {
                id: bad_id.into(),
                title: "Bad".into(),
                version: "0.1.0".into(),
                source_dir: temp.path().to_path_buf(),
                binary_path: test_binary_path(),
                entrypoint: exe_name("bad"),
                extra_files: Vec::new(),
            };
            let err = install_local(&state, Some(&root), &spec, false).unwrap_err();
            assert_eq!(err.code, Code::InvalidArgument, "expected rejection for `{bad_id}`");
        }
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn local_install_windows_launcher_forwards_args_and_exit_code() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        let root = temp.path().join("Local Root With Spaces");
        let src = temp.path().join("probe");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&src).unwrap();

        let spec = LocalPackageSpec {
            id: "probe-cli".into(),
            title: "Probe CLI".into(),
            version: "0.1.0".into(),
            source_dir: src,
            binary_path: std::env::current_exe().unwrap(),
            entrypoint: "probe-cli.exe".into(),
            extra_files: Vec::new(),
        };
        let installed = install_local(&state, Some(&root), &spec, false).unwrap();

        let ok = std::process::Command::new(&installed.launcher_path)
            .args([
                "--exact",
                "provider::pacs::local::tests::local_install_rejects_invalid_ids",
            ])
            .output()
            .unwrap();
        assert!(ok.status.success(), "launcher failed: {ok:?}");
        assert!(String::from_utf8_lossy(&ok.stdout).contains("1 passed"));

        let bad_flag = "--auto-pacs-local-nonexistent-flag";
        let direct = std::process::Command::new(std::env::current_exe().unwrap())
            .arg(bad_flag)
            .output()
            .unwrap();
        let via_launcher = std::process::Command::new(&installed.launcher_path)
            .arg(bad_flag)
            .output()
            .unwrap();
        assert!(!direct.status.success());
        assert_eq!(via_launcher.status.code(), direct.status.code());
    }
}
