//! Trusted catalog: parse, validate, and resolve the mapping for the running
//! target. A catalog is read-only input; it never states what is installed.

use serde_json::Value;

use crate::contract::*;
use crate::util::digest;

/// The target this process runs on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub platform: Platform,
}

impl Target {
    pub fn current() -> Self {
        Self::from_env(std::env::consts::OS, std::env::consts::ARCH, None)
    }

    /// `distro_override` wins over `AUTO_INSTALL_DISTRO`; tests pass it in.
    pub fn from_env(os: &str, arch: &str, distro_override: Option<&str>) -> Self {
        let distro = distro_override
            .map(str::to_string)
            .or_else(|| std::env::var("AUTO_INSTALL_DISTRO").ok().filter(|s| !s.is_empty()));
        Target { platform: Platform { os: os.to_string(), arch: arch.to_string(), distro } }
    }

    /// Matches a mapping's platform qualifier. No qualifier matches every
    /// target; a qualifier must match os, arch and distro exactly.
    pub fn matches(&self, m: &Platform) -> bool {
        self.platform.os == m.os
            && self.platform.arch == m.arch
            && match (&self.platform.distro, &m.distro) {
                (_, None) => true,
                (Some(cur), Some(want)) => cur == want,
                (None, Some(_)) => false,
            }
    }

    /// 0 = unqualified, 1 = os+arch, 2 = os+arch+distro.
    fn specificity(&self, m: &Option<Platform>) -> u8 {
        match m {
            None => 0,
            Some(p) if self.matches(p) => u8::from(p.distro.is_some()) + 1,
            Some(_) => 255,
        }
    }

    /// The most specific mapping for this target, or `None`.
    pub fn select<'a>(&self, item: &'a CatalogItem) -> Option<&'a Mapping> {
        let mut best: Option<&'a Mapping> = None;
        let mut best_spec = 255;
        for m in &item.mappings {
            let spec = self.specificity(&m.platform);
            if spec == 255 {
                continue;
            }
            if spec < best_spec {
                best = Some(m);
                best_spec = spec;
            }
        }
        best
    }
}

/// Parse and validate a trusted catalog document. Any deviation is
/// `InvalidSchema`; a damaged catalog is never read as "nothing available".
pub fn parse_catalog(text: &str) -> Result<Catalog> {
    let value: Value = serde_json::from_str(text)
        .map_err(|e| InstallError::new(Code::InvalidSchema, format!("catalog is not JSON: {e}")))?;
    let schema = value.get("schema").and_then(Value::as_str).unwrap_or("");
    if schema != CATALOG_SCHEMA {
        return Err(InstallError::new(
            Code::InvalidSchema,
            format!("catalog schema `{schema}` is not `{CATALOG_SCHEMA}`"),
        ));
    }
    let catalog: Catalog = serde_json::from_value(value)
        .map_err(|e| InstallError::new(Code::InvalidSchema, format!("catalog shape: {e}")))?;
    validate_catalog(&catalog)?;
    Ok(catalog)
}

fn validate_catalog(catalog: &Catalog) -> Result<()> {
    if catalog.revision.trim().is_empty() {
        return Err(InstallError::new(Code::InvalidSchema, "catalog revision is empty"));
    }
    let mut seen: Vec<&str> = Vec::new();
    for item in &catalog.items {
        if item.id.trim().is_empty() {
            return Err(InstallError::new(Code::InvalidSchema, "catalog item with empty id"));
        }
        if seen.contains(&item.id.as_str()) {
            return Err(InstallError::new(
                Code::InvalidSchema,
                format!("duplicate catalog id `{}`", item.id),
            ));
        }
        seen.push(&item.id);
        for m in &item.mappings {
            if m.provider.trim().is_empty() || m.package_id.trim().is_empty() {
                return Err(InstallError::new(
                    Code::InvalidSchema,
                    format!("mapping of `{}` lacks provider or package_id", item.id),
                ));
            }
        }
    }
    Ok(())
}

/// Load the catalog from disk. A missing or unreadable file is an error.
pub fn load_catalog(path: &std::path::Path) -> Result<Catalog> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        InstallError::new(Code::ReadFailed, format!("cannot read catalog {}: {e}", path.display()))
    })?;
    parse_catalog(&text)
}

/// Digest of the catalog content, used to bind plans to a catalog revision.
pub fn catalog_digest(catalog: &Catalog) -> String {
    let body = serde_json::to_string(&catalog.items).unwrap_or_default();
    digest(&[&catalog.revision, &body])
}
