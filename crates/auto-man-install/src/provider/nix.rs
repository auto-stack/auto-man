//! Nix user-profile adapter (Autonix).
//!
//! Writes only the Autonix-managed profile; a user's default profile and
//! `/run/current-system` are never touched. Every call is structured argv to
//! one `nix` binary; no shell, no store-path surgery. Nix generations are
//! interpreted here and here only: the core sees a state token.
//!
//! Status: implemented against the `nix profile` command family and exercised
//! with a scripted fake only. Real-Nix verification (PLAN-006 T-01/T-03) is
//! pending AutoOS PLAN-088.

use std::path::PathBuf;

use serde_json::Value;

use super::{managed_entry, InstallProvider, Observation, Resolution};
use crate::contract::*;
use crate::process;
use crate::util::digest;

pub const PROVIDER_ID: &str = "nix";

#[derive(Debug, Clone)]
pub struct NixProvider {
    /// The `nix` executable.
    pub nix: PathBuf,
    /// The profile this core owns (`nix profile --profile <path>`).
    pub profile: PathBuf,
    /// Distro export of preinstalled packages: JSON array of
    /// `{ "pname", "version" }`. Read-only inventory, system scope.
    pub system_packages: Option<PathBuf>,
}

impl Default for NixProvider {
    fn default() -> Self {
        let nix = std::env::var_os("AUTO_INSTALL_NIX_BIN")
            .map(PathBuf::from)
            .or_else(|| process::find_on_path("nix"));
        Self {
            nix: nix.unwrap_or_else(|| PathBuf::from("nix")),
            profile: profile_path(),
            system_packages: std::env::var_os("AUTO_INSTALL_SYSTEM_PACKAGES").map(PathBuf::from),
        }
    }
}

/// `$XDG_STATE_HOME/autonix/auto-install/profile`, else
/// `~/.local/state/autonix/auto-install/profile`.
pub fn profile_path() -> PathBuf {
    if let Some(p) = std::env::var_os("AUTO_INSTALL_NIX_PROFILE") {
        return PathBuf::from(p);
    }
    let base = match std::env::var("XDG_STATE_HOME") {
        Ok(x) if !x.trim().is_empty() => PathBuf::from(x),
        _ => std::env::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".local")
            .join("state"),
    };
    base.join("autonix").join("auto-install").join("profile")
}

/// One `nix profile list --json` element.
#[derive(Debug, Clone)]
struct Element {
    /// Element key in Nix profile v3 `{"elements": {"<name>": ...}}`.
    name: Option<String>,
    attr_path: String,
    origin: String,
    store_paths: Vec<String>,
    active: bool,
}

impl Element {
    /// The last attribute of the path: after a flake ref (`nixpkgs#helix`) or
    /// a nested legacy attribute (`python3Packages.foo`).
    fn attr(&self) -> &str {
        self.attr_path.rsplit('#').next().unwrap_or(&self.attr_path)
    }

    fn matches(&self, package_id: &str) -> bool {
        let target = package_id.rsplit('#').next().unwrap_or(package_id);
        self.attr() == target
            || self.attr().ends_with(&format!(".{target}"))
            || self.store_paths.iter().any(|p| p == package_id)
    }

    /// Version read from the first store path: `/nix/store/<hash>-<name>-<version>`.
    fn version(&self) -> Option<String> {
        let path = self.store_paths.first()?;
        let rest = path.strip_prefix("/nix/store/")?;
        let rest = &rest[rest.find('-')? + 1..];
        let name = self.attr().rsplit('.').next()?;
        rest.strip_prefix(name)
            .and_then(|v| v.strip_prefix('-'))
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    }
}

impl NixProvider {
    pub fn availability_for(&self) -> Result<()> {
        if !self.nix.is_file() {
            return Err(InstallError::new(
                Code::ProviderUnavailable,
                format!("`nix` was not found ({})", self.nix.display()),
            ));
        }
        Ok(())
    }

    /// A write (install, upgrade, remove).
    fn nix(&self, args: &[String]) -> Result<ProcessOutcome> {
        self.nix_with(process::WRITE_TIMEOUT, args)
    }

    /// A read (`profile list`), bounded by the read timeout.
    fn nix_with(&self, timeout: std::time::Duration, args: &[String]) -> Result<ProcessOutcome> {
        let mut argv: Vec<String> = vec!["profile".to_string()];
        argv.extend(args.iter().cloned());
        process::run_with_timeout(&self.nix, &argv, timeout)
    }

    fn profile_identity(&self) -> Result<String> {
        let profile = std::path::absolute(&self.profile)
            .map_err(|e| InstallError::new(Code::ReadFailed, format!("invalid profile path: {e}")))?;
        let path = profile.to_str().ok_or_else(|| {
            InstallError::new(Code::ReadFailed, "profile path cannot be represented in Nix arguments")
        })?;
        Ok(digest(&[path]))
    }

    fn profile_arg(&self) -> String {
        self.profile.display().to_string()
    }

    fn elements(&self) -> Result<Vec<Element>> {
        // An absent profile is a genuine empty profile; nothing to list.
        if !self.profile.exists() {
            return Ok(Vec::new());
        }
        // The listing grows with the profile; an outcome keeps only a tail,
        // so the whole stream is read here.
        let argv: Vec<String> = vec![
            "profile".to_string(),
            "list".to_string(),
            "--profile".to_string(),
            self.profile_arg(),
            "--json".to_string(),
        ];
        let (exit_code, stdout, stderr) = process::run_capture(&self.nix, &argv, process::READ_TIMEOUT)?;
        if exit_code != Some(0) {
            return Err(InstallError::new(
                Code::ReadFailed,
                format!("`nix profile list` failed for {}", self.profile.display()),
            )
            .with_detail(serde_json::json!({
                "exit_code": exit_code,
                "stdout_tail": process::tail(&stdout),
                "stderr_tail": process::tail(&stderr),
            })));
        }
        let text = String::from_utf8_lossy(&stdout).trim().to_string();
        parse_elements(&text).map_err(|e| e.with_detail(serde_json::json!({ "stdout_tail": text })))
    }

    fn entry_for(&self, elements: &[Element], mapping: &Mapping) -> Option<InstalledEntry> {
        elements.iter().find(|e| e.active && e.matches(&mapping.package_id)).map(|e| {
            managed_entry(
                PROVIDER_ID,
                &mapping.package_id,
                mapping.source.as_deref(),
                mapping.scope,
                e.version(),
                Some(mapping.package_id.clone()),
                mapping.support.actions(),
            )
        })
    }

    fn system_entries(&self) -> Result<Vec<InstalledEntry>> {
        let Some(path) = &self.system_packages else { return Ok(Vec::new()) };
        let text = std::fs::read_to_string(path)
            .map_err(|e| InstallError::new(Code::ReadFailed, format!("cannot read {}: {e}", path.display())))?;
        let items: Vec<Value> = serde_json::from_str(&text)
            .map_err(|e| InstallError::new(Code::ReadFailed, format!("{} is damaged: {e}", path.display())))?;
        Ok(items
            .iter()
            .filter_map(|v| {
                let name = v.get("pname")?.as_str()?;
                Some(InstalledEntry {
                    package: ProviderRef {
                        provider: PROVIDER_ID.to_string(),
                        package_id: name.to_string(),
                        source: None,
                        scope: Scope::System,
                    },
                    catalog_id: None,
                    version: v.get("version").and_then(Value::as_str).map(str::to_string),
                    previous_version: None,
                    display_name: None,
                    install_path: None,
                    ownership: Ownership::System,
                    actions: Vec::new(),
                })
            })
            .collect())
    }

    fn read_observation(&self, elements: &[Element], mapping: &Mapping) -> Result<Observation> {
        let mut fingerprint: Vec<String> = elements
            .iter()
            .map(|e| digest(&[
                e.name.as_deref().unwrap_or_default(),
                &e.origin,
                &e.attr_path,
                &e.store_paths.join(" "),
                if e.active { "active" } else { "inactive" },
            ]))
            .collect();
        // A rollback or a removed generation is a state change as well.
        // The profile is a symlink to the live generation; anything else
        // that exists there is fingerprinted by its metadata.
        match std::fs::symlink_metadata(&self.profile) {
            Ok(meta) if meta.file_type().is_symlink() => match std::fs::read_link(&self.profile) {
                Ok(target) => fingerprint.push(target.display().to_string()),
                Err(e) => {
                    return Err(InstallError::new(
                        Code::ReadFailed,
                        format!("cannot read profile {}: {e}", self.profile.display()),
                    ))
                }
            },
            Ok(meta) => {
                let modified = meta.modified().ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos().to_string()).unwrap_or_default();
                fingerprint.push(format!("{}|{}|{}", meta.len(), modified, meta.is_file()));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(InstallError::new(
                    Code::ReadFailed,
                    format!("cannot read profile {}: {e}", self.profile.display()),
                ))
            }
        }
        Ok(Observation {
            // Bind even two empty profiles to different targets. Do not
            // canonicalize the final symlink: the generation is checked above.
            state_token: digest(&[&self.profile_identity()?, &fingerprint.join(",")]),
            installed: self.entry_for(elements, mapping),
        })
    }
}

/// Accept both `nix profile list --json` v3 object map (`{"elements":{"name":{...}}}`),
/// legacy object-array (`{"elements":[...]}`), and bare array `[...]`. Anything else is a
/// read failure, never an empty profile.
fn parse_elements(text: &str) -> Result<Vec<Element>> {
    let unreadable = || InstallError::new(Code::ReadFailed, "unrecognized `nix profile list --json` output");
    let value: Value = serde_json::from_str(text.trim()).map_err(|_| unreadable())?;
    let parse_item = |element_name: Option<&str>, item: &Value| -> Result<Element> {
        let obj = item.as_object().ok_or_else(unreadable)?;
        let attr_path = obj
            .get("attrPath")
            .and_then(Value::as_str)
            .or(element_name)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(unreadable)?;
        let store_paths: Vec<String> = obj
            .get("storePaths")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let active = obj.get("active").and_then(Value::as_bool).unwrap_or(true);
        Ok(Element {
            name: element_name.map(str::to_string),
            attr_path: attr_path.to_string(),
            origin: digest(&[
                item["originalUrl"].as_str().unwrap_or_default(),
                item["url"].as_str().unwrap_or_default(),
            ]),
            store_paths,
            active,
        })
    };
    let mut elements = Vec::new();
    match &value {
        Value::Array(items) => {
            for item in items {
                elements.push(parse_item(None, item)?);
            }
        }
        Value::Object(map) => match map.get("elements") {
            Some(Value::Array(items)) => {
                for item in items {
                    elements.push(parse_item(None, item)?);
                }
            }
            Some(Value::Object(by_name)) => {
                for (name, item) in by_name {
                    elements.push(parse_item(Some(name.as_str()), item)?);
                }
            }
            _ => return Err(unreadable()),
        },
        _ => return Err(unreadable()),
    }
    Ok(elements)
}

impl InstallProvider for NixProvider {
    fn id(&self) -> &'static str {
        PROVIDER_ID
    }

    fn availability(&self) -> Result<()> {
        self.availability_for()
    }

    fn inventory(&self) -> Result<Vec<InstalledEntry>> {
        let mut entries: Vec<InstalledEntry> = self
            .elements()?
            .iter()
            .filter(|e| e.active)
            .map(|e| {
                managed_entry(
                    PROVIDER_ID,
                    e.attr(),
                    Some("nixpkgs"),
                    Scope::User,
                    e.version(),
                    Some(e.attr().to_string()),
                    vec![Op::Update, Op::Uninstall],
                )
            })
            .collect();
        entries.extend(self.system_entries()?);
        Ok(entries)
    }

    fn observe(&self, mapping: &Mapping) -> Result<Observation> {
        self.read_observation(&self.elements()?, mapping)
    }

    fn resolve(&self, op: Op, mapping: &Mapping, _observed: &Observation) -> Result<Resolution> {
        let mut detail = serde_json::json!({
            "package_id": mapping.package_id,
            "profile_identity": self.profile_identity()?,
        });
        if op != Op::Install {
            let element = self
                .elements()?
                .into_iter()
                .find(|e| e.active && e.matches(&mapping.package_id))
                .ok_or_else(|| {
                    InstallError::new(
                        Code::NotManaged,
                        format!("`{}` is not in the managed profile", mapping.package_id),
                    )
                })?;
            if let Some(name) = element.name {
                detail["element_name"] = Value::String(name);
            }
            detail["attr_path"] = Value::String(element.attr_path.clone());
            detail["store_paths"] = serde_json::to_value(element.store_paths).unwrap_or(Value::Null);
        }
        Ok(Resolution { detail, ..Resolution::default() })
    }

    fn matches_destination(&self, resolution: &Resolution) -> Result<bool> {
        let expected = resolution.detail.get("profile_identity").and_then(Value::as_str);
        Ok(expected == Some(self.profile_identity()?.as_str()))
    }

    fn execute(&self, task: &Task, resolution: &Resolution) -> Result<ProcessOutcome> {
        // `nix profile add --profile <path>` needs the profile's parent directory
        // to exist; the dedicated Autonix profile directory is ours to create.
        if let Some(parent) = self.profile.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                InstallError::new(
                    Code::ReadFailed,
                    format!("cannot create profile directory {}: {e}", parent.display()),
                )
            })?;
        }
        let profile = self.profile_arg();
        let detail = &resolution.detail;
        let args: Vec<String> = match task.op {
            Op::Install => {
                vec!["add".to_string(), "--profile".to_string(), profile, task.target.package_id.clone()]
            }
            Op::Update => {
                let target = detail
                    .get("element_name")
                    .and_then(Value::as_str)
                    .or_else(|| detail.get("attr_path").and_then(Value::as_str))
                    .ok_or_else(|| {
                        InstallError::new(Code::CorruptState, "update task lacks the recorded element or attribute path")
                    })?;
                vec!["upgrade".to_string(), "--profile".to_string(), profile, target.to_string()]
            }
            Op::Uninstall => {
                // Nix 2.24+/2.34+ `nix profile remove` takes literal store paths or
                // element names directly (`--regex` is a separate opt-in flag).
                let paths = detail.get("store_paths").and_then(Value::as_array).ok_or_else(|| {
                    InstallError::new(Code::CorruptState, "uninstall task lacks the recorded store paths")
                })?;
                let mut args = vec!["remove".to_string(), "--profile".to_string(), profile];
                let mut pushed = 0usize;
                for p in paths.iter().filter_map(Value::as_str) {
                    args.push(p.to_string());
                    pushed += 1;
                }
                if pushed == 0 {
                    if let Some(name) = detail.get("element_name").and_then(Value::as_str) {
                        args.push(name.to_string());
                    }
                }
                args
            }
        };
        self.nix(&args)
    }

    fn desired_met(&self, task: &Task, observed: &Observation) -> bool {
        match task.op {
            Op::Uninstall => observed.installed.is_none(),
            Op::Install | Op::Update => observed.installed.is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_elements;
    use crate::contract::Code;

    #[test]
    fn parse_elements_supports_v3_map_array_and_rejects_corrupt() {
        let v3 = r#"{
            "version": 3,
            "elements": {
                "helix": {
                    "active": true,
                    "attrPath": "legacyPackages.x86_64-linux.helix",
                    "storePaths": ["/nix/store/aaaa1111bbbb2222-helix-25.01"]
                },
                "local-bin": {
                    "active": true,
                    "storePaths": ["/nix/store/cccc3333dddd4444-custom-1.2"]
                }
            }
        }"#;
        let els = parse_elements(v3).unwrap();
        assert_eq!(els.len(), 2);
        let helix = els.iter().find(|e| e.attr() == "legacyPackages.x86_64-linux.helix").unwrap();
        assert_eq!(helix.name.as_deref(), Some("helix"));
        assert!(helix.matches("helix"));
        assert!(helix.matches("nixpkgs#helix"));
        assert_eq!(helix.version().as_deref(), Some("25.01"));
        let local = els.iter().find(|e| e.attr() == "local-bin").unwrap();
        assert_eq!(local.name.as_deref(), Some("local-bin"));
        assert!(local.matches("local-bin"));

        let legacy = r#"[{"attrPath":"nixpkgs#ripgrep","storePaths":["/nix/store/abc-ripgrep-14.1"],"active":true}]"#;
        let els2 = parse_elements(legacy).unwrap();
        assert_eq!(els2.len(), 1);
        assert_eq!(els2[0].name, None);
        assert!(els2[0].matches("ripgrep"));

        let bad = parse_elements("profile corrupt").unwrap_err();
        assert_eq!(bad.code, Code::ReadFailed);
    }
}
