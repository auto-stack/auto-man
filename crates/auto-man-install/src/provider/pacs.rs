//! Auto-native packages installed from an authenticated AutoPacs index.
mod archive;
mod index;
#[path = "../../launcher/target.rs"]
mod launcher_target;
mod layout;
#[cfg(unix)]
mod unix;
pub mod local;
#[cfg(windows)]
mod windows;

use std::fs;
use std::path::{Component, Path, PathBuf};

use ring::digest::{digest, SHA256};
use serde::{Deserialize, Serialize};

use self::index::{Artifact, Index};
use self::layout::Layout;
use super::{managed_entry, InstallProgress, InstallProvider, Observation, Resolution};
use crate::contract::*;

pub use self::index::{explicit_proxy_label, is_id, valid_path, PROVIDER};
pub use self::local::{install_local, resolve_local_root, LocalInstallResult, LocalPackageSpec};
#[cfg(windows)]
pub use self::windows::{drive_letter, drives};
pub use auto_get_download::omega::active_profile as active_omega_profile;

#[derive(Default)]
pub struct PacsProvider {
    profile: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Selection {
    root: PathBuf,
    #[serde(default)]
    unified_root: bool,
    source: String,
    #[serde(default)]
    artifact: Option<Artifact>,
}

pub fn default_root() -> Result<PathBuf> {
    let root = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            #[cfg(windows)]
            {
                std::env::home_dir().map(|p| p.join("AppData").join("Local"))
            }
            #[cfg(not(windows))]
            {
                std::env::var_os("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .or_else(|| std::env::home_dir().map(|p| p.join(".local").join("share")))
            }
        })
        .ok_or_else(|| {
            InstallError::new(
                Code::ReadFailed,
                "cannot find the per-user local application directory",
            )
        })?;
    Ok(root.join("auto"))
}

pub fn verified_launch_target(install_path: &Path, id: &str) -> Result<(PathBuf, String)> {
    if !index::is_id(id) {
        return Err(InstallError::new(
            Code::InvalidArgument,
            "invalid AutoPacs package ID",
        ));
    }
    let Some(receipt) = index::read_json::<archive::Receipt>(&install_path.join(archive::RECEIPT))?
    else {
        return Err(InstallError::new(
            Code::CorruptState,
            format!("missing AutoPacs receipt at {}", install_path.display()),
        ));
    };
    if receipt.id != id
        || !index::valid_path(&receipt.entrypoint)
        || !index::is_hex(&receipt.archive_sha256, 64)
    {
        return Err(InstallError::new(
            Code::CorruptState,
            format!("damaged AutoPacs installation at {}", install_path.display()),
        ));
    }
    let exe = launcher_target::app_executable(install_path, &receipt.entrypoint).map_err(|e| {
        InstallError::new(
            Code::CorruptState,
            format!("invalid AutoPacs entrypoint at {}: {e}", install_path.display()),
        )
    })?;
    let canon_dir = fs::canonicalize(install_path).map_err(|e| {
        InstallError::new(
            Code::ReadFailed,
            format!("cannot resolve installation directory {}: {e}", install_path.display()),
        )
    })?;
    let canon_exe = fs::canonicalize(&exe).map_err(|e| {
        InstallError::new(
            Code::ReadFailed,
            format!("cannot resolve entrypoint {}: {e}", exe.display()),
        )
    })?;
    if !canon_exe.starts_with(&canon_dir) || !canon_exe.is_file() {
        return Err(InstallError::new(
            Code::CorruptState,
            format!("AutoPacs entrypoint escapes install directory: {}", exe.display()),
        ));
    }
    Ok((canon_exe, receipt.entrypoint))
}

pub fn configured_root(profile: &Path) -> Result<Option<PathBuf>> {
    Ok(Layout::read(profile)?.map(|layout| layout.root))
}

pub fn validate_root(root: &Path) -> Result<()> {
    let absolute = root.is_absolute()
        && root.file_name().is_some()
        && !root
            .to_string_lossy()
            .contains([';', '%', '\n', '\r', '\0'])
        && !root
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir));
    #[cfg(windows)]
    let absolute = absolute && drive_letter(root).is_some_and(|drive| drives().contains(&drive));
    if !absolute {
        return Err(InstallError::new(
            Code::InvalidArgument,
            "choose an absolute directory on a local fixed drive",
        ));
    }
    Ok(())
}

impl PacsProvider {
    fn root(&self) -> Result<PathBuf> {
        configured_root(&self.profile)?.map_or_else(default_root, Ok)
    }

    fn installed(&self, layout: &Layout, id: &str) -> Result<Option<InstalledEntry>> {
        let entry = self.entry(&layout.apps(), id)?;
        match (&layout.legacy_apps, entry) {
            (Some(legacy), None) => self.entry(legacy, id),
            (_, entry) => Ok(entry),
        }
    }

    fn entry(&self, root: &Path, id: &str) -> Result<Option<InstalledEntry>> {
        if !index::is_id(id) {
            return Err(InstallError::new(
                Code::InvalidArgument,
                "invalid AutoPacs package ID",
            ));
        }
        let location = root.join(id);
        let Some(receipt) = index::read_json::<archive::Receipt>(&location.join(archive::RECEIPT))?
        else {
            return Ok(None);
        };
        if receipt.id != id
            || !index::valid_path(&receipt.entrypoint)
            || !index::is_hex(&receipt.archive_sha256, 64)
            || !location.join(&receipt.entrypoint).is_file()
        {
            return Err(InstallError::new(
                Code::CorruptState,
                format!("damaged AutoPacs installation at {}", location.display()),
            ));
        }
        let mut entry = managed_entry(
            PROVIDER,
            id,
            Some(&receipt.index_url),
            Scope::User,
            Some(receipt.version),
            Some(receipt.title),
            Vec::new(),
        );
        entry.catalog_id = Some(id.to_owned());
        entry.previous_version = receipt.previous_version;
        entry.install_path = Some(location);
        Ok(Some(entry))
    }

    fn selection(resolution: &Resolution) -> Result<Selection> {
        let selection =
            serde_json::from_value::<Selection>(resolution.detail.clone()).map_err(|e| {
                InstallError::new(
                    Code::CorruptState,
                    format!("invalid AutoPacs task selection: {e}"),
                )
            })?;
        if !selection.unified_root {
            return Err(InstallError::new(
                Code::StateChanged,
                "the AutoPacs directory layout changed; create a new install plan",
            ));
        }
        Ok(selection)
    }
}

impl InstallProvider for PacsProvider {
    fn id(&self) -> &'static str {
        PROVIDER
    }

    fn availability(&self) -> Result<()> {
        if cfg!(any(
            all(windows, target_arch = "x86_64"),
            all(
                target_os = "linux",
                any(target_arch = "x86_64", target_arch = "aarch64")
            )
        )) {
            Ok(())
        } else {
            Err(InstallError::new(
                Code::PlatformUnsupported,
                "AutoPacs native install currently supports Windows x64 and Linux x64/arm64",
            ))
        }
    }

    fn bind(&mut self, profile: &Path) {
        self.profile = profile.to_owned();
    }

    fn catalog_enabled(&self) -> bool {
        index::enabled(&self.profile)
    }

    fn catalog_source(&self) -> Result<Option<Catalog>> {
        Ok(Some(Index::fetch(&self.profile)?.catalog()))
    }

    fn inventory(&self) -> Result<Vec<InstalledEntry>> {
        let Some(layout) = Layout::read(&self.profile)? else {
            return Ok(Vec::new());
        };
        let mut ids = std::collections::BTreeSet::new();
        for apps in std::iter::once(layout.apps()).chain(layout.legacy_apps.iter().cloned()) {
            let entries = match fs::read_dir(&apps) {
                Ok(entries) => entries,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    return Err(InstallError::new(
                        Code::ReadFailed,
                        format!("cannot read AutoPacs directory {}: {e}", apps.display()),
                    ))
                }
            };
            for file in entries {
                let file = file.map_err(|e| InstallError::new(Code::ReadFailed, e.to_string()))?;
                if let Ok(id) = file.file_name().into_string() {
                    if index::is_id(&id) {
                        ids.insert(id);
                    }
                }
            }
        }
        let mut installed = Vec::new();
        for id in ids {
            if let Some(entry) = self.installed(&layout, &id)? {
                installed.push(entry);
            }
        }
        Ok(installed)
    }

    fn observe(&self, mapping: &Mapping) -> Result<Observation> {
        let layout =
            Layout::read(&self.profile)?.map_or_else(|| default_root().map(Layout::new), Ok)?;
        let installed = self.installed(&layout, &mapping.package_id)?;
        let state_token = hex::encode(digest(
            &SHA256,
            format!("{layout:?}:{installed:?}").as_bytes(),
        ));
        Ok(Observation {
            state_token,
            installed,
        })
    }

    fn resolve(&self, op: Op, mapping: &Mapping, observed: &Observation) -> Result<Resolution> {
        self.resolve_at(op, mapping, observed, None)
    }

    fn resolve_at(
        &self,
        op: Op,
        mapping: &Mapping,
        observed: &Observation,
        root: Option<&Path>,
    ) -> Result<Resolution> {
        if op == Op::Uninstall {
            let installed = observed.installed.as_ref().ok_or_else(|| {
                InstallError::new(
                    Code::UnsupportedAction,
                    format!("`{}` is not installed", mapping.package_id),
                )
            })?;
            let root = root
                .map(Path::to_owned)
                .or_else(|| {
                    installed
                        .install_path
                        .as_deref()
                        .and_then(Path::parent)
                        .and_then(Path::parent)
                        .map(Path::to_owned)
                })
                .map_or_else(|| self.root(), Ok)?;
            validate_root(&root)?;
            let install_path = root.join("apps").join(&mapping.package_id);
            let selection = Selection {
                root,
                unified_root: true,
                source: mapping.source.clone().unwrap_or_default(),
                artifact: None,
            };
            let detail = serde_json::to_value(selection)
                .map_err(|e| InstallError::new(Code::InvalidSchema, e.to_string()))?;
            return Ok(Resolution {
                target_version: None,
                estimated_download_bytes: Some(0),
                requires_elevation: false,
                install_path: Some(install_path),
                detail,
            });
        }
        if !matches!(op, Op::Install | Op::Update) {
            return Err(InstallError::new(
                Code::UnsupportedAction,
                "AutoPacs supports install, update, and uninstall only",
            ));
        }
        let index = Index::fetch(&self.profile)?;
        if mapping.source.as_deref() != Some(&index.source) {
            return Err(InstallError::new(
                Code::StateChanged,
                "the AutoPacs index source changed",
            ));
        }
        let version = mapping
            .version
            .as_deref()
            .ok_or_else(|| InstallError::new(Code::InvalidSchema, "missing AutoPacs version"))?;
        if op == Op::Update {
            if let Some(current) = observed.installed.as_ref().and_then(|e| e.version.as_deref()) {
                let same_or_older = match (
                    semver::Version::parse(current),
                    semver::Version::parse(version),
                ) {
                    (Ok(cur), Ok(tgt)) => tgt <= cur,
                    _ => current == version,
                };
                if same_or_older {
                    return Err(InstallError::new(
                        Code::UnsupportedAction,
                        format!(
                            "already at version {current}; AutoPacs offers {version}"
                        ),
                    ));
                }
            }
        }
        let artifact = index.select(&mapping.package_id, version)?.clone();
        #[cfg(windows)]
        windows::verify_runtime(&artifact.runtime_requirements)?;
        let root = root.map(Path::to_owned).map_or_else(|| self.root(), Ok)?;
        validate_root(&root)?;
        let install_path = root.join("apps").join(&artifact.id);
        let bytes = artifact.bytes;
        let selection = Selection {
            root,
            unified_root: true,
            source: index.source,
            artifact: Some(artifact),
        };
        let detail = serde_json::to_value(selection)
            .map_err(|e| InstallError::new(Code::InvalidSchema, e.to_string()))?;
        Ok(Resolution {
            target_version: Some(version.to_owned()),
            estimated_download_bytes: Some(bytes),
            requires_elevation: false,
            install_path: Some(install_path),
            detail,
        })
    }

    fn prepare_install(&self, resolution: &Resolution) -> Result<()> {
        let selection = Self::selection(resolution)?;
        validate_root(&selection.root)?;
        let layout = match Layout::read(&self.profile)? {
            Some(configured) if configured.root == selection.root => configured,
            Some(_) => {
                return Err(InstallError::new(
                    Code::StateChanged,
                    "the unified AutoPacs installation root changed; create a new install plan",
                ));
            }
            None => Layout::new(selection.root),
        };
        let apps = layout.apps();
        let bin = layout.bin();
        let as_failure = |e: std::io::Error| {
            InstallError::new(
                Code::ReadFailed,
                format!(
                    "cannot prepare installation under {}: {e}",
                    layout.root.display()
                ),
            )
        };
        let artifact = selection.artifact.as_ref().ok_or_else(|| {
            InstallError::new(
                Code::CorruptState,
                "AutoPacs install selection is missing artifact metadata",
            )
        })?;
        let destination = apps.join(&artifact.id);
        match fs::symlink_metadata(&destination) {
            Ok(_) => {
                return Err(InstallError::new(
                    Code::StateChanged,
                    format!(
                        "installation path already exists: {}",
                        destination.display()
                    ),
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(as_failure(e)),
        }
        #[cfg(unix)]
        unix::check_launcher(&bin, &artifact.id)?;
        #[cfg(windows)]
        windows::check_launcher(&bin, &artifact.id)?;
        fs::create_dir_all(&apps).map_err(as_failure)?;
        fs::create_dir_all(&bin).map_err(as_failure)?;
        tempfile::tempfile_in(&apps).map_err(as_failure)?;
        tempfile::tempfile_in(&bin).map_err(as_failure)?;
        layout.save(&self.profile)
    }

    fn execute(&self, task: &Task, resolution: &Resolution) -> Result<ProcessOutcome> {
        self.execute_with_progress(task, resolution, &mut |_| {})
    }

    fn execute_with_progress(
        &self,
        task: &Task,
        resolution: &Resolution,
        progress: &mut dyn FnMut(InstallProgress),
    ) -> Result<ProcessOutcome> {
        let selection = Self::selection(resolution)?;
        if task.op == Op::Uninstall {
            if self.root()? != selection.root {
                return Err(InstallError::new(
                    Code::StateChanged,
                    "AutoPacs install location changed; run plan again",
                ));
            }
            progress(InstallProgress::Activating);
            let layout = Layout::new(selection.root);
            let removed = archive::uninstall(&layout, &task.target.package_id)?;
            return Ok(ProcessOutcome {
                program: PROVIDER.into(),
                argv: vec![task.target.package_id.clone()],
                exit_code: Some(0),
                stdout_tail: Some(format!(
                    "Uninstalled {}. User data outside the managed app directory was preserved.",
                    removed.display()
                )),
                stderr_tail: None,
            });
        }
        let artifact = selection.artifact.as_ref().ok_or_else(|| {
            InstallError::new(
                Code::CorruptState,
                "AutoPacs task selection is missing artifact metadata",
            )
        })?;
        progress(InstallProgress::CheckingIndex);
        let index = Index::fetch(&self.profile)?;
        if !matches!(task.op, Op::Install | Op::Update)
            || task.target.package_id != artifact.id
            || task.target_version.as_deref() != Some(&artifact.version)
            || index.source != selection.source
            || index.select(&artifact.id, &artifact.version)? != artifact
            || self.root()? != selection.root
        {
            return Err(InstallError::new(
                Code::StateChanged,
                "AutoPacs source, artifact or install location changed; run plan again",
            ));
        }
        #[cfg(windows)]
        windows::verify_runtime(&artifact.runtime_requirements)?;
        let layout = Layout::new(selection.root);
        let register_user_path = std::env::var_os("AUTO_INSTALL_STATE_DIR").is_none()
            && self.profile == crate::service::default_state_dir();
        let (path, download, extra_note) = match task.op {
            Op::Install => {
                let (path, download) = archive::install(
                    &self.profile,
                    &layout,
                    artifact,
                    &selection.source,
                    register_user_path,
                    progress,
                )?;
                (path, download, None)
            }
            Op::Update => archive::update(
                &self.profile,
                &layout,
                artifact,
                &selection.source,
                register_user_path,
                progress,
            )?,
            Op::Uninstall => {
                return Err(InstallError::new(
                    Code::UnsupportedAction,
                    "AutoPacs does not support uninstall yet",
                ));
            }
        };
        let download = match download {
            auto_get_download::DownloadMode::Single => "one stream".to_owned(),
            auto_get_download::DownloadMode::Parallel { parts } => {
                format!("{parts} parallel ranges")
            }
        };
        let launcher = if cfg!(windows) {
            layout.bin().join(format!("{}.exe", artifact.id))
        } else {
            layout.bin().join(&artifact.id)
        };
        let stdout_tail = match (task.op, extra_note) {
            (Op::Update, Some(note)) => format!(
                "Updated to {} (previous version preserved for running processes and rollback). {note} AutoGet used {download}. Launcher: {}",
                path.display(),
                launcher.display()
            ),
            (Op::Update, None) => format!(
                "Updated to {} (previous version preserved for running processes and rollback). AutoGet used {download}. Downloaded ZIP removed. Launcher: {}",
                path.display(),
                launcher.display()
            ),
            _ => format!(
                "Installed to {}. AutoGet used {download}. Downloaded ZIP removed. Launcher: {}",
                path.display(),
                launcher.display()
            ),
        };
        Ok(ProcessOutcome {
            program: PROVIDER.into(),
            argv: vec![artifact.id.clone()],
            exit_code: Some(0),
            stdout_tail: Some(stdout_tail),
            stderr_tail: None,
        })
    }

    fn matches_destination(&self, resolution: &Resolution) -> Result<bool> {
        let selection = Self::selection(resolution)?;
        Ok(self.root()? == selection.root)
    }

    fn desired_met(&self, task: &Task, observed: &Observation) -> bool {
        match task.op {
            Op::Install | Op::Update => observed.installed.as_ref().is_some_and(|entry| {
                entry.package.package_id == task.target.package_id
                    && entry.package.source == task.target.source
                    && entry.version == task.target_version
            }),
            Op::Uninstall => observed.installed.is_none(),
        }
    }
}

pub fn rollback(profile: &Path, id: &str) -> Result<RollbackReceipt> {
    let layout = Layout::read(profile)?.map_or_else(|| default_root().map(Layout::new), Ok)?;
    archive::rollback(&layout, id)
}

#[cfg(all(test, windows, target_arch = "x86_64"))]
mod tests {
    use std::io::Write;

    use base64::prelude::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    use super::*;
    use crate::service::InstallService;

    #[test]
    fn v06_first_install_custom_root_with_spaces_persists_and_reuses() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let archives = dir.path().join("archives");
        let index_path = dir.path().join("index.json");
        let custom_root = dir.path().join("Custom Auto Root");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&archives).unwrap();

        let make_zip = |id: &str, version: &str| {
            let exe_bytes = fs::read(r"C:\Windows\System32\whoami.exe").unwrap();
            let exe_sha = hex::encode(digest(&SHA256, &exe_bytes));
            let commit = "0123456789abcdef0123456789abcdef01234567";
            let manifest = serde_json::to_vec(&json!({
                "app": id,
                "version": version,
                "source_revision": commit,
                "files": [{
                    "path": format!("{id}.exe"),
                    "bytes": exe_bytes.len() as u64,
                    "sha256": exe_sha,
                }],
            }))
            .unwrap();
            let filename = format!("{id}-{version}.zip");
            let path = archives.join(&filename);
            let mut writer = ZipWriter::new(fs::File::create(&path).unwrap());
            let opts = SimpleFileOptions::default();
            writer.start_file(format!("payload/{id}.exe"), opts).unwrap();
            writer.write_all(&exe_bytes).unwrap();
            writer
                .start_file("payload/resources/release-manifest.json", opts)
                .unwrap();
            writer.write_all(&manifest).unwrap();
            writer.finish().unwrap();
            let zip_bytes = fs::read(&path).unwrap();
            json!({
                "id": id,
                "title": id,
                "summary": "Custom root fixture",
                "version": version,
                "os": "windows",
                "arch": "x86_64",
                "source_commit": commit,
                "repository_url": "https://github.com/auto-stack/auto-scape",
                "release_url": format!("https://github.com/auto-stack/auto-scape/releases/tag/v{version}"),
                "url": format!("https://github.com/auto-stack/auto-scape/releases/download/v{version}/{filename}"),
                "bytes": zip_bytes.len() as u64,
                "sha256": hex::encode(digest(&SHA256, &zip_bytes)),
                "archive": "zip",
                "manifest_path": "payload/resources/release-manifest.json",
                "entrypoint": format!("payload/{id}.exe"),
                "runtime_requirements": [],
            })
        };

        let scape = make_zip("auto-scape", "0.1.0");
        let second = make_zip("second-app", "0.2.0");
        let payload = serde_json::to_vec(&json!({
            "schema": "auto-pacs-index/1",
            "channel": "stable",
            "sequence": 1,
            "expires_at": "2030-01-01T00:00:00Z",
            "artifacts": [scape, second],
        }))
        .unwrap();
        let signer = Ed25519KeyPair::from_seed_unchecked(&[91; 32]).unwrap();
        let envelope = serde_json::to_vec(&json!({
            "schema": "auto-pacs-index-envelope/1",
            "key_id": "custom-root-test",
            "payload_b64": BASE64_STANDARD.encode(&payload),
            "signature_b64": BASE64_STANDARD.encode(signer.sign(&payload).as_ref()),
        }))
        .unwrap();
        fs::write(&index_path, envelope).unwrap();
        let trust = serde_json::to_vec(&json!({
            "key_id": "custom-root-test",
            "public_key_b64": BASE64_STANDARD.encode(signer.public_key().as_ref()),
            "fixture_index": index_path,
            "fixture_archives": archives,
        }))
        .unwrap();
        fs::write(state.join("pacs-trust.json"), trust).unwrap();

        let service = InstallService::with_providers(
            &state,
            state.join("catalog.json"),
            vec![Box::new(PacsProvider::default())],
        )
        .unwrap();
        let plan = service
            .plan_at(
                &PlanRequest {
                    op: Op::Install,
                    id: "auto-scape".into(),
                    scope: None,
                },
                Some(&custom_root),
            )
            .unwrap();
        assert_eq!(
            plan.install_path.as_deref(),
            Some(custom_root.join("apps").join("auto-scape").as_path())
        );

        let receipt = service.submit(&plan.plan_id, None, true).unwrap();
        assert_eq!(receipt.state, Some(TaskState::Succeeded));
        assert_eq!(configured_root(&state).unwrap().as_deref(), Some(custom_root.as_path()));

        let inventory = service.inventory().unwrap();
        assert_eq!(inventory.entries.len(), 1);
        assert_eq!(inventory.entries[0].package.package_id, "auto-scape");
        assert_eq!(
            inventory.entries[0].install_path.as_deref(),
            Some(custom_root.join("apps").join("auto-scape").as_path())
        );
        assert!(custom_root.join("bin").join("auto-scape.exe").is_file());

        // Subsequent plan without explicit root reuses the saved custom root.
        let second_plan = service
            .plan(&PlanRequest {
                op: Op::Install,
                id: "second-app".into(),
                scope: None,
            })
            .unwrap();
        assert_eq!(
            second_plan.install_path.as_deref(),
            Some(custom_root.join("apps").join("second-app").as_path())
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    use base64::prelude::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    use super::*;
    use crate::service::InstallService;

    #[test]
    fn linux_pacs_install_and_managed_launch_executes_entrypoint() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let archives = dir.path().join("archives");
        let index_path = dir.path().join("index.json");
        let custom_root = dir.path().join("auto-root");
        let marker = dir.path().join("launched.txt");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&archives).unwrap();

        let id = "linux-demo";
        let version = "0.1.0";
        let script = format!("#!/bin/sh\necho ok > '{}'\n", marker.display());
        let exe_bytes = script.into_bytes();
        let exe_sha = hex::encode(digest(&SHA256, &exe_bytes));
        let commit = "0123456789abcdef0123456789abcdef01234567";
        let manifest = serde_json::to_vec(&json!({
            "app": id,
            "version": version,
            "source_revision": commit,
            "files": [{
                "path": id,
                "bytes": exe_bytes.len() as u64,
                "sha256": exe_sha,
            }],
        }))
        .unwrap();
        let filename = format!("{id}-{version}.zip");
        let zip_path = archives.join(&filename);
        let mut writer = ZipWriter::new(fs::File::create(&zip_path).unwrap());
        let opts = SimpleFileOptions::default();
        writer.start_file(format!("payload/{id}"), opts).unwrap();
        writer.write_all(&exe_bytes).unwrap();
        writer
            .start_file("payload/resources/release-manifest.json", opts)
            .unwrap();
        writer.write_all(&manifest).unwrap();
        writer.finish().unwrap();
        let zip_bytes = fs::read(&zip_path).unwrap();

        let payload = serde_json::to_vec(&json!({
            "schema": "auto-pacs-index/1",
            "channel": "stable",
            "sequence": 1,
            "expires_at": "2030-01-01T00:00:00Z",
            "artifacts": [{
                "id": id,
                "title": "Linux Demo",
                "summary": "Linux launch fixture",
                "version": version,
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
                "source_commit": commit,
                "url": format!("https://github.com/auto-stack/{id}/releases/download/v{version}/{filename}"),
                "bytes": zip_bytes.len() as u64,
                "sha256": hex::encode(digest(&SHA256, &zip_bytes)),
                "archive": "zip",
                "manifest_path": "payload/resources/release-manifest.json",
                "entrypoint": format!("payload/{id}"),
                "runtime_requirements": [],
            }],
        }))
        .unwrap();
        let signer = Ed25519KeyPair::from_seed_unchecked(&[93; 32]).unwrap();
        let envelope = serde_json::to_vec(&json!({
            "schema": "auto-pacs-index-envelope/1",
            "key_id": "linux-launch-test",
            "payload_b64": BASE64_STANDARD.encode(&payload),
            "signature_b64": BASE64_STANDARD.encode(signer.sign(&payload).as_ref()),
        }))
        .unwrap();
        fs::write(&index_path, envelope).unwrap();
        fs::write(
            state.join("pacs-trust.json"),
            serde_json::to_vec(&json!({
                "key_id": "linux-launch-test",
                "public_key_b64": BASE64_STANDARD.encode(signer.public_key().as_ref()),
                "fixture_index": index_path,
                "fixture_archives": archives,
            }))
            .unwrap(),
        )
        .unwrap();

        let service = InstallService::with_providers(
            &state,
            state.join("catalog.json"),
            vec![Box::new(PacsProvider::default())],
        )
        .unwrap();

        // Launching an uninstalled ID fails with UnknownId.
        let err = service.launch(id).unwrap_err();
        assert_eq!(err.code, Code::UnknownId);

        let plan = service
            .plan_at(
                &PlanRequest {
                    op: Op::Install,
                    id: id.into(),
                    scope: Some(Scope::User),
                },
                Some(&custom_root),
            )
            .unwrap();
        let receipt = service.submit(&plan.plan_id, None, true).unwrap();
        assert_eq!(receipt.state, Some(TaskState::Succeeded));
        assert!(custom_root.join("bin").join(id).is_file());
        assert!(custom_root
            .join("apps")
            .join(id)
            .join(super::launcher_target::TARGET_FILE)
            .is_file());

        let launched = service.launch(id).unwrap();
        assert_eq!(launched.package_id, id);
        assert!(launched.pid > 0);
        for _ in 0..40 {
            if marker.is_file() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(fs::read_to_string(&marker).unwrap().trim(), "ok");
    }

    #[test]
    fn v06_linux_custom_root_with_spaces_creates_launcher_and_reuses() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let archives = dir.path().join("archives");
        let index_path = dir.path().join("index.json");
        let custom_root = dir.path().join("Custom Auto Root");
        let outside = dir.path().join("outside cwd");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&archives).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let make_zip = |id: &str, version: &str| {
            let helper_bytes = b"#!/bin/sh\nprintf 'HELPER:%s\\n' \"$1\"\n".to_vec();
            let helper_sha = hex::encode(digest(&SHA256, &helper_bytes));
            let exe_bytes =
                b"#!/bin/sh\nDIR=$(CDPATH= cd -- \"$(dirname -- \"$0\")\" && pwd)\nexec \"$DIR/tools/helper\" \"$@\"\n".to_vec();
            let exe_sha = hex::encode(digest(&SHA256, &exe_bytes));
            let commit = "0123456789abcdef0123456789abcdef01234567";
            let manifest = serde_json::to_vec(&json!({
                "app": id,
                "version": version,
                "source_revision": commit,
                "files": [
                    {
                        "path": id,
                        "bytes": exe_bytes.len() as u64,
                        "sha256": exe_sha,
                    },
                    {
                        "path": "tools/helper",
                        "bytes": helper_bytes.len() as u64,
                        "sha256": helper_sha,
                    },
                ],
            }))
            .unwrap();
            let filename = format!("{id}-{version}.zip");
            let path = archives.join(&filename);
            let mut writer = ZipWriter::new(fs::File::create(&path).unwrap());
            let opts_exec = SimpleFileOptions::default().unix_permissions(0o100755);
            let opts_file = SimpleFileOptions::default().unix_permissions(0o100644);
            writer.start_file(format!("payload/{id}"), opts_file).unwrap();
            writer.write_all(&exe_bytes).unwrap();
            writer
                .start_file("payload/tools/helper", opts_exec)
                .unwrap();
            writer.write_all(&helper_bytes).unwrap();
            writer
                .start_file("payload/resources/release-manifest.json", opts_file)
                .unwrap();
            writer.write_all(&manifest).unwrap();
            writer.finish().unwrap();
            let zip_bytes = fs::read(&path).unwrap();
            json!({
                "id": id,
                "title": id,
                "summary": "Linux custom root fixture",
                "version": version,
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
                "source_commit": commit,
                "repository_url": "https://github.com/auto-stack/auto-scape",
                "release_url": format!("https://github.com/auto-stack/auto-scape/releases/tag/v{version}"),
                "url": format!("https://github.com/auto-stack/auto-scape/releases/download/v{version}/{filename}"),
                "bytes": zip_bytes.len() as u64,
                "sha256": hex::encode(digest(&SHA256, &zip_bytes)),
                "archive": "zip",
                "manifest_path": "payload/resources/release-manifest.json",
                "entrypoint": format!("payload/{id}"),
                "runtime_requirements": [],
            })
        };

        let first = make_zip("auto-scape", "0.1.0");
        let second = make_zip("second-app", "0.2.0");
        let payload = serde_json::to_vec(&json!({
            "schema": "auto-pacs-index/1",
            "channel": "stable",
            "sequence": 1,
            "expires_at": "2030-01-01T00:00:00Z",
            "artifacts": [first, second],
        }))
        .unwrap();
        let signer = Ed25519KeyPair::from_seed_unchecked(&[94; 32]).unwrap();
        let envelope = serde_json::to_vec(&json!({
            "schema": "auto-pacs-index-envelope/1",
            "key_id": "linux-custom-root-test",
            "payload_b64": BASE64_STANDARD.encode(&payload),
            "signature_b64": BASE64_STANDARD.encode(signer.sign(&payload).as_ref()),
        }))
        .unwrap();
        fs::write(&index_path, envelope).unwrap();
        fs::write(
            state.join("pacs-trust.json"),
            serde_json::to_vec(&json!({
                "key_id": "linux-custom-root-test",
                "public_key_b64": BASE64_STANDARD.encode(signer.public_key().as_ref()),
                "fixture_index": index_path,
                "fixture_archives": archives,
            }))
            .unwrap(),
        )
        .unwrap();

        let service = InstallService::with_providers(
            &state,
            state.join("catalog.json"),
            vec![Box::new(PacsProvider::default())],
        )
        .unwrap();
        let plan = service
            .plan_at(
                &PlanRequest {
                    op: Op::Install,
                    id: "auto-scape".into(),
                    scope: None,
                },
                Some(&custom_root),
            )
            .unwrap();
        assert_eq!(
            plan.install_path.as_deref(),
            Some(custom_root.join("apps").join("auto-scape").as_path())
        );

        let receipt = service.submit(&plan.plan_id, None, true).unwrap();
        assert_eq!(receipt.state, Some(TaskState::Succeeded));
        assert_eq!(
            configured_root(&state).unwrap().as_deref(),
            Some(custom_root.as_path())
        );

        let launcher = custom_root.join("bin").join("auto-scape");
        assert!(launcher.is_file());
        let helper = custom_root
            .join("apps")
            .join("auto-scape")
            .join("tools")
            .join("helper");
        assert_ne!(fs::metadata(&helper).unwrap().permissions().mode() & 0o111, 0);

        let output = std::process::Command::new(&launcher)
            .arg("arg-with-data")
            .current_dir(&outside)
            .output()
            .unwrap();
        assert!(output.status.success(), "launcher failed: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "HELPER:arg-with-data\n"
        );

        // Subsequent plan without explicit root reuses the saved custom root.
        let second_plan = service
            .plan(&PlanRequest {
                op: Op::Install,
                id: "second-app".into(),
                scope: None,
            })
            .unwrap();
        assert_eq!(
            second_plan.install_path.as_deref(),
            Some(custom_root.join("apps").join("second-app").as_path())
        );
    }

    #[test]
    fn linux_pacs_versioned_update_preserves_running_old_version_and_rolls_back() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let archives = dir.path().join("archives");
        let index_path = dir.path().join("index.json");
        let custom_root = dir.path().join("auto-root");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&archives).unwrap();

        let id = "update-demo";
        let commit = "0123456789abcdef0123456789abcdef01234567";
        let signer = Ed25519KeyPair::from_seed_unchecked(&[95; 32]).unwrap();

        let make_release = |version: &str| {
            let script = format!("#!/bin/sh\necho {version}\n");
            let exe_bytes = script.into_bytes();
            let exe_sha = hex::encode(digest(&SHA256, &exe_bytes));
            let manifest = serde_json::to_vec(&json!({
                "app": id,
                "version": version,
                "source_revision": commit,
                "files": [{
                    "path": id,
                    "bytes": exe_bytes.len() as u64,
                    "sha256": exe_sha,
                }],
            }))
            .unwrap();
            let filename = format!("{id}-{version}.zip");
            let zip_path = archives.join(&filename);
            let mut writer = ZipWriter::new(fs::File::create(&zip_path).unwrap());
            let opts = SimpleFileOptions::default().unix_permissions(0o100755);
            writer.start_file(format!("payload/{id}"), opts).unwrap();
            writer.write_all(&exe_bytes).unwrap();
            writer
                .start_file("payload/resources/release-manifest.json", SimpleFileOptions::default())
                .unwrap();
            writer.write_all(&manifest).unwrap();
            writer.finish().unwrap();
            let zip_bytes = fs::read(&zip_path).unwrap();
            json!({
                "id": id,
                "title": "Update Demo",
                "summary": "Versioned update fixture",
                "version": version,
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
                "source_commit": commit,
                "url": format!("https://github.com/auto-stack/{id}/releases/download/v{version}/{filename}"),
                "bytes": zip_bytes.len() as u64,
                "sha256": hex::encode(digest(&SHA256, &zip_bytes)),
                "archive": "zip",
                "manifest_path": "payload/resources/release-manifest.json",
                "entrypoint": format!("payload/{id}"),
                "runtime_requirements": [],
            })
        };

        let write_index = |sequence: u64, artifact: serde_json::Value| {
            let payload = serde_json::to_vec(&json!({
                "schema": "auto-pacs-index/1",
                "channel": "stable",
                "sequence": sequence,
                "expires_at": "2030-01-01T00:00:00Z",
                "artifacts": [artifact],
            }))
            .unwrap();
            let envelope = serde_json::to_vec(&json!({
                "schema": "auto-pacs-index-envelope/1",
                "key_id": "update-test",
                "payload_b64": BASE64_STANDARD.encode(&payload),
                "signature_b64": BASE64_STANDARD.encode(signer.sign(&payload).as_ref()),
            }))
            .unwrap();
            fs::write(&index_path, envelope).unwrap();
        };

        fs::write(
            state.join("pacs-trust.json"),
            serde_json::to_vec(&json!({
                "key_id": "update-test",
                "public_key_b64": BASE64_STANDARD.encode(signer.public_key().as_ref()),
                "fixture_index": index_path,
                "fixture_archives": archives,
            }))
            .unwrap(),
        )
        .unwrap();

        let service = InstallService::with_providers(
            &state,
            state.join("catalog.json"),
            vec![Box::new(PacsProvider::default())],
        )
        .unwrap();

        // 1. Install v1.0.0
        let v1 = make_release("1.0.0");
        write_index(1, v1);
        let plan1 = service
            .plan_at(
                &PlanRequest {
                    op: Op::Install,
                    id: id.into(),
                    scope: Some(Scope::User),
                },
                Some(&custom_root),
            )
            .unwrap();
        let rec1 = service.submit(&plan1.plan_id, None, true).unwrap();
        assert_eq!(rec1.state, Some(TaskState::Succeeded));

        let launcher = custom_root.join("bin").join(id);
        let out1 = std::process::Command::new(&launcher).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out1.stdout).trim(), "1.0.0");

        // Same-version catalog_view must NOT expose Op::Update (only Op::Uninstall).
        let cat1 = service.catalog_view("").unwrap();
        assert_eq!(cat1.entries[0].actions, vec![Op::Uninstall]);

        // Same-version update plan must be refused.
        assert_eq!(
            service
                .plan(&PlanRequest {
                    op: Op::Update,
                    id: id.into(),
                    scope: Some(Scope::User),
                })
                .unwrap_err()
                .code,
            Code::UnsupportedAction
        );

        // Keep an open handle to the old flat binary (simulates running v1.0.0).
        let old_exe_path = custom_root.join("apps").join(id).join(id);
        let old_bytes_before = fs::read(&old_exe_path).unwrap();

        // 2. Advance signed index to v1.1.0
        let v2 = make_release("1.1.0");
        write_index(2, v2);
        let cat2 = service.catalog_view("").unwrap();
        assert_eq!(cat2.entries[0].actions, vec![Op::Update, Op::Uninstall]);

        let plan2 = service
            .plan(&PlanRequest {
                op: Op::Update,
                id: id.into(),
                scope: Some(Scope::User),
            })
            .unwrap();
        assert_eq!(plan2.op, Op::Update);
        assert_eq!(plan2.current_version.as_deref(), Some("1.0.0"));
        assert_eq!(plan2.target_version.as_deref(), Some("1.1.0"));
        let rec2 = service.submit(&plan2.plan_id, None, true).unwrap();
        assert_eq!(rec2.state, Some(TaskState::Succeeded));

        // Old v1.0.0 file must remain untouched and intact.
        assert_eq!(fs::read(&old_exe_path).unwrap(), old_bytes_before);

        // Launcher now runs v1.1.0.
        let out2 = std::process::Command::new(&launcher).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out2.stdout).trim(), "1.1.0");

        let inv2 = service.inventory().unwrap();
        assert_eq!(inv2.entries[0].version.as_deref(), Some("1.1.0"));
        assert_eq!(inv2.entries[0].previous_version.as_deref(), Some("1.0.0"));

        // Catalog must stop advertising update once at v1.1.0 (only Op::Uninstall remains).
        let cat3 = service.catalog_view("").unwrap();
        assert_eq!(cat3.entries[0].actions, vec![Op::Uninstall]);

        // 3. Roll back to v1.0.0
        let rb = service.rollback(id).unwrap();
        assert_eq!(rb.from_version, "1.1.0");
        assert_eq!(rb.to_version, "1.0.0");
        let out_rb = std::process::Command::new(&launcher).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out_rb.stdout).trim(), "1.0.0");
        let inv_rb = service.inventory().unwrap();
        assert_eq!(inv_rb.entries[0].version.as_deref(), Some("1.0.0"));
        assert_eq!(inv_rb.entries[0].previous_version.as_deref(), Some("1.1.0"));

        // 4. Re-update 1.0.0 -> 1.1.0 (verifies existing versions/1.1.0 handling)
        let cat4 = service.catalog_view("").unwrap();
        assert_eq!(cat4.entries[0].actions, vec![Op::Update, Op::Uninstall]);
        let plan3 = service
            .plan(&PlanRequest {
                op: Op::Update,
                id: id.into(),
                scope: Some(Scope::User),
            })
            .unwrap();
        let rec3 = service.submit(&plan3.plan_id, None, true).unwrap();
        assert_eq!(rec3.state, Some(TaskState::Succeeded));
        let out3 = std::process::Command::new(&launcher).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out3.stdout).trim(), "1.1.0");
    }

    fn build_zip_with_filemap(
        archives: &Path,
        id: &str,
        version: &str,
        exe_bytes: &[u8],
        asset_bytes: &[u8],
    ) -> serde_json::Value {
        use std::io::Read as _;
        let commit = "0123456789abcdef0123456789abcdef01234567";
        let exe_sha = hex::encode(digest(&SHA256, exe_bytes));
        let asset_sha = hex::encode(digest(&SHA256, asset_bytes));
        let manifest = serde_json::to_vec(&json!({
            "app": id,
            "version": version,
            "source_revision": commit,
            "files": [
                { "path": "assets/big.bin", "bytes": asset_bytes.len() as u64, "sha256": asset_sha },
                { "path": id, "bytes": exe_bytes.len() as u64, "sha256": exe_sha },
            ],
        }))
        .unwrap();
        let manifest_sha = hex::encode(digest(&SHA256, &manifest));

        let filename = format!("{id}-{version}.zip");
        let zip_path = archives.join(&filename);
        let mut writer = ZipWriter::new(fs::File::create(&zip_path).unwrap());
        let opts_exec = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o100755);
        let opts_file = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o100644);
        writer
            .start_file("payload/assets/big.bin", opts_file)
            .unwrap();
        writer.write_all(asset_bytes).unwrap();
        writer.start_file(format!("payload/{id}"), opts_exec).unwrap();
        writer.write_all(exe_bytes).unwrap();
        writer
            .start_file("payload/resources/release-manifest.json", opts_file)
            .unwrap();
        writer.write_all(&manifest).unwrap();
        writer.finish().unwrap();

        let zip_bytes = fs::read(&zip_path).unwrap();
        let zip_sha = hex::encode(digest(&SHA256, &zip_bytes));

        let mut reader = zip::ZipArchive::new(fs::File::open(&zip_path).unwrap()).unwrap();
        let mut fm_entries = Vec::new();
        for i in 0..reader.len() {
            let mut e = reader.by_index(i).unwrap();
            let name = e.name().to_owned();
            let data_offset = e.data_start();
            let compressed_size = e.compressed_size();
            let uncompressed_size = e.size();
            let crc = e.crc32();
            let unix_mode = e.unix_mode();
            let mut raw = Vec::new();
            e.read_to_end(&mut raw).unwrap();
            let sha = if name.ends_with("release-manifest.json") {
                manifest_sha.clone()
            } else if name.ends_with("big.bin") {
                asset_sha.clone()
            } else {
                exe_sha.clone()
            };
            let _ = raw;
            fm_entries.push(json!({
                "path": name,
                "data_offset": data_offset,
                "compressed_size": compressed_size,
                "uncompressed_size": uncompressed_size,
                "method": 8,
                "crc32": crc,
                "sha256": sha,
                "unix_mode": unix_mode.unwrap_or(0o100644),
            }));
        }
        let fm_bytes = serde_json::to_vec(&json!({
            "schema": "auto-pacs-filemap/1",
            "zip_name": filename,
            "zip_bytes": zip_bytes.len() as u64,
            "zip_sha256": zip_sha,
            "entries": fm_entries,
        }))
        .unwrap();
        let fm_name = format!("{filename}.filemap.json");
        fs::write(archives.join(&fm_name), &fm_bytes).unwrap();
        let fm_sha = hex::encode(digest(&SHA256, &fm_bytes));
        let url = format!("https://github.com/auto-stack/{id}/releases/download/v{version}/{filename}");
        json!({
            "id": id,
            "title": "Incremental Demo",
            "summary": "Range incremental update fixture",
            "version": version,
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "source_commit": commit,
            "url": url,
            "bytes": zip_bytes.len() as u64,
            "sha256": zip_sha,
            "archive": "zip",
            "manifest_path": "payload/resources/release-manifest.json",
            "entrypoint": format!("payload/{id}"),
            "filemap_url": format!("{url}.filemap.json"),
            "filemap_sha256": fm_sha,
            "runtime_requirements": [],
        })
    }

    fn spawn_range_server(
        archives: PathBuf,
        fail_range_status: Option<u16>,
    ) -> (
        u16,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        std::thread::JoinHandle<()>,
    ) {
        use std::io::Read as _;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::Arc;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let bytes_sent = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let bs = Arc::clone(&bytes_sent);
        let st = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !st.load(Ordering::SeqCst) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let Ok(n) = stream.read(&mut buf) else {
                    continue;
                };
                if n == 0 {
                    continue;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let target = first_line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/")
                    .trim_start_matches('/');
                let range_hdr = req.lines().find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    if k.trim().eq_ignore_ascii_case("range") {
                        Some(v.trim().to_string())
                    } else {
                        None
                    }
                });
                let path = archives.join(target);
                let Ok(data) = fs::read(&path) else {
                    let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                };
                if let Some(range) = range_hdr {
                    if let Some(code) = fail_range_status {
                        let resp = format!("HTTP/1.1 {code} Range Disabled\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        let _ = stream.write_all(resp.as_bytes());
                        continue;
                    }
                    let spec = range.strip_prefix("bytes=").unwrap_or("");
                    let (s, e) = spec.split_once('-').unwrap();
                    let start: usize = s.parse().unwrap();
                    let end: usize = e.parse().unwrap();
                    let slice = &data[start..=end];
                    bs.fetch_add(slice.len(), Ordering::SeqCst);
                    let hdr = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        data.len(),
                        slice.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(slice);
                } else {
                    bs.fetch_add(data.len(), Ordering::SeqCst);
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        data.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(&data);
                }
            }
        });
        (port, bytes_sent, stop, handle)
    }

    fn make_incompressible_asset(len: usize) -> Vec<u8> {
        // Simple deterministic xorshift32 so deflate cannot shrink the asset artificially.
        let mut x: u32 = 0x1234_5678;
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            out.push((x & 0xff) as u8);
        }
        out
    }

    #[test]
    fn linux_pacs_incremental_range_update_reuses_unchanged_assets() {
        use std::sync::atomic::Ordering;
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let archives = dir.path().join("archives");
        let index_path = dir.path().join("index.json");
        let custom_root = dir.path().join("auto-root");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&archives).unwrap();

        let id = "inc-demo";
        let asset = make_incompressible_asset(256 * 1024);
        let asset_sha = hex::encode(digest(&SHA256, &asset));
        let v1_art = build_zip_with_filemap(&archives, id, "1.0.0", b"#!/bin/sh\necho v1.0.0\n", &asset);
        let v2_art = build_zip_with_filemap(&archives, id, "1.1.0", b"#!/bin/sh\necho v1.1.0\n", &asset);
        let v2_zip_len = v2_art["bytes"].as_u64().unwrap() as usize;

        let (port, bytes_sent, stop, server) = spawn_range_server(archives.clone(), None);
        let signer = Ed25519KeyPair::from_seed_unchecked(&[96; 32]).unwrap();
        let write_index = |seq: u64, art: serde_json::Value| {
            let payload = serde_json::to_vec(&json!({
                "schema": "auto-pacs-index/1",
                "channel": "stable",
                "sequence": seq,
                "expires_at": "2030-01-01T00:00:00Z",
                "artifacts": [art],
            }))
            .unwrap();
            let env = serde_json::to_vec(&json!({
                "schema": "auto-pacs-index-envelope/1",
                "key_id": "inc-test",
                "payload_b64": BASE64_STANDARD.encode(&payload),
                "signature_b64": BASE64_STANDARD.encode(signer.sign(&payload).as_ref()),
            }))
            .unwrap();
            fs::write(&index_path, env).unwrap();
        };

        fs::write(
            state.join("pacs-trust.json"),
            serde_json::to_vec(&json!({
                "key_id": "inc-test",
                "public_key_b64": BASE64_STANDARD.encode(signer.public_key().as_ref()),
                "fixture_index": index_path,
                "fixture_archives": archives,
                "fixture_base_url": format!("http://127.0.0.1:{port}"),
            }))
            .unwrap(),
        )
        .unwrap();

        let service = InstallService::with_providers(
            &state,
            state.join("catalog.json"),
            vec![Box::new(PacsProvider::default())],
        )
        .unwrap();

        write_index(1, v1_art);
        let p1 = service
            .plan_at(
                &PlanRequest { op: Op::Install, id: id.into(), scope: Some(Scope::User) },
                Some(&custom_root),
            )
            .unwrap();
        assert_eq!(service.submit(&p1.plan_id, None, true).unwrap().state, Some(TaskState::Succeeded));

        // Reset wire counter before v1.1.0 incremental update.
        bytes_sent.store(0, Ordering::SeqCst);
        write_index(2, v2_art);
        let p2 = service
            .plan(&PlanRequest { op: Op::Update, id: id.into(), scope: Some(Scope::User) })
            .unwrap();
        let r2 = service.submit(&p2.plan_id, None, true).unwrap();
        assert_eq!(r2.state, Some(TaskState::Succeeded));
        let sent = bytes_sent.load(Ordering::SeqCst);

        stop.store(true, Ordering::SeqCst);
        server.join().unwrap();

        assert!(
            sent < v2_zip_len / 4,
            "expected incremental bytes {sent} < 25% of full zip {v2_zip_len}"
        );
        let new_asset = custom_root
            .join("apps")
            .join(id)
            .join("versions")
            .join("1.1.0")
            .join("assets")
            .join("big.bin");
        assert!(!fs::symlink_metadata(&new_asset).unwrap().file_type().is_symlink());
        assert_eq!(hex::encode(digest(&SHA256, &fs::read(&new_asset).unwrap())), asset_sha);

        let task = service.task(&r2.task_id).unwrap();
        let stdout = task.outcome.unwrap().stdout_tail.unwrap();
        assert!(stdout.contains("Incremental update reused 1 files"), "{stdout}");

        let out = std::process::Command::new(custom_root.join("bin").join(id))
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "v1.1.0");
    }

    #[test]
    fn linux_pacs_incremental_update_re_fetches_corrupted_local_file() {
        use std::sync::atomic::Ordering;
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let archives = dir.path().join("archives");
        let index_path = dir.path().join("index.json");
        let custom_root = dir.path().join("auto-root");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&archives).unwrap();

        let id = "inc-corrupt";
        let asset = make_incompressible_asset(128 * 1024);
        let asset_sha = hex::encode(digest(&SHA256, &asset));
        let v1_art = build_zip_with_filemap(&archives, id, "1.0.0", b"#!/bin/sh\necho v1.0.0\n", &asset);
        let v2_art = build_zip_with_filemap(&archives, id, "1.1.0", b"#!/bin/sh\necho v1.1.0\n", &asset);

        let (port, _bytes_sent, stop, server) = spawn_range_server(archives.clone(), None);
        let signer = Ed25519KeyPair::from_seed_unchecked(&[97; 32]).unwrap();
        let write_index = |seq: u64, art: serde_json::Value| {
            let payload = serde_json::to_vec(&json!({
                "schema": "auto-pacs-index/1",
                "channel": "stable",
                "sequence": seq,
                "expires_at": "2030-01-01T00:00:00Z",
                "artifacts": [art],
            }))
            .unwrap();
            let env = serde_json::to_vec(&json!({
                "schema": "auto-pacs-index-envelope/1",
                "key_id": "inc-corrupt-test",
                "payload_b64": BASE64_STANDARD.encode(&payload),
                "signature_b64": BASE64_STANDARD.encode(signer.sign(&payload).as_ref()),
            }))
            .unwrap();
            fs::write(&index_path, env).unwrap();
        };

        fs::write(
            state.join("pacs-trust.json"),
            serde_json::to_vec(&json!({
                "key_id": "inc-corrupt-test",
                "public_key_b64": BASE64_STANDARD.encode(signer.public_key().as_ref()),
                "fixture_index": index_path,
                "fixture_archives": archives,
                "fixture_base_url": format!("http://127.0.0.1:{port}"),
            }))
            .unwrap(),
        )
        .unwrap();

        let service = InstallService::with_providers(
            &state,
            state.join("catalog.json"),
            vec![Box::new(PacsProvider::default())],
        )
        .unwrap();

        write_index(1, v1_art);
        let p1 = service
            .plan_at(
                &PlanRequest { op: Op::Install, id: id.into(), scope: Some(Scope::User) },
                Some(&custom_root),
            )
            .unwrap();
        assert_eq!(service.submit(&p1.plan_id, None, true).unwrap().state, Some(TaskState::Succeeded));

        // Corrupt local v1.0.0 asset before update.
        fs::write(custom_root.join("apps").join(id).join("assets").join("big.bin"), b"corrupted!").unwrap();

        write_index(2, v2_art);
        let p2 = service
            .plan(&PlanRequest { op: Op::Update, id: id.into(), scope: Some(Scope::User) })
            .unwrap();
        let r2 = service.submit(&p2.plan_id, None, true).unwrap();
        assert_eq!(r2.state, Some(TaskState::Succeeded));

        stop.store(true, Ordering::SeqCst);
        server.join().unwrap();

        let new_asset = custom_root
            .join("apps")
            .join(id)
            .join("versions")
            .join("1.1.0")
            .join("assets")
            .join("big.bin");
        assert_eq!(hex::encode(digest(&SHA256, &fs::read(&new_asset).unwrap())), asset_sha);
        let task = service.task(&r2.task_id).unwrap();
        let stdout = task.outcome.unwrap().stdout_tail.unwrap();
        assert!(stdout.contains("reused 0 files"), "{stdout}");
    }

    #[test]
    fn linux_pacs_incremental_update_falls_back_to_full_zip_when_range_fails() {
        use std::sync::atomic::Ordering;
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let archives = dir.path().join("archives");
        let index_path = dir.path().join("index.json");
        let custom_root = dir.path().join("auto-root");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&archives).unwrap();

        let id = "inc-fallback";
        let asset = make_incompressible_asset(64 * 1024);
        let asset_sha = hex::encode(digest(&SHA256, &asset));
        let v1_art = build_zip_with_filemap(&archives, id, "1.0.0", b"#!/bin/sh\necho v1.0.0\n", &asset);
        let v2_art = build_zip_with_filemap(&archives, id, "1.1.0", b"#!/bin/sh\necho v1.1.0\n", &asset);

        // Return HTTP 500 on every Range request to force transparent full-ZIP fallback.
        let (port, _bytes_sent, stop, server) = spawn_range_server(archives.clone(), Some(500));
        let signer = Ed25519KeyPair::from_seed_unchecked(&[98; 32]).unwrap();
        let write_index = |seq: u64, art: serde_json::Value| {
            let payload = serde_json::to_vec(&json!({
                "schema": "auto-pacs-index/1",
                "channel": "stable",
                "sequence": seq,
                "expires_at": "2030-01-01T00:00:00Z",
                "artifacts": [art],
            }))
            .unwrap();
            let env = serde_json::to_vec(&json!({
                "schema": "auto-pacs-index-envelope/1",
                "key_id": "inc-fallback-test",
                "payload_b64": BASE64_STANDARD.encode(&payload),
                "signature_b64": BASE64_STANDARD.encode(signer.sign(&payload).as_ref()),
            }))
            .unwrap();
            fs::write(&index_path, env).unwrap();
        };

        fs::write(
            state.join("pacs-trust.json"),
            serde_json::to_vec(&json!({
                "key_id": "inc-fallback-test",
                "public_key_b64": BASE64_STANDARD.encode(signer.public_key().as_ref()),
                "fixture_index": index_path,
                "fixture_archives": archives,
                "fixture_base_url": format!("http://127.0.0.1:{port}"),
            }))
            .unwrap(),
        )
        .unwrap();

        let service = InstallService::with_providers(
            &state,
            state.join("catalog.json"),
            vec![Box::new(PacsProvider::default())],
        )
        .unwrap();

        write_index(1, v1_art);
        let p1 = service
            .plan_at(
                &PlanRequest { op: Op::Install, id: id.into(), scope: Some(Scope::User) },
                Some(&custom_root),
            )
            .unwrap();
        assert_eq!(service.submit(&p1.plan_id, None, true).unwrap().state, Some(TaskState::Succeeded));

        write_index(2, v2_art);
        let p2 = service
            .plan(&PlanRequest { op: Op::Update, id: id.into(), scope: Some(Scope::User) })
            .unwrap();
        let r2 = service.submit(&p2.plan_id, None, true).unwrap();
        assert_eq!(r2.state, Some(TaskState::Succeeded));

        stop.store(true, Ordering::SeqCst);
        server.join().unwrap();

        let new_asset = custom_root
            .join("apps")
            .join(id)
            .join("versions")
            .join("1.1.0")
            .join("assets")
            .join("big.bin");
        assert_eq!(hex::encode(digest(&SHA256, &fs::read(&new_asset).unwrap())), asset_sha);
        let task = service.task(&r2.task_id).unwrap();
        let stdout = task.outcome.unwrap().stdout_tail.unwrap();
        assert!(stdout.contains("Downloaded ZIP removed"), "{stdout}");
    }

    #[test]
    fn linux_pacs_uninstall_removes_app_and_launcher_while_preserving_user_data() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let archives = dir.path().join("archives");
        let index_path = dir.path().join("index.json");
        let custom_root = dir.path().join("auto-root");
        let user_data_file = dir.path().join("user-config").join("prefs.json");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&archives).unwrap();
        fs::create_dir_all(user_data_file.parent().unwrap()).unwrap();
        fs::write(&user_data_file, r#"{"theme":"dark"}"#).unwrap();

        let id = "uninstall-demo";
        let art = build_zip_with_filemap(
            &archives,
            id,
            "1.0.0",
            b"#!/bin/sh\necho ok\n",
            b"asset-data",
        );
        let signer = Ed25519KeyPair::from_seed_unchecked(&[99; 32]).unwrap();
        let payload = serde_json::to_vec(&json!({
            "schema": "auto-pacs-index/1",
            "channel": "stable",
            "sequence": 1,
            "expires_at": "2030-01-01T00:00:00Z",
            "artifacts": [art],
        }))
        .unwrap();
        let env = serde_json::to_vec(&json!({
            "schema": "auto-pacs-index-envelope/1",
            "key_id": "uninstall-test",
            "payload_b64": BASE64_STANDARD.encode(&payload),
            "signature_b64": BASE64_STANDARD.encode(signer.sign(&payload).as_ref()),
        }))
        .unwrap();
        fs::write(&index_path, env).unwrap();
        fs::write(
            state.join("pacs-trust.json"),
            serde_json::to_vec(&json!({
                "key_id": "uninstall-test",
                "public_key_b64": BASE64_STANDARD.encode(signer.public_key().as_ref()),
                "fixture_index": index_path,
                "fixture_archives": archives,
            }))
            .unwrap(),
        )
        .unwrap();

        let service = InstallService::with_providers(
            &state,
            state.join("catalog.json"),
            vec![Box::new(PacsProvider::default())],
        )
        .unwrap();
        let p1 = service
            .plan_at(
                &PlanRequest { op: Op::Install, id: id.into(), scope: Some(Scope::User) },
                Some(&custom_root),
            )
            .unwrap();
        assert_eq!(service.submit(&p1.plan_id, None, true).unwrap().state, Some(TaskState::Succeeded));
        assert!(custom_root.join("apps").join(id).is_dir());
        assert!(custom_root.join("bin").join(id).is_file());
        let desktop_file = custom_root
            .join("applications")
            .join(format!("auto-pacs-{id}.desktop"));
        assert!(desktop_file.is_file());

        let p_un = service
            .plan(&PlanRequest { op: Op::Uninstall, id: id.into(), scope: Some(Scope::User) })
            .unwrap();
        assert_eq!(p_un.op, Op::Uninstall);
        let r_un = service.submit(&p_un.plan_id, None, true).unwrap();
        assert_eq!(r_un.state, Some(TaskState::Succeeded));

        assert!(!custom_root.join("apps").join(id).exists());
        assert!(!custom_root.join("bin").join(id).exists());
        assert!(!desktop_file.exists());
        assert_eq!(fs::read_to_string(&user_data_file).unwrap(), r#"{"theme":"dark"}"#);
        assert!(service.inventory().unwrap().entries.is_empty());
    }

    fn build_zstpatch_fixture(
        archives: &Path,
        id: &str,
        from_version: &str,
        old_exe: &[u8],
        new_version: &str,
        new_exe: &[u8],
        asset: &[u8],
    ) -> serde_json::Value {
        let mut art = build_zip_with_filemap(archives, id, new_version, new_exe, asset);
        let dir = archives.join(".patch-tmp");
        fs::create_dir_all(&dir).unwrap();
        let old_path = dir.join("old.bin");
        let new_path = dir.join("new.bin");
        let patch_name = format!("{id}-{new_version}-from-{from_version}.zstpatch");
        let patch_path = archives.join(&patch_name);
        fs::write(&old_path, old_exe).unwrap();
        fs::write(&new_path, new_exe).unwrap();
        let status = std::process::Command::new("zstd")
            .arg(format!("--patch-from={}", old_path.display()))
            .arg("-19")
            .arg("--long=27")
            .arg(&new_path)
            .arg("-o")
            .arg(&patch_path)
            .arg("--force")
            .arg("--quiet")
            .status()
            .expect("zstd CLI required for binary patch test");
        assert!(status.success(), "zstd --patch-from failed");
        let _ = fs::remove_dir_all(&dir);
        let patch_bytes = fs::read(&patch_path).unwrap();
        art["patches"] = json!([{
            "from_version": from_version,
            "from_sha256": hex::encode(digest(&SHA256, old_exe)),
            "target_path": format!("payload/{id}"),
            "target_sha256": hex::encode(digest(&SHA256, new_exe)),
            "target_bytes": new_exe.len() as u64,
            "url": format!("https://github.com/auto-stack/{id}/releases/download/v{new_version}/{patch_name}"),
            "bytes": patch_bytes.len() as u64,
            "sha256": hex::encode(digest(&SHA256, &patch_bytes)),
        }]);
        art
    }

    #[test]
    fn linux_pacs_zstd_binary_patch_update_drastically_reduces_download() {
        use std::sync::atomic::Ordering;
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let archives = dir.path().join("archives");
        let index_path = dir.path().join("index.json");
        let custom_root = dir.path().join("auto-root");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&archives).unwrap();

        let id = "patch-demo";
        let old_exe = make_incompressible_asset(1024 * 1024);
        let mut new_exe = old_exe.clone();
        // Mutate ~1% of the 1 MiB incompressible binary.
        for b in &mut new_exe[400_000..410_000] {
            *b ^= 0x5a;
        }
        let new_exe_sha = hex::encode(digest(&SHA256, &new_exe));
        let asset = b"shared-static-asset";

        let v1_art = build_zip_with_filemap(&archives, id, "1.0.0", &old_exe, asset);
        let v2_art = build_zstpatch_fixture(&archives, id, "1.0.0", &old_exe, "1.1.0", &new_exe, asset);
        let v2_zip_len = v2_art["bytes"].as_u64().unwrap() as usize;

        let (port, bytes_sent, stop, server) = spawn_range_server(archives.clone(), None);
        let signer = Ed25519KeyPair::from_seed_unchecked(&[101; 32]).unwrap();
        let write_index = |seq: u64, art: serde_json::Value| {
            let payload = serde_json::to_vec(&json!({
                "schema": "auto-pacs-index/1",
                "channel": "stable",
                "sequence": seq,
                "expires_at": "2030-01-01T00:00:00Z",
                "artifacts": [art],
            }))
            .unwrap();
            let env = serde_json::to_vec(&json!({
                "schema": "auto-pacs-index-envelope/1",
                "key_id": "patch-test",
                "payload_b64": BASE64_STANDARD.encode(&payload),
                "signature_b64": BASE64_STANDARD.encode(signer.sign(&payload).as_ref()),
            }))
            .unwrap();
            fs::write(&index_path, env).unwrap();
        };

        fs::write(
            state.join("pacs-trust.json"),
            serde_json::to_vec(&json!({
                "key_id": "patch-test",
                "public_key_b64": BASE64_STANDARD.encode(signer.public_key().as_ref()),
                "fixture_index": index_path,
                "fixture_archives": archives,
                "fixture_base_url": format!("http://127.0.0.1:{port}"),
            }))
            .unwrap(),
        )
        .unwrap();

        let service = InstallService::with_providers(
            &state,
            state.join("catalog.json"),
            vec![Box::new(PacsProvider::default())],
        )
        .unwrap();

        write_index(1, v1_art);
        let p1 = service
            .plan_at(
                &PlanRequest { op: Op::Install, id: id.into(), scope: Some(Scope::User) },
                Some(&custom_root),
            )
            .unwrap();
        assert_eq!(service.submit(&p1.plan_id, None, true).unwrap().state, Some(TaskState::Succeeded));

        bytes_sent.store(0, Ordering::SeqCst);
        write_index(2, v2_art);
        let p2 = service
            .plan(&PlanRequest { op: Op::Update, id: id.into(), scope: Some(Scope::User) })
            .unwrap();
        let r2 = service.submit(&p2.plan_id, None, true).unwrap();
        assert_eq!(r2.state, Some(TaskState::Succeeded));
        let sent = bytes_sent.load(Ordering::SeqCst);

        stop.store(true, Ordering::SeqCst);
        server.join().unwrap();

        assert!(
            sent < v2_zip_len * 15 / 100,
            "expected zstd patch wire bytes {sent} < 15% of full zip {v2_zip_len}"
        );
        let updated_exe = custom_root
            .join("apps")
            .join(id)
            .join("versions")
            .join("1.1.0")
            .join(id);
        assert_eq!(hex::encode(digest(&SHA256, &fs::read(&updated_exe).unwrap())), new_exe_sha);
        let stdout = service.task(&r2.task_id).unwrap().outcome.unwrap().stdout_tail.unwrap();
        assert!(stdout.contains("patched 1 files"), "{stdout}");
    }

    #[test]
    fn linux_pacs_corrupted_zstd_patch_falls_back_cleanly() {
        use std::sync::atomic::Ordering;
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let archives = dir.path().join("archives");
        let index_path = dir.path().join("index.json");
        let custom_root = dir.path().join("auto-root");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&archives).unwrap();

        let id = "patch-fallback";
        let old_exe = make_incompressible_asset(256 * 1024);
        let mut new_exe = old_exe.clone();
        for b in &mut new_exe[100_000..104_096] {
            *b ^= 0xc3;
        }
        let new_exe_sha = hex::encode(digest(&SHA256, &new_exe));
        let asset = b"shared-static-asset";

        let v1_art = build_zip_with_filemap(&archives, id, "1.0.0", &old_exe, asset);
        let v2_art = build_zstpatch_fixture(&archives, id, "1.0.0", &old_exe, "1.1.0", &new_exe, asset);

        // Corrupt the .zstpatch file on disk after indexing so SHA-256 verification fails.
        let patch_path = archives.join(format!("{id}-1.1.0-from-1.0.0.zstpatch"));
        let mut raw_patch = fs::read(&patch_path).unwrap();
        raw_patch[0] ^= 0xff;
        fs::write(&patch_path, raw_patch).unwrap();

        let (port, _bytes_sent, stop, server) = spawn_range_server(archives.clone(), None);
        let signer = Ed25519KeyPair::from_seed_unchecked(&[102; 32]).unwrap();
        let write_index = |seq: u64, art: serde_json::Value| {
            let payload = serde_json::to_vec(&json!({
                "schema": "auto-pacs-index/1",
                "channel": "stable",
                "sequence": seq,
                "expires_at": "2030-01-01T00:00:00Z",
                "artifacts": [art],
            }))
            .unwrap();
            let env = serde_json::to_vec(&json!({
                "schema": "auto-pacs-index-envelope/1",
                "key_id": "patch-fb-test",
                "payload_b64": BASE64_STANDARD.encode(&payload),
                "signature_b64": BASE64_STANDARD.encode(signer.sign(&payload).as_ref()),
            }))
            .unwrap();
            fs::write(&index_path, env).unwrap();
        };

        fs::write(
            state.join("pacs-trust.json"),
            serde_json::to_vec(&json!({
                "key_id": "patch-fb-test",
                "public_key_b64": BASE64_STANDARD.encode(signer.public_key().as_ref()),
                "fixture_index": index_path,
                "fixture_archives": archives,
                "fixture_base_url": format!("http://127.0.0.1:{port}"),
            }))
            .unwrap(),
        )
        .unwrap();

        let service = InstallService::with_providers(
            &state,
            state.join("catalog.json"),
            vec![Box::new(PacsProvider::default())],
        )
        .unwrap();

        write_index(1, v1_art);
        let p1 = service
            .plan_at(
                &PlanRequest { op: Op::Install, id: id.into(), scope: Some(Scope::User) },
                Some(&custom_root),
            )
            .unwrap();
        assert_eq!(service.submit(&p1.plan_id, None, true).unwrap().state, Some(TaskState::Succeeded));

        write_index(2, v2_art);
        let p2 = service
            .plan(&PlanRequest { op: Op::Update, id: id.into(), scope: Some(Scope::User) })
            .unwrap();
        let r2 = service.submit(&p2.plan_id, None, true).unwrap();
        assert_eq!(r2.state, Some(TaskState::Succeeded));

        stop.store(true, Ordering::SeqCst);
        server.join().unwrap();

        let updated_exe = custom_root
            .join("apps")
            .join(id)
            .join("versions")
            .join("1.1.0")
            .join(id);
        assert_eq!(hex::encode(digest(&SHA256, &fs::read(&updated_exe).unwrap())), new_exe_sha);
        let stdout = service.task(&r2.task_id).unwrap().outcome.unwrap().stdout_tail.unwrap();
        assert!(stdout.contains("patched 0 files"), "{stdout}");
    }
}
