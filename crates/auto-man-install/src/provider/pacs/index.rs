use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::prelude::*;
use reqwest::blocking::Client;
use ring::{digest, signature};
use semver::Version;
use serde::{Deserialize, Serialize};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

use crate::contract::*;
use crate::store::{write_atomic, ProfileLock, LOCK_TIMEOUT};

pub const PROVIDER: &str = "auto-pacs";
const ORIGIN: &str = "https://pacs.auto-lang.cn";
const PREVIEW_KEY_ID: &str = "preview-20261210";
const PREVIEW_KEY: &str = "+CUHS+w3/Tk4jqw9l+EUx11bX/Dcy0fTa+K1FgIm1WA=";
const MAX_INDEX_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeRequirement {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryPatch {
    pub from_version: String,
    pub from_sha256: String,
    pub target_path: String,
    pub target_sha256: String,
    pub target_bytes: u64,
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_zh: Option<String>,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_notes: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    pub version: String,
    pub os: String,
    pub arch: String,
    pub source_commit: String,
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
    pub archive: String,
    pub manifest_path: String,
    pub entrypoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filemap_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filemap_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patches: Vec<BinaryPatch>,
    pub runtime_requirements: Vec<RuntimeRequirement>,
}

#[derive(Deserialize)]
struct Envelope {
    schema: String,
    key_id: String,
    payload_b64: String,
    signature_b64: String,
}

#[derive(Deserialize)]
struct Payload {
    schema: String,
    channel: String,
    sequence: u64,
    expires_at: String,
    artifacts: Vec<Artifact>,
}

#[derive(Serialize, Deserialize)]
struct Accepted {
    sequence: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct Key {
    key_id: String,
    public_key_b64: String,
    #[serde(default)]
    fixture_index: Option<PathBuf>,
    #[serde(default)]
    fixture_archives: Option<PathBuf>,
    #[serde(default)]
    fixture_base_url: Option<String>,
}

#[derive(Clone, Copy)]
enum Channel {
    Preview,
    Stable,
}

impl Channel {
    fn current() -> Self {
        if std::env::var("AUTO_PACS_PREVIEW").as_deref() == Ok("1") {
            Self::Preview
        } else {
            Self::Stable
        }
    }

    fn route(self) -> &'static str {
        match self {
            Self::Preview => "preview",
            Self::Stable => "stable",
        }
    }

    fn key(self, profile: &Path) -> Result<Key> {
        match self {
            Self::Preview => Ok(Key {
                key_id: PREVIEW_KEY_ID.into(),
                public_key_b64: PREVIEW_KEY.into(),
                fixture_index: None,
                fixture_archives: None,
                fixture_base_url: None,
            }),
            Self::Stable => read_json(&profile.join("pacs-trust.json"))?.ok_or_else(|| {
                InstallError::new(
                    Code::ProviderUnavailable,
                    "AutoPacs official signing key is not configured",
                )
            }),
        }
    }
}

pub fn enabled(profile: &Path) -> bool {
    matches!(Channel::current(), Channel::Preview) || profile.join("pacs-trust.json").is_file()
}

pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(InstallError::new(
                Code::ReadFailed,
                format!("cannot read {}: {e}", path.display()),
            ))
        }
    };
    serde_json::from_slice(&bytes).map(Some).map_err(|e| {
        InstallError::new(
            Code::CorruptState,
            format!("invalid {}: {e}", path.display()),
        )
    })
}

struct ExplicitProxy {
    variable: &'static str,
    url: reqwest::Url,
}

impl ExplicitProxy {
    fn parse(variable: &'static str, value: &str) -> Result<Self> {
        let invalid = || {
            InstallError::new(
                Code::InvalidArgument,
                format!("Invalid {variable}. Use a proxy URL such as http://127.0.0.1:10809."),
            )
        };
        if value.contains('\\') {
            return Err(invalid());
        }
        let url = if value.contains("://") {
            reqwest::Url::parse(value)
        } else {
            reqwest::Url::parse(&format!("http://{value}"))
        }
        .map_err(|_| invalid())?;
        if url.host_str().is_none()
            || url.query().is_some()
            || url.fragment().is_some()
            || !(url.path().is_empty() || url.path() == "/")
            || !matches!(
                url.scheme(),
                "http" | "https" | "socks4" | "socks4a" | "socks5" | "socks5h"
            )
        {
            return Err(invalid());
        }
        Ok(Self { variable, url })
    }

    fn from_env() -> Result<Option<Self>> {
        for (name, alias) in [("HTTPS_PROXY", "https_proxy"), ("ALL_PROXY", "all_proxy")] {
            if let Some(value) = std::env::var_os(name).or_else(|| std::env::var_os(alias)) {
                let value = value
                    .to_str()
                    .ok_or_else(|| {
                        InstallError::new(
                            Code::InvalidArgument,
                            format!("Invalid {name}. The proxy URL must be valid text."),
                        )
                    })?
                    .trim();
                if !value.is_empty() {
                    return Self::parse(name, value).map(Some);
                }
            }
        }
        Ok(None)
    }

    fn label(&self) -> String {
        let host = self.url.host_str().expect("validated proxy host");
        let port = self
            .url
            .port_or_known_default()
            .map(|port| format!(":{port}"))
            .unwrap_or_default();
        format!("{}={}://{host}{port}", self.variable, self.url.scheme())
    }

    fn into_reqwest(self) -> Result<reqwest::Proxy> {
        reqwest::Proxy::https(self.url)
            .map(|proxy| proxy.no_proxy(reqwest::NoProxy::from_env()))
            .map_err(|_| {
                InstallError::new(
                    Code::InvalidArgument,
                    format!("Unsupported {} proxy URL", self.variable),
                )
            })
    }
}

pub fn explicit_proxy_label() -> Option<String> {
    ExplicitProxy::from_env()
        .ok()
        .flatten()
        .map(|proxy| proxy.label())
}

fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| match attempt.url().host_str() {
        Some(
            "pacs.auto-lang.cn"
            | "github.com"
            | "release-assets.githubusercontent.com"
            | "objects.githubusercontent.com",
        ) if attempt.url().scheme() == "https" && attempt.previous().len() < 5 => attempt.follow(),
        _ => attempt.error("unexpected AutoPacs redirect"),
    })
}

fn request_proxy() -> Result<Option<reqwest::Proxy>> {
    // A selected Omega policy owns routing even when it chooses DIRECT.
    // Only an absent configuration or the system profile delegates to the environment.
    if let Some(proxy) = auto_get_download::omega::proxy()
        .map_err(|message| InstallError::new(Code::InvalidArgument, message))?
    {
        return Ok(Some(proxy));
    }
    ExplicitProxy::from_env()?
        .map(ExplicitProxy::into_reqwest)
        .transpose()
}

fn client() -> Result<Client> {
    let mut client = Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(180))
        .redirect(redirect_policy());
    if let Some(proxy) = request_proxy()? {
        client = client.proxy(proxy);
    }
    client.build().map_err(network)
}

pub(super) fn download_client() -> Result<reqwest::Client> {
    let mut client = reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(180))
        .redirect(redirect_policy());
    if let Some(proxy) = request_proxy()? {
        client = client.proxy(proxy);
    }
    client.build().map_err(network)
}

pub(super) fn range_client(allow_loopback_http: bool) -> Result<Client> {
    let mut builder = Client::builder()
        .https_only(!allow_loopback_http)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60));
    if allow_loopback_http {
        builder = builder.redirect(reqwest::redirect::Policy::none()).no_proxy();
    } else {
        builder = builder.redirect(redirect_policy());
        if let Some(proxy) = request_proxy()? {
            builder = builder.proxy(proxy);
        }
    }
    builder.build().map_err(network)
}

pub fn network(e: reqwest::Error) -> InstallError {
    let host = e
        .url()
        .and_then(reqwest::Url::host_str)
        .unwrap_or("AutoPacs");
    let message = if let Some(status) = e.status() {
        format!("{host} returned HTTP {}", status.as_u16())
    } else if e.is_timeout() {
        format!("HTTPS request to {host} timed out")
    } else if e.is_connect() {
        format!("Could not establish an HTTPS connection to {host}")
    } else if e.is_redirect() {
        format!("Could not follow the HTTPS redirect from {host}")
    } else {
        format!("HTTPS request to {host} failed")
    };
    InstallError::new(Code::ProviderUnavailable, message)
}

fn invalid(message: impl Into<String>) -> InstallError {
    InstallError::new(Code::InvalidSchema, message)
}

pub fn is_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

pub fn is_hex(s: &str, length: usize) -> bool {
    s.len() == length
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|part| {
            let base = part.split('.').next().unwrap_or("").to_ascii_uppercase();
            let device = matches!(
                base.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            ) || (base.starts_with("COM") || base.starts_with("LPT"))
                && matches!(
                    base.get(3..),
                    Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
                );
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && !device
                && !part.chars().any(|c| {
                    c.is_control() || matches!(c, '\\' | ':' | '"' | '<' | '>' | '|' | '?' | '*')
                })
        })
}

fn verify(
    raw: &[u8],
    channel: Channel,
    key: &Key,
    now: OffsetDateTime,
) -> Result<(Payload, String)> {
    let envelope: Envelope = serde_json::from_slice(raw)
        .map_err(|e| invalid(format!("invalid AutoPacs envelope: {e}")))?;
    if envelope.schema != "auto-pacs-index-envelope/1" || envelope.key_id != key.key_id {
        return Err(invalid("untrusted AutoPacs envelope schema or key ID"));
    }
    let decode = |value: &str| {
        BASE64_STANDARD
            .decode(value)
            .map_err(|_| invalid("invalid AutoPacs base64"))
    };
    let public_key = decode(&key.public_key_b64)?;
    let payload_bytes = decode(&envelope.payload_b64)?;
    let signature_bytes = decode(&envelope.signature_b64)?;
    signature::UnparsedPublicKey::new(&signature::ED25519, public_key)
        .verify(&payload_bytes, &signature_bytes)
        .map_err(|_| invalid("AutoPacs index signature did not verify"))?;

    let payload: Payload = serde_json::from_slice(&payload_bytes)
        .map_err(|e| invalid(format!("invalid AutoPacs payload: {e}")))?;
    let expiry = OffsetDateTime::parse(&payload.expires_at, &Rfc3339)
        .map_err(|_| invalid("invalid AutoPacs expiry"))?;
    // The published preview fixture uses the stable payload schema and channel.
    // Its URL, signing key and replay state are still distinct from stable.
    let valid_channel = payload.channel == "stable"
        || matches!(channel, Channel::Preview) && payload.channel == "preview";
    if payload.schema != "auto-pacs-index/1"
        || !valid_channel
        || !(1..=9_007_199_254_740_991).contains(&payload.sequence)
        || payload.expires_at.len() != 20
        || !payload.expires_at.ends_with('Z')
        || now >= expiry
    {
        return Err(invalid(
            "AutoPacs index schema, sequence, channel or expiry is invalid",
        ));
    }

    let mut seen = BTreeSet::new();
    for entry in &payload.artifacts {
        let url = reqwest::Url::parse(&entry.url)
            .map_err(|_| invalid("invalid AutoPacs artifact URL"))?;
        let segments = url
            .path_segments()
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        if !is_id(&entry.id)
            || !valid_path(&entry.id)
            || entry.icon.as_deref().is_some_and(|v| !is_id(v))
            || entry.category.as_deref().is_some_and(|v| !is_id(v))
            || entry.title_zh.as_deref().is_some_and(|v| v.trim().is_empty())
            || entry
                .release_notes
                .as_deref()
                .is_some_and(|v| v.trim().is_empty() || v.len() > 2000)
            || entry.keywords.iter().any(|k| k.trim().is_empty())
            || Version::parse(&entry.version).is_err()
            || entry.os.is_empty()
            || entry.arch.is_empty()
            || entry.archive != "zip"
            || !(1..=MAX_ARCHIVE_BYTES).contains(&entry.bytes)
            || !is_hex(&entry.source_commit, 40)
            || !is_hex(&entry.sha256, 64)
            || !valid_path(&entry.manifest_path)
            || !valid_path(&entry.entrypoint)
            || !entry.manifest_path.starts_with("payload/")
            || !entry.entrypoint.starts_with("payload/")
            || entry.manifest_path == entry.entrypoint
            || url.scheme() != "https"
            || url.host_str() != Some("github.com")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || segments.len() != 6
            || segments[2..4] != ["releases", "download"]
            || segments[4].is_empty()
            || !segments[5].ends_with(".zip")
            || entry.filemap_url.is_some() != entry.filemap_sha256.is_some()
            || entry
                .filemap_url
                .as_deref()
                .is_some_and(|fm| fm != format!("{}.filemap.json", entry.url))
            || entry
                .filemap_sha256
                .as_deref()
                .is_some_and(|sha| !is_hex(sha, 64))
            || entry.patches.iter().any(|p| {
                let Ok(purl) = reqwest::Url::parse(&p.url) else {
                    return true;
                };
                let psegs = purl
                    .path_segments()
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>();
                Version::parse(&p.from_version).is_err()
                    || !is_hex(&p.from_sha256, 64)
                    || !valid_path(&p.target_path)
                    || !p.target_path.starts_with("payload/")
                    || p.target_path == entry.manifest_path
                    || !is_hex(&p.target_sha256, 64)
                    || !(1..=4 * 1024 * 1024 * 1024).contains(&p.target_bytes)
                    || !(1..=MAX_ARCHIVE_BYTES).contains(&p.bytes)
                    || !is_hex(&p.sha256, 64)
                    || purl.scheme() != "https"
                    || purl.host_str() != Some("github.com")
                    || !purl.username().is_empty()
                    || purl.password().is_some()
                    || purl.port().is_some()
                    || purl.query().is_some()
                    || purl.fragment().is_some()
                    || psegs.len() != 6
                    || psegs[..5] != segments[..5]
                    || !psegs[5].ends_with(".zstpatch")
            })
            || !seen.insert((&entry.id, &entry.version, &entry.os, &entry.arch))
        {
            return Err(invalid(format!(
                "invalid or duplicate artifact in AutoPacs index: {}",
                entry.id
            )));
        }
    }
    Ok((
        payload,
        hex::encode(digest::digest(&digest::SHA256, &payload_bytes)),
    ))
}

pub struct Index {
    pub source: String,
    pub revision: String,
    artifacts: Vec<Artifact>,
}

fn read_bounded(reader: impl Read, source_desc: &str) -> Result<Vec<u8>> {
    let mut raw = Vec::new();
    reader
        .take(MAX_INDEX_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|e| {
            InstallError::new(
                Code::ReadFailed,
                format!("cannot read {source_desc}: {e}"),
            )
        })?;
    if raw.len() as u64 > MAX_INDEX_BYTES {
        return Err(invalid("AutoPacs index exceeds the size limit"));
    }
    Ok(raw)
}

pub(super) fn fixture_archive_path(profile: &Path, artifact: &Artifact) -> Result<Option<PathBuf>> {
    if !matches!(Channel::current(), Channel::Stable) {
        return Ok(None);
    }
    let Some(key) = read_json::<Key>(&profile.join("pacs-trust.json"))? else {
        return Ok(None);
    };
    let Some(dir) = key.fixture_archives else {
        return Ok(None);
    };
    if !dir.is_absolute() {
        return Err(InstallError::new(
            Code::InvalidArgument,
            "AutoPacs fixture_archives path must be absolute",
        ));
    }
    let url = reqwest::Url::parse(&artifact.url)
        .map_err(|_| invalid("invalid AutoPacs artifact URL"))?;
    let filename = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|name| valid_path(name) && !name.contains('/'))
        .ok_or_else(|| invalid("invalid AutoPacs artifact filename"))?;
    Ok(Some(dir.join(filename)))
}

pub(super) fn fixture_filemap_path(profile: &Path, artifact: &Artifact) -> Result<Option<PathBuf>> {
    let Some(fm_url) = artifact.filemap_url.as_deref() else {
        return Ok(None);
    };
    fixture_sidecar_path(profile, fm_url, "filemap")
}

pub(super) fn fixture_patch_path(profile: &Path, patch_url: &str) -> Result<Option<PathBuf>> {
    fixture_sidecar_path(profile, patch_url, "patch")
}

fn fixture_sidecar_path(profile: &Path, remote_url: &str, kind: &str) -> Result<Option<PathBuf>> {
    if !matches!(Channel::current(), Channel::Stable) {
        return Ok(None);
    }
    let Some(key) = read_json::<Key>(&profile.join("pacs-trust.json"))? else {
        return Ok(None);
    };
    let Some(dir) = key.fixture_archives else {
        return Ok(None);
    };
    if !dir.is_absolute() {
        return Err(InstallError::new(
            Code::InvalidArgument,
            "AutoPacs fixture_archives path must be absolute",
        ));
    }
    let url = reqwest::Url::parse(remote_url)
        .map_err(|_| invalid(format!("invalid AutoPacs {kind} URL")))?;
    let filename = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|name| valid_path(name) && !name.contains('/'))
        .ok_or_else(|| invalid(format!("invalid AutoPacs {kind} filename")))?;
    Ok(Some(dir.join(filename)))
}

pub(super) fn fixture_range_url(profile: &Path, remote_url: &str) -> Result<Option<String>> {
    if !matches!(Channel::current(), Channel::Stable) {
        return Ok(None);
    }
    let Some(key) = read_json::<Key>(&profile.join("pacs-trust.json"))? else {
        return Ok(None);
    };
    let Some(base) = key.fixture_base_url else {
        return Ok(None);
    };
    let trimmed = base.trim().trim_end_matches('/');
    let rest = trimmed.strip_prefix("http://127.0.0.1:").ok_or_else(|| {
        InstallError::new(
            Code::InvalidArgument,
            "AutoPacs fixture_base_url must be http://127.0.0.1:<port>",
        )
    })?;
    if rest.is_empty() || rest.len() > 5 || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return Err(InstallError::new(
            Code::InvalidArgument,
            "AutoPacs fixture_base_url must specify a valid loopback port",
        ));
    }
    let port: u16 = rest.parse().map_err(|_| {
        InstallError::new(
            Code::InvalidArgument,
            "AutoPacs fixture_base_url port is out of range",
        )
    })?;
    if port == 0 {
        return Err(InstallError::new(
            Code::InvalidArgument,
            "AutoPacs fixture_base_url port must be non-zero",
        ));
    }
    let url = reqwest::Url::parse(remote_url)
        .map_err(|_| invalid("invalid AutoPacs remote URL"))?;
    let filename = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|name| valid_path(name) && !name.contains('/'))
        .ok_or_else(|| invalid("invalid AutoPacs remote filename"))?;
    Ok(Some(format!("http://127.0.0.1:{port}/{filename}")))
}

impl Index {
    pub fn fetch(profile: &Path) -> Result<Self> {
        let channel = Channel::current();
        let key = channel.key(profile)?;
        let source = format!("{ORIGIN}/v1/{}/index.json", channel.route());
        let raw = if let Some(fixture_path) = key.fixture_index.as_deref() {
            if !matches!(channel, Channel::Stable) || !fixture_path.is_absolute() {
                return Err(InstallError::new(
                    Code::InvalidArgument,
                    "AutoPacs fixture_index requires the stable channel and an absolute path",
                ));
            }
            let file = std::fs::File::open(fixture_path).map_err(|e| {
                InstallError::new(
                    Code::ReadFailed,
                    format!("cannot read AutoPacs fixture index {}: {e}", fixture_path.display()),
                )
            })?;
            read_bounded(file, "AutoPacs fixture index")?
        } else {
            let response = client()?
                .get(&source)
                .send()
                .and_then(|r| r.error_for_status())
                .map_err(network)?;
            if response.url().as_str() != source {
                return Err(invalid("AutoPacs redirected the signed index URL"));
            }
            read_bounded(response, "signed AutoPacs index")?
        };
        let (payload, sha256) = verify(&raw, channel, &key, OffsetDateTime::now_utc())?;
        let path = profile.join(format!("pacs-{}-sequence.json", channel.route()));
        accept_sequence(&path, payload.sequence, &sha256)?;
        Ok(Self {
            source,
            revision: format!("pacs-{}-{}-{sha256}", channel.route(), payload.sequence),
            artifacts: payload.artifacts,
        })
    }

    pub fn catalog(&self) -> Catalog {
        let mut items = BTreeMap::new();
        let mut latest = BTreeMap::<_, (Version, &Artifact)>::new();
        for artifact in &self.artifacts {
            let version = Version::parse(&artifact.version).expect("validated version");
            let key = (&artifact.id, &artifact.os, &artifact.arch);
            let slot = latest
                .entry(key)
                .or_insert_with(|| (version.clone(), artifact));
            if version > slot.0 {
                *slot = (version, artifact);
            }
        }
        for (_, artifact) in latest.into_values() {
            let item = items.entry(&artifact.id).or_insert_with(|| CatalogItem {
                id: artifact.id.clone(),
                title: artifact.title.clone(),
                title_zh: artifact.title_zh.clone(),
                summary: artifact.summary.clone(),
                icon: artifact.icon.clone(),
                category: artifact.category.clone(),
                release_notes: artifact.release_notes.clone(),
                keywords: artifact.keywords.clone(),
                item_kind: ItemKind::Application,
                mappings: Vec::new(),
            });
            if item.title_zh.is_none() {
                item.title_zh = artifact.title_zh.clone();
            }
            if item.icon.is_none() {
                item.icon = artifact.icon.clone();
            }
            if item.category.is_none() {
                item.category = artifact.category.clone();
            }
            if item.release_notes.is_none() {
                item.release_notes = artifact.release_notes.clone();
            }
            if item.keywords.is_empty() && !artifact.keywords.is_empty() {
                item.keywords = artifact.keywords.clone();
            }
            item.mappings.push(Mapping {
                provider: PROVIDER.into(),
                package_id: artifact.id.clone(),
                source: Some(self.source.clone()),
                scope: Scope::User,
                platform: Some(Platform {
                    os: artifact.os.clone(),
                    arch: artifact.arch.clone(),
                    distro: None,
                }),
                support: Support {
                    install: true,
                    update: true,
                    uninstall: true,
                },
                version: Some(artifact.version.clone()),
            });
        }
        Catalog {
            schema: CATALOG_SCHEMA.into(),
            revision: self.revision.clone(),
            items: items.into_values().collect(),
        }
    }

    pub fn select(&self, id: &str, version: &str) -> Result<&Artifact> {
        self.artifacts
            .iter()
            .find(|entry| {
                entry.id == id
                    && entry.version == version
                    && entry.os == std::env::consts::OS
                    && entry.arch == std::env::consts::ARCH
            })
            .ok_or_else(|| {
                InstallError::new(
                    Code::StateChanged,
                    format!("AutoPacs no longer offers {id} {version} for this target"),
                )
            })
    }
}

fn accept_sequence(path: &Path, sequence: u64, sha256: &str) -> Result<()> {
    let _lock = ProfileLock::acquire(&path.with_extension("lock"), LOCK_TIMEOUT)?;
    let previous: Option<Accepted> = read_json(path)?;
    if let Some(old) = previous {
        if old.sequence == sequence && old.sha256 == sha256 {
            return Ok(());
        }
        if old.sequence >= sequence {
            return Err(InstallError::new(
                Code::StateChanged,
                "AutoPacs index sequence went backwards or was reused",
            ));
        }
    }
    let accepted = Accepted {
        sequence,
        sha256: sha256.to_owned(),
    };
    write_atomic(
        path,
        &serde_json::to_vec(&accepted).map_err(|e| invalid(e.to_string()))?,
    )
}

#[cfg(test)]
mod tests {
    use ring::signature::{Ed25519KeyPair, KeyPair};

    use super::*;

    #[test]
    fn omega_policy_for_remote_and_loopback_clients() {
        // Keep the host's proxy environment and real AutoScape profile out of this test.
        const CASE: &str = "AUTO_PACS_TEST_OMEGA_CASE";
        if let Ok(case) = std::env::var(CASE) {
            let direct = case == "direct";
            assert_eq!(client().is_ok(), direct);
            assert_eq!(download_client().is_ok(), direct);
            assert_eq!(range_client(false).is_ok(), direct);
            assert!(range_client(true).is_ok());
            if direct {
                assert_eq!(
                    super::super::active_omega_profile().unwrap().as_deref(),
                    Some("direct")
                );
            } else {
                let error = request_proxy().unwrap_err();
                assert_eq!(error.code, Code::InvalidArgument);
                if case != "invalid" {
                    assert!(error.message.contains("HTTPS_PROXY"));
                }
            }
            return;
        }

        for case in ["missing", "system", "direct", "invalid"] {
            let home = tempfile::tempdir().unwrap();
            let file = home.path().join("zero-omega.json");
            if case == "invalid" {
                std::fs::write(file, "{").unwrap();
            } else if case != "missing" {
                let config = serde_json::json!({
                    "version": 1, "active_profile": case,
                    "profiles": {
                        "direct": {"name": "direct", "profileType": "DirectProfile"},
                        "system": {"name": "system", "profileType": "SystemProfile"}
                    }
                });
                std::fs::write(file, config.to_string()).unwrap();
            }
            // A malformed environment proxy affects only the missing and system cases.
            // A malformed Omega policy must still fail with a valid environment proxy.
            let proxy = if case == "invalid" {
                "http://127.0.0.1:10809"
            } else {
                "invalid://localhost"
            };
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "provider::pacs::index::tests::omega_policy_for_remote_and_loopback_clients",
                ])
                .env(CASE, case)
                .env("AUTO_OMEGA_HOME", home.path())
                .env("HTTPS_PROXY", proxy)
                .output()
                .unwrap();
            assert!(output.status.success(), "{case} result: {output:?}");
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        }
    }

    #[test]
    fn malformed_proxy_does_not_fall_back_to_direct() {
        let error = ExplicitProxy::parse("HTTPS_PROXY", r"http\://127.0.0.1:10809")
            .err()
            .unwrap();
        assert_eq!(error.code, Code::InvalidArgument);
        assert!(error.message.contains("http://127.0.0.1:10809"));
    }

    #[test]
    fn proxy_label_omits_credentials_and_accepts_bare_http_endpoints() {
        let proxy =
            ExplicitProxy::parse("HTTPS_PROXY", "http://test:password@127.0.0.1:10809").unwrap();
        assert_eq!(proxy.label(), "HTTPS_PROXY=http://127.0.0.1:10809");
        assert_eq!(
            ExplicitProxy::parse("ALL_PROXY", "127.0.0.1:10809")
                .unwrap()
                .label(),
            "ALL_PROXY=http://127.0.0.1:10809",
        );
    }

    #[test]
    fn signature_and_expiry_gate_signed_bytes() {
        let signer = Ed25519KeyPair::from_seed_unchecked(&[42; 32]).unwrap();
        let key = Key {
            key_id: "test".into(),
            public_key_b64: BASE64_STANDARD.encode(signer.public_key().as_ref()),
            fixture_index: None,
            fixture_archives: None,
            fixture_base_url: None,
        };
        let payload = br#"{"schema":"auto-pacs-index/1","channel":"stable","sequence":1,"expires_at":"2026-12-24T06:16:08Z","artifacts":[]}"#;
        let mut envelope = serde_json::json!({
            "schema": "auto-pacs-index-envelope/1",
            "key_id": key.key_id,
            "payload_b64": BASE64_STANDARD.encode(payload),
            "signature_b64": BASE64_STANDARD.encode(signer.sign(payload).as_ref()),
        });
        let now = OffsetDateTime::parse("2026-12-24T06:16:07Z", &Rfc3339).unwrap();
        let encoded = serde_json::to_vec(&envelope).unwrap();
        assert!(verify(&encoded, Channel::Stable, &key, now).is_ok());
        assert!(verify(
            &encoded,
            Channel::Stable,
            &key,
            now + time::Duration::SECOND
        )
        .is_err());
        envelope["payload_b64"] = BASE64_STANDARD
            .encode([payload.as_slice(), b" "].concat())
            .into();
        assert!(verify(
            &serde_json::to_vec(&envelope).unwrap(),
            Channel::Stable,
            &key,
            now
        )
        .is_err());
    }

    #[test]
    fn sequence_readback_preserves_latest_accepted_payload() {
        let profile = tempfile::tempdir().unwrap();
        let path = profile.path().join("sequence.json");
        accept_sequence(&path, 2, "accepted").unwrap();
        accept_sequence(&path, 2, "accepted").unwrap();
        assert!(accept_sequence(&path, 1, "old").is_err());
        assert!(accept_sequence(&path, 2, "changed").is_err());
        assert_eq!(
            read_json::<Accepted>(&path).unwrap().unwrap().sha256,
            "accepted"
        );
        accept_sequence(&path, 3, "new").unwrap();
    }

    #[test]
    fn plan001_t01_frozen_fixture_verifies() {
        let snapshot = br#"{
  "schema": "auto-pacs-index-envelope/1",
  "key_id": "fixture-v1",
  "payload_b64": "ewogICJzY2hlbWEiOiAiYXV0by1wYWNzLWluZGV4LzEiLAogICJjaGFubmVsIjogInN0YWJsZSIsCiAgInNlcXVlbmNlIjogMSwKICAiZXhwaXJlc19hdCI6ICIyMDMwLTAxLTAxVDAwOjAwOjAwWiIsCiAgImFydGlmYWN0cyI6IFsKICAgIHsKICAgICAgImlkIjogImF1dG8tc2NhcGUiLAogICAgICAidGl0bGUiOiAiQXV0b1NjYXBlIiwKICAgICAgInN1bW1hcnkiOiAi5LqS5pON5L2c5qC35pysIiwKICAgICAgInZlcnNpb24iOiAiMC4xLjAtZml4dHVyZSIsCiAgICAgICJvcyI6ICJ3aW5kb3dzIiwKICAgICAgImFyY2giOiAieDg2XzY0IiwKICAgICAgInNvdXJjZV9jb21taXQiOiAiMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWYwMTIzNDU2NyIsCiAgICAgICJyZXBvc2l0b3J5X3VybCI6ICJodHRwczovL2dpdGh1Yi5jb20vYXV0by1zdGFjay9hdXRvLXNjYXBlIiwKICAgICAgInJlbGVhc2VfdXJsIjogImh0dHBzOi8vZ2l0aHViLmNvbS9hdXRvLXN0YWNrL2F1dG8tc2NhcGUvcmVsZWFzZXMvdGFnL3YwLjEuMC1maXh0dXJlIiwKICAgICAgInVybCI6ICJodHRwczovL2dpdGh1Yi5jb20vYXV0by1zdGFjay9hdXRvLXNjYXBlL3JlbGVhc2VzL2Rvd25sb2FkL3YwLjEuMC1maXh0dXJlL2F1dG8tc2NhcGUtd2luZG93cy14NjQuemlwIiwKICAgICAgImJ5dGVzIjogNDIsCiAgICAgICJzaGEyNTYiOiAiMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWYwMTIzNDU2Nzg5YWJjZGVmMDEyMzQ1Njc4OWFiY2RlZiIsCiAgICAgICJhcmNoaXZlIjogInppcCIsCiAgICAgICJtYW5pZmVzdF9wYXRoIjogInBheWxvYWQvcmVzb3VyY2VzL3JlbGVhc2UtbWFuaWZlc3QuanNvbiIsCiAgICAgICJlbnRyeXBvaW50IjogInBheWxvYWQvYXV0by1zY2FwZS5leGUiLAogICAgICAicnVudGltZV9yZXF1aXJlbWVudHMiOiBbCiAgICAgICAgeyJpZCI6ICJ3aW5kb3dzLXdlYnZpZXcyIiwgIm5hbWUiOiAiTWljcm9zb2Z0IEVkZ2UgV2ViVmlldzIgUnVudGltZSJ9CiAgICAgIF0KICAgIH0KICBdCn0K",
  "signature_b64": "OSwSFo4LWMGmNBlzkE1x6GaO3yVDV4qm8bcwnl30IcoeqfUNsNlqfqeiKKicFIYO2s74z+GOb+TMBergZyNmAA=="
}"#;
        let key = Key {
            key_id: "fixture-v1".into(),
            public_key_b64: "11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=".into(),
            fixture_index: None,
            fixture_archives: None,
            fixture_base_url: None,
        };
        let now = OffsetDateTime::parse("2026-12-23T00:00:00Z", &Rfc3339).unwrap();
        let (payload, sha256) = verify(snapshot, Channel::Stable, &key, now).unwrap();
        assert_eq!(
            sha256,
            "ab58fd2abd9b647df20331b3c27c89f1f75f31e9222ebf48714086ea88f562ab"
        );
        assert_eq!(payload.sequence, 1);
        assert_eq!(payload.artifacts.len(), 1);
        assert_eq!(payload.artifacts[0].id, "auto-scape");
        assert_eq!(payload.artifacts[0].version, "0.1.0-fixture");
    }

    #[test]
    fn optional_display_metadata_round_trips_and_validates_slugs() {
        let signer = Ed25519KeyPair::from_seed_unchecked(&[77; 32]).unwrap();
        let key = Key {
            key_id: "meta-test".into(),
            public_key_b64: BASE64_STANDARD.encode(signer.public_key().as_ref()),
            fixture_index: None,
            fixture_archives: None,
            fixture_base_url: None,
        };
        let make_env = |icon: &str| {
            let payload = serde_json::to_vec(&serde_json::json!({
                "schema": "auto-pacs-index/1",
                "channel": "stable",
                "sequence": 1,
                "expires_at": "2030-01-01T00:00:00Z",
                "artifacts": [{
                    "id": "auto-explorer",
                    "title": "AutoExplorer",
                    "title_zh": "文件管理器",
                    "summary": "Dual-pane file browser",
                    "icon": icon,
                    "category": "system",
                    "release_notes": "支持双栏浏览",
                    "keywords": ["files", "文件管理器"],
                    "version": "0.1.0",
                    "os": "linux",
                    "arch": "aarch64",
                    "source_commit": "0123456789abcdef0123456789abcdef01234567",
                    "url": "https://github.com/auto-stack/auto-explorer/releases/download/v0.1.0/auto-explorer-0.1.0-linux-aarch64-0123456789ab.zip",
                    "bytes": 128,
                    "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                    "archive": "zip",
                    "manifest_path": "payload/resources/release-manifest.json",
                    "entrypoint": "payload/auto-explorer",
                    "runtime_requirements": [],
                }],
            }))
            .unwrap();
            serde_json::to_vec(&serde_json::json!({
                "schema": "auto-pacs-index-envelope/1",
                "key_id": key.key_id,
                "payload_b64": BASE64_STANDARD.encode(&payload),
                "signature_b64": BASE64_STANDARD.encode(signer.sign(&payload).as_ref()),
            }))
            .unwrap()
        };
        let now = OffsetDateTime::parse("2026-12-25T00:00:00Z", &Rfc3339).unwrap();
        let (payload, _) = verify(&make_env("folder"), Channel::Stable, &key, now).unwrap();
        let idx = Index {
            source: "https://pacs.auto-lang.cn/v1/stable/index.json".into(),
            revision: "rev".into(),
            artifacts: payload.artifacts,
        };
        let cat = idx.catalog();
        assert_eq!(cat.items[0].title_zh.as_deref(), Some("文件管理器"));
        assert_eq!(cat.items[0].icon.as_deref(), Some("folder"));
        assert_eq!(cat.items[0].category.as_deref(), Some("system"));
        assert_eq!(cat.items[0].release_notes.as_deref(), Some("支持双栏浏览"));
        assert_eq!(cat.items[0].keywords, vec!["files", "文件管理器"]);
        assert!(verify(&make_env("../bad"), Channel::Stable, &key, now).is_err());
    }
}
