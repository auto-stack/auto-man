//! WinGet adapter (Windows). PLAN-008 wires the structured read-back; until
//! then the adapter reports itself unavailable rather than guessing.

use std::path::PathBuf;

use super::{InstallProvider, Observation, Resolution};
use crate::contract::*;

pub const PROVIDER_ID: &str = "winget";

#[derive(Debug, Clone)]
pub struct WingetProvider {
    /// The `winget.exe` to call.
    pub winget: PathBuf,
}

impl Default for WingetProvider {
    fn default() -> Self {
        let winget = std::env::var_os("AUTO_INSTALL_WINGET_BIN")
            .map(PathBuf::from)
            .or_else(|| crate::process::find_on_path("winget"))
            .or_else(|| {
                std::env::var_os("LOCALAPPDATA").map(|base| {
                    PathBuf::from(base).join("Microsoft").join("WindowsApps").join("winget.exe")
                })
            })
            .unwrap_or_else(|| PathBuf::from("winget.exe"));
        Self { winget }
    }
}

impl InstallProvider for WingetProvider {
    fn id(&self) -> &'static str {
        PROVIDER_ID
    }

    fn availability(&self) -> Result<()> {
        Err(InstallError::new(
            Code::ProviderUnavailable,
            format!("the WinGet adapter is not wired yet ({})", self.winget.display()),
        ))
    }

    fn inventory(&self) -> Result<Vec<InstalledEntry>> {
        Err(InstallError::new(Code::ProviderUnavailable, "WinGet read-back is not wired yet"))
    }

    fn observe(&self, _mapping: &Mapping) -> Result<Observation> {
        Err(InstallError::new(Code::ProviderUnavailable, "WinGet read-back is not wired yet"))
    }

    fn resolve(&self, _op: Op, _mapping: &Mapping, _observed: &Observation) -> Result<Resolution> {
        Err(InstallError::new(Code::ProviderUnavailable, "WinGet is not wired yet"))
    }

    fn execute(&self, _task: &Task, _resolution: &Resolution) -> Result<ProcessOutcome> {
        Err(InstallError::new(Code::ProviderUnavailable, "WinGet is not wired yet"))
    }

    fn desired_met(&self, _task: &Task, _observed: &Observation) -> bool {
        false
    }
}
