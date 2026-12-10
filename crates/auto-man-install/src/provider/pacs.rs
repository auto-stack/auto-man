//! Auto-native packages installed from an authenticated AutoPacs index.
mod archive;
mod index;
#[cfg(windows)]
mod windows;

use std::fs;
use std::path::{Component, Path, PathBuf};

use ring::digest::{digest, SHA256};
use serde::{Deserialize, Serialize};

use self::index::{Artifact, Index};
use super::{managed_entry, InstallProgress, InstallProvider, Observation, Resolution};
use crate::contract::*;
use crate::store::write_atomic;

pub use self::index::{explicit_proxy_label, PROVIDER};
#[cfg(windows)]
pub use self::windows::{drive_letter, drives};

#[derive(Default)]
pub struct PacsProvider {
    profile: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Selection {
    root: PathBuf,
    source: String,
    artifact: Artifact,
}

pub fn default_root() -> Result<PathBuf> {
    let root = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|p| p.join("AppData").join("Local")))
        .ok_or_else(|| {
            InstallError::new(
                Code::ReadFailed,
                "cannot find the per-user local application directory",
            )
        })?;
    Ok(root.join("Auto").join("Apps"))
}

pub fn configured_root(profile: &Path) -> Result<Option<PathBuf>> {
    let configured = index::read_json::<PathBuf>(&profile.join("pacs-install-root.json"))?;
    if let Some(path) = &configured {
        validate_root(path)?;
    }
    Ok(configured)
}

pub fn validate_root(root: &Path) -> Result<()> {
    let absolute = root.is_absolute()
        && root.file_name().is_some()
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
        entry.install_path = Some(location);
        Ok(Some(entry))
    }

    fn selection(resolution: &Resolution) -> Result<Selection> {
        serde_json::from_value(resolution.detail.clone()).map_err(|e| {
            InstallError::new(
                Code::CorruptState,
                format!("invalid AutoPacs task selection: {e}"),
            )
        })
    }
}

impl InstallProvider for PacsProvider {
    fn id(&self) -> &'static str {
        PROVIDER
    }

    fn availability(&self) -> Result<()> {
        if cfg!(all(windows, target_arch = "x86_64")) {
            Ok(())
        } else {
            Err(InstallError::new(
                Code::PlatformUnsupported,
                "AutoPacs native install currently supports Windows x64",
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
        let Some(root) = configured_root(&self.profile)? else {
            return Ok(Vec::new());
        };
        let entries = fs::read_dir(&root).map_err(|e| {
            InstallError::new(
                Code::ReadFailed,
                format!("cannot read AutoPacs directory {}: {e}", root.display()),
            )
        })?;
        let mut installed = Vec::new();
        for file in entries {
            let file = file.map_err(|e| InstallError::new(Code::ReadFailed, e.to_string()))?;
            let Some(id) = file
                .file_name()
                .into_string()
                .ok()
                .filter(|id| index::is_id(id))
            else {
                continue;
            };
            if let Some(entry) = self.entry(&root, &id)? {
                installed.push(entry);
            }
        }
        installed.sort_by(|a, b| a.package.package_id.cmp(&b.package.package_id));
        Ok(installed)
    }

    fn observe(&self, mapping: &Mapping) -> Result<Observation> {
        let root = self.root()?;
        let installed = self.entry(&root, &mapping.package_id)?;
        let state_token = hex::encode(digest(
            &SHA256,
            format!("{root:?}:{installed:?}").as_bytes(),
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
        _observed: &Observation,
        root: Option<&Path>,
    ) -> Result<Resolution> {
        if op != Op::Install {
            return Err(InstallError::new(
                Code::UnsupportedAction,
                "AutoPacs currently supports installation only",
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
        let artifact = index.select(&mapping.package_id, version)?.clone();
        #[cfg(windows)]
        windows::verify_runtime(&artifact.runtime_requirements)?;
        let root = root.map(Path::to_owned).map_or_else(|| self.root(), Ok)?;
        validate_root(&root)?;
        let install_path = root.join(&artifact.id);
        let bytes = artifact.bytes;
        let selection = Selection {
            root,
            source: index.source,
            artifact,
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
        if let Some(configured) = configured_root(&self.profile)? {
            if configured != selection.root {
                return Err(InstallError::new(
                    Code::StateChanged,
                    "the default AutoPacs install directory changed; run plan again",
                ));
            }
            return Ok(());
        }
        let root = &selection.root;
        let as_failure = |e: std::io::Error| {
            InstallError::new(
                Code::ReadFailed,
                format!("cannot write {}: {e}", root.display()),
            )
        };
        let destination = root.join(&selection.artifact.id);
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
        fs::create_dir_all(root).map_err(as_failure)?;
        tempfile::tempfile_in(root).map_err(as_failure)?;
        let bytes = serde_json::to_vec(root)
            .map_err(|e| InstallError::new(Code::InvalidArgument, e.to_string()))?;
        write_atomic(&self.profile.join("pacs-install-root.json"), &bytes)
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
        let artifact = &selection.artifact;
        progress(InstallProgress::CheckingIndex);
        let index = Index::fetch(&self.profile)?;
        if task.op != Op::Install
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
        let path = archive::install(&selection.root, artifact, &selection.source, progress)?;
        Ok(ProcessOutcome {
            program: PROVIDER.into(),
            argv: vec![artifact.id.clone()],
            exit_code: Some(0),
            stdout_tail: Some(format!(
                "Installed to {}. Downloaded ZIP removed.",
                path.display()
            )),
            stderr_tail: None,
        })
    }

    fn matches_destination(&self, resolution: &Resolution) -> Result<bool> {
        let selection = Self::selection(resolution)?;
        Ok(self.root()? == selection.root)
    }

    fn desired_met(&self, task: &Task, observed: &Observation) -> bool {
        task.op == Op::Install
            && observed.installed.as_ref().is_some_and(|entry| {
                entry.package.package_id == task.target.package_id
                    && entry.package.source == task.target.source
                    && entry.version == task.target_version
            })
    }
}
