use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{index, validate_root};
use crate::contract::{Code, InstallError, Result};
use crate::store::write_atomic;

const ROOT_FILE: &str = "pacs-install-root.json";

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Layout {
    pub root: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_apps: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StoredRoot {
    Unified(Layout),
    Legacy(PathBuf),
}

impl Layout {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            legacy_apps: None,
        }
    }

    pub fn read(profile: &Path) -> Result<Option<Self>> {
        let layout =
            index::read_json::<StoredRoot>(&profile.join(ROOT_FILE))?.map(|stored| match stored {
                StoredRoot::Unified(layout) => layout,
                StoredRoot::Legacy(apps) => Self::from_legacy(apps),
            });
        if let Some(layout) = &layout {
            validate_root(&layout.root)?;
            if let Some(legacy) = &layout.legacy_apps {
                validate_root(legacy)?;
            }
        }
        Ok(layout)
    }

    pub fn save(&self, profile: &Path) -> Result<()> {
        let bytes = serde_json::to_vec(self)
            .map_err(|e| InstallError::new(Code::InvalidArgument, e.to_string()))?;
        write_atomic(&profile.join(ROOT_FILE), &bytes)
    }

    fn from_legacy(apps: PathBuf) -> Self {
        let named = |path: &Path, name: &str| {
            path.file_name()
                .is_some_and(|part| part.eq_ignore_ascii_case(name))
        };
        if let Some(parent) = apps
            .parent()
            .filter(|parent| named(&apps, "apps") && named(parent, "auto"))
        {
            let root = parent.with_file_name("auto");
            if cfg!(windows) || root.join("apps") == apps {
                return Self::new(root);
            }
        }
        let root = if named(&apps, "auto") {
            apps.clone()
        } else {
            apps.join("auto")
        };
        Self {
            root,
            legacy_apps: Some(apps),
        }
    }

    pub fn apps(&self) -> PathBuf {
        self.root.join("apps")
    }

    pub fn bin(&self) -> PathBuf {
        self.root.join("bin")
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn legacy_apps_on_default_layout_keep_their_location() {
        let layout = Layout::from_legacy(PathBuf::from(r"C:\User\Local\Auto\Apps"));
        assert_eq!(layout.root, Path::new(r"C:\User\Local\auto"));
        assert_eq!(layout.apps(), Path::new(r"C:\User\Local\auto\apps"));
        assert_eq!(layout.bin(), Path::new(r"C:\User\Local\auto\bin"));
        assert!(layout.legacy_apps.is_none());
    }

    #[test]
    fn legacy_custom_apps_remain_readable_after_saving_new_layout() {
        let profile = tempfile::tempdir().unwrap();
        let apps = profile.path().join("Custom Applications");
        let old = serde_json::to_vec(&apps).unwrap();
        write_atomic(&profile.path().join(ROOT_FILE), &old).unwrap();
        let layout = Layout::read(profile.path()).unwrap().unwrap();
        assert_eq!(layout.root, apps.join("auto"));
        assert_eq!(layout.legacy_apps.as_deref(), Some(apps.as_path()));
        layout.save(profile.path()).unwrap();
        let loaded = Layout::read(profile.path()).unwrap().unwrap();
        assert_eq!(loaded.apps(), apps.join(r"auto\apps"));
        assert_eq!(loaded.legacy_apps.as_deref(), Some(apps.as_path()));
    }
}
