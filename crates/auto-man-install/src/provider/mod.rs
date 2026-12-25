//! Host-manager adapters.

pub mod nix;
pub mod pacs;
pub mod winget;
#[cfg(windows)]
pub mod registry_win;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

use crate::contract::*;

/// What a provider saw for one mapping at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    /// Changes whenever the managed state of this package may have changed.
    pub state_token: String,
    /// The installed entry in the writable scope, when present.
    pub installed: Option<InstalledEntry>,
}

/// What a plan will do, as far as the provider can tell before running.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    pub target_version: Option<String>,
    pub estimated_download_bytes: Option<u64>,
    pub requires_elevation: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_path: Option<PathBuf>,
    /// Provider-private facts the provider wants back in `execute`.
    pub detail: Value,
}

/// Live events are for interactive callers. Persistent task documents are
/// written separately and retain their versioned schema.
#[derive(Clone, Copy, Debug)]
pub enum InstallProgress {
    CheckingIndex,
    Connecting { total: u64 },
    Downloading { bytes: u64, total: u64 },
    Verifying,
    Extracting,
    Activating,
}

pub trait InstallProvider: Send + Sync {
    /// Catalog `provider` identity this adapter serves.
    fn id(&self) -> &'static str;

    /// `Err(ProviderUnavailable)` when the adapter cannot run on this target.
    fn availability(&self) -> Result<()>;

    /// Everything the host manager can read back, with ownership. A failed
    /// read is an error and must never surface as an empty list.
    fn inventory(&self) -> Result<Vec<InstalledEntry>>;

    /// Read the current state of one mapping.
    fn observe(&self, mapping: &Mapping) -> Result<Observation>;

    /// Resolve the concrete target of `op` against an observation.
    fn resolve(&self, op: Op, mapping: &Mapping, observed: &Observation) -> Result<Resolution>;
    fn resolve_at(&self, op: Op, mapping: &Mapping, observed: &Observation, root: Option<&Path>) -> Result<Resolution> {
        if root.is_some() {
            return Err(InstallError::new(Code::UnsupportedScope, "this provider owns its installation location"));
        }
        self.resolve(op, mapping, observed)
    }
    fn prepare_install(&self, _resolution: &Resolution) -> Result<()> {
        Ok(())
    }
    fn catalog_enabled(&self) -> bool {
        false
    }
    fn catalog_source(&self) -> Result<Option<Catalog>> {
        Ok(None)
    }

    /// Stable destination, independent of mutable inventory or generation.
    /// Providers with a configurable profile must compare its saved identity.
    fn matches_destination(&self, _resolution: &Resolution) -> Result<bool> {
        Ok(true)
    }

    /// Perform the operation. Only called with the profile lock held.
    fn execute(&self, task: &Task, resolution: &Resolution) -> Result<ProcessOutcome>;
    fn execute_with_progress(
        &self,
        task: &Task,
        resolution: &Resolution,
        _progress: &mut dyn FnMut(InstallProgress),
    ) -> Result<ProcessOutcome> {
        self.execute(task, resolution)
    }

    /// Give the adapter the per-user state directory before first use.
    fn bind(&mut self, _state_dir: &std::path::Path) {}

    /// Actual state of several mappings, for catalog listings. The default
    /// observes each one; adapters with a cheaper bulk read override it.
    /// Advisory: a plan always re-checks through `observe`.
    fn catalog_state(&self, mappings: &[&Mapping]) -> Result<Vec<Option<InstalledEntry>>> {
        mappings.iter().map(|m| self.observe(m).map(|o| o.installed)).collect()
    }

    /// Whether `observed` already satisfies the task's desired end state.
    /// Used for read-back after `execute` and when reconciling after a crash.
    fn desired_met(&self, task: &Task, observed: &Observation) -> bool;
}

/// The adapter this target reads back through: `AUTO_INSTALL_PROVIDER`
/// (tests, embedded hosts), else the compiled target's default. It is still
/// only used for catalog mappings that name it; there is no fallback.
pub fn default_providers() -> Vec<Box<dyn InstallProvider>> {
    match std::env::var("AUTO_INSTALL_PROVIDER").ok().as_deref() {
        Some("nix") => return vec![Box::new(nix::NixProvider::default())],
        Some("winget") => return vec![Box::new(winget::WingetProvider::default())],
        Some("pacs") | Some("auto-pacs") => return vec![Box::new(pacs::PacsProvider::default())],
        Some(other) => {
            eprintln!("auto-install: unknown AUTO_INSTALL_PROVIDER `{other}`");
            return Vec::new();
        }
        None => {}
    }
    #[cfg(target_os = "linux")]
    {
        vec![Box::new(nix::NixProvider::default()), Box::new(pacs::PacsProvider::default())]
    }
    #[cfg(target_os = "windows")]
    {
        vec![Box::new(winget::WingetProvider::default()), Box::new(pacs::PacsProvider::default())]
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        Vec::new()
    }
}

/// Look a provider up by its catalog identity.
pub fn find<'a>(providers: &'a [Box<dyn InstallProvider>], id: &str) -> Option<&'a dyn InstallProvider> {
    providers.iter().map(|p| p.as_ref()).find(|p| p.id() == id)
}

/// Build the entry a provider read back for its own writable scope.
pub fn managed_entry(
    provider: &str,
    package_id: &str,
    source: Option<&str>,
    scope: Scope,
    version: Option<String>,
    display_name: Option<String>,
    actions: Vec<Op>,
) -> InstalledEntry {
    InstalledEntry {
        package: ProviderRef {
            provider: provider.to_string(),
            package_id: package_id.to_string(),
            source: source.map(str::to_string),
            scope,
        },
        catalog_id: None,
        version,
        previous_version: None,
        display_name,
        install_path: None,
        ownership: Ownership::Managed,
        actions,
    }
}
