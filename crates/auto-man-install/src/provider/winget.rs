//! WinGet adapter (Windows x64, user scope).
//!
//! What the target machine allows, as measured (PLAN-008 T-01):
//!
//! * The WinGet management API (`Microsoft.Management.Deployment`) cannot be
//!   activated from an unpackaged process (`0x80040154`), so there is no
//!   structured API for `auto.exe`.
//! * `winget` prints localized tables only. The only stable signals are exit
//!   codes: `list --id <id> -e` exits 0 when a matching package is installed
//!   and 20 (`APPINSTALLER_CLI_ERROR_NO_APPLICATIONS_FOUND`) when not.
//! * The uninstall registry (ARP) is local, immediate and structured: name,
//!   version, publisher, location. It carries no WinGet package id.
//!
//! So identity is established by this adapter's own receipts: a user-scope
//!   install records the registry key that appeared, and that key is the
//!   proof of ownership ever after. Anything without a receipt is read-only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{InstallProvider, Observation, Resolution};
use crate::contract::*;
use crate::process;
use crate::util::digest;

pub const PROVIDER_ID: &str = "winget";
/// `winget list` exit codes for "no installed package matches", as
/// measured on the target: the full WinGet HRESULT (seen from a real
/// process) and the low byte shells report.
pub const EXIT_NO_MATCH: [i32; 3] = [-1978335212, -1978335189, 20];
/// `winget` exit code when more than one package/source matches the query.
pub const EXIT_MULTIPLE_MATCHES: i32 = -1978335211;
/// `winget` exit code when no applicable installer exists for the target scope/arch.
pub const EXIT_NO_APPLICABLE_INSTALLER: i32 = -1978335216;
/// `winget` exit code when the installer requires elevation / admin rights.
pub const EXIT_REQUIRES_ADMIN: i32 = -1978335190;
const RECEIPTS_FILE: &str = "winget-receipts.json";

fn append_source_arg<'a>(args: &mut Vec<&'a str>, source: Option<&'a str>) {
    if let Some(src) = source.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--source");
        args.push(src);
    }
}

/// Where the uninstall registry is read from: the real registry (`reg.exe`)
/// or, for tests, a JSON file with the same shape.
#[derive(Debug, Clone)]
pub enum ArpSource {
    Registry,
    File(PathBuf),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArpEntry {
    #[serde(default)]
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uninstall_string: Option<String>,
}

/// Uninstall registry split by scope. `user` is HKCU; `machine` merges the
/// two HKLM views.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Arp {
    #[serde(default)]
    pub user: BTreeMap<String, ArpEntry>,
    #[serde(default)]
    pub machine: BTreeMap<String, ArpEntry>,
}

/// Proof that this adapter installed a package: the registry key that
/// appeared when it did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub arp_key: String,
    /// Version requested from the source.
    pub target_version: String,
    /// Registry version before an update; absent for a fresh install.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_version: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Receipts {
    packages: BTreeMap<String, Receipt>,
}

#[derive(Debug, Clone)]
pub struct WingetProvider {
    /// The `winget.exe` to call.
    pub winget: PathBuf,
    pub arp: ArpSource,
    pub receipts: Option<PathBuf>,
}

impl Default for WingetProvider {
    fn default() -> Self {
        let winget = std::env::var_os("AUTO_INSTALL_WINGET_BIN")
            .map(PathBuf::from)
            .or_else(|| process::find_on_path("winget"))
            .or_else(|| {
                std::env::var_os("LOCALAPPDATA").map(|base| {
                    PathBuf::from(base).join("Microsoft").join("WindowsApps").join("winget.exe")
                })
            })
            .unwrap_or_else(|| PathBuf::from("winget.exe"));
        let arp = std::env::var_os("AUTO_INSTALL_WINGET_ARP_FILE").map(|p| ArpSource::File(PathBuf::from(p))).unwrap_or(ArpSource::Registry);
        Self { winget, arp, receipts: None }
    }
}

impl WingetProvider {
    fn read_arp(&self) -> Result<Arp> {
        match &self.arp {
            ArpSource::File(path) => {
                let text = std::fs::read_to_string(path).map_err(|e| {
                    InstallError::new(Code::ReadFailed, format!("cannot read {}: {e}", path.display()))
                })?;
                serde_json::from_str(&text).map_err(|e| {
                    InstallError::new(Code::ReadFailed, format!("{} is damaged: {e}", path.display()))
                })
            }
            ArpSource::Registry => read_registry(),
        }
    }

    fn receipts_path(&self) -> Result<&Path> {
        self.receipts.as_deref().ok_or_else(|| {
            InstallError::new(Code::ReadFailed, "the WinGet adapter was not given a state directory")
        })
    }

    fn read_receipts(&self) -> Result<Receipts> {
        let path = self.receipts_path()?;
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| {
                InstallError::new(Code::CorruptState, format!("{} is damaged: {e}", path.display()))
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Receipts::default()),
            Err(e) => Err(InstallError::new(Code::ReadFailed, format!("cannot read {}: {e}", path.display()))),
        }
    }

    fn write_receipts(&self, receipts: &Receipts) -> Result<()> {
        let path = self.receipts_path()?;
        let text = serde_json::to_string_pretty(receipts)
            .map_err(|e| InstallError::new(Code::CorruptState, format!("cannot encode receipts: {e}")))?;
        std::fs::write(path, text)
            .map_err(|e| InstallError::new(Code::ReadFailed, format!("cannot write {}: {e}", path.display())))
    }

    /// POSIX keeps only the low byte of a process exit code while WinGet
    /// reports full HRESULT-style values. On non-Windows cross-runs of the
    /// scripted fake host, restore the known full code so the adapter's
    /// outcome (and task record) is identical to a Windows x64 run.
    fn normalize_outcome(outcome: ProcessOutcome) -> ProcessOutcome {
        #[cfg(not(windows))]
        {
            let mut outcome = outcome;
            if let Some(code) = outcome.exit_code {
                outcome.exit_code = Some(match code {
                    21 => EXIT_MULTIPLE_MATCHES,
                    16 => EXIT_NO_APPLICABLE_INSTALLER,
                    42 => EXIT_REQUIRES_ADMIN,
                    other => other,
                });
            }
            outcome
        }
        #[cfg(windows)]
        {
            outcome
        }
    }

    /// A host-manager write (install, upgrade, uninstall).
    fn winget_write(&self, args: &[&str]) -> Result<ProcessOutcome> {
        let argv: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        process::run(&self.winget, &argv).map(Self::normalize_outcome)
    }

    /// A host-manager read (list, show), bounded by the read timeout.
    fn winget(&self, args: &[&str]) -> Result<ProcessOutcome> {
        let argv: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        process::run_read(&self.winget, &argv).map(Self::normalize_outcome)
    }

    /// Entry for a package this adapter installed, when its registry key
    /// still exists. Reported as external ownership; the core promotes it
    /// from its own successful task records.
    fn receipt_entry(&self, arp: &Arp, receipts: &Receipts, package_id: &str, source: Option<&str>) -> Option<InstalledEntry> {
        let receipt = receipts.packages.get(package_id)?;
        let entry = arp.user.get(receipt.arp_key.strip_prefix("HKCU\\")?)?;
        let source = source
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("winget")
            .to_string();
        Some(InstalledEntry {
            package: ProviderRef {
                provider: PROVIDER_ID.to_string(),
                package_id: package_id.to_string(),
                source: Some(source),
                scope: Scope::User,
            },
            catalog_id: None,
            version: entry.display_version.clone(),
            previous_version: None,
            display_name: Some(entry.display_name.clone()),
            install_path: None,
            ownership: Ownership::External,
            actions: vec![Op::Update, Op::Uninstall],
        })
    }

    /// Whether the host manager reports `package_id` installed in the user
    /// scope. Only the exit code is trusted.
    fn listed_in_user_scope(&self, package_id: &str, source: Option<&str>) -> Result<bool> {
        let mut args = vec!["list", "--id", package_id, "-e", "--scope", "user"];
        append_source_arg(&mut args, source);
        args.push("--disable-interactivity");
        let out = self.winget(&args)?;
        match out.exit_code {
            Some(0) => Ok(true),
            Some(code) if EXIT_NO_MATCH.contains(&code) => Ok(false),
            Some(code) if code == EXIT_MULTIPLE_MATCHES => Err(InstallError::new(
                Code::ReadFailed,
                format!("`winget list` reported multiple matching sources/packages for `{package_id}` (ambiguous source)"),
            )
            .with_detail(serde_json::to_value(&out).unwrap_or(serde_json::Value::Null))),
            other => Err(InstallError::new(
                Code::ReadFailed,
                format!("`winget list` could not answer for `{package_id}` (exit {other:?})"),
            )
            .with_detail(serde_json::to_value(&out).unwrap_or(serde_json::Value::Null))),
        }
    }

    /// Package identifiers named by one unfiltered `winget list`. WinGet
    /// prints a localized table, but an identifier is a whole token, so the
    /// table is scanned for exact tokens instead of being split by column.
    fn listed_identifiers(&self) -> Result<std::collections::BTreeSet<String>> {
        // The full listing is long; an outcome keeps only a tail, so the
        // whole stream is read here.
        let argv = ["list".to_string(), "--disable-interactivity".to_string()];
        let (code, stdout, _) = process::run_capture(&self.winget, &argv, process::READ_TIMEOUT)?;
        if code != Some(0) {
            return Err(InstallError::new(Code::ReadFailed, "`winget list` could not list installed packages"));
        }
        Ok(String::from_utf8_lossy(&stdout)
            .split_whitespace()
            .filter(|t| t.bytes().all(|b| b.is_ascii_graphic()))
            .map(str::to_string)
            .collect())
    }

    /// Versions the source offers, newest first (first line wins).
    pub fn available_versions(&self, package_id: &str) -> Result<Vec<String>> {
        self.available_versions_from_source(package_id, None)
    }

    /// Versions the specified source offers, newest first (first line wins).
    pub fn available_versions_from_source(&self, package_id: &str, source: Option<&str>) -> Result<Vec<String>> {
        let mut args = vec!["show", "--id", package_id, "-e"];
        append_source_arg(&mut args, source);
        args.push("--versions");
        args.push("--disable-interactivity");
        let out = self.winget(&args)?;
        if out.exit_code == Some(EXIT_MULTIPLE_MATCHES) {
            return Err(InstallError::new(
                Code::InvalidArgument,
                format!("`winget show --versions` matched multiple sources/packages for `{package_id}` (ambiguous source)"),
            )
            .with_detail(serde_json::to_value(&out).unwrap_or(serde_json::Value::Null)));
        }
        if out.exit_code != Some(0) {
            return Err(InstallError::new(
                Code::ReadFailed,
                format!("`winget show --versions` failed for `{package_id}`"),
            )
            .with_detail(serde_json::to_value(&out).unwrap_or(serde_json::Value::Null)));
        }
        let versions: Vec<String> = out
            .stdout_tail
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|l| {
                !l.is_empty()
                    && l.chars().next().is_some_and(|c| c.is_ascii_digit())
                    && l.chars().all(|c| c.is_ascii_digit() || c == '.' || c.is_ascii_alphabetic())
            })
            .map(str::to_string)
            .collect();
        if versions.is_empty() {
            return Err(InstallError::new(Code::ReadFailed, format!("`winget show --versions` listed no version for `{package_id}`")));
        }
        Ok(versions)
    }

    fn observe_with(&self, arp: &Arp, receipts: &Receipts, mapping: &Mapping) -> Result<Observation> {
        let source = mapping
            .source
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(mut entry) = self.receipt_entry(arp, receipts, &mapping.package_id, source) {
            let receipt = &receipts.packages[&mapping.package_id];
            let raw = arp.user.get(receipt.arp_key.strip_prefix("HKCU\\").ok_or_else(|| {
                InstallError::new(Code::CorruptState, format!("receipt of `{}` names no HKCU key", mapping.package_id))
            })?);
            let token = digest(&[
                "receipt",
                &receipt.arp_key,
                entry.version.as_deref().unwrap_or(""),
                // `receipt_entry` above read this same key, so the lookup cannot miss.
                raw.unwrap().uninstall_string.as_deref().unwrap_or(""),
            ]);
            // A receipt entry is writable: its actions mark it as ours.
            entry.actions = mapping.support.actions();
            return Ok(Observation { state_token: token, installed: Some(entry) });
        }
        let present = self.listed_in_user_scope(&mapping.package_id, source)?;
        let installed = present.then(|| InstalledEntry {
            package: ProviderRef {
                provider: PROVIDER_ID.to_string(),
                package_id: mapping.package_id.clone(),
                source: Some(source.unwrap_or("winget").to_string()),
                scope: Scope::User,
            },
            catalog_id: None,
            version: None,
            previous_version: None,
            display_name: None,
            install_path: None,
            ownership: Ownership::External,
            actions: Vec::new(),
        });
        Ok(Observation { state_token: digest(&["list", &mapping.package_id, &present.to_string()]), installed })
    }
}

/// The real uninstall registry. Windows reads it through the Win32 API;
/// elsewhere there is nothing to read.
pub fn read_registry() -> Result<Arp> {
    #[cfg(windows)]
    {
        super::registry_win::read_registry()
    }
    #[cfg(not(windows))]
    {
        Err(InstallError::new(Code::ProviderUnavailable, "the uninstall registry exists on Windows only"))
    }
}

impl InstallProvider for WingetProvider {
    fn id(&self) -> &'static str {
        PROVIDER_ID
    }

    fn bind(&mut self, state_dir: &Path) {
        self.receipts = Some(state_dir.join(RECEIPTS_FILE));
    }

    fn availability(&self) -> Result<()> {
        if !self.winget.is_file() {
            return Err(InstallError::new(
                Code::ProviderUnavailable,
                format!("`winget.exe` was not found ({})", self.winget.display()),
            ));
        }
        Ok(())
    }

    fn inventory(&self) -> Result<Vec<InstalledEntry>> {
        let arp = self.read_arp()?;
        let receipts = self.read_receipts()?;
        let mut entries: Vec<InstalledEntry> = Vec::new();
        for (key, e) in &arp.user {
            if let Some((id, _)) = receipts.packages.iter().find(|(_, r)| r.arp_key == format!("HKCU\\{key}")) {
                if let Some(entry) = self.receipt_entry(&arp, &receipts, id, None) {
                    entries.push(entry);
                    continue;
                }
            }
            entries.push(raw_entry("arp", key, e, Scope::User));
        }
        for (key, e) in &arp.machine {
            entries.push(raw_entry("arp-machine", key, e, Scope::System));
        }
        Ok(entries)
    }

    fn observe(&self, mapping: &Mapping) -> Result<Observation> {
        let arp = self.read_arp()?;
        let receipts = self.read_receipts()?;
        self.observe_with(&arp, &receipts, mapping)
    }

    fn catalog_state(&self, mappings: &[&Mapping]) -> Result<Vec<Option<InstalledEntry>>> {
        if mappings.is_empty() {
            return Ok(Vec::new());
        }
        let listed = self.listed_identifiers()?;
        Ok(mappings
            .iter()
            .map(|m| {
                listed.contains(m.package_id.as_str()).then(|| InstalledEntry {
                    package: ProviderRef {
                        provider: PROVIDER_ID.to_string(),
                        package_id: m.package_id.clone(),
                        source: m.source.clone().or_else(|| Some("winget".to_string())),
                        scope: m.scope,
                    },
                    catalog_id: None,
                    version: None,
                    previous_version: None,
                    display_name: None,
                    install_path: None,
                    ownership: Ownership::External,
                    actions: Vec::new(),
                })
            })
            .collect())
    }

    fn resolve(&self, op: Op, mapping: &Mapping, observed: &Observation) -> Result<Resolution> {
        if mapping.scope != Scope::User {
            return Err(InstallError::new(
                Code::UnsupportedScope,
                format!("WinGet adapter writes user scope only, not `{}`", mapping.scope.as_str()),
            ));
        }
        let target = match (&mapping.version, op) {
            (Some(pinned), Op::Install) => pinned.clone(),
            _ => self
                .available_versions_from_source(&mapping.package_id, mapping.source.as_deref())?
                .remove(0),
        };
        if op == Op::Update {
            let current = observed.installed.as_ref().and_then(|i| i.version.clone());
            if current.as_deref() == Some(target.as_str()) {
                return Err(InstallError::new(
                    Code::UnsupportedAction,
                    format!("`{}` is already at the newest version the source offers ({target})", mapping.package_id),
                ));
            }
        }
        Ok(Resolution {
            target_version: Some(target.clone()),
            estimated_download_bytes: None,
            requires_elevation: false,
            install_path: None,
            detail: serde_json::json!({ "target_version": target }),
        })
    }

    fn execute(&self, task: &Task, resolution: &Resolution) -> Result<ProcessOutcome> {
        let id = task.target.package_id.as_str();
        let before = self.read_arp()?;
        let receipts = self.read_receipts()?;
        let previous = receipts.packages.get(id).cloned();
        let source = task.target.source.as_deref();
        let outcome = match task.op {
            Op::Uninstall => {
                let mut args = vec!["uninstall", "--id", id, "-e", "--scope", "user"];
                append_source_arg(&mut args, source);
                args.push("--silent");
                args.push("--disable-interactivity");
                self.winget_write(&args)
            }
            Op::Install | Op::Update => {
                let version = resolution.target_version.clone().unwrap_or_default();
                let mut args = vec!["install", "--id", id, "-e", "--scope", "user"];
                append_source_arg(&mut args, source);
                args.extend([
                    "--version",
                    &version,
                    "--silent",
                    "--accept-package-agreements",
                    "--accept-source-agreements",
                    "--disable-interactivity",
                ]);
                self.winget_write(&args)
            }
        }?;
        if outcome.exit_code != Some(0) {
            return Ok(outcome);
        }
        // Establish ownership from what actually changed in the user hive.
        let mut receipts = receipts;
        if task.op == Op::Uninstall {
            receipts.packages.remove(id);
            self.write_receipts(&receipts)?;
            return Ok(outcome);
        }
        let after = self.read_arp()?;
        let target_version = resolution.target_version.clone().unwrap_or_default();
        let old_key = previous.as_ref().map(|r| r.arp_key.trim_start_matches("HKCU\\").to_string());
        let new_keys: Vec<&String> = after
            .user
            .keys()
            .filter(|k| !before.user.contains_key(*k))
            .filter(|k| Some(k.as_str()) != old_key.as_deref())
            .collect();
        let before_version =
            |k: &str| before.user.get(k).and_then(|e| e.display_version.clone());
        let receipt = match new_keys.as_slice() {
            // Exactly one key appeared: that is the installed package.
            [key] => Receipt {
                arp_key: format!("HKCU\\{key}"),
                target_version,
                previous_version: old_key.as_deref().and_then(before_version),
            },
            // Nothing appeared and the earlier receipt still resolves.
            [] if old_key.as_deref().and_then(|k| after.user.get(k)).is_some() => Receipt {
                arp_key: previous.map(|r| r.arp_key).unwrap_or_default(),
                target_version,
                previous_version: old_key.as_deref().and_then(before_version),
            },
            // Zero or several candidates and nothing on record: ownership
            // cannot be proven. The read-back will not report success.
            _ => return Ok(outcome),
        };
        receipts.packages.insert(id.to_string(), receipt);
        self.write_receipts(&receipts)?;
        Ok(outcome)
    }

    fn desired_met(&self, task: &Task, observed: &Observation) -> bool {
        let installed = observed.installed.as_ref();
        match task.op {
            Op::Uninstall => installed.is_none(),
            // Success needs a receipt: the entry must be one this adapter owns.
            Op::Install => installed.is_some_and(|i| !i.actions.is_empty()),
            // An update must also move the read-back registry version off the previous version.
            Op::Update => installed.is_some_and(|i| {
                if i.actions.is_empty() {
                    return false;
                }
                match (
                    task.before.as_ref().and_then(|b| b.version.as_deref()),
                    i.version.as_deref(),
                ) {
                    (Some(before_v), Some(after_v)) => before_v != after_v,
                    _ => true,
                }
            }),
        }
    }
}

fn raw_entry(prefix: &str, key: &str, e: &ArpEntry, scope: Scope) -> InstalledEntry {
    InstalledEntry {
        package: ProviderRef {
            provider: PROVIDER_ID.to_string(),
            package_id: format!("{prefix}:{key}"),
            source: None,
            scope,
        },
        catalog_id: None,
        version: e.display_version.clone(),
        previous_version: None,
        display_name: Some(e.display_name.clone()),
        install_path: None,
        ownership: Ownership::External,
        actions: Vec::new(),
    }
}
