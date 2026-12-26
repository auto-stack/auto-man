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

/// Parse and validate a trusted catalog document (`auto-install-catalog/1` or
/// `autonix.software-catalog/v1`). Any deviation is `InvalidSchema`; a damaged
/// catalog is never read as "nothing available".
pub fn parse_catalog(text: &str) -> Result<Catalog> {
    let expected_role = std::env::var("AUTO_INSTALL_IMAGE_ROLE")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    parse_catalog_for_role(text, expected_role.as_deref())
}

/// Variant of [`parse_catalog`] enforcing an explicit `image_role` expectation
/// (`live` or `target`) when parsing `autonix.software-catalog/v1` documents.
pub fn parse_catalog_for_role(text: &str, expected_image_role: Option<&str>) -> Result<Catalog> {
    let value: Value = serde_json::from_str(text)
        .map_err(|e| InstallError::new(Code::InvalidSchema, format!("catalog is not JSON: {e}")))?;
    let obj = value.as_object().ok_or_else(|| {
        InstallError::new(Code::InvalidSchema, "catalog root must be a JSON object")
    })?;
    let has_schema = obj.contains_key("schema");
    let has_schema_version = obj.contains_key("schema_version");
    match (has_schema, has_schema_version) {
        (true, true) => {
            return Err(InstallError::new(
                Code::InvalidSchema,
                "catalog declares conflicting `schema` and `schema_version` fields",
            ));
        }
        (true, false) => {
            let schema = obj.get("schema").and_then(Value::as_str).unwrap_or("");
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
        (false, true) => {
            let schema_version = obj
                .get("schema_version")
                .and_then(Value::as_str)
                .unwrap_or("");
            if schema_version != AUTONIX_CATALOG_SCHEMA {
                return Err(InstallError::new(
                    Code::InvalidSchema,
                    format!(
                        "catalog schema_version `{schema_version}` is not `{AUTONIX_CATALOG_SCHEMA}`"
                    ),
                ));
            }
            project_autonix_catalog(obj, expected_image_role)
        }
        (false, false) => Err(InstallError::new(
            Code::InvalidSchema,
            format!(
                "catalog lacks `schema` (`{CATALOG_SCHEMA}`) or `schema_version` (`{AUTONIX_CATALOG_SCHEMA}`)"
            ),
        )),
    }
}

fn req_non_empty_str<'a>(
    obj: &'a serde_json::Map<String, Value>,
    field: &str,
    ctx: &str,
) -> Result<&'a str> {
    let s = obj
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            InstallError::new(
                Code::InvalidSchema,
                format!("{ctx}: missing or empty `{field}`"),
            )
        })?;
    Ok(s)
}

fn req_str<'a>(
    obj: &'a serde_json::Map<String, Value>,
    field: &str,
    ctx: &str,
) -> Result<&'a str> {
    obj.get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| {
            InstallError::new(
                Code::InvalidSchema,
                format!("{ctx}: missing or non-string `{field}`"),
            )
        })
}

fn req_bool(obj: &serde_json::Map<String, Value>, field: &str, ctx: &str) -> Result<bool> {
    obj.get(field).and_then(Value::as_bool).ok_or_else(|| {
        InstallError::new(
            Code::InvalidSchema,
            format!("{ctx}: missing or non-boolean `{field}`"),
        )
    })
}

fn opt_non_empty_str(
    obj: &serde_json::Map<String, Value>,
    field: &str,
    ctx: &str,
) -> Result<Option<String>> {
    match obj.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            Ok((!trimmed.is_empty()).then(|| trimmed.to_string()))
        }
        Some(_) => Err(InstallError::new(
            Code::InvalidSchema,
            format!("{ctx}: field `{field}` must be string or null"),
        )),
    }
}

fn req_str_array(
    obj: &serde_json::Map<String, Value>,
    field: &str,
    ctx: &str,
) -> Result<Vec<String>> {
    let arr = obj
        .get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| {
            InstallError::new(
                Code::InvalidSchema,
                format!("{ctx}: missing or non-array `{field}`"),
            )
        })?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item.as_str().ok_or_else(|| {
            InstallError::new(
                Code::InvalidSchema,
                format!("{ctx}: non-string item in `{field}`"),
            )
        })?;
        out.push(s.to_string());
    }
    Ok(out)
}

fn normalize_autonix_provider(raw: &str) -> String {
    match raw {
        "nixpkgs" => "nix".to_string(),
        other => other.to_string(),
    }
}

fn project_autonix_catalog(
    root: &serde_json::Map<String, Value>,
    expected_image_role: Option<&str>,
) -> Result<Catalog> {
    let top_role = req_non_empty_str(root, "image_role", "autonix catalog")?;
    if !matches!(top_role, "live" | "target") {
        return Err(InstallError::new(
            Code::InvalidSchema,
            format!("autonix catalog: unknown image_role `{top_role}`"),
        ));
    }
    if let Some(want) = expected_image_role {
        if want != top_role {
            return Err(InstallError::new(
                Code::InvalidSchema,
                format!("autonix catalog: image_role `{top_role}` does not match expected `{want}`"),
            ));
        }
    }
    let read_only = req_bool(root, "read_only", "autonix catalog")?;
    let writable_install_supported =
        req_bool(root, "writable_install_supported", "autonix catalog")?;
    let flake_lock_sha256 = req_non_empty_str(root, "flake_lock_sha256", "autonix catalog")?;
    let entries = root
        .get("entries")
        .and_then(Value::as_array)
        .filter(|arr| !arr.is_empty())
        .ok_or_else(|| {
            InstallError::new(
                Code::InvalidSchema,
                "autonix catalog: `entries` must be a non-empty array",
            )
        })?;

    let mut items = Vec::with_capacity(entries.len());
    for (idx, raw_entry) in entries.iter().enumerate() {
        let ctx = format!("autonix catalog entry[{idx}]");
        let entry = raw_entry.as_object().ok_or_else(|| {
            InstallError::new(Code::InvalidSchema, format!("{ctx}: expected JSON object"))
        })?;
        let id = req_non_empty_str(entry, "id", &ctx)?.to_string();
        let entry_ctx = format!("autonix catalog entry `{id}`");
        let title = req_non_empty_str(entry, "title", &entry_ctx)?.to_string();
        let summary = req_str(entry, "summary", &entry_ctx)?.to_string();
        let keywords = req_str_array(entry, "keywords", &entry_ctx)?;
        let raw_kind = req_non_empty_str(entry, "item_kind", &entry_ctx)?;
        let item_kind = match raw_kind {
            "application" => ItemKind::Application,
            "environment" => ItemKind::Environment,
            "system-component" | "system_component" => ItemKind::SystemComponent,
            other => {
                return Err(InstallError::new(
                    Code::InvalidSchema,
                    format!("{entry_ctx}: unknown item_kind `{other}`"),
                ));
            }
        };
        let entry_provider = req_non_empty_str(entry, "provider", &entry_ctx)?;
        let entry_role = req_non_empty_str(entry, "image_role", &entry_ctx)?;
        if !matches!(entry_role, "shared" | "target-only" | "live-only" | "optional") {
            return Err(InstallError::new(
                Code::InvalidSchema,
                format!("{entry_ctx}: unknown entry image_role `{entry_role}`"),
            ));
        }
        let scope = match req_non_empty_str(entry, "scope", &entry_ctx)? {
            "system" => Scope::System,
            "user" => Scope::User,
            other => {
                return Err(InstallError::new(
                    Code::InvalidSchema,
                    format!("{entry_ctx}: unknown scope `{other}`"),
                ));
            }
        };
        let support_status = req_non_empty_str(entry, "support_status", &entry_ctx)?;
        let source = req_non_empty_str(entry, "source", &entry_ctx)?;
        let entry_nix_attr = opt_non_empty_str(entry, "nix_attr", &entry_ctx)?;
        let version = opt_non_empty_str(entry, "version", &entry_ctx)?;
        let present_in_image = req_bool(entry, "present_in_image", &entry_ctx)?;
        let installable_now = req_bool(entry, "installable_now", &entry_ctx)?;

        if top_role == "target" && entry_role == "live-only" && present_in_image {
            return Err(InstallError::new(
                Code::InvalidSchema,
                format!("{entry_ctx}: live-only entry marked present_in_image in target catalog"),
            ));
        }
        if top_role == "live" && entry_role == "target-only" && present_in_image {
            return Err(InstallError::new(
                Code::InvalidSchema,
                format!("{entry_ctx}: target-only entry marked present_in_image in live catalog"),
            ));
        }
        if entry_role == "optional" && present_in_image {
            return Err(InstallError::new(
                Code::InvalidSchema,
                format!("{entry_ctx}: optional catalog entry cannot be marked present_in_image"),
            ));
        }

        let platforms_obj = entry
            .get("platforms")
            .and_then(Value::as_object)
            .filter(|m| !m.is_empty())
            .ok_or_else(|| {
                InstallError::new(
                    Code::InvalidSchema,
                    format!("{entry_ctx}: `platforms` must be a non-empty object"),
                )
            })?;

        let mut mappings = Vec::with_capacity(platforms_obj.len());
        for (plat_key, plat_val) in platforms_obj {
            let (os, arch) = plat_key
                .split_once('-')
                .filter(|(o, a)| !o.is_empty() && !a.is_empty())
                .ok_or_else(|| {
                    InstallError::new(
                        Code::InvalidSchema,
                        format!("{entry_ctx}: invalid platform key `{plat_key}`"),
                    )
                })?;
            let plat_ctx = format!("{entry_ctx} platform `{plat_key}`");
            let plat_obj = plat_val.as_object().ok_or_else(|| {
                InstallError::new(Code::InvalidSchema, format!("{plat_ctx}: expected object"))
            })?;
            let plat_provider = plat_obj
                .get("provider")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(entry_provider);
            let plat_attr = opt_non_empty_str(plat_obj, "attr", &plat_ctx)?;
            let plat_installable = req_bool(plat_obj, "installable", &plat_ctx)?;
            let normalized_provider = normalize_autonix_provider(plat_provider);
            let effective_attr = plat_attr.or_else(|| entry_nix_attr.clone());
            let package_id = effective_attr.clone().unwrap_or_else(|| id.clone());

            let writable = writable_install_supported
                && !read_only
                && installable_now
                && plat_installable
                && scope == Scope::User
                && entry_role == "optional"
                && !present_in_image
                && !matches!(
                    support_status,
                    "preinstalled" | "live-only" | "target-only" | "catalog-only-not-installable"
                )
                && effective_attr.is_some()
                && normalized_provider == "nix";

            let support = if writable {
                Support {
                    install: true,
                    update: true,
                    uninstall: true,
                }
            } else {
                Support::default()
            };
            mappings.push(Mapping {
                provider: normalized_provider,
                package_id,
                source: Some(source.to_string()),
                scope,
                platform: Some(Platform {
                    os: os.to_string(),
                    arch: arch.to_string(),
                    distro: None,
                }),
                support,
                version: version.clone(),
            });
        }

        items.push(CatalogItem {
            id,
            title,
            title_zh: None,
            summary,
            icon: None,
            category: None,
            release_notes: None,
            keywords,
            item_kind,
            mappings,
        });
    }

    let canonical_items = serde_json::to_string(&items).unwrap_or_default();
    let rev_hash = digest(&[
        AUTONIX_CATALOG_SCHEMA,
        top_role,
        if read_only { "ro" } else { "rw" },
        if writable_install_supported {
            "writable"
        } else {
            "readonly"
        },
        flake_lock_sha256,
        &canonical_items,
    ]);
    let revision = format!("autonix-v1-{top_role}-{}", &rev_hash[..16]);

    let catalog = Catalog {
        schema: CATALOG_SCHEMA.to_string(),
        revision,
        items,
    };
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
